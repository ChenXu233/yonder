"""Build Yonder artwork from the approved SVG and outlined wordmark."""
from __future__ import annotations

import argparse
import copy
import os
from pathlib import Path
import subprocess
import tempfile
import xml.etree.ElementTree as ET

from PIL import Image, ImageDraw

ROOT = Path(__file__).resolve().parents[2]
BRAND = ROOT / "assets" / "brand"
SVG = "http://www.w3.org/2000/svg"
ET.register_namespace("", SVG)


def make_wordmark(font_path: Path) -> None:
    from fontTools.ttLib import TTFont
    from fontTools.varLib.instancer import instantiateVariableFont
    from fontTools.pens.boundsPen import BoundsPen
    from fontTools.pens.svgPathPen import SVGPathPen
    from fontTools.pens.transformPen import TransformPen

    font = TTFont(font_path)
    if "fvar" in font:
        axes = {axis.axisTag: axis.defaultValue for axis in font["fvar"].axes}
        axes.update(wght=700, opsz=32)
        font = instantiateVariableFont(font, axes, inplace=True)
    glyphs = font.getGlyphSet()
    cmap = font.getBestCmap()
    pen = SVGPathPen(glyphs)
    bounds = BoundsPen(glyphs)
    advance = 0
    previous = ""
    for char in "Yonder":
        if previous == "Y" and char == "o":
            advance -= 100
        name = cmap[ord(char)]
        transform = (1, 0, 0, -1, advance, 0)
        glyphs[name].draw(TransformPen(pen, transform))
        glyphs[name].draw(TransformPen(bounds, transform))
        advance += font["hmtx"][name][0] - 30
        previous = char
    x0, y0, x1, y1 = bounds.bounds
    width, height = x1 - x0, y1 - y0
    root = ET.Element(f"{{{SVG}}}svg", {"viewBox": f"0 0 {width:g} {height:g}", "role": "img", "aria-label": "Yonder"})
    ET.SubElement(root, f"{{{SVG}}}title").text = "Yonder"
    ET.SubElement(root, f"{{{SVG}}}path", {"fill": "#FFFFFF", "transform": f"translate({-x0:g} {-y0:g})", "d": pen.getCommands()})
    ET.indent(root)
    (BRAND / "wordmark.svg").write_bytes(ET.tostring(root, encoding="utf-8") + b"\n")


def svg_inner(path: Path) -> list[ET.Element]:
    source = ET.parse(path).getroot()
    return [copy.deepcopy(node) for node in source if node.tag not in {f"{{{SVG}}}title", f"{{{SVG}}}desc"}]


def horizontal(dark: bool) -> None:
    root = ET.Element(f"{{{SVG}}}svg", {"width": "950", "height": "230", "viewBox": "0 0 950 230", "role": "img", "aria-labelledby": "title desc"})
    ET.SubElement(root, f"{{{SVG}}}title", {"id": "title"}).text = "Yonder · 彼方"
    ET.SubElement(root, f"{{{SVG}}}desc", {"id": "desc"}).text = "心向彼方，振翅翱翔。基于 Farwing 的独立多平台发行版。"
    mark = ET.SubElement(root, f"{{{SVG}}}g", {"transform": "translate(24 13) scale(.796875)"})
    mark.extend(svg_inner(BRAND / "yonder-mark.svg"))
    source = ET.parse(BRAND / "wordmark.svg").getroot()
    _, _, w, h = map(float, source.attrib["viewBox"].split())
    factor = min(630 / w, 140 / h)
    group = ET.SubElement(root, f"{{{SVG}}}g", {"transform": f"translate(276 {(230-h*factor)/2:g}) scale({factor:g})"})
    for node in svg_inner(BRAND / "wordmark.svg"):
        for shape in node.iter():
            if "fill" in shape.attrib:
                shape.set("fill", "#F4F7FB" if dark else "#102C40")
        group.append(node)
    ET.indent(root)
    name = "horizontal-dark.svg" if dark else "horizontal-light.svg"
    (BRAND / name).write_bytes(ET.tostring(root, encoding="utf-8") + b"\n")


def browser_path(explicit: str | None) -> Path:
    candidates = [explicit] if explicit else [
        os.environ.get("PROGRAMFILES(X86)", "C:/Program Files (x86)") + "/Microsoft/Edge/Application/msedge.exe",
        os.environ.get("PROGRAMFILES", "C:/Program Files") + "/Google/Chrome/Application/chrome.exe",
    ]
    for item in candidates:
        if item and Path(item).is_file():
            return Path(item)
    raise SystemExit("Pass --browser with an installed Chromium/Edge executable")


def render(browser: Path, source: Path, dest: Path, width: int, height: int, work: Path) -> Image.Image:
    html = work / "render.html"
    html.write_text("<!doctype html><style>html,body{margin:0;background:transparent;overflow:hidden}img{display:block}</style>" +
                    f'<img src="{source.as_uri()}" width="{width}" height="{height}">', encoding="utf-8")
    args = [str(browser), "--headless", "--disable-gpu", "--no-first-run", "--no-default-browser-check",
            "--disable-background-networking", "--disable-extensions", "--disable-sync", "--hide-scrollbars",
            "--force-device-scale-factor=1", "--default-background-color=00000000",
            f"--user-data-dir={work / 'profile'}", f"--window-size={width},{height}",
            f"--screenshot={dest}", html.as_uri()]
    subprocess.run(args, check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=60)
    image = Image.open(dest).convert("RGBA")
    if image.size != (width, height) or image.getchannel("A").getextrema() != (0, 255):
        raise RuntimeError(f"Unexpected raster size or opaque background for {dest}")
    return image


def save_ico(image: Image.Image, path: Path) -> None:
    sizes = [(n, n) for n in (16, 20, 24, 32, 40, 48, 64, 128, 256) if n <= image.width]
    image.save(path, format="ICO", sizes=sizes)


def web_icons(mark: Image.Image, icon: Image.Image) -> None:
    public = ROOT / "server" / "web" / "public"
    (public / "favicon.svg").write_bytes((BRAND / "yonder-mark.svg").read_bytes())
    icon.save(public / "favicon.ico", format="ICO", sizes=[(n, n) for n in (16, 32, 48, 64, 128, 256)])
    for size in (192, 512):
        mark.resize((size, size), Image.Resampling.LANCZOS).save(public / f"icon-{size}.png")
    for name, edge, content in (("apple-touch-icon.png", 180, 156), ("icon-maskable-512.png", 512, 352)):
        tile = Image.new("RGBA", (edge, edge), "#161A21")
        tile.alpha_composite(mark.resize((content, content), Image.Resampling.LANCZOS), ((edge - content) // 2,) * 2)
        tile.save(public / name)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--font", type=Path, help="Inter variable font, only needed to rebuild wordmark.svg")
    parser.add_argument("--browser", help="Chromium/Edge executable")
    args = parser.parse_args()
    if args.font:
        make_wordmark(args.font)
    if not (BRAND / "wordmark.svg").is_file():
        raise SystemExit("wordmark.svg is absent; pass --font with Inter variable font")
    horizontal(False)
    horizontal(True)
    root = ET.parse(BRAND / "wordmark.svg").getroot()
    _, _, w, h = map(float, root.attrib["viewBox"].split())
    (ROOT / "target").mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="yonder-brand-", dir=ROOT / "target") as temporary:
        work = Path(temporary).resolve()
        mark = render(browser_path(args.browser), (BRAND / "yonder-mark.svg").resolve(),
                      BRAND / "yonder-mark-1024.png", 1024, 1024, work)
        mask = Image.new("RGBA", mark.size, "white")
        mask.putalpha(mark.getchannel("A"))
        mask.save(BRAND / "mark.png")
        render(browser_path(args.browser), (BRAND / "wordmark.svg").resolve(),
               BRAND / "wordmark.png", round(w * 384 / h), 384, work)
        icon = mark.resize((256, 256), Image.Resampling.LANCZOS)
        icon.save(ROOT / "assets" / "icon-256.png")
        save_ico(mark, ROOT / "assets" / "icon.ico")
        web_icons(mark, icon)
        for mode, ink in (("light", "#142C40"), ("dark", "#F5F8FC")):
            for state in ("idle", "controlled", "disabled"):
                tray = Image.new("RGBA", mark.size, "#8D969F" if state == "disabled" else ink)
                tray.putalpha(mark.getchannel("A"))
                if state == "controlled":
                    draw = ImageDraw.Draw(tray)
                    draw.ellipse((648, 648, 992, 992), fill="#F44430", outline="#101E31" if mode == "dark" else "#FFFFFF", width=48)
                save_ico(tray, ROOT / "assets" / "tray" / f"{mode}-{state}.ico")
    print("Built Yonder application, tray and wordmark assets from the approved mark")


if __name__ == "__main__":
    main()
