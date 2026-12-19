# RESRCH-ANSWER — The Prose Answers Back (3.24.0 track proposal)

| | |
|---|---|
| **Status** | **Proposed 2026-12-18 for 3.24.0** · phases ANSWER-A … ANSWER-F · decisions D1–D5 **confirmed 2026-12-18** (card on Enter; tiered endnote text + `strict`; `--citations` off by default with a config key; `/drift` clears on confirm / `--auto-clear`; deterministic nouns only, editable curated list, misses cached) · **ANSWER-A + ANSWER-C built 2026-12-18** · **ANSWER-B + ANSWER-D + ANSWER-F + ANSWER-E built 2026-12-19** — **track complete** |
| **Builds on** | RESRCH-LOOP (the paragraph → fact `Cites` edge, fingerprints, `stale_since`, `/used`, `/unsupported`, `/about`, `/event`), RESRCH-5 (`/upgrade`, `/stale`), SCHOLAR P4 (the Confront judge), RESRCH-3 (`/wikidata`), SOURCING (`@key` + `.bib`), TIMELINE-1/2 (events, `linked_paragraphs`, `Calendar`), the export pipeline (Typst → Markdown / DOCX / TeX / HTML) |
| **Theme** | 3.23.0 joined the corpus to the prose: a paragraph can cite a fact, the corpus can say where a fact is used, and a changed paragraph flags the facts under it. The link is stored but still mostly **mute** — the editor shows it as an Output row, the exporters do not know it exists, a stale flag only says "something changed", and nothing checks the prose against the world the facts describe. RESRCH-ANSWER makes the link **speak**: the fact behind a sentence opens as a card in the editor, every cited paragraph exports with its endnote and bibliography entry, a stale link is re-judged instead of merely flagged, the Timeline and Wikidata together catch anachronisms, and the whole health picture runs headless as one gate. |
| **New runtime crates** | **none** · network only in ANSWER-D (Wikidata, keyless) and ANSWER-E (existing `/upgrade` adapters) · LLM only in ANSWER-C and ANSWER-E, both behind the existing cost gate |

## Grounding (verified against 3.24.0-dev at `04cf5e99`)

- **Citing from the editor already exists.** `Ctrl+V @` opens the cite picker; `Tab` switches it to
  the **Facts** list (`research::manuscript::cite`, attrs `fingerprint` / `via`). `Ctrl+V =`
  (`view.facts_behind`, `App::facts_behind_open_paragraph`, `src/tui/app.rs`) lists the cited facts
  as `FACTS_BEHIND` Output rows with `Primary` = jump to the fact, `Dismiss`, `Pin`. There is **no
  card**: the row shows the fact's path and first line, and the chip is `⚑N ◆n`.
- **The link API is complete and `pub(crate)`.** `manuscript::{cite, uncite, cited_facts ->
  Vec<CitedFact{fact, edge, fingerprint, via, stale_since}>, cited_count, users_of, mark_stale,
  stale_links, aging_facts, render_stale_report, paragraph_text, resolve_fact,
  resolve_manuscript_paragraph, resolve_scan_roots, user_books, source_key_for_detail}`.
- **Staleness is a flag, not a judgement.** `mark_stale` runs on both editor save paths and sets
  `attrs.stale_since` when the fingerprint moved; `/stale` and `--stale` list the links. Nothing
  reads the new prose against the fact — the author must re-cite or run Confront by hand.
- **The Confront judge is reusable.** `contradiction::{relate_system(language), relate_user(claim,
  &[Evidence]), parse_relations -> Vec<Relation>, Stance::{is_against, is_support}}` are pure;
  `App::confront_open_paragraph` wires them to one LLM call and `emit_confront_findings` to the
  Output pane.
- **Exporters understand Typst footnotes.** The manuscript is Typst; `#footnote[…]` is native.
  `export::markdown::extract_footnotes` turns it into `[^N]` + a definition list, `docx::
  runs_with_footnotes` into real Word footnotes, `tex.rs` via the Typst → TeX path, and `@key` into
  pandoc citations (`references_become_pandoc_citations`). `sources::{BibEntry, compile_bibtex,
  compile_csl_json, extract_cite_keys}` build the bibliography from the `@key`s in the prose.
  `export::assemble_typst_source_profiled` is the single loop that renders every manuscript
  paragraph (`renderer.render_file` → `body`) — one seam for appending a note.
- **Facts carry provenance.** `provenance::SourceRecord{origin, detail, query, thread,
  created_at}` with origins `computed | wikidata | openalex | arxiv | web | model | …`;
  `source_key_for_detail` already maps a fact's `doi:` / `source:id` detail to a Sources `@key`.
- **A prose paragraph can be dated.** Timeline events are paragraphs with `EventData{start_ticks,
  end_ticks, precision, track}` and `Node::linked_paragraphs: Vec<Uuid>` pointing at the prose they
  cover; `timeline::calendar::Calendar::{format, parse, from_ticks}` convert ticks to a calendar
  date for the project's preset.
- **Wikidata is one call away.** `research::wikidata::fetch(cfg, query, language) -> WdEntity{qid,
  label, description, statements: Vec<(String, String)>}` already parses `claims` with rank
  selection and `format_time` with precision; it renders statements as text and keeps no typed
  dates. Keyless, master switch `research.wikidata.enabled`.
- **`/upgrade` is single-fact.** `App::{start_upgrade(path), poll_upgrade, start_upgrade_judge,
  finish_upgrade}` in `src/research/app.rs`; bulk was deferred in RESRCH-5 (R5-E).
- **Headless research flags** are a clap `ArgGroup("research_mode")` of exclusive modes with
  `--json` on the reporting ones (`--used`, `--unsupported`, `--stale`, `--about`,
  `--deadsources`). `inkhaven doctor` has a *Research* section with the unsupported and stale counts.
- **Glossary and World entries are the project's noun list** (`glossary::GlossaryEntry::
  surface_forms`, the World declared items used by `world::fact_check`); `/about` resolves a name
  against them through the `Declared{kind,label}` extern refs the Mentions index writes.

## Phases

### ANSWER-A — The fact card — **✅ built 3.24.0-dev (`53416e05`)**
Built as specified with two corrections from the code: the *outline* is the tree pane (the
Heatmap is the writing-streak calendar, not a per-paragraph view, so the glyphs live in the tree
only), and the `◇` pass is memoised per paragraph by `modified_at` with the claim detector built
lazily, so the tree never scans the project on startup. `Modal::FactCard` (`src/tui/modal.rs`),
`src/tui/app/fact_card.rs`, `draw_fact_card_modal`; the `facts_behind`, `research_stale` and
`research_drift` Output rows all open the card. Probe `tui::app::answer_probe`.
The fact behind a sentence, readable without leaving the paragraph.
- `Enter` on a `FACTS_BEHIND` Output row opens **`Modal::FactCard`** (`src/tui/modal.rs`) instead
  of jumping: the fact's text (markdown-rendered through `render_markdown_cached`), its provenance
  line (`SourceRecord::summary`), tier glyph, created date, the source `@key` when one resolves,
  the cite `via`, and the staleness state (*stale since …* with the fingerprint delta: "paragraph
  changed 2 saves ago"). Keys inside the card: `Enter` jump to the fact, `u` uncite (confirm),
  `r` re-cite (refresh fingerprint, clears `stale_since`), `n` / `p` next / previous cited fact,
  `Esc` close. The card is read-only for the fact body; editing stays in the Facts book.
- `Ctrl+V =` when the paragraph cites exactly one fact opens the card directly (one keystroke to
  the evidence); with several it lists as today.
- The outline pane and the Heatmap gain one glyph per paragraph: `◆` cited, `◇` has claims but no
  citation (reuses `manuscript::claims_in` + `cited_count`), nothing otherwise. Toggle
  `editor.show_citation_glyphs` (default on).
- Tests: modal open/close/jump/uncite/re-cite on a tempdir store; `uncite` removes exactly one
  edge; re-cite rewrites the fingerprint; glyph decision table. Probe step in `snippet_probe`'s
  neighbour, a new `tui::app::answer_probe` that carries A, B and C.

### ANSWER-B — Endnotes on export
✅ built 3.24.0-dev (`5c58cf97`). As specified, with these corrections: the mode is a
`CitationPlan` built once per export and handed to `assemble_typst_source_cited` (the old entry
points pass `off`); strictness is the separate `--strict-citations` flag / `export.strict_citations`
key; endnote markers are Unicode superscripts (`¹,²`) so every converter keeps them; a keyed
Typst/PDF export written with `-o` gets `sources.bib` beside it and `#bibliography(…)`; the HTML
site renders `footnotes` and `endnotes` alike as a per-page Notes section; EPUB, `inkhaven docx`
and `inkhaven manuscript` are untouched (they do not read the combined source).

Every cited paragraph leaves the project with its evidence attached.
- `assemble_typst_source_profiled` gains a `Citations` mode passed down from the `Export` subcommand (CLI
  `--citations off|footnotes|endnotes|keys`, config `export.citations`, default `off` so no
  existing export changes): after `render_file`, look up `cited_facts(paragraph)`; for each fact
  append to the paragraph body one `#footnote[<fact first sentence> — <provenance line>]`, and when
  `source_key_for_detail` resolves, `@key` inside the note (or, in `keys` mode, only the bare
  `@key` after the last sentence — the Sources bibliography then does the rest). `endnotes` is the
  same text collected into a trailing `= Notes` section numbered per chapter, for exporters without
  footnotes (HTML uses it; Markdown/DOCX/TeX use their native footnotes).
- Facts whose provenance resolves to a Sources `@key` are **also** fed to `extract_cite_keys`'s
  consumer so the `.bib` / CSL bundle includes them even when the author never typed the key.
- Stale links (`stale_since` set) export with a `[stale]` marker only when `--citations` is on and
  `--strict-citations` is given; otherwise silently, since the author may be mid-edit.
- `inkhaven export --citations footnotes` is the whole user story for nonfiction; `/bibliography`
  in the research TUI mentions the flag.
- Tests: assembly with 0 / 1 / 3 citations per paragraph in each mode; a markdown export fixture
  with footnotes in the definition list; a DOCX fixture with a Word footnote; `keys` mode adds the
  `@key` once; `off` is byte-identical to today's output (regression guard over the export probe).

### ANSWER-C — `/drift`: the stale link is judged, not just flagged — **✅ built 3.24.0-dev (`53416e05`)**
`src/research/drift.rs` (pure candidates / verdicts / tally / report + the store writes),
`/drift` in the research TUI (plan shown while the first call runs; findings recorded per
paragraph as the judge answers; `y`/`n` confirm step for the clears — decision D4), headless
`--drift [scope] [--auto-clear] [--dry-run] [--json]` (exit 1 on a contradiction). Stance edges
are **added** beside Confront's, not replacing them. `/stale` ends with the `/drift` pointer.
- `/drift [book|book/chapter|all]` (research TUI) and `inkhaven research --drift [scope]
  [--auto-clear] [--json]`: collect `stale_links` in scope, group by paragraph, read the current
  paragraph text, and run **one Confront call per paragraph** (`relate_system` + `relate_user` over
  the cited facts as evidence). Outcomes per link:
  - `agrees` → the prose still asserts the fact: refresh the fingerprint and clear `stale_since`
    (with `--auto-clear`, or on confirm in the TUI); the row says *still supported*.
  - `qualifies` / `tension` → keep the flag, report the judge's one-line reason.
  - `contradicts` → keep the flag, write the `Contradicts` stance edge Confront already knows,
    and emit a `RESEARCH_DRIFT` Output row (new kind beside `RESEARCH_STALE`) anchored to the
    paragraph with `Primary` = open the fact card (ANSWER-A).
  - `silent` → the paragraph no longer makes the claim: propose **uncite** (never automatic).
- Cost: one call per changed paragraph, behind the existing confirm-above-calls gate; `--dry-run`
  prints the plan with the call count.
- `/stale` gains a trailer: *N changed paragraphs — `/drift` to re-judge them*.
- Tests: `parse_relations` fixtures per stance → the exact transition table; `--auto-clear`
  clears only `agrees`; uncite never happens without confirm; `--json` shape.

### ANSWER-D — `/anachronism`: the Timeline meets the world
✅ built 3.24.0-dev (`ee58b5d5`). As specified, with these corrections: the curated list carries
its own earliest year (so the common case costs no network and is testable offline), and Wikidata
dates the Glossary / roster / World / phrase terms; a Wikidata hit is accepted only when its label
or alias equals the term; at most 60 lookups per run (the rest report as pending); `anachronism.hjson`
holds both `allow` and extra `terms`; the headless twin exits 1 on a hit; the curated list is
`inkhaven anachronism-list`. The deeper LLM `--deep` pass stays a later release (D5).

- `/anachronism [book|book/chapter|all]` and `--anachronism [scope] [--json]`. Deterministic, no
  LLM, Wikidata only:
  1. **Date the prose.** For each scope paragraph, the Timeline events whose `linked_paragraphs`
     contain it give a date range; a paragraph with no linked event inherits the chapter's
     dated span (earliest start … latest end of events linked anywhere in the chapter). Undated
     chapters are reported once and skipped. Only projects whose calendar preset is a real-world
     calendar take part (`Calendar` preset check); fictional calendars skip with one line.
  2. **Find the nouns.** Candidates are Glossary entries, World declared items, and the project's
     cast of named things already indexed for `/about`; plus bare capitalised multi-word phrases
     and a small curated technology/institution list shipped with the binary (telephone, railway,
     photograph, aspirin …, with `inkhaven anachronism-list` to print it). No proper-name
     guessing beyond that — false positives are the enemy here.
  3. **Ask when it existed.** `wikidata::fetch_dates(label) -> Option<Dated{qid, inception,
     dissolved, earliest_record}>` — a typed sibling of `fetch` reading P571 (inception), P576
     (dissolved), P1249 (earliest written record), P575 (time of discovery or invention), P580/P582
     for roles. Cached in `.inkhaven/anachronism-cache.json` (label → dates, 90-day TTL) so a
     chapter costs network only once.
  4. **Compare.** A term whose earliest date is later than the paragraph's date range (minus the
     range's precision fuzz) is a hit: `Book/Ch/¶  "telephone" — invented 1876, scene dated 1851
     (±1 year)`. Terms whose entity was dissolved before the scene are a second, softer row.
- Suppression: `anachronism.hjson` allowlist in the project (deliberate anachronisms, invented
  terms), and `#anachronism-ok` as a paragraph tag.
- Tests: the date-comparison table with precision fuzz; chapter inheritance; cache TTL; a fixture
  with a Gregorian Timeline and three terms (hit, allowed, undated); the curated list parses.
  Network tests `#[ignore]`.

### ANSWER-E — `/upgrade --all` (deferred from R5-E)
✅ built 3.24.0-dev (`ffd40504`). As specified, with these corrections: the pipeline moved out of
`ResearchApp` into `research::upgrade` (`plan`, `judgement`, `judge_prompts`, `gather`, `settle`,
`run_all`, the table) so the single `/upgrade`, the bulk run and the shell share one parser and one
set of writes; the single `/upgrade` now distinguishes *contradicted* from *no corroboration* (before,
both read "not corroborated"); the Output row is a new kind, `research_upgrade`, anchored to the fact
(Enter jumps to it — there is no prose paragraph for a card), not a `research_drift` row; the "cost
gate" is `research.session_budget_warn`, a hard stop for the bulk run in the TUI (the judge call now
counts toward the session cost), while the shell run is bounded by `--max` only; a provider failure
stops the run rather than skipping 24 more facts. The judge stub test runs the loop over a seeded
project (three `model` facts, one `wikidata`, one empty): one upgraded, one silent, one contradicted,
only the corroborated fact's provenance moves, `--max 1` judges one and skips one, dry-run is the
caller not calling the loop.

- `/upgrade all [facts/path] [--max N] [--dry-run]` and `--upgrade all|<path>`: iterate the
  `model`-origin facts under the target (default the whole Facts book), run the existing gather →
  judge → `pick_corroborator` → `finish_upgrade` per fact, stop at `--max` (default 25) or the
  cost gate, and print a table: *upgraded / no corroboration / contradicted / skipped*.
  Non-destructive as before; contradicted facts get a `RESEARCH_DRIFT`-style row in the TUI.
- Tests: the loop over a fixture provenance file with three model facts and a stubbed judge;
  `--max` honoured; `--dry-run` makes no call and writes nothing.

### ANSWER-F — `inkhaven research --check`: the health gate
✅ built 3.24.0-dev (`e5ebc134`). As specified, with these corrections: there was no
`/deadsources` cache to reuse, so one now exists — `.inkhaven/deadsources-cache.json`, written by
`--deadsources` and `--check --probe`, read by a plain `--check` (reported as `[cached <date>]`, or
`[no cache — run with --probe]`); the anachronism count runs over the curated list and the Wikidata
cache with no lookup and reports pending terms beside it; `--aging-days` is a knob (default 180);
`inkhaven doctor`'s Research section prints the gate's command line.

- One headless run, no LLM, no network except the optional dead-source probe: counts unsupported
  paragraphs (`unsupported`), stale links (`stale_links`), aging facts (`aging_facts`, default 180
  days), dead sources (reuses the `/deadsources` cache when fresh, `--probe` forces), open
  contradictions (`GraphGroundingSignals::open_contradictions`), and anachronism hits when a cache
  exists. Prints a six-line summary (or `--json`), exits **1** when any `--max-*` threshold is
  exceeded (`--max-unsupported`, `--max-stale`, `--max-dead`, `--max-contradictions`; unset = never
  fail). Designed for a git pre-push hook and the `on_save` hook family.
- `inkhaven doctor` *Research* section links to it; the Tutorial 103 upkeep section gets the hook
  recipe.
- Tests: threshold table; exit codes; `--json` shape; runs in well under a second on the probe
  project.

## Dependency and cost posture
- **No new crates.** Wikidata (ANSWER-D) is the existing keyless adapter plus one typed fetch;
  everything else is edges, the existing judge prompt, and the export assembler.
- **LLM calls** only in ANSWER-C (one per changed paragraph) and ANSWER-E (as `/upgrade` today);
  both print a plan and sit behind the cost gate. A, B, D, F are deterministic.
- **No on-disk shape moves.** New files are caches (`anachronism-cache.json`) and an optional
  allowlist; exports change only when `--citations` is asked for.

## Recommended order
1. **ANSWER-A + ANSWER-C** first — they share the card and the stance plumbing, and together they
   close the loop LOOP-D left half-open (flag → judge → act).
2. **ANSWER-B** — the headline for nonfiction writers; independent of A/C and testable through
   the export probe.
3. **ANSWER-D** — the new check; the only phase with design risk (noun selection), so after the
   sure wins.
4. **ANSWER-F**, then **ANSWER-E** — both small once A–D exist.

## Decisions — confirmed 2026-12-18

All five confirmed as recommended; the text below keeps the alternatives that were weighed.
- **D1 — what `Enter` does on a facts-behind row.** ✅ Opens the card. Proposed: opens the card (jump moves inside
  the card). Alternative: keep jump and add a second chord for the card; the free `Ctrl+V` keys
  are digits 3–9 and punctuation other than `? @ & # =`.
- **D2 — endnote text.** ✅ Tiered: `@key` when the fact resolves to a source, otherwise fact sentence + provenance; `--citations strict` drops facts without a source. Proposed: fact first sentence + provenance line, `@key` when resolvable.
  Alternative: `@key` only (silent when the fact has no Sources entry), which gives cleaner
  footnotes but loses model/computed facts entirely.
- **D3 — default for `--citations`.** ✅ `off`, plus `export.citations` in `inkhaven.hjson` so a project sets it once. Proposed `off` (no export changes without asking).
  Alternative: `keys` by default for projects that have a Sources book.
- **D4 — `/drift` auto-clear.** ✅ Confirm in the TUI, `--auto-clear` headless. Proposed: `agrees` clears only on confirm in the TUI and only with
  `--auto-clear` headless. Alternative: always clear on `agrees` (the judge is the point).
- **D5 — anachronism noun sources.** ✅ Deterministic only in 3.24.0; the curated list is extendable from a project file; the cache also stores misses; an LLM `--deep` pass is a later release. Proposed: Glossary + World + cast + curated list + capitalised
  phrases, nothing else. Alternative: an LLM pass to extract candidate terms per chapter (better
  recall, one call per chapter, non-deterministic).

## Relationship to the other research tracks
RESRCH-LOOP built the paragraph → fact link; RESRCH-ANSWER is what the link is **for**: reading
it in the editor, exporting it, keeping it true, and letting the dated corpus check the prose.
RESRCH-6 (acquisition frontier) stays reserved; nothing here adds facts except `/upgrade --all`,
which only re-grounds ones that already exist.
