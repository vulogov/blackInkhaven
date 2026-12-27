# The Canon Ledger (CANON)

*(3.11 CANON-LEDGER-1; 3.12 CANON-2 "Grounds That Hold" — the dependency graph
populates itself, so `impact`/`why` work; plus development history and the pre-cut
guard. 3.13 CANON-3 "Tend the Ledger" — `reground` backfill, `compact`, and the
`graph` view. See [`PROPOSALS/CANON-LEDGER-1_PLAN.md`](PROPOSALS/CANON-LEDGER-1_PLAN.md),
[`PROPOSALS/CANON-2_PLAN.md`](PROPOSALS/CANON-2_PLAN.md),
[`PROPOSALS/CANON-3_PLAN.md`](PROPOSALS/CANON-3_PLAN.md), and
[`PROPOSALS/SMYSL-1_RFC.md`](PROPOSALS/SMYSL-1_RFC.md). Built on the
[`smysl`](https://github.com/vulogov/smysl) crate.)*

Inkhaven has always understood your **text** (that's what git versions) and the
**current state** of your world (Facts, the semantic graph, KEN, SENTINEL). And
CHRONICLE remembers the readers' *findings* over time. But nothing remembered the
**decisions behind the fiction** — what you settled, revised, or retracted, and
what each decision rests on.

> **The Canon Ledger is the development history of your story's canon.** Each
> load-bearing decision — a world-fact, a character trait, a plot point, a reveal,
> a setup — is recorded with what it *depends on*, how *settled* it is, and where
> it came from. Then you can ask the questions a reviser actually has: **"what
> breaks if I cut this?"**, "why is this true in my world?", and "what changed in
> the canon since last draft?"

It is backed by an append-only, content-addressed store (`<project>/canon.cbor`),
one per project. The deterministic queries are **free and instant** (no model
call); the only path that consults a model is the opt-in harvest, and even that
never writes to the ledger without your confirmation.

---

## What a decision is

A canon decision has:

- a **kind** — `world-fact`, `character-trait`, `plot-point`, `reveal`, or `setup`;
- a **gist** — one sentence stating it;
- **grounds** — the decisions it rests on (e.g. a reveal rests on its setup);
- a **commitment** — how settled it is, on the canonicity ladder
  `floated → drafted → committed → canonical → retconned` (this is *authorial
  commitment*, not real-world truth — the epistemic axis stays inert for fiction);
- a **source** — the manuscript paragraph it was derived from, so you can jump
  straight back to it.

Its identity is a hash of its content, so recording the same decision twice is
idempotent, and two writing sessions or devices reconcile by **merge** with no
coordinator.

## Grounds — the dependency graph `impact` and `why` walk

`canon impact` and `canon why` are only as useful as the **grounds** edges between
decisions, and those get drawn three ways — you rarely draw them by hand:

1. **Deterministically, at no cost (3.12).** When a decision enters the ledger, its
   grounds are inferred from **kind rules + shared content words**: a *reveal* rests
   on the *setup* that shares a word with it; a *plot-point* / *reveal* rests on the
   *world-fact* whose subject it reuses (matching is stemmed and stop-word-filtered
   in your project language, so "leviathan" ~ "leviathan's" but function words never
   match). Conservative on purpose — a spurious ground would distort `impact`.
2. **By the opt-in harvest (3.12).** The harvest model, already reading a scene,
   names which sibling decisions each one rests on; those grounds are resolved on
   `canon accept` and unioned with the deterministic ones. Still author-confirmed.
3. **By hand.** `canon ground <id> --on <ground>` draws an edge the harvest missed;
   `canon unground <id> --from <ground>` removes a wrong one. In the editor, `g` in
   the Canon dashboard grounds the cursored decision on a target you pick.

Because grounds are part of a decision's content hash, editing them mints a **new**
version that *supersedes* the old one and relinks anything that rested on it — the
history is kept, and a decision's **commitment survives** a regrounding.

## How decisions get into the ledger

Three ways, in increasing model-involvement:

1. **Deterministic harvest on save (zero effort).** When you save a paragraph, its
   authored tags become decisions — a `rel:<kind>:<A>:<B>` relationship tag becomes
   a `character-trait`. No model, no cost; untagged paragraphs produce nothing.
2. **Opt-in LLM harvest.** `inkhaven canon harvest <scope>` reads the prose and
   *proposes* decisions. Nothing enters the ledger — proposals are **staged** in
   `.inkhaven/canon-staged.json`. You review (`canon staged`) and **confirm**
   (`canon accept`). The model proposes; you decide. Gists are written in your
   project language.
3. **Merge.** `inkhaven canon merge <other canon.cbor>` folds in another ledger
   (another session/device). Where two agents committed the same decision to
   different levels concurrently, the disagreement is recorded as a
   **commitment fork**, not silently resolved.

## The questions you can ask

| Ask | Command | What it does |
|---|---|---|
| **What breaks if I cut this?** | `canon impact <id>` | Every decision that transitively rests on it — the blast radius. |
| Why is this canon? | `canon why <id>` | The grounds chain the decision rests on. |
| What decisions are there? | `canon list` | Every decision, with kind, commitment, and source. |
| How did this one develop? | `canon history <id>` | Its grounds and its commitment trajectory over time. |
| How did the canon settle? | `canon log` | Every commitment event across the ledger, oldest first. |
| How settled is it? | `canon commit <id> --level <l>` | Set the canonicity (`floated…canonical…retconned`). |
| Am I building on sand? | `canon check` | Decisions committed **above** the weakest thing they rest on (SMY-W057). |
| **Does the book still agree with the ledger?** | `canon read [<scope>]` | (3.16) The ledger read against the manuscript — see below. |
| Show me the whole shape | `canon graph [<id>]` | The grounds DAG — foundations, with what rests on them indented beneath. |
| Draw / cut a dependency | `canon ground <id> --on <g>` · `canon unground <id> --from <g>` | Ground a decision on another by hand, or remove an edge. |
| Where do agents disagree? | `canon forks` | Commitment forks — concurrent disagreement on canonicity (SMY-W058). |
| Ground an answer on canon | `canon context "<query>"` | Fit the relevant decisions (+ their grounds/rebuttals) to a token budget. |

`<id>` is the short id printed by `canon list` (a prefix is fine).

## The ledger reads back (3.16)

Everything above is a question *you* ask. **`inkhaven canon read`** is the ledger
speaking first: it reads itself against the manuscript and reports where the two
have come apart. Deterministic, free at any size, and advisory — nothing is
changed.

| Finding | What it means |
|---|---|
| **Drifted from its source** | The paragraph that established a decision no longer carries it: none of the decision's content words remain (stemmed, in your project language), and no tag on the paragraph declares it. The scene was rewritten into something else — which is right, the scene or the decision? |
| **Orphaned** | The paragraph that established it no longer exists. |
| **Built on sand** | Committed above something it rests on (what `canon check` reports). |
| **Unsettled foundation** | Two or more decisions rest on one still unmarked or only floated. |
| **Contradicted** *(opt-in, `--deep`)* | A passage of the book says the opposite of a decision you committed to. |

Notes on what it deliberately does *not* say. Drift is conservative: a rephrase
that keeps any of the decision's words is not drift. A decision harvested from a
`rel:` tag is carried by the tag, so it drifts only when the tag is removed.
Unsettled foundations are reported only once you have committed *something* — a
ledger where nothing is marked is not using that axis.

**The contradiction pass (opt-in).** The four findings above can tell that a scene
no longer *mentions* a decision. They cannot tell that a scene *says the opposite*.
`canon read --deep` (or **`D`** on the Canon dashboard) asks a model, once:

- Only decisions you marked **committed** or **canonical** are checked — the ones a
  contradiction matters for, which is also what keeps the call small.
- For each, the passages most related to it are retrieved locally; all of it goes
  in **one** prompt, fitted to `--max-cost` (default 8000 tokens; `canon.deep_budget`
  in the editor). Decisions that do not fit are reported as unchecked — the run is
  never refused.
- The model must cite the decision and the passage; a citation it was not offered
  is dropped. A character lying, guessing or dreaming is not a contradiction, and
  the prompt says so.
- The result is stored (`.inkhaven/canon-contradictions.json`), so every later
  `canon read`, the Editorial Pass, CHRONICLE and the dashboard show it without
  another call. A stored finding **expires on its own** when the passage it cites
  changes or the decision is no longer committed — fix the scene and it is gone;
  re-run the pass to check the new text.

A **Contradicted** finding opens the passage that contradicts the decision, and is
a Decision like *drifted*: the scene or the ledger?

**In the worklist and the history.** The same findings join the other readers'
in the Editorial Pass (`Ctrl+V Shift+R`) and `inkhaven revise`, under the source
`canon`. A *drifted* decision is a **Decision** — you say which is right, the
scene as it now reads or the decision, and either bring the scene back to it (a
confirmed rewrite, like every other) or retcon the decision yourself. The other
three are **Briefs**: you reconcile the ledger, and no prose is touched. Because
they flow through the shared worklist, `chronicle mark` counts them too, so a
milestone records whether the ledger and the book were in step — and the next one
shows which findings cleared.

**In the editor.** The Canon pane marks a decision the reader has something to say
about — `⚠ drifted`, `⚠ on sand`, `⚠ unsettled`, `⚠ orphaned` — under its row. The
Canon dashboard (`Ctrl+B *` → Canon) opens with the findings listed first: `Enter`
on one opens the paragraph involved, and `c` / `g` / `h` act on its decision, so a
finding is one keystroke from its fix. The same markers trail each decision in the
list and the graph. The reader hub shows how many canon findings there are beside
the other readers' counts. Findings are recomputed when you save, accept, commit
or ground, and whenever the dashboard opens.

`canon read <scope>` limits the report to decisions sourced under a chapter or
paragraph; `--json` emits it for scripts (each finding says whether it resolves as
a `decision` — a scene-or-ledger choice — or a `brief`); `--strict` exits non-zero
when there is anything to report, for CI.

## In the editor

Open the **reader hub** (`Ctrl+B *`) and choose **Canon**: a scrollable dashboard
of every decision with its kind and `«commitment»`, plus a commitment-forks
section. `↑↓` scrolls, **`Enter` jumps to the decision's source paragraph**, **`g`
grounds** the cursored decision on a target you then pick, **`h`** shows its
development history (grounds + commitment trajectory) in the Thoughts pane, `Esc`
closes.

**The pre-cut guard.** When you delete a paragraph that *established* canon
decisions, the delete confirmation warns first — naming the decisions and how many
others rest on them ("2 canon decision(s) were established here… — 3 rest on it").
It's advisory: it informs, never blocks, and since the ledger is derived and
separate, deleting the prose keeps the decisions (they're left source-orphaned, not
pruned) — so *"what breaks if I cut this?"* is answered at the moment of cutting.

**The Canon pane (3.14).** `Ctrl+B Tab` cycles the right region to **Canon**, a
pane that follows the *open paragraph*: the decisions this paragraph sources,
each with its kind and `«commitment»`, how many decisions rest on it, and the
nearest grounds it rests on. It refreshes as you move between paragraphs (and on a
slow tick while showing, so a harvest-on-save or a dashboard grounding appears
without leaving the editor). `Enter` jumps to the source paragraph of the first
ground — the reading path upstream — `h` shows the decision's history in Thoughts,
`*` opens the whole-ledger dashboard on it, `Esc` returns to the editor. Since 3.15
**`c` sets the decision's commitment** from a five-level picker (the same `c` works
on the dashboard): it records the level as the author, exactly like `canon commit`,
and tells you immediately if the choice leaves a firm decision resting on a soft
one — the `canon check` advisory, at the moment you create it rather than later.
Grounding stays on the dashboard and the CLI.

**Proposals in the pane (3.15).** What `canon harvest` staged for the open paragraph
is listed under its live decisions as `? [kind] gist` rows (with the grounds each
*would* rest on), and the pane title counts them. Move down to one and press **`a`**
to accept it into the ledger or **`x`** to discard it; **`A`** accepts all of this
paragraph's. It is the same confirmation as `canon accept` — one shared code path —
at the grain of a single proposal, so the model still only proposes and you still
decide, now beside the prose the proposal was read from. Proposals staged for other
paragraphs show as a count.

**Harvest from the pane (3.15).** **`H`** asks the model to propose decisions for
the open paragraph: one call, the same in-language prompt `canon harvest` uses, off
the UI thread (`Esc` cancels; the status line shows the size of the call before it
runs — informative, never a cap). What comes back goes to staging, never to the
ledger, and anything that merely repeats a decision the paragraph already has — or
one already staged — is dropped, so harvesting twice does not stage twice. It reads
the *saved* text, so save first. Whole chapters and books stay a shell job
(`canon harvest <scope>`), which adds to the same staging list; from the shell
`canon accept --node <path>` confirms one paragraph's or chapter's proposals and
`canon discard (--node <path> | --all)` drops them unrecorded. The tree's `◈` pip marks the
paragraphs that have something to show here, and opening one says so in the
status line ("canon: this paragraph sources 2 decision(s) · 3 rest on them").

**The glyph says how settled (3.15).** The `◈` in the Tree and the Outline is
tinted by the *strongest* commitment among the decisions the paragraph established:
dim when they are unmarked or only floated, plain for drafted / committed, **bold**
for canonical, and struck through only when every decision it established has been
retconned. A glance down the tree shows where the story's settled ground is.

**Impact on edit (3.15).** The delete guard warns before you cut a paragraph that
established decisions; saving one now does the changing-it half. When *other*
decisions rest on what the paragraph established, the save's status line says so —
"◈ canon: 3 decisions rest on what this paragraph established — check they still
hold" — once per paragraph per session, so it informs without nagging. The save
has already happened; nothing is blocked. (Decisions of the same paragraph resting
on one another are not counted: the question is what breaks *elsewhere*.)

**Grounded chat (3.14).** The AI pane's **Book** scope ("chat with your book")
grounds each conversation on the ledger as well as the prose: the decisions behind
the retrieved passages are packed (closure-complete, to `canon.context_budget`) and
follow the passages into the prompt, framed in the project language as *the
author's decisions, not inferences* — so the model answers from what you decided,
and says so when a passage and a decision disagree. The title shows `◈ N canon`,
the `p` transparency section lists the decisions, and `*` toggles it per session
(`canon.ground_ai` sets the default). An empty ledger adds nothing.

Commitment **forks** — two agents disagreeing on a decision's canonicity after a
`canon merge` — also surface in the unified worklist (`inkhaven revise` / the
Editorial Pass, `Ctrl+V Shift+R`) as advisory **Briefs**: there's no single prose
locus to rewrite, so you reconcile the *ledger* (with `canon commit` / `canon
merge`), not the manuscript. A single-author ledger never forks, so this line is
empty and free in the common case.

## Maintenance (3.12+)

Three commands keep the ledger healthy now that the graph holds real edges:

- **`canon reground [--dry-run]`** — deterministically backfill grounds across the
  *whole* ledger. A ledger recorded before 3.12 (or otherwise under-grounded) has
  no edges, so `impact`/`why` come back empty; this runs the same inference the
  harvest applies at creation over the existing decisions, so the graph fills
  without a re-harvest. `--dry-run` previews the edges it would add. Idempotent.
- **`canon compact`** — reclaim the append-only churn. Grounding a decision mints a
  new version that supersedes the old one; `compact` drops the superseded versions
  nothing live needs. Pure bookkeeping — live decisions keep their ids, their
  grounds, **and their commitment** (carried onto the live version first, so a
  regrounded canonical decision stays canonical).
- **`canon graph [<id>]`** — see the whole structure: each foundation, with what
  transitively rests on it indented beneath (or one decision's subtree).

## Configuration

The `canon:` block ([`CONFIGURATION.md`](CONFIGURATION.md#311--canon-the-decision-ledger-canon-ledger-1))
holds behavioural knobs only (the ledger is derived data, nothing to tune there):
`harvest_on_save` (default `true`) toggles the deterministic on-save tag harvest;
`context_budget` / `context_reserve` set the default token budget for `canon
context` (and the Book-scope grounding pack) when its `--budget` / `--reserve`
flags are omitted; `ground_ai` (default `true`) is whether Book-scope chat grounds
on the ledger at all. A Bund script reads
the ledger through `ink.canon.{list,impact,why,history,forks,graph,read}` (read-only —
the writes, `commit`, `ground`/`unground`, `reground`, `compact`, and the
author-confirmed harvest/`accept`, stay on the CLI and in the editor).

## Quick start

```
# tag a relationship in a paragraph's metadata, then save → it's harvested:
#   rel:mentor:Vasa:Iri

inkhaven canon list                      # see what's recorded
inkhaven canon harvest test-book/ch1     # opt-in: let a model propose more
inkhaven canon staged                    # review the proposals
inkhaven canon accept                    # confirm them into the ledger
inkhaven canon commit b3:ab… --level canonical
inkhaven canon impact b3:ab…             # what would break if you cut it
inkhaven canon why b3:cd…                # what it rests on
inkhaven canon ground b3:cd… --on b3:ab… # draw an edge the harvest missed
inkhaven canon history b3:ab…            # its grounds + commitment over time
inkhaven canon log                       # the canon settling, oldest first
inkhaven canon check                     # anything canonical resting on sand?
```

## Principles it keeps

- **Advisory.** The model never writes canon; it proposes, you confirm.
- **Deterministic + free.** `impact`/`why`/`list`/`history`/`log`/`check`/`forks`/
  `graph`, grounding, `reground`, and `compact` are pure functions over the store —
  no model call, milliseconds at book scale.
- **Off the hot path.** On-save harvest is deterministic and backgrounded; the LLM
  harvest is explicit and opt-in.
- **Multilingual.** Harvested gists are written in your project language.
- **Derived + safe.** The ledger is rebuildable from your manuscript; a lost or
  corrupt `canon.cbor` costs at most a re-harvest, never prose.

## Intended findings (3.27)

Marking an Editorial Pass finding intended offers a decision pre-filled from it
(`i` in the pass, or `inkhaven triage canon <key>`). A **committed** or
**canonical** decision linked that way keeps the finding out of the pass for
good; a floated or drafted one only annotates it; **retconning** it reopens the
finding. See [REDLINE.md](REDLINE.md#intended-findings-become-canon-decisions-327).

## Relationship to the other intelligences

The ledger records the **decisions**; the readers still diagnose the **draft**.
CHRONICLE trends *findings* per milestone; the Canon Ledger trends *decisions*.
SENTINEL/KEN check current-state consistency; the ledger remembers how that state
was arrived at. The `facts:` block (WORLD-1) is series-shared *current* canon; the
ledger is its *history*.
