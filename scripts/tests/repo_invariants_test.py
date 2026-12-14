import hashlib
import os
import pathlib
import re
import tomllib
import unittest

ROOT = pathlib.Path(__file__).resolve().parents[2]

IGNORED_DIRS = {
    "target",
    ".git",
    ".cache",
    "third_party",
    "ffmpeg",
    "zlm",
    "node_modules",
    "dist",
}

RELEASED_MIGRATIONS = {
    "20260210_init.sql": "a76982925aef757f68efc24a030234516485a722afd57d6683bd48e131eafc8d",
    "20260317_record_segment.sql": "533a39f61474cce306b41896aa113c53f43ded938351c308f30dddf429f8d541",
    "20260702_transport.sql": "93c36d73875760c0173355a68751d848f19ddb189a29b8dfae144597db50aa82",
}

GRANDFATHERED_INLINE_TEST_PREFIXES = (
    "crates/gb28181/",
    "crates/xiaomi/",
    "examples/dummy-camera/",
)
GRANDFATHERED_INLINE_TEST_FILES = {
    "nvr/src/gb/config.rs",
    "nvr/src/gb/stream_map.rs",
}

GRANDFATHERED_UNDOCUMENTED_UNSAFE_FILES = {
    "crates/ffmpeg-bus/src/audio_mixer.rs",
    "crates/ffmpeg-bus/src/bus.rs",
    "crates/ffmpeg-bus/src/decoder.rs",
    "crates/ffmpeg-bus/src/encoder.rs",
    "crates/ffmpeg-bus/src/encoder_test.rs",
    "crates/ffmpeg-bus/src/frame.rs",
    "crates/ffmpeg-bus/src/input.rs",
    "crates/ffmpeg-bus/src/metadata.rs",
    "crates/ffmpeg-bus/src/output.rs",
    "crates/ffmpeg-bus/src/scaler.rs",
    "crates/ffmpeg-bus/src/stream.rs",
    "crates/nvr-recorder/src/info.rs",
    "nvr-db/src/migrations.rs",
    "nvr/src/gb/receiver.rs",
}


def iter_repo_files(suffixes):
    for dirpath, dirs, filenames in os.walk(ROOT):
        dirs[:] = sorted(d for d in dirs if d not in IGNORED_DIRS)
        dp = pathlib.Path(dirpath)
        for fname in sorted(filenames):
            p = dp / fname
            if p.suffix in suffixes:
                yield p.relative_to(ROOT), p


def load_member_toml(member):
    return tomllib.loads((ROOT / member / "Cargo.toml").read_text())


def dep_names(manifest):
    names = set()
    for sec in ("dependencies", "dev-dependencies", "build-dependencies"):
        names.update(manifest.get(sec, {}).keys())
    return names


class RepoInvariantsTest(unittest.TestCase):
    def test_crate_dependency_direction(self):
        root_manifest = tomllib.loads((ROOT / "Cargo.toml").read_text())
        members = root_manifest["workspace"]["members"]
        lower_layers = [
            m for m in members
            if m.startswith("crates/") or m in ("nvr-db", "nvr-dashboard")
        ]
        for member in lower_layers:
            deps = dep_names(load_member_toml(member))
            self.assertNotIn("nvr", deps, f"{member} must not depend on top-level nvr")

        core_deps = dep_names(load_member_toml("crates/media-pipe-core"))
        self.assertFalse(
            core_deps & {"rszlm", "media-pipe-zlm", "nvr"},
            f"crates/media-pipe-core must stay ZLM-free: {core_deps}",
        )

        leaf_crates = [
            "crates/gb28181",
            "crates/nvr-onvif",
            "crates/nvr-detect",
            "crates/nvr-asr",
            "crates/nvr-tts",
            "crates/nvr-rkllm",
            "crates/nvr-hdmiout",
            "crates/nvr-yt-dlp",
            "crates/xiaomi",
        ]
        for crate in leaf_crates:
            deps = dep_names(load_member_toml(crate))
            forbidden = deps & {"rszlm", "media-pipe-zlm", "nvr"}
            self.assertFalse(forbidden, f"{crate} must not depend on {forbidden}")

        db_deps = dep_names(load_member_toml("nvr-db"))
        forbidden_db = db_deps & {
            "ffmpeg-bus",
            "ffmpeg-next",
            "rszlm",
            "media-pipe-core",
            "media-pipe-zlm",
            "nvr",
        }
        self.assertFalse(forbidden_db, f"nvr-db must not depend on media crates: {forbidden_db}")

    def test_workspace_dependency_hygiene(self):
        root_manifest = tomllib.loads((ROOT / "Cargo.toml").read_text())
        ws_deps = set(root_manifest["workspace"]["dependencies"].keys())
        members = root_manifest["workspace"]["members"]

        duplicate_runtimes = {"async-std", "smol"}
        duplicate_http = {"surf", "isahc"}

        for member in members:
            manifest = load_member_toml(member)
            for sec in ("dependencies", "dev-dependencies", "build-dependencies"):
                sec_deps = manifest.get(sec, {})
                for name, spec in sec_deps.items():
                    self.assertNotIn(name, duplicate_runtimes, f"{member} introduces duplicate runtime {name}")
                    self.assertNotIn(name, duplicate_http, f"{member} introduces duplicate HTTP client {name}")
                    if name in ws_deps:
                        self.assertTrue(
                            isinstance(spec, dict) and spec.get("workspace") is True,
                            f"{member} [{sec}] {name} must use `workspace = true`",
                        )

    def test_sqlite_migrations_naming_registered_and_immutable(self):
        mig_dir = ROOT / "nvr-db" / "migrations"
        sql_files = sorted(mig_dir.glob("*.sql"))
        self.assertTrue(sql_files, "nvr-db/migrations must contain migration files")

        # migrations.rs embeds the entire `migrations/` directory via rust-embed
        migrations_rs = (ROOT / "nvr-db" / "src" / "migrations.rs").read_text()
        self.assertIn('#[folder = "migrations/"]', migrations_rs)

        for sql_file in sql_files:
            self.assertRegex(
                sql_file.name,
                r"^\d{8}_[a-z0-9_]+\.sql$",
                f"Invalid migration filename: {sql_file.name}",
            )
            if sql_file.name in RELEASED_MIGRATIONS:
                digest = hashlib.sha256(sql_file.read_bytes()).hexdigest()
                self.assertEqual(
                    digest,
                    RELEASED_MIGRATIONS[sql_file.name],
                    f"Released migration {sql_file.name} was modified; add a new migration file instead",
                )

    def test_nvr_module_layout(self):
        src = ROOT / "nvr" / "src"
        self.assertEqual(sorted(p.name for p in src.glob("*.rs")), ["main.rs"])
        for module in re.findall(r"^mod (\w+);", (src / "main.rs").read_text(), re.M):
            self.assertTrue((src / module / "mod.rs").is_file(), module)

    def test_startup_and_teardown_order(self):
        main_rs = (ROOT / "nvr" / "src" / "main.rs").read_text()
        idx_detect = main_rs.find("DetectHub::init")
        idx_zlm = main_rs.find("zlm::server::start_zlm_server")
        idx_gb = main_rs.find("crate::gb::init")
        idx_pipes = main_rs.find("crate::init::device::init_device_pipes")
        self.assertNotEqual(idx_detect, -1)
        self.assertNotEqual(idx_zlm, -1)
        self.assertNotEqual(idx_gb, -1)
        self.assertNotEqual(idx_pipes, -1)
        self.assertLess(idx_detect, idx_pipes, "DetectHub::init must precede init_device_pipes")
        self.assertLess(idx_zlm, idx_gb, "start_zlm_server must precede gb::init")
        self.assertLess(idx_gb, idx_pipes, "gb::init must precede init_device_pipes")

        idx_merge = main_rs.index("record_merge::spawn_worker")
        self.assertLess(idx_pipes, idx_merge)
        self.assertLess(idx_merge, main_rs.index("cleanup::spawn_worker"))
        teardown_idx = main_rs.find("let teardown = async")
        self.assertNotEqual(teardown_idx, -1)
        teardown_block = main_rs[teardown_idx:]
        idx_mgr = teardown_block.find("crate::manager::shutdown().await")
        idx_stop_all = teardown_block.find("crate::zlm::server::stop_all")
        self.assertNotEqual(idx_mgr, -1)
        self.assertNotEqual(idx_stop_all, -1)
        for producer in (
            "crate::program::shutdown().await",
            "crate::compositor::shutdown().await",
            "crate::audiomixer::shutdown().await",
            "crate::gb::shutdown().await",
            "plugins.shutdown().await",
            "storage_worker.await",
            "merge_worker.await",
        ):
            idx_prod = teardown_block.find(producer)
            self.assertNotEqual(idx_prod, -1, f"Missing {producer} in teardown")
            self.assertLess(idx_prod, idx_mgr, f"{producer} must stop before manager::shutdown")
        self.assertLess(idx_mgr, idx_stop_all, "manager::shutdown must run before zlm::server::stop_all")
        self.assertIn("tokio::time::timeout(", teardown_block)

    def test_api_router_auth_and_exempt_paths(self):
        api_rs = (ROOT / "nvr" / "src" / "api" / "mod.rs").read_text()
        self.assertIn("crate::auth::require_auth", api_rs)
        self.assertRegex(api_rs, r'\.nest\("/api",\s*api\)')

        auth_rs = (ROOT / "nvr" / "src" / "auth" / "mod.rs").read_text()
        m = re.search(r"const\s+EXEMPT_PATHS:\s*&\[&str\]\s*=\s*&\[([^\]]*)\]", auth_rs)
        self.assertIsNotNone(m, "EXEMPT_PATHS constant missing in nvr/src/auth/mod.rs")
        paths = re.findall(r'"([^"]+)"', m.group(1))
        self.assertEqual(paths, ["/user/login"])

    def test_rust_test_file_placement(self):
        violations = []
        for rel, p in iter_repo_files({".rs"}):
            rel_str = rel.as_posix()
            if rel_str in GRANDFATHERED_INLINE_TEST_FILES:
                continue
            if any(rel_str.startswith(prefix) for prefix in GRANDFATHERED_INLINE_TEST_PREFIXES):
                continue
            text = p.read_text(errors="ignore")
            if re.search(r"mod\s+tests\s*\{", text):
                violations.append(rel_str)
        self.assertEqual(violations, [], f"Use sibling <module>_test.rs instead of inline mod tests: {violations}")

    def test_no_new_undocumented_unsafe_blocks(self):
        violations = []
        for rel, p in iter_repo_files({".rs"}):
            rel_str = rel.as_posix()
            if rel_str in GRANDFATHERED_UNDOCUMENTED_UNSAFE_FILES:
                continue
            lines = p.read_text(errors="ignore").splitlines()
            for i, line in enumerate(lines):
                if re.search(r"\bunsafe\s*(\{|impl|fn)", line):
                    ctx = "\n".join(lines[max(0, i - 4) : i + 1])
                    if "SAFETY:" not in ctx:
                        violations.append(f"{rel_str}:{i + 1}")
        self.assertEqual(violations, [], f"Undocumented unsafe blocks without SAFETY: comment: {violations}")

    def test_gitignore_and_no_committed_secrets(self):
        gitignore = (ROOT / ".gitignore").read_text()
        for entry in (".env", "dev-env.local.md"):
            self.assertRegex(
                gitignore,
                rf"(?m)^/?{re.escape(entry)}$",
                f"{entry} must be in .gitignore",
            )

        pem_re = re.compile(r"-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----")
        bearer_re = re.compile(r"Authorization:\s*Bearer\s+[A-Za-z0-9._-]{24,}")
        violations = []
        for rel, p in iter_repo_files({".rs", ".ts", ".vue", ".py", ".sh", ".rest", ".toml", ".yml", ".yaml", ".json"}):
            text = p.read_text(errors="ignore")
            if pem_re.search(text) or bearer_re.search(text):
                violations.append(rel.as_posix())
        self.assertEqual(violations, [], f"Potential secret material in tracked files: {violations}")

    def test_dashboard_card_theme_invariants(self):
        src_dir = ROOT / "nvr-dashboard" / "app" / "src"
        legacy_unoutlined_secondary = {
            "nvr-dashboard/app/src/views/HomeView.vue",
            "nvr-dashboard/app/src/views/AudioMixerView.vue",
            "nvr-dashboard/app/src/components/device-input/OnvifInputSettings.vue",
        }
        violations = []
        for p in sorted(src_dir.rglob("*.vue")):
            rel = p.relative_to(ROOT).as_posix()
            txt = p.read_text(errors="ignore")
            for card in re.findall(r"<Card\b.*?</Card>", txt, re.S):
                open_tag = re.match(r"<Card\b[^>]*>", card)
                if open_tag and "data-card" not in open_tag.group(0):
                    violations.append(f"{rel}: <Card> must include `data-card` class")
                if "#title" in card:
                    violations.append(f"{rel}: use `<template #header>` instead of `#title`")
            if rel not in legacy_unoutlined_secondary:
                for btn in re.findall(r"<Button\b[^>]*>", txt, re.S):
                    if 'severity="secondary"' in btn and "outlined" not in btn and "text" not in btn:
                        violations.append(f"{rel}: secondary <Button> must specify `outlined` or `text`")
        self.assertEqual(violations, [], f"Dashboard card theme violations: {violations}")


if __name__ == "__main__":
    unittest.main()
