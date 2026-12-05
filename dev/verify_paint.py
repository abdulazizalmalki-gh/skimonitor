#!/usr/bin/env python3
"""Paint fidelity gate: what the browser PAINTED == the frame it was handed.

verify_dom.py proves the DOM carries the right cells; this proves the pixels
do too. The v0.4.0 full-block bug (inline background-color outranking the
stylesheet fill) passed every DOM/cell check while mem/disk bars rendered in
the background color on all pinned schemes — only a pixel check catches that.

Usage: python3 dev/verify_paint.py SHOT.png FRAME.json [--cw 9.6] [--lh 23]

Samples the center of every full-block (U+2588) cell: the pixel must match
the cell's palette fg, not its bg. Pause the demo first (POST /api/key
{"k":"c","v":"p"}) so the screenshot and the frame agree, and shoot with
?static=1 at the same grid the frame was fetched at. Exits 1 on any mismatch
or on a vacuous pass (too few block cells found).
"""
import argparse
import json
import sys
from PIL import Image


def hex_rgb(s):
    s = s.lstrip("#")
    return tuple(int(s[i:i + 2], 16) for i in (0, 2, 4))


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("shot")
    ap.add_argument("frame")
    ap.add_argument("--cw", type=float, default=9.6)
    ap.add_argument("--lh", type=float, default=23.0)
    ap.add_argument("--tol", type=int, default=10)
    ap.add_argument("--min-blocks", type=int, default=50)
    a = ap.parse_args()

    frame = json.load(open(a.frame))
    im = Image.open(a.shot).convert("RGB")
    pal = frame["pal"]
    checked = 0
    bad = []
    x = y = 0
    for row in frame["lines"]:
        x = 0
        for text, idx in row:
            fg, bg, _bold = pal[idx]
            for ch in text:
                if ch == "\u2588" and fg:
                    px = int(x * a.cw + a.cw / 2)
                    py = int(y * a.lh + a.lh / 2)
                    if 0 <= px < im.width and 0 <= py < im.height:
                        got = im.getpixel((px, py))
                        if not isinstance(got, tuple):
                            got = (got or 0,) * 3
                        want = hex_rgb(fg)
                        checked += 1
                        if max(abs(g - w) for g, w in zip(got, want)) > a.tol:
                            bad.append((x, y, fg, bg, "#%02x%02x%02x" % got))
                x += 1
        y += 1
    print(f"block cells checked: {checked}")
    if checked < a.min_blocks:
        print(f"FAIL: only {checked} block cells sampled (< {a.min_blocks}) — "
              "blank/error capture or wrong grid")
        sys.exit(1)
    if bad:
        print(f"FAIL: {len(bad)} block cells painted wrong (x, y, want-fg, cell-bg, got):")
        for b in bad[:12]:
            print("  ", b)
        sys.exit(1)
    print("PASS: every full-block cell painted in its foreground color")


if __name__ == "__main__":
    main()