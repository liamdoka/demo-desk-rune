#!/usr/bin/env python3
"""Write the bundle's Info.plist.

The Xcode project carries the same values as INFOPLIST_KEY_* build settings; this script is the
Rune build's copy so the release needs no .xcodeproj. Every key the release checklist names is
here, including a real CFBundleVersion (Rune's dev installer writes a fixed 0.0.1).

    scripts/info_plist.py --output "dist/Demo Desk.app/Contents/Info.plist" \
        --version 1.0.0 --build 1
"""

from __future__ import annotations

import argparse
import plistlib
from pathlib import Path

# Mirrors the Swift app's INFOPLIST_KEY_NSMicrophoneUsageDescription verbatim.
MIC_USAGE = "Record quick song-draft takes."


def build_plist(version: str, build: str, executable: str) -> dict[str, object]:
    return {
        "CFBundleDevelopmentRegion": "en",
        "CFBundleDisplayName": "Demo Desk",
        "CFBundleName": "Demo Desk",
        "CFBundleIdentifier": "liamdoka.demo-desk",
        "CFBundleExecutable": executable,
        "CFBundlePackageType": "APPL",
        "CFBundleInfoDictionaryVersion": "6.0",
        "CFBundleShortVersionString": version,
        # A string, not an integer: CFBundleVersion is compared segment by segment and values
        # with a leading zero or more than three segments are rejected by Gatekeeper.
        "CFBundleVersion": build,
        "LSMinimumSystemVersion": "14.0",  # decision D3
        "LSApplicationCategoryType": "public.app-category.music",
        "NSHighResolutionCapable": True,
        "NSMicrophoneUsageDescription": MIC_USAGE,
    }


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", required=True)
    parser.add_argument("--version", default="0.1.0")
    parser.add_argument("--build", default="1")
    parser.add_argument("--executable", default="demo-desk")
    args = parser.parse_args()

    path = Path(args.output)
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("wb") as handle:
        plistlib.dump(build_plist(args.version, args.build, args.executable), handle, sort_keys=True)
    print(f"wrote {path}")


if __name__ == "__main__":
    main()
