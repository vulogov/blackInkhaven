# RESRCH-READ — The Corpus Reads the Paper (3.25.0 track proposal)

| | |
|---|---|
| **Status** | **Proposed 2026-12-19 for 3.25.0** · phases READ-A … READ-F (**READ-A built 2026-12-19**, `ddd9778b`; **READ-B built 2026-12-20**, `1f2f1465`; **READ-D built 2026-12-20**, `666dbd4f`; **READ-C built 2026-12-20**, `88655efa`; **READ-E built 2026-12-20**, `81624982`; **READ-F built 2026-12-21**, `0efb5010` — track complete) · decisions D1–D5 **confirmed 2026-12-19** (all as proposed) |
| **Builds on** | RESRCH-2 (R2-B document import: read → chunk → embed as `research_source`, `.inkhaven/research-sources.json`), RESRCH-3 (R3-B `/openalex` / `/arxiv`, R3-D BibTeX / CSL-JSON import), RESRCH-6 so far (snowball, `--agentic`, the `/review` queue), RESRCH-LOOP (paragraph → fact `Cites`), RESRCH-ANSWER (endnotes on export, the fact card, `/anachronism`), LOCI (`@key[locus]`), SOURCES-1 (`BibEntry`, the Sources book) |
| **Theme** | The corpus knows *of* papers — a title, an abstract, a DOI, a citation neighbourhood — but it never reads one. A fact taken from a paper cites the paper, never the page; the abstract is all the judge ever sees; the author's own library of PDFs stays outside unless exported by hand. RESRCH-READ closes the acquisition frontier RESRCH-LOOP and RESRCH-ANSWER kept reserved: fetch the **open-access full text** of a paper by its identifier, chunk it by **page and section**, let a fact **remember the page** it came from so the export cites `@key[p. 12]`, read a paper into **candidate facts** for review, bring the **Zotero library** in directly with its attachments, and finish the two pieces 3.24 left for later (the `--deep` anachronism pass and the namesake filter). |
| **New runtime crates** | **none** — `reqwest`, `pdf-extract` 0.12, `lopdf` 0.42 and `rusqlite` 0.44 (bundled) are already in the tree · network only in READ-A / READ-F (OpenAlex, arXiv, the open-access host the record names, all through `netguard`) and READ-E (Wikidata) · LLM only in READ-C and READ-E `--deep`, both with a plan, `--dry-run` and the cost gate |

## Grounding (verified against 3.25.0-dev at `78a57918`)

- **The scholarly adapter stops at the abstract.** `research::scholarly::{openalex, cited_by,
  works_by_ids, arxiv}` return `Paper{source, id, doi, title, authors, year, abstract_, url,
  referenced_works}`; `parse_work` reads `display_name`, `authorships`, `abstract_inverted_index`,
  `primary_location.landing_page_url` and `referenced_works` — it never reads the record's
  `open_access` or `best_oa_location`, which is where OpenAlex names a legal PDF. arXiv has a stable
  PDF URL per id. `Paper::cite_detail` is already `doi:<doi>` (else `<source>:<id>`), and
  `Paper::to_bibentry` builds the Sources entry (`research.scholarly.auto_cite`).
- **Document import exists and is guarded.** `imports::read_source` reads md / txt / pdf; the PDF
  path caps the file at 100 MiB and runs `pdf_extract::extract_text` on a worker thread with a 30 s
  deadline under `catch_unwind`. `imports::chunk_text(text, research.import_chunk_chars)` packs
  paragraphs. Chunks are embedded with `store.raw().add_document(meta, bytes)` and metadata
  `{kind: research_source, source, name, thread, chunk, imported_at, origin, title}`; the sidecar
  `Imports{sources: name → ImportedSource{path, doc_ids, chunks, …}}` lets a re-import replace the old
  chunks. Gutenberg / Internet Archive / Wikisource / scripture all ingest through this same
  pattern (`App::ingest_gutenberg` is the template) and auto-cite with `add_bibentry`.
- **Fetching from the web is already safe.** `netguard::check_public_url` refuses loopback,
  private, link-local and `.local` / `.internal` names (and names that resolve to them);
  `netguard::redirect_policy(n)` re-checks every hop; `web::read_body_truncated` caps a body by
  bytes. `/deadsources` reports a `document` fact whose file is gone.
- **A grounded fact loses its paper.** `App::start_extraction` records a fact grounded on imported
  sources as `origin: document`, `detail: <source names>` — which `manuscript::source_matchers`
  cannot map to a Sources entry (it reads `doi:` and `<source>:<id>` only). So a fact read out of a
  paper's text exports as *sentence — provenance*, never as `@key`, and nothing records a page.
- **The locus syntax exists.** LOCI (`sources::mod.rs`) parses `@key[locus]` and lints a locus
  against its source's scheme (`Ctrl+V c`); the export path (`extract_cite_keys`) and pandoc
  citations already carry the supplement.
- **The review queue exists.** `/review` (R6-P5) steps through facts whose provenance `thread` is
  `agentic` and that lack `fact:reviewed` — keep / delete / mark undisputed.
- **Zotero is deferred by design.** RESRCH-3 R3-D shipped BibTeX / CSL-JSON import; "PDF-attachment
  embedding + direct `zotero.sqlite` read deferred". `rusqlite` with `bundled` is a dependency
  already (the inner-socrates database).
- **3.24 left two anachronism pieces for later.** Decision D5 kept the noun pass deterministic and
  named an LLM `--deep` pass "a later release"; the stability pass recorded K1 (an entity whose label
  equals a glossary or place term can still be a namesake) with "a `P31`-class filter is a later
  refinement". K2 (HTML shows `[@key]`) and K3 (endnote sections keyed by chapter title) are open.

## Phases

### READ-A — `/fulltext`: fetch the open-access text of a paper
> **Built 2026-12-19** (`ddd9778b`). `src/research/fulltext.rs` (`parse_target`, `oa_copy`, `acquire`,
> `ingest`, `fulltext_cli`); `Paper.oa` / `OaLocation` from `best_oa_location` (`open_access.oa_url`
> as the fallback landing page; `is_oa: false` wins); `scholarly::{work_by_doi, arxiv_by_id}`; the
> shared `imports::ingest_chunks` now carries Gutenberg, Internet Archive, Wikisource, scripture (TUI +
> CLI) and full text. Deviations: the cache file is named by the **identifier slug**
> (`doi-10-….pdf`), not the cite key (two papers can share `smith2020`); an HTML version is cached as
> its extracted `.txt`; an arXiv DOI (`10.48550/arXiv.*`) falls back to the arXiv PDF; the `/openalex`
> "selected row" is the bare form (`/fulltext` reads the last paper shown); a `--snowball` row is marked
> *open access* with a `--fulltext <W-id>` hint (snowball has no TUI rows). `/web --ingest` and
> `/import` keep their own loops (per-batch name dedup, no origin) — unchanged.
- `/fulltext <doi | openalex W-id | arXiv id | title>` and `inkhaven research --fulltext <…>
  [--json]`. Resolve the work on OpenAlex (`filter=doi:` for a DOI, `openalex_id:` for a W-id, the
  existing search otherwise); extend `parse_work` with `open_access{is_oa, oa_url}` and
  `best_oa_location{pdf_url, landing_page_url, license, version}` (new optional `Paper` fields). An
  arXiv id goes straight to `https://arxiv.org/pdf/<id>`.
- Download through `netguard` (every hop public, at most 5 redirects), a byte cap equal to the import
  cap, and a `%PDF` magic check; cache the file under `.inkhaven/fulltext/<cite-key>.pdf` so a re-run
  and `/deadsources` have it. Extract with the existing guarded `imports::read_source`.
- Ingest through the shared `research_source` path (factor the Gutenberg body into one
  `ingest_text(name, url, origin, extra_meta, text)` used by all five adapters): metadata gains
  `origin: fulltext`, `doi`, `openalex`, `license`, `version`. Auto-cite the paper with
  `Paper::to_bibentry` when `research.scholarly.auto_cite`.
- **Only open access** (D1): a work with no OA location is reported with its landing page and
  nothing is fetched. No proxy, no shadow library, no paywall workaround — not configurable.
- `/fulltext` on the selected row of an `/openalex` reply and on a `--snowball` report row.
- Tests: `parse_work` over a fixture record with and without `best_oa_location`; the magic check;
  the cap; a non-public `pdf_url` refused; ingest replaces earlier chunks of the same paper.

### READ-B — The fact remembers the page
> **Built 2026-12-20** (`1f2f1465`). `src/research/pages.rs` (`detect_heading`, `printed_page_offset`,
> `chunk_pages`, `page_locus`); `imports::read_pdf_pages` (`pdf_extract::extract_text_by_pages` under the
> shared `guarded_pdf`); `imports::ingest_chunks_with` (per-chunk `page_start` / `page_end` / `section`);
> `rag::SourceHit` + `single_paper_locus` (D3) and the `[source: … · p. N · § S]` header;
> `ChatTurn.grounding`; `ProvMeta` / `SourceRecord` `locus` + `section` (serde default, skipped when
> empty); `export::citations::cite_with_locus`. Page boundaries come from `extract_text_by_pages`, not
> form feeds (pdf-extract emits none). Additions: printed page numbers recovered from running page
> numbers; a section-only fact cites `@key[§ S]`; `source_matchers` reads the id before the first ` · `
> so a fact-check verdict appended to a gated fact's detail no longer breaks the Sources lookup
> (`fulltext` joins the gated origins). The HTML version stays without sections (`html_to_text`
> collapses lines).
- **Page- and section-aware chunks.** Read page boundaries with `lopdf` (page iteration over the
  cached file — already a dependency) or from form feeds in the extracted text, whichever the build
  verifies on the probe corpus; detect section headings (numbered `1.`, `2.3`, `Introduction`,
  `Methods`, `References` …) and drop the reference list from the chunks (it is noise to the judge
  and the retriever). Chunk metadata gains `page_start`, `page_end`, `section`.
- **The locus reaches the fact.** When the answer a `/fact` is extracted from was grounded on
  full-text chunks of **one** paper (D3), the provenance becomes `origin: fulltext`,
  `detail: doi:<doi>` (so `source_key_for_detail` resolves it) and a new optional
  `SourceRecord.locus: "p. 12"` / `"pp. 12–13"` / `"§ 3.2"` (serde default — no shape break).
- **The locus reaches the reader.** ANSWER-B's tiers gain the locus: `@key[p. 12]` in footnotes,
  endnotes and `keys` mode; the fact card shows *p. 12 · § 3.2*; the RAG passage header becomes
  `[source: name · p. 12]` so the model can say where.
- Tests: chunking a two-page fixture PDF keeps page numbers; the reference section is dropped; a
  single-source extraction records `doi:` + locus; a mixed-source one stays `document`; the export
  emits `@key[p. 12]`; LOCI lint accepts it.

### READ-C — `/claims`: read a paper into candidate facts
> **Built 2026-12-20** (`88655efa`). `src/research/claims.rs`: `resolve_source` (sidecar name, a unique
> substring, or the paper's `doi:` / `arxiv:` / `zotero:` id; only `fulltext` / `library` sources),
> `plan_sections` (top-level grouping, `[p. N]` markers, parts over 12 000 chars, sections under 300
> dropped), `prompts`, `parse_claims` (`p. N | claim`, at most 6 per call), `insert_claims` (the paper's
> chapter under Facts, `/fact`'s `dedup_warn_score` + exact match, `SourceRecord … thread: claims`
> `.with_locus`), `run_all` / `render_*` / `claims_cli`. TUI `ClaimsState` (one stream at a time, cost
> into `session_cost`, budget stop); `/review` takes `agentic | claims`. Deviations: (1) the origin
> follows the source — a library copy's claims record `origin: library`, not `fulltext`; (2) the chapter
> is titled by the paper (≤ 60 chars), so its path slug is the paper's; (3) sub-sections join their
> top-level section (one call per `3`, not per `3.1`, `3.2`), so `--max` counts real sections;
> (4) `--max` is shared with `--upgrade` through a `max_modes` group; (5) a near-duplicate must also
> state the same figures (`claims::numbers`) — the live run showed E5 scores of BLEU results for two
> language pairs above 0.92, which silently dropped a real claim.
- `/claims <source> [--section S] [--max N] [--dry-run]` and `--claims`: for an ingested full-text
  source, one provider call per section (bounded by `--max`, default 8) asks for the paper's
  checkable claims — each with its page — in the project language.
- The claims land as facts under `facts/<paper-slug>` with `origin: fulltext`, `detail: doi:…`,
  the page as `locus`, and provenance `thread: claims`; `/review` takes them (its queue widens from
  `agentic` to `agentic | claims`) — keep / delete / mark undisputed (D4). Duplicates of an existing
  fact (`/diff`'s similarity) are skipped and counted.
- The plan prints first (sections, calls, the cap); `--dry-run` stops there; the session budget
  stops the TUI run as in `/upgrade all`; the shell exits 2 when a provider failure stopped it.
- Tests: the section planner over a fixture; the claim parser (claim + page) over stub replies;
  duplicates skipped; `--dry-run` writes nothing; the review queue lists `claims` facts.

### READ-D — The Zotero library, read directly
> **Built 2026-12-20** (`666dbd4f`). `src/research/zotero.rs`: `open_readonly` (`file:…?mode=ro&immutable=1`,
> `SQLITE_OPEN_READ_ONLY | URI`), `read_library` (items × itemTypes × itemData × `fieldsCombined`/`fields`
> × itemDataValues; creators with `creatorTypes`; `itemAttachments` PDFs; `deletedItems` skipped;
> collection scope recursive over `parentCollectionID`), `Item::to_bibentry` (`note: zotero <key>`),
> `SourcesIndex` + `place` (DOI, then key), `import` / `render` / `json_report` / `zotero_cli`.
> `ImportedSource.mtime` + `imports::set_source_mtime` carry idempotency. `rag::SourceHit.zotero`;
> `single_paper_locus` now returns the origin (`library` when every passage is a library copy, else
> `fulltext`); `library` is gated like `fulltext`; the fact card reads *library copy · … · p. 12*.
> Deviations: (1) an item without a DOI records the identifier of the Sources entry it merged into
> (that entry's DOI, or its `arxiv` / `openalex` note — `zotero::detail_for`), else `zotero:<item key>`
> (resolved through the new entry's `note`); source names are keyed on the Zotero item key and the
> sidecar records `identity` beside `mtime`, so an identifier change re-tags rather than duplicates; (2) dedup by cite key treats a *generated* key as the same work only
> when the title matches too — otherwise the key takes a suffix — so two different `smith2020`s are not
> merged; (3) `attachments:` (base-directory-relative) paths are reported missing, as the base directory
> lives in Zotero's prefs, not the database; (4) the import runs synchronously in the TUI, as folder
> `/import` does; (5) `--dry-run` joins the `plan_modes` group with `--drift` / `--upgrade`.
- `/import zotero [path]` and `inkhaven research --zotero [path] [--dry-run]`: open
  `zotero.sqlite` **read-only and immutable** (`file:…?mode=ro&immutable=1`, so a running Zotero's
  lock is no obstacle), default path `~/Zotero/zotero.sqlite`.
- Items become Sources entries (`items` × `itemData` × `fields` → `BibEntry`: type, title,
  creators, date, DOI, URL, publication), deduplicated by DOI, then by cite key, against the Sources
  book; collections can scope the import (`--collection <name>`).
- PDF attachments (`itemAttachments`: `storage:<file>` under `storage/<key>/`, or a linked path)
  are ingested through READ-A's text path with READ-B's pages, `origin: library`, `detail: doi:…`
  — the author's own copies, so a paywalled paper the author owns is read from disk, never fetched.
- One-way and idempotent (D5): a re-run adds what is new and refreshes changed attachments by
  mtime; nothing is ever written to Zotero.
- Tests: a fixture `zotero.sqlite` built in the test with the minimal tables (items, itemData,
  itemDataValues, fields, itemTypes, creators, itemCreators, itemAttachments, collections,
  collectionItems); dedup by DOI; a missing attachment reported, not fatal; `--dry-run` writes
  nothing.

### READ-E — `/anachronism --deep` and the namesake filter
> **Built 2026-12-20** (`81624982`). `src/research/anachronism_deep.rs` (`jobs`, `prompts`,
> `parse_terms`, `apply`, `Run`, `DeepCache`); `wikidata::accept_entity` + `NAMESAKE_CLASSES` in
> `fetch_dates`. Deviations: "geographic or administrative" is read from **location claims**
> (P625 / P131 / P30 / P706), not a P31 class list — a town's P31 is one of hundreds of
> subclasses (*market town*, *commune of France*) and walking the tree costs a request per hit;
> the person / fiction / creative-work / name / disambiguation rejection applies to **every**
> looked-up term, not only Glossary and Places (cast names are never looked up, so no term may
> date by a person); a place term is cached under its own key (`place:<term>`), and a hit cached
> before the filter (`filter: 0`) is looked up again while a cached miss stands; the deep cache is
> keyed by **chapter id** holding the fingerprint (FNV-1a over the prompt version and the text),
> so an edit replaces the entry instead of growing the file; a proposed term must occur verbatim
> in the chapter or it is dropped; `--max` (default 12) caps the calls and the rest are deferred;
> the CLI exits 2 when a call failed and still reports what was gathered; `--dry-run` now also
> works without `--deep` (the plan and the lookups it would make).
- `--deep` (D5 of 3.24, deferred then): one provider call per chapter asks for the period-sensitive
  nouns the deterministic pass cannot know (objects, institutions, idioms), cached by the chapter's
  fingerprint in `.inkhaven/anachronism-deep.json`; the terms then go through the same dating and
  cache as every other term. Plan first, `--dry-run`, the cost gate.
- **The namesake filter (K1).** A Wikidata hit for a Glossary or Places term is accepted only when
  its `P31` (instance of) is not a human (`Q5`), a fictional entity, or a creative work, and — for a
  Places term — when it is a geographic or administrative entity. `fetch_dates` already batches the
  claims of every exact hit, so the filter costs no extra request.
- Tests: the deep-term parser over stub replies; the chapter cache; `P31` filtering over fixture
  claims (a human and a novel rejected, a town accepted for a place term).

### READ-F — Leftovers the export and the graph still owe
> **Built 2026-12-21** (`0efb5010`). `src/export/html/cites.rs` (`CiteLinker::{stash, restore,
> bibliography_page}`, `label`); `citations::NoteChapter` + `note_chapter_of` (was `chapter_title_of`);
> `snowball::{read_queue, ReadMark, read_summary}` + `fulltext::acquire_paper`; `check::doi_page_counts`
> and `Report.{doi_facts_without_page, doi_facts}`. Deviations: (1) the HTML pass stashes each
> resolvable cite as a private-use placeholder **before** the Markdown step (a `_` in a key would
> otherwise turn into emphasis) and links it once every page is assembled, so `numeric` numbers by the
> **cited** set in bibliography order; `bibliography.html` lists only the cited works (the Sources
> appendix still lists all), and code / math paragraphs are left as written; (2) the in-text form is
> *(Quill 1848, p. 12)* — *A and B*, *A et al.*, *n.d.*, the title when there is no author; (3) the
> endnote section of a paragraph with no chapter keys on its **book's** id; (4) `--fulltext` leaves
> the clap `research_mode` group so its bare form can join `--snowball` — it lists every other mode in
> `conflicts_with_all` instead; a value with `--snowball`, a bare `--fulltext` alone and `--max` with a
> single-paper `--fulltext` are refused at dispatch; (5) the read queue is references first, then
> citers, each id once, and a neighbour is read with `acquire_paper` (already resolved — no second
> OpenAlex request); a failure is marked on its row and never stops the pass; (6) the `--check` count
> skips a sidecar record whose fact is gone, reads a gated detail (`doi:… · fact-check: …`), counts a
> section-only locus as no page, and prints the DOI total beside it (*4 of 9 citing a doi*).
- **HTML keys (K2).** The HTML site renders `@key` and `@key[locus]` as *Author Year, p. 12* from the
  Sources book, linked to a generated `bibliography.html` page; unresolved keys stay visible.
- **Endnotes by chapter id (K3).** Sections key on the chapter's node id and print its title, so two
  chapters titled *Interlude* keep separate notes.
- **The snowball reads too.** `--snowball <seed> --fulltext [--max N]` ingests the open-access
  neighbours (default 5) through READ-A; the report marks which were read.
- **The gate sees reading.** `research --check` gains a seventh, informational count — facts with a
  `doi:` source but no page — never a failing threshold by default.

## Dependency and cost posture
- **No new crates.** Full text is `reqwest` + `netguard` + the existing PDF path; pages are `lopdf`;
  Zotero is `rusqlite`.
- **Network** only to OpenAlex, arXiv and the open-access host a record names (every hop through
  `netguard`), plus Wikidata in READ-E. Keyless; `research.scholarly.mailto`, when the author set
  it, joins OpenAlex's polite pool as today.
- **LLM calls** only in READ-C (one per section) and READ-E `--deep` (one per chapter, cached); both
  print a plan, honour `--dry-run` and the session budget.
- **On-disk shape:** new `.inkhaven/fulltext/` cache, `.inkhaven/anachronism-deep.json`; optional
  `Paper` / `SourceRecord` fields (`locus`, OA fields) with serde defaults; chunk metadata gains
  keys. Nothing existing moves.
- **Licensing:** full text stays in the project's local store; no export ever carries a paper's
  text; the OA `license` is recorded on the source and shown by `/sources`.

## Recommended order
1. **READ-A** — the fetch everything else reads.
2. **READ-B** — the page; it is what makes the endnotes worth having.
3. **READ-D** — Zotero brings the author's own PDFs through A + B with no new network.
4. **READ-C** — claims, once there are pages to cite.
5. **READ-F** then **READ-E** — the export and anachronism refinements.

## Decisions — confirmed 2026-12-19 (all five as proposed)
- **D1 ✓ — which full text is fetched.** Decided: open access only, from OpenAlex's
  `best_oa_location` and arXiv; nothing else, not configurable. Alternative: also ask Unpaywall when
  `research.scholarly.mailto` is set (it requires an email per request), which finds some repository
  copies OpenAlex lacks.
- **D2 ✓ — an open-access version with no PDF.** Decided: accept the landing page's HTML through
  `html_to_text` when `best_oa_location` has no `pdf_url`, marked `version: html`, with no pages
  (sections only). Alternative: PDF only; report the landing page and stop.
- **D3 ✓ — the locus when an answer drew on several chunks.** Decided: a locus (page or page range)
  only when every source chunk behind the answer belongs to one paper; mixed sources keep today's
  `document` provenance. Alternative: always attach the first chunk's paper and page, and let the
  confirm overlay show it for correction.
- **D4 ✓ — where `/claims` puts its claims.** Decided: the Facts book under `facts/<paper-slug>`,
  untrusted and in the `/review` queue, so nothing is filtered silently. Alternative: the Notes book
  (speculative), promoted to Facts by hand.
- **D5 ✓ — Zotero scope.** Decided: read-only, immutable `zotero.sqlite`, items + PDF attachments,
  one-way and idempotent, collections as an optional scope. Alternative: keep it deferred (the
  BibTeX / CSL-JSON export path stays the way in) and spend the phase on READ-C instead.

## Relationship to the other research tracks
RESRCH-LOOP joined the corpus to the prose; RESRCH-ANSWER made the link speak. RESRCH-READ is the
acquisition frontier both kept reserved, done in the same discipline: nothing is ingested that the
author did not ask for, every fact still carries its provenance, and what the model proposes waits
in `/review`. It deepens the sources the earlier tracks cite — a fact now points at a page, not
just a paper — and it is the last research track the roadmap names.
