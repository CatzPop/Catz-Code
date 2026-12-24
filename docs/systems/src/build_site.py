"""Builds ../index.html: the whole guide as one self-contained file (opens from disk).
Run after editing anything in this folder: python build_site.py
"""
import glob, os, re

here = os.path.dirname(os.path.abspath(__file__))
rd = lambda p: open(p, encoding="utf-8").read()

parts = sorted(glob.glob(os.path.join(here, "parts", "*.html")))
src = "\n".join(rd(p) for p in parts if not os.path.basename(p).startswith("00-"))
js = lambda s: s.replace("</script", "<\\/script")

html = f"""<!doctype html>
<html lang="en"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Catz Code systems</title>
<style>{rd(os.path.join(here, "app.css"))}</style>
</head><body>
<header id="top"><div id="logo">Catz Code systems</div><input id="q" placeholder="Search" autocomplete="off"><div id="prog"><span></span><div class="bar"><i></i></div></div></header>
<svg width="0" height="0" style="position:absolute"><defs><marker id="arr" viewBox="0 0 8 8" refX="7" refY="4" markerWidth="7" markerHeight="7" orient="auto"><path d="M0 0L8 4L0 8z" fill="#5b6a91"/></marker></defs></svg>
<nav id="side"></nav>
<main id="app"></main>
<template id="src">{src}</template>
<template id="deep">{rd(os.path.join(here, "deep.html"))}</template>
<script>{js(rd(os.path.join(here, "widgets.js")))}</script>
<script>{js(rd(os.path.join(here, "app.js")))}</script>
</body></html>"""
out = os.path.normpath(os.path.join(here, "..", "index.html"))
open(out, "w", encoding="utf-8", newline="\n").write(html)
print(out, len(html) // 1024, "KB")
