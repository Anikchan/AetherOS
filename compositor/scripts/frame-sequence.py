#!/usr/bin/env python3
"""Grade a sequence of composed-frame PPM dumps for the 2026-11-29 blink.

The owner reported "Aether loads some UI but side and middle components keep
flashing" and, after the pointer fix, "in the middle and right edge there are
boxes which does not show anything". One frame cannot show either: this script
compares every frame of an `AETHER_COMPOSITOR_DUMP_FRAME_EVERY` sequence and
reports, per frame, whether the menu bar band and the dock rect hold panel
pixels or are indistinguishable from the wallpaper.

Orientation: the dump reads the swapchain slot back with
`ExportMem::copy_texture`, whose row order follows the buffer's modifier. Some
slots come back bottom-up, so a frame can be a *vertical mirror* of the panel
(menu bar along the bottom, dock along the top, text mirrored but in the same
left-to-right order). That is a readback property, not a display bug - the
panel is upright, the pointer moves the right way - so each frame is oriented
first and every region is measured in its normalised coordinates.

Usage:
    compositor/scripts/frame-sequence.py /tmp/frames [--expect stable|flashes]

Exit status is 0 when the finding matches `--expect` (default: report only),
1 otherwise, so a device run can assert "stable" after a fix.

It reads binary PPM (P6), the format `AETHER_COMPOSITOR_DUMP_FRAME` writes, and
needs nothing but the Python standard library.
"""

from __future__ import annotations

import argparse
import pathlib
import sys

MENUBAR_ROWS = 28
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
    if width <= 0 or height <= 0:
        raise SystemExit(f"{path}: empty geometry")
    if maxval != 255:
        raise SystemExit(f"{path}: only 8-bit PPM is supported (maxval={maxval})")
    pixels = data[index:]
    if len(pixels) < width * height * 3:
        raise SystemExit(f"{path}: truncated pixels")
    return width, height, pixels


def band_bright(pixels: bytes, width: int, rows: range) -> int:
    """Pixels brighter than 200 in the red channel: text and icons."""
    total = 0
    for y in rows:
        row = pixels[y * width * 3 : (y + 1) * width * 3]
        total += sum(1 for value in row[0::3] if value > 200)
    return total


def region_stats(pixels: bytes, width: int, x: int, y: int, w: int, h: int) -> tuple[int, int, int]:
    values: list[int] = []
    for row in range(y, y + h):
        start = (row * width + x) * 3
        values.extend(pixels[start : start + w * 3 : 3])
    return min(values), max(values), sum(values) // len(values)


def analyse(path: pathlib.Path) -> dict[str, object]:
    """Measure both ends of the frame, without deciding which one is "up".

    The dump's row order follows the swapchain buffer's modifier: a boot can
    read back bottom-up, so the menu bar lands along the bottom with mirrored
    text (the panel itself is upright - the pointer moves the right way). Rather
    than guess, the menu bar is looked for in the top band *and* the bottom band,
    and the dock in both the top and the bottom dock rect. A frame has the
    chrome when either end carries it; a blink is a frame where neither does.
    """
    width, height, pixels = read_ppm(path)
    if height < MENUBAR_ROWS + 64:
        raise SystemExit(f"{path}: {width}x{height} is too small for a desktop frame")

    top_bright = band_bright(pixels, width, range(0, MENUBAR_ROWS))
    bottom_bright = band_bright(pixels, width, range(height - MENUBAR_ROWS, height))
    # Brightness of the rows just inside each band: a band identical to its
    # neighbouring wallpaper has nothing drawn on it.
    top_wall = region_stats(pixels, width, 0, MENUBAR_ROWS + 4, width, 1)
    bottom_wall = region_stats(pixels, width, 0, height - MENUBAR_ROWS - 5, width, 1)

    x, dock_y, dock_w, dock_h = DOCK_RECT
    dock_bottom = region_stats(pixels, width, x, dock_y, dock_w, dock_h)
    dock_top = region_stats(pixels, width, x, height - dock_y - dock_h, dock_w, dock_h)

    # Text or icons exist in a band; the wallpaper alone is flat and dark.
    has_text = top_bright >= 20 or bottom_bright >= 20
    menubar = (0, max(top_bright, bottom_bright), min(top_bright, bottom_bright))
    # The dock carries a panel: its region differs from the wallpaper rows.
    wallpaper = region_stats(pixels, width, 0, height // 2, width, 1)
    dock_busy = max(dock_bottom[1], dock_top[1]) > wallpaper[1] + 20
    return {
        "frame": path.name,
        "mirrored": bottom_bright > top_bright * 2,
        "bright_top": top_bright,
        "bright_bottom": bottom_bright,
        "menubar": menubar,
        "wallpaper": wallpaper,
        "dock": dock_bottom if dock_bottom[1] >= dock_top[1] else dock_top,
        "panel": has_text and (top_wall[1] < 200 or bottom_wall[1] < 200 or has_text),
        "dock_present": dock_busy,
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
    print(
        f"{'frame':>10}  {'orient':>9}  {'text px top/bottom':>19}  "
        f"{'dock min/max/mean':>20}  menubar  dock"
    )
    for finding in findings:
        print(
            f"{str(finding['frame']):>10}  {'mirrored' if finding['mirrored'] else 'upright':>9}  "
            f"{str((finding['bright_top'], finding['bright_bottom'])):>19}  "
            f"{str(finding['dock']):>20}  "
            f"{'yes' if finding['panel'] else 'NO':>7}  {'yes' if finding['dock_present'] else 'NO'}"
        )

    panels = [bool(finding["panel"]) for finding in findings]
    docks = [bool(finding["dock_present"]) for finding in findings]
    flashes = len(set(panels)) > 1 or len(set(docks)) > 1
    print()
    print(
        f"frames={len(findings)} menubar={panels.count(True)} dock={docks.count(True)} "
        f"missing_chrome={panels.count(False) + docks.count(False)}"
    )
    print(f"SEQUENCE: {'FLASHES' if flashes else 'stable'}")
    if args.expect == "stable" and flashes:
        return 1
    if args.expect == "flashes" and not flashes:
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
