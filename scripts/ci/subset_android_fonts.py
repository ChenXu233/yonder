#!/usr/bin/env python3
"""Build reproducible Simplified Chinese subset fonts for the Android controller.

Outputs (committed in `android/native/fonts/`):
  NotoSansSC-Regular.ttf  (usWeightClass 400)
  NotoSansSC-Bold.ttf     (usWeightClass 700)
  OFL.txt                 (SIL Open Font License 1.1 verbatim)

Why this exists: reading `/system/fonts/NotoSansCJK-Regular.ttc` index 0 often
loads Japanese glyph variants and missing bold weight on some ROMs. Bundled
`Noto Sans SC` static 400/700 subsets guarantee SC glyph forms and true bold on
every Android ROM, independent of system TTC paths or face index 0.

Source (Google Fonts, SIL OFL 1.1, downloaded from the official Google Fonts CDN):
  CSS endpoint: https://fonts.googleapis.com/css2?family=Noto+Sans+SC:wght@400;700
  (queried with a non-browser User-Agent to get full static `format('truetype')` URLs)
  Regular TTF SHA-256: 450625c8d46ab3df97b7904ded955ec2746d17ec76740cb1e91d1ba63a0f89af
  Bold TTF SHA-256:    0066a522a1ac007c1d72bc4fccb114f80ff7294641c78cead9715bd14d43b9ea
  OFL.txt SHA-256:     1c05c68c34f9708415aada51f17e1b0092d2cea709bf4a94cd38114f9e73d7d9

Glyph coverage rule:
  GB2312 symbol rows + all 6,763 GB2312 hanzi (0xB0-0xF7) + ASCII/Latin + CJK
  punctuation + fullwidth forms + kana + common arrows/UI symbols, UNION every
  non-ASCII character appearing in `android/native/src/**/*.rs` and
  `android/native/java/*.java`. When new UI text uses non-GB2312 characters,
  re-run this script so they enter the bundled subset.

Usage:
  python -B scripts/ci/subset_android_fonts.py --download   # fetch + verify + subset
  python -B scripts/ci/subset_android_fonts.py --source-dir /path/to/downloaded-ttfs
Requires `fonttools` (only used at asset-generation time, never at app runtime).
"""
from __future__ import annotations

import argparse
import hashlib
import tempfile
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
NATIVE_SRC = ROOT / "android" / "native"
FONT_OUT_DIR = NATIVE_SRC / "fonts"

SOURCE_URLS = {
    "NotoSansSC-Regular.ttf": "https://fonts.gstatic.com/s/notosanssc/v41/k3kCo84MPvpLmixcA63oeAL7Iqp5IZJF9bmaG9_FnYw.ttf",
    "NotoSansSC-Bold.ttf": "https://fonts.gstatic.com/s/notosanssc/v41/k3kCo84MPvpLmixcA63oeAL7Iqp5IZJF9bmaGzjCnYw.ttf",
    "OFL.txt": "https://cdn.jsdelivr.net/gh/google/fonts@main/ofl/notosanssc/OFL.txt",
}
SOURCE_SHA256 = {
    "NotoSansSC-Regular.ttf": "450625c8d46ab3df97b7904ded955ec2746d17ec76740cb1e91d1ba63a0f89af",
    "NotoSansSC-Bold.ttf": "0066a522a1ac007c1d72bc4fccb114f80ff7294641c78cead9715bd14d43b9ea",
    "OFL.txt": "1c05c68c34f9708415aada51f17e1b0092d2cea709bf4a94cd38114f9e73d7d9",
}

# Fixed OpenType head.modified (seconds since 1904-01-01) for byte-identical output:
# Unix 2023-11-14 22:13:20 UTC (1_700_000_000) + Mac-to-Unix epoch delta (2_082_844_800).
FIXED_MODIFIED_TIMESTAMP = 2_082_844_800 + 1_700_000_000

KEEP_NAME_IDS = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 11, 13, 14, 16, 17]


def gb2312_codepoints() -> set[int]:
    """All assigned GB2312 codepoints in rows 0xA1-0xF7 (symbols + all 6763 hanzi)."""
    codepoints: set[int] = set()
    for hi in range(0xA1, 0xF8):
        for lo in range(0xA1, 0xFF):
            try:
                ch = bytes([hi, lo]).decode("gb2312")
            except UnicodeDecodeError:
                continue
            codepoints.add(ord(ch))
    return codepoints


def source_non_ascii_codepoints(src_root: Path = NATIVE_SRC) -> set[int]:
    codepoints: set[int] = set()
    paths = list(src_root.glob("src/**/*.rs")) + list(src_root.glob("java/*.java"))
    for path in sorted(paths):
        text = path.read_text(encoding="utf-8")
        for ch in text:
            if ord(ch) > 0x7F:
                codepoints.add(ord(ch))
    return codepoints


def collect_codepoints(src_root: Path = NATIVE_SRC) -> set[int]:
    codepoints: set[int] = set(range(0x20, 0x7F))
    codepoints |= set(range(0xA0, 0x180))  # Latin-1 + Latin Extended-A
    codepoints |= set(range(0x2000, 0x2070))  # general punctuation incl. … — •
    codepoints |= {0x20AC, 0x20BD, 0x20BF}  # currency symbols (€, ₽, ₿ if present)
    codepoints |= set(range(0x2100, 0x2150))  # letterlike (℃ ℉ ™ etc.)
    codepoints |= set(range(0x2190, 0x2200))  # arrows
    codepoints |= set(range(0x2460, 0x24FF))  # circled numbers
    codepoints |= set(range(0x25A0, 0x2600))  # geometric shapes (UI indicators)
    codepoints |= {0x2605, 0x2606, 0x2610, 0x2611, 0x2612, 0x26A0, 0x2713, 0x2714, 0x2715, 0x2718, 0x2728}
    codepoints |= set(range(0x3000, 0x3040))  # CJK symbols and punctuation
    codepoints |= set(range(0x3040, 0x3100))  # Hiragana + Katakana for filenames
    codepoints |= set(range(0xFF00, 0xFF61))  # fullwidth forms
    codepoints |= set(range(0xFFE0, 0xFFE6))  # fullwidth currency/signs
    codepoints |= gb2312_codepoints()
    codepoints |= source_non_ascii_codepoints(src_root)
    return codepoints


def subset_one(src_ttf: Path, dst_ttf: Path, weight: int, codepoints: set[int]) -> int:
    from fontTools import subset
    from fontTools.ttLib import TTFont

    options = subset.Options()
    options.hinting = False  # ab_glyph does not consume TrueType hint bytecode
    options.layout_features = ["kern"]
    options.name_IDs = KEEP_NAME_IDS
    options.name_legacy = True
    options.notdef_outline = True
    options.recommended_glyphs = True

    font = TTFont(src_ttf, recalcTimestamp=False)
    subsetter = subset.Subsetter(options=options)
    subsetter.populate(unicodes=sorted(codepoints))
    subsetter.subset(font)

    font["OS/2"].usWeightClass = weight
    if weight >= 700:
        font["head"].macStyle |= 0x01
        font["OS/2"].fsSelection = (font["OS/2"].fsSelection | 0x20) & ~0x40
    else:
        font["head"].macStyle &= ~0x01
        font["OS/2"].fsSelection = (font["OS/2"].fsSelection | 0x40) & ~0x20
    font["head"].modified = FIXED_MODIFIED_TIMESTAMP

    dst_ttf.parent.mkdir(parents=True, exist_ok=True)
    font.save(dst_ttf)
    return dst_ttf.stat().st_size


def verify_sha256(path: Path, expected: str) -> None:
    digest = hashlib.sha256(path.read_bytes()).hexdigest()
    if digest != expected:
        raise RuntimeError(f"SHA-256 mismatch for {path.name}: got {digest}, expected {expected}")


def download_sources(dest: Path) -> None:
    dest.mkdir(parents=True, exist_ok=True)
    for name, url in SOURCE_URLS.items():
        target = dest / name
        req = urllib.request.Request(url, headers={"User-Agent": "curl/7.88"})
        with urllib.request.urlopen(req, timeout=60) as response:
            target.write_bytes(response.read())
        verify_sha256(target, SOURCE_SHA256[name])


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    group = parser.add_mutually_exclusive_group(required=True)
    group.add_argument("--download", action="store_true", help="download official sources and verify SHA-256")
    group.add_argument("--source-dir", type=Path, help="directory containing downloaded NotoSansSC-*.ttf and OFL.txt")
    parser.add_argument("--out-dir", type=Path, default=FONT_OUT_DIR)
    args = parser.parse_args()

    with tempfile.TemporaryDirectory(prefix="noto-sc-src-") as tmp:
        src_dir = args.source_dir if args.source_dir else Path(tmp)
        if args.download:
            download_sources(src_dir)
        for name in ("NotoSansSC-Regular.ttf", "NotoSansSC-Bold.ttf"):
            verify_sha256(src_dir / name, SOURCE_SHA256[name])

        codepoints = collect_codepoints()
        reg_size = subset_one(
            src_dir / "NotoSansSC-Regular.ttf",
            args.out_dir / "NotoSansSC-Regular.ttf",
            400,
            codepoints,
        )
        bold_size = subset_one(
            src_dir / "NotoSansSC-Bold.ttf",
            args.out_dir / "NotoSansSC-Bold.ttf",
            700,
            codepoints,
        )
        args.out_dir.mkdir(parents=True, exist_ok=True)
        (args.out_dir / "OFL.txt").write_bytes((src_dir / "OFL.txt").read_bytes())

    print(
        f"wrote subsets for {len(codepoints)} codepoints to {args.out_dir}: "
        f"Regular={reg_size} bytes, Bold={bold_size} bytes"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
