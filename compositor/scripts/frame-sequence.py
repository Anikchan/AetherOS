#!/usr/bin/env python3
"""Grade a sequence of composed-frame PPM dumps for the 2026-11-29 blink.

The owner reported "Aether loads some UI but side and middle components keep
flashing". One frame cannot show a blink: this script compares every frame of
`AETHER_COMPOSITOR_DUMP_FRAME_EVERY` sequence and reports, per frame, whether
the menu bar band (rows 0-27) and the dock rect (600,1016 720x64) hold panel
pixels or are indistinguishable from the wallpaper.

Usage:
    compositor/scripts/frame-sequence.py /tmp/frames [--expect stable|flashes]

Exit status is 0 when the finding matches `--expect` (default: just report),
1 otherwise, so a device run can assert "stable" after a fix.

It reads binary PPM (P6), the format `AETHER_COMPOSITOR_DUMP_FRAME` writes, and
needs nothing but the Python standard library.
"""

from __future__ import annotations

import argparse
import pathlib
import sys

MENUBAR_ROWS = (0, 27)
DOCK_RECT = (600, 1016, 720, 64)


def read_ppm(path: pathlib.Path) -> tuple[int, int, bytes]:
    data = path.read_bytes()
    if not data.startswith(b"P6"):
        raise SystemExit(f"{path}: not a binary PPM (P6)")
    fields: list[int] = []
    index = 2
    while len(fields) < 3:
        while index < len(data) and data[index : index + 1].isspace():
            index += 1
        if data[index : index + 1] == b"#":
            while index < len(data) and data[index : index + 1] not in (b"\n", b"\r"):
                index += 1
            continue
        start = index
        while index < len(data) and data[index : index + 1].isdigit():
            index += 1
        fields.append(int(data[start:index]))
    index += 1  # one whitespace byte after maxval
    width, height, maxval = fields
    if maxval != 255:
        raise SystemExit(f"{path}: only 8-bit PPM is supported (maxval={maxval})")
    pixels = data[index:]
    if len(pixels) < width * height * 3:
        raise SystemExit(f"{path}: truncated pixels")
    return width, height, pixels


def row_stats(pixels: bytes, width: int, y: int) -> tuple[int, int, int]:
    row = pixels[y * width * 3 : (y + 1) * width * 3]
    values = row[0::3]
    return min(values), max(values), sum(values) // len(values)


def region_stats(pixels: bytes, width: int, x: int, y: int, w: int, h: int) -> tuple[int, int, int]:
    values: list[int] = []
    for row in range(y, y + h):
        start = (row * width + x) * 3
        values.extend(pixels[start : start + w * 3 : 3])
    return min(values), max(values), sum(values) // len(values)


def analyse(path: pathlib.Path) -> dict[str, object]:
    width, height, pixels = read_ppm(path)
    if height < MENUBAR_ROWS[1] + 2:
        raise SystemExit(f"{path}: {width}x{height} is too small for a desktop frame")
    menubar = region_stats(pixels, width, 0, MENUBAR_ROWS[0], width, MENUBAR_ROWS[1] + 1)
    below = row_stats(pixels, width, MENUBAR_ROWS[1] + 5)
    dock = region_stats(pixels, width, *DOCK_RECT)
    # The wallpaper-only failure has the band identical to the rows under it and
    # no bright pixels (panel text/icons push the maximum far above the
    # wallpaper's ~15-30).
    wallpaper_only = menubar[0] == below[0] and menubar[1] == below[1]
    return {
        "frame": path.name,
        "menubar": menubar,
        "below": below,
        "dock": dock,
        "panel": not wallpaper_only,
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=pathlib.Path, help="folder with f-<n>.ppm dumps")
    parser.add_argument(
        "--expect",
        choices=("stable", "flashes", "any"),
        default="any",
        help="assert the finding (default: report only)",
    )
    args = parser.parse_args()

    frames = sorted(
        args.directory.glob("*.ppm"),
        key=lambda path: int("".join(c for c in path.stem if c.isdigit()) or 0),
    )
    if not frames:
        raise SystemExit(f"no PPM dumps in {args.directory}")

    findings = [analyse(path) for path in frames]
    print(f"{'frame':>14}  {'menubar min/max/mean':>24}  {'wallpaper row':>18}  {'dock min/max/mean':>22}  panel")
    for finding in findings:
        print(
            f"{str(finding['frame']):>14}  {str(finding['menubar']):>24}  "
            f"{str(finding['below']):>18}  {str(finding['dock']):>22}  "
            f"{'yes' if finding['panel'] else 'NO'}"
        )

    panels = [bool(finding["panel"]) for finding in findings]
    flashes = len(set(panels)) > 1
    print()
    print(f"frames={len(findings)} panel={panels.count(True)} wallpaper_only={panels.count(False)}")
    print(f"SEQUENCE: {'FLASHES' if flashes else 'stable'}")
    if args.expect == "stable" and flashes:
        return 1
    if args.expect == "flashes" and not flashes:
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
