"""Collect registry metadata and upstream texts for the locked arm64 dependency tree."""

import hashlib
import json
import re
import shutil
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SUPPLEMENT = ROOT / "packaging/licenses"
PLATFORM = "aarch64-apple-darwin"
TITLE = (ROOT / "crates/app/productName.txt").read_text(encoding="utf-8").strip()


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def cargo(command, *args):
    return subprocess.check_output(
        ["cargo", command, "--offline", "--locked", *args], cwd=ROOT, text=True
    )


def licenses(package):
    parent = Path(package["manifest_path"]).parent
    selected = []
    for f in sorted(parent.iterdir()):
        if (
            re.match(
                r"^(LICENSE|LICENCE|NOTICE|COPYING|COPYRIGHT|THIRD.PARTY)",
                f.name,
                re.IGNORECASE,
            )
            and f.is_file()
        ):
            selected.append(f)
    if package["license_file"]:
        declared = parent / package["license_file"]
        if declared.is_file() and declared not in selected:
            selected.append(declared)
    return selected


def collect(folder, ort):
    folder.mkdir()
    metadata = json.loads(
        cargo("metadata", "--format-version", "1", "--filter-platform", PLATFORM)
    )
    tree = cargo(
        "tree",
        "-p",
        TITLE.lower(),
        "--edges",
        "normal",
        "--target",
        PLATFORM,
        "--prefix",
        "none",
        "--no-dedupe",
        "--format",
        "{p}",
    )
    packages = {tuple(row.split()[:2]) for row in tree.splitlines() if row.strip()}
    crates = [
        p for p in metadata["packages"] if (p["name"], "v" + p["version"]) in packages
    ]
    if len(crates) != len(packages):
        raise RuntimeError("INCOMPLETE_CARGO_TREE")
    external = sorted(
        [p for p in crates if p["source"]], key=lambda p: (p["name"], p["version"])
    )
    license_map = json.loads((SUPPLEMENT / "sources.json").read_bytes())
    for name, source in license_map.items():
        if digest(SUPPLEMENT / name) != source["sha256"]:
            raise RuntimeError("NOTICE_CHANGED")
    shutil.copytree(SUPPLEMENT, folder / "Supplement")
    shutil.copyfile(
        ort / "ThirdPartyNotices.txt", folder / "ONNX-Runtime-ThirdPartyNotices.txt"
    )
    shutil.copyfile(ort / "LICENSE", folder / "ONNX-Runtime-LICENSE.txt")
    base = ROOT / "models/licenses/AstrLink-Guard-Apache-2.0.txt"
    docs, entries = {}, []
    for p in external:
        label = p["name"] + "-" + p["version"]
        sources = licenses(p)
        extras = [
            SUPPLEMENT / n for n, v in license_map.items() if label in v["packages"]
        ]
        texts = sources + extras
        note = "crate archive" if sources else "upstream supplement"
        if not sources and p["name"].startswith("rust-i18n-"):
            companion = next(
                v
                for v in external
                if v["name"] == "rust-i18n" and v["version"] == p["version"]
            )
            texts.extend(licenses(companion))
            note = "license of the same rust-i18n workspace release"
        if not texts or any(f.name == "objc2-LICENSE.md" for f in texts):
            ident = p["license"] or ""
            if "Apache-2.0" in ident:
                texts.append(base)
            elif ident == "MIT":
                texts.append(SUPPLEMENT / "SPDX-MIT.txt")
            elif ident == "CC0-1.0":
                texts.append(SUPPLEMENT / "SPDX-CC0-1.0.txt")
            else:
                raise RuntimeError("MISSING_LICENSE_TEXT " + label)
            note = "Cargo declaration and canonical terms. Author names from published metadata"
        identifiers = []
        for f in texts:
            body = f.read_bytes()
            code = hashlib.sha256(body).hexdigest()
            if not body or b"\x00" in body:
                raise RuntimeError("INVALID_LICENSE_FILE " + label)
            docs[code] = body.decode("utf-8-sig", errors="strict").strip()
            identifiers.append(code)
        if not identifiers:
            raise RuntimeError("EMPTY_NOTICE " + label)
        entries.append(
            {
                "package": p["name"],
                "version": p["version"],
                "license": p["license"],
                "authors": [a.split("<")[0].strip() for a in p["authors"]],
                "repository": p["repository"],
                "archive": f"https://crates.io/crates/{p['name']}/{p['version']}",
                "source": note,
                "documents": identifiers,
            }
        )
        if p["license"] == "MPL-2.0":
            source = Path(p["manifest_path"]).parent
            target = folder / "Source" / label
            target.mkdir(parents=True)
            shutil.copytree(source / "src", target / "src")
            for f in [
                *sources,
                source / "Cargo.toml",
                source / "Cargo.toml.orig",
                source / "README.md",
            ]:
                if f.is_file():
                    shutil.copyfile(f, target / f.name)
    inventory = {
        "platform": PLATFORM,
        "scope": "Cargo normal dependency tree including proc macros",
        "cargo_lock": digest(ROOT / "Cargo.lock"),
        "entries": entries,
    }
    (folder / "Rust-Inventory.json").write_text(
        json.dumps(inventory, indent=2, ensure_ascii=False) + "\n"
    )
    with (folder / "Rust-Notices.txt").open("w", encoding="utf-8") as dest:
        dest.write(f"{TITLE} | Third-party Rust notices\n\n")
        dest.write(
            "Normal dependency graph, including procedural macros. This list may include code removed by the linker.\n"
        )
        dest.write(
            "Original package licenses and attributions apply. Source for unmodified MPL-2.0 dependencies is in Source/.\n"
        )
        dest.write(
            "Where a published crate has no license file, see its declared license, author metadata and referenced terms.\n"
        )
        dest.write(
            "Document identifiers are SHA-256 values of the original text files before newline normalization.\n\n"
        )
        for entry in entries:
            dest.write(f"{entry['package']} {entry['version']} | {entry['license']}\n")
            dest.write(", ".join(entry["authors"]) + "\n" + entry["archive"] + "\n")
            dest.write(entry["source"] + "\n")
            dest.write("\n".join(entry["documents"]) + "\n\n")
        for key, text in sorted(docs.items()):
            dest.write(f"\n--- {key} ---\n\n{text}\n")
    return len(entries)


if __name__ == "__main__":
    import sys

    print("RUST_PACKAGES", collect(Path(sys.argv[1]), Path(sys.argv[2])))
