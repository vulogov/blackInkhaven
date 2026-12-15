# 31 — Story timeline

Inkhaven 1.2.6 adds **events** — first-class story-time
metadata layered over the existing paragraph hierarchy. With
the timeline enabled you can:

- Assign every scene-worthy paragraph a calendar moment
  (sols, gregorian, or a custom calendar with named months).
- View the book as a horizontal swim lane with one row per
  POV / track.
- Drill into a subtree (chapter / subchapter) to see only
  events visible from that scope.
- Run the timeline critique for orphan events and
  fuzzy-precision overlaps (1.3.31+; travel-time, date, and
  pacing concerns moved to the fact-checker and Socratic reader
  — see [Tutorial 81](81-timeline-critique-migration.md)).
- Drive everything from `inkhaven event` on the CLI or
  `ink.event.*` from Bund scripts.

The feature ships across four phases — this tutorial walks
the whole surface end to end.

## Enabling the timeline

The feature is **off by default** so existing projects upgrade
without surprise. Add a `timeline:` block to `inkhaven.hjson`:

```hjson
timeline: {
  enabled: true
  default_track: "main"

  # Three preset shapes. Pick one, OR pick `custom` and
  # define the units array yourself.
  calendar: {
    preset: "gregorian"
  }
}
```

Three calendar presets ship in 1.2.6:

| Preset       | Use case                                  | Display format    |
|--------------|-------------------------------------------|--------------------|
| `gregorian`  | Real-world dates                          | `Y.M.D` (`2026.5.20`) |
| `sols`       | Single-unit "days since day zero"         | `Sol N` (`Sol 142`) |
| `custom`     | Anything else (fantasy / sci-fi calendars) | User-defined        |

### Custom calendar — Aerin Saga example

A custom block specifies the unit stack base-first. Months
can be **named or numeric**.

```hjson
timeline: {
  enabled: true
  default_track: "main"

  calendar: {
    preset: "custom"
    base_unit: "day"

    # Unit stack. First entry is the base (one tick = one
    # of these); each subsequent entry's per_parent is "how
    # many of the level below stack into one of me".
    units: [
      { name: "day",   names: [] }
      { name: "month", per_parent: 30,
        names: ["Frostmoon", "Snowfall", "Greenstart",
                "Bloomtide", "Highsun",  "Goldfall",
                "Mistwane",  "Stormrise","Coldgate",
                "Longnight", "Hearthlit","Yearfall"] }
      { name: "year",  per_parent: 12, names: [] }
    ]

    # Seasons (used by `Precision::Season` fuzz windows).
    seasons: [
      { name: "winter", start_month: 1,  span_months: 3 }
      { name: "spring", start_month: 4,  span_months: 3 }
      { name: "summer", start_month: 7,  span_months: 3 }
      { name: "autumn", start_month: 10, span_months: 3 }
    ]

    epoch_label:        "A"      # "1A.3.15" = First Age year 1
    epoch_before_label: "BA"     # negative years
    display_format:     "{year}{epoch_label}.{month}.{day}"
  }
}
```

**Empty `names` = numeric form**: the formatter falls back
to a bare number when no name is configured. So `month` with
no names renders as `1.3.15` instead of `1A.Greenstart.15`.

## Calendar arithmetic — one i64 under the hood

A `TimelinePoint` is a signed `i64` count of "ticks since
epoch". Negative for prequels. The calendar config converts
ticks ↔ human strings on display / parse.

Parser shapes (custom Aerin example):

| Input        | Parsed precision | Ticks |
|--------------|-------------------|-------|
| `1A`         | Year              | 0     |
| `1A.3`       | Month             | 60    |
| `1A.Frost`   | Month (prefix matches `Frostmoon`) | 0 |
| `1A.spring`  | Season            | 90    |
| `1A.3.15`    | Day               | 74    |
| `-1BA`       | Year              | -360  |
| `Founding`   | Day (alias)       | 0     |

Precision matters for the AI critique — `1A.spring` becomes
a 90-day window the critique can collide against other
season-precision events. `1A.3.15` is exact: a one-day
window.

## CLI — `inkhaven event …`

Four subcommands cover the lifecycle (plus `critique`,
`link-character` and `link-place`, described below):

```bash
# Create an event.
inkhaven event add "Storm" \
  --start "1A.2.3" --end "1A.2.5" \
  --track main --book-name "Aerin Saga"

# Optional --precision overrides the parser's inference.
inkhaven event add "Spring of Rain" \
  --start "1A.spring" --precision season \
  --book-name "Aerin Saga"

# Chronological listing across the project.
inkhaven event list
inkhaven event list --book-name "Aerin Saga" --track main

# Print one event by slug-path.
inkhaven event show aerin-saga/timeline/storm

# 3.22 — change timing or track in place. Pass any subset; the
# rest is kept. A new --start without --precision re-infers the
# precision from its shape, exactly as `add` does.
inkhaven event set aerin-saga/timeline/storm --end "1A.2.6"
inkhaven event set aerin-saga/timeline/storm --start "1A.3" --track side
inkhaven event set aerin-saga/timeline/storm --clear-end --clear-track
```

`event set` refuses an end before the start, an unknown
precision, a path that is not an event, and a call with nothing
to change. The paragraph body, links and tags are untouched,
and the orphan tag is reconciled afterwards.

Sample output:

```
           1A.1.1 ◌  Birth of Aerin                          track=main  path=aerin-saga/timeline/birth-of-aerin
       1A.2.3–2.5 ─  Storm                                   track=main  path=aerin-saga/timeline/storm
           1A.2.8 ●  Marketplace scene                       track=main  path=aerin-saga/timeline/marketplace-scene
```

| Glyph | Meaning |
|-------|---------|
| `●`   | Instant event (no `end_ticks`). |
| `─`   | Duration event (`end_ticks` set). |
| `◌`   | Orphan — no `linked_paragraphs`, no characters, no places. |

## The Timeline chapter — lazy + per-book

The first time you add an event under a book, a new
`Timeline` chapter materialises inside that book with
`system_tag: "book_timeline"`:

```
Aerin Saga/
├── Chapter 1/
├── Chapter 2/
└── Timeline/                ← lazily created on first event add
    ├── Birth of Aerin       ← event paragraph (Node.event = Some(...))
    ├── Storm
    └── Marketplace scene
```

The chapter survives F2-rename — the system tag is the
identifier the timeline pipeline looks up, not the title.
Subsequent events under the same book go into the same chapter.
Different books get their own.

## TUI — Ctrl+V e (event picker)

`Ctrl+V e` opens a vertical chronological picker:

```
┌── Events · 23 events · track filter: all ───────────────────┐
│  1A.1.1     ●  Birth of Aerin                main           │
│  1A.1.3     ─  Flight from Highkeep         Aerin POV       │
│  1A.2.5–2.7 ─  Storm of Year 1              main            │
│  1A.2.8     ●  Marketplace scene            main            │
│  1A.4.spr   ◌  Lost map encounter (orphan)  main            │
│  …                                                           │
│   ↑↓ select · Enter opens · t cycles tracks · Esc closes    │
└──────────────────────────────────────────────────────────────┘
```

| Chord | Effect |
|-------|--------|
| `↑` / `↓` / `Home` / `End` | Move cursor. |
| `t` / `T`           | Cycle the track filter (None → first track → … → None). |
| `Enter`             | Load the event paragraph in the editor. |
| `Esc`               | Close. |

The picker is a chronological snapshot built at open time —
re-open to refresh.

## TUI — Ctrl+V Shift+T (swim-lane view)

The headline UI. `Ctrl+V Shift+T` opens at the **current paragraph's
nearest scope** (Subchapter → Chapter → Book) and renders one
row per track:

```
┌── Timeline · Aerin Saga ▸ Chapter 4 ▸ The Marketplace · 7 events · zoom 1.00× ──┐
│              1A.2                            1A.3                                │
│        J F M A M J J A S O N D | J F M A M J J A S O N D                        │
│ main:                ●─────●         ●                                           │
│                      Storm           Meet                                         │
│ Aerin POV:                ●                       ●─●                            │
│                           Flight                  Trial                          │
│ orphan:                                  ◌                                       │
└──────────────────────────────────────────────────────────────────────────────────┘
  ←/→ scroll · +/- zoom · 0 reset · Home/End jump · u/d/b/p scope ·
  Tab track · Enter open · n new · y/Y/Ctrl+Y critique · Esc close
```

### Scroll + zoom

| Chord            | Effect |
|------------------|--------|
| `←` / `→`        | Scroll by ~10 cells. |
| `PgUp` / `PgDn`  | Page by ~60 cells. |
| `+` / `=`        | Zoom in (0.66× ticks per cell). |
| `-` / `_`        | Zoom out (1.5× ticks per cell). |
| `0`              | Reset zoom to 1.00×. |
| `Home` / `End`   | Jump to first / last event in the visible set. |

Zoom preserves the cursor's screen column — zooming in feels
like drilling into a specific event rather than jumping to
the start of the row.

### Scope navigation

| Chord            | Scope change |
|------------------|--------------|
| `u` / `U`        | Up-scope (subchapter → chapter → book). |
| `d` / `D`        | Open a small descent picker listing immediate child scopes with event counts. |
| `b` / `B`        | Jump straight to book scope. |
| `p` / `P`        | Toggle project overlay — every user book in the current pane. Track labels prefix with book slug. |

The descent picker shows the per-child event count so you
can see where the events are dense before drilling in:

```
┌── Descend into … ────────────────────────────────────────────┐
│ →    ●  Chapter 1                                4 events    │
│         Chapter 2                                7 events    │
│      ◌  Chapter 3                                0 events    │
│      ●  Chapter 4                               12 events    │
│      ●  Timeline (system)                       23 events    │
│   ↑↓ select · Enter descends · Esc returns to same scope     │
└──────────────────────────────────────────────────────────────┘
```

**Event filter rule**: at book scope every event shows; at
sub-book scope an event appears iff itself OR any of its
`linked_paragraphs` is a descendant of the scope. So a Storm
event linked to a scene in Chapter 4 appears when you scope
into Chapter 4 — even though the event itself lives in the
book's Timeline chapter.

### Interactions

| Chord    | Effect |
|----------|--------|
| `Tab`    | Cycle the highlighted track. None → first → … → None. |
| `Enter`  | Open the event closest to the cursor (prefers the highlighted track). Closes the modal, lands you on the event paragraph in the editor. |
| `n` / `N`| Pop a one-line title prompt; on Enter creates a new event at the cursor's tick with the current track highlight. |

## TUI — timeline critique

> **Refactored in 1.3.31 (RFC TIMELINE-2-INTEGRATION).** The old
> critique ran a five-item AI audit and streamed prose into the
> AI pane. Four of those items moved to systems that do them
> better — travel-time / co-location → the world fact-checker
> (`travel_time` / `co_location`), paragraph-date mismatches →
> `date_coherence`, pacing → INNER_SOCRATES `temporal_density`.
> What remains is the genuinely **timeline-internal** specialty,
> now structured and emitted to the **Output pane**. See
> [Tutorial 81 — Migrating the timeline critique](81-timeline-critique-migration.md).

Three chords inside the swim-lane view (plus `F12`) run the two
retained, pattern-based checks over a **scope**:

| Chord            | Scope of events          | Tracks               |
|------------------|---------------------------|-----------------------|
| `y`              | Current view scope        | Highlighted track only |
| `Y`              | Current view scope        | All tracks           |
| `Ctrl+Y`         | **Book scope** (widens)   | All tracks           |
| `F12`            | **Whole project**         | All tracks           |

The two checks:

- **Orphan events** (`⊘`) — events linked to nothing (no
  paragraphs, characters, or places). Severity grades by
  significance (precision concreteness × title richness × track
  activity) and staleness, so a detailed long-orphaned event is a
  contradiction while a fresh stub is a passing note.
- **Fuzzy-precision overlap** (`⧉`) — `season` / `month`-precision
  events whose fuzz windows collide *suspiciously* (same track,
  shared character or place). Three-plus mutually overlapping
  events emit one **cluster** finding rather than pairwise noise.

Findings land in the Output pane (`Ctrl+B Tab` to view) alongside
fact-check and Socratic findings — same severity model, `Enter`
to jump to the event, `a` to ask the AI, `d` to dismiss. Text is
localized to the project's working language (EN/RU/ES/FR/DE).

Tune it under `timeline.critique` in `inkhaven.hjson`
(per-category `enabled`, `min_significance`, `min_suspicion`,
`cluster_min_size`, optional LLM `elaboration`).

From the CLI: `inkhaven event critique [--track T | --book-name B]`
prints the same findings (with optional LLM elaboration). The
deprecated original behaviour survives as
`inkhaven event critique --legacy`; `--migration-check` and
`--diff` show where the removed categories went.

## Bund stdlib — `ink.event.*`

Seven words (1.2.6+):

```bund
                              ink.event.list             ( -- list )
                              ink.event.list_orphans     ( -- list )
"Aerin Saga" "Storm" "1A.2.3" ink.event.add              ( book title spec -- uuid )
event-id "1A.2.5"             ink.event.set_end          ( uuid spec -- )
event-id "season"             ink.event.set_precision    ( uuid prec -- )
event-id "main"               ink.event.set_track        ( uuid track -- )
event-id "aerin-saga/ch4/storm-scene" ink.event.link_paragraph ( uuid path -- )
```

Each `list` / `list_orphans` returns a list of hashes with
`id`, `title`, `slug`, `path`, `start_ticks`, `end_ticks`
(NODATA when instant), `precision`, `track` (NODATA when
default), `is_orphan`, `linked_paragraphs`, `characters`,
`places`.

Five critique words (1.3.31+, read-only):

```bund
ink.event.critique.orphan_check        ( -- list )  orphan finding dicts
ink.event.critique.fuzzy_overlap_check ( -- list )  overlap finding dicts
ink.event.critique.run                 ( -- dict )  { orphans overlaps total }
ink.event.critique.config              ( -- dict )  enabled flags + thresholds
ink.event.critique.custom              ( -- list )  RESERVED (empty list today)
```

Policy: reads under `store_read` (default-allowed). All
mutations under `store_write` (default-denied — opt in via
`scripting.enabled_categories`).

## Bund hooks

Two timeline-specific hooks fire automatically:

| Hook                                | When |
|-------------------------------------|------|
| `hook.on_event_added ( uuid -- )`   | Every successful add — CLI, TUI `n` chord, and `ink.event.add`. |
| `hook.on_event_orphaned ( uuid -- )` | When an event transitions linked → orphan. Catches deletes (via the 1.2.6 AC scrub) automatically. |

Example — when an event lands, auto-add a status tag:

```hjson
scripting: {
  bootstrap: '''
    "hook.on_event_added" {
      // ( uuid -- )
      // Need to convert UUID → path for ink.tag.add.
      dup ink.node.get "path" get
      "new-event"
      ink.tag.add
    } register
  '''
}
```

Hook stdout (print/println) is drained at fire time and
surfaced via `tracing::info!(target: "inkhaven::hook::out")` —
so it lands in the project's `.inkhaven.log` from the TUI and
on stderr from the CLI.

## Orphans

An event with NO linked_paragraphs AND no characters AND no
places is auto-tagged `orphan` by the reconciler. The tag
sync runs on every metadata write that touches an event:

- Add an event → no links yet → tagged orphan.
- Link a paragraph via `Ctrl+V A` (`view.add_link` — opens
  link-pick mode in the tree; pick the manuscript paragraph
  where the event happens, Enter to confirm) or
  `ink.event.link_paragraph` → tag removed.
- Delete the only linked paragraph → orphan tag returns;
  `hook.on_event_orphaned` fires.

Opening an orphan event in the editor (Enter on it from the
timeline / picker / tree) lands a one-line hint on the status
bar:

```
orphan event — Ctrl+V A to link a manuscript paragraph (target).
Saving the link drops [ORPHAN].
```

So the chord-to-fix is always one keystroke away from where the
event opened.

Orphans render with the `◌` glyph everywhere (CLI list, picker,
swim lanes). They're not errors — they're a soft signal that
the event might want a scene attached.

## Configuration reference

```hjson
timeline: {
  enabled: true
  default_track: "main"

  calendar: {
    # Pick one of the three flavours:
    preset: "gregorian"   # or "sols" or "custom"

    # When preset = "custom" the rest is required.
    base_unit: "day"
    units: [ ... ]
    seasons: [ ... ]
    epoch_label: "..."
    epoch_before_label: "..."
    display_format: "..."
    parse_aliases: [ { match: "Founding", ticks: 0 } ]
  }

  display: {
    show_orphans: true            # orphan row at the bottom of swim lanes
    swim_lane_max_rows: 12        # truncate beyond this
    default_zoom: 1.0
  }
}
```

## 1.2.7 polish

The 1.2.7 cycle layered six refinements on top of the 1.2.6
swim-lane base. None change the underlying data model — every
new chord works on the same calendar / event / track shape.

### Tree-style Tab / Enter navigation

The 1.2.6 swim lanes had a single Tab-cycle through tracks. The
1.2.7 model mirrors the **tree pane**: two focus levels, with
Enter descending and Esc / Backspace popping back up.

```
Focus = Track          ←  default on open
  Tab           cycle highlighted track
  Shift+Tab     reverse cycle
  Enter         expand the track (sub-rows show events as text)
                + drop focus into Event mode

Focus = Event
  Tab           cycle events of the expanded track in time order
  Shift+Tab     reverse cycle
  Enter         open the linked-paragraphs picker for the focused
                event (the LinkPicker modal, same one Ctrl+V L
                surfaces on a paragraph)
  Esc / Backspace   pop back to Track focus
```

The status bar shows the active focus level so you always know
which Tab you're cycling.

### Track collapse

`Space` on a focused track collapses it to a single header row
(`▸ track-name · 12 events`) and re-expands the same row.
Glyphs:

```
▾ main · 8 events            ←  expanded swim lane
▸ flashback · 3 events       ←  collapsed header
```

Collapsed state is **per-book persistent** — the next time you
open the timeline for the same book you get the same collapsed
set, the same expanded track, the same zoom + scroll + cursor
tick. State lives in `.session.json` under `timeline_views`.

### Up / Down event selection

In the 1.2.6 model `↑` / `↓` walked the cursor to the previous /
next event by start-tick. In 1.2.7 they additionally **select**
the event by id: every cell carrying that event id renders in
the selection colour, and the viewport auto-pans so both
`start_ticks` and `end_ticks` are visible.

This matters most for **duration events** (events that span
multiple cells). Picking one shows the whole span — start, body,
end — at once, even if the body extended off the right edge of
the visible window.

### Grid stripes

Every Nth column gets a faint dotted backdrop, so the eye has
something to register at when zoomed all the way out. The N
follows the visible time span:

```
zoom > 1 day / cell        stripes every 7 cells (~weeks)
zoom > 1 month / cell      stripes every 12 cells (~years)
zoom < 1 day / cell        stripes every 24 cells (~days at hour scale)
```

The stripe colour comes from `theme.modal_subtle` — see
[`11-theming.md`](11-theming.md).

### F12 full-project critique

Inside the swim-lane view, `F12` runs the refactored timeline
critique (orphan + fuzzy-overlap) over **every event in the
project** — the widest scope, opt-in via the direct chord.
Like the `y` / `Y` / `Ctrl+Y` chords it emits structured
findings to the Output pane (see *TUI — timeline critique*
above), not streaming prose to the AI pane.

### Quick-event from selection (any pane)

`Ctrl+V Shift+E` adds a calendar event from any context. The
new ergonomics:

- **In the editor** with text selected: the selection becomes
  the event title. The prompt pre-fills with it.
- **In the tree pane** on a paragraph row: the paragraph's
  title pre-fills.
- **Inside the timeline view**: identical to the old `n` chord
  in 1.2.6 — anchors the event at the cursor tick.

This means the most common flow ("I'm writing a scene and want
to drop the event on the timeline") is two chords: select the
scene's anchor sentence, hit `Ctrl+V Shift+E`, type the date,
done.

### F8 from any pane

`F8` (the typst-diagnostics list modal) previously required
editor focus. In 1.2.7 it works from any pane, opening on the
most-recently-active paragraph's diagnostics. Useful when
you're navigating the tree and want to jump to a known error.

### Book-slug prefix in project overlay

When the project overlay is on (`p` chord in the timeline
view, cross-book mode), track names get a book-slug prefix:

```
aerin-saga/main
aerin-saga/flashback
khaal-arc/main
khaal-arc/back-story
```

So two tracks named "main" across different books no longer
overlap into one ambiguous row.

## Recap

- **HJSON gate**: `timeline.enabled: true` + a calendar preset.
- **CLI**: `inkhaven event add/list/show`.
- **TUI**: `Ctrl+V e` (picker) · `Ctrl+V Shift+T` (swim lanes).
- **Swim lanes**: Tab / Shift+Tab track cycle · Enter expand or
  pick linked ¶ · Space collapse · ↑/↓ event-select with span
  highlight · u/d/b/p scope nav · `n` new event · F12 full
  critique.
- **AI critique**: `y` track · `Y` scope · `Ctrl+Y` book-wide ·
  `F12` book-wide (alternative chord, same payload).
- **Quick event**: `Ctrl+V Shift+E` from any pane, selection-aware.
- **Bund**: 7 `ink.event.*` words + `hook.on_event_added` +
  `hook.on_event_orphaned`.
- **Orphans**: auto-tagged when an event has no outbound
  links; surfaced via `◌` glyphs across every UI.
- **Session-restored** (1.2.7+): collapsed tracks, expanded
  track, zoom, scroll, cursor tick — all per-book.
