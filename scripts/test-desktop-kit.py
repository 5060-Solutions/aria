"""The release installer must fail before building from mismatched inputs."""

import importlib.util
import json
import os
import tempfile
import unittest
import zipfile
from pathlib import Path
from unittest import mock

SPEC = importlib.util.spec_from_file_location(
    "desktop_kit", Path(__file__).with_name("desktop-kit.py")
)
kit = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(kit)


class KitTests(unittest.TestCase):
    def test_msvc_only_compiles_the_probe(self):
        with (
            mock.patch.object(kit, "sha_file", return_value="digest"),
            mock.patch.object(kit.shutil, "copyfile"),
            mock.patch.object(kit.subprocess, "run") as run,
        ):
            run.return_value.returncode = 0
            kit.check_link(Path("kit"), "x86_64-pc-windows-msvc", "digest")
            command = run.call_args_list[0].args[0]
            compiler = command[: command.index("/link")]
            linker = command[command.index("/link") + 1 :]
            self.assertIn("probe.c", compiler)
            self.assertFalse(any(arg.endswith(".lib") for arg in compiler))
            self.assertTrue(any(arg.endswith("aria_voice_v1.lib") for arg in linker))
            self.assertIn("/WX", compiler)
            self.assertIn("/WX", linker)

    def test_identity_is_independent_of_windows_code_page(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            stage = root / "kit"
            config = Path("src-tauri/tauri.conf.json")
            for base in (root, stage):
                (base / config).parent.mkdir(parents=True)
            (stage / "dist").mkdir()
            (stage / "dist/app.js").write_bytes(
                b"sip_voice_ai_status sip_voice_ai_set voice_model_info"
            )
            data = {
                "bundle": {"copyright": "© Aria"},
                "build": {"beforeBuildCommand": "pnpm build"},
                "identifier": "com.example.aria",
            }
            (root / config).write_bytes(json.dumps(data).encode())
            data["build"]["beforeBuildCommand"] = None
            (stage / config).write_bytes(json.dumps(data, ensure_ascii=False).encode())
            read = Path.read_text

            def windows_text(path, encoding=None):
                return read(path, encoding=encoding or "cp1252")

            with (
                mock.patch.object(kit, "ROOT", root),
                mock.patch.object(Path, "read_text", windows_text),
            ):
                kit.check_identity(stage)
                data["identifier"] = "com.example.changed"
                (stage / config).write_bytes(json.dumps(data).encode())
                with self.assertRaisesRegex(kit.Rejected, "identity"):
                    kit.check_identity(stage)

    def test_no_source_maps_scripts_or_build_config(self):
        for name in (
            "../output",
            "./dist/main.js",
            "dist/path/../escape.js",
            "dist/hidden/.key.js",
            "dist/x.tsx",
            "dist/main.js.map",
            "src-tauri/keys/info.json",
            "src/index.js",
            "src-tauri/build.rs",
            ".github/workflows/ci.yml",
            "dist\\evil.js",
            "src-tauri/voice-kit/.cargo/config.toml",
            "src-tauri/voice-kit/target/lib.a",
        ):
            self.assertFalse(kit.valid_name(name), name)
        for name in (
            "dist/index.html",
            "dist/assets/controls-123.js",
            "src-tauri/src/sip/voice.rs",
            "src-tauri/voice-kit/sdk/x86_64-pc-windows-msvc/voice.lib",
        ):
            self.assertTrue(kit.valid_name(name), name)

    def test_wrong_host_is_rejected(self):
        lock = {
            "format": 1,
            "version": json.loads((kit.ROOT / "package.json").read_text())["version"],
            "source": "0" * 64,
        }
        with (
            mock.patch.object(kit, "git", side_effect=[b"", b"different source"]),
            self.assertRaisesRegex(kit.Rejected, "different app source"),
        ):
            kit.check_host(lock)

    def test_untrusted_urls_are_never_opened_or_logged(self):
        for url in (
            "http://release-assets.githubusercontent.com/github-production-release-asset/a?s=SECRET",
            "https://example.org/a?token=SECRET",
            "https://release-assets.githubusercontent.com@example.org/a?token=SECRET",
        ):
            with (
                mock.patch.dict(os.environ, {"ARIA_VOICE_KIT_URL": url}),
                mock.patch.object(kit.urllib.request, "build_opener") as opener,
            ):
                with self.assertRaises(kit.Rejected) as caught:
                    kit.download(Path("unused"), {})
                self.assertNotIn("SECRET", str(caught.exception))
                opener.assert_not_called()

    def test_integrity_before_extraction_and_case_collisions(self):
        with tempfile.TemporaryDirectory() as folder:
            work = Path(folder)
            path = work / "kit.zip"
            with zipfile.ZipFile(path, "w") as archive:
                archive.writestr("kit.json", "{}")
                archive.writestr("dist/index.html", "")
                archive.writestr("dist/INDEX.html", "")
            lock = {"size": path.stat().st_size, "sha256": "0" * 64}
            with self.assertRaisesRegex(kit.Rejected, "digest mismatch"):
                kit.unpack(path, lock, work / "dest", kit.TARGETS)
            lock["sha256"] = kit.sha_file(path)
            with self.assertRaisesRegex(kit.Rejected, "Duplicate"):
                kit.unpack(path, lock, work / "dest", kit.TARGETS)
            self.assertFalse((work / "dest").exists())

    def test_universal_requires_two_slices(self):
        self.assertEqual(
            kit.selected(kit.UNIVERSAL), ("aarch64-apple-darwin", "x86_64-apple-darwin")
        )
        for target in kit.TARGETS:
            self.assertEqual(kit.selected(target), (target,))


if __name__ == "__main__":
    unittest.main()
