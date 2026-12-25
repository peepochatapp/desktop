#!/usr/bin/env python3
import json
import os
import re
import subprocess
import sys
from pathlib import Path

CARGO_ABOUT_VERSION = "0.9.3"
ROOT = Path(__file__).resolve().parents[2]
APP = ROOT / "crates/app"
OUTPUT = APP / "assets/licenses.json"
LIBMPV_MANIFEST = ROOT / ".github/libmpv/manifest.json"
PLACEHOLDER = re.compile(r"<year>|<copyright holders>|<owner>")
COPYRIGHT_LINE = re.compile(r"<year> (?:<copyright holders>|<owner>)")
TEMPLATE_TAG = re.compile(r"<<[^>]*>>\s?")
TERMS = {
    "MIT": "permission is hereby granted, free of charge",
    "ISC": "permission to use, copy, modify",
    "BSD-2-Clause": "redistribution and use in source and binary forms",
    "BSD-3-Clause": "redistribution and use in source and binary forms",
}
LICENSE_FILE = re.compile(r"(licen[sc]e|copying|copyright|unlicense)", re.IGNORECASE)


def run_cargo_about():
    command = os.environ.get("CARGO_ABOUT", "cargo-about")
    install = f"cargo install cargo-about --locked --features cli --version {CARGO_ABOUT_VERSION}"
    try:
        version = subprocess.check_output([command, "--version"], text=True).split()[-1]
    except FileNotFoundError:
        sys.exit(f"cargo-about is not installed. Run: {install}")
    if version != CARGO_ABOUT_VERSION:
        sys.exit(f"cargo-about {version} is installed, expected {CARGO_ABOUT_VERSION}. Run: {install}")
    subprocess.run(["cargo", "fetch", "--locked"], cwd=ROOT, check=True)
    result = subprocess.run(
        [
            command,
            "generate",
            "--frozen",
            "--fail",
            "--format",
            "json",
            "--manifest-path",
            str(APP / "Cargo.toml"),
        ],
        cwd=ROOT,
        stdout=subprocess.PIPE,
    )
    if result.returncode != 0:
        sys.exit(
            "::error::cargo-about failed, see the output above. If a dependency uses a license that is not "
            "accepted yet, either add that license to crates/app/about.toml or drop the dependency."
        )
    return json.loads(result.stdout)


def normalize(text):
    lines = [line.rstrip() for line in text.replace("\r\n", "\n").strip("\ufeff\n ").split("\n")]
    return re.sub(r"\n{3,}", "\n\n", TEMPLATE_TAG.sub("", "\n".join(lines)))


def own_license_text(id, crate):
    directory = Path(crate["manifest_path"]).parent
    texts = [
        normalize(path.read_text(encoding="utf-8", errors="replace"))
        for path in sorted(directory.iterdir())
        if path.is_file() and LICENSE_FILE.match(path.name)
    ]
    texts = [text for text in texts if "copyright" in text.lower()]
    matching = [text for text in texts if TERMS.get(id, "") in " ".join(text.lower().split())]
    return "\n\n".join(matching)


def complete_text(id, text, crate):
    if not PLACEHOLDER.search(text):
        return normalize(text)
    own = own_license_text(id, crate)
    if own:
        return own
    authors = [re.sub(r"\s*<[^>]*>", "", author) for author in crate["authors"]]
    holders = ", ".join(filter(None, authors)) or f"The {crate['name']} authors"
    completed = normalize(COPYRIGHT_LINE.sub(lambda _: holders, text))
    if PLACEHOLDER.search(completed):
        sys.exit(f"No usable license text for {crate['name']} {crate['version']}")
    return completed


def media_components(text_index):
    manifest = json.loads(LIBMPV_MANIFEST.read_text(encoding="utf-8"))
    release_repo = manifest["release_repo"]
    release_tag = manifest["release_tag"]
    source_release_url = f"https://github.com/{release_repo}/releases/tag/{release_tag}"
    lgpl_notice = (
        "Peepochat bundles an LGPL-2.1-or-later build of libmpv that is loaded dynamically at "
        "runtime. You can substitute a compatible libmpv library by setting the "
        "PEEPOCHAT_LIBMPV_PATH environment variable. Corresponding source archives and build "
        f"scripts are published at {source_release_url}."
    )
    components = []
    for entry in manifest["sources"]:
        license_path = ROOT / entry["license_file"]
        license_text = normalize(license_path.read_text(encoding="utf-8"))
        component_texts = []
        if "LGPL" in entry["license"]:
            component_texts.append(text_index(lgpl_notice))
        elif entry["name"] == "freetype":
            component_texts.append(
                text_index(
                    "Portions of this software are copyright © 2024 The FreeType Project "
                    "(www.freetype.org). All rights reserved."
                )
            )
        component_texts.append(text_index(license_text))
        components.append(
            {
                "name": entry["name"],
                "version": entry["version"],
                "url": entry["homepage"],
                "licenses": [entry["license"]],
                "texts": component_texts,
            }
        )
    components.sort(key=lambda item: item["name"].lower())
    return components


def main():
    about = run_cargo_about()
    texts = []
    indices = {}

    def text_index(text):
        if text not in indices:
            indices[text] = len(texts)
            texts.append(text)
        return indices[text]

    found = {}
    for license in about["licenses"]:
        for used_by in license["used_by"]:
            crate = used_by["crate"]
            if crate["source"] is None:
                continue
            key = (crate["name"], crate["version"])
            entry = found.setdefault(key, (crate, {}))[1]
            entry.setdefault(complete_text(license["id"], license["text"], crate), []).append(license["id"])

    lucide = [crate for crate, _ in found.values() if crate["name"] == "gpui-kit-assets"]
    if len(lucide) != 1:
        sys.exit("Expected exactly one gpui-kit-assets crate to read the Lucide license from")
    assets = [
        ("Lucide", "https://lucide.dev", "ISC", Path(lucide[0]["manifest_path"]).parent / "LICENSE-LUCIDE"),
        ("Outfit", "https://github.com/Outfitio/Outfit-Fonts", "OFL-1.1", APP / "assets/fonts/OFL.txt"),
    ]

    result = {
        "assets": [
            {
                "name": name,
                "url": url,
                "licenses": [id],
                "texts": [text_index(normalize(path.read_text(encoding="utf-8")))],
            }
            for name, url, id, path in assets
        ],
        "media": media_components(text_index),
        "crates": [
            {
                "name": name,
                "version": version,
                "url": f"https://crates.io/crates/{name}/{version}",
                "licenses": sorted({id for ids in entry.values() for id in ids}),
                "texts": [text_index(text) for text in sorted(entry)],
            }
            for (name, version), (_, entry) in sorted(
                found.items(), key=lambda item: (item[0][0].lower(), item[0][1])
            )
        ],
        "texts": texts,
    }
    payload = json.dumps(result, ensure_ascii=False, indent=1) + "\n"
    OUTPUT.write_text(payload, encoding="utf-8", newline="\n")
    print(
        f"Wrote {len(result['media'])} media libraries, {len(result['crates'])} crates, "
        f"and {len(texts)} license texts to {OUTPUT.relative_to(ROOT)}"
    )


if __name__ == "__main__":
    main()
