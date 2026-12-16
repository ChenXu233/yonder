"""Verify the approved Yonder mark and its derived platform assets."""
from pathlib import Path
import unittest
import xml.etree.ElementTree as ET

from PIL import Image

ROOT = Path(__file__).resolve().parents[2]
SVG = "{http://www.w3.org/2000/svg}"
ANDROID = "{http://schemas.android.com/apk/res/android}"


class BrandAssets(unittest.TestCase):
    def setUp(self):
        self.root = ET.parse(ROOT / "assets/brand/yonder-mark.svg").getroot()
        self.paths = list(self.root.iter(SVG + "path"))

    def test_selected_single_wing_is_unchanged(self):
        self.assertEqual(len(self.paths), 4)
        self.assertEqual(self.paths[0].get("transform"), "rotate(-24 128 124)")
        self.assertEqual([p.get("fill") for p in self.paths], ["#009993", "#F44430", "#FF761F", "#FFBC36"])
        self.assertEqual(len([g for g in self.root.iter(SVG + "g") if g.get("id") == "yonder-fire-wing"]), 1)
        self.assertEqual(list(self.root.iter(SVG + "circle")), [])

    def test_web_and_android_reuse_the_same_geometry(self):
        self.assertEqual((ROOT / "server/web/public/favicon.svg").read_bytes(), (ROOT / "assets/brand/yonder-mark.svg").read_bytes())
        vector = ET.parse(ROOT / "android/native/res/drawable/yonder_mark.xml").getroot()
        shapes = list(vector.iter("path"))
        self.assertEqual([p.get(ANDROID + "pathData") for p in shapes], [p.get("d") for p in self.paths])
        self.assertEqual([p.get(ANDROID + "fillColor") for p in shapes], [p.get("fill") for p in self.paths])
        rotations = [g for g in vector.iter("group") if g.get(ANDROID + "rotation")]
        self.assertEqual(rotations[0].get(ANDROID + "rotation"), "-24")

    def test_application_and_mask_are_derived_from_color_source(self):
        with Image.open(ROOT / "assets/brand/yonder-mark-1024.png") as source:
            source = source.convert("RGBA")
            self.assertEqual(source.size, (1024, 1024))
            self.assertEqual(source.getchannel("A").getextrema(), (0, 255))
            with Image.open(ROOT / "assets/icon-256.png") as icon:
                expected = source.resize((256, 256), Image.Resampling.LANCZOS)
                self.assertEqual(icon.convert("RGBA").tobytes(), expected.tobytes())
            with Image.open(ROOT / "assets/brand/mark.png") as mask:
                self.assertEqual(mask.getchannel("A").tobytes(), source.getchannel("A").tobytes())

    def test_web_icons_use_the_approved_artwork(self):
        public = ROOT / "server/web/public"
        with Image.open(ROOT / "assets/brand/yonder-mark-1024.png") as source:
            source = source.convert("RGBA")
        for name, edge, content in (
            ("icon-192.png", 192, 192),
            ("icon-512.png", 512, 512),
            ("apple-touch-icon.png", 180, 156),
            ("icon-maskable-512.png", 512, 352),
        ):
            with self.subTest(name=name), Image.open(public / name) as actual:
                expected = source.resize((content, content), Image.Resampling.LANCZOS)
                if edge != content:
                    tile = Image.new("RGBA", (edge, edge), "#161A21")
                    tile.alpha_composite(expected, ((edge - content) // 2,) * 2)
                    expected = tile
                self.assertEqual(actual.size, (edge, edge))
                self.assertEqual(actual.convert("RGBA").tobytes(), expected.tobytes())
        base = source.resize((256, 256), Image.Resampling.LANCZOS)
        with Image.open(public / "favicon.ico") as icon:
            self.assertEqual(icon.ico.sizes(), {(n, n) for n in (16, 32, 48, 64, 128, 256)})
            for size in icon.ico.sizes():
                with self.subTest(size=size):
                    expected = base.resize(size, Image.Resampling.LANCZOS)
                    self.assertEqual(icon.ico.getimage(size).convert("RGBA").tobytes(), expected.tobytes())

    def test_tray_states_and_icon_have_all_sizes(self):
        sizes = {(n, n) for n in (16, 20, 24, 32, 40, 48, 64, 128, 256)}
        for path in [ROOT / "assets/icon.ico", *(ROOT / "assets/tray").glob("*.ico")]:
            with self.subTest(path=path.name), Image.open(path) as icon:
                self.assertEqual(icon.ico.sizes(), sizes)
        with Image.open(ROOT / "assets/tray/dark-controlled.ico") as controlled, Image.open(ROOT / "assets/tray/dark-idle.ico") as idle:
            self.assertNotEqual(controlled.convert("RGBA").tobytes(), idle.convert("RGBA").tobytes())

    def test_wordmark_is_outlined_and_windows_identity_is_distinct(self):
        for name in ("wordmark.svg", "horizontal-dark.svg", "horizontal-light.svg"):
            svg = ET.parse(ROOT / "assets/brand" / name).getroot()
            self.assertEqual(list(svg.iter(SVG + "text")), [])
            self.assertTrue(list(svg.iter(SVG + "path")))
        manifest = ET.parse(ROOT / "assets/windows.manifest").getroot()
        self.assertEqual(manifest.find("{urn:schemas-microsoft-com:asm.v1}assemblyIdentity").get("name"), "Yonder.Application")


if __name__ == "__main__":
    unittest.main()
