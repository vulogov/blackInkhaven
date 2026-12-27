# REVISE-SHIP — What Changed, and What Ships (3.27.0 track proposal)

| | |
|---|---|
| **Status** | **Proposed 2026-12-24 for 3.27.0** · phases RS-A … RS-M in three strands · decisions D1–D10 **confirmed 2026-12-24 as proposed** · RS-A, RS-B built 2026-12-24 · RS-C … RS-E, RS-G, RS-K built 2026-12-25/26 · RS-M, RS-L built 2026-12-26 · RS-H, RS-I, RS-F, RS-J built 2026-12-27 — track complete |
| **Builds on** | The reader family and the Editorial Pass (SENTINEL, KEN, BONDS, LECTOR, CHORUS/Inner Stylist, CANON reader; `cli::editorial::collect`), CHRONICLE (milestones), CANON (decision ledger), INTENT (`intent::consult_raw`), the Output pane, LANG-PROSE (`#lang` spans, hover card, prosody, eras), the HTML Language appendix (TDOC-4.4), Sources/`sources.bib`, RESRCH-ANSWER (fact card, endnotes, `/drift`, `/anachronism`, `--check`), RESRCH-READ (Zotero, `/claims`, open-access metadata) |
| **Theme** | Three things Inkhaven knows stop at the edge of the tool. **The readers do not know what changed.** Every run re-reads the whole book, findings have no stable identity, a dismissed finding returns when its wording moves, and nothing can say "this revision broke these three things". **The conlang does not reach the reader.** A `#lang` span keeps its language tag but loses its font in EPUB and HTML, never carries a gloss or pronunciation, leaks as raw markup into the Shunn manuscript, and the Language appendix is HTML-only and lists the whole dictionary. **Research does not reach the reader either.** EPUB has no citations at all, citation style is a Typst-only setting, nothing checks whether a cited paper was retracted, and the editor itself shows only Typst errors in its gutter. REVISE-SHIP makes the readers revision-aware, and makes the conlang and the research ship with the book in every format. |
| **New runtime crates** | **None downloaded.** `hayagriva` (0.9.1) is already compiled in through `typst-library`; RS-K makes it a direct, pinned dependency at the same version. Everything else reuses existing modules. Network: one new use of an API Inkhaven already calls (OpenAlex, RS-L); a second host only if D8 chooses it. |

## Grounding (verified against 3.27.0-dev at `e6883eea`)

### Strand 1 — the readers and revision

- **CHRONICLE stores verdicts, not prose.** `chronicle.db` (DuckDB) has two tables:
  `milestones(id, label, day, ts, book_slug, git_ref, metrics_json)` and
  `milestone_findings(milestone_id, fingerprint, category, severity, location, paragraph)`
  (`chronicle/store.rs:19-41`). Its only input is `cli::editorial::collect`
  (`chronicle/mod.rs:151-158`). `diff_findings` is a set difference on fingerprints
  (`mod.rs:279`). There is **no "which paragraphs changed since X" API** anywhere.
- **Finding identity is the message text.** `EditorialFinding::fingerprint()` is
  `category + "\u{1}" + message` (`editorial.rs:114-116`). Messages carry chapter numbers and
  counts, so CHRONICLE's diff and the editorial defer list
  (`editorial::Dismissed` in `.inkhaven/editorial-dismissed.json`, `editorial.rs:385-424`)
  both treat a reworded finding as a new one. Stable keys exist only per reader:
  `ContinuityFinding.dedup_key` (`kind|entities|chapter`, `continuity_intel/mod.rs:78-82`,
  used only to fold duplicates in one run) and `inner_stylist::Finding.key`
  (`inner_stylist/mod.rs:44-52`, used for suppression). KEN, BONDS and LECTOR findings have
  no key.
- **Every run is whole-book.** `collect` runs every reader in full with no caching
  (`cli/editorial.rs:30-228`). The only incremental path is SENTINEL's on-save watch:
  `watch::dirty_scope` + `run_scoped` run the full engine and keep the findings that touch
  the edited paragraph's entities or chapter (`continuity_intel/watch.rs:1-14, 76, 130`).
  LECTOR's per-chapter state depends on every earlier chapter (`lector/mod.rs:110`). The LLM
  passes (`knowledge --deep`, `bonds --deep`, `readthrough --deep`, `continuity --coherence`)
  read the whole book; `coherence::run` already accepts a node `scope` that no flag exposes
  (`continuity_intel/coherence.rs:30`).
- **Change signals that already exist.** `Node.modified_at` per paragraph
  (`store/node.rs:84`); `world_report::manuscript_fingerprint` over (id, modified_at)
  (`world_report.rs:29-43`); `docs review --since <git-ref>` via `git diff --name-only`
  (`cli/docs.rs:125-138`), the CLI's only `--since`; F5/F6 snapshots hold full paragraph
  bodies (`store/mod.rs:2029-2133`) but have no time index; the research `Cites` edge keeps a
  per-paragraph text hash and marks a link stale on mismatch (`research/manuscript.rs:56`);
  the CANON deep sidecar expires a finding when its passage's FNV-1a `text_fp` changes
  (`canon/deep.rs:120, 223-252`). That last one is the pattern this strand generalises.
- **The inbox already exists, without memory.** The Editorial Pass (`inkhaven edit`,
  `Ctrl+V Shift+R`) is the aggregated, walkable list, with mappers from every reader into
  `EditorialFinding` (`editorial.rs:458-744`). The Reader hub (`Ctrl+B *`) is a launcher with
  per-reader counts (`tui/app.rs:19348-19420`); `inkhaven read` prints the same counts.
  Output-pane rows have `dismissed`/`snoozed_until`/`pinned` (`pane/output/store.rs:24-41`),
  but reader emitters dismiss every row of their kind and emit fresh ones on each run
  (`tui/app.rs:3441-3449, 3502, 3379`), so dismissal never survives a re-run. There are no
  KNOWLEDGE, BONDS or CANON row kinds. `Lifetime::UntilParagraphEdited(Uuid)` exists
  (`pane/output/types.rs:193`) and nothing reader-side uses it.
- **CANON and the readers are not wired.** No reader consults the ledger; CANON appears only
  as its own finding source in `collect` (`cli/editorial.rs:185, 199`), and `CANON.md:317-325`
  says so. The shared suppression predicate `intent::consult_raw` (`intent/mod.rs:150-157`)
  serves Inner Socrates, the Inner Editor and Terms, not the book-scale readers.

### Strand 2 — the conlang in export

- **What already works.** `#lang("kel")[…]` (`conlang/span.rs:65-172`) becomes
  `<span lang="…" class="conlang">` in HTML and adds `xml:lang` in EPUB
  (`span.rs:347-381`, `cli/epub.rs:150-229`); Typst gets the script font plus
  `hyphenate: false` (`span.rs:302-316`); TeX, plain text and the audiobook unwrap the span.
  `bcp47()` returns `iso_code` or a synthetic `x-<name>` (`span.rs:196-210`).
- **Gaps.**
  - The Shunn manuscript (`manuscript::flatten_prose`, `manuscript.rs:112`, used by
    `cli/manuscript.rs:150` for Typst and DOCX) never unwraps spans, so `#lang("kel")[…]`
    reaches the submission as literal text.
  - Typst `#text` gets no `lang:` argument, so hyphenation and smart quotes follow the book
    language inside a span with a real ISO code.
  - Fonts: the Typst world searches system and bundled fonts only (`typst_world.rs:86-89`);
    a font built by `language font-build` (`exports/<lang>/fonts/`) is never found, and the CLI
    just prints a `--font-path` hint (`cli/language/wording.rs:47-52`). HTML and EPUB have no
    `@font-face`, no `.conlang` rule and no packaged font (`epub.rs:466-472`).
  - No span export emits a gloss, footnote or pronunciation. `para:igt` exports as a raw
    monospace block (`conlang/hover.rs:589-591`).
  - The Language appendix is HTML-only (`export/html/companions.rs:112-219`, gated by
    `docs.html.include.language`): the **whole** dictionary, no IPA, no `lang` on headwords,
    no script. EPUB and the assembled Typst book have none.
  - Index Verborum and the back-of-book index read only the Glossary book
    (`index_verborum.rs:90`, `book_index.rs:34`); no conlang word reaches either.
  - The XLIFF export tags private languages `art-x-<slug>` (`conlang/interchange.rs:46`), while
    spans use `x-<name>`.
  - `language derive-lexicon` (`cli/language/diachronic.rs:294-341`) needs a daughter book
    that already exists, applies every rule regardless of `since`, writes the **proto's**
    orthography (`conlang/diachronic/apply.rs:12-14`), and carries only gloss and POS.
- **What the export can call.** `hover::pronounce_with(phon, word, prosody)` gives
  `/underlying/` and a stressed, syllabified `[surface]` (`conlang/hover.rs:494`);
  `hover::explain` resolves an inflected form to its root and cell (`hover.rs:348`);
  `span::LangTable::from_disk` already loads every language book for the exporters
  (`span.rs:240-288`).

### Strand 3 — research in export and the editor

- **What already works.** Typst renders `#bibliography("sources.bib", style: <cfg>)`,
  default `ieee` (`assemble.rs:172-176`, `config.rs:3864`). The HTML site formats `@key` itself,
  author-year or numeric, with a `bibliography.html` (`export/html/cites.rs`,
  `companions.rs:375-400`). Markdown emits pandoc `[@key]`. The arXiv bundle maps the style to a
  `.bst` (`export/bundle.rs:87-97`). ANSWER-B footnote/endnote/key citation modes run in Typst
  and HTML (`export/citations.rs`).
- **Gaps.**
  - **EPUB has no citation handling at all**: a typed `@key` reaches the reader literally and
    there is no bibliography (no hits in `epub.rs` or `cli/epub.rs`; ANSWER track `:87-88`
    left it out).
  - Style choice is one Typst string; HTML has two home-made styles; nothing formats CSL
    outside Typst. `hayagriva` is in the tree only transitively (`Cargo.lock:3286`).
  - **No retraction or erratum check anywhere** (no `retract`/`is_retracted`/`crossref` in
    `src`). OpenAlex is already called (`research/scholarly.rs:114, 158`) but its `Paper` struct
    drops retraction status (`scholarly.rs:17-46`). `BibEntry` has no status fields
    (`sources/mod.rs:25-75`).
  - Zotero re-runs never update a matched entry's metadata (`research/zotero.rs:530-570`).
  - `/anachronism` findings carry a slug path, not a paragraph id, and produce no Output rows
    (`research/anachronism.rs:655-664`). `research --check` stores nothing.
  - The editor gutter's single marker slot is used only for Typst diagnostics
    (`tui/app/render/panes.rs:1212-1243`). Research results show as tree glyphs `◆ ◇`
    (`tui/app/fact_card.rs:80-122`) and Output rows, never beside the line being written.
  - `/claims` writes facts per paper (`research/claims.rs`) that are never connected to the
    paragraphs citing that paper.

## Phases

### Strand 1 — The readers know what changed

#### RS-A — Findings with a stable identity, and triage that remembers — **built**
- **A structural key per finding.** `EditorialFinding` gains `key`, built by each mapper from
  what the finding is about, not how it is worded: kind, anchor paragraph (or chapter),
  sorted entities or character/topic pair (D1). SENTINEL's `dedup_key` and the Stylist's
  `key` are reused as they are; KEN, BONDS and LECTOR get keys from their existing fields.
  `fingerprint()` stays for one release as an alias, so old defer lists and milestones still
  match.
- **An anchor text hash.** Each anchored finding records the FNV-1a hash of its anchor
  paragraph (the CANON deep `fingerprint`, moved to a shared helper).
- **Triage states.** `open`, `dismissed`, `intended` (RS-F), `fixed` (gone on a later run).
  They live in one store, `.inkhaven/findings.duckdb` (`triage(key, state, anchor_fp, at,
  note)`), replacing `editorial-dismissed.json` (migrated on first open). A dismissed finding
  comes back **only when its anchor paragraph's text changes**, not when its message is
  reworded.
- **CHRONICLE on keys.** `milestone_findings` gains `key` and `anchor_fp`; `diff_findings`
  compares by key when both sides have one and falls back to the fingerprint for pre-3.27
  milestones.

- *As built:* sources with no structured subject (doctor, plan, the style detectors, the
  Inner Editor) key on the message with its digits removed, the D1 alternative applied
  only where there is nothing better. `fixed` is not stored: a judged key absent from a run
  is reported by RS-D. The pass's `D` clears dismissals only; intended findings stay.
  Headless: `inkhaven triage list|dismiss|intend|reopen|clear`, and `key` in
  `edit --json` and `ink.revise.findings`.

#### RS-B — The change set: what changed since a point — **built**
- **Baselines.** `--since` accepts a CHRONICLE milestone label, a date
  (`2026-12-20`, `3d`), a git ref, or `last-run` (the previous Editorial Pass).
- **Paragraph hashes at milestones.** `chronicle mark` also records
  `milestone_paragraphs(milestone_id, paragraph, chapter, text_hash, words)`. Pre-3.27
  milestones have none and fall back to `Node.modified_at` against the milestone time (D2).
- **`ChangeSet{added, edited, removed, moved}`** in a new `revision` module, with word deltas
  per chapter. `inkhaven changes --since <x> [--json]` prints it; Bund gets
  `ink.changes`.

- *As built:* `last-run` is `.inkhaven/last-run.json`, written by `inkhaven edit` and each
  opening of the Editorial Pass. CHRONICLE's store is v3 (`milestone_paragraphs`). Bund:
  `ink.changes ( since -- dict )`.

#### RS-C — Delta runs — **built**
- **`--since` on the readers**: `continuity check`, `knowledge`, `bonds`, `readthrough`,
  `edit`, `chorus scan`, and `read` (counts).
- **Deterministic readers (D3).** They still read the whole book (cheap, and a change in
  chapter 3 can break chapter 9), then report only findings whose anchor is in the change
  set, or whose entities or chapter neighbourhood touch it. This generalises SENTINEL's
  `dirty_scope` to every reader.
- **LLM passes really narrow their input.** `--deep` and `--coherence` send only the changed
  chapters, plus the LECTOR forward state computed deterministically up to each one, so a
  revision of two chapters costs two chapters, not the book. The cost estimate in the
  confirmation shows both figures.

- *As built:* one `revision::DeltaScope` (changed paragraphs, every node in their
  chapters, the roster names the changed prose involves — SENTINEL's `dirty_scope`
  per changed paragraph) with a view per chapter numbering (`user_book_chapters`
  for SENTINEL/LECTOR, a book's top-level chapters for KEN/BONDS/CHORUS). A removed
  paragraph counts for its chapter, by title. The Editorial Pass filters before
  triage (`collect_since`), so its deferred and returned counts are the scope's.
  Exit codes count only kept findings. `slow_llm_call_delta` adds `(whole book ~N)`
  to the cost line. Not narrowed: `edit --deep`'s sidecar refresh. The TUI's
  launches and Bund are unchanged (RS-E brings the inbox).

#### RS-D — The regression report — **built**
- **`inkhaven changes --since <x> --report`** (and the CHRONICLE view in the TUI) lists:
  findings **introduced** and **cleared**, each marked *by your edits* (anchor in the change
  set) or *elsewhere*; findings that persist; threads opened or closed; word deltas.
- **Voice drift across a revision.** The milestone `MetricVector` gains per-character CHORUS
  voice vectors, so the report can say a character's voice moved off their baseline between
  two marks, with the chapters responsible.
- `--fail-on-introduced <severity>` exits 1, for a pre-push hook beside `research --check`
  and `language scan-manuscript`.

- *As built:* `revision::report`. `MetricVector` gains `voices` (per character: the six
  CHORUS feature axes, utterances, comparable) and `open_threads` (LECTOR threads open at
  the end of the read), both `None` for older marks. A voice "moved" at RMS relative change
  ≥ 15%; blame is the changed chapters' per-chapter dialogue profiles, furthest first.
  By-your-edits = the finding's paragraph is touched or removed in the change set.
  `last-run.json` now carries the pass's findings (full, unfiltered runs only). A date or
  git baseline borrows the latest milestone at or before it (git: the commit time). The
  TUI dashboard shows the report against the latest mark.

#### RS-E — The Editorial Pass becomes the inbox — **built**
- The Editorial Pass is already the aggregated, walkable list; it becomes the inbox instead of
  a new view being built (D5). Each row shows its triage state and a **new** badge (first seen
  since the last run, or since `--since`). Keys: dismiss, mark intended, snooze, jump to the
  anchor, filter by new / reader / chapter.
- The Reader hub shows **open / new** per reader and opens the pass already filtered.
- **Output rows keep their state.** Reader emitters update rows by key instead of dismissing
  and re-emitting, so a dismissed row stays dismissed. Anchored rows use
  `Lifetime::UntilParagraphEdited`. New kinds `knowledge`, `bonds`, `canon`.

- *As built:* triage gains `snoozed` (`until_at`, findings.duckdb v2; `z` = 7 days,
  `inkhaven triage snooze --days`). `collect` labels every finding's triage state;
  the pass collects judged ones and hides them behind `J`. *New* = not in the
  previous last-run record, read once per session in the TUI; `edit --since` uses
  the baseline's recorded findings. Pass keys (D9, modal-local, no global chords):
  `i` `z` `u` `n` `g/G` `c/C` `J`. Hub: `open · new`, `p`. Output rows reconcile
  by `metadata.finding_key` + `anchor_fp` (`pane::output::reconcile`); the LLM
  rows (coherence, first-read) are left alone; on-save continuity rows skip keys
  the pass already has. Theologian, rigor and the other review-pass kinds still
  re-post.

#### RS-F — Intended findings become CANON decisions — **built**
- **Mark intended → offer a decision.** Marking a finding intended (for example a deliberate
  contradiction or an unreliable narrator's lie) offers a CANON decision pre-filled with the
  anchor node, a gist from the finding and the finding key as a ground. It is offered, not
  recorded silently (D4).
- **Readers honour the ledger.** A shared predicate (next to `intent::consult_raw`) suppresses
  a finding whose key is grounded by a **Committed** or **Canonical** decision. A Floated or
  Drafted decision only annotates the finding. **Retconning** the decision reopens the
  finding. The suppression reason shows in the pass (`intended — canon: <gist>`).
- *As built:* a decision can ground only on decisions, so the finding key travels in a
  sidecar, `.inkhaven/canon-findings.json` (key → decision uid and gist), like the CANON deep
  sidecar. `canon::intended::consult` is the pure predicate; `collect` consults the ledger
  before triage loads (so a retcon's reopen is seen in the same run) and applies the outcome
  after it. The offer is a TUI prompt after `i` (gist pre-filled `Intended: <message>`, kind
  from the category, level drafted by default) and `inkhaven triage canon <key>`; `triage
  intend` prints that line. A committed decision outlives an edit of the paragraph, which an
  intended judgement alone does not.

### Strand 2 — The conlang ships with the book

#### RS-G — Spans correct in every format, with their fonts — **built**
- **Fix the manuscript leak.** `flatten_prose` unwraps spans, keeping the text in italics,
  the Shunn convention for foreign words (configurable `manuscript.conlang: italic|plain`).
  Covers manuscript Typst and DOCX.
- **Typst `lang:`.** When `iso_code` is a valid ISO 639 code, the span's `#text` gets
  `lang: "<code>"`. Private-use languages keep `hyphenate: false` only.
- **One private-use tag.** Spans and XLIFF agree on one form (D9).
- **Fonts found and shipped.** The Typst world adds each language's built font directory to
  its search path. HTML copies the font and emits `@font-face` plus a `.conlang` rule. EPUB
  packages the font in the OPF manifest and references it from the stylesheet. A language
  with no glyphs is unchanged.
- *As built:* `conlang::span::for_manuscript` does the unwrap (emphasis inside the span is
  dropped so italic does not toggle back to roman). `lang:` takes the primary subtag and a
  two-letter region when present. XLIFF now calls `LangInfo::bcp47`, so a language with a
  real `iso_code` gets that code there too. Fonts are found in `exports/<name|iso>/fonts/`
  then `exports/fonts/` (`<family-slug>.ttf|otf`, else the only font in the language's own
  folder). The Typst world's font cache is keyed by those folders and their mtimes, so a
  font built while the TUI runs is used by the next compile; `export pdf` passes them as
  `--font-path`. HTML and EPUB ship only the fonts of languages the prose actually used.

#### RS-H — Gloss and pronunciation travel with the span — **built**
- **First-use notes.** `export.conlang.first_use: footnote|gloss|none` (D6). With
  `footnote`, the first occurrence of each conlang word per chapter gets a note: gloss,
  `[surface]` pronunciation from `pronounce_with`, and the root and cell for an inflected
  form via `hover::explain`. Typst uses `#footnote`, EPUB its existing popup footnotes, HTML a
  footnote plus a `title` tooltip. With `gloss`, a short gloss follows in parentheses.
- **Per-span override.** `#lang("kel", gloss: "the low river")[…]` supplies the author's own
  gloss; `note: false` suppresses it.
- **Real interlinear blocks.** `para:igt` exports as an aligned interlinear: a Typst grid,
  an HTML/EPUB table with `lang` on the source line, and a plain block in Markdown.
- *As built:* `conlang::span_notes` holds the `Glosser` (per-chapter memory keyed by language
  and lowercase word, reset by each exporter at a chapter: the assembled book by the first
  directory under `book/`, the combined export at each level-1 heading, HTML per page, EPUB
  per chapter) and the interlinear parser. A note covers the span's words that are new in the
  chapter; words the dictionary does not know get none. The HTML site has no footnotes, so a
  note joins the page's numbered Notes (shared with cited facts) behind a superscript, and
  every occurrence carries its gloss as `title`. Typst escaping is minimal (brackets only when
  unbalanced) because the home-made Markdown and XHTML converters do not unescape. The
  interlinear is found by content (`// igt:` at a line start, then a fence), so it works in
  the combined source and assembled files without tags; columns split on whitespace.

#### RS-I — A Language appendix in every format, of the words the book uses — **built**
- **Used words only (default).** Collect the words inside spans, resolve inflected forms to
  their root, and list each headword once with script form, romanization, `/IPA/`, gloss,
  POS and first chapter. `export.conlang.appendix: used|full|off`.
- **In every format.** A chapter in the assembled Typst book and the combined export, an EPUB
  chapter, and the existing HTML appendix with the filter, an IPA column and `lang` on the
  headword cells.
- **Indexes (opt-in).** `sources.index_verborum_conlang` and
  `docs.index.conlang` add used conlang headwords to Index Verborum and the back-of-book
  index, under the language's name.
- *As built:* `conlang::appendix` builds the rows once (`used` resolves each written form
  through `hover::explain` to its root; `full` adds the rest of the dictionary). The assembled
  book writes `language.typ` after the Glossary; `export typst|pdf` appends the chapter after a
  weak page break; the EPUB adds a last chapter and ships the font of a language with a script
  column; the HTML Language page replaces the whole-dictionary table with these rows (the
  sort/filter script still applies). Index Verborum entries carry the language's name as the
  original-form line, in the assembled book and `inkhaven index-verborum`; back-of-book entries
  read `Kel — katan` in `inkhaven index` and the HTML index page. The heading is localised
  (en/ru/fr/de/es).

#### RS-J — Daughter languages — **built**
- `language derive-lexicon` gains `--at <year|era>`, which applies only the rules dated up
  to that point (the LP-E `since`). It writes the daughter's own orthography, re-romanizing the
  derived phonemes through the daughter's writing system. Stress and tone carry over where
  the daughter's rules allow.
- `language new-daughter <proto> <name> [--at <year|era>]` scaffolds the daughter book: the
  inventory after the chain, a Meta overview pointing at the proto, an empty diachronics
  block if none is given, then the derivation. `family-tree` and `cognates` pick it up
  unchanged.
- *As built:* `apply::derive_lexicon_in` renders the derived phonemes through the daughter's
  default romanization (else its graphemes, else the proto's, else the IPA); lexical stress
  carries when the syllable still exists and the daughter has no stress rule, tone when the
  daughter has a tone system and the syllable count held. `--at` resolves against the
  daughter's eras (`derive-lexicon`) or the proto's (`new-daughter`, which copies them into
  the daughter's overview). `new-daughter` takes `--rule` (repeatable, `rule@since`); with
  none it writes a proto-only diachronics block, which the loader now accepts. The inventory
  is the set of sounds the derived lexicon uses, in the proto's order; with no proto lexicon,
  the proto inventory run through the chain sound by sound.

### Strand 3 — Research reaches the reader

#### RS-K — Citations in EPUB, and one style everywhere — **built**
- **One formatter.** `hayagriva` (already compiled in through Typst) formats citations and the
  bibliography for HTML, EPUB and rendered Markdown with the same `sources.bibliography_style`
  Typst uses, so all formats agree. A path to a `.csl` file works too. HTML's
  `citation_style: author-year|numeric` maps to a CSL style for one release, then is retired
  (D7).
- **EPUB citations.** Typed `@key` and `@key[locus]` render as citations linked to a
  bibliography chapter. The ANSWER-B modes (footnotes, endnotes, keys) work in EPUB, through its
  existing popup footnotes.
- **Markdown** keeps pandoc `[@key]` by default and can render through hayagriva
  (`export.markdown.citations: pandoc|rendered`).
- The stale `config.rs:4824` doc comment ("wired later") is corrected.
- *As built:* `export::csl` loads the style (built-in name or `.csl` path relative to the project
  root), builds a hayagriva library per entry from the same BibTeX Typst reads (a bad entry is
  skipped with a note), and writes hayagriva's element tree as escaped HTML or Markdown (its own
  HTML writer does not escape). Loci use a transparent locator, as Typst does, so `@key[p. 3]`
  renders `[1, p. 3]` like the PDF. `CiteLinker` keeps its stash/restore passes and formats through
  CSL; the 3.25 formatter is the fallback when the style fails to load. `docs.html.citation_style`
  is now optional: unset follows `sources.bibliography_style`, `author-year` → `chicago-author-date`,
  `numeric` → `ieee`, with a note. The Sources appendix page is a full CSL reference list. EPUB
  follows `export.citations` (footnotes and endnotes → popup footnotes) and closes with a
  Bibliography chapter; `inkhaven epub` has no `--citations` flag, it reads the config. Markdown
  `rendered` also applies to the TUI extra formats and `ink.export.markdown`.

#### RS-L — Source health: retractions, errata and Zotero updates — **built**
- **Retraction check.** `inkhaven sources health` and `/sources health` look up every source
  with a DOI. OpenAlex already returns `is_retracted` on the works Inkhaven fetches (D8 decides
  whether Crossref's update relations are added for errata). Results are cached in
  `.inkhaven/source-health.json` with a TTL.
- **Status in the entry.** `BibEntry` gains optional `status: retracted|erratum|ok` and
  `checked_at`. Exporters ignore them; `sources check` reports them.
- **Every citing paragraph is told.** A `source_retracted` Output row (Contradiction severity)
  is anchored to each paragraph that cites the work, by typed `@key` or through a `Cites` edge
  to a fact sourced from it. Enter opens the fact card. `research --check --max-retracted N`
  joins the gate.
- **Zotero updates.** `--zotero --update` refreshes the metadata of matched entries from
  Zotero. It stays one-way and read-only (READ D5 holds); it records Zotero's
  `dateModified` and prints a field diff.

#### RS-M — Research in the editor — **built**
- **A gutter-mark API.** The line-number gutter's marker slot becomes generic. Anchored Output
  rows (`research_drift`, `research_stale`, `source_retracted`, `continuity`, `conlang_form`,
  `sourcing`, …) mark the paragraph's first line, with priority Typst error → contradiction →
  warning → info. The mark uses the row kind's glyph. `editor.gutter_marks` toggles it, and a
  chord on the line opens the row (D9).
- **`/anachronism` anchored.** Findings carry the paragraph id and are emitted as
  `research_anachronism` rows, so they reach the gutter and the inbox.
- **`--check` remembered.** The last `research --check` result is stored, and the status bar
  shows its counts until the next run.
- **Claims meet the citation.** When a paragraph cites a paper that `/claims` read, the fact
  card lists that paper's claims, so the author can see whether the sentence says what the
  paper says.

**As built (RS-M, 2026-12-26).** `tui/app/gutter.rs` computes one mark per line from the
Typst diagnostics and the active Output rows anchored to the open paragraph (notices excluded,
Progress excluded), ranked error → contradiction → warning → info; a row is placed by its
`line`, `sentence`, `excerpt`, `quote`, `word`, `form` or `term` metadata, else the first written
line. The kind glyphs moved into `pane::output::kind_glyph`, shared with the pane; a glyph wider than
one cell falls back to the severity icon. D9: the chord is `Ctrl+V !` (Editor scope, free in
`view_sub`); on an unmarked line it moves to the next mark. `editor.gutter_marks` (default on).
`/anachronism` findings carry the paragraph id, are kept in `.inkhaven/anachronism-findings.json`
(merged by scope) and posted as `research_anachronism` rows through the RS-E reconcile (now
`reconcile_in`, usable headless); the Editorial Pass reads them as reader `research`. The Output
filter gains a `research` source. `research --check` writes `.inkhaven/research-check.json`; the
status bar chip reads it (cached on mtime). The fact card lists `/claims` claims of each cited
fact's paper and adds an entry for a typed-`@key` paper with read claims.

**As built (RS-L, 2026-12-26).** `research/health.rs`: OpenAlex batch lookup by DOI
(`filter=doi:a|b`, 50 per request, `select=id,doi,is_retracted`), cache with a 30-day TTL,
`status`/`checked_at` written in place by `sources::set_hjson_field` only when the status changes.
D8 as proposed — OpenAlex only — so lookups set `retracted` or `ok`; `erratum` is honoured when set
by hand and never overwritten with `ok`. `source_retracted` rows reconcile by
`source_retracted:<doi>:<paragraph>`. `inkhaven sources health [--refresh|--offline] [--json]`
(exit 1 when a cited source is retracted), `/sources health [--refresh]` (lookup on a task), `sources
check` lists flagged entries, `research --check` gains `retracted` and `--max-retracted`. Zotero
`--update` diffs the matched entry against the item (empty Zotero fields keep the entry's value; key,
`note` and Inkhaven fields untouched), writes field by field in place and records `zotero_modified`.
`BibEntry.to_hjson` now also writes `scheme`, `status`, `checked_at`, `zotero_modified`.

## Dependency and cost posture
- No new crates downloaded. `hayagriva` becomes a direct dependency pinned to the version
  `typst-library` already uses.
- On-disk changes: `.inkhaven/findings.duckdb` (replaces `editorial-dismissed.json`, migrated);
  CHRONICLE gains a table and two columns (old milestones stay readable); optional `BibEntry`
  fields; `.inkhaven/source-health.json`. No format breaks.
- Network: OpenAlex lookups by DOI (already used), through `netguard`, cached. Crossref only
  under D8.
- LLM: no new calls. RS-C makes the existing `--deep` passes cheaper.

## Recommended order
1. **RS-A, RS-B** — identity and the change set; everything in strand 1 needs them.
2. **RS-G** — includes the manuscript leak fix, a real bug in 3.26.
3. **RS-K** — EPUB citations, the largest single format gap.
4. **RS-C, RS-D, RS-E** — delta runs, the report, the inbox.
5. **RS-M, RS-L** — gutter marks first, so source-health rows have somewhere to show.
6. **RS-H, RS-I** — gloss, pronunciation and the appendix.
7. **RS-F** — CANON wiring, once findings have keys and triage.
8. **RS-J** — daughter languages, the most separable piece.

## Decisions — confirmed 2026-12-24 (all ten as proposed)
- **D1 — what a finding's key is made of.** Proposed: reader + kind + anchor paragraph (or
  chapter when unanchored) + sorted entities, with the message excluded. Alternative: also
  include a normalised message (digits stripped), which separates two findings of one kind on
  one paragraph but moves when the wording changes.
- **D2 — baseline for `--since` before 3.27 milestones.** Proposed: `Node.modified_at`
  against the milestone time for pre-3.27 milestones, exact hashes from 3.27 on.
  Alternative: refuse pre-3.27 milestones and ask for a new mark.
- **D3 — delta semantics for deterministic readers.** Proposed: run whole-book and filter to
  the change set and its neighbourhood (correct across chapters). Alternative: read only the
  changed chapters (faster, misses a change that breaks a later chapter).
- **D4 — intended → CANON.** Proposed: offer a pre-filled decision; suppression only for
  Committed or Canonical decisions. Alternative: record a Drafted decision automatically.
- **D5 — where the inbox lives.** Proposed: the Editorial Pass gains triage, and the Reader
  hub links into it. Alternative: the Reader hub becomes a findings list of its own.
- **D6 — default gloss presentation.** Proposed: `footnote` on first use per chapter.
  Alternatives: `gloss` (inline parentheses), or `none` with the appendix only.
- **D7 — citation formatting outside Typst.** Proposed: hayagriva for HTML, EPUB and rendered
  Markdown, retiring the home-made HTML formatter after one release. Alternative: keep the
  HTML formatter and use hayagriva for EPUB only.
- **D8 — where retraction status comes from.** Proposed: OpenAlex `is_retracted` only (no new
  host). Alternative: add Crossref's update relations, which also report errata and
  corrections but add a second host.
- **D9 — chords and the private-use tag.** Gutter-mark and inbox chords to be confirmed
  against `KEYBINDING.md` at build time. For the tag, proposed: `x-<name>` everywhere (the
  span form, valid BCP 47). Alternative: `art-x-<name>`, the XLIFF form.
- **D10 — track size.** Proposed: one track, RS-A … RS-M, for 3.27. Alternative: strands 1 and
  3 in 3.27, and strand 2 (RS-G … RS-J) in 3.28. RS-G's manuscript fix ships in 3.27 either
  way.

## Relationship to the other tracks
RESRCH-LOOP and LANG-PROSE turned the research corpus and the conlang toward the manuscript.
REVISE-SHIP turns both outward, into the formats a reader holds, and turns the reader family
toward time: it closes the open questions in `CANON.md:317-325` (ledger and readers not
wired), ANSWER-B's untouched EPUB, and the HTML-only Language appendix. Kept for later: the
multi-voice audiobook (cast-driven Piper voices, M4B chapters, conlang phonemes), the Bund
hook and debugger work, and plan-vs-page tension overlays.
