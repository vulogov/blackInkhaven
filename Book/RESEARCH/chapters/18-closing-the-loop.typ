#import "../design.typ": *

#chapter(number: 18, title: "The Manuscript Cites Its Facts")

Every chapter so far has moved facts *into* the corpus — asked, searched, imported,
cross-checked, upgraded, composed. The Facts book grew; the manuscript did not know.
A paragraph could lean on a fact you spent an afternoon grounding and carry no record
of it, and a fact could sit in the tree for a year with nothing in the book resting on
it. The loop was open at exactly the point that matters: between what you *know* and
what you *wrote*.

This chapter closes it. A manuscript paragraph can now *cite* a fact, and once it does
the corpus can answer the two questions that matter while you write — *what does this
paragraph rest on?* and *what have I asserted that rests on nothing?* — and a handful
of questions that follow from those: who uses this fact, which citations have drifted,
what should I research next, what does the corpus know about this name. None of it
edits your prose. All of it is one small relation, recorded and read.

#cite_loop()

#section("A paragraph cites a fact")

You are in the writing TUI, in the editor, inside a paragraph that asserts something
borrowed — *In 1821 the harbor froze for six weeks*. Press `Ctrl+V @`. That chord has
always opened the *cite picker* over the Sources book, the list of bibliographic
entries whose `@key` it types at the cursor. Press `Tab` and the list flips to the
Facts book:

#screen(caption: "Ctrl+V @ then Tab — the cite picker on the Facts book")[```
╭──────────────────────────────────────────────────────────╮
│ Facts behind this paragraph (4/4) · Tab → Sources        │
├──────────────────────────────────────────────────────────┤
│ ▸ ★ ◆ The harbor froze in the winter of 1821 for six…    │
│       [web] facts/harbor/harbor-freeze                   │
│   ★ ◆ Mara's ledger runs 1819–1826 and records every…    │
│       [archive] facts/harbor/maras-ledger                │
│     ◆ The quay stones were quarried upriver.             │
│       [model] facts/harbor/quay-stones                   │
│     ◆ The spring thaw reopened the channel each April.   │
│       [manual] facts/harbor/spring-thaw                  │
├──────────────────────────────────────────────────────────┤
│ ↑↓ select · Enter cites the fact · Tab sources · Esc     │
╰──────────────────────────────────────────────────────────╯
```]

Every fact in the book is listed: its first line after the `◆`, then its origin and
its path. The ones that share words with the paragraph you are writing are marked
`★` and float to the top, so the fact you want is usually under the cursor. Type to filter. Press
`Enter`, and the link is recorded.

What is *not* done is as deliberate as what is. Nothing is typed into your paragraph —
a fact is not a bibliographic entry, and a citation mark in the prose would be a
decision about style that is yours to make. There is one exception: when the fact's
provenance names an entry in the Sources book (a scholarly fact with a DOI, or an
OpenAlex / arXiv identifier), that entry's `@key` lands at the cursor, so the
bibliography follows the evidence without a second trip. If the project has no
Sources entries at all, the picker opens straight on the facts.

#term("Citation (manuscript)")[
  A recorded relation from a manuscript paragraph to a fact in the Facts book — *this
  prose rests on that claim*. It is one edge in the same store Confront and
  `/contradict` use, and it remembers a fingerprint of the paragraph as it stood when
  you cited. It never changes your text; it lets the corpus and the manuscript answer
  for each other.
]

#section("What does this paragraph rest on?")

With the cursor in a paragraph, `Ctrl+V =` lists the facts behind it in the Output
pane, one row per citation:

#screen(caption: "Ctrl+V = — the facts behind the open paragraph")[```
 Output ─────────────────────────────────────────────────
 ◆ The harbor froze in the winter of 1821 for six weeks.
   · [web] facts/harbor/harbor-freeze
 ◆ Mara's ledger runs 1819–1826 and records every ship
   that wintered. · [archive] facts/harbor/maras-ledger
 ────────────────────────────────────────────────────────
 2 facts behind this paragraph — Output pane, Enter
 jumps to the fact
```]

`Enter` on a row jumps to the fact in the Facts book. The status bar carries the same
answer in two characters: the *facts chip* reads `⚑N ◆n` — `N` facts in the book,
`n` behind the paragraph you are in. A paragraph that makes a claim and shows `◆0` is
the thing to notice.

#section("Who uses this fact?")

The question runs the other way too. In the Research Assistant, select a fact in the
tree and type `/used`, or name it — `/used harbor/harbor-freeze` (the `facts/` prefix
is optional and case does not matter, exactly as in `/fact → path`):

#screen(caption: "/used — the paragraphs that rest on a fact")[```
[/used — 2 paragraphs rest on `facts/harbor/harbor-freeze`]
· harbor-lights/arrival/freeze
    — In 1821 the harbor froze for six weeks, and the…
· harbor-lights/timeline/harbor-freeze
    — [event] Harbor freeze
```]

Each row is the paragraph's path and its first line. The second row is a Timeline
event promoted from this fact (we meet `/event` below); it counts as a user because
it, too, rests on the claim. A fact nobody cites answers plainly — *no paragraph cites
it yet* — which is its own kind of information: either the prose that needs it has not
been written, or the fact was never needed.

#section("What rests on nothing?")

The question that earns the chapter. `/unsupported` walks a scope — a book, a chapter,
or `all` — and lists every paragraph that makes a *checkable claim* and cites no
fact:

#screen(caption: "/unsupported — claims with no fact behind them")[```
[/unsupported — 2 paragraphs in harbor-lights make a claim
 and cite no fact]
· harbor-lights/arrival/stones  1 claim · 0 facts
    "The quay took 1,200 stones, each cut upriver."
· harbor-lights/arrival/ledger  2 claims · 0 facts
    "Mara opened the ledger in 1819 and closed it in 1826."
```]

What counts as a claim is deliberately plain, needs no provider, and runs in an
instant over a whole book:

- a *quantity* — a token that starts with a digit (`40`, `1,200`, `3rd`, `40km`), or
  a spelled-out span of time or distance (*six weeks*, *forty miles*);
- a *date* — a four-digit year on its own, or anchoring a dotted or slashed date
  (`1847.3.12`, `12/03/1847`);
- a *name the project knows* — a Glossary term, a Character, a Place, or a place
  declared in the World file — but *only in a sentence that already carries a
  quantity or a date*. A bare name is not a claim; otherwise every paragraph in a
  novel would flag.

So *Mara walked the quay and said nothing* makes no claim, and *In 1821 the harbor
froze for six weeks* makes two. Headings, comments and code lines are skipped. Each
row shows the path, how many claims the paragraph makes, and the first claim-bearing
sentence, so you can decide at a glance whether it needs a fact or is simply fiction
being fiction.

#term("Claim")[
  A sentence in your prose that a reader could check: it names a quantity, a date, or
  a known name beside one of those. The detector is a shape rule, not a judgement —
  it tells you where a fact *could* stand, and leaves whether one *should* to you.
]

#two_track(
  [Your invented harbor can freeze whenever you like — but if the paragraph says
   *1821* and *six weeks* in a story set against real winters, `/unsupported` is
   asking whether those are yours or borrowed. If borrowed, cite the fact. If yours,
   keep an *undisputed* fact for it (Chapter 11) and cite that — then the paragraph
   is covered, and so is your continuity.],
  [Every unsupported row is a sentence a reviewer can challenge. Work the list from
   the top: cite an existing fact, or send the sentence to research with `/questions`
   below. An argument whose `/unsupported all` comes back empty is one in which every
   number and date can be traced to its source.],
)

#section("The manuscript writes the research agenda")

Chapter 14 taught `--batch`: a file of questions, answered unattended. Until now you
wrote that file by hand. `/questions [scope]` writes it for you, one line per
claim-bearing sentence, each pointed at the Facts chapter that should hold the
answer:

#screen(caption: "/questions — a batch file from the manuscript's own claims")[```
[/questions — 2 questions from `harbor-lights`
 → .inkhaven/questions-harbor-lights.txt]
· Is it true that "The quay took 1,200 stones, each cut
  upriver."?  → facts/harbor-lights/arrival
· Is it true that "Mara opened the ledger in 1819 and
  closed it in 1826."?  → facts/harbor-lights/arrival

Run: inkhaven research --batch
       .inkhaven/questions-harbor-lights.txt
       [--auto-confirm --confidence 0.8]
```]

The `→ facts/<book>/<chapter>` target is the piece that makes the file worth more than
a list. When the batch runner inserts an answer it files the fact *beside the chapter
it supports*, creating that chapter under the Facts book on an `--auto-confirm` run if
it does not exist yet — and saying so. The next `/unsupported` on that chapter then
finds the fact already in place, waiting to be cited. A chapter with no claims is
*nothing to ask*, not an empty file.

The templated question is honest but wooden. From the shell, add `--rewrite` to
`--questions-from` and one provider call per chapter turns the lines into real
questions — *How many stones were laid in the
quay, and where were they quarried?* — keeping every number, date and name, and
keeping the targets. A reply that comes back with the wrong number of lines leaves
that chapter templated rather than guessing which question went missing.

#section("A citation goes stale")

A citation is a claim about a particular paragraph. Edit the paragraph and the claim
may no longer hold: you rewrote *six weeks* as *the whole winter*, or moved the date,
or cut the sentence the fact supported. The link remembers the paragraph's fingerprint
from the moment you cited, and on every save the editor compares. If the text has
moved away, the link is *flagged* — never cut — and one row lands in the Output pane:

#screen(caption: "On save — the editor notices the prose has moved")[```
 Output ─────────────────────────────────────────────────
 ℹ 1 cited fact predates this text — re-cite
   (Ctrl+V @ → Tab) or re-run Confront (Ctrl+V ?)
```]

`Ctrl+V =` now shows *stale since <date>* on the affected rows, and `/stale` — which
Chapter 9 taught as the list of aging `model` / `web` facts — has grown a second half:

#screen(caption: "/stale — aging facts, then the paragraphs whose citations predate them")[```
[/stale — 1 fact(s) older than 90 days · re-verify or
 /upgrade]
· 143d  [web]  facts/harbor/harbor-freeze

[changed paragraphs — 1 citation predates the text it
 supports · re-cite (Ctrl+V @ → Tab) or re-run Confront]
· 2026-12-16  harbor-lights/arrival/freeze
    → facts/harbor/harbor-freeze
    — In 1821 the harbor froze for the whole winter, and…
```]

Clear a flag by re-citing the fact (`Ctrl+V @`, `Tab`, `Enter`), which also refreshes
the fingerprint, or by putting the text back. `inkhaven doctor` counts the flagged
links in its *Research* section.

#callout(label: "Never deleted for you")[
  Staleness is a flag, not a verdict. The tool cannot know whether your rewrite
  broke the dependence on the fact or merely rephrased it; only you can. So a stale
  link stays, visibly, until you re-cite or revert. Nothing you recorded is ever
  removed on your behalf.
]

#term("Stale citation")[
  A paragraph → fact link whose paragraph has changed since the link was made. It
  is flagged on save, listed by `/stale` and `Ctrl+V =`, and cleared by re-citing
  or reverting. The *fact* may be perfectly current; it is the *dependence* that
  needs a second look.
]

#section("A dated fact becomes an event")

Facts with dates in them are events waiting to happen. With the Timeline enabled
(`timeline.enabled: true`), `/event` reads the first date in a fact — a year, or a
dotted date — and creates the event in your book's Timeline chapter through the same
path as `inkhaven event add`, then records an evidence edge from the event back to
the fact:

#screen(caption: "/event — a dated fact promoted to the Timeline")[```
[/event — `Harbor freeze` → Timeline of `Harbor Lights`
 at 1821 (precision year) · from `facts/harbor/harbor-freeze`
 · evidence edge recorded]
```]

`--book`, `--track` and `--start` override the destination book, the track, and the
date. A fact with no readable date is refused, never guessed. Because of the edge, the
event inspector knows where the event came from, and `/used` lists it among the
fact's users — which is how the `[event]` row in the `/used` screen above got there
(the event's path is its paragraph in the Timeline chapter).

#section("Everything the corpus knows about a name")

The last question is the one a reader of your own notes asks most: *what do I have on
Mara?* `/about <name>` takes a Glossary term, a Character, a Place, or a place declared
in the World file, and lists every fact that mentions it — each with its origin and
age — and under each fact the paragraphs and promoted events that rest on it:

#screen(caption: "/about — every fact that mentions a name, and what rests on each")[```
[/about Mara (character) — 2 facts]
(indexed 4 facts first — 3 mentions recorded)
· [archive · 143d] facts/harbor/maras-ledger
    — Mara's ledger runs 1819–1826 and records every ship…
    ↳ harbor-lights/arrival/ledger
        — Mara opened the ledger in 1819 and closed it in 1826.
· [model · 12d] facts/harbor/ledger-sale
    — The ledger was sold at auction in 1840.
    ↳ harbor-lights/timeline/ledger-sale
        — [event] Ledger sale
```]

Mentions are recorded as edges the moment a fact is inserted, by every path — `/fact`,
`--batch`, `--agentic`, `/promote` — so the answer is a lookup, not a scan. Matching is
whole-word, so *harbormaster* is not *Harbor*. A corpus from before this feature is
indexed on the first `/about`, and the reply says so (the second line above). After a
glossary import or a renamed character, `inkhaven research --reindex-mentions` rebuilds
the index.

#section("From the shell, and from Bund")

Every command in this chapter has a headless twin, so the loop can run in a script or
a CI step as well as at the keyboard:

#list(
  [`inkhaven research --cite <paragraph> <fact>` and `--uncite` make and remove a
   link (slug paths or ids; the paragraph must be in a user book, the fact in the
   Facts book).],
  [`inkhaven research --used <fact>` and `inkhaven research --unsupported all` —
   the two reports; add `--json` for scripts.],
  [`inkhaven research --questions-from <scope> [--output FILE] [--rewrite]` — the
   batch file.],
  [`inkhaven research --stale [days]` — both halves of `/stale`.],
  [`inkhaven research --event <fact> [--book B] [--track T] [--start D]`.],
  [`inkhaven research --about <name> [--json]` and `--reindex-mentions`.],
  [`inkhaven doctor` — a *Research* section: facts, paragraph → fact links, flagged
   links, paragraphs with claims and how many cite nothing.],
)

In Bund, `ink.research.used ( fact -- list )` and
`ink.research.unsupported ( scope -- list )` return the same rows as dictionaries,
read-only like the rest of the research words — so a script can fail a build on an
unsupported claim, or list every paragraph that would be orphaned by deleting a fact.

#section("The loop, closed")

Look back at the arc from Chapter 2: *acquire → cross-check → maintain → compose*. It
ran in a circle, but the circle never touched the manuscript — composing produced a
synthesis or an outline you then carried across by hand. Now the manuscript is a node
in the loop. Its paragraphs point at facts; its unsupported claims become the next
batch of research; its edits flag the citations they disturb; its dated facts become
events; its names can be asked about. The corpus knows what the book needs, and the
book knows what it rests on.

That is the whole promise of grounding, finally made mechanical: *never let a borrowed
claim rest on nothing* is no longer a habit you keep by vigilance. It is a question
you can ask — `/unsupported all` — and get an answer.

#recap((
  [`Ctrl+V @` then `Tab` cites a fact from the editor: one recorded link, nothing
   typed unless the fact's provenance names a Sources entry, whose `@key` then lands
   at the cursor.],
  [`Ctrl+V =` lists the facts behind the open paragraph; the facts chip reads
   `⚑N ◆n`. `/used` runs the question the other way, events included.],
  [`/unsupported [scope]` lists the paragraphs that make a *claim* — a quantity, a
   date, or a known name beside one — and cite no fact. Plain, offline, instant.],
  [`/questions [scope]` turns those claims into a `--batch` file whose `→` targets
   file each answer beside the chapter it supports; `--rewrite` makes the questions
   real.],
  [A citation goes *stale* when the paragraph changes: flagged on save, listed by
   `/stale`, cleared by re-citing or reverting — never deleted for you.],
  [`/event` promotes a dated fact to the Timeline with an evidence edge back;
   `/about <name>` lists every fact that mentions a known name and what rests on
   each.],
  [Every command has a shell twin (`--cite`, `--used`, `--unsupported`,
   `--questions-from`, `--stale`, `--event`, `--about`) and the reports are Bund
   words.],
))
