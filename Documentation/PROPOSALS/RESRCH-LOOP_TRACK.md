# RESRCH-LOOP — Closing the loop with the manuscript (track proposal)

| | |
|---|---|
| **Status** | **Track complete — LOOP-A through LOOP-F built 2026-12-16 (3.23.0-dev)** · decisions D1–D4 confirmed 2026-12-16 (edge-only Enter, quantity/date/name-with-quantity-or-date heuristics, flag-never-delete staleness); D4 corrected in implementation: every `Ctrl+V` letter is taken (`b` is the bookmark toggle), so the chord is **`Ctrl+V =`** |
| **Builds on** | RESRCH-1..5 + UX + Undisputed (the Facts corpus, provenance, the trust ladder, `/stale`, `/promote`), SOURCING (`Ctrl+V @` cite picker, `@key` tokens), SCHOLAR P4 (`Ctrl+V ?` Confront), SEMNET (the edge store), TIMELINE-1/2, CONTINUITY (quantity extraction), WORLD fact-check (declared places) |
| **Theme** | Every research track so far moves facts **into** the corpus and keeps them healthy there. The manuscript is still on the other side of a wall: the only bridge is Confront, which grades one open paragraph against the corpus and forgets the result when the pane is dismissed. RESRCH-LOOP makes the link between a paragraph and the facts behind it a **first-class, stored, two-way** thing — so the editor can cite a fact, the corpus can say where a fact is used, the manuscript can generate its own research agenda, a fact can go stale because the prose changed, a dated fact can become a Timeline event, and the facts about a character or place can be read in one place. |
| **New runtime crates** | **none** · **no network** · one phase (LOOP-C) uses the LLM optionally |

## Grounding (verified against 3.23.0-dev)

- **The cite picker exists for Sources, not Facts.** `Ctrl+V @` opens `Modal::CitePicker`
  (`src/tui/app.rs`, `open_cite_picker`): every valid Sources entry, ranked against the open
  paragraph by `sources::relevance_score`, Enter inserts `@key`. Facts never appear in it.
- **Confront already judges a paragraph against the corpus** (`Ctrl+V ?`, `confront_paragraph`):
  the worker grades retrieved facts and sources as contradicts / tension / qualifies / agrees /
  silent, emits Output messages of kind `CONFRONT` anchored by `source_paragraph_id`, and persists
  stance edges. **But** `contradiction::confront_stance_edges` writes the destination as
  `EndpointRef::Extern(ExternRef::Evidence { label })` — the *label* of the evidence, not the fact
  node's id. So nothing today answers "which paragraphs rest on this fact".
- **The edge store has what the link needs.** `storage::edge_store::Edge { src, dst, kind,
  directed, weight, reason, origin, attrs }`, kinds include `Cites`, `SourcedFrom`, `Mentions`,
  `EventInvolves`, `Agrees` … , origins `Authorial | Structural | Promoted | Judged | Derived |
  Imported`, queries `outgoing / incoming / by_kind / by_origin / delete_by_origin`. A paragraph →
  fact `Cites` edge with `EdgeOrigin::Authorial` is one `insert`.
- **Fact provenance** lives in `.inkhaven/fact-sources.json` (`provenance::Provenance { facts:
  BTreeMap<fact-uuid, SourceRecord { origin, detail, query, thread, created_at } > }`).
  `/stale [days]` (`app.rs::run_stale`) is purely **age-based** over `model` / `web` origins.
- **A paragraph content fingerprint exists.** `tui::app::content_fingerprint(&OpenedDoc) ->
  (Uuid, u64)` hashes the editor's lines; Confront uses it to skip re-grading unchanged prose.
- **Claim detectors exist, deterministic and multilingual.** `continuity::extract_quantities
  (sentences, lex)` finds numbers + units (en/ru/fr/de/es lexicons); `world::fact_check::
  check_paragraph` knows declared places, moons, minerals; `timeline::calendar::Calendar::parse`
  turns a date string into a point + inferred precision; `glossary::GlossaryEntry::surface_forms`
  and `cast::build_cast` give the project's names.
- **The batch runner takes one question per line**, `#` comments ignored (`research/batch.rs`),
  and `/fact` already understands a `→ path` insertion target.
- **Timeline events** are paragraphs with `EventData { start_ticks, end, precision, track }`;
  `cli/event.rs::apply_set` is the pure rule function and `inkhaven event add/set` the CLI.
- **The Output pane** carries anchored, dismissable, kind-tagged messages (`pane::output::Message
  { kind, severity, source_paragraph_id, metadata, … }`); kinds `CONFRONT`, `SOURCING`,
  `FACT_CHECK_WARNING` are the neighbours of what this track emits.
- **Hooks**: `on_save`, `on_create`, `on_rename` (store-fired) plus the TUI-fired set; the TUI
  save path is where a fingerprint comparison can run without a hook.

## The one new thing: the paragraph → fact link

Everything below hangs off a single stored relation:

```
Edge { src: Node(paragraph), kind: Cites, dst: Node(fact), origin: Authorial,
       attrs: { "fingerprint": <u64 of the paragraph when cited>, "via": "picker|confront|cli" } }
```

- Written by the editor (LOOP-A), optionally by Confront when the author accepts a graded
  relation, and by the CLI.
- Read by `/used` and the unsupported-claims scan (LOOP-B), by staleness (LOOP-D), and by the
  Timeline and entity views (LOOP-E/F) for their "evidence" columns.
- Deleted with the paragraph (the edge store's `delete_nodes` already runs on node delete) and
  shown as a dangling edge by `inkhaven check` if the fact is gone.

Confront's existing `Extern(Evidence { label })` destination stays for what it is (a graded
label); when the retrieved evidence *is* a fact node, Confront additionally records the fact id in
the message metadata so the author can press one key to turn "agrees" into a `Cites` edge.

## Phases

### LOOP-A — Cite a fact from the editor — **✅ built 3.23.0-dev**
Built as specified with two corrections from the code: the picker's Facts list is `Tab` inside
`Ctrl+V @` (opens straight on the facts when the Sources book is empty); provenance `detail` never
carries an `@key`, so `manuscript::source_key_for_detail` matches the fact's `doi:` or `source:id`
against the Sources entries' `doi` / `note` fields instead. Chip `⚑N ◆n`, chord `Ctrl+V =`
(kind `facts_behind`, Enter jumps to the fact), `--cite` / `--uncite`. Module
`src/research/manuscript.rs`.
- `Ctrl+V @` gains a second list: **Facts**, toggled with `Tab` inside the picker (Sources is still
  the default; the status line says which list is up). Rows are Facts-book paragraphs ranked by
  `relevance_score` against the open paragraph, marked `◆` when relevant, with the provenance
  origin as a suffix (`[wikidata]`, `[computed]`, `[model]`).
- Enter records the `Cites` edge (fingerprint = `content_fingerprint`) and, when the fact's
  provenance names an auto-cited source (`detail` carries the `@key` RESRCH-3 adapters file), also
  inserts that `@key` at the cursor — the fact gives the paragraph its bibliography entry for free.
  Without a source key nothing is typed; the link is the deliverable. *(Decision D1.)*
- The editor's facts chip (`editor.show_facts_chip`, today `⚑N` = the Facts-book total) gains a
  per-paragraph part, `⚑N ◆n`, for the open paragraph's cited facts; `Ctrl+V b` ("behind" —
  free, see D4) lists them in the Output pane as `Info` messages with a `jump to fact` action.
- Headless: `inkhaven research --cite <paragraph-path> <fact-path>` and `--uncite`.
- Tests: picker toggle + ranking (unit, like the Sources picker tests); edge written once and
  idempotent; fingerprint stored; `@key` inserted only when present. Probe step in `flows_probe`.

### LOOP-B — Where a fact is used, and what has nothing behind it — **✅ built 3.23.0-dev**
`/used`, `/unsupported`, `--used`, `--unsupported` (`--json`), the doctor *Research* section,
`ink.research.used` / `ink.research.unsupported`. One correction: `continuity::extract_quantities`
only finds time and distance quantities with a unit, so the detector has its own digit-token,
year and calendar-date pass and uses the lexicon only for spelled-out durations and distances.
- `/used <fact path | id>` in the research TUI: incoming `Cites` edges → `Book/Chapter/¶` rows with
  the first line of each paragraph; `Enter` on a row opens the paragraph in the writing TUI's
  usual "jump" sense (status message with the path; the research TUI never edits prose).
- `/unsupported <book | book/chapter>`: walk the user book, run the **deterministic** claim
  detectors per paragraph — quantities (`extract_quantities`), dates (`Calendar::parse` over
  date-shaped tokens), declared places, glossary and cast names in the same sentence as a
  quantity or date — and list paragraphs that carry a claim but have **no** outgoing `Cites`
  edge. One row per paragraph: `Book/Ch/¶  3 claims · 0 facts  "In 1847 the harbour held 40 ships"`.
  No LLM; runs in well under a second on a novel.
- Headless mirror: `inkhaven research --used <fact>` and `--unsupported <book>` (`--json`).
  `inkhaven doctor` gains one line under Research: *N paragraphs with claims and no cited fact*.
- Bund: `ink.research.used` and `ink.research.unsupported` (read-only words, like the five
  existing ones).
- Tests: detector unit tests per language (reuse the continuity lexicons); an `unsupported`
  fixture book with three claim paragraphs, one cited; the doctor line.

### LOOP-C — Questions from the manuscript — **✅ built 3.23.0-dev**
`manuscript::questions_for` / `render_questions_file` / `split_arrow`; `/questions` writes
`.inkhaven/questions-<scope>.txt`; `--questions-from [-o] [--rewrite]`. The batch runner parses the
`→` suffix with the same quote-aware rule as `/fact`; on an `--auto-confirm` run a missing
`facts/<chapter>[/<sub>]` is created (`ensure_facts_target`, chapter then subchapter, announced on
stderr) and a path outside the Facts book or deeper fails that question only. Without
`--auto-confirm` the target is recorded in the report and nothing is created. One deviation from
the plan: the strict resolver is not reused verbatim — creating the missing chapter is the useful
behaviour for a generated agenda, and it is explicit and logged.
- `inkhaven research --questions-from <book | book/chapter> [-o questions.txt]` turns the LOOP-B
  claim list into a **batch file**: one question per line, each suffixed with the existing
  `→ Facts/<Book>/<Chapter>` target so the answers file themselves next to the chapter they
  support. Deterministic form: `Is it true that "<sentence>"?` With `--rewrite` and a provider,
  one LLM call per chapter rewrites the templated lines into real questions (*"How many ships
  could the harbour at X hold in 1847?"*), keeping the `→` suffix.
- `batch.rs` learns the `→ path` suffix (today it ignores it) and uses `resolve_insertion_target`
  — the strict 3.23 resolver — so a bad target aborts the question, not the run.
- Research TUI: `/questions <book/chapter>` writes the same file and reports the path; the author
  then runs `--batch` or asks the questions one by one.
- Tests: file shape; `→` parsed by batch; a chapter with no claims yields an explicit "nothing
  to ask" instead of an empty file.

### LOOP-D — Facts go stale because the prose changed — **✅ built 3.23.0-dev**
`manuscript::mark_stale` runs from both editor save paths (`save_current`, `save_doc`): the
fingerprint comparison sets or clears `attrs.stale_since` by re-writing the edge (the store has
no in-place attr update); one `research_stale` Output row per paragraph; `/stale` and the new
`--stale [DAYS]` share `render_stale_report`; `Ctrl+V =` rows carry *stale since*; doctor counts
the flagged links. Not built: the CLI-edit path — there is no `inkhaven paragraph replace`, so
nothing outside the editor rewrites prose today.
- On every TUI save of a paragraph with outgoing `Cites` edges, compare `content_fingerprint`
  with each edge's stored one. On mismatch set `attrs.stale_since = <rfc3339>` (do **not** delete
  the edge — the author may have only fixed a typo) and emit one Output message, kind
  `RESEARCH_STALE`, severity `Info`, anchored to the paragraph: *"3 cited facts predate this
  text — re-run Confront (Ctrl+V ?) or re-cite"*. Re-citing (LOOP-A) or an accepted Confront
  "agrees" refreshes the fingerprint and clears the flag.
- `/stale [days]` gains a second section, **changed paragraphs**, listing facts whose citing
  paragraphs changed, newest first — the manuscript-side counterpart of the age-based list. The
  headless `--stale` flag (new; today `/stale` is TUI-only) prints both sections.
- The store-fired `on_save` hook is left alone: the comparison needs the editor's fingerprint,
  which only the TUI has; CLI edits (`inkhaven paragraph replace`) recompute the fingerprint from
  the stored body and flag the same way.
- Tests: save without change → nothing; save with change → `stale_since` set, one message, no
  duplicate on the next save; re-cite clears it.

### LOOP-E — A dated fact becomes a Timeline event — **✅ built 3.23.0-dev**
`cli::event::add_event` is the refactored shared path (`inkhaven event add` prints over it);
`manuscript::promote_to_event` reads `first_date_token` (year or dotted date, first wins) or
`--start`, creates the event in the user book's Timeline chapter (`--book` when there are several),
records `event → fact` as `SourcedFrom` / `Promoted`, and `users_of` lists promoted events as
`[event] <title>`. `/event`, `--event --book --track --start`. Refusals: Timeline off, undated fact,
non-fact reference.
- `/event <fact path | id> [--track <name>]` in the research TUI (and `inkhaven research --event`
  headless): parse the fact's body with the project `Calendar` (first date-shaped span wins;
  `--start` overrides), create the event paragraph through the same path `inkhaven event add`
  uses, and record `Edge { event → fact, SourcedFrom, Promoted }` so the event's inspector shows
  its evidence and `/used` shows the event among the fact's users.
- Requires `timeline.enabled`; refuses with the usual one-line message otherwise. A fact without a
  parseable date is refused with the calendar's own error, never guessed.
- Tests: gregorian and a preset calendar; precision inferred; refusal paths; the edge.

### LOOP-F — Everything the corpus knows about an entity — **✅ built 3.23.0-dev**
`manuscript::entity_index` (glossary surface forms, Characters and Places rosters, declared World
places) feeds `index_mentions`, called from `insert::insert_paragraph` for every Facts-book insert
(so `/fact`, batch, agentic, `/promote` and manual inserts all index); edges are
`fact → Extern(Declared{kind,label})`, `Mentions`, `Derived`. `/about <name>` and `--about`
(`--json`) read them and lazily index a corpus with no mention edges yet; `--reindex-mentions`
rebuilds. Not built: the left-pane `@` tree filter — the facts tree has no filter facility today
and `/about` answers the same question; revisit with the next UX pass.
- At fact insertion (every path: `/fact`, batch, agentic, promote), scan the fact body for the
  project's names — glossary `surface_forms`, cast names, `declared_places` — and write
  `Edge { fact → Extern(Entity { kind, name }) , Mentions, Derived }`. A one-off
  `inkhaven research --reindex-mentions` backfills existing corpora.
- `/about <name>` lists the facts (with origin and age) plus, through LOOP-B, the paragraphs that
  cite them. The left-pane Facts tree gets an `@` filter that keeps only facts mentioning the
  typed name (the tree already has a text filter in the picker).
- The World and Character companions can reuse the same edges later for an "evidence" column;
  out of scope here beyond writing them.
- Tests: mention extraction per language; backfill idempotent; `/about` ordering.

## Dependency and cost posture
- **No new crates, no network.** Every phase is edges + existing detectors + existing pickers.
- **LLM only in LOOP-C `--rewrite`**, one call per chapter, behind the usual confirm-above-calls
  cost gate; everything else is deterministic and instant.
- **No on-disk shape moves.** Edges go to the existing edge store; provenance JSON is unchanged;
  the fingerprint and `stale_since` live in edge `attrs`.

## Recommended first cut
1. **LOOP-A + LOOP-B together** (one release) — they are two ends of the same edge, and `/used`
   plus `/unsupported` make the link visible the day it exists.
2. **LOOP-D** next — cheap once the fingerprint is stored, and it is the part that keeps the link
   honest.
3. **LOOP-C**, then **LOOP-E**, then **LOOP-F**.

## Decisions — confirmed 2026-12-16

All four were confirmed as proposed; the text below is kept as the record of the alternatives
that were weighed.

- **D1 — what Enter types.** ✅ Confirmed: nothing unless the fact has a source `@key`. Alternative:
  always insert an invisible-in-export marker (`<!-- fact:uuid -->`), which exporters would have
  to strip. The edge-only route needs no exporter changes.
- **D2 — unsupported heuristics.** ✅ Confirmed: quantities, dates, and names-with-a-quantity-or-date.
  Bare names alone (every paragraph mentions a character) would drown the list.
- **D3 — staleness handling.** ✅ Confirmed: flag and keep; never auto-delete a citation. The author
  clears it by re-citing or accepting Confront.
- **D4 — chord for "facts behind this paragraph".** Confirmed as `Ctrl+V b`, then **corrected at
  build time to `Ctrl+V =`**: the free-key list above was wrong — `b` is `view.toggle_bookmark` and
  every lowercase and `Shift+` letter under `Ctrl+V` is bound (`no_default_binding_is_fully_shadowed`
  would have failed). Free keys are digits 3–9 and punctuation other than `? @ & #`; `=` reads as
  "rests on" and sits beside the `@` cite chord.

## Relationship to the other research tracks
RESRCH-5 (synthesis + upkeep) made the corpus produce output and stay healthy; RESRCH-6 is
reserved for the acquisition frontier (deep research, snowballing, full text). RESRCH-LOOP is
orthogonal to both: it does not add facts or output, it **joins the corpus to the prose**. It
should land before RESRCH-6 — the more you pull in, the more you need to know what the
manuscript actually rests on.
