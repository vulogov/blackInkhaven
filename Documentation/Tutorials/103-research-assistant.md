# Tutorial 103 — The Research Assistant

*Inkhaven 1.5.0*

Your manuscript stands on a foundation of facts: the geography that must stay consistent, the history a
character half-remembers, the physics of an invented world. In Inkhaven those live in the **Facts**
system book — the ground truth that the world-checker (WORLD-4/5/6), the Book-scope RAG chat, the Inner
family, and the Mythology library all draw on. The trouble was always *populating* it: you had to leave
the writing environment, search, read, decide, and hand-type each entry.

**`inkhaven research`** closes that loop. It is a **separate, full-screen TUI** — its own layout and
keymap — where you conduct AI-assisted research and transfer **verified** findings straight into the
Facts (or Notes) corpus, with a confirmation step on every insertion. The output of a session is not a
chat log; it is a richer, audited, *yours* knowledge base that every other feature can immediately use.

This tutorial walks the whole tool top to bottom.

---

## 1. Launching

```sh
inkhaven research                       # opens the thread picker, or your one/default thread
inkhaven research --thread rome         # open (or create) a named, resumable session
inkhaven research --list-threads        # name · last-active · turns · cost   (--format json)
inkhaven research --export-thread rome  # the session as Markdown   (--format json, --output FILE)
```

No `--project` is needed inside a project directory. The screen needs **≥ 80 columns** (it shows a
resize hint below that). Quit any time with **`q`** (outside a text field), or **`Ctrl+Q`** / `Ctrl+C`
from anywhere — the terminal is always restored.

If you forget a key, press **`?`** (outside a text field) for a full quick reference of every
chord and `/command`; any key closes it. **`Ctrl+B h`** opens the same overlay. Since 3.22 all three
companions answer `?` this way. The one-line context hints at the bottom follow
`research.show_keybind_hints` in `inkhaven.hjson`.

---

## 2. The layout

```
┌─ Facts ───────────────┬─ Research · thread: rome ─────────────────┐
│ (the Facts book tree) │ (streaming RAG chat)                      │
│  navigate · pin · edit │  ❯ query 1                                │
│                        │  your question (accent colour)            │
│                        │  the model's answer …                     │
├────────────────────────┴───────────────────────────────────────── ┤
│  context-sensitive hint line  (? toggles)                          │
├──────────────────────────────────────────────────────────────────┤
│ Query  /fact "extract the capacity figure" → Facts/Rome           │
├──────────────────────────────────────────────────────────────────┤
│ [RAG: Facts+Full]  [~$0.031]  [⬡ Rome/Engineering]  [?:help q:quit]│
└──────────────────────────────────────────────────────────────────┘
```

Three focus targets — the **Facts tree** (left ~40 %), the **chat** (right ~60 %), and the **query
prompt**. **`Tab`** / **`Shift+Tab`** cycle them; the active pane's border lights up in the theme's
focus colour. Colours come from your project / global `theme:` config, so the assistant matches the
editor.

The bottom status bar shows the live **RAG mode**, the running **session cost** estimate, your **pinned
nodes**, and any transient message.

---

## 3. Asking — retrieval-augmented chat

Type a question in the query prompt and press **`Enter`**. The answer streams into the chat, **grounded
by your Facts book**: before each query the assistant retrieves the most relevant facts and prepends
them as context, so the model reasons over *your* world, not just its training data.

**`F10`** cycles the RAG mode (also `/rag`):

- **Facts+Full** — your facts *plus* the model's general knowledge (default);
- **Facts only** — answer strictly from your corpus ("if it's not in the provided context, say so");
- **Full only** — no retrieval; the model's knowledge alone.

The query prompt is a real editable field: **`←` `→` `Home` `End`** and `Backspace`/`Delete` edit;
**`↑` `↓`** move between lines and recall **prompt history** at the top/bottom edge; **`Alt+Enter`**
inserts a newline for a multi-line query. The chat pane scrolls with **`j`/`k`/`g`/`G`** (focus it with
`Tab`), and **`Ctrl+F`** searches it (`n`/`N` jump between matches). Queries render in the accent
colour, answers in the default — easy to tell apart while scrolling.

---

## 4. Pinning context

The retrieval is automatic, but you can **force** a fact into every query's context. In the Facts tree,
**`Ctrl+P`** pins (or unpins) the cursor node — up to three, marked `⬡`, shown in the status bar. Pinned
text is always prepended (ahead of the semantic results), and pins persist with the thread. Use it to
keep a load-bearing fact — a timeline, a core rule of your magic system — in front of the model for a
whole line of questioning.

---

## 5. Turning research into facts — the confirmation step

Every insertion is a deliberate, reviewed act. Nothing reaches your corpus without you seeing and
approving it.

### `/fact "instruction" [→ path]`

Extracts **one** titled fact from the **last response**:

```
/fact "extract the daily capacity figure"
/fact "the founding date" → Facts/Rome/History
```

A second LLM call distils the response into `{title, fact}` — **in your project's language** (it never
silently drops to English) — and opens the **editable confirmation overlay**:

```
┌ Confirm insertion → Facts ───────────────────────────┐
│ Title: Aqua Claudia Daily Capacity                   │
│ ──────────────────────────────────────────────────── │
│ The Aqua Claudia carried approximately 190,000 m³ of │
│ water per day, the largest aqueduct in Rome.         │
│ → facts/rome/history                                 │
│ [Tab: field]  [Ctrl+S / Ctrl+Enter: confirm]  [Esc]  │
└──────────────────────────────────────────────────────┘
```

`Tab` switches between **Title** and **Body**; edit freely (full arrow/Home/End editing); **`Ctrl+S`**
(or `Ctrl+Enter`) inserts; **`Esc`** discards. An empty body is refused — you'll be told to type it or
cancel, so you never get a title-only stub.

The `→ path` is optional: with it, the fact lands at that slug path; without it, at the Facts-tree
cursor (a branch hosts it as a child; a paragraph as a sibling). An arrow *inside* the quotes is prompt
text (`/fact "convert C->F"` extracts a conversion; only an arrow after the closing quote is the path).
The path must name a node that exists inside the Facts book — slugs match case-insensitively, a leading
`facts/` is optional — otherwise the command is refused with `no node at … in the Facts book` and
nothing is extracted (3.23; it used to fall back silently to the Facts root). Inserted facts are **re-embedded
immediately**, so they're instantly retrievable by `/diff`, the writing-mode RAG, and every Facts
consumer — no rebuild.

**Provenance (1.5.1).** Every inserted fact records where it came from — `model` (with the originating
research query), `manual`, or `promoted` — in `.inkhaven/fact-sources.json`. The confirmation overlay
shows the pending `src:`; **`/sources`** lists every fact with its origin. **Near-duplicate guard:** if
a `/fact` body closely matches an existing fact, the overlay warns once (`⚠ similar to facts/…`); press
`Ctrl+S` again to insert anyway. It only informs — it never blocks.

### `/promote [notes/path] [→ facts/path]`

Turn a speculative **Note** into a verified **Fact**: re-runs the extraction + confirmation over the
note's text into Facts (provenance `promoted`). With no argument it promotes the thread's most recent
`/note`. Non-destructive — the note stays unless you delete it.

### `/note "instruction" [→ path]`

The same flow, but into the **Notes** book and preserving a **speculative** voice ("this *might*
connect…"). Facts are verified ground truth; Notes are your own thinking. Keeping them separate protects
the integrity of the corpus other features depend on.

### `n` — type a fact by hand

In the Facts tree, **`n`** opens a two-step inline entry (title, `Enter`, then the body — `Ctrl+S` saves,
`Esc` discards; an empty body is refused, as in the confirmation overlay). The research mode
is the single home for all fact entry — whether the source is the model, a `/fact` extraction, or your
own knowledge.

---

## 6. Checking before — and after — you commit

- **`/diff`** — embed the last response and show the **most similar facts already in your corpus**, with
  similarity scores, so you spot a near-duplicate *before* adding one.
- **`/verify`** — pull the specific, checkable claims out of the last response (years, quoted titles,
  quantities, named entities) and have the model self-assess each as **HIGH / MEDIUM / ⚠ LOW**
  confidence. Guidance for what to investigate before you `/fact` it.
- **`/factcheck`** — a post-hoc audit of the **whole Facts corpus** (multiple LLM calls): every fact is
  judged for real-world accuracy (`ACCURATE` / `DUBIOUS` / `INACCURATE`), then the corpus is checked for
  facts that **contradict each other**. The accuracy pass and the consistency pass both **stream live**
  (dim tokens) so you see progress, and the consistency pass is **chunked by Facts chapter** (plus a
  cross-branch pass) instead of one unbounded call — it scales to a large corpus. The report lands in the
  chat in two sections — factual accuracy and mutual consistency — with a `✓N ?N ✗N` tally. Read-only.

### Verdict flags in the Facts tree + `/whatswrong` (1.5.3)

After a `/factcheck`, each fact in the **Facts tree** carries a verdict glyph so problems are visible at a
glance:

- **✓** (green) — accurate · **?** (yellow) — questionable (`DUBIOUS`) · **✗** (red) — inaccurate.

Navigate to a flagged fact (the marks persist in `.inkhaven/fact-verdicts.json` until the next audit),
then run **`/whatswrong`** — it streams an AI explanation of *what* is inaccurate or questionable and what
the correct information is, seeded with the recorded verdict reason and written in the project language.
`/whatswrong` targets the **selected fact** by default, or an explicit `/whatswrong facts/path`. This is
the loop: `/factcheck` flags → the tree shows where → `/whatswrong` explains → you fix it by hand.

### Undisputed (authorial) facts + `/undisputed` (1.5.6)

Some Facts are your **creative invention** — an invented god, a fictional aqueduct's capacity, a rule of
your magic system. They are *not* claims about the real world, so real-world fact-checking is meaningless
(and they'd fail it anyway). Mark such a fact **undisputed** by selecting it in the Facts tree and pressing
**`u`** (toggle) — it gains a magenta **`※`** glyph. (You can also add the tag `fact:undisputed` from the
editor's tag picker.)

- An undisputed fact is **excluded from `/factcheck`** — but the report notes how many were skipped
  (`※ N undisputed fact(s) excluded (authorial)`).
- **`/undisputed`** runs a *separate*, read-only pass over **only** the undisputed facts, with a different
  question: not "is this real?" but "does it make **internal common sense**?" Each is judged
  `PLAUSIBLE / ODD / INCOHERENT` **within its own fictional frame** — self-consistent, free of obvious
  contradiction — in your project language. It **never rewrites** anything; it just reports (with a
  `✓N ?N ✗N` tally). After the pass, the tree **colours each `※` glyph** by its verdict (green plausible ·
  yellow odd · red incoherent). Undisputed facts live *outside* the trust ladder — they're authorial axioms.

### Cost (1.5.3)

The status bar's session cost is now priced from a **per-model table** (`cost.pricing`, USD per million
tokens, input and output separately) against the provider's **real reported token usage** when available
— shown as `$0.012` (exact) or `~$0.012` (the char-length estimate, when a provider reports no usage).
It still only *informs*; `research.session_budget_warn` never blocks.

### Tab-completion (1.5.3)

In the query prompt, **Tab** completes a Facts slug path after `/goto ` or after a `→` insertion arrow
(e.g. `/fact "…" → facts/ro⇥`): one match completes and descends, several splice the common prefix and
list the options in the status bar. Elsewhere, Tab still cycles panes.

---

## 6½. Importing documents (1.5.1)

Ground the assistant on **your own sources**, not just the model's knowledge. **`/import <path>`**
(or `inkhaven research --import <path>`) ingests a **Markdown / text / PDF** file: it chunks the text and
embeds the chunks into the shared vector store as *research sources*. From then on, those chunks are
retrieved alongside your Facts and prepended (cited as `[source: name]`) to ground answers — and a
`/fact` taken from a source-grounded answer records provenance **`document`** with the source name.

- **`/import`** (bare) lists your imported sources; **`/forget <name>`** removes one.
- **`/import <folder>`** imports a **whole directory** (recursively): every `.md` / `.txt` / `.pdf`
  inside becomes a research source — point it at an Obsidian-style vault or a folder of notes and the
  status line reports how many files and chunks landed. Re-importing replaces a same-named source.
- PDFs are text-extracted on import; scanned/image-only PDFs yield little text (no OCR).
- Imported chunks are retrieved whenever RAG is on (any mode except *Full only*).
- **`/import <file.bib>`** / **`<file.json>`** (and `inkhaven research --import`) imports a **BibTeX** or
  **CSL-JSON** file: each entry becomes a **SOURCES-1 citation** under a *Research* chapter of your Sources
  book (deduped by cite key) — your existing bibliography (or a Zotero export), brought straight into the
  corpus (R3-D).
- **`inkhaven research --sync <folder>`** registers a folder for **re-import-on-change**: it imports the
  folder now, and every subsequent `inkhaven research` launch re-imports it **if its files changed**
  (mtime-gated) — so a working vault stays in sync without a manual `/import` each time. Since 3.23 the
  launch-time re-import honours the project trust boundary: the manifest travels with the project, so in a
  project without `.inkhaven/trust` only folders *inside the project tree* are re-imported automatically;
  a registered folder elsewhere on the machine is skipped, logged, and named in the status line until you
  `--sync` it again or `inkhaven trust --grant`.

This is the first step of *grounded research*: your corpus can now stand on real documents, with every
derived fact citing where it came from.

## 6¾. Web search & fetch (1.5.2)

Bring **live web sources** in — with the safety posture you choose. Configure a provider in
`research.web` (Tavily with an API key, or your own SearXNG instance), then:

- **`/web <query>`** (default) searches + fetches and **grounds an LLM answer** on the results, cited by
  URL. A **`/fact`** taken from that web-grounded answer is **fact-checked before it commits**: a
  single-fact accuracy check runs in the confirmation overlay — `ACCURATE` inserts, `DUBIOUS` /
  `INACCURATE` shows the verdict and asks you to confirm again (`Ctrl+S`). Provenance is recorded as
  `web` with the source URL(s) and the verdict.
- **`/web --ingest <query>`** instead embeds the fetched pages directly as cited research sources (like
  `/import`, but from the web) — no LLM in the loop.

Set the default with `research.web.pipeline` (`chat` or `ingest`); `--chat` / `--ingest` override it per
call. Web search needs network and a provider; without one, `/web` simply reports it's unavailable.

Two 3.23 notes. The Tavily key should come from the environment — `TAVILY_API_KEY`, or the variable named
by `research.web.api_key_env` — rather than `research.web.api_key`, which is copied into every backup zip
and every clone of the project (a key in the config still works, with a warning in the log). And the
pages a SearXNG search returns are fetched only when their address is public: a result pointing at
`localhost`, a private or link-local address (`10.…`, `192.168.…`, `169.254.169.254`), or a name that
resolves to one is skipped, and a redirect towards such an address is refused.

### Public-domain books — `/gutenberg` (1.5.8)

**`/gutenberg <query>`** (alias `/pg`) searches **Project Gutenberg** (the ~75,000 free public-domain
books, via the keyless Gutendex catalogue), fetches the best-matching book's plain text, strips the PG
header/footer, and **ingests it as a research source** — exactly like `/import`, but from the library.
From then on, the book's relevant **passages are retrieved and cited** `[source: <Title> (PG#<id>)]`
whenever you ask about it, and they ground `/synthesize` and `/fact`. It searches *metadata*
(title/author/subject); the *snippet* search happens in your corpus RAG after ingest. Keyless; uses the
project language; `research.gutenberg.max_chars` bounds how much of a long book is embedded.

- **Pick a specific edition.** The reply lists the runner-up matches with their PG ids; re-run
  **`/gutenberg <PG#>`** (a bare number) to ingest that exact book instead of the top hit.
- **Just one chapter.** **`/gutenberg --chapter N <query>`** (or `--ch N`) ingests only chapter *N* — handy
  when you want a single relevant chapter of a long novel, not the whole thing. Since 3.23 `max_chars`
  caps the *selected* chapter (or the whole book when none is asked for), so chapter 40 of a long novel
  is reachable; the chapter detector no longer mistakes short lines such as `I did.` for a heading, and
  the UTF-8 plain-text edition is preferred when several exist. An 8-bit edition (Latin-1, KOI8-R —
  older PG files, declared in the download's charset or the file's own `Character set encoding:` line)
  is decoded as such, so its accents survive instead of turning into `�`.
- **Honest failures.** A download that answers with an HTTP error or an HTML page (a lending-library item
  on archive.org, a missing PG file) is refused with the status — `HTTP 403 (try another match)`,
  `returned an HTML page instead of plain text` — instead of being ingested as the book (3.23). `/archive`
  escapes Lucene specials, so `Faust: Part One` searches as a phrase, and sends the project language as
  the three-letter code the archive's `language` facet is indexed on (`eng`, `rus`, `fre`, `ger`, `spa`) —
  the two-letter code matched almost nothing. Imported `.txt`/`.md` files with Windows line endings chunk
  by paragraph, as LF files always did.
- **Auto-cited.** Each ingested book is filed as a citation (`@austenpg1342`, note *Project Gutenberg
  #<id>*), so it appears in **`/bibliography`** automatically. Toggle with `research.gutenberg.auto_cite`.
- **Headless.** **`inkhaven research --gutenberg "<query|PG#>"`** ingests a book from the shell (accepts a
  leading `--chapter N`), for scripting a corpus without opening the TUI.

## 6.8. Structured facts — `/wikidata` (1.5.5)

Where `/web` brings in *prose*, **`/wikidata <query>`** brings in **structured triples** — the top of the
trust ladder. It looks up the best-matching Wikidata entity and shows its **statements** (property →
value), each citable by the entity's **Q-ID**:

```
/wikidata Albert Einstein
  Albert Einstein (Q937) — German-born theoretical physicist (1879–1955)
  • occupation: theoretical physicist
  • date of birth: 1879-03-14
  • field of work: physics
  …
  Source: Wikidata Q937 · https://www.wikidata.org/wiki/Q937
```

- **Keyless** (no API key, no config needed — on by default; tune `research.wikidata`), and it uses your
  **project language** for labels and descriptions, falling back to English when a label is missing in
  it (3.23). Statements are read by rank — *preferred* first, *deprecated* never — and dates honour
  their precision: `1879-03-14`, `1870s`, `19th century`, `8th century BCE`.
- A **`/fact`** taken from a `/wikidata` result records provenance **`wikidata`** with the Q-ID, and
  **skips the fact-check gate** — a Q-ID-backed triple is already a verifiable fact, not a model's guess.
- **Wikipedia is deliberately excluded.** Its narrative carries well-documented editorial bias
  (politics / economics / history); Wikidata's per-statement triples don't. We ground on the facts, not
  the story. (External-identifier properties like catalog IDs are filtered out to keep the view factual.)

## 6.82. Real places — `/geonames` (1.5.9)

**`/geonames <query>`** (alias `/geo`) looks a real-world place up in the **GeoNames** gazetteer and
returns a compact card — region, country, feature type (e.g. *capital of a political entity*),
coordinates, population — cited by GeoNames id:

```
/geonames Rome
  Roma — Latium, Italy
  Type: capital of a political entity
  Coordinates: 41.89193, 12.51133
  Population: 2318895
  Source: GeoNames #3169070 · https://www.geonames.org/3169070
```

Like `/wikidata`, it's a **structured** source (glyph `⊕`): a `/fact` from it records provenance
**`geonames`** with the id and **skips the fact-check gate**. Ideal for grounding fiction in real
geography. GeoNames needs a **free username** (register at geonames.org, one-time) — set
`research.geonames.username`; until then `/geonames` reports it's unavailable. Uses your project language
for localized names.

## 6.85. Scholarly sources — `/openalex` & `/arxiv` (1.5.5)

Bring in **peer-reviewed and preprint literature**, cited by **DOI / arXiv-ID** — the scholarly tier of
the trust ladder. Both are **keyless**:

- **`/openalex <query>`** — the top matching work from [OpenAlex](https://openalex.org) (title, authors,
  year, abstract, DOI). Set `research.scholarly.mailto` to your email to join OpenAlex's *polite pool*
  (recommended — avoids the anonymous rate limit).
- **`/arxiv <query>`** — the top matching [arXiv](https://arxiv.org) preprint (title, authors, year,
  abstract, arXiv-ID).

```
/arxiv attention is all you need
  Attention Is All You Need
  Ashish Vaswani, Noam Shazeer, … · 2017
  arxiv:1706.03762v5
  <abstract…>
  Source: arxiv · http://arxiv.org/abs/1706.03762v5
```

**Auto-citation.** A **`/fact`** taken from an `/openalex` or `/arxiv` result records provenance
**`openalex`** / **`arxiv`** (with the DOI/ID) **and auto-creates a SOURCES-1 `BibEntry`** under a
**Research** chapter in your Sources book — the verified fact and a real bibliography entry land together
(deduped by cite key). The metadata is authoritative, so the fact-check gate is skipped; you still review
the extracted claim in the confirmation overlay as always. Disable with `research.scholarly.auto_cite`.

### Reading the paper — `/fulltext` (3.25)

`/openalex` and `/arxiv` bring a paper's *metadata* — the abstract is all the corpus sees. **`/fulltext`**
reads the paper itself, when a legal open-access copy exists:

```
/fulltext 10.1371/journal.pone.0000000      a DOI (also doi:… or https://doi.org/…)
/fulltext W2741809807                       an OpenAlex work id
/fulltext 1706.03762                        an arXiv id (also arxiv:… or the abs/pdf URL)
/fulltext attention is all you need         a title — OpenAlex's top match
/fulltext                                   bare: the last /openalex or /arxiv paper shown
```

- **Open access only.** The copy is arXiv's PDF, OpenAlex's `best_oa_location` PDF, or — when the only
  open version is a web page — that page read as text (sections, no page numbers). A work with **no**
  open-access copy is reported with its landing page and **nothing is fetched**: there is no proxy, no
  paywall workaround, and no setting to add one. If you hold a copy, `/import` the file.
- **Fetched safely.** Every request and redirect (at most 5) must reach a public address; a download
  larger than the import cap (100 MiB) is refused, and a "PDF" that is really a publisher's HTML page is
  rejected by its missing `%PDF` header.
- **Cached.** The file lands in `.inkhaven/fulltext/` under the paper's identifier
  (`doi-10-1371-….pdf`, `arxiv-1706-03762.pdf`); a re-run reads the cache instead of downloading again.
  Delete the file to fetch it fresh.
- **Ingested like `/import`.** The text is chunked and embedded as a research source named
  *Title (doi:…)*, `origin: fulltext`, carrying the DOI / OpenAlex id / arXiv id, licence and version.
  A re-run replaces the earlier chunks of the same paper. Questions are then grounded on the paper's
  passages and cited `[source: Title (doi:…)]`.
- **Auto-cited.** With `research.scholarly.auto_cite` (on by default) the paper is added to the Sources
  book's Research chapter (deduped by cite key), so `/bibliography` and the export see it.

**The fact remembers the page (3.25).** A PDF is chunked **page by page and by section**: headings such
as `3.2 Training Data`, `Methods` or `IV. RESULTS` start a new chunk, the **reference list is left out**
(it only confuses retrieval), and an appendix after it is kept. Pages are the **printed** numbers when the
PDF carries running page numbers (an article that starts at p. 436 cites p. 437, not p. 2), else the
PDF's own page order. The passages an answer is grounded on are headed `[source: Title (doi:…) · p. 12 ·
§ 3.2]`, so the model can say where.

When **every** passage behind an answer came from **one** paper's full text, a `/fact` taken from it
records `origin: fulltext`, the paper's `doi:` (or `arxiv:`) and the **pages** those passages span —
`p. 12`, `pp. 12–13`, or `pp. 3–4, 12` — plus their section when they share one. The confirm overlay
shows it (*will record: fulltext · doi:… · p. 12 · § 3.2*), the fact card reads *full text · doi:… · p. 12
· § 3.2*, and the export cites **`@key[p. 12]`** in footnotes, endnotes and `keys` mode (a fact with a
section but no page — an HTML version — cites `@key[§ 3.2]`). An answer grounded on several papers, or on
a paper plus another import, keeps the old `document` provenance: no page is guessed. Full-text facts go
through the fact-check gate like other document facts; the gate's verdict no longer hides the DOI from the
Sources lookup. Papers read with 3.25's first `/fulltext` are re-chunked by page the next time you run
`/fulltext` on them (from the cache — no download).

Headless: **`inkhaven research --fulltext <doi | W-id | arXiv id | title> [--json]`** does the same and
exits — 0 when the paper was read *or* has no open-access copy (the JSON's `open_access` / `fetched`
say which), non-zero on an error. A `--snowball` report marks each work that has an open-access copy
(*· open access*), so you can pick what to read whole.

**Reading the neighbourhood (3.25).** `inkhaven research --snowball <seed> --fulltext [--max N]` reads
the open-access neighbours as well — at most *N* (default 5), references first, then citers, each work
once — through the same fetch, cache and page-aware ingest as `--fulltext`. The report marks every
row it touched: *· **read** (14 chunks, pp. 3–17)*, *· not read: <why>* (a host that serves a page
instead of the PDF, a scanned PDF with no text layer) or *· not read (past --max)*, and sums it up
(*read 3 of 5 open-access neighbour(s) (1 failed, 1 past --max)*). A failure never stops the pass.
A work already ingested (by an earlier run or `--fulltext`) is marked *already a source* and does not
count against `--max`, so running the same snowball again reads the next ones.
Closed works are never fetched. Here `--fulltext` takes no value — the seed names the papers;
`--fulltext <paper>` on its own still reads one paper.

### From paper to facts — `/claims` (3.25)

**`/claims [paper] [--section S] [--max N] [--dry-run]`** reads a paper you have already brought in with
`/fulltext` or `/import zotero` and proposes its **checkable claims** as facts. Name the paper by its
source name (any unique part of it, e.g. `/claims attention`) or by its DOI or arXiv id. On its own,
`/claims` takes the paper the last answer was grounded on, or else the last `/fulltext`.

- **One provider call per section.** Sub-sections are read together with their section (`3`, `3.1` and
  `3.2` are one call), and a long section is read in parts. The plan is printed first: the sections,
  their pages and the number of calls. `--max` caps the calls (default 8), and `--section 3.2` or
  `--section Methods` reads just one section. `--dry-run` prints the plan and stops.
- **Each claim carries its page.** The model is shown the page markers and must give a page for each
  claim; a page that lies outside the section falls back to the section's pages. Claims are written in
  the project language, as standalone sentences.
- **They land as untrusted facts.** Each claim goes into the Facts book under a chapter named for the
  paper, recording the paper (`doi:…`), the page, the section and `thread: claims` — so the export cites
  `@key[p. 4]`. **`/review`** steps through them alongside the agentic facts: keep, delete or mark
  undisputed.
- **Nothing is added twice.** A claim the Facts book already holds is skipped and counted, so a re-run
  of the same paper only adds what is new. "Already holds" means the `/fact` near-duplicate score **and
  the same figures**: *28.4 BLEU on English–German* and *41.8 BLEU on English–French* read alike to the
  embedding but are two facts. The model may word a claim differently on a re-run, so a reworded claim
  can come in again — `/review` is where you catch it.
- **The session budget stops the run**, as for `/upgrade all`; a provider failure stops it too, and the
  report lists what was read.

Headless: **`inkhaven research --claims <paper> [--section S] [--max N] [--dry-run] [--json]`** — exits 2
when a provider failure stopped the run.

**Claims meet the citation (3.27).** In the editor, the fact card (`Ctrl+V =`, or `Enter` on a research
row) now lists, under each cited fact, the other claims `/claims` read from the same paper — *p. 4 ·
§ 3 · The model reaches 28.4 BLEU…* — so you can see whether your sentence says what the paper says. A
paper the paragraph cites only by a typed `@key` (no fact link) gets a card entry of its own when its
claims were read: `Enter` opens the first claim; there is nothing to re-cite or uncite.

### Your own library — `/import zotero` (3.25)

**`/import zotero [path]`** reads your **Zotero** library directly — no export step. The path is your
`zotero.sqlite` or the Zotero data directory holding it; bare, it is `~/Zotero/zotero.sqlite`. The
database is opened **read-only and immutable**, so Zotero can stay open while you import, and nothing is
ever written back to it.

- **Items → Sources.** Every regular item (notes, annotations and the trash are skipped) becomes an entry in
  the Sources book's Research chapter: type, title, authors and editors, year, journal or book title,
  volume, issue, pages, publisher, DOI, URL, ISBN, abstract. The cite key is Zotero's own *Citation Key*
  (or a Better BibTeX `Citation Key:` line in *Extra*), else `surname` + `year`. An item already in Sources
  **by DOI**, or by the same cite key, is not added twice; a generated key that collides with a different
  work takes a suffix (`smith2020b`).
- **PDFs → the corpus, by page.** Each item's PDF attachments — stored files (`storage/<key>/…`) and linked
  files with an absolute path — are read **from disk** and chunked by page and section like `/fulltext`,
  with `origin: library`. A paywalled paper you own is read from your copy; nothing is downloaded. A
  `/fact` taken from an answer grounded on one of them alone records *library copy · doi:… · p. 12*, and
  the export cites `@key[p. 12]` as for full text. An item without a DOI that matched an entry already in
  Sources (say, a preprint `/fulltext` read from arXiv) borrows that entry's identifier, so the fact cites
  the existing key; an item new to Sources is recorded as `zotero:<item key>`, which the export resolves
  through the entry's `note`.
- **Missing files are reported, not fatal** — a linked file that moved, or an `attachments:` path that
  only Zotero's base-directory setting resolves.
- **Re-runs are cheap.** A re-run adds only new items and re-reads only the PDFs whose file changed
  (by modification time) or whose identifier changed (a DOI you added in Zotero) — the same source is
  re-tagged, never duplicated.
- **`--collection NAME`** imports one collection and its sub-collections (the name may contain spaces);
  **`--dry-run`** reports what would be added and read, and writes nothing.

Headless: **`inkhaven research --zotero [path] [--collection NAME] [--dry-run] [--json]`**.

- **`--update` — Zotero's corrections reach Sources (3.27).** A re-run never touched an entry it had
  already matched, so a title fixed or pages added in Zotero stayed stale. `--update` (or
  `/import zotero --update`) refreshes a matched entry's metadata from the item — type, authors,
  title, year, journal, volume, issue, pages, publisher, book title, editors, edition, URL, DOI,
  ISBN, abstract — and prints a field diff per entry (`title: “A study” → “A study, revised”`). A
  field Zotero leaves empty is kept as the entry has it; the cite key, the `note` (the entry's
  identity) and Inkhaven's own fields (`status`, `scheme`, …) are never touched, and the fields are
  rewritten in place, so your comments in the entry stay. The item's `dateModified` is recorded in
  the entry (`zotero_modified`), so an item unchanged since is skipped next time. Still one-way:
  Zotero is only read. `--dry-run` shows the diffs and writes nothing.

## 6.9. Triangulation — `/triangulate` (1.5.5)

Once you have **several independent sources**, a claim can be checked against *all* of them — a far
stronger test than the model grading its own output. **`/triangulate <claim>`** (bare → the last
response) queries the **structured sources concurrently** — Wikidata, OpenAlex, arXiv — gathers what each
says, then has the model judge **each source** against the claim:

```
/triangulate the aqueduct carried 1 million cubic metres per day
  Wikidata: SILENT — no capacity statement for this entity
  OpenAlex: SUPPORTS — the cited work gives a comparable daily figure
  arXiv:    SILENT — the preprint is about flow modelling, not capacity
  Agreement: 1/3 support
```

Crucially, the model judges **independent external evidence**, not its own answer — so the verdict means
something. Use it before you `/fact` a shaky claim: if the sources don't corroborate, investigate first.
(Triangulation needs at least Wikidata or the scholarly sources enabled.)

**As the `/fact` gate.** Set **`research.triangulate_gate: true`** and triangulation runs *automatically*
before a `model` / `web` / `document` fact commits — cross-source agreement **replaces** the single-source
self-check. On the confirmation, `SUPPORTS` with no `CONTRADICTS` inserts; a contradicted or uncorroborated
verdict shows the agreement and asks you to `Ctrl+S` again to insert anyway (like the dedup guard —
informs, never blocks). Deterministic / structured facts (`computed`, `wikidata`, `geonames`, `openalex`,
`arxiv`) are already authoritative and skip the gate. It's **off by default** (network-heavy).

**Adversarial refutation gate (1.5.9).** Set **`research.refute_gate: true`** and a plain `model` /
`document` fact that *isn't* otherwise gated gets one **skeptic pass** before it commits: the model is
asked to actively **refute** the claim (find errors, anachronisms, contradictions) — the mirror image of
triangulation's corroboration. A `SOUND` verdict inserts; a `REFUTED` verdict shows the reason and asks
you to `Ctrl+S` again. **Advisory — you always override**; it never blocks or edits your fact. It's the
cheap, offline-capable trust check for the speculative tier (no structured source required). Off by
default.

## 6⅞. Deterministic calculation — `/calc` (1.5.2)

Not every fact comes from a model or the web — some you just **compute**. **`/calc <expr>`** evaluates a
deterministic expression in the in-tree Bund VM, with a prelude of **physical constants** and
**unit-conversion words**. The computation *is* its own proof: a `/fact` taken from a `/calc` result
records provenance **`computed`** and **skips the fact-check gate** entirely — nothing can be fabricated.

```
/calc 100 mi2km        → = 160.9344
/calc 4.2 ly2km        → = 3.97e13
/calc 20 c2f           → = 68
/calc calc.pi          → = 3.14159265358979
```

- **Conversions** (pop a number, push the result): `mi2km` `km2mi` `m2ft` `ft2m` `m2mi` `mi2m`
  `c2f` `f2c` `c2k` `k2c` `kg2lb` `lb2kg` `kmh2mph` `mph2kmh` `au2km` `km2au` `ly2km` `km2ly`
  `ly2au` `au2ly` `pc2ly` `ly2pc` `deg2rad` `rad2deg`.
- **Constants** (push a value, SI base units): `calc.pi` `calc.tau` `calc.e` `calc.c` (speed of light)
  `calc.grav` (G) `calc.gee` (g₀) `calc.au` `calc.ly` `calc.pc` `calc.year` `calc.day` `calc.hour`
  `calc.minute`.
- Because it's Bund, the full stack language is available too: `/calc 3 4 + 5 *` → `= 35`. Each word
  also has a `calc.`-prefixed form if a short alias collides with a builtin.

### Scientific & astronomy words (1.5.4)

`/calc` also carries a **scientific substrate** (`sqrt cbrt pow exp ln log10 log2 sin cos tan asin acos
atan atan2 hypot abs floor ceil round`) and **astronomy/planetology formulas** in convenient units:

| Word | Stack | Meaning |
|---|---|---|
| `kepler_period` | `( a M -- T )` | orbital period; a [AU], M [M☉] → T [yr] (`√(a³/M)`) |
| `surface_gravity` | `( M R -- g )` | M [M⊕], R [R⊕] → g [m/s²] |
| `escape_velocity` | `( M R -- v )` | M [M⊕], R [R⊕] → v [m/s] |
| `insolation` | `( L d -- S )` | L [L☉], d [AU] → flux [W/m²] (inverse-square) |
| `synodic_period` | `( T1 T2 -- Tsyn )` | `1/Tsyn = |1/T1 − 1/T2|` |
| `angular_size` `hill_sphere` `roche_limit` `tidal_accel` | … | (see the [RFC](../PROPOSALS/RESRCH-4_RFC.md) formula table) |

```
/calc 4 1 kepler_period      → = 8         (a=4 AU, M=1 M☉ → 8 years)
/calc 1 1 surface_gravity    → = 9.80665   (Earth)
```

**Climate, geography & economy (1.5.6).** `lapse_rate` (altitude→ΔT), `dewpoint`, `insolation_at_lat`,
`heat_index`; **`haversine`** (two lat/lon → great-circle km), `bearing`, `destination_point` (pushes
`lat2 lon2`), `slope`; and finance/population: `compound`, `cagr`, `inflation_adjust`, `annuity`,
`malthus` (exponential) / `logistic` (carrying-capacity). Plus math `trunc sign factorial gcd lcm`.

```
/calc 51.5 -0.13 40.71 -74.0 haversine   → = 5570.2   (London → New York, km)
/calc 1000 0.05 1 10 compound            → = 1628.89  (1000 at 5%/yr for 10 yr)
/calc 5000 100000 0.03 50 logistic       → projected population toward K=100000
```

### Grounding `/calc` in your World book (1.5.4)

`/calc` can read **this project's own World-book facts** (the materialized WORLD-4 simulation), so a
calculation is grounded in *your* world, not generic constants:

```
/calc "Astronomy/year_length_planet_days" world.get   → world: Astronomy/year_length_planet_days = 412.3
                                                         = 412.3
/calc world.year                                       → the same, via a convenience word
```

- **`world.get <path>`** — the value at a `Chapter/field[/index|key…]` path in the World book (e.g.
  `"Climate/zones/0/annual_mean_c"`); pushes a number, or `NODATA` when the path doesn't resolve (it
  never invents a value). **`world.has <path>`** tests a path; **`world.dict <Chapter>`** pushes a whole
  layer as a dict.
- **Convenience words** for the common astronomy figures: `world.year`, `world.declared_year`,
  `world.tilt`, `world.star_mass`, `world.orbit_days`, `world.divergence`.
- Every World read is **echoed** in the result (`world: <path> = <value>`), and a `/fact` taken from a
  World-grounded `/calc` records provenance **`computed · world:<path>`** — the deterministic, *self-citing*
  tier. It reads the **materialized** book, or (if you haven't run `realworld compile --materialize` yet)
  **recomputes** the layer from `world.hjson` on the fly — same numbers either way.
- **List reducers:** `[ 1 2 3 4 ] sum` → `10`; also `mean`, `min`, `max` over a Bund list literal.

### Browsing the world — `/world` (1.5.6)

**`/world`** lists your World simulation's layers (Astronomy · Geology · Climate · Hydrology ·
Demographics); **`/world <layer>`** shows that layer's facts (the materialized JSON, or recomputed from
`world.hjson`). A `/fact` from a `/world` result records provenance **`simulation`** and **skips the
gate** — it's your own deterministic, internally-consistent world, not an outside claim.

## 6.95. Producing output — `/synthesize` & `/bibliography` (1.5.8)

The corpus is finally a source you can *compose from*, not just add to.

- **`/synthesize <topic>`** retrieves the facts related to a topic and streams a **grounded synthesis**
  that uses *only* your verified facts, **cites each by its breadcrumb**, and flags where the corpus is
  thin — a mini overview built from your own knowledge base, in your project language. It never invents
  facts; `y` copies it, or `/fact` a distilled point. (RESRCH-5 / R5-A.)
- **`/outline <topic>`** produces a **structured, fact-citing outline** — nested points, each citing its
  supporting fact by `[breadcrumb]`, with anything the corpus doesn't cover marked `(needs research)`.
  The research → writing bridge: copy it into the manuscript. (R5-B.)
- **`/gaps <topic>`** lists the **open questions** the corpus *doesn't* answer — concrete things to go
  find — which you can drop into a file to seed **`--batch`**, closing the loop research → gaps → batch →
  facts. (R5-C.)
- **`/bibliography`** emits the **Sources book's Research chapter** — every citation auto-filed by
  `/openalex`/`/arxiv` and `/import <.bib>` — as **BibTeX** (`y` to copy). Headless:
  **`inkhaven research --bibliography [--output refs.bib]`** writes it to a file. The citations you accrued
  become a real manuscript bibliography. (R5-D.)

## 6.97. Keeping the corpus healthy — `/upgrade` & `/stale` (1.5.8)

A knowledge base decays; these tend it.

- **`/upgrade [facts/path]`** (bare → the selected fact) tries to **re-ground a `model`-origin fact on a
  structured source** — it gathers evidence from Wikidata / OpenAlex / arXiv about the claim and asks the
  model whether any source **corroborates** it. If one does (and none contradicts), the fact's
  **provenance tier is raised** to that source (its tree tier glyph updates) — a speculative claim becomes
  a cited one. **The fact text is never changed**; only the provenance. Already-structured facts are
  skipped. (RESRCH-5 / R5-E.) Since 3.24 a source that **contradicts** the claim is reported as such
  (the fact stays `model` and gets a `research_upgrade` Output row — Enter jumps to the fact) instead of
  reading as a plain "not corroborated".
- **`/upgrade all [facts/path] [--max N] [--dry-run]` (3.24).** The same re-grounding over **every
  `model` fact** under the Facts book (or a chapter / fact path), in tree order, at most `--max` per run
  (default 25). The plan prints first — the facts, the judge-call count, the sources enabled — and
  `--dry-run` stops there; otherwise each fact's line is appended as it is judged and the turn ends as a
  table: *upgraded / no corroboration / contradicted / skipped*. In the research TUI the run also
  stops early when the session cost passes `research.session_budget_warn` (the note that is only
  informative elsewhere is a hard stop here, since nobody is watching a bulk run); facts not reached
  count as skipped, and the report says to run again. A provider failure stops the run too — the
  next call would fail the same way. Gathering is keyless network; the one provider call per fact is
  the judge. From the shell: `inkhaven research --upgrade [all|facts/path] [--max N] [--dry-run]
  [--json]` prints the same table (bounded by `--max` only — the shell keeps no session cost) and
  exits **1** when a fact was contradicted and **2** when a provider failure stopped the run, so an
  overnight re-grounding can run from cron without an outage reading as a clean pass. A malformed
  `/upgrade all …` (a bad `--max`, an unknown flag) shows the usage line; it is never sent to the
  provider as a question.
- **`/stale [days]`** lists your **`model` / `web`** facts older than *N* days (default 90) — the ones
  whose grounding may have drifted — so you can re-verify or `/upgrade` them. Read-only. (R5-F.) Since
  3.23 the same reply has a second half — the manuscript paragraphs whose citations predate the text
  they support (§9¾), and since 3.24 it ends by pointing at `/drift`, which judges those flags
  instead of just listing them. From the shell: `inkhaven research --stale [days]`.
- **`/deadsources`** (alias `/deadlinks`) sweeps every URL a **`web`** fact recorded and every file a
  **`document`** fact was imported from, and reports the ones that no longer resolve — `HTTP 404`,
  `HTTP 410`, `unreachable`, `file missing`. It is deliberately conservative: a bot-block (403/429), a
  5xx, or a timeout is *not* a dead source, so the sweep never cries wolf. Since 3.23 a URL naming a
  non-public address (loopback, private, link-local, `.local` / `.internal` names, or a name resolving to
  one) is not probed at all — and not reported dead: the sweep must not scan your own network. Read-only;
  it never deletes a fact — re-source it or `/upgrade` it. (R5-F.) From the shell:
  `inkhaven research --deadsources` prints the same report (`--json` for scripts) and, like
  `inkhaven docs links`, exits non-zero when anything is dead, so it fits a CI step. A corpus with no
  external sources is a clean pass.
- **`inkhaven research --check` — the health gate (3.24).** One headless run, no provider call, no
  network unless `--probe`: it counts **unsupported paragraphs** (claims, no citation), **stale
  links** (citations whose paragraph changed), **aging facts** (`model` / `web` facts older than
  `--aging-days`, default 180), **dead sources** (from the last `--deadsources` or `--check --probe`
  sweep's cache, `.inkhaven/deadsources-cache.json`; `--probe` sweeps now), **open contradictions**
  (`contradicts` / `in_tension` edges), and **anachronism hits** (curated terms and the Wikidata
  cache, never a lookup). Since 3.25 a seventh, informational line counts the **doi facts without a
  page** — facts whose source is a `doi:` but which record no page (a section-only locus is still no
  page), out of every fact citing a DOI: how much of the corpus a `/fulltext` read could still pin to
  a page. It has no threshold and never fails the gate (`doi_facts_without_page` / `doi_facts` in
  `--json`). Seven lines and a verdict, or `--json`; exit **1** when any
  `--max-unsupported`, `--max-stale`, `--max-dead`, `--max-contradictions` is exceeded — unset
  never fails, so a bare `--check` is a report. `inkhaven doctor` names it. A pre-push hook:

  ```sh
  #!/bin/sh
  # .git/hooks/pre-push — refuse to push a manuscript that cites less than it claims
  inkhaven research --check --max-unsupported 0 --max-stale 0 --max-contradictions 0 || exit 1
  ```

  Add `--probe --max-dead 0` when the network is at hand, or run `inkhaven research --deadsources`
  from time to time so the cache the gate reads is fresh.

  Since 3.27 an eighth line counts the **retracted sources** — as `sources health` last found them
  (its cache and the entries' `status`; the gate never looks anything up) — with
  **`--max-retracted N`**. And the gate is **remembered**: each run writes
  `.inkhaven/research-check.json`, and the editor's status bar shows a chip with its non-zero counts
  (`research 3 unsupported · 1 stale · 1 retracted`, red with `✗` when a threshold failed, `research
  ✓` when clean, `· 6d ago` once it is a day old) until the next run.
- **Source health — `/sources health` (3.27).** Looks every Sources entry with a DOI up on
  **OpenAlex** — the host Inkhaven already asks — and reads its retraction flag (`is_retracted`).
  The answers are cached in `.inkhaven/source-health.json` for 30 days; `--refresh` asks again. A
  status that changed is written into the entry, in place (`status: "retracted"`, `checked_at:
  "2026-12-26"`); an unchanged one leaves the entry alone. Exporters ignore both fields;
  `inkhaven sources check` lists every entry whose status is not `ok`, with how often it is cited.
  OpenAlex reports retractions, not errata, so a lookup sets `retracted` or `ok` only; `status:
  "erratum"` is yours to set by hand, and a lookup never overwrites it with `ok`. Every paragraph
  that cites a retracted work — by a typed `@key`, or through a cited fact whose source is the work
  — gets a **`source_retracted`** Output row (a contradiction, so it marks the line in red in the
  gutter); `Enter` opens the fact card. From the shell: **`inkhaven sources health [--refresh |
  --offline] [--json]`**, exit 1 when a cited source is retracted; `--offline` reports what the
  cache and the entries already say.
- **Insert-time contradiction warning.** When a `/fact` about to be confirmed is a near-duplicate of a
  fact you already hold *and* flips its polarity or changes its number (*X is Y* vs *X is not Y*,
  *40 km* vs *60 km*), the overlay says `⚠ contradicts <path>` instead of `similar to`; `Ctrl+S` again
  inserts anyway. Deterministic, no provider call. (R5-F.)

## 7. Deeper research

- **`/chain q1 → q2 → q3`** — a sequential pipeline: each step's answer becomes context for the next.
  Good for "what were the challenges → what solutions emerged → which are archaeologically verified".
- **`/goto facts/path/slug`** — jump the Facts tree to a node (and focus it). Handy before a `/fact`
  when you know exactly where it should land.
- **`/rag [facts+full|facts|full]`**, **`/clear`** (empty the chat), **`/save [name]`** (rename the
  thread) round out the namespace.

---

## 8. Organising the corpus — tree editing

The Facts tree is a first-class editor, on par with the main Tree pane (and the Outline's copy/move):

| Key | Action |
|:---|:---|
| `j`/`k` · `g`/`G` | Navigate · top/bottom |
| `h`/`l`/`Enter` | Collapse / expand / step |
| `R` | Rename the cursor node |
| `c` / `s` | New **chapter** (under the Facts book) / **subchapter** (under the enclosing chapter) |
| `-` / `D` | Delete a **paragraph** / **branch** (with a `y`·N confirmation) |
| `K` / `J` | Move the node up / down among its siblings |
| `y` / `x` / `p` | **Copy** / **cut** / **paste** a node across parents |
| `Ctrl+P` | Pin / unpin for RAG context |
| `n` | New fact (manual entry) |

Use chapters and subchapters to group facts by domain (Geography, History, Magic-System) so retrieval
and navigation stay sharp as the corpus grows.

---

## 9. Threads — persistent, resumable sessions

Every session is a **named thread** stored at `.inkhaven/research-threads/<slug>.json`: its queries,
fact/note insertions, pinned nodes, and RAG mode all persist and **resume** exactly where you left off.
`↑`/`↓` in the prompt recall your history (queries *and* the `/fact` commands you ran).

- **Launch rules:** 0 threads → a `default` thread; 1 → opened directly; 2+ → a **picker** (`Enter`
  open, `n` new, `d` delete, `Esc` quit).
- **`inkhaven research --list-threads`** prints every thread (name · last-active · turns · cost), and
  **`--export-thread <name>`** writes its full history as Markdown or JSON (`--output FILE`, default
  stdout) — a clean record of how a fact came to be.
- **`/save <name>`** renames the current thread. A name that another thread already uses is refused
  (3.23) — the other thread's history is never overwritten.
- **Corrupt sidecars are kept, not replaced** (3.23). A thread file, `fact-sources.json` or
  `research-sync.json` that fails to parse is renamed `<name>.corrupt-<unix timestamp>` (with a warning
  in `.inkhaven.log`) and a fresh one starts beside it; a thread saved by a newer build with an unknown
  RAG mode still loads (as Facts + full). `--sync` registers a folder only after its import succeeded.

## 9½. UI niceties (1.5.6)

- **Command completion + live hints.** Type `/` and press **Tab** to complete a command name (one match
  completes, several list in the status bar); the **hints bar** tracks what you're typing — matching
  commands while you type the word, then the recognised command's usage (`/web [--ingest|--chat]
  <query>`). Tab still completes Facts paths after `/goto ` or a `→` arrow.
- **Trust made visible.** Each chat turn shows a **source-tier badge** — `[computed]` `[◆ Q937]`
  `[§ arxiv]` `[⚠ web]` `[document]` `[? model]` — and each fact in the **Facts tree** carries a
  permanent **tier glyph** by its recorded provenance (≡ deterministic · ◆ structured · § scholarly ·
  ◇ web · ▪ imported · · model), so the trust ladder is legible at a glance.
- **Async liveness.** A braille **spinner + elapsed timer** appears in the status bar whenever a fetch,
  stream, or gate is in flight (`⠙ (3s) Querying Wikidata…`).
- **One answer at a time (3.23).** While an answer streams — a plain query, `/web` in chat mode or
  `/triangulate` — a second one is refused with `a query is still streaming…`, and `/fact`, `/note`,
  `/diff` and `/verify` ask you to wait for the answer to finish rather than working on half of it.
  `/clear` is refused while any work is running (a stream, a `/factcheck`, an extraction, a fetch), so
  nothing in flight can land on the wrong turn or go unsaved. `↓` on text you have just typed leaves it
  alone; it only steps forward through recalled history.
- **Honest checks (3.23).** `/stale <days>` needs an integer ≥ 1 (bare `/stale` means 90);
  `/deadsources` checks every URL a web fact recorded and no longer counts a timeout as dead; a
  pre-commit fact-check or refutation that cannot reach its provider shows `unchecked (provider
  error: …)` in the overlay before `Ctrl+S` inserts. The thread picker scrolls past a screenful, and the
  confirmation overlay is drawn even when the chat is still empty (a `/promote` as the first action).
- **Quick-view a fact.** In the Facts tree, **`Enter`** on a fact opens a **scrollable modal** with its
  full body (`j/k`/arrows scroll · `Y` copy · `Esc` close); `Enter` on a branch folds/expands it.
- **Layout control.** **`<` / `>`** (in the tree or chat) resize the split; **`Ctrl+Z`** zooms the
  focused pane full-screen (toggle). *(macOS note: `Ctrl+←/→` is Mission Control, so resize uses `<`/`>`.)*
- **Copy to clipboard.** **`y`** in the chat copies the last response; **`Y`** in the tree copies the
  selected fact's body. A dim **`▼ more`** marks the chat when you're scrolled up, and a rule separates
  turns.
- **Light markdown** in responses — **bold**, *italic*, `inline code`, headings, bullets and links are
  styled inline, so structured answers (Wikidata triples, outlines) read more clearly.
- **A richer confirmation.** When the triangulation gate or fact-check runs, the confirmation overlay
  shows the **per-source verdict** (green `SUPPORTS` / red `CONTRADICTS` / dim `SILENT`, with the
  `Agreement: n/m` tally) instead of a status flash; the near-duplicate guard shows the **similar fact's
  text** beside the pending one; and the location row previews the exact **`will record: <tier> ·
  <citation>`** provenance, with Title/Body char counts.

### Headless batch research (1.5.6)

**`inkhaven research --batch questions.txt`** researches a **question list** non-interactively (one
question per line; `#` comments ignored; since 3.23 a line may end in `→ facts/<chapter>[/<sub>]` to
say where the answer is filed — see §9¾). For each question it grounds an answer on your Facts corpus,
distils one candidate fact, and scores the model's confidence — then writes a **Markdown report**
(`--output FILE`, default stdout). By default it only *proposes* (the interactive rule — confirm every
insertion — still holds). Add **`--auto-confirm`** (and optionally **`--confidence 0.8`**, default 0.7)
to **insert** the facts that clear the bar, each with `model` provenance. Good for seeding a corpus from a
research outline — the relaxation happens *only* behind the explicit flag + threshold.

Since 3.23 the run is honest about failure: `--confidence` must lie in `0.0`–`1.0` (anything else is
refused before any work), a confidence call that fails is reported as `skipped (confidence check
failed: …)` instead of scoring `0.0`, a one-line summary (`N question(s) · i inserted · c candidate /
below threshold · f failed`) goes to stderr after the report, and the exit code is non-zero when **every**
question failed outright (provider unreachable, no Facts book, extraction or insert error). Candidates
that merely fell below the threshold still exit 0. Each inserted fact gets its own `order` and file,
even when two questions distil to the same title.

The same rules reach **`--agentic`** since 3.23: `--confidence` sets its emission threshold (default
0.6 there, where `--batch` defaults to 0.7), a run in which *every* sub-question errored exits non-zero
after writing its report, and the headless modes are mutually exclusive — `--batch … --agentic …`, or
`--about … --reindex-mentions`, is a usage error rather than the first flag quietly winning.

---

## 9¾. Closing the loop with the manuscript (3.23)

Everything above moves facts *into* the Facts book. Since 3.23 a manuscript paragraph can **cite** a
fact, and the corpus can answer the two questions that matter while you write: *what does this
paragraph rest on?* and *what have I asserted that rests on nothing?* The link is one stored relation
(a `Cites` edge from the paragraph to the fact, in the same edge store Confront and `/contradict` use)
carrying a fingerprint of the paragraph as it was when you cited.

- **Cite from the editor.** In the writing TUI, `Ctrl+V @` opens the cite picker as before; press **Tab**
  and the list flips to **Facts** — every Facts-book fact, the ones relevant to the paragraph you are
  writing marked `★` and listed first, each row `◆ first line · [origin] facts/path`. **Enter** records
  the link. Nothing is typed unless the fact's provenance names an entry in the Sources book (a
  scholarly fact with a DOI or an OpenAlex / arXiv id), in which case that entry's `@key` lands at the
  cursor so the bibliography follows the evidence. With no Sources entries at all the picker opens
  straight on the facts.
- **See what a paragraph rests on.** `Ctrl+V =` lists the facts behind the open paragraph in the
  Output pane; **Enter** on a row jumps to the fact. The status-bar facts chip reads `⚑N ◆n` — facts in
  the book, facts behind this paragraph.
- **`/used [facts/path]`** in the research assistant lists the manuscript paragraphs that cite a fact
  (bare, with a fact selected in the tree, it uses that one). Paths are case-insensitive and the
  `facts/` prefix is optional, like `/fact → path`.
- **`/unsupported [book|book/chapter|all]`** lists the paragraphs that make a **checkable claim** and
  cite no fact. The detector is deliberately plain and needs no provider: a *quantity* (a token that
  starts with a digit — `40`, `1,200`, `3rd`, `40km` — or a spelled-out time or distance such as
  *six weeks*), a *date* (a four-digit year, alone or anchoring `1847.3.12` / `12/03/1847`), and a
  *name* the project knows — a Glossary term, a Character, a Place, a declared World place — **only in
  a sentence that already carries a quantity or a date**. Bare names would flag every paragraph.
  `Mara walked the quay and said nothing` has no claim; `In 1821 the harbor froze for six weeks` has
  two. Each row shows the path, the claim count and the first claim-bearing sentence. The book's
  Timeline chapter is skipped (its paragraphs are event records, dates and numbers by construction) and
  is refused as a scope; `/questions` skips it the same way.
- **Let the manuscript write the research agenda.** **`/questions [book|book/chapter|all]`** turns
  every claim-bearing sentence into a `--batch` line — `Is it true that "In 1821 the harbor froze for
  six weeks"? → facts/harbor-lights/arrival` — and writes the file under `.inkhaven/`; the reply shows
  the first lines and the exact `inkhaven research --batch …` command to run. The `→` target files each
  answer beside the chapter it supports; on an `--auto-confirm` run the batch runner creates that
  chapter (and one subchapter) under the Facts book if it does not exist yet, and says so. A chapter
  with no claims is *nothing to ask*, not an empty file. From the shell:
  **`inkhaven research --questions-from <scope> [--output FILE]`**, plus **`--rewrite`** to spend one
  provider call per chapter turning the templated lines into real questions (numbers, dates and names
  kept, targets kept; a reply with the wrong line count leaves that chapter templated).
- **A dated fact becomes a Timeline event.** **`/event [facts/path] [--book name] [--track name]
  [--start date]`** reads the first date in the fact (`--start` overrides) and
  creates the event in the user book's Timeline chapter through the same path as `inkhaven event add`,
  then records an evidence edge from the event back to the fact — so the event inspector knows where
  it came from and `/used` lists the event among the fact's users (`[event] <title>`). Needs
  `timeline.enabled: true`; a fact with no readable date is refused, never guessed. What counts as a
  date: a calendar date in either order (`1847.3.12`, or `12/03/1847`, which reaches the calendar
  year-first as `1847.03.12`), a decade (`1820s` → `1820`), or a four-digit year **beside a marker** — a
  month name, an era marker (`AD`, `BC`, `CE`, `BCE`), or a temporal preposition (`in 1821`, `since
  1821`, `circa 1200`). A bare number such as `2000 men` is a quantity, not a year. From the shell:
  **`inkhaven research --event <fact> [--book B] [--track T] [--start D]`**.
- **Everything the corpus knows about a name.** **`/about <name>`** — a Glossary term, a Character, a
  Place, or a place declared in `world.hjson` — lists every fact that mentions it, each with its origin
  and age, and under each fact the paragraphs (and promoted events) that rest on it. Mentions are
  recorded as edges when a fact is inserted, by every path (`/fact`, batch, agentic, `/promote`); the
  first `/about` on an older corpus indexes it and says so (once per session, even when the corpus
  mentions nothing yet), and
  **`inkhaven research --reindex-mentions`** rebuilds the index after a glossary import or a renamed
  character. Whole words only, so *harbormaster* is not *Harbor*. From the shell:
  **`inkhaven research --about <name>`** (`--json` for scripts).
- **From the shell.** `inkhaven research --cite <paragraph> <fact>` and `--uncite` make and remove
  the link (slug paths or ids; the paragraph must be in a user book, the fact in the Facts book).
  `inkhaven research --used <fact>` and `inkhaven research --unsupported all` print the two reports,
  with `--json` for scripts. `inkhaven doctor` gained a *Research* section: facts, paragraph → fact
  links, paragraphs with claims and how many of those cite nothing.
- **Bund.** `ink.research.used ( fact -- list )` and `ink.research.unsupported ( scope -- list )`
  return the same rows as dicts, read-only like the rest of the family.

**A citation is never deleted for you — but it can go stale.** Every link remembers a fingerprint
of the paragraph as it was when you cited. On each save the editor compares: if the text has moved
away from that fingerprint, the link is **flagged** (never cut), one Info row lands in the Output
pane — *N cited facts predate this text* — and `Ctrl+V =` shows *stale since <date>* on the affected
rows. `/stale [days]` now has two halves: the aging `model` / `web` facts it always listed, and the
**changed paragraphs** whose citations predate the text they support. Clear a flag by re-citing the
fact (`Ctrl+V @` → Tab → Enter), which also refreshes the fingerprint, or by putting the text back.
From the shell: `inkhaven research --stale [days]`; `inkhaven doctor` counts the flagged links.

### The prose answers back (3.24)

3.23 stored the link and flagged it. 3.24 makes the link **speak** — in the editor and in the
research assistant.

- **The fact card (editor).** `Ctrl+V =` with one cited fact opens the card at once; with several
  it lists the Output rows as before, and **Enter** on a row opens the card for that fact (the
  `research_stale` row that lands on save, and the `research_drift` row below, open it too). The
  card shows the fact's text, its provenance (`wikidata: Q…`, `model · from query: …`, `computed ·
  …`), the Sources `@key` it resolves to when there is one, how the link was made, and whether the
  link is **in step with the paragraph** or **stale since** a date. Inside the card: **Enter** jumps
  to the fact, **`r`** re-cites with the paragraph's current fingerprint and clears the flag, **`u`
  twice** uncites (one `u` asks; any other key cancels; the last uncite closes the card), **`n`/`p`**
  page through the paragraph's facts, `Esc` closes. The fact's text is read-only on the card — edit
  it in the Facts book.
- **Citation glyphs (tree pane).** `◆` on a paragraph that cites at least one fact; `◇` on a
  paragraph that carries a **checkable claim** — a number, a date, a known name beside one, the
  same detector `/unsupported` uses — and cites nothing. Plain prose gets nothing. On by default;
  `editor.show_citation_glyphs: false` turns it off. The `◇` pass reads each visible paragraph once
  and remembers the answer until the paragraph changes.
- **`/drift [book|book/chapter|all]` — the stale link is judged, not just flagged.** It takes the
  *changed paragraphs* half of `/stale`, reads each paragraph as it is now, and asks the Confront
  judge once per paragraph how the prose relates to each fact it still cites. The reply is sorted
  into: **still supported** (the prose still asserts the fact), **qualified** (with a caveat),
  **tension**, **contradicts**, and **no longer claimed** (the paragraph does not make the claim any
  more). Then:
  - *contradicts* and *tension* are recorded at once as `Judged` stance edges on the paragraph —
    the same edges `Ctrl+V ?` writes — and every *contradicts* lands as a **`research_drift`**
    Warning row in the editor's Output pane, anchored to the paragraph; Enter opens the fact card;
  - *still supported* links keep their flag until **you confirm**: the reply ends with *N
    still-supported links keep the flag until you confirm*, **`y`** clears them (re-cites with the
    current fingerprint), **`n`** or `Esc` keeps every flag. Nothing is cleared on the judge's word
    alone;
  - *no longer claimed* proposes an **uncite** and shows the command — it is never done for you.
  One provider call per changed paragraph; the reply opens with the plan (paragraphs, links, calls)
  while the first call runs, and a provider error stops the run with what was judged so far and
  nothing cleared. From the shell: **`inkhaven research --drift [scope]`** judges and reports;
  **`--auto-clear`** also refreshes the still-supported links; **`--dry-run`** prints the plan and
  makes no call; `--json` for scripts. It exits **1** when any link contradicts, so it can sit in
  a pre-push hook beside `--deadsources`, and **2** when a provider failure stopped it part-way —
  the report (and the JSON's `stopped`) still lists the paragraphs already judged, whose findings
  and, with `--auto-clear`, cleared flags are on disk. Re-judging a link replaces its earlier
  stance edges, so a contradiction that is fixed and judged again clears from `--check`'s count.
- **Endnotes on export — the evidence leaves with the prose.** `inkhaven export <format>
  --citations footnotes|endnotes|keys` (or `export.citations` in `inkhaven.hjson`, default `off`)
  attaches each paragraph's cited facts: one `#footnote[…]` per fact, or superscript markers and a
  *Notes* section numbered per chapter, or only the Sources `@key`. Since 3.25 a Notes section
  belongs to the chapter itself, not to its title: two chapters both called *Interlude* get two
  sections, each numbered from 1. A note is the `@key` when the
  fact's provenance resolves to a Sources entry, otherwise the fact's first sentence and its
  provenance line; `--strict-citations` keeps only keyed notes and marks a stale link `(stale)`.
  A keyed Typst/PDF export written with `-o` gets `sources.bib` beside it. `/bibliography` reminds
  you of the flag. Tutorial 15 has the full story.
- **Cites on the HTML site (3.25).** `inkhaven export html` renders a `@key` or `@key[p. 12]` the
  Sources book knows — typed in the prose or put there by `--citations` — as a citation linked
  to its entry on a generated **`bibliography.html`** that lists the works the site cites. Since
  3.27 the citation and the list are in `sources.bibliography_style`, the style Typst uses, and the
  EPUB does the same with a closing Bibliography chapter (see Tutorial 15). A
  key the Sources book does not know stays visible as `[@key]`, so a typo is never hidden; code and
  math paragraphs are left as written.
- **`/anachronism [book|book/chapter|all]` — the Timeline meets the world.** Deterministic, no
  provider call, Wikidata only. Each paragraph in the scope is **dated** from the Timeline: the
  events whose linked paragraphs include it give its years; a paragraph with no event of its own
  inherits the dated span of its chapter (earliest start to latest end of the chapter's events);
  a chapter with no dated event is listed once under *Undated (skipped)*. Year-precision events
  carry ±1 year. Only a **`gregorian`** Timeline calendar takes part — a fictional calendar is
  refused in one line, since its years meet no real-world dates. The paragraph's **nouns** are the
  Glossary terms and synonyms, the Places roster (not the cast — a character's name can only be
  dated by a namesake town or ship, never by the character), the World's declared places, bare
  capitalised multi-word phrases (`Royal Navy`, `Great Western Railway`), and a curated
  technology list shipped with the binary (`telephone` 1876, `railway` 1803, `aspirin` 1899, …;
  `inkhaven anachronism-list` prints it). Curated terms carry their year; everything else is dated
  by Wikidata's inception / invention / earliest-record claims — only an entity whose label
  **equals** the term is accepted, so a fuzzy best match is never used, and since 3.25 a
  **namesake** is passed over: a hit that is a person, a fictional entity, a creative work (a
  novel, a film, a song), a name or a Wikimedia page is skipped for the next exact hit, and a
  Places or World term must land on a *located* entity (coordinates, an administrative parent, a
  continent or a terrain feature) — `Victoria` the queen never dates `Victoria` the town. A rare
  thing outside those classes can still slip through; the allowlist stays the last word — and the
  answer, hit or miss, is cached in `.inkhaven/anachronism-cache.json` for 90 days (at most 60
  lookups per run; the rest are reported as pending). A term whose earliest year is later than
  the scene is a **hit** — `harbor/arrival/quay  "telephone" — first in 1876 (curated), scene
  dated 1851 (±1 year)`; a thing **dissolved** before the scene is a softer second list. Suppress
  with `anachronism.hjson` in the project root (`allow: [ "railway" ]` for deliberate
  anachronisms and invented terms; `terms: [ { term: "steam tram", year: 1873 } ]` extends the
  curated list — quote the strings, one per line) or by tagging a paragraph `#anachronism-ok`.
  From the shell: **`inkhaven research --anachronism [scope]`** (`--json` for scripts), exit code 1
  on a hit. With `research.wikidata.enabled: false` only the curated terms are dated.
- **`/anachronism … --deep` — the words no list knows (3.25).** The noun pass cannot see a
  *crinoline*, a *postal order* or *the cold shoulder* unless you listed them. `--deep` asks the
  provider, **once per chapter**, for the period-sensitive words of that chapter's dated
  paragraphs — objects, materials, foods, clothing, institutions, professions, units, idioms —
  copied exactly as written. A proposed word that does not occur in the text is dropped, so
  nothing is invented; the rest join the paragraphs they appear in as `deep` terms and are dated
  like everything else (Wikidata, the 90-day cache, the namesake filter, the allowlist). A reply
  is cached per chapter in `.inkhaven/anachronism-deep.json`, keyed by a fingerprint of the text
  sent: an unchanged chapter is never asked twice, an edited one is asked again. The plan comes
  first — each chapter marked `cached`, `call` or `deferred` — and `--max N` caps the calls
  (default 12; the rest wait for the next run), `--dry-run` stops at the plan, and the TUI stops
  at the session budget like `/claims`. A chapter over 16 000 characters is cut there (the plan
  says `(cut)`). From the shell: `inkhaven research --anachronism [scope] --deep [--max N]
  [--dry-run] [--json]`; exit 1 on a hit, 2 when a provider call failed (what was gathered is
  still reported). Deep terms need Wikidata to be dated — with it disabled they stay pending.
- **The findings stay (3.27).** Each `/anachronism` run (or `--anachronism` from the shell) keeps
  its hits and dissolved terms in `.inkhaven/anachronism-findings.json` — a run over one chapter
  replaces that chapter's and keeps the rest — and posts each as a **`research_anachronism`** Output
  row anchored to its paragraph, so the term's line is marked in the editor gutter. The rows keep
  their state by finding key: one you dismissed stays dismissed while the paragraph reads the same.
  The Editorial Pass lists them too (reader `research`, category `anachronism`), with the inbox's
  new badge, triage and snooze.

---

## 10. The Inner family already knows your facts

Because inserted facts live in the real Facts book and the shared vector index, they immediately enrich
everything else: the **Book-scope** RAG chat (`Ctrl+B J`), the **Inner Socrates "Facts"** scope, the
**world-coherence** checks, and the **Mythology** library all read the same corpus you just grew. No
coupling, no rebuild — that's the whole point.

---

## 11. Configuration

The optional `research:` block (see [CONFIGURATION.md](../CONFIGURATION.md)) tunes everything; omit it
for the defaults:

```hjson
research: {
  default_thread: null          // null = picker / `default`
  rag_top_n: 5                  // max Facts prepended per query
  session_budget_warn: 0.50     // cost note (informs, never blocks)
  max_pinned_nodes: 3
  show_keybind_hints: true
  min_width: 80
  split_ratio: 4                // 4 = 40% tree, 60% chat
  diff_top_n: 3
  verify_min_sentence_words: 8
  triangulate_gate: false        // R3-E: cross-source-agreement /fact gate (network-heavy)
  wikidata: { enabled: true }    // R3-A (keyless)
  scholarly: { enabled: true, mailto: "you@example.org", auto_cite: true }  // R3-B
}
```

Colours follow your `theme:` block. Cost is priced from the **`cost.pricing`** table (per-model USD per
million tokens, input/output separately) against the provider's real token usage when reported — `$`
exact, `~$` estimated. It still only informs, never blocks.

```hjson
cost: {
  pricing: {
    "gemini-2.5-pro": { input_per_1m: 1.25, output_per_1m: 10.0 }
    "claude-sonnet":  { input_per_1m: 3.0,  output_per_1m: 15.0 }
    // … keyed by a model-name substring; longest match wins
  }
  default_input_per_1m: 3.0       // fallback for unlisted models
  default_output_per_1m: 3.0
}
```

---

## 12. What it is not (yet)

Web search and document/PDF import are **RESRCH-2**. Today the assistant works from the configured
model's knowledge and your existing corpus — and turns them into a verified one, in your language, that
you control entirely. Every insertion is yours; nothing is written without your confirmation; nothing
edits your prose.

> **The minute loop:** ask → `/diff` to check for duplicates → `/verify` the shaky claims → `/fact` the
> keepers (review, edit, confirm) → `/factcheck` the corpus now and then. That's the whole discipline.
