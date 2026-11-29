# Renders the Catz Code app icon (assets/cat.svg, an original wide-eyed tabby) and writes:
#   assets/cat.png      512px, embedded in the exe (window, tray, taskbar, in-app logo, phone page)
#   assets/icon.ico     16..256px, the exe/Explorer icon
#   assets/cat-512.png  512px, for a profile picture / README (same as cat.png)
# Run: python scripts/make_icon.py   (needs Pillow and Chrome or Edge for the SVG render)
import os, subprocess, tempfile
from pathlib import Path
from PIL import Image

ROOT = Path(__file__).resolve().parent.parent
ASSETS = ROOT / "assets"
BROWSERS = [r"C:\Program Files\Google\Chrome\Application\chrome.exe", r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe"]
RENDER = 2048  # render big, then downsample: smooth edges at every size

def render_svg() -> Image.Image:
    browser = next((b for b in BROWSERS if os.path.exists(b)), None)
    if not browser: raise SystemExit("needs Chrome or Edge to render the SVG")
    svg = (ASSETS / "cat.svg").read_text(encoding="utf-8")
    with tempfile.TemporaryDirectory() as tmp:
        html, png = Path(tmp) / "icon.html", Path(tmp) / "icon.png"
        html.write_text(f'<html><body style="margin:0;background:transparent">'
                        f'<div style="width:{RENDER}px;height:{RENDER}px">{svg.replace("width=\"512\" height=\"512\"", f"width=\"{RENDER}\" height=\"{RENDER}\"")}</div></body></html>', encoding="utf-8")
        subprocess.run([browser, "--headless=new", "--disable-gpu", "--hide-scrollbars", "--force-device-scale-factor=1",
                        "--default-background-color=00000000", f"--window-size={RENDER},{RENDER}", f"--screenshot={png}", html.as_uri()],
                       check=True, capture_output=True, timeout=60)
        return Image.open(png).convert("RGBA").crop((0, 0, RENDER, RENDER))

def main():
    big = render_svg()
    def at(s): return big.resize((s, s), Image.LANCZOS)
    at(512).save(ASSETS / "cat.png", optimize=True)
    at(512).save(ASSETS / "cat-512.png", optimize=True)
    at(256).save(ASSETS / "icon.ico", sizes=[(16, 16), (24, 24), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256)])
    # Preview at real sizes on the dashboard's dark background and on white, for checking.
    sizes = (16, 24, 32, 48, 64, 128, 256)
    w = sum(sizes) + 10 * (len(sizes) + 1)
    strip = Image.new("RGBA", (w, 2 * 266), (0x0b, 0x0d, 0x12, 255))
    strip.paste((255, 255, 255, 255), (0, 266, w, 532))
    for row in (0, 266):
        x = 10
        for s in sizes: strip.alpha_composite(at(s), (x, row + 5)); x += s + 10
    (ROOT / "target").mkdir(exist_ok=True)
    strip.save(ROOT / "target" / "icon-preview.png")

if __name__ == "__main__":
    main()
