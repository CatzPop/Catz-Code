# Round 2: mixes of cat 10 (Minimal) and cat 3 (Black cat). Writes design/cats/b-01.svg .. and sheet-b.png.
from make_cats import HEAD_ROUND, HEAD_TALL, EAR_IN_TALL, EAR_IN_ROUND, grad, svg, render, HERE

def slit(cx, cy, iris, r=46, glint=True):
    s = f'<ellipse cx="{cx}" cy="{cy}" rx="{r}" ry="{r*0.92:.0f}" fill="{iris}"/><ellipse cx="{cx}" cy="{cy}" rx="{r*0.2:.0f}" ry="{r*0.78:.0f}" fill="#111014"/>'
    return s + (f'<circle cx="{cx+15}" cy="{cy-17}" r="8" fill="#fff"/>' if glint else "")
def roundeye(cx, cy, iris, r=44):
    return f'<circle cx="{cx}" cy="{cy}" r="{r}" fill="{iris}"/><circle cx="{cx}" cy="{cy+2}" r="{r*0.55:.0f}" fill="#111014"/><circle cx="{cx+12}" cy="{cy-12}" r="9" fill="#fff"/>'
def dot(cx, cy, r=30): return f'<circle cx="{cx}" cy="{cy}" r="{r}" fill="#111014"/><circle cx="{cx+9}" cy="{cy-9}" r="8" fill="#fff"/>'
def pair(fn, cy=300, dx=78, **k): return fn(256 - dx, cy, **k) + fn(256 + dx, cy, **k)
NOSE = '<path fill="#e79a9e" d="M244,352 L268,352 L256,366 Z" stroke="#e79a9e" stroke-width="8" stroke-linejoin="round"/>'
BLACK = grad("f", "#34343e", "#1d1d24")
YEL, AMB, GRN = "#f4c542", "#f0a830", "#8fd67a"

CATS = [
    ("Black, yellow slits", svg(BLACK, f'<path fill="url(#f)" d="{HEAD_ROUND}"/>' + pair(slit, iris=YEL) + NOSE)),
    ("Black, yellow round", svg(BLACK, f'<path fill="url(#f)" d="{HEAD_ROUND}"/>' + pair(roundeye, iris=YEL) + NOSE)),
    ("Black, green slits", svg(BLACK, f'<path fill="url(#f)" d="{HEAD_ROUND}"/>' + pair(slit, iris=GRN) + NOSE)),
    ("Black, tall ears", svg(BLACK + grad("ear", "#c98a8a", "#a86b6e"),
        f'<path fill="url(#f)" d="{HEAD_TALL}"/><path fill="url(#ear)" d="{EAR_IN_TALL[0]}"/><path fill="url(#ear)" d="{EAR_IN_TALL[1]}"/>' + pair(slit, iris=YEL, dx=72) + NOSE)),
    ("Grey, yellow slits", svg(grad("f", "#9aa0a8", "#7d838c"), f'<path fill="url(#f)" d="{HEAD_ROUND}"/>' + pair(slit, iris=YEL) + NOSE)),
    ("Black, amber glow", svg(BLACK + '<filter id="glow" x="-50%" y="-50%" width="200%" height="200%"><feGaussianBlur stdDeviation="10"/></filter>',
        f'<path fill="url(#f)" d="{HEAD_ROUND}"/>' + f'<g filter="url(#glow)" opacity="0.6">{pair(slit, iris=AMB, glint=False)}</g>' + pair(slit, iris=AMB))),
    ("Black, rim light", svg(BLACK + grad("rim", "#6a6a7a", "#6a6a7a00"),
        f'<path fill="url(#f)" d="{HEAD_ROUND}"/><path fill="none" stroke="url(#rim)" stroke-width="8" d="{HEAD_ROUND}"/>' + pair(slit, iris=YEL) + NOSE)),
    ("Black, eyes only", svg(BLACK, f'<path fill="url(#f)" d="{HEAD_ROUND}"/>' + pair(slit, iris=YEL, r=50))),
]

def main():
    cells = []
    for i, (name, s) in enumerate(CATS, 1):
        (HERE / f"b-{i:02}.svg").write_text(s, encoding="utf-8")
        def uniq(t, k):
            for g in ("f", "ear", "glow", "rim"): t = t.replace(f'id="{g}"', f'id="{g}{k}"').replace(f'url(#{g})', f'url(#{g}{k})')
            return t
        small = uniq(s, f"{i}s").replace('width="512" height="512"', 'width="32" height="32"')
        big = uniq(s, f"{i}b").replace('width="512" height="512"', 'width="220" height="220"')
        cells.append(f'<div class="c"><div class="n">{chr(64+i)}. {name}</div>{big}<div class="s">{small}<span style="background:#fff;padding:4px;border-radius:6px;display:inline-flex">{small}</span></div></div>')
    html = ('<html><body style="margin:0;background:#0b0d12;font-family:Segoe UI,Arial;color:#e8e6e3">'
            '<style>.g{display:grid;grid-template-columns:repeat(4,250px);gap:14px;padding:16px}.c{background:#14171e;border-radius:14px;padding:10px;text-align:center}'
            '.n{font-weight:600;margin-bottom:4px}.s{display:flex;gap:10px;justify-content:center;align-items:center;margin-top:4px}</style>'
            f'<div class="g">{"".join(cells)}</div></body></html>')
    render(html, 1090, 640, HERE / "sheet-b.png")

if __name__ == "__main__":
    main()
