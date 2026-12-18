# Grounding Your Book in Fact

*Researching Fiction and Non-Fiction with Inkhaven's Research Assistant.*

A complete, beginner-friendly guide to grounding the facts your book leans on —
from a first question to a fact-checked, cited knowledge base you can compose
from — using Inkhaven's built-in Research Assistant.

It assumes **no prior knowledge** of research *or* of Inkhaven: every idea is
defined where it first appears, and the book serves **fiction and non-fiction
authors equally**, splitting a task into two tracks wherever the work differs by
audience. The focus throughout is the **author's workflow** — what you do, in
what order, and why — not a feature tour.

It teaches with **diagrams** (built with [fletcher](https://typst.app/universe/package/fletcher))
rather than screenshots, which age badly, and it centres one idea: the **trust
ladder** — not all facts are equally trustworthy, and every fact you keep records
its rung (its *provenance*).

## Reading it

The compiled book is [`RESEARCH.pdf`](RESEARCH.pdf) (B5). To rebuild it from
source you need [Typst](https://typst.app):

```sh
typst compile Book/RESEARCH/RESEARCH.typ Book/RESEARCH/RESEARCH.pdf
```

Fonts are the ones Typst bundles (Libertinus + New Computer Modern + DejaVu Sans
Mono), so there is no font setup. The **first** compile fetches two packages from
the Typst universe — `fletcher` and its dependency `cetz` — which then cache
locally; after that it compiles offline.

## Status

**Complete** — nine parts, eighteen chapters, three appendices, and an afterword:

- **I — Grounding Your Book** *(written)*: why ground your book · the Research
  Assistant · your first fact
- **II — Authoritative Sources** *(written)*: structured facts & real places
  (Wikidata, GeoNames) · the literature & the library (OpenAlex, arXiv, Gutenberg)
  · the web, earned (`/web`, fact-check gate)
- **III — Trust & Cross-Checking** *(written)*: cross-checking a claim
  (`/triangulate` + the gate) · auditing everything you kept (`/factcheck`,
  verdict glyphs, `/whatswrong`) · strengthening what you keep (refutation gate,
  `/upgrade`, `/stale`)
- **IV — Computed Facts** *(written)*: facts you compute (`/calc` across real
  domains) and simulate (the World book) — the top of the trust ladder
- **V — Fiction's Own Facts** *(written)*: the facts you invented — `undisputed`
  (`u`, ※), excluded from `/factcheck`, checked for internal coherence by
  `/undisputed`
- **VI — Composing Out** *(written)*: composing from what you know (`/synthesize`,
  `/outline`, `/gaps`) · the bibliography that built itself (`/bibliography`,
  `--bibliography`)
- **VII — Working at Scale** *(written)*: headless research — `--batch` (closing
  the `/gaps` loop), `--import`, `--sync`, and the CLI twins
- **VIII — A Complete Walkthrough** *(written)*: one fact, end to end (novelist +
  historian in concert)
- **IX — Closing the Loop** *(written, 3.23)*: the manuscript cites its facts
  (`Ctrl+V @` → Tab, `Ctrl+V =`) · `/used` · `/unsupported` · `/questions` · stale
  citations · `/event` · `/about`
- **Appendices** *(written)*: command reference · the trust ladder & provenance ·
  glossary
- **About the author** afterword
- **III — Trust & Cross-Checking**: triangulation · fact-checking · refutation & upgrade
- **IV — Computed Facts**: `/calc` & the World book
- **V — Fiction's Own Facts**: undisputed (authorial) facts
- **VI — Composing Out**: synthesize · outline · gaps · bibliography
- **VII — Working at Scale**: headless research (`--batch`, `--import`, `--sync`)
- **VIII — A Complete Walkthrough**
- **IX — Closing the Loop**: the manuscript cites its facts + reference appendices

Closes with an **About the author** afterword.
