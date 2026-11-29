# Writes 10 candidate cat icons (design/cats/cat-01.svg .. cat-10.svg) and a contact sheet (design/cats/sheet.png).
# Pick one, copy it to assets/cat.svg, then run scripts/make_icon.py.
import os, subprocess, tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
BROWSERS = [r"C:\Program Files\Google\Chrome\Application\chrome.exe", r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe"]

HEAD_ROUND = "M256,470 C140,470 64,408 64,316 C64,262 80,224 100,198 L92,96 C90,70 110,60 130,74 L200,126 C218,121 237,118 256,118 C275,118 294,121 312,126 L382,74 C402,60 422,70 420,96 L412,198 C432,224 448,262 448,316 C448,408 372,470 256,470 Z"
HEAD_WIDE = "M256,462 C130,462 48,404 48,322 C48,270 66,234 90,212 L84,118 C83,94 104,86 122,100 L196,150 C216,145 236,142 256,142 C276,142 296,145 316,150 L390,100 C408,86 429,94 428,118 L422,212 C446,234 464,270 464,322 C464,404 382,462 256,462 Z"
HEAD_TALL = "M256,476 C156,476 92,414 92,322 C92,264 106,222 124,194 L118,72 C117,48 138,40 154,56 L214,116 C228,112 242,110 256,110 C270,110 284,112 298,116 L358,56 C374,40 395,48 394,72 L388,194 C406,222 420,264 420,322 C420,414 356,476 256,476 Z"
EAR_IN_ROUND = ('M118,178 L114,112 C113,100 122,96 131,102 L176,136 C154,146 134,160 118,178 Z', 'M394,178 L398,112 C399,100 390,96 381,102 L336,136 C358,146 378,160 394,178 Z')
EAR_IN_WIDE = ('M106,196 L102,132 C102,120 111,116 120,122 L170,156 C146,166 124,180 106,196 Z', 'M406,196 L410,132 C410,120 401,116 392,122 L342,156 C366,166 388,180 406,196 Z')
EAR_IN_TALL = ('M140,172 L136,90 C136,78 146,74 154,82 L198,124 C176,136 156,152 140,172 Z', 'M372,172 L376,90 C376,78 366,74 358,82 L314,124 C336,136 356,152 372,172 Z')

def grad(id, a, b): return f'<linearGradient id="{id}" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="{a}"/><stop offset="1" stop-color="{b}"/></linearGradient>'

def eyes(style, iris, cy=290, dx=72, r=50):
    out = []
    for cx in (256 - dx, 256 + dx):
        if style == "round":
            out += [f'<circle cx="{cx}" cy="{cy}" r="{r}" fill="{iris}"/>', f'<circle cx="{cx}" cy="{cy+2}" r="{r*0.74:.0f}" fill="#1c1918"/>',
                    f'<circle cx="{cx+15}" cy="{cy-16}" r="{r*0.26:.0f}" fill="#fff"/>', f'<circle cx="{cx-13}" cy="{cy+16}" r="5" fill="#fff" opacity="0.9"/>']
        elif style == "dot":
            out += [f'<circle cx="{cx}" cy="{cy}" r="{r*0.62:.0f}" fill="#1c1918"/>', f'<circle cx="{cx+10}" cy="{cy-10}" r="{r*0.2:.0f}" fill="#fff"/>']
        elif style == "slit":
            out += [f'<ellipse cx="{cx}" cy="{cy}" rx="{r}" ry="{r*0.9:.0f}" fill="{iris}"/>', f'<ellipse cx="{cx}" cy="{cy}" rx="{r*0.22:.0f}" ry="{r*0.78:.0f}" fill="#1c1918"/>',
                    f'<circle cx="{cx+16}" cy="{cy-18}" r="9" fill="#fff"/>']
        elif style == "sleepy":
            out += [f'<path d="M{cx-36},{cy} C{cx-20},{cy+22} {cx+20},{cy+22} {cx+36},{cy}" stroke="#2a2420" stroke-width="10" fill="none" stroke-linecap="round"/>']
        elif style == "happy":
            out += [f'<path d="M{cx-34},{cy+12} C{cx-20},{cy-18} {cx+20},{cy-18} {cx+34},{cy+12}" stroke="#2a2420" stroke-width="11" fill="none" stroke-linecap="round"/>']
    return "".join(out)

def face(nose="#e8908e", mouth="#4a3f39", whisk="#5f5249", whisk_op=0.7, ny=344):
    m = ny + 20
    return (f'<path fill="{nose}" d="M238,{ny} C238,{ny-8} 274,{ny-8} 274,{ny} C274,{ny+9} 263,{ny+17} 256,{ny+20} C249,{ny+17} 238,{ny+9} 238,{ny} Z"/>'
            f'<path d="M256,{m} L256,{m+10} C252,{m+22} 238,{m+24} 230,{m+16} M256,{m+10} C260,{m+22} 274,{m+24} 282,{m+16}" stroke="{mouth}" stroke-width="6" fill="none" stroke-linecap="round" stroke-linejoin="round"/>'
            f'<g stroke="{whisk}" stroke-width="5" stroke-linecap="round" fill="none" opacity="{whisk_op}">'
            f'<path d="M168,{m+6} C146,{m} 124,{m-2} 100,{m}"/><path d="M170,{m+26} C148,{m+26} 126,{m+30} 104,{m+38}"/>'
            f'<path d="M344,{m+6} C366,{m} 388,{m-2} 412,{m}"/><path d="M342,{m+26} C364,{m+26} 386,{m+30} 408,{m+38}"/></g>')

def muzzle(color, cy=376): return f'<g fill="{color}"><circle cx="226" cy="{cy}" r="50"/><circle cx="286" cy="{cy}" r="50"/></g>'
def stripes(color, op=0.75): return (f'<g stroke="{color}" stroke-width="13" stroke-linecap="round" fill="none" opacity="{op}">'
                                     '<path d="M256,146 L256,190"/><path d="M220,154 L226,192"/><path d="M292,154 L286,192"/></g>')

def svg(defs, body): return f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 512 512" width="512" height="512"><defs>{defs}</defs>{body}</svg>'

def head(d, ears, fill, ear_fill="url(#ear)"): return f'<path fill="{fill}" d="{d}"/><path fill="{ear_fill}" d="{ears[0]}"/><path fill="{ear_fill}" d="{ears[1]}"/>'

EAR = grad("ear", "#f3bfb2", "#e3a194")
CATS = []

# 1 Grey tabby (current)
CATS.append(("Grey tabby", svg(grad("f", "#b9ab9a", "#8e7f70") + EAR,
    head(HEAD_ROUND, EAR_IN_ROUND, "url(#f)") + stripes("#6f6256") + muzzle("#f8f3ed") + eyes("round", "#8fb39a") + face())))
# 2 Orange tabby
CATS.append(("Orange tabby", svg(grad("f", "#f4b26f", "#de8743") + EAR,
    head(HEAD_ROUND, EAR_IN_ROUND, "url(#f)") + stripes("#c0662c", 0.8) + muzzle("#fff6ec") + eyes("round", "#9cc58a") + face(nose="#e98a7f"))))
# 3 Black cat, yellow slit eyes
CATS.append(("Black cat", svg(grad("f", "#3a3a44", "#22222a") + grad("ear", "#c98a8a", "#a86b6e"),
    head(HEAD_TALL, EAR_IN_TALL, "url(#f)") + eyes("slit", "#f4c542") + face(nose="#d98a8a", mouth="#0e0e12", whisk="#c9c9d4", whisk_op=0.55))))
# 4 White cat, blue eyes
CATS.append(("White cat", svg(grad("f", "#ffffff", "#e6e1dc") + EAR,
    head(HEAD_ROUND, EAR_IN_ROUND, "url(#f)") + eyes("round", "#7fb2e6") + face(whisk="#b9b0a8"))))
# 5 Tuxedo
CATS.append(("Tuxedo", svg(grad("f", "#33333b", "#1f1f26") + grad("ear", "#d9a0a0", "#b97f82"),
    head(HEAD_ROUND, EAR_IN_ROUND, "url(#f)") + '<path fill="#f6f3ef" d="M256,230 C230,280 170,320 168,380 C166,440 210,470 256,470 C302,470 346,440 344,380 C342,320 282,280 256,230 Z"/>'
    + eyes("round", "#9fd08f") + face(whisk="#9a9aa6"))))
# 6 Siamese
CATS.append(("Siamese", svg(grad("f", "#f3e6d4", "#e2cfb6") + grad("ear", "#7a5b4a", "#5e4436")
    + '<radialGradient id="mask" cx="50%" cy="50%" r="50%"><stop offset="0" stop-color="#6b4f40" stop-opacity="0.95"/><stop offset="1" stop-color="#6b4f40" stop-opacity="0"/></radialGradient>',
    head(HEAD_TALL, EAR_IN_TALL, "url(#f)", "url(#ear)") + '<ellipse cx="256" cy="372" rx="120" ry="100" fill="url(#mask)"/>'
    + eyes("round", "#5aa6e8") + face(nose="#4a3530", mouth="#2e211c", whisk="#f3e6d4", whisk_op=0.8))))
# 7 Calico
CATS.append(("Calico", svg(grad("f", "#fbf7f2", "#ece4da") + EAR,
    head(HEAD_WIDE, EAR_IN_WIDE, "url(#f)")
    + '<path fill="#e59a4e" d="M90,212 L84,118 C83,94 104,86 122,100 L196,150 C200,190 190,240 150,262 C112,282 70,280 52,290 C56,256 70,232 90,212 Z"/>'
    + '<path fill="#3b3434" d="M316,150 L390,100 C408,86 429,94 428,118 L422,212 C446,234 462,262 464,300 C430,290 380,286 352,250 C330,222 318,190 316,150 Z"/>'
    + f'<path fill="url(#ear)" d="{EAR_IN_WIDE[0]}"/><path fill="url(#ear)" d="{EAR_IN_WIDE[1]}"/>'
    + eyes("round", "#c9a44a", cy=300) + face(ny=352, whisk="#a89d92"))))
# 8 Sleepy grey
CATS.append(("Sleepy", svg(grad("f", "#a9b1bd", "#7f8896") + EAR,
    head(HEAD_WIDE, EAR_IN_WIDE, "url(#f)") + muzzle("#f4f4f6", 380) + eyes("sleepy", "", cy=300) + face(ny=350, whisk="#5d6470")
    + '<text x="400" y="150" font-family="Segoe UI, Arial" font-weight="700" font-size="58" fill="#c9d1dc">z</text>')))
# 9 Happy ginger, minimal dots
CATS.append(("Happy", svg(grad("f", "#f6c27c", "#e9a052") + EAR,
    head(HEAD_WIDE, EAR_IN_WIDE, "url(#f)") + muzzle("#fff4e6", 382) + eyes("happy", "", cy=300)
    + '<ellipse cx="150" cy="356" rx="30" ry="18" fill="#f08a7a" opacity="0.45"/><ellipse cx="362" cy="356" rx="30" ry="18" fill="#f08a7a" opacity="0.45"/>'
    + face(ny=350, nose="#e57f74", whisk="#b8763a"))))
# 10 Minimal: flat grey silhouette, dot eyes, no extras
CATS.append(("Minimal", svg(grad("f", "#9aa0a8", "#7d838c") + grad("ear", "#9aa0a8", "#9aa0a8"),
    f'<path fill="url(#f)" d="{HEAD_ROUND}"/>' + eyes("dot", "", cy=300, dx=78) +
    '<path fill="#f2a0a0" d="M244,352 L268,352 L256,366 Z" stroke="#f2a0a0" stroke-width="8" stroke-linejoin="round"/>')))

def render(html: str, w: int, h: int, out: Path):
    browser = next((b for b in BROWSERS if os.path.exists(b)), None)
    with tempfile.TemporaryDirectory() as tmp:
        p = Path(tmp) / "x.html"; p.write_text(html, encoding="utf-8")
        subprocess.run([browser, "--headless=new", "--disable-gpu", "--hide-scrollbars", "--force-device-scale-factor=1",
                        f"--window-size={w},{h}", f"--screenshot={out}", p.as_uri()], check=True, capture_output=True, timeout=60)

def main():
    cells = []
    for i, (name, s) in enumerate(CATS, 1):
        (HERE / f"cat-{i:02}.svg").write_text(s, encoding="utf-8")
        def uniq(t, k):  # gradient ids must be unique on the shared sheet page
            for g in ("f", "ear", "mask"): t = t.replace(f'id="{g}"', f'id="{g}{k}"').replace(f'url(#{g})', f'url(#{g}{k})')
            return t
        small = uniq(s, f"{i}s").replace('width="512" height="512"', 'width="32" height="32"')
        big = uniq(s, f"{i}b").replace('width="512" height="512"', 'width="220" height="220"')
        cells.append(f'<div class="c"><div class="n">{i}. {name}</div>{big}<div class="s">{small}<span style="background:#fff;padding:4px;border-radius:6px;display:inline-flex">{small}</span></div></div>')
    html = ('<html><body style="margin:0;background:#0b0d12;font-family:Segoe UI,Arial;color:#e8e6e3">'
            '<style>.g{display:grid;grid-template-columns:repeat(5,250px);gap:14px;padding:16px}.c{background:#14171e;border-radius:14px;padding:10px;text-align:center}'
            '.n{font-weight:600;margin-bottom:4px}.s{display:flex;gap:10px;justify-content:center;align-items:center;margin-top:4px}</style>'
            f'<div class="g">{"".join(cells)}</div></body></html>')
    render(html, 1340, 640, HERE / "sheet.png")

if __name__ == "__main__":
    main()
