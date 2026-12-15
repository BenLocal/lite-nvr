"""Run the real packaging entry point with tiny SDKs and fake external builders."""

import os
import subprocess
import tarfile
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]


class PackageTest(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        for name in [
            "scripts/package-linux.sh",
            "scripts/package-cache.py",
            "scripts/Dockerfile.cross-native",
            "scripts/cross-pre-build.sh",
            "packaging/common/start.sh",
        ]:
            self.write(name, (ROOT / name).read_text())
            (self.root / name).chmod((ROOT / name).stat().st_mode)
        self.write("nvr/Cargo.toml", 'version = "0.1.0"\n')
        self.write("Cargo.lock", 'name = "sherpa-onnx-sys"\nversion = "1.13.3"\n')
        self.write("LICENSE", "license")
        self.write("Makefile", "plugin-example:\n\t@true\n")
        self.write("target/plugin-example/signal-level.wasm", "signal")
        self.write("target/plugin-example/inference.wasm", "inference")
        self.write("target/plugin-example/private.wasm", "excluded")
        self.write("fake/bin/wasm-tools", "#!/bin/sh\nexit 0\n")
        (self.root / "fake/bin/wasm-tools").chmod(0o755)
        self.write("nvr-dashboard/app/package.json", "{}")
        self.write("nvr-dashboard/app/package-lock.json", "{}")
        self.write("nvr-dashboard/app/src/main.ts", "first")
        self.write("scripts/download-rockchip-ffmpeg.sh", "exit 0\n")
        self.write("scripts/download_sherpa_onnx_libs.sh", "exit 0\n")
        self.write("scripts/with-rockchip-patch.sh", '"$@"\n')
        for arch in ["amd64", "arm64", "rockchip"]:
            self.write(
                f"target/cross-deps/{arch}/zlm/.release", "autobuild-2026-11-23\n"
            )
            for file in [
                "ffmpeg/include/libavcodec/avcodec.h",
                "ffmpeg/bin/ffmpeg",
                "zlm/lib/libmk_api.so",
                "onnxruntime/lib/libonnxruntime.so",
                "onnxruntime/LICENSE",
            ]:
                self.write(f"target/cross-deps/{arch}/{file}", arch + file)
            (
                self.root
                / f"target/cross-deps/{arch}/onnxruntime/lib/libonnxruntime.so.1"
            ).symlink_to("libonnxruntime.so")
        self.write(
            "fake/bin/tool",
            """#!/usr/bin/env python3
import os, pathlib, sys
name=pathlib.Path(sys.argv[0]).name
args=sys.argv[1:]
with open('calls', 'a') as log: log.write(name+' '+' '.join(args)+'\\n')
if name=='cross':
    target=args[args.index('--target')+1]
    output=pathlib.Path(args[args.index('--target-dir')+1])/target/'release/nvr'
    output.parent.mkdir(parents=True,exist_ok=True)
    content=pathlib.Path('nvr-dashboard/app/src/main.ts').read_text()+str(output)
    if not output.exists() or output.read_text()!=content: output.write_text(content)
elif name=='docker' and args[:2]==['image','inspect']:
    if '--format' in args:
        print('sha256:image1')
    else:
        img = args[-1]
        built = pathlib.Path('.built_images')
        if not built.exists() or img not in built.read_text().splitlines():
            sys.exit(1)
elif name=='docker' and args[0]=='build':
    built = pathlib.Path('.built_images')
    existing = built.read_text().splitlines() if built.exists() else []
    for i, a in enumerate(args):
        if a == '-t' and i + 1 < len(args):
            existing.append(args[i + 1])
    built.write_text('\\n'.join(existing) + '\\n')
elif name=='docker' and args[0]=='run':
    if '/project/scripts/bundle-linux-runtime.sh' in args: sys.exit(0)
    volume=args[args.index('-v')+1].split(':')[0]
    for lib in ['libstdc++.so.6','libgcc_s.so.1','libgomp.so.1']:
        pathlib.Path(volume,lib).write_text('runtime')
""",
        )
        # npm runs in a different directory, so give it a separate stub.
        self.write(
            "fake/bin/npm",
            """#!/usr/bin/env python3
from pathlib import Path
import sys
with open('../../calls','a') as log: log.write('npm '+' '.join(sys.argv[1:])+'\\n')
if sys.argv[1]=='ci': Path('node_modules').mkdir(exist_ok=True)
else:
    Path('dist').mkdir(exist_ok=True)
    Path('dist/index.html').write_text(Path('src/main.ts').read_text())
""",
        )
        for name in ["cross", "docker"]:
            (self.root / f"fake/bin/{name}").symlink_to("tool")
        for name in ["tool", "npm"]:
            (self.root / f"fake/bin/{name}").chmod(0o755)
        self.env = os.environ.copy()
        for key in list(self.env):
            if key.startswith("CROSS_") or key in [
                "APT_MIRROR",
                "FORCE_REBUILD",
                "FORCE_REBUILD_IMAGE",
                "PACKAGE_ARCHIVE",
            ]:
                self.env.pop(key)
        self.env["PATH"] = str(self.root / "fake/bin") + os.pathsep + self.env["PATH"]
        self.env["CARGO_HOME"] = str(self.root / "fake")

    def write(self, name, content):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(content)

    def run_package(self, archive=False, offline=False, force_rebuild_image=False):
        env = dict(
            self.env,
            PACKAGE_ARCHIVE="1" if archive else "0",
            PACKAGE_OFFLINE="1" if offline else "0",
            FORCE_REBUILD_IMAGE="1" if force_rebuild_image else "0",
        )
        result = subprocess.run(
            ["bash", "scripts/package-linux.sh", "amd64", "arm64", "rockchip"],
            check=False,
            cwd=self.root,
            env=env,
            capture_output=True,
            text=True,
        )
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        return result.stdout

    def test_hot_update_preserves_files_and_skips_frontend_and_runtime(self):
        self.run_package()
        times = {
            path: path.lstat().st_mtime_ns
            for path in (self.root / "dist").rglob("*")
            if not path.is_dir()
        }
        self.run_package()
        self.assertEqual(times, {path: path.lstat().st_mtime_ns for path in times})
        calls = (self.root / "calls").read_text()
        self.assertEqual(calls.count("docker run "), 3)
        self.assertEqual(calls.count("npm ci"), 1)
        self.assertEqual(calls.count("npm run build"), 1)
        self.assertFalse(list((self.root / "dist").glob("*.tar.gz")))
        for arch in ["amd64", "arm64", "rockchip"]:
            self.assertIn("--target-dir target/package/" + arch, calls)

    def test_source_and_sdk_changes_update_only_changed_files(self):
        self.run_package()
        package = self.root / "dist/lite-nvr-0.1.0-linux-arm64-rockchip"
        sdk_time = (package / "ffmpeg/bin/ffmpeg").stat().st_mtime_ns
        self.write("nvr-dashboard/app/src/main.ts", "updated")
        self.run_package()
        self.assertTrue((package / "bin/nvr").read_text().startswith("updated"))
        self.assertEqual(sdk_time, (package / "ffmpeg/bin/ffmpeg").stat().st_mtime_ns)
        source = self.root / "target/cross-deps/rockchip/ffmpeg/bin/ffmpeg"
        source.unlink()
        self.run_package()
        self.assertFalse((package / "ffmpeg/bin/ffmpeg").exists())
        self.assertTrue((package / "lib/libonnxruntime.so.1").is_symlink())
        self.assertEqual((self.root / "calls").read_text().count("npm ci"), 1)

    def test_lock_change_and_missing_frontend_output(self):
        self.run_package()
        self.write("nvr-dashboard/app/package-lock.json", '{"changed": true}')
        self.run_package()
        (self.root / "nvr-dashboard/app/dist/index.html").unlink()
        self.run_package()
        calls = (self.root / "calls").read_text()
        self.assertEqual(calls.count("npm ci"), 2)
        self.assertEqual(calls.count("npm run build"), 3)

    def test_missing_runtime_and_modified_destination_are_repaired(self):
        self.run_package()
        runtime = self.root / "target/cross-deps/runtime-rockchip/libgomp.so.1"
        runtime.unlink()
        package = self.root / "dist/lite-nvr-0.1.0-linux-arm64-rockchip"
        (package / "bin/nvr").write_text("corrupted")
        (package / "lib/obsolete.so").write_text("obsolete")
        self.run_package()
        self.assertTrue(runtime.is_file())
        self.assertFalse((package / "lib/obsolete.so").exists())
        self.assertNotEqual((package / "bin/nvr").read_text(), "corrupted")

    def test_optional_archive_is_cached_and_invalidated(self):
        self.run_package(archive=True)
        archive = self.root / "dist/lite-nvr-0.1.0-linux-arm64-rockchip.tar.gz"
        before = archive.stat().st_mtime_ns
        self.run_package(archive=True)
        self.assertEqual(before, archive.stat().st_mtime_ns)
        self.write("plugins/custom.wasm", "custom")
        self.write("target/plugin-example/inference.wasm", "updated")
        self.run_package(archive=True)
        for path in (self.root / "dist").glob("*.tar.gz"):
            with tarfile.open(path) as package:
                files = {Path(n).name: package.extractfile(n).read() for n in package.getnames()
                         if n.endswith(".wasm")}
                self.assertEqual(files, {"signal-level.wasm": b"signal", "inference.wasm": b"updated", "custom.wasm": b"custom"})
        before = archive.stat().st_mtime_ns
        self.write("target/cross-deps/rockchip/onnxruntime/LICENSE", "new license")
        self.run_package(archive=True)
        self.assertNotEqual(before, archive.stat().st_mtime_ns)
        self.assertTrue((self.root / "dist/SHA256SUMS").is_file())

    def test_offline_runtime_is_archived_without_models_or_yt_dlp(self):
        self.write("scripts/bundle-linux-runtime.sh", "exit 0\n")
        self.write(
            "scripts/download-package-extras.py",
            """
import pathlib, sys
root = pathlib.Path('target/cross-deps/offline') / sys.argv[1]
(root / 'lib').mkdir(parents=True, exist_ok=True)
(root / 'licenses').mkdir(exist_ok=True)
(root / 'lib/libruntime.so').write_text('runtime')
(root / 'licenses/runtime.txt').write_text('license')
(root / 'DEPENDENCIES.json').write_text('[]')
(root / 'model.onnx').write_text('not for distribution')
""",
        )
        self.run_package(offline=True)
        staging = "dist/lite-nvr-0.1.0-linux-arm64-rockchip"
        for name in ["model.onnx", "nvr.db", ".env", "bin/yt-dlp"]:
            self.write(f"{staging}/{name}", "not for distribution")
        self.run_package(archive=True, offline=True)
        import tarfile

        archive = self.root / "dist/lite-nvr-0.1.0-linux-arm64-rockchip.tar.gz"
        with tarfile.open(archive) as package:
            files = package.getnames()
        self.assertTrue(any(name.endswith("/lib/libruntime.so") for name in files))
        self.assertTrue(any(name.endswith("/licenses/runtime.txt") for name in files))
        self.assertTrue(any(name.endswith("/DEPENDENCIES.json") for name in files))
        self.assertFalse(
            any(
                "yt-dlp" in name or name.endswith((".onnx", "/nvr.db", "/.env"))
                for name in files
            )
        )

    def test_platform_overlays_are_copied_and_archived(self):
        self.write("packaging/common/nvr.env", "RUST_LOG=info\n")
        self.write("packaging/common/conf/shared.txt", "shared")
        self.write("packaging/rockchip/nvr.env", "RUST_LOG=debug\n")
        self.write("packaging/rockchip/README.txt", "Rockchip note.\n")
        self.run_package(archive=True)
        rockchip = self.root / "dist/lite-nvr-0.1.0-linux-arm64-rockchip"
        amd64 = self.root / "dist/lite-nvr-0.1.0-linux-amd64-gnu"
        self.assertEqual((rockchip / "nvr.env").read_text(), "RUST_LOG=debug\n")
        self.assertEqual((amd64 / "nvr.env").read_text(), "RUST_LOG=info\n")
        self.assertEqual((amd64 / "conf/shared.txt").read_text(), "shared")
        self.assertTrue(
            (rockchip / "README.txt").read_text().endswith("\n\nRockchip note.\n")
        )
        self.assertNotIn("Rockchip note.", (amd64 / "README.txt").read_text())
        import tarfile

        archive = self.root / "dist/lite-nvr-0.1.0-linux-arm64-rockchip.tar.gz"
        with tarfile.open(archive) as package:
            files = package.getnames()
        package_name = "lite-nvr-0.1.0-linux-arm64-rockchip"
        self.assertIn(f"{package_name}/nvr.env", files)
        self.assertIn(f"{package_name}/conf/shared.txt", files)
        self.assertEqual(len(files), len(set(files)))
        before = archive.stat().st_mtime_ns
        self.write("packaging/rockchip/nvr.env", "RUST_LOG=trace\n")
        self.run_package(archive=True)
        self.assertNotEqual(before, archive.stat().st_mtime_ns)

    def test_native_image_is_reused_until_dockerfile_changes(self):
        self.run_package()
        self.assertEqual((self.root / "calls").read_text().count("docker build "), 1)
        self.run_package()
        self.assertEqual((self.root / "calls").read_text().count("docker build "), 1)
        self.write(
            "scripts/Dockerfile.cross-native",
            (self.root / "scripts/Dockerfile.cross-native").read_text()
            + "\n# changed\n",
        )
        self.run_package()
        self.assertEqual((self.root / "calls").read_text().count("docker build "), 2)
        self.run_package(force_rebuild_image=True)
        self.assertEqual((self.root / "calls").read_text().count("docker build "), 3)


if __name__ == "__main__":
    unittest.main()
