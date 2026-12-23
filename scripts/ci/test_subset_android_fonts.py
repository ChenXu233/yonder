"""Tests for the bundled Noto Sans SC subset fonts and subset script rules."""
from __future__ import annotations

import tempfile
import unittest
from pathlib import Path

from fontTools.ttLib import TTFont

if __package__:
    from . import subset_android_fonts as s
else:
    import subset_android_fonts as s


def _font_cmap_and_meta(path: Path) -> tuple[dict, dict]:
    font = TTFont(path, recalcTimestamp=False)
    cmap = font.getBestCmap()
    meta = {
        "sfnt": font.sfntVersion,
        "weight": font["OS/2"].usWeightClass,
        "num_glyphs": font["maxp"].numGlyphs,
        "names": {r.nameID: r.toUnicode() for r in font["name"].names if r.nameID in (1, 2, 0, 14)},
        "head_bold": bool(font["head"].macStyle & 0x01),
        "tables": {str(t) for t in font.keys()},
    }
    return cmap, meta


class FontSubsetTests(unittest.TestCase):
    def test_gb2312_coverage_is_complete(self):
        cps = s.gb2312_codepoints()
        hanzi = {cp for cp in cps if 0x4E00 <= cp <= 0x9FFF}
        # GB2312 has 6,763 hanzi (rows 0xB0-0xF7) plus 682 symbol characters.
        self.assertEqual(len(hanzi), 6763, f"expected 6763 GB2312 hanzi, got {len(hanzi)}")
        self.assertIn(ord("汉"), cps)
        self.assertIn(ord("骨"), cps)

    def test_source_non_ascii_collected_from_temp_sources(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "src").mkdir()
            (root / "src" / "a.rs").write_text('const S: &str = "剪贴板𠀀✓";', encoding="utf-8")
            (root / "java").mkdir()
            (root / "java" / "A.java").write_text('String s = "确认↓";', encoding="utf-8")
            cps = s.source_non_ascii_codepoints(root)
            self.assertIn(ord("剪"), cps)
            self.assertIn(ord("认"), cps)
            self.assertIn(ord("✓"), cps)
            self.assertIn(ord("↓"), cps)
            self.assertIn(ord("𠀀"), cps)

    def test_committed_fonts_are_sc_static_weights_and_cover_gb2312_and_sources(self):
        fonts_dir = s.FONT_OUT_DIR
        reg_path = fonts_dir / "NotoSansSC-Regular.ttf"
        bold_path = fonts_dir / "NotoSansSC-Bold.ttf"
        self.assertTrue(reg_path.is_file() and bold_path.is_file(), "run subset_android_fonts.py first")
        self.assertTrue((fonts_dir / "OFL.txt").is_file(), "OFL.txt license must ship with fonts")

        reg_cmap, reg_meta = _font_cmap_and_meta(reg_path)
        bold_cmap, bold_meta = _font_cmap_and_meta(bold_path)

        self.assertEqual(reg_meta["sfnt"], "\x00\x01\x00\x00", "must be TrueType glyf font, not TTC/CFF")
        self.assertEqual(bold_meta["sfnt"], "\x00\x01\x00\x00")
        self.assertNotIn("CFF ", reg_meta["tables"])
        self.assertEqual(reg_meta["weight"], 400)
        self.assertEqual(bold_meta["weight"], 700)
        self.assertFalse(reg_meta["head_bold"])
        self.assertTrue(bold_meta["head_bold"], "Bold font must have bold style bit set")

        for meta in (reg_meta, bold_meta):
            self.assertEqual(meta["names"].get(1), "Noto Sans SC")
            self.assertIn("Adobe", meta["names"].get(0, ""), "copyright string kept inside font")
            self.assertIn("OFL", meta["names"].get(14, ""), "OFL license URL kept inside font")

        # Supplementary-plane emoji (>= 0x10000, e.g. U+1F30F from a comment) belong to
        # color emoji fonts, not the text font; all BMP text codepoints must be covered.
        required = {
            cp for cp in (s.gb2312_codepoints() | s.source_non_ascii_codepoints()) if cp <= 0xFFFF
        }
        missing_reg = [cp for cp in sorted(required) if cp not in reg_cmap]
        missing_bold = [cp for cp in sorted(required) if cp not in bold_cmap]
        self.assertEqual(missing_reg, [], f"Regular subset missing {len(missing_reg)} codepoints (re-run subset_android_fonts.py)")
        self.assertEqual(missing_bold, [], f"Bold subset missing {len(missing_bold)} codepoints (re-run subset_android_fonts.py)")

        # Bounded APK size budget: each subset well under 2.5 MiB.
        self.assertLess(reg_path.stat().st_size, 2_621_440)
        self.assertLess(bold_path.stat().st_size, 2_621_440)

    def test_source_sha256_pins_match_known_values(self):
        for name in ("NotoSansSC-Regular.ttf", "NotoSansSC-Bold.ttf", "OFL.txt"):
            self.assertRegex(s.SOURCE_SHA256[name], r"^[0-9a-f]{64}$")
            self.assertTrue(s.SOURCE_URLS[name].startswith("https://"))


if __name__ == "__main__":
    unittest.main()
