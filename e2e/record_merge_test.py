"""Run after make build with ffmpeg, ffprobe and the default NVR ports free."""

import json
import os
import signal
import socket
import sqlite3
import subprocess
import tempfile
import time
import unittest
import uuid
from contextlib import closing, contextmanager
from pathlib import Path
from urllib.error import HTTPError
from urllib.request import Request, urlopen

ROOT = Path(__file__).resolve().parents[1]
TASKS = "/playback/merge/tasks"


class RecordingMergeTest(unittest.TestCase):
    token = ""

    def request(self, path, body=None, headers=None):
        request = Request("http://127.0.0.1:18080/api" + path,
                          json.dumps(body).encode() if body is not None else None,
                          {"Content-Type": "application/json", **(headers or {})})
        if self.token:
            request.add_header("Authorization", "Bearer " + self.token)
        return urlopen(request, timeout=5)

    def api(self, path, body=None):
        with self.request(path, body) as response:
            return json.load(response)["data"]

    @contextmanager
    def server(self, *, unified=False, cleanup=False):
        log = (self.work.parent if unified else self.work) / "nvr.log"
        env = dict(os.environ, NVR_GB_ENABLE="0", PATH=f"{self.work}:{os.environ['PATH']}",
                   NVR_MERGE_DIR=str(self.work / "exports"), NVR_MERGE_TTL_HOURS="1")
        env.pop("NVR_DATA_DIR", None)
        env.pop("NVR_RKNN_MODEL", None)
        env.pop("NVR_LLM_MODEL", None)
        self.db_path = (self.work.parent if unified else self.work) / "nvr.db"
        env["NVR_DB_DIR"] = str(self.db_path.parent)
        env["NVR_LOG_DIR"] = str(self.db_path.parent / "logs")
        env["NVR_STORAGE_CLEANUP"] = "1" if cleanup else "0"
        if unified:
            env["NVR_DATA_DIR"] = str(self.work)
        with socket.socket() as sock:
            self.assertNotEqual(sock.connect_ex(("127.0.0.1", 18080)), 0, "NVR port in use")
        with log.open("w") as out:
            proc = subprocess.Popen([ROOT / "target/debug/nvr"], cwd=self.work.parent if unified else self.work, env=env,
                                    stdout=out, stderr=subprocess.STDOUT)
            try:
                for _ in range(200):
                    if proc.poll() is not None:
                        self.fail(log.read_text())
                    if "record cleanup: worker started" in log.read_text():
                        break
                    time.sleep(0.05)
                else:
                    self.fail(log.read_text())
                self.token = ""
                for _ in range(50):
                    try:
                        self.token = self.api("/user/login", dict(username="admin", password="admin"))["token"]
                        break
                    except OSError:
                        time.sleep(0.05)
                self.assertTrue(self.token, log.read_text())
                yield
            finally:
                if proc.poll() is None:
                    proc.send_signal(signal.SIGINT)
                    self.assertEqual(proc.wait(timeout=10), 0, log.read_text())

    def seed(self):
        stamp = "2026-01-01T00:00:00Z"
        with closing(sqlite3.connect(self.db_path)) as db:
            device = dict(id="test", name="测试", input_type="file", record=False,
                          input_value=str(ROOT / "e2e/test.mp4"), description="",
                          created_at=stamp, updated_at=stamp)
            db.execute("INSERT INTO kvs(module,key,sub_key,value) VALUES('device','test','',?)",
                       (json.dumps(device),))
            for index, size in enumerate(["320x240", "320x240", "160x120"]):
                path = self.work / f"part '{index}.ts"
                subprocess.run(["ffmpeg", "-v", "error", "-f", "lavfi", "-i",
                                f"testsrc2=size={size}:rate=25", "-f", "lavfi", "-i",
                                "sine=frequency=440", "-t", "2", "-c:v", "libx264",
                                "-c:a", "aac", str(path)], check=True)
                db.execute("""INSERT INTO record_segments
                    (id,stream,start_time,duration,file_size,file_path,create_time,update_time)
                    VALUES (?,'test',?,2,?,?,?,?)""",
                           (str(index), 1700000000 + 600 * index, path.stat().st_size, str(path), stamp, stamp))
            # Same-second ZLM file numbers must sort numerically before UUIDs.
            db.execute("UPDATE record_segments SET file_name='clip_10.ts' WHERE id='0'")
            db.execute("UPDATE record_segments SET file_name='clip_2.ts',start_time=1700000000 WHERE id='2'")
            db.commit()

    def test_global_timezone_and_playback_day(self):
        with tempfile.TemporaryDirectory() as folder:
            self.work = Path(folder)
            endpoint = "/system/timezone"
            with self.server():
                self.assertEqual(self.api(endpoint)["timezone"], "Asia/Shanghai")
                self.api("/user/add", dict(username="viewer", password="test-reader-123"))
                self.token = self.api("/user/login", dict(username="viewer", password="test-reader-123"))["token"]
                with self.assertRaises(HTTPError) as err:
                    self.api(endpoint, dict(timezone="UTC"))
                self.assertEqual(err.exception.code, 403)
                err.exception.close()
            self.seed()
            midnight = int(time.time()) // 86400 * 86400
            with closing(sqlite3.connect(self.db_path)) as db:
                for i, offset in enumerate((-2, -1, 0)):
                    db.execute("UPDATE record_segments SET start_time=? WHERE id=?", (midnight + offset, str(i)))
                db.commit()
            with self.server():
                with self.assertRaises(HTTPError) as err:
                    self.api(endpoint, dict(timezone="invalid/zone"))
                self.assertEqual(err.exception.code, 422)
                err.exception.close()
                self.assertEqual(self.api(endpoint)["timezone"], "Asia/Shanghai")
                self.assertEqual(self.api(endpoint, dict(timezone="UTC"))["timezone"], "UTC")
            with self.server():
                self.token = self.api("/user/login", dict(username="viewer", password="test-reader-123"))["token"]
                self.assertEqual(self.api(endpoint)["timezone"], "UTC")
                today = self.api("/playback/device/test/today")
                self.assertEqual([(r["id"], r["start_time"]) for r in today], [("1", midnight - 1), ("2", midnight)])
                with self.request("/playback/playlist/test") as response:
                    entries = [line.split("?")[0].split("/")[-1] for line in response.read().decode().splitlines()
                               if line.startswith("/api/playback/segment/")]
                self.assertEqual(entries, ["1", "2"])
                self.assertEqual(self.api("/playback/device/test/segments")["total"], 3)

    def wait_status(self, path, status):
        for _ in range(150):
            task = self.api(path)
            if task["status"] == status:
                return task
            time.sleep(0.05)
        self.fail(f"expected {status}, got {task}")

    def wait_cleanup(self):
        for _ in range(100):
            report = self.api("/system/storage")["last_run"]
            if report:
                return report
            time.sleep(0.05)
        self.fail("storage cleanup did not finish")

    @staticmethod
    def add_merge(db, task_id, status, expires):
        task = dict(id=task_id, device_id="test", device_name="test", segment_ids=[],
                    file_name="clip.mp4", file_size=8, duration=2, progress=100, status=status,
                    created_at=1, expires_at=expires)
        if status == "waiting":
            task["time_range"] = dict(start=expires, end=expires+60)
        db.execute("INSERT INTO record_merge_tasks(id,status,expires_at,snapshot) VALUES(?,?,?,?)",
                   (task_id, status, expires, json.dumps(task)))

    def test_storage_maintenance_and_usage(self):
        with tempfile.TemporaryDirectory() as folder:
            self.work = Path(folder) / "data"
            self.work.mkdir(exist_ok=True)
            with self.server(unified=True):
                policy = self.api("/system/cleanup")
                self.assertEqual(policy["min_free_gb"], 10)
                policy.update(orphan_merge_hours=12, missing_index_hours=12)
                self.api("/system/cleanup", policy)
            now = int(time.time())
            old = now - 13 * 3600
            merge = self.work / "record-merges"
            complete, waiting, orphan, recent = [str(uuid.uuid4()) for _ in range(4)]
            for task_id in (complete, waiting, orphan, recent):
                path = merge / task_id
                path.mkdir()
                for name in ["recording.mp4", "partial.mp4"]:
                    (path / name).write_bytes(b"clip")
                    if task_id != recent:
                        os.utime(path / name, (old, old))
                os.utime(path, (old, old))
            empty = self.work / "records/test/old/hour"
            empty.mkdir(parents=True)
            for path in (empty, empty.parent, empty.parent.parent):
                os.utime(path, (old, old))
            missing = self.work / "records/test/missing.ts"
            restored = missing.with_name("back.ts")
            with closing(sqlite3.connect(self.db_path)) as db:
                self.add_merge(db, complete, "completed", now + 86400)
                self.add_merge(db, waiting, "waiting", now + 86400)
                for path in [missing, restored]:
                    stamp = "2026-01-01T00:00:00Z"
                    db.execute("INSERT INTO record_segments(id,file_path,create_time,update_time) VALUES (?,?,?,?)",
                               (path.name, str(path), stamp, stamp))
                db.commit()
            with self.server(unified=True, cleanup=True):
                report = self.wait_cleanup()
                self.assertEqual(report["errors"], 0)
                self.assertEqual(report["stale_indexes"], 0)
                self.assertFalse(empty.parent.exists())
                self.assertTrue(empty.parent.parent.exists())
                self.assertFalse((merge / orphan).exists())
                self.assertTrue((merge / complete / "recording.mp4").exists())
                self.assertFalse((merge / complete / "partial.mp4").exists())
                self.assertTrue((merge / waiting / "partial.mp4").exists())
                self.assertTrue((merge / recent / "partial.mp4").exists())
                restored.write_bytes(b"video")
                (self.work / "www/stream.ts").write_bytes(b"hls")
                (self.work / "extra.txt").write_bytes(b"other")
                usage = self.api("/system/storage")["usage"]
                self.assertEqual([usage[key] for key in ("records","merges","live","other","total")],
                                 [5,20,3,5,33])
                self.assertGreater(usage["disk"]["available"], 0)
            with closing(sqlite3.connect(self.db_path)) as db:
                pending = json.loads(db.execute("SELECT value FROM kvs WHERE key='record_missing_since'").fetchone()[0])
                self.assertEqual(set(pending), {missing.name, restored.name})
                db.execute("UPDATE kvs SET value=? WHERE key='record_missing_since'",
                           (json.dumps({key: old for key in pending}),))
                db.commit()
            with self.server(unified=True, cleanup=True):
                report = self.wait_cleanup()
                self.assertEqual(report["stale_indexes"], 1, (self.work.parent / "nvr.log").read_text()[-1600:])
                self.assertEqual(report["errors"], 0)
            with closing(sqlite3.connect(self.db_path)) as db:
                self.assertEqual(db.execute("SELECT id FROM record_segments").fetchall(), [(restored.name,)])

    def test_expiry_continues_after_bad_task(self):
        with tempfile.TemporaryDirectory() as folder:
            self.work = Path(folder) / "data"
            self.work.mkdir(exist_ok=True)
            with self.server(unified=True):
                pass
            bad, good = [str(uuid.uuid4()) for _ in range(2)]
            merge = self.work / "record-merges"
            (merge / bad).write_bytes(b"not a directory")
            (merge / good).mkdir()
            with closing(sqlite3.connect(self.db_path)) as db:
                db.execute("INSERT INTO record_merge_tasks VALUES ('broken','completed',0,'{')")
                self.add_merge(db, bad, "completed", 1)
                self.add_merge(db, good, "completed", 2)
                db.commit()
            with self.server(unified=True):
                for _ in range(60):
                    if not (merge / good).exists():
                        break
                    time.sleep(0.05)
                self.assertFalse((merge / good).exists())
            with closing(sqlite3.connect(self.db_path)) as db:
                db.execute("DELETE FROM record_merge_tasks WHERE id='broken'")
                db.commit()
                self.assertEqual(dict(db.execute("SELECT id,status FROM record_merge_tasks")),
                                 {bad: "completed", good: "expired"})
            (merge / bad).unlink()
            with self.server(unified=True):
                for _ in range(50):
                    if all(task["status"] == "expired" for task in self.api(TASKS)):
                        break
                    time.sleep(0.05)
                self.assertEqual([t["status"] for t in self.api(TASKS)], ["expired", "expired"])

    def test_storage_reconciles_recordings_and_hls(self):
        with tempfile.TemporaryDirectory() as folder:
            self.work = Path(folder) / "data"
            archive = self.work / "records/camera"
            live = self.work / "www/device/camera"
            old = int(time.time()) - 7200
            relative = time.strftime("%Y-%m-%d/%H/%M-%S", time.localtime(old))
            source = Path(folder) / "source.ts"
            subprocess.run(["ffmpeg", "-v", "error", "-f", "lavfi", "-i",
                            "testsrc2=size=160x120:rate=25", "-t", "2", "-c:v", "libx264",
                            str(source)], check=True)
            data = source.read_bytes()

            def write(root, index, content=data, recent=False):
                path = root / f"{relative}_{index}.ts"
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(content)
                if not recent:
                    os.utime(path, (old + 2, old + 2))
                return path

            restored = write(archive, 0)
            duplicate = write(live, 0)
            current = write(live, 1)
            write(archive, 1)
            (live / "hls.m3u8").write_text(f"#EXTM3U\n{relative}_1.ts?token=test\n")
            different = write(live, 2, data[:-1] + bytes([data[-1] ^ 1]))
            write(archive, 2)
            unique = write(live, 3)
            recent = write(live, 4, recent=True)
            write(archive, 4)
            damaged = write(archive, 5, data[:-1])
            pending = write(archive, 6, recent=True)
            for run in range(2):
                with self.server(unified=True, cleanup=True):
                    for _ in range(100):
                        report = self.api("/system/storage")["last_run"]
                        if report:
                            break
                        time.sleep(0.05)
                    self.assertIsNotNone(report)
                    self.assertEqual(report["recovered"], 4 if run == 0 else 0)
                    self.assertEqual(report["removed"], 1 if run == 0 else 0)
                    self.assertEqual(report["errors"], 1)
                    self.assertFalse(duplicate.exists())
                    self.assertTrue(all(p.is_file() for p in
                                        [restored, current, different, unique, recent, damaged, pending]))
                with closing(sqlite3.connect(self.db_path)) as db:
                    rows = db.execute("SELECT file_path, start_time, duration, video_width FROM record_segments").fetchall()
                    self.assertEqual(len(rows), 4)
                    self.assertIn(str(restored), [row[0] for row in rows])
                    for _, start, duration, width in rows:
                        self.assertEqual(start, old)
                        self.assertAlmostEqual(duration, 2, delta=0.2)
                        self.assertEqual(width, 160)

    def test_storage_directory_is_scoped_and_cleaned(self):
        with tempfile.TemporaryDirectory() as folder:
            self.work = Path(folder) / "data"
            archive = self.work / "records/camera"
            archive.mkdir(parents=True)
            (archive / "clip.ts").write_bytes(b"recording")
            junk = archive / "junk.txt"
            junk.touch()
            outside = Path(folder) / "external"
            outside.mkdir()
            (outside / "keep.txt").touch()
            (self.work / "link").symlink_to(outside)
            with self.server(unified=True):
                self.assertTrue(self.db_path.is_file())
                self.assertFalse(list(self.work.glob("nvr.db*")))
                self.assertTrue(junk.exists())
                self.assertFalse(self.api("/system/storage")["cleanup"])
            with self.server(unified=True, cleanup=True):
                for _ in range(50):
                    report = self.api("/system/storage")["last_run"]
                    if report:
                        break
                    time.sleep(0.05)
                self.assertEqual(report["removed"], 1)
                self.assertFalse(junk.exists())
                self.assertTrue((outside / "keep.txt").exists())
                files = self.api("/system/storage?path=records%2Fcamera")["entries"]
                self.assertEqual([entry["name"] for entry in files], ["clip.ts"])
                for path in ["..", "%2F", "link", "records%2F.."]:
                    with self.assertRaises(HTTPError) as err:
                        self.api("/system/storage?path=" + path)
                    err.exception.close()

    @unittest.skipUnless(os.getenv("NVR_E2E_BROWSER") == "1", "enable with make e2e-merge")
    def test_browser_downloads_both_devices(self):
        with tempfile.TemporaryDirectory() as folder:
            self.work = Path(folder) / "persistent data"
            self.work.mkdir()
            with self.server(unified=True):
                pass
            self.seed()
            with closing(sqlite3.connect(self.db_path)) as db:
                device = json.loads(db.execute("SELECT value FROM kvs WHERE module='device'").fetchone()[0])
                device.update(id="other", name="门口")
                db.execute("INSERT INTO kvs(module,key,sub_key,value) VALUES('device','other','',?)",
                           (json.dumps(device),))
                path = self.work / "other.ts"
                path.write_bytes((self.work / "part '1.ts").read_bytes())
                db.execute("""INSERT INTO record_segments
                    (id,stream,start_time,duration,file_size,file_path,create_time,update_time)
                    SELECT 'other','other',start_time,duration,file_size,?,create_time,update_time
                    FROM record_segments WHERE id='1'""", (str(path),))
                db.commit()
            with self.server(unified=True):
                subprocess.run(["node", "e2e/merge.live.mjs"], cwd=ROOT / "nvr-dashboard/app",
                               env=dict(os.environ, TEST_TOKEN=self.token), check=True, timeout=60)
                self.assertEqual(len(list((self.work / "record-merges").rglob("*.mp4"))), 2)
                self.assertFalse((self.work / "exports").exists())

    def test_pending_range_survives_restart_and_waits_for_the_tail(self):
        with tempfile.TemporaryDirectory() as folder:
            self.work = Path(folder)
            with self.server():
                pass
            self.seed()
            end = int(time.time()) - 1
            body = dict(device_id="test", file_name="22222", start_time=end-6, end_time=end)
            with self.server():
                pending = self.api(TASKS, body)
                self.assertEqual(pending["status"], "pending")
                self.assertEqual(pending["segment_ids"], [])
                path = TASKS + "/" + pending["id"]
                self.wait_status(path, "waiting")
                # An unavailable range must not block a later ready job.
                ready = self.api(TASKS, dict(body, start_time=1700000600, end_time=1700000602))
                self.wait_status(TASKS + "/" + ready["id"], "completed")
            with closing(sqlite3.connect(self.db_path)) as db:
                db.execute("UPDATE record_segments SET start_time=?,duration=4 WHERE id='0'", (end-7,))
                db.commit()
            with self.server():
                self.wait_status(path, "waiting")
                with self.assertRaises(HTTPError) as err:
                    self.api("/playback/segments/delete", {"ids": ["0"]})
                err.exception.close()
            with closing(sqlite3.connect(self.db_path)) as db:
                db.execute("UPDATE record_segments SET start_time=?,duration=4 WHERE id='1'", (end-3,))
                db.commit()
            with self.server():
                completed = self.wait_status(path, "completed")
                self.assertEqual(completed["segment_ids"], ["0", "1"])
                self.assertEqual(completed["time_range"], {"start": end-6, "end": end})

    def test_merge(self):
        with tempfile.TemporaryDirectory() as folder:
            self.work = Path(folder)
            with self.server():
                pass
            self.seed()
            # Hold the first job so cancellation and restart are deterministic.
            shim = self.work / "ffmpeg"
            shim.write_text("#!/bin/sh\nexec sleep 60\n")
            shim.chmod(0o755)
            body = dict(device_id="test", segment_ids=["1", "0"], file_name="合并")
            with self.server():
                for ids in [["0"], ["0", "0"], ["0", "missing"]]:
                    with self.assertRaises(HTTPError) as err:
                        self.api(TASKS, dict(body, segment_ids=ids))
                    err.exception.close()
                task = self.api(TASKS, body)
                self.assertEqual(task["segment_ids"], ["0", "1"])
                path = TASKS + "/" + task["id"]
                self.wait_status(path, "running")
                queued = TASKS + "/" + self.api(TASKS, body)["id"]
                self.assertEqual(self.api(queued)["status"], "pending")
                self.api(queued + "/cancel", {})
                self.wait_status(queued, "cancelled")
                with self.assertRaises(HTTPError) as err:
                    self.api("/playback/segments/delete", {"ids": ["0", "2"]})
                self.assertIn("合并", json.load(err.exception)["message"])
                err.exception.close()
                self.api(path + "/cancel", {})
                self.wait_status(path, "cancelled")
                self.api(path + "/retry", {})
                self.wait_status(path, "running")
                self.api(path + "/rename", {"file_name": "queued"})
            shim.unlink()
            with self.server():
                task = self.wait_status(path, "completed")
                self.assertEqual(task["expires_at"] - task["finished_at"], 3600)
                self.assertEqual(task["progress"], 100)
                with self.request(path + "/download") as response:
                    data = response.read()
                    self.assertEqual(len(data), task["file_size"])
                    self.assertIn("filename*=UTF-8", response.headers["Content-Disposition"])
                self.assertEqual(task["file_name"], "queued.mp4")
                saved = self.work / "exports" / task["id"] / "recording.mp4"
                original = saved.stat()
                with self.assertRaises(HTTPError) as err:
                    self.api(path + "/rename", {"file_name": "../invalid"})
                err.exception.close()
                renamed = self.api(path + "/rename", {"file_name": "新名字"})
                self.assertEqual(renamed, dict(task, file_name="新名字.mp4"))
                self.assertEqual(saved.stat().st_mtime_ns, original.st_mtime_ns)
                self.assertEqual(saved.stat().st_ino, original.st_ino)
                with self.request(path + "/download") as response:
                    from urllib.parse import unquote
                    self.assertIn("新名字.mp4", unquote(response.headers["Content-Disposition"]))
                    self.assertEqual(response.read(), data)
                output = self.work / "out.mp4"
                output.write_bytes(data)
                info = json.loads(subprocess.check_output(["ffprobe", "-v", "error", "-of", "json",
                                                           "-show_format", "-show_streams", output]))
                self.assertAlmostEqual(float(info["format"]["duration"]), 4, delta=0.2)
                self.assertEqual([s["codec_name"] for s in info["streams"]], ["h264", "aac"])
                with self.request(path + "/download", headers={"Range": "bytes=32-63"}) as response:
                    self.assertEqual(response.status, 206)
                    self.assertEqual(response.read(), data[32:64])
                with self.assertRaises(HTTPError) as err:
                    self.request(path + "/download", headers={"Range": f"bytes={len(data)}-"})
                self.assertEqual(err.exception.code, 416)
                err.exception.close()
                bad = self.api(TASKS, dict(body, segment_ids=["0", "2"]))
                self.assertEqual(bad["segment_ids"], ["2", "0"])
                failure = self.wait_status(TASKS + "/" + bad["id"], "failed")
                self.assertIn("分辨率", failure["error_message"])
                self.api(path + "/delete", {})
                self.assertFalse((self.work / "exports" / task["id"]).exists())
                timed = dict(device_id="test", file_name="时间段", start_time=1700000601, end_time=1700000660)
                for invalid in [dict(timed, end_time=1700000601),
                                dict(timed, segment_ids=["0", "1"])]:
                    with self.assertRaises(HTTPError) as err:
                        self.api(TASKS, invalid)
                    err.exception.close()
                expiring = self.api(TASKS, timed)
                self.assertEqual(expiring["segment_ids"], [])
                path = TASKS + "/" + expiring["id"]
                completed = self.wait_status(path, "completed")
                self.assertEqual(completed["segment_ids"], ["1"])
                missing = self.api(TASKS, dict(timed, start_time=1700000602))
                self.wait_status(TASKS + "/" + missing["id"], "failed")
            # Advance the stored deadline while the server is stopped.
            with closing(sqlite3.connect(self.db_path)) as db:
                completed["expires_at"] = 1
                db.execute("UPDATE record_merge_tasks SET expires_at=1, snapshot=? WHERE id=?",
                           (json.dumps(completed), completed["id"]))
                db.commit()
            with self.server():
                expired = self.wait_status(path, "expired")
                self.assertIsNone(expired["download_url"])
                self.assertFalse((self.work / "exports" / completed["id"]).exists())
                self.assertEqual(len(list(self.work.glob("*.ts"))), 3)

    def test_timed_merge_skips_missing_segment_files(self):
        with tempfile.TemporaryDirectory() as folder:
            self.work = Path(folder)
            with self.server():
                pass
            self.seed()
            now = int(time.time())
            with closing(sqlite3.connect(self.db_path)) as db:
                db.execute("""INSERT INTO record_segments
                    (id,stream,start_time,duration,file_size,file_path,create_time,update_time)
                    VALUES ('ghost','test',?,4,1024,?,'2026-01-01T00:00:00Z','2026-01-01T00:00:00Z'),
                           ('ghost-ready','test',1700000600,4,1024,?,'2026-01-01T00:00:00Z','2026-01-01T00:00:00Z')""",
                           (now - 6, str(self.work / "missing-wait.ts"), str(self.work / "missing-ready.ts")))
                db.commit()
            with self.server():
                ready = self.api(TASKS, dict(device_id="test", file_name="缺片跳过", start_time=1700000600, end_time=1700000602))
                completed = self.wait_status(TASKS + "/" + ready["id"], "completed")
                self.assertEqual(completed["segment_ids"], ["1"])
                waiting = self.api(TASKS, dict(device_id="test", file_name="缺片等待", start_time=now - 10, end_time=now - 3))
                self.wait_status(TASKS + "/" + waiting["id"], "waiting")
                time.sleep(0.2)
                self.assertEqual(self.api(TASKS + "/" + waiting["id"])["status"], "waiting")


if __name__ == "__main__":
    unittest.main()
