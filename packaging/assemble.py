"""Assemble, ad-hoc sign, and verify a local arm64 bundle. No installation or upload."""

import json
import os
import platform
import plistlib
import shutil
import stat
import subprocess
import sys
import tempfile
import tomllib
import zipfile
from pathlib import Path

from encoder import compile_encoder, program_digest
from notices import ROOT, TITLE, collect, digest

EXEC = TITLE
# Preserve the existing macOS identity across the display-name change.
IDENTIFIER = "local.privacystudio.desktop"
RUNTIME = "libonnxruntime.1.32.0.dylib"
APP = tomllib.loads((ROOT / "crates/app/Cargo.toml").read_text())["package"]
VERSION = APP["version"]
BINARY = APP["default-run"]
PACKAGE = f"{TITLE}-{VERSION}-arm64"


def run(*args):
    subprocess.run(args, check=True, cwd=ROOT)


def require(ok, code):
    if not ok:
        raise RuntimeError(code)


def install(source, target, size=None, checksum=None):
    require(source.is_file() and not source.is_symlink(), "MISSING_RESOURCE")
    require(size is None or source.stat().st_size == size, "RESOURCE_LENGTH")
    target.parent.mkdir(exist_ok=True, parents=True)
    with source.open("rb") as src, target.open("xb") as dest:
        shutil.copyfileobj(src, dest)
    require(checksum is None or digest(target) == checksum, "RESOURCE_DIGEST")


def audit_macho(binary):
    arch = subprocess.check_output(["lipo", "-archs", binary], text=True).strip()
    require(arch == "arm64", "ARCHITECTURE")
    linked = subprocess.check_output(["otool", "-L", binary], text=True).splitlines()[
        1:
    ]
    names = [v.strip().split(" (compatibility")[0] for v in linked]
    require(
        all(
            s.startswith(("/usr/lib/", "/System/Library/"))
            or (binary.name == RUNTIME and s == "@rpath/libonnxruntime.1.dylib")
            for s in names
        ),
        "NON_SYSTEM_DEPENDENCY",
    )
    return names


def verify(app):
    run("codesign", "--verify", "--deep", "--strict", "--verbose=2", app)
    contents = app / "Contents"
    run("plutil", "-lint", contents / "Info.plist")
    info = plistlib.loads((contents / "Info.plist").read_bytes())
    require(
        info["CFBundleExecutable"] == EXEC
        and info["CFBundleIdentifier"] == IDENTIFIER
        and info["CFBundleName"] == TITLE
        and info["CFBundleDisplayName"] == TITLE
        and info["CFBundleShortVersionString"] == VERSION
        and info["CFBundleVersion"] == VERSION
        and app.name == f"{TITLE}.app",
        "APP_INFO",
    )
    binary = contents / "MacOS" / EXEC
    lib = contents / "Frameworks" / RUNTIME
    resources = contents / "Resources"
    require((resources / "AppIcon.icns").read_bytes().startswith(b"icns"), "ICON")
    require(
        {f.name for f in (contents / "MacOS").iterdir()} == {EXEC}, "UNEXPECTED_BINARY"
    )
    require(
        {f.name for f in (contents / "Frameworks").iterdir()} == {RUNTIME},
        "UNEXPECTED_FRAMEWORK",
    )
    model = resources / "Models/astrlink-guard/int8"
    config = json.loads((ROOT / "models/astrlink-guard.json").read_bytes())
    require(digest(lib) == config["runtime"]["library_sha256"], "ORT_CHANGED")
    require(
        {f.name for f in model.iterdir()} == {f[0] for f in config["files"]},
        "MODEL_INVENTORY",
    )
    for name, n, sha in config["files"]:
        require(
            (model / name).stat().st_size == n and digest(model / name) == sha,
            "MODEL_CHANGED",
        )
    native = resources / "Models/Guard.mlmodelc"
    program_sha256 = program_digest(native)
    require(b"/Users/" not in (native / "metadata.json").read_bytes(), "DEVELOPER_PATH")
    with binary.open("rb") as f:
        data = f.read()
        require(program_sha256 == info["PSGuardProgramDigest"], "NATIVE_DIGEST")
        require(
            os.fsencode(Path.home()) + b"/" not in data
            and os.fsencode(ROOT) + b"/" not in data,
            "LOCAL_BUILD_PATH",
        )
        require(
            all(
                t not in data
                for t in (
                    b".studio-test-only",
                    b"PS_TEST_PORT",
                    b"PS_CHECK",
                    b".verification-key",
                    b"CAPTURE_PERMISSION_UNAVAILABLE",
                )
            ),
            "TEST_HOOK",
        )
    records = {}
    for f in sorted(app.rglob("*")):
        require(not f.is_symlink(), "UNEXPECTED_SYMLINK")
        mode = stat.S_IMODE(f.stat().st_mode)
        require(
            mode == (0o755 if f.is_dir() or f in (binary, lib) else 0o644),
            "UNEXPECTED_MODE " + f.name,
        )
        if f.is_file():
            records[str(f.relative_to(app))] = {
                "bytes": f.stat().st_size,
                "sha256": digest(f),
                "mode": oct(mode),
            }
    return {
        "name": TITLE,
        "architecture": "arm64",
        "bundle": IDENTIFIER,
        "version": VERSION,
        "minimum": info["LSMinimumSystemVersion"],
        "program_sha256": program_sha256,
        "ad_hoc": True,
        "notarized": False,
        "linked": {EXEC: audit_macho(binary), RUNTIME: audit_macho(lib)},
        "files": records,
    }


def assemble(target):
    require(
        platform.system() == "Darwin" and platform.machine() == "arm64",
        "REQUIRES_ARM64_MACOS",
    )
    target.mkdir(mode=0o700, parents=True, exist_ok=False)
    disk = target / "volume"
    app = disk / (TITLE + ".app")
    contents = app / "Contents"
    bin_path = contents / "MacOS" / EXEC
    lib = contents / "Frameworks" / RUNTIME
    res = contents / "Resources"
    config = json.loads((ROOT / "models/astrlink-guard.json").read_bytes())
    ort = Path(os.environ["PS_ORT_LIB"])
    supplied = Path(os.environ["PS_MODEL_DIR"])
    target_cache = Path(os.environ["CARGO_TARGET_DIR"])
    # Keep the arm64 distribution target separate from ordinary developer builds.
    platform_name = "aarch64-apple-darwin"
    require(APP["name"] == BINARY == TITLE.lower(), "PRODUCT_NAME")
    binary = target_cache / platform_name / "release" / BINARY
    with tempfile.TemporaryDirectory(dir=target, prefix="encoder-") as scratch:
        compiled = compile_encoder(
            ROOT / "models/coreml", supplied, Path(scratch) / "model"
        )
        expected = program_digest(compiled)
        # Compile the exact byte digest into the production executable. Never
        # depend on a developer path, a pre-existing QA binary or its features.
        env = dict(os.environ, PS_COREML_SHA256=expected)
        env.pop("PS_COREML_DIR", None)
        # Rust source locations appear even in optimized panic strings. Map
        # local roots for all target crates without rewriting signed resources.
        prefixes = [
            (Path.home(), "/home/build"),
            (Path(env.get("CARGO_HOME", Path.home() / ".cargo")), "/cargo"),
            (ROOT, "/src/veilnib"),
            (target_cache, "/target"),
        ]
        flags = [
            f"--remap-path-prefix={source.resolve()}={dest}"
            for source, dest in prefixes
        ]
        env["CARGO_ENCODED_RUSTFLAGS"] = "\x1f".join(flags)
        env["CARGO_PROFILE_RELEASE_STRIP"] = "symbols"
        built = subprocess.run(
            [
                "cargo",
                "build",
                "--release",
                "--message-format=json-render-diagnostics",
                "--target",
                platform_name,
                "--offline",
                "--locked",
                "-p",
                APP["name"],
                "--no-default-features",
                "--bin",
                BINARY,
            ],
            check=True,
            cwd=ROOT,
            env=env,
            stdout=subprocess.PIPE,
            text=True,
        )
        # Optimized comparisons need not leave an ASCII literal in the Mach-O.
        # Follow Cargo's actual artifact, not an arbitrary cached fingerprint.
        artifacts = [
            item
            for line in built.stdout.splitlines()
            if (item := json.loads(line))["reason"] == "compiler-artifact"
        ]
        libs = [
            Path(f)
            for artifact in artifacts
            if artifact["target"]["name"] == "privacy_redaction"
            for f in artifact["filenames"]
            if f.endswith(".rlib")
        ]
        require(len(libs) == 1, "ENGINE_ARTIFACT")
        dep = libs[0].with_name(libs[0].stem.removeprefix("lib") + ".d")
        require(
            f"# env-dep:PS_COREML_SHA256={expected}" in dep.read_text().splitlines(),
            "NATIVE_BUILD_INPUT",
        )
        exe = [
            artifact for artifact in artifacts if artifact["target"]["name"] == BINARY
        ]
        require(
            len(exe) == 1
            and not exe[0]["features"]
            and Path(exe[0]["executable"]).samefile(binary),
            "DESKTOP_ARTIFACT",
        )
        shutil.copytree(compiled, res / "Models/Guard.mlmodelc")
    install(binary, bin_path)
    install(ort, lib, checksum=config["runtime"]["library_sha256"])
    for name, n, sha in config["files"]:
        install(supplied / name, res / "Models/astrlink-guard/int8" / name, n, sha)
    model_info = res / "ModelInfo"
    for name in [
        "astrlink-guard.json",
        "paddle-ocr.json",
        "privacy-filter.json",
        "NOTICE.md",
    ]:
        install(ROOT / "models" / name, model_info / name)
    shutil.copytree(ROOT / "models/licenses", model_info / "licenses")
    n = collect(res / "Notices", ort.parent.parent)
    install(ROOT / "LICENSE", res / "Notices/VeilNib-MIT.txt")
    icon = target / "AppIcon.iconset"
    icon.mkdir()
    run("xcrun", "swift", ROOT / "packaging/Icon.swift", icon)
    run("iconutil", "-c", "icns", "-o", res / "AppIcon.icns", icon)
    info = {
        "CFBundleDisplayName": TITLE,
        "CFBundleName": TITLE,
        "CFBundleExecutable": EXEC,
        "CFBundleIdentifier": IDENTIFIER,
        "CFBundlePackageType": "APPL",
        "CFBundleDevelopmentRegion": "zh_CN",
        "CFBundleInfoDictionaryVersion": "6.0",
        "CFBundleShortVersionString": VERSION,
        "CFBundleVersion": VERSION,
        "CFBundleIconFile": "AppIcon.icns",
        "PSGuardProgramDigest": expected,
        "NSHighResolutionCapable": True,
        "LSMinimumSystemVersion": "14.0",
        "NSPrincipalClass": "NSApplication",
        "LSApplicationCategoryType": "public.app-category.utilities",
        "NSHumanReadableCopyright": f"{TITLE} © 2026 Syincheng",
        "NSSupportsAutomaticTermination": False,
        "NSQuitAlwaysKeepsWindows": False,
    }
    (contents / "Info.plist").write_bytes(plistlib.dumps(info))
    # The pinned runtime has a vendor linker signature. Signing that library again
    # would change the hash checked by the Rust engine at startup.
    for f in [app, *app.rglob("*")]:
        f.chmod(0o755 if f.is_dir() or f in (lib, bin_path) else 0o644)
    run("codesign", "--verify", "--strict", lib)
    run("codesign", "--force", "--sign", "-", "--timestamp=none", app)
    for f in (contents / "_CodeSignature").rglob("*"):
        f.chmod(0o755 if f.is_dir() else 0o644)
    (contents / "_CodeSignature").chmod(0o755)
    report = verify(app)
    require(report["program_sha256"] == expected, "ENCODER_CHANGED")
    report["external_crates"] = n
    output = target / (PACKAGE + ".app.zip")
    run("ditto", "-c", "-k", "--keepParent", "--norsrc", app, output)
    with zipfile.ZipFile(output) as archive:
        require(archive.testzip() is None, "ZIP_CRC")
        entry = archive.getinfo(f"{app.name}/Contents/MacOS/{EXEC}")
        require((entry.external_attr >> 16) & 0o111 == 0o111, "ZIP_EXEC")
    # Convenience link only. The builder does not touch /Applications.
    (disk / "Applications").symlink_to("/Applications", target_is_directory=True)
    disk.chmod(0o755)
    dmg = target / (PACKAGE + ".dmg")
    run(
        "hdiutil",
        "create",
        "-quiet",
        "-fs",
        "HFS+",
        "-format",
        "UDZO",
        "-volname",
        TITLE,
        "-srcfolder",
        disk,
        dmg,
    )
    run("hdiutil", "verify", "-quiet", dmg)
    report["archives"] = {
        f.name: {"bytes": f.stat().st_size, "sha256": digest(f)} for f in (dmg, output)
    }
    (target / "bundle.json").write_text(
        json.dumps(report, ensure_ascii=False, indent=2) + "\n"
    )
    print("PACKAGED", VERSION, n, len(report["files"]), flush=True)


if __name__ == "__main__":
    os.umask(0o077)
    assemble(Path(sys.argv[1]).resolve())
