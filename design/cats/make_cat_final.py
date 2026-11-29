# Round 3: circle face, C's green slit eyes, D's tall ears, G's rim light. Writes design/cats/final.svg and preview-final.png.
from make_cats import grad, svg, render, HERE
from make_cats_b import slit, pair, NOSE, GRN
# A true circle face with D's tall ears behind it, and G's rim light around the outside.
EARS = ("M100,250 L106,86 C107,62 128,54 146,68 L232,128 Z", "M412,250 L406,86 C405,62 384,54 366,68 L280,128 Z")
EAR_IN = ("M128,182 L126,104 C126,92 136,88 144,96 L194,140 C170,150 146,164 128,182 Z", "M384,182 L386,104 C386,92 376,88 368,96 L318,140 C342,150 366,164 384,182 Z")
CIRCLE = '<circle cx="256" cy="296" r="176" {}/>'
# Rim first (strokes of ears + circle, 16 wide); the fills on top hide the inner half, so only the outside edge shows.
RIM = '<g fill="none" stroke="url(#rim)" stroke-width="16" stroke-linejoin="round">' + "".join(f'<path d="{e}"/>' for e in EARS) + CIRCLE.format("") + '</g>'
FILL = "".join(f'<path fill="url(#f)" d="{e}"/>' for e in EARS) + CIRCLE.format('fill="url(#f)"')
def ugrad(id, a, b, y1=50, y2=480):  # one gradient across all shapes, so ears and face join without a seam
    return f'<linearGradient id="{id}" gradientUnits="userSpaceOnUse" x1="0" y1="{y1}" x2="0" y2="{y2}"><stop offset="0" stop-color="{a}"/><stop offset="1" stop-color="{b}"/></linearGradient>'
S = svg(ugrad("f", "#34343e", "#1d1d24") + grad("ear", "#c98a8a", "#a86b6e") + ugrad("rim", "#6a6a7a", "#6a6a7a00", 50, 520),
        RIM + FILL + f'<path fill="url(#ear)" d="{EAR_IN[0]}"/><path fill="url(#ear)" d="{EAR_IN[1]}"/>' + pair(slit, iris=GRN, dx=70, r=44) + NOSE)

def main():
    (HERE / "final.svg").write_text(S, encoding="utf-8")
    def at(n): return S.replace('width="512" height="512"', f'width="{n}" height="{n}"')
    row = lambda bg: f'<div style="background:{bg};display:flex;gap:18px;align-items:center;padding:16px;border-radius:14px">' + "".join(at(n) for n in (16, 24, 32, 48, 64, 128)) + '</div>'
    html = ('<html><body style="margin:0;background:#0b0d12;font-family:Segoe UI,Arial;color:#e8e6e3;padding:16px;display:flex;gap:24px">'
            f'<div style="background:#14171e;border-radius:14px;padding:10px">{at(360)}</div>'
            f'<div style="display:flex;flex-direction:column;gap:16px;justify-content:center">{row("#14171e")}{row("#ffffff")}</div></body></html>')
    render(html, 940, 420, HERE / "preview-final.png")

if __name__ == "__main__":
    main()
