# Round 4: head/ear shape variations of the circle cat (black, green slit eyes, pink nose, pink inner ears, rim light).
# Writes design/cats/c-01.svg .. c-10.svg and sheet-c.png.
from make_cats import grad, svg, render, HERE
from make_cats_b import slit, NOSE, GRN
from make_cat_final import ugrad, EARS, EAR_IN

def mirror(d):
    """Mirror an absolute path (M/L/C/Q/Z with x,y pairs) around x=256."""
    res = []
    for p in d.split():
        if "," in p:
            cmd = "".join(ch for ch in p if ch.isalpha())
            xy = p.lstrip("MLCQZ")
            x, y = xy.split(",")
            res.append(f"{cmd}{512 - float(x):g},{y}")
        else:
            res.append(p)
    return " ".join(res)

def cat(head, ears_left, inner_left, eye_cy=300, dx=70, r=44, nose_dy=0, extra=""):
    ears = (ears_left, mirror(ears_left))
    inner = (inner_left, mirror(inner_left))
    rim = ('<g fill="none" stroke="url(#rim)" stroke-width="16" stroke-linejoin="round">' + "".join(f'<path d="{e}"/>' for e in ears)
           + head.format('') + '</g>')
    fill = "".join(f'<path fill="url(#f)" d="{e}"/>' for e in ears) + head.format('fill="url(#f)"')
    nose = NOSE if not nose_dy else f'<g transform="translate(0,{nose_dy})">{NOSE}</g>'
    eyes = slit(256 - dx, eye_cy, iris=GRN, r=r) + slit(256 + dx, eye_cy, iris=GRN, r=r)
    return svg(ugrad("f", "#34343e", "#1d1d24") + grad("ear", "#c98a8a", "#a86b6e") + ugrad("rim", "#6a6a7a", "#6a6a7a00", 50, 520),
               rim + fill + f'<path fill="url(#ear)" d="{inner[0]}"/><path fill="url(#ear)" d="{inner[1]}"/>' + eyes + nose + extra)

CIRCLE = '<circle cx="256" cy="296" r="176" {}/>'
EAR, INNER = EARS[0], EAR_IN[0]
SHORT_EAR = "M100,250 L112,124 C114,102 132,96 148,108 L232,150 Z"
SHORT_IN = "M130,196 L134,138 C135,128 144,124 151,130 L196,160 C172,168 148,180 130,196 Z"
ROUND_EAR = "M96,250 C88,180 92,110 118,78 C130,64 150,64 166,76 C196,98 220,118 238,136 Z"
ROUND_IN = "M126,186 C122,146 124,112 138,96 C146,88 156,88 166,96 C182,110 196,124 204,138 C176,148 148,164 126,186 Z"
WIDE_EAR = "M84,268 L80,96 C80,70 100,62 118,76 L210,140 Z"
WIDE_IN = "M108,200 L106,112 C106,100 116,96 124,104 L176,146 C152,158 128,176 108,200 Z"
POINT_EAR = "M112,236 L118,58 C119,44 132,40 140,52 L226,128 Z"
POINT_IN = "M136,176 L140,86 C141,76 150,74 155,82 L198,138 C176,146 154,158 136,176 Z"
TILT_EAR = "M100,250 L76,96 C72,72 92,60 112,72 L226,128 Z"
TILT_IN = "M124,184 L106,108 C104,96 114,90 124,96 L188,140 C164,150 142,164 124,184 Z"

CATS = [
    ("Circle (current)", cat(CIRCLE, EAR, INNER)),
    ("Circle, short ears", cat(CIRCLE, SHORT_EAR, SHORT_IN)),
    ("Circle, round-tip ears", cat(CIRCLE, ROUND_EAR, ROUND_IN)),
    ("Circle, wide-set ears", cat(CIRCLE, WIDE_EAR, WIDE_IN)),
    ("Circle, pointy ears", cat(CIRCLE, POINT_EAR, POINT_IN)),
    ("Circle, ears out", cat(CIRCLE, TILT_EAR, TILT_IN)),
    ("Soft oval", cat('<ellipse cx="256" cy="300" rx="188" ry="168" {}/>', EAR, INNER, eye_cy=304, dx=74, nose_dy=4)),
    ("Squircle", cat('<rect x="84" y="128" width="344" height="340" rx="150" {}/>', EAR, INNER, eye_cy=300)),
    ("Cheek fluff", cat('<path d="M256,120 C353,120 432,199 432,296 C432,330 424,352 412,372 L440,388 L404,398 C376,442 320,472 256,472 C192,472 136,442 108,398 L72,388 L100,372 C88,352 80,330 80,296 C80,199 159,120 256,120 Z" {}/>', EAR, INNER)),
    ("Small circle, big eyes", cat('<circle cx="256" cy="306" r="160" {}/>', SHORT_EAR, SHORT_IN, eye_cy=306, dx=68, r=50, nose_dy=10)),
]

def main():
    cells = []
    for i, (name, s) in enumerate(CATS, 1):
        (HERE / f"c-{i:02}.svg").write_text(s, encoding="utf-8")
        def uniq(t, k):
            for g in ("f", "ear", "rim"): t = t.replace(f'id="{g}"', f'id="{g}{k}"').replace(f'url(#{g})', f'url(#{g}{k})')
            return t
        small = uniq(s, f"{i}s").replace('width="512" height="512"', 'width="32" height="32"')
        big = uniq(s, f"{i}b").replace('width="512" height="512"', 'width="220" height="220"')
        cells.append(f'<div class="c"><div class="n">{i}. {name}</div>{big}<div class="s">{small}<span style="background:#fff;padding:4px;border-radius:6px;display:inline-flex">{small}</span></div></div>')
    html = ('<html><body style="margin:0;background:#0b0d12;font-family:Segoe UI,Arial;color:#e8e6e3">'
            '<style>.g{display:grid;grid-template-columns:repeat(5,250px);gap:14px;padding:16px}.c{background:#14171e;border-radius:14px;padding:10px;text-align:center}'
            '.n{font-weight:600;margin-bottom:4px}.s{display:flex;gap:10px;justify-content:center;align-items:center;margin-top:4px}</style>'
            f'<div class="g">{"".join(cells)}</div></body></html>')
    render(html, 1340, 640, HERE / "sheet-c.png")

if __name__ == "__main__":
    main()
