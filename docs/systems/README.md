# Catz Code systems guide

**To read it, open `index.html` in a browser.** It is one self-contained file and works straight from disk.

It explains how every part of the app works and why it was built that way, with a few interactive labs.
Start with "Getting started", then the Foundations pages. Where the guide and the code disagree, the code is right.

## Updating it
Everything the page is built from is in `src/`. Edit there, then rebuild:

    python docs/systems/src/build_site.py

and commit the regenerated `index.html` together with your change.

- `src/parts/*.html`: the chapters. Each `<section class="page" data-ch="NN Title">` belongs to the topic
  whose `n` is `NN`; each `h2` becomes a section in the sidebar, a `div.why` a design note, a `div.gap` goes
  under "What is unfinished", a `div.files` under "Where it lives in the code".
- `src/deep.html`: Getting started, the labs and the deep dives, one `<article data-topic="...">` per topic.
- `src/app.js`: pages, sidebar and search. The list of pages is `CATS` and `TOPICS` at the top.
- `src/widgets.js`: the labs. Each copies a rule of the app; the function it copies is named above it.
- `src/app.css`: the look.

When you change a rule or a constant in the app, update its page so the guide stays true. The repository is
public: made-up names only, and no open security problems in "What is unfinished".
