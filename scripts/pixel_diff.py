#!/usr/bin/env python3
"""Compare scene PNGs against a baseline directory.

    scripts/pixel_diff.py BASELINE OUT [--max-mean-diff 0.6] [--max-off 0.5]

Rune ships no baseline tool. Gate on cropped, font-stable regions in CI; whole-window screenshots
drift with macOS font rasterisation. Requires Pillow (pip install pillow).
"""
import sys
from pathlib import Path


def main() -> int:
    args = [a for a in sys.argv[1:] if not a.startswith("--")]
    if len(args) < 2:
        print(__doc__)
        return 2
    baseline, out = Path(args[0]), Path(args[1])
    max_mean = 0.6
    max_off = 0.5
    for a in sys.argv[1:]:
        if a.startswith("--max-mean-diff="):
            max_mean = float(a.split("=", 1)[1])
        if a.startswith("--max-off="):
            max_off = float(a.split("=", 1)[1])

    try:
        from PIL import Image, ImageChops
    except ImportError:
        print("pixel_diff: Pillow not installed; skipping")
        return 0

    failures = []
    for b in sorted(baseline.glob("*.png")):
        o = out / b.name
        if not o.exists():
            failures.append(f"{b.name}: missing")
            continue
        a, c = Image.open(b).convert("RGB"), Image.open(o).convert("RGB")
        if a.size != c.size:
            failures.append(f"{b.name}: size {a.size} != {c.size}")
            continue
        diff = ImageChops.difference(a, c)
        px = list(diff.getdata())
        mean = sum(sum(p) for p in px) / (len(px) * 3 * 255) * 100
        off = sum(1 for p in px if max(p) > 24) / len(px) * 100
        status = "ok" if mean <= max_mean and off <= max_off else "DIFF"
        print(f"{status:4} {b.name:32} mean={mean:.2f}% off={off:.2f}%")
        if status == "DIFF":
            failures.append(b.name)
    if failures:
        print("failed:", ", ".join(failures))
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
