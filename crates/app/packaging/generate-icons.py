#!/usr/bin/env python3
"""Regenerate every bundle icon from icons/appicon-1024.png.

Requires ImageMagick 7 (`magick`) on PATH. Run from anywhere:

    python3 crates/app/packaging/generate-icons.py
"""

import struct
import subprocess
import sys
import tempfile
from pathlib import Path

PACKAGING = Path(__file__).resolve().parent
ICONS = PACKAGING / "icons"
if "--nightly" in sys.argv:
    ICONS = ICONS / "nightly"
MASTER = ICONS / "appicon-1024.png"

PNG_SIZES = [512]
ICO_SIZES = [16, 24, 32, 48, 64, 128, 256]
MACOS_CONTENT = 824
ICNS_TYPES = [
    (b"icp4", 16),
    (b"icp5", 32),
    (b"ic11", 32),
    (b"ic12", 64),
    (b"ic07", 128),
    (b"ic13", 256),
    (b"ic08", 256),
    (b"ic14", 512),
    (b"ic09", 512),
    (b"ic10", 1024),
]


def resize(source: Path, size: int, dest: Path) -> None:
    subprocess.run(
        [
            "magick",
            str(source),
            "-filter",
            "Lanczos",
            "-resize",
            f"{size}x{size}",
            "-strip",
            f"PNG32:{dest}",
        ],
        check=True,
    )


def pad_for_macos(dest: Path) -> None:
    subprocess.run(
        [
            "magick",
            "-size",
            "1024x1024",
            "xc:none",
            "(",
            str(MASTER),
            "-filter",
            "Lanczos",
            "-resize",
            f"{MACOS_CONTENT}x{MACOS_CONTENT}",
            ")",
            "-gravity",
            "center",
            "-composite",
            "-strip",
            f"PNG32:{dest}",
        ],
        check=True,
    )


def write_ico(dest: Path, scratch: Path) -> None:
    images = []
    for size in ICO_SIZES:
        path = scratch / f"ico-{size}.png"
        resize(MASTER, size, path)
        images.append((size, path.read_bytes()))
    header = struct.pack("<HHH", 0, 1, len(images))
    offset = len(header) + 16 * len(images)
    entries = b""
    payload = b""
    for size, data in images:
        dim = 0 if size >= 256 else size
        entries += struct.pack("<BBBBHHII", dim, dim, 0, 0, 1, 32, len(data), offset)
        offset += len(data)
        payload += data
    dest.write_bytes(header + entries + payload)


def write_icns(source: Path, dest: Path, scratch: Path) -> None:
    rendered: dict[int, bytes] = {}
    body = b""
    for kind, size in ICNS_TYPES:
        if size not in rendered:
            path = scratch / f"icns-{size}.png"
            resize(source, size, path)
            rendered[size] = path.read_bytes()
        data = rendered[size]
        body += kind + struct.pack(">I", len(data) + 8) + data
    dest.write_bytes(b"icns" + struct.pack(">I", len(body) + 8) + body)


def main() -> int:
    if not MASTER.is_file():
        print(f"missing master icon: {MASTER}", file=sys.stderr)
        return 1
    with tempfile.TemporaryDirectory() as tmp:
        scratch = Path(tmp)
        for size in PNG_SIZES:
            resize(MASTER, size, ICONS / f"{size}x{size}.png")
        if "--nightly" in sys.argv:
            resize(MASTER, 256, ICONS / "256x256.png")
        write_ico(ICONS / "icon.ico", scratch)
        macos_master = scratch / "macos-1024.png"
        pad_for_macos(macos_master)
        write_icns(macos_master, ICONS / "icon.icns", scratch)
    return 0


if __name__ == "__main__":
    sys.exit(main())
