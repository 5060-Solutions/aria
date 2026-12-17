#!/usr/bin/env python3
"""Install a pinned distribution kit in a disposable release checkout.

Community builds do not need a kit or credentials. Only the official release
workflow runs this script. Never accept a mutable source checkout or an
unpinned archive. Never print the short-lived download URL.
"""

import argparse
import hashlib
import json
import os
import re
import shutil
import stat
import subprocess
import sys
import tempfile
import urllib.parse
import urllib.request
import zipfile
from pathlib import Path, PurePosixPath

ROOT = Path(__file__).resolve().parents[1]
LOCK = ROOT / "scripts/desktop-kit.lock.json"
TARGETS = (
    "aarch64-apple-darwin",
    "x86_64-apple-darwin",
    "x86_64-unknown-linux-gnu",
    "x86_64-pc-windows-msvc",
)
UNIVERSAL = "universal-apple-darwin"
SCOPE = (
    "src",
    "src-tauri",
    "public",
    "package.json",
    "pnpm-lock.yaml",
    "pnpm-workspace.yaml",
    "tsconfig.json",
    "tsconfig.node.json",
    "vite.config.ts",
    "index.html",
)
LIMIT = 800 * 1024 * 1024


class Rejected(Exception):
    pass


def require(ok, msg):
    if not ok:
        raise Rejected(msg)


def digest(data):
    return hashlib.sha256(data).hexdigest()


def sha_file(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def git(*args):
    return subprocess.check_output(["git", *args], cwd=ROOT)


def selected(target):
    return TARGETS[:2] if target == UNIVERSAL else (target,)


def check_host(lock):
    require(lock["format"] == 1, "Unknown kit format")
    require(
        json.loads((ROOT / "package.json").read_bytes())["version"] == lock["version"],
        "Release version and distribution kit differ",
    )
    require(
        not git("status", "--porcelain", "--", *SCOPE), "Host inputs have local changes"
    )
    require(
        digest(git("ls-tree", "-rz", "HEAD", "--", *SCOPE)) == lock["source"],
        "Kit was built for a different app source tree",
    )


class Direct(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args):
        raise Rejected("Unexpected download redirect")


def download(archive, lock):
    url = os.environ.pop("ARIA_VOICE_KIT_URL", "")
    try:
        parts = urllib.parse.urlsplit(url)
        require(
            parts.scheme == "https"
            and parts.netloc == "release-assets.githubusercontent.com"
            and parts.path.startswith("/github-production-release-asset/")
            and parts.query
            and not parts.fragment,
            "Expected a short-lived release asset URL",
        )
        with urllib.request.build_opener(Direct).open(url, timeout=120) as response:
            require(response.status == 200, "Kit unavailable")
            total = 0
            with archive.open("xb") as dest:
                while chunk := response.read(1024 * 1024):
                    total += len(chunk)
                    require(total <= lock["size"], "Archive larger than expected")
                    dest.write(chunk)
    except Exception:  # noqa: BLE001 -- keep every bearer URL out of logs
        # HTTP exceptions may contain a bearer URL. Drop the exception chain.
        raise Rejected(
            "Could not retrieve the distribution kit. Refresh the release asset URL."
        ) from None


def valid_name(name):
    path = PurePosixPath(name)
    if path.as_posix() != name or ".." in path.parts or path.is_absolute():
        return False
    if not re.fullmatch(r"[\w./-]+", name, re.ASCII) or any(
        part.startswith(".") or part.lower() in ("node_modules", "target", "keys")
        for part in path.parts
    ):
        return False
    if name.startswith("dist/"):
        return path.suffix in {".js", ".css", ".html", ".woff2", ".png", ".svg"}
    if name.startswith("src-tauri/voice-kit/"):
        return path.suffix in {
            ".rs",
            ".toml",
            ".json",
            ".onnx",
            ".a",
            ".lib",
            ".c",
            ".h",
        }
    if name.startswith("src-tauri/src/"):
        return path.suffix == ".rs"
    return name in {
        "src-tauri/Cargo.toml",
        "src-tauri/Cargo.lock",
        "src-tauri/tauri.conf.json",
    }


def unpack(archive, lock, stage, targets):
    require(
        archive.is_file()
        and not archive.is_symlink()
        and archive.stat().st_size == lock["size"]
        and sha_file(archive) == lock["sha256"],
        "Distribution kit digest mismatch",
    )
    with zipfile.ZipFile(archive) as z:
        items = z.infolist()
        require(
            len(items) <= 2048 and sum(p.file_size for p in items) <= LIMIT,
            "Kit exceeds bounds",
        )
        names = {p.filename.casefold() for p in items}
        require(
            len(names) == len(items) and "kit.json" in names,
            "Duplicate or missing kit entry",
        )
        info = json.loads(z.read("kit.json"))
        for key in ("format", "version", "source"):
            require(info[key] == lock[key], "Kit metadata mismatch")
        require(set(info["targets"]) == set(TARGETS), "Missing SDK target")
        require(
            set(z.namelist()) == set(info["files"]) | {"kit.json"},
            "Unexpected kit files",
        )
        required = {
            "dist/index.html",
            "src-tauri/Cargo.toml",
            "src-tauri/Cargo.lock",
            "src-tauri/tauri.conf.json",
            "src-tauri/voice-kit/models/yamnet.onnx",
        }
        require(required <= set(info["files"]), "Kit incomplete")
        for item in items:
            name = item.filename
            if name == "kit.json":
                continue
            require(
                valid_name(name) and not stat.S_ISLNK(item.external_attr >> 16),
                "Unsupported file in kit",
            )
            if (
                name.startswith("src-tauri/voice-kit/sdk/")
                and name.split("/")[3] not in targets
            ):
                continue
            dest = stage / name
            require(
                dest.resolve().is_relative_to(stage.resolve()), "File outside staging"
            )
            dest.parent.mkdir(parents=True, exist_ok=True)
            with z.open(item) as src, dest.open("xb") as out:
                shutil.copyfileobj(src, out)
            require(sha_file(dest) == info["files"][name], "Kit file integrity error")
    return info


def check_link(kit, target, expected):
    win = target.endswith("-msvc")
    lib = kit / "sdk" / target / ("aria_voice_v1.lib" if win else "libaria_voice_v1.a")
    require(sha_file(lib) == expected, "Wrong static library")
    bridge = kit / "integrations/voice-bridge"
    with tempfile.TemporaryDirectory() as tmp:
        folder = Path(tmp)
        shutil.copyfile(bridge / "tests/standalone.c", folder / "probe.c")
        shutil.copyfile(bridge / "include/aria_voice.h", folder / "aria_voice.h")
        exe = folder / ("probe.exe" if win else "probe")
        if win:
            command = [
                "cl.exe",
                "/nologo",
                "/std:c11",
                "/W4",
                "/WX",
                "/MD",
                "/I.",
                "probe.c",
                # Only probe.c is C source. Pass every archive directly to link.exe.
                "/link",
                "/WX",
                "/OUT:probe.exe",
                str(lib),
                "kernel32.lib",
                "ntdll.lib",
                "userenv.lib",
                "ws2_32.lib",
                "dbghelp.lib",
                "synchronization.lib",
                "bcrypt.lib",
                "advapi32.lib",
            ]
        else:
            command = ["cc", "-I.", "-std=c11", "-Wall", "-Wextra", "-Werror"]
            if target.endswith("-apple-darwin"):
                intel = target.startswith("x86_64")
                command += [
                    "-arch",
                    "x86_64" if intel else "arm64",
                    "-mmacosx-version-min=" + ("10.15" if intel else "11.0"),
                    "-Wl,-fatal_warnings",
                ]
                if intel:
                    command += ["-Wl,-segalign,0x10000"]
                libs = ["-liconv"]
            else:
                libs = ["-lm", "-ldl", "-lpthread"]
            command += ["probe.c", str(lib), *libs, "-o", str(exe)]
        result = subprocess.run(command, cwd=folder, check=False, capture_output=True)
        if result.returncode:
            # Show only link/compiler diagnostics, never private source lines.
            for line in (
                (result.stdout + result.stderr).decode(errors="replace").splitlines()
            ):
                if re.search(
                    r"\b(?:LNK|C)\d{4}\b|undefined reference|ld: |fatal error:", line
                ):
                    print(line[:240])
            raise Rejected("Native Voice link test failed")
        (folder / "empty").mkdir()
        result = subprocess.run(
            [exe, folder / "empty"],
            cwd=folder,
            check=False,
            capture_output=True,
            timeout=90,
        )
        require(result.returncode == 0, "Native Voice runtime probe failed")
        print(f"Native Voice audio probe passed on {target}")


def check_identity(stage):
    original = json.loads((ROOT / "src-tauri/tauri.conf.json").read_bytes())
    original["build"]["beforeBuildCommand"] = None
    actual = json.loads((stage / "src-tauri/tauri.conf.json").read_bytes())
    require(
        actual == original,
        "Kit changed the app identity, updater or bundle configuration",
    )
    js = b"\n".join(p.read_bytes() for p in (stage / "dist").rglob("*.js"))
    require(
        all(
            key in js
            for key in (
                b"sip_voice_ai_status",
                b"sip_voice_ai_set",
                b"voice_model_info",
            )
        )
        and b"sourceMappingURL=" not in js,
        "Compiled voice controls missing or invalid",
    )


def install(target, local=None):
    lock = json.loads(LOCK.read_bytes())
    check_host(lock)
    with tempfile.TemporaryDirectory() as folder:
        work = Path(folder)
        paths = selected(target)
        archive = local or (work / "desktop.zip")
        if not local:
            download(archive, lock)
        stage = work / "app"
        info = unpack(archive, lock, stage, paths)
        check_identity(stage)
        for triple in paths:
            check_link(stage / "src-tauri/voice-kit", triple, info["targets"][triple])
        require(
            not (ROOT / "src-tauri/voice-kit").exists(), "Use a fresh release checkout"
        )
        require(not (ROOT / "dist").exists(), "Use a clean frontend output folder")
        for item in stage.rglob("*"):
            dest = ROOT / item.relative_to(stage)
            require(
                not dest.is_symlink() and dest.resolve().is_relative_to(ROOT),
                "Unexpected output link",
            )
        shutil.copytree(stage, ROOT, dirs_exist_ok=True)
        print(f"Verified Aria {lock['version']} kit for {target}")


def verify_binary(target):
    build = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "src-tauri/target"))
    release = build / target / "release"
    if target.endswith("-apple-darwin"):
        executable = release / "bundle/macos/Aria.app/Contents/MacOS/aria"
    else:
        executable = release / ("aria.exe" if target.endswith("-msvc") else "aria")
    classifier = (ROOT / "src-tauri/voice-kit/models/yamnet.onnx").read_bytes()
    binary = executable.read_bytes()
    count = 2 if target == UNIVERSAL else 1
    for token in (b"sip_voice_ai_set", b"voice_model_download", classifier):
        require(
            binary.count(token) >= count, "Voice assets missing from the linked app"
        )
    for bad in (
        b"ARIA_VOICE_AI_LOCAL_TEST",
        b"com.5060solutions.aria.voice-local",
        b"com.5060solutions.aria.voice-dev",
        b"127.0.0.1:5069/v1/",
    ):
        require(bad not in binary, "Development profile found in release")
    print(f"Verified AI Voice and the offline classifier in {target}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=("install", "verify"))
    parser.add_argument("target", choices=(*TARGETS, UNIVERSAL))
    parser.add_argument("--kit", type=Path)
    args = parser.parse_args()
    try:
        if args.action == "install":
            install(args.target, args.kit)
        else:
            verify_binary(args.target)
    except Rejected as err:
        sys.exit(str(err))


if __name__ == "__main__":
    main()
