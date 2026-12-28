# The Draft Chronicle (CHRONICLE)

*(2.5, RFC CHRONICLE-1 — see [`PROPOSALS/CHRONICLE-1_PLAN.md`](PROPOSALS/CHRONICLE-1_PLAN.md)
and [`PROPOSALS/CHRONICLE-1_IMPL.md`](PROPOSALS/CHRONICLE-1_IMPL.md))*

Every reader Inkhaven has built *diagnoses* the current draft — SENTINEL the
continuity break, LECTOR the saggy act, CHORUS the voices that read alike, the Inner
Editor the telling-not-showing — and REDLINE (2.4) helped you *act* on all of it.
But nothing **remembered what your book measured last draft.** So the one question a
reviser most wants answered had no answer.

> **CHRONICLE snapshots the readers' collective verdict at each draft milestone and
> trends it. It measures whether revision is working — did the sag lift, did the
> voices separate, did the continuity breaks close, did confusion drop — and, most
> usefully, which findings your revision *cleared* versus which *new* ones it
> *introduced*.**

It is **pure measurement**: there is no prose-write path anywhere in CHRONICLE. It
is **deterministic and free** (it persists and diffs numbers the readers already
compute), **advisory**, **multilingual by inheritance**, and adds **no new runtime
crates**.

---

## A milestone

A milestone is an explicit capture of the current draft — the whole diagnostic
state in one shot. Stamp one whenever a draft is worth remembering:

```
inkhaven chronicle mark "draft-2"
inkhaven chronicle mark "beta-1" --ref v0.9   # record a git ref (verbatim)
inkhaven chronicle list                        # the milestones, newest first
```

A milestone captures, from a single headless run of the unified worklist (the same
`collect` the Editorial Pass and `inkhaven revise` use): the total finding count, the
tallies by severity / category / response-kind / source, and the **key of every
finding** with the hash of its paragraph (so the cleared/introduced diff is exact). CHRONICLE never resolves
or enumerates git refs — `--ref` is a string stored for your own bookkeeping.

---

## The trend

Run `inkhaven chronicle` (bare) and CHRONICLE captures the live state and diffs it
against your last milestone:

```
Chronicle — since "draft-1" (2026-08-03) → now

  findings           1 →   2   ▲
  warnings           0 →   1   ▲  NEW
  infos              1 →   1   ·

  by category:
    put_down_risk      0 →   1   ▲  NEW
    shape_sag          0 →   1   ▲  NEW
    attention_dip      1 →   0   ▼  cleared

  ✓ 1 cleared    ▲ 2 introduced    · 0 unchanged

  introduced (new since the last mark):
    ⚠ put_down_risk ch. 3      ch. 1–3 run flat and eventless (3 chapters) — a likely…
    · shape_sag    ch. 2      the Three-Act shape wants rising tension around ch. 2…
```

Every count is **"fewer is better"** — a fall (▼) is an improvement, a rise (▲) a
regression, and regressions sort to the top of the category list. `inkhaven
chronicle diff <from> <to>` diffs two named milestones head-to-head; `--json` on
either emits the deltas plus the three finding lists.

---

## What changed since a point (3.27)

A milestone marked with 3.27 or later also records a hash of every
paragraph's text, so you can ask what the manuscript itself did since then —
not only what the readers now say about it:

```
inkhaven changes                       # since the latest milestone (else the last Editorial Pass)
inkhaven changes --since draft-2       # a milestone label
inkhaven changes --since 2026-12-20    # a date, or a duration: 12h, 3d, 2w
inkhaven changes --since v3.26.0       # a git ref (the working tree included)
inkhaven changes --since last-run      # the previous `inkhaven edit` / Ctrl+V Shift+R
inkhaven changes --json
```

It prints the paragraphs **added**, **edited**, **removed** and **moved** to
another chapter, and the word count of each chapter before and after. A value
that could be read two ways is taken as a milestone first; write
`milestone:…`, `date:…` or `git:…` to say which you mean.

How exact it is depends on the point:

| Since | Knows |
|---|---|
| a 3.27+ milestone, `last-run` | everything: added, edited, removed, moved, words before and after |
| a date or duration | which paragraphs were edited after it (by their edit time) |
| a git ref | which paragraph files changed, were added, removed or renamed |
| a milestone marked before 3.27 | edits after the milestone's time, as for a date |

### The readers, since a point

The same `--since` works on the readers, so a revision of two chapters gets
the findings about those two chapters, not the whole book's:

```
inkhaven edit --since draft-2               # the Editorial Pass
inkhaven read --since draft-2               # the per-reader counts
inkhaven continuity check --since 3d
inkhaven knowledge --since last-run
inkhaven bonds --since v3.26.0
inkhaven readthrough --since draft-2
inkhaven chorus scan --since draft-2
```

The deterministic readers still read the **whole book**, because a change in
chapter 3 can break chapter 9 and they are cheap. A finding is then kept when
it touches the change:

- its paragraph changed, or sits in a chapter that did (a paragraph removed
  from a chapter counts for that chapter);
- it is about the whole of a changed chapter;
- or it is about a character or place the changed prose names (or a changed
  event paragraph casts). This is how a finding in chapter 9 caused by an edit
  in chapter 3 stays in view.

A line on stderr says what the run was limited to. Exit codes (`knowledge`,
`bonds`, `continuity check`) count only the findings kept, so
`--since <milestone>` works as a gate on what the revision broke. `edit --json`
and `read --json` carry `since`.

The LLM passes go further and **send only the changed chapters**: `knowledge
--deep`, `bonds --deep` and `continuity check --coherence` send the changed
chapters' scenes (the knowledge and bond ledgers stay whole), and `readthrough
--deep` reads only the changed chapters, each with the first reader's recap of
everything before it, worked out without a model call. The cost line shows both
figures:

```
lector-read: reading 2 of 12 chapters (3, 7) · ~5200 tokens (whole book ~31000)
knowledge-irony · model: … · ~2100 tokens (whole book ~9800) · 3/50 calls today · checking…
```

`edit --deep` still refreshes its AI sidecars (facts, tension, continuity,
drift) over the whole book; `--since` then filters what it shows.

---

## The REDLINE hook — cleared vs introduced

The signature move. Because every finding carries a stable identity, CHRONICLE
splits the change into three sets by simple set difference. Since 3.27 that
identity is the finding's key (see *Judged findings* in [REDLINE.md](REDLINE.md)),
so a finding whose message was merely reworded counts as unchanged. A diff that
involves a milestone marked before 3.27 compares message fingerprints, as
before.

- **cleared** — findings that were there last milestone and are gone now (your
  revision resolved them);
- **introduced** — findings new since the last milestone (your edits, or the ripple
  around them, created them);
- **unchanged** — still standing.

This is what closes REDLINE's loop: proof the work landed, and an early warning on
collateral damage *before* it ships. The introduced list is itemised — press
**Enter** on one in the dashboard to jump straight to its paragraph.

### The regression report (3.27)

`inkhaven changes --report` puts the cleared/introduced split beside the change
set, so it can say which findings **your edits** caused or cleared and which
moved **elsewhere**:

```
inkhaven changes --since draft-2 --report
inkhaven changes --since draft-2 --report --json
inkhaven changes --since draft-2 --fail-on-introduced warn   # exit 1: a pre-push gate
```

```
Regression report — since milestone "draft-2"

  ▲ 2 introduced (1 by your edits)   ✓ 3 cleared (3 by your edits)   · 41 persist

  introduced:
    ⚠ show-tell    Two          by your edits  telling: “felt angry” — show it instead
    · coverage     —            elsewhere      coverage: place “Harbour” is defined but never named
  ...

  threads:
    + opened  the sealed letter
    ✓ closed  who lit the beacon

  voices that moved:
    Mara (22% off their voice at the baseline): rhythm variety 0.48→0.71, sentence length 11.00→15.00
      most changed in: ch.7 The Gate, ch.3 The Road

  words:
    Two                          612→655 (+43)
```

- A finding is **by your edits** when its paragraph is in the change set
  (removed paragraphs included); otherwise it is **elsewhere**: a ripple, or a
  reader that changed its mind.
- **Threads** are LECTOR's: those still open at the end of the read now but
  not at the baseline (opened), and the reverse (closed).
- **Voices**: a mark records each character's CHORUS voice (the six axes
  `chorus report` measures). A voice that moved by 15% or more (RMS of the
  relative change per axis) is listed with the axes that moved most, and the
  changed chapters whose dialogue for that character is furthest from the old
  voice. Only characters with enough dialogue to compare take part.
- `--fail-on-introduced <error|warn|info>` exits 1 when anything at or above
  that severity was introduced, beside `research --check` and `language
  scan-manuscript` in a pre-push hook.

What the baseline knows:

| Since | Findings | Threads, voices |
|---|---|---|
| a milestone marked with 3.27+ | ✓ | ✓ |
| a milestone marked before 3.27 | ✓ | — |
| `last-run` | ✓ (from 3.27's `inkhaven edit` / Ctrl+V Shift+R) | — |
| a date or git ref | from the latest milestone at or before it | from that milestone |

The CHRONICLE dashboard (`Ctrl+B Shift+U`) shows the same report against the
latest milestone; **Enter** on an introduced or cleared row jumps to its
paragraph. Opening it now also measures the voices, so it takes a moment longer
on a long book.

---

## In the editor

**`Ctrl+B Shift+U`** opens the CHRONICLE dashboard: the trend since your last
milestone and the regression report (introduced and cleared, by your edits or
elsewhere; threads; voices).

| Key | Action |
| --- | ------ |
| `↑ ↓`  | scroll |
| `⏎`    | jump to an introduced or cleared finding's paragraph |
| `m`    | mark this draft now (labelled by today's date — rename via the CLI) |
| `Esc`  | close |

---

## From a script

```
ink.chronicle.marks  ( -- list )  { label, ts, book, findings, errors, warnings, infos }
ink.chronicle.trend  ( -- dict )  { marked, since, headline, categories, cleared, introduced, persisted }
ink.chronicle.check  ( -- dict )  { baseline, cleared, introduced, introduced_errors, clean }
ink.changes          ( since -- dict )  { since, basis, exact, added, edited, removed, moved, chapters }
```

`ink.changes` takes the same values as `inkhaven changes --since`; `""` means
the default baseline.

Read-only — **marking is not exposed** (it writes a milestone; scripts read the
history, they don't stamp it). `check.clean` is `true` when your latest edits
introduced **no error-severity** finding since the last mark — a pre-submit /
pre-commit gate. With no milestone yet, `check` is vacuously clean and `trend` is
`{marked: false}`.

---

## Multilingual

Inherited. The metrics and finding messages already key off the project language;
the trend itself is language-agnostic counts, and every finding keeps its `source`.

---

## What it is not

- Not a new reader — it snapshots the readers you already have.
- Not a git tool — it never creates or lists tags; a milestone is an explicit
  `chronicle mark`, the same shape as a paragraph snapshot.
- Not an auto-capture daemon — marks are deliberate (a draft is a decision).
- Not a corrector — the introduced list *points*; the `Ctrl+V Shift+R` Editorial
  Pass is where you act.
