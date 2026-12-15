"""Run with NVR_TEST_COMPONENT set to the built sample and default NVR ports free."""

import base64
import json
import os
from pathlib import Path
import socket
import sqlite3
import subprocess
import tempfile
import time
import unittest
from contextlib import closing
from urllib.error import HTTPError

import record_merge_test as fixture


@unittest.skipUnless(os.getenv("NVR_TEST_COMPONENT"), "build the sample WASM component first")
class PluginTest(unittest.TestCase):
    server = fixture.RecordingMergeTest.server
    request = fixture.RecordingMergeTest.request
    api = fixture.RecordingMergeTest.api

    def wait_events(self):
        for _ in range(120):
            items = self.api("/plugins/list")
            if all(p["status"] and p["status"]["events"] for p in items):
                self.assertEqual({p["status"]["events"][0]["name"] for p in items},
                                 {"audio.rms", "video.mean"})
                return
            time.sleep(0.1)
        self.fail(str(items) + (self.work / "nvr.log").read_text()[-1500:])

    def check_inference(self):
        component = Path(os.environ["NVR_TEST_COMPONENT"]).with_name("inference.wasm")
        wasm = base64.b64encode(component.read_bytes()).decode()
        for name, kind, permissions in [
            ("blocked", "video", {}),
            ("classification", "video", {"rknn": True}),
            ("generation", "audio", {"rkllm": True}),
        ]:
            events = self.api("/plugins/install", dict(name=name, device="test", settings={},
                                                       input=kind, wasm=wasm, permissions=permissions))
            self.assertEqual(events, [])
        for item in self.api("/plugins/list"):
            self.api("/plugins/" + item["id"] + "/enable", {"enabled": True})
        for _ in range(180):
            items = self.api("/plugins/list")
            if all(p["status"]["events"] for p in items):
                break
            time.sleep(0.1)
        self.assertEqual(len(items), 3)
        for item in items:
            expected = "denied" if item["name"] == "blocked" else "unavailable"
            self.assertEqual(item["status"]["inference"], expected, item)
            self.assertTrue(item["status"]["events"][0]["name"].startswith("ai." + expected + "."))
            self.api("/plugins/" + item["id"] + "/remove", {})

    def test_plugins(self):
        with tempfile.TemporaryDirectory() as folder:
            self.work = Path(folder)
            with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
                sock.bind(("127.0.0.1", 0))
                video = f"udp://127.0.0.1:{sock.getsockname()[1]}?pkt_size=1316"
            feed = subprocess.Popen(["ffmpeg", "-v", "error", "-re", "-stream_loop", "-1", "-i",
                                     fixture.ROOT / "e2e/test.mp4", "-c", "copy", "-f", "mpegts", video])
            self.addCleanup(feed.wait, 5)
            self.addCleanup(feed.terminate)
            with self.server():
                self.assertEqual(self.api("/plugins/list"), [])
            with closing(sqlite3.connect(self.db_path)) as db:
                stamp = "2026-01-01T00:00:00Z"
                device = dict(id="test", name="插件测试", input_type="net", include_audio=True,
                              record=False, input_value=str(video), description="",
                              created_at=stamp, updated_at=stamp)
                db.execute("INSERT INTO kvs(module,key,sub_key,value) VALUES('device','test','',?)",
                           (json.dumps(device),))
                db.commit()
            data = Path(os.environ["NVR_TEST_COMPONENT"]).read_bytes()
            with self.server():
                bundled = self.api("/plugins/bundled")
                self.assertIn("inference.wasm", bundled)
                self.assertIn("signal-level.wasm", bundled)
                for source in [dict(bundled="../signal-level.wasm"),
                               dict(bundled="signal-level.wasm", wasm="AAAA")]:
                    with self.assertRaises(HTTPError) as invalid:
                        self.api("/plugins/install", dict(name="invalid", device="test",
                                                         settings={}, input="video", **source))
                    invalid.exception.close()
                if os.getenv("NVR_E2E_BROWSER") == "1":
                    subprocess.run(["node", "e2e/plugin.live.mjs"], cwd=fixture.ROOT / "nvr-dashboard/app",
                                   env=dict(os.environ, TEST_TOKEN=self.token), check=True, timeout=70)
                req = dict(name="test", device="test", settings={}, input="video", wasm="AAAA")
                with self.assertRaises(HTTPError) as rejected:
                    self.api("/plugins/install", req)
                rejected.exception.close()
                self.assertEqual(self.api("/plugins/list"), [])
                req["wasm"] = base64.b64encode(data).decode()
                for kind, event in [("audio", "audio.rms"), ("video", "video.mean")]:
                    if kind == "video":
                        del req["wasm"]
                        req["bundled"] = "signal-level.wasm"
                    req.update(input=kind, name=kind)
                    self.assertEqual(self.api("/plugins/install", req), [dict(name=event, value=0)])
                for item in self.api("/plugins/list"):
                    self.assertFalse(item["enabled"])
                    self.api("/plugins/" + item["id"] + "/enable", {"enabled": True})
                self.wait_events()
            with self.server():
                self.wait_events()
                for item in self.api("/plugins/list"):
                    path = "/plugins/" + item["id"]
                    self.api(path + "/enable", {"enabled": False})
                    self.api(path + "/remove", {})
                self.assertEqual(self.api("/plugins/list"), [])
                self.assertEqual(list((self.work / "plugins").glob("*.wasm")), [])
                self.check_inference()


if __name__ == "__main__":
    unittest.main()
