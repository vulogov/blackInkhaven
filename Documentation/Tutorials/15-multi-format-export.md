# 15 — Multi-format export: Markdown, TeX, EPUB

Inkhaven 1.2.3 grows the exporter from PDF-only to a family of
formats, all generated in-process from the same combined `.typ`
source. No `pandoc`, no `tex live` install, no external binaries.

| Format    | Backend                          | Notes |
| --------- | -------------------------------- | ----- |
| `typst`   | (none — pass-through)            | The concatenated `.typ` source. |
| `pdf`     | the `typst` CLI on PATH          | Same path as 1.1+. |
| `markdown`| in-process converter             | The Typst subset inkhaven actually emits: headings, lists, emphasis, `#image(…)` / `#figure(image(…))` with caption, inline `#footnote[…]` (→ `[^N]` + a definition list), and `@key`/`@key[locus]` references (→ pandoc `[@key]`). |
| `tex`     | [`tylax`](https://crates.io/crates/tylax) (pure Rust) | Wraps tylax's `typst_document_to_latex`; adds a minimal `\documentclass{book}` preamble when missing. |
| `epub`    | the rich `inkhaven epub` builder | Multi-chapter EPUB3 — a `nav` entry per chapter, embedded images, footnote popups, cover (3.4.0 — the CLI routes to the same builder as `inkhaven epub`, not the older single-chapter converter). |

## CLI: `inkhaven export <format>`

The format is the **first positional argument** (defaults to
`typst`). The `--output` flag picks the destination; for `pdf`
and `epub` it is required because both produce binary or
multi-file artefacts that have nowhere sensible to stream.

```sh
# Concatenated Typst (default) — pipes to stdout
inkhaven export typst

# Markdown to stdout
inkhaven export markdown

# Or save it to a file
inkhaven export markdown -o draft.md

# LaTeX via tylax — preamble + body, ready for `xelatex draft.tex`
inkhaven export tex -o draft.tex

# EPUB3 archive
inkhaven export epub -o draft.epub
```

EPUB metadata uses the project directory name as the title; if
you want something nicer, pass `--book-name` (see below).

## Cited facts in the export (3.24)

A paragraph that cites facts from the Facts book (`Ctrl+V @` → Tab,
or `inkhaven research --cite`) can take its evidence with it.
Nothing changes until you ask: `--citations` picks the shape, and
`export.citations` in `inkhaven.hjson` sets it once for the project.

```sh
# One #footnote[…] per cited fact — real footnotes in PDF, Markdown, TeX
inkhaven export pdf --citations footnotes -o draft.pdf

# Superscript markers and a trailing "Notes" section numbered per chapter
inkhaven export markdown --citations endnotes -o draft.md

# Only the Sources @key after the last sentence; the bibliography does the rest
inkhaven export typst --citations keys -o draft.typ

# Leave out facts that have no Sources entry; mark links whose paragraph
# changed after citing "(stale)"
inkhaven export pdf --citations footnotes --strict-citations -o draft.pdf
```

What goes into a note is tiered. When the fact's provenance resolves
to an entry in the Sources book (a `doi:` or `openalex:` / `arxiv:`
detail that matches an entry's `doi` or `note`), the note is the bare
`@key`. Otherwise it is the fact's first sentence and its provenance
line (`manual entry`, `wikidata: Q…`, `model · from query: …`).
`--strict-citations` keeps only the first tier. Notes attach after
the paragraph's **last prose line**, so a closing `#image(…)` keeps
its own line, and `keys` never repeats a key you already typed.

Whenever a `@key` lands in a Typst or PDF export written with `-o`,
the Sources book is compiled to `sources.bib` beside the output and
the source closes with `#bibliography("sources.bib", …)` unless you
placed one yourself; `typst compile` then resolves the citation.
The HTML site has no footnotes, so `footnotes` and `endnotes` both
become a superscript marker and a numbered **Notes** list at the end
of each page. On the site a `@key` the Sources book knows — in the
prose or in a note — reads as a citation in `sources.bibliography_style`,
the style Typst uses (`[3, p. 12]` under the default `ieee`,
*(Quill 1848, 12)* under `chicago-author-date`; 3.27), and links to its
entry on a generated `bibliography.html` of the works the site cites; an
unknown key stays visible as `[@key]`. In a Typst or PDF export with
`endnotes`, each chapter gets its own Notes section even when two
chapters share a title (3.25).

The EPUB (3.27) follows `export.citations` too: `footnotes` and
`endnotes` both become its popup footnotes, `keys` adds the `@key`s, and
every cite links to a closing **Bibliography** chapter in the same style.
Markdown keeps pandoc's `[@key]` unless `export.markdown.citations` is
`rendered`. `inkhaven docx` and `inkhaven manuscript` are not touched by
this flag. The TUI's `Ctrl+B O` extra formats and
`Ctrl+V` markdown follow `export.citations`.

The exporter prints one line to stderr when citations are on —
`citations: footnotes · 3 note(s) on 2 paragraph(s)` — and counts
any link it left out, so a strict export never drops a fact silently.

## Picking one book in a multi-book project

A project can host several user books (`Story`, `Sequel`,
`Workbook`, …). Before 1.2.3 the exporter walked every top-level
node — including the system Help / Typst books — and concatenated
their paragraphs. That was almost always wrong.

1.2.3 changes the default: the exporter scopes to **user books
only**, and when there's more than one it refuses to guess.

```sh
# Single user book → implicit
inkhaven export markdown

# Two or more → must disambiguate
inkhaven export markdown
# inkhaven: store error: export: project has 2 user books —
#   pass --book-name <name>. Available: `Story`, `Workbook`

inkhaven export markdown --book-name "Story"
```

Match is case-insensitive against `Node.title` and falls back to
slug match, so `--book-name story` works too. System books
(Help / Scripts / Typst / Prompts / Places / Characters / Notes /
Artefacts / Research) are excluded everywhere — they're
inkhaven internals, not manuscript content.

## TUI: Ctrl+B O with extra formats

`Ctrl+B O` ("take the book") has always copied the compiled PDF
into the launch cwd with a timestamped filename
(`<book-slug>-YYYYDDMM-HHMM.pdf`). In 1.2.3 it can also produce
markdown / tex / epub side-by-side, gated by `output.extra_formats`
in `inkhaven.hjson`:

```hjson
output: {
  // Generated alongside the PDF on every Ctrl+B O.
  // Unknown entries log a WARN and are skipped.
  // Per-format errors land on the status bar but never abort
  // the take — the PDF the user asked for is already on disk
  // before extras run.
  extra_formats: ["markdown", "tex", "epub"]
}
```

After a successful `Ctrl+B O` you'll see something like:

```
Took the book · /path/story-20262105-1430.pdf · extras:
  story-20262105-1430.md, story-20262105-1430.tex,
  story-20262105-1430.epub  (source PDF: artefacts/story/main.pdf)
```

The same combined-`.typ` source feeds every converter, so the
markdown in the standalone `.md` is byte-identical to the
markdown that ended up inside the `.epub`.

## TUI: Ctrl+V — markdown extraction

`Ctrl+V` is a new third meta prefix (alongside `Ctrl+B` and
`Ctrl+Z`). Two suffix chords cover the "I want a markdown
snippet right now" workflow:

| Focus     | Chord       | Result |
| --------- | ----------- | ------ |
| Editor    | `Ctrl+V` `1`| Markdown of the open paragraph's **buffer** (live in-memory text — unsaved edits flow through). |
| Editor    | `Ctrl+V` `2`| Markdown of the containing subchapter's subtree (falls back to the chapter if no subchapter wraps the paragraph). |
| Tree      | `Ctrl+V` `1`| Markdown of the tree-cursor's node **and all descendants**. |

In 1.2.4+ each chord opens a **save-as picker** with the
default `<slug>-YYYYDDMM-HHMM.md` path pre-filled. Bare Enter
writes there (mimics 1.2.3 behaviour exactly). Edit the path
before Enter to write elsewhere — useful for "stash it next to
my notes" workflows.

The status bar reports the destination on success:

```
view: wrote /Users/you/project-dir/the-storm-20262105-1430.md
```

`--status=<floor>` works for the equivalent CLI form:

```sh
inkhaven export markdown --status=ready -o ready-only.md
```

Keeps only paragraphs whose status sits at or above the named
rung of the ladder. See `Documentation/Tutorials/14-document-status.md`
for the ladder shape.

## Format-specific notes

### Markdown converter (`src/export/markdown.rs`)

Handles the Typst subset inkhaven itself emits:

- `= H1` / `== H2` / … → `#` / `##` / …
- `*bold*` → `**bold**`, `_italic_` → `*italic*`
- Bullet (`- foo`) and ordered (`+ foo` → `1. foo`) lists
- `#image("p.png", caption: "alt")` and `#figure(image("p.png"), caption: [alt])`
  → `![alt](p.png)`
- inline `#footnote[body]` → a `[^N]` marker plus a `[^N]: body` definition list
  at the end (3.4.0)
- `@key` / `@key[locus]` references → pandoc-style `[@key]` / `[@key, locus]` (3.4.0)
- Anything else starting with `#` is preserved verbatim inside
  an inline-code span so you can see what was un-converted

Still **lossy** (math, tables, and multi-line `#figure(…)` blocks are out of
scope), but a good deal less so than before — the goal is "readable, largely
faithful text you can share / paste / re-format."

### tex converter (`src/export/tex.rs`)

Pure delegation to [`tylax`](https://github.com/scipenai/tylax)'s
`typst_document_to_latex`. We add a minimal `\documentclass{book}`
preamble (with `inputenc`, `fontenc`, `graphicx`, `hyperref`) when
tylax's output doesn't already include one, so the resulting
`.tex` compiles standalone under `xelatex` or `pdflatex` without
hand-editing.

If tylax can't translate something it leaves an inline comment in
the LaTeX — we don't second-guess, the file is what it is.

### EPUB writer

**CLI `inkhaven export epub` uses the rich builder** (`src/epub.rs`, the
same as `inkhaven epub`) as of 3.4.0: a `nav` entry per chapter, embedded
`NodeKind::Image` figures, EPUB3 footnote popups, and a cover (drop a `cover.png`
next to `inkhaven.hjson`). Because it re-reads the book from the store, the
export-pipeline filters (`--status` / `--tag` / `--profile` / `--blind`) don't
apply to EPUB — a note is printed if you pass them.

The older minimal single-chapter converter (`src/export/epub.rs`, markdown →
XHTML via `pulldown-cmark`) is retained only for the Bund `ink.export.epub` word
and the TUI's batch `output.extra_formats` builder, which produce an in-memory
artefact from a combined-markdown string rather than reading the book structure.

## Troubleshooting

- **`epub export needs --output <path.epub>`** — EPUB is a binary
  zip; there's no streaming-to-stdout shape for it. Pass `-o`.
- **`the typst binary is not on PATH`** — `pdf` export still
  shells out to the `typst` CLI. If you don't have it, use
  `inkhaven export typst -o draft.typ` and feed `draft.typ` into
  whichever `typst` you do have.
- **Extras silently missing after Ctrl+B O** — check the status
  bar for `extra format X error`. The PDF take never aborts on
  extras failures so the message is the only signal.

## See also

- [`09-exporting-to-typst-and-pdf.md`](09-exporting-to-typst-and-pdf.md)
  — the original Typst/PDF workflow.
- [`../CONFIGURATION.md`](../CONFIGURATION.md) — every HJSON field
  including the `output:` stanza.
