"""Run after make build with the default NVR and ZLM ports free."""

import json
import os
import shutil
import signal
import sqlite3
import subprocess
import tempfile
import time
import unittest
from contextlib import closing
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


class RecordingShutdownTest(unittest.TestCase):
    def run_server(self, work, ready, args):
        log = work / "nvr.log"
        env = dict(os.environ, NVR_GB_ENABLE="0")
        env.pop("NVR_DATA_DIR", None)
        env.pop("NVR_DB_DIR", None)
        env.pop("NVR_LOG_DIR", None)
        if args:
            env["NVR_LOG_DIR"] = str(work / "custom logs")
            env["NVR_DB_DIR"] = str(work / "database")
            env["NVR_DATA_DIR"] = str(work / "overridden")
        with log.open("w") as out:
            # The copied binary no longer has the build tree's relative rpaths.
            for key in ("DYLD_LIBRARY_PATH", "LD_LIBRARY_PATH"):
                env[key] = os.pathsep.join(filter(None, [
                    str(ROOT / "zlm/lib"), str(ROOT / "ffmpeg/lib"),
                    str(ROOT / "target/debug/deps"), env.get(key),
                ]))
            proc = subprocess.Popen(
                [work / "app/nvr", *args],
                cwd=work,
                env=env,
                stdout=out,
                stderr=subprocess.STDOUT,
            )
            try:
                for _ in range(200):
                    if proc.poll() is not None:
                        self.fail(log.read_text())
                    if ready in log.read_text():
                        break
                    time.sleep(0.05)
                else:
                    self.fail(log.read_text())
                proc.send_signal(signal.SIGINT)
                self.assertEqual(proc.wait(timeout=10), 0, log.read_text())
            finally:
                if proc.poll() is None:
                    proc.kill()
                    proc.wait()

    def test_database_cannot_overlap_or_replace_legacy_storage(self):
        with tempfile.TemporaryDirectory() as folder:
            work = Path(folder)
            media = work / "media"
            media.mkdir()
            for db_dir, error in [(media / "db", "must be outside"), (work, "Legacy SQLite")]:
                if db_dir == work:
                    (media / "nvr.db").write_bytes(b"original")
                result = subprocess.run(
                    [ROOT / "target/debug/nvr"], cwd=work, timeout=10,
                    env=dict(os.environ, NVR_DATA_DIR=str(media), NVR_DB_DIR=str(db_dir), NVR_LOG_DIR=str(work / "logs"),
                             NVR_STORAGE_CLEANUP="1", RUST_LOG="info"),
                    capture_output=True, text=True,
                )
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(error, result.stdout + result.stderr)
                self.assertFalse((db_dir / "nvr.db").exists())
            self.assertEqual((media / "nvr.db").read_bytes(), b"original")

    def test_short_recording_is_indexed_on_shutdown(self):
        self.check_archive([], "app", "data/records")

    def test_data_dir_flag_overrides_environment(self):
        self.check_archive(["--data-dir", "persistent data"], "database", "persistent data/records")

    def check_archive(self, args, database_dir, archive):
        with tempfile.TemporaryDirectory() as folder:
            work = Path(folder).resolve()
            (work / "app").mkdir()
            shutil.copy2(ROOT / "target/debug/nvr", work / "app/nvr")
            self.assertFalse((work / archive).exists())
            self.run_server(work, "record cleanup: worker started", args)
            self.assertTrue((work / archive).is_dir(), "create archive before any device records")
            log_dir = work / ("custom logs" if args else "app/logs")
            self.assertIn("SQLite database:", (log_dir / "nvr.log").read_text())
            self.assertTrue((work / database_dir / "nvr.db").is_file())
            if args:
                self.assertFalse(list((work / "persistent data").glob("nvr.db*")))
                self.assertFalse((work / "nvr.db").exists())
                self.assertFalse((work / "overridden").exists())
            # The five-second file ends before the first 60-second HLS boundary.
            device = {
                "id": "tail",
                "name": "tail",
                "input_type": "file",
                "record": True,
                "input_value": str(ROOT / "e2e/test.mp4"),
                "description": "",
                "created_at": "2026-01-01T00:00:00Z",
                "updated_at": "2026-01-01T00:00:00Z",
            }
            with closing(sqlite3.connect(work / database_dir / "nvr.db")) as db:
                db.execute(
                    "INSERT INTO kvs(module,key,sub_key,value) VALUES('device','tail','',?)",
                    (json.dumps(device),),
                )
                db.commit()
            self.run_server(work, "Pipe: output ended", args)
            with closing(sqlite3.connect(work / database_dir / "nvr.db")) as db:
                rows = db.execute(
                    "SELECT file_path,video_codec FROM record_segments WHERE stream='tail'"
                ).fetchall()
            files = list((work / archive / "tail").rglob("*.ts"))
            log = (work / "nvr.log").read_text()
            self.assertEqual(len(files), 1, log)
            self.assertEqual(rows, [(str(files[0]), "h264")], log)


if __name__ == "__main__":
    unittest.main()
