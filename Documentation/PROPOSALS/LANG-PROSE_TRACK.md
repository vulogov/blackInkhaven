# LANG-PROSE — The Language Lives in the Prose (3.26.0 track proposal)

| | |
|---|---|
| **Status** | **Proposed 2026-12-22 for 3.26.0** · phases LP-A … LP-I (LP-H and LP-I added 2026-12-22, which deepen the engine) (**LP-A built 2026-12-22**, `87d70b49`; **LP-B built 2026-12-22**, `a1d94acb`; **LP-C built 2026-12-22**, `e28a6bf6`; **LP-D built 2026-12-22**, `e54cd452`; **LP-E built 2026-12-22**, `2ce75850`; **LP-F built 2026-12-23**, `507414cd`; **LP-G built 2026-12-23**, `3045f65a`; **LP-H built 2026-12-23**, `90bb566c`; **LP-I built 2026-12-23**, `87feaccc`; track complete) · decisions D1–D8 **confirmed 2026-12-22** (all as proposed; D8, one track A–I for 3.26) |
| **Builds on** | LANG-1 (the ConLang suite: phonology, morphology, lexicon, Oracle, writing systems), LANG-2 (varieties, contact), LANG-3 (Tier-1 RBMT + translation memory), LANG-IMPROVE-1 (cached `LanguageModel`, multi-segment rules), LING-1 (the `inkhaven linguistic` companion, the Inner Linguist chat), TIMELINE (calendar, `linked_paragraphs`), RESRCH-ANSWER (`/anachronism` dating) |
| **Theme** | The conlang suite is broad, with 104 `language` verbs, but it lives beside the manuscript, not in it. A conlang word in a chapter is checked only for phonotactics and only when the paragraph already contains a listed word. It cannot be glossed where it stands or typed in its script in the editor. It has no history the Timeline can check, and a passage cannot say which language it is in. The companion's chat says forms it never verifies. LANG-PROSE brings the language into the prose: the word under the cursor explains itself, an impossible inflection is flagged with the nearest real one, a passage carries its language through to the export, a scene dated before a sound change hears the older form, and the Inner Linguist checks what it says. Behind it, the engine itself deepens: rules in features, stress and tone as real phonology, an analyser that reads morphology instead of guessing it, and syntax and translation wide enough for the sentences a novel actually contains. |
| **New runtime crates** | **none**. Everything reuses `conlang::{parse, oracle, model, features, phonology::rewrite, writing::input, diachronic, variety}`, the Timeline `Calendar` and the existing provider path. No network. The LLM is used only in LP-F, which is the companion chat already. |

## Grounding (verified against 3.26.0-dev at `d1e3bb91`)

- **The rewrite engine is string-level.** `PatternAtom` is `Symbol(String) | Boundary`
  (`conlang/types/allophony.rs:32`). A symbol is a declared class or a literal phoneme. `rhs` is
  `Vec<String>` of literal segments. There is no feature matrix, no class-to-class output, no
  optional or repeated atom, and no syllable or morpheme boundary. `apply_ordered` drops
  `optional` rules from every derivation (`phonology/rewrite.rs:27`). A PHOIBLE-style feature
  table already ships (`assets/linguistic/features.tsv`, `conlang::features::{features, value,
  distance}`), but only the analysis verbs read it. The same engine runs allophony, diachronics,
  varieties and tone sandhi, so any improvement reaches all four. `rewrite.rs` has no unit tests
  of its own.
- **The prose Oracle checks phonotactics only.** `oracle::scan_prose_with`
  (`conlang/oracle.rs:224`) runs on a paragraph only if it contains a listed surface form. It
  flags unlisted words that segment entirely into the inventory and break phonotactics, and it
  deliberately leaves morphology to `scan-manuscript`. The editor calls it on save through the
  cached model (`tui/app.rs:19993`). An older uncached path is still at `tui/app.rs:3652`.
- **The analyser exists.** `parse::Analyzer::analyze(phon, surface) -> ParseReport`
  (`conlang/parse.rs:148`) strips affixes back to a listed root and undoes reduplication and
  ablaut by generate-and-test. It is built once per lexicon state (LI-2), and
  `model::cached(store, h, book)` (`conlang/model.rs:401`) returns the shared
  `Arc<LanguageModel>`.
- **The editor reaches the conlang only through the side.**
  - `:<lang>:` opens the dictionary picker (`tui/app.rs:21837`).
  - `Ctrl+B Q` is AI translation, `Ctrl+B D` is RBMT + memory into the Output pane, and
    `Ctrl+B X` is a read-only overview.
  - Romanizing, glossing, glossed-text and script input are CLI-only. `writing::input`
    (greedy longest-match transliteration) is called only from `cli/language/*` and Bund.
- **Words carry an era; rules carry nothing.** `DictionaryEntry.era: Option<String>`
  (`language_entry.rs:65`) is free-form, filtered in `lexicon/mod.rs:82` and printed in the
  dictionary. It is never compared with anything. A `Diachronics` chain (`types/diachronic.rs`)
  is an undated `proto → this language` sequence. A `Variety` has `axis: age` available but no
  dates.
- **The Timeline already dates paragraphs on any calendar.** `research::anachronism::plan`
  builds paragraph and chapter spans from `linked_paragraphs` with `Calendar::year_of`. Only its
  Wikidata stage needs `gregorian` (`real_world_calendar`). A fictional calendar dates scenes
  just as well, and a conlang usually lives in a fictional world.
- **The companion's chat is grounded on retrieval, not the model.** `LinguisticApp` retrieves
  the top `RAG_TOP_N` (6) chunks of the language book (`linguistic/app.rs:318-333`), and its
  system prompt asks the model not to invent forms. Nothing checks the forms it does produce.
  The app never uses `LanguageModel` (0 references); its commands reload through the
  `cli::language::load_*` loaders, and the corpus is cached for the session (`app.rs:618`).
- **Translation ignores what the generator can do.** `syntax::Clause` has `negated`, `negator`,
  `question` and `question_particle` (`conlang/syntax.rs:35-54`). The English analyser's
  `EnglishClause` has no such fields, and `translate::mod.rs:360-367` builds the clause with
  `..Default::default()`, so "I do not see the river" translates as affirmative. Translation
  memory scans every pair on insert (`translate/memory.rs:146-171`).

- **Stress and morphology are narrow.** `StressRule` has only a `primary` placement
  (`types/stress.rs:44`), with five positional rules and no secondary stress, weight or lexical
  exception in the rule; `DictionaryEntry.stress` is a per-word override. `AffixPosition` is
  prefix, suffix, infix or circumfix, and `MorphProcess` adds ablaut and reduplication
  (`types/morphology.rs:18-59`). There is no root-and-pattern (templatic) morphology, and tone
  or stress cannot mark a category. `Analyzer::analyze` glosses only words whose entry declares
  a paradigm, and "scoring against a morphotactic grammar is still to come" (`parse.rs:13`).
- **The syntax is a narrow clause.** `Clause` is subject, verb and an optional object; each
  noun phrase is one noun and at most one adjective. The verb is inflected with an empty feature
  map (`syntax.rs:140`), so it gets no tense, aspect or mood. Alignment is
  `nominative_accusative` or ergative (`syntax.rs:84-92`), and case spellings are a hard-coded
  set (`case_spellings`, `syntax.rs:538`). The literal gloss is English-shaped ("does not …").
  Translation reads English only (`translate/english.rs`: articles, `-s` plurals, leading
  pronouns, one content word per constituent), and it never targets a variety.

## Phases

### LP-A — Rules that speak in features
> **Built 2026-12-22** (`87d70b49`). `types/allophony.rs`: `PatternAtom::{Features, Set, Optional, Repeat,
> Syllable, Morpheme}`, `RhsAtom::{Literal, Set, Features}`, `Direction`, `iterative`, a bracket-aware
> tokenizer. `phonology/rewrite.rs`: `Env` (classes + the phonology), a backtracking context matcher,
> `apply_marked` (morpheme boundaries carried out of band beside the form), `apply_one` / `fires` /
> `variants`, `feature_change` / `lenient_features`. `conlang/rules.rs` (`analyse`, `render_text`);
> `language rules [--chain]`, the companion's `/rules`; variants in `ipa` and `syllabify`;
> `validate::check_mapping`. Deviations: (1) `p t k > b d g` already meant a **sequence** (LI-4), so the
> position-by-position mapping is written `{p t k} > {b d g}` or between two equal-size classes
> (`Vl > Vd`); (2) a feature change with no inventory target is a `language doctor` **warning** and the
> segment stays as it was, not a load error — a rule like `[-voice] > [+voice]` is routinely partial
> (no /z/ for /s/); (3) `( )`, `*`, `$` and `+` are context-only (the target takes segments, classes,
> sets and feature matrices); (4) paradigm assembly now re-segments the surface from the carried
> boundaries, so a cell whose allophony inserts or deletes a segment keeps its morpheme breakdown
> (before, any length change emptied it); (5) the rule report's counter-feeding is the opacity test —
> a rule whose conditions hold on the surface, blamed on the first later rule after which they began
> to hold — and counter-bleeding is not reported.
- **Feature atoms.** `[+voice -son]` and `[-cons +high]` match any phoneme whose
  `features.tsv` row agrees. A class name and a literal still work, and every existing rule
  string parses unchanged.
- **Class-to-class outputs.** `p t k > b d g / V _ V` maps by position. `[-voice] > [+voice]`
  maps each segment to the inventory phoneme that differs only in the named features
  (`features::differing_features`). A rule with no such phoneme is an error at load time, not
  a silent no-op.
- **New atoms:**
  - `(C)` optional and `C*` repeated in contexts.
  - `$` syllable boundary, resolved through `phonology::syllable`.
  - `+` morpheme boundary, carried by `morphology::paradigm` as an invisible segment and
    stripped from the surface.
  - `{a, e}` alternation.
- **Direction and iteration.** `direction: rtl` and `iterative: true` per rule, defaulting to
  today's single left-to-right pass.
- **Optional rules become variants.** The canonical surface stays as today. `/syllabify`,
  `language ipa`, the hover gloss (LP-B) and the dictionary list `variants:` produced by
  optional rules, so an optional rule is no longer invisible.
- **Rule-interaction report.** `inkhaven language rules [--chain allophony|diachronics|<variety>]
  [--json]` runs the chain over the whole lexicon. For each rule it reports how many words it
  touched, and which pairs **feed** (one rule creates the input of a later rule), **bleed**
  (one destroys it), or **counter-feed** (the order hides a would-be input). It also lists the
  rules that never fire. The companion gets `/rules`.
- **Tests.** `rewrite.rs` gets its own suite: features, mappings, boundaries, RTL, iteration,
  the 64× cap, and every SPE example in the module doc.

### LP-B — The word under the cursor explains itself
- **The hover gloss.** A chord on a word in the manuscript (D5) resolves it against every
  language book in the project and shows a card. For a listed word the card holds its entry
  (gloss, part of speech, era, etymology), its romanization and script form, and its IPA with
  stress and the LP-A variants. For an inflected word, `Analyzer::analyze` gives the root, the
  paradigm cell (`3SG.PST`) and a Leipzig gloss line. For an unlisted word the card shows the
  phonotactic verdict. The card follows the fact card's pattern: `Enter` opens the entry in the
  Language book, `p` shows the full paradigm, `Esc` closes.
- **Gloss a passage.** The same chord on a selection builds an aligned interlinear block for
  the whole passage: surface, segmentation, gloss, and a free line left empty. It goes to the
  Output pane, and `i` inserts it under the paragraph as a `para:igt` block that `igt.rs`
  already renders.
- **Disambiguation.** A word in two language books shows both. A word that is also a common
  word in the project's working language is shown only when the paragraph is a conlang context
  (LP-D tag, or the existing listed-word guard).

> **Built 2026-12-22** (`a1d94acb`). `conlang/hover.rs`: `FormIndex` (every headword, `inflection`
> form and paradigm cell, keeping every reading; cached on the `LanguageModel` as `forms()`),
> `explain` → `WordCard` (readings from the forms, then the parser; pronunciation with stress and
> the LP-A variants; romanization; script; phonotactic verdict; the paradigm), `gloss_passage`,
> `igt_block`. `tui/app/gloss_card.rs`: `Ctrl+B ;` (`conlang.gloss`, editor scope, free in
> `KEYBINDING.md` as D5 required), `Modal::GlossCard`, the `conlang_igt` Output kind, and the
> `para:igt` structural subtype (`≋`). Probe: `tui::app::gloss_probe`. Deviations: (1) the
> disambiguation guard applies to **unlisted** words only. A listed word is always shown, because
> the chord is an explicit request, and the project has no working-language lexicon to test
> "common word" against. (2) `para:igt` is a new structural subtype: `igt.rs` rendered text but
> no block existed. Its body is a `// igt: <language>` comment plus a raw text block, so Typst
> keeps the columns. (3) `p` is the paradigm, so the previous language is `←` / `Shift+Tab`; `n` /
> `Tab` go forward. (4) The passage picks the language that recognises the most words and names
> the others on the status line.

### LP-C — An impossible inflection is flagged
- **Morphology on save.** `scan_prose_with` gains a second level. A word whose root resolves
  (`Analyzer`) but whose affix sequence no paradigm cell produces, or which carries the wrong
  ablaut grade or reduplication, is flagged *not a form of `<root>`*, with the nearest valid
  form (edit distance over the paradigm's surfaces) and its cell. Under D3, a word with no
  resolvable root stays phonotactics-only, as today.
- **Agreement in prose (opt-in).** In a passage tagged with its language (LP-D), the existing
  `check-agreement` Oracle runs over adjacent head–dependent pairs the analyser can label. Off
  by default (`language.prose_agreement`), because prose word order is free.
- **One path.** The uncached `scan_prose` call at `tui/app.rs:3652` moves onto the cached model,
  so both save paths behave the same.
- **Output rows.** `conlang_form` rows, anchored to the paragraph, open the LP-B card.
  `inkhaven language scan-manuscript` reports the same findings headless and exits 1 on one
  (for a pre-push hook beside `research --check`).

> **Built 2026-12-22** (`e28a6bf6`). `oracle::check_form` is the second level of
> `scan_prose_with`, which now takes the model's `FormIndex` (paradigm cells and
> `inflection` forms are known words, and they anchor the conlang context). Both
> save paths (on save, and the review pass) run on the cached model through one
> emitter, `emit_prose_finding`: phonotactics stay `oracle` rows, impossible
> inflections are `conlang_form` rows (Warning, anchored), and `Enter` opens the
> LP-B card, which carries the same verdict. `scan-manuscript` prints a findings
> section, adds `findings` to `--json`, and exits 1 on one. Deviations:
> 1. **Agreement in prose is deferred to LP-D.** It needs passages tagged with
>    their language, which LP-D brings; `language.prose_agreement` lands there.
> 2. D3 is applied per parse: the word is flagged only when *every* affixed parse
>    reaches a listed root that declares forms; one unjudgeable reading keeps it
>    quiet. A root with no paradigm and no `inflection` map is never judged.
> 3. Ablaut and reduplication need no separate check: the parser reaches them,
>    and a parse that is not one of the root's forms is flagged like any other.
> 4. The nearest form is by edit distance over the root's forms and the bare
>    root; ties go to paradigm order.

### LP-D — A passage knows its language
- **Language spans.** Prose can mark a span as being in a project language (markup under D1).
  The mark is what lets LP-B, LP-C and LP-E skip the guesswork, and it is the end of the
  "listed-word guard" for marked text.
- **Script input in the editor.** While the cursor is inside a marked span, a toggle (D5) types
  through `writing::input` for the span's language, so romanized keystrokes become the script.
  A second toggle displays the span romanized or in script without changing the stored text.
- **The export carries the language.** HTML and EPUB emit `lang` on the span (the language's
  `iso_code`, or a private-use `x-<name>` tag when it has none), so screen readers switch voice
  and hyphenation stays out of the conlang. Typst keeps the span's font from the language's
  writing system. Markdown keeps the markup.
- **Who speaks what.** Spans inside a character's attributed dialogue (`dialogue::attribute`)
  count toward that character's language mix. The Characters roster and `language speakers`
  show it, and a character whose declared proficiency is `none` speaking the language is
  reported once per chapter. This was LANG-2's deferred code-switching, cut to what the prose
  needs.

> **Built 2026-12-22** (`e54cd452`). `conlang::span` is the one parser of
> `#lang("key")[…]` (key = book title or `iso_code`, any case; inline, no blank
> line inside) with the `LangTable`, the Typst expansion and the HTML carrier.
> `oracle::scan_paragraph` runs the prose checks per language over the text
> outside spans (guard on) and over that language's spans (guard off, plus the
> opt-in agreement scan), for the save path, the review pass and
> `scan-manuscript`. The gloss card inside a span asks only its language.
> `typst_to_plain` unwraps spans. `Ctrl+B '` composes script; `Ctrl+B "` is the
> span view. `conlang::speech` gathers the dialogue mix from the dialogue store.
> Deviations:
> 1. **Typst gets an inline expansion, not a defined function.** An
>    `#include`d paragraph file sees no `#let` from `globals.typ`, so the export
>    rewrites each span to `#text(font: (…), fallback: true, hyphenate: false)[…]`
>    (the combined `export typst/pdf`, and a post-pass over the assembled book).
>    The paragraph preview compiles it without the font.
> 2. **The span view is a read-out on the editor's bottom border**, not an
>    in-place swap: replacing characters on screen would break the cursor-to-
>    column mapping. It shows the span's other form while the cursor is inside.
> 3. **Two chords:** `Ctrl+B '` for script input and `Ctrl+B "` for the view
>    (D5 named one chord for both; both checked free in `KEYBINDING.md`).
> 4. **The agreement switch is `oracle.prose_agreement`**, not
>    `language.prose_agreement`: `language` is already the prose-language string.
> 5. **"Proficiency none"** is a character who declares proficiencies but none in
>    the language they are heard speaking (`Level` has no `none`); a character
>    who declares nothing is unprofiled and not judged. The mismatch is a
>    `conlang_speaker` row in the review pass, and a ⚠ line in
>    `language speakers` and the ConLang hub.
> 6. **The mix shows in the ConLang hub** (`Ctrl+B X`) and `language speakers`;
>    the inkhaven TUI has no separate Characters roster view.
> 7. TeX, plain text and the audiobook get the span's inner text.

### LP-E — Linguistic anachronism
- **Dated history.** In the project's Timeline calendar, a diachronic rule and a variety gain
  `since: <year | era>`, and a lexicon entry gains `attested: <year | era>` (with a range for
  `until`). Named eras resolve to year ranges in an `eras` table in the language's Meta block
  (D2), so the existing free-form `era` strings become meaningful without being rewritten.
- **The language at a year.** `language at <year> <word | text>` derives a form as it stood
  then. It applies the diachronic chain only up to the rules whose `since` precedes the year,
  and the same for a variety's changes.
- **The check.** `/anachronism --language` (TUI and `research --anachronism --language`) reuses
  the Timeline dating in `anachronism::plan`, factored so that it does **not** require
  `gregorian`: the Wikidata stage stays gregorian-only, while the language stage runs on any
  calendar. It flags:
  - a word attested after the scene, or one whose era is later;
  - a surface form that already shows a sound change dated after the scene, with the expected
    older form;
  - a variety used before its `since`.
  Allowlist, `#anachronism-ok` and exit codes are shared with `/anachronism`.
- **Speakers by age (light).** A variety with `axis: age` and a `generation` offset gives the
  form an older or younger speaker would use. It is shown in the hover card, not enforced.

> **Built 2026-12-22** (`2ce75850`). `conlang::dating` resolves a year, a range
> or an era name (`Meta/overview` `eras: { name: { from, to } }`); `since` sits
> on `AllophonyRule` (so on diachronic rules and on a variety's changes) and on
> `Variety`, `attested` / `until` on entries. `conlang::history` holds the
> language at a year (`History::form_at`, `rules_at`), the language-stage check
> (`check`) and `by_age`. `research::anachronism::date_scope` is the Timeline
> dating factored out of `plan()` with no calendar gate; `plan()` keeps the
> gregorian gate for the Wikidata stage. `research::anachronism_lang` is the
> language stage (`/anachronism --language`, `research --anachronism --language`).
> `inkhaven language at <lang> <year> <text> [--variety]`. Deviations:
> 1. **`language at` takes the language** (`at <lang> <year> <text>`), and the
>    year may be an era. A word goes back through its proto form: the proto
>    language's lexicon (each proto entry run through the full chain), else the
>    first `*form` of the entry's etymology. Without either, it is not derived.
> 2. **Undated rules count as already in effect**; only a rule whose `since` is
>    after the year is held back.
> 3. **A variety in prose** is a span keyed `#lang("kel/lowland")[…]`, or a word
>    only that variety's `lexicon` has. `span::split_key` reads the key.
> 4. **The sound-change hit is reported on the root** (an inflected form names
>    its root's change and older root); `language at` re-inflects the older root
>    by the same paradigm cell.
> 5. **An entry's era dates only its start**; the era's end is not read as
>    `until` (a word of one age may outlive it).
> 6. The language stage has no TUI Output rows of its own: like `/anachronism`
>    it reports into the research chat, and headless it exits 1 on a hit.

### LP-F — The Inner Linguist checks what it says
- **Structured grounding.** The companion's chat receives a compact summary of the cached model
  for the current language: inventory and classes, phonotactic constraints, stress rule,
  paradigm cells with one example each, word order and alignment, and the rules by name. The
  RAG chunks come after it. The size is capped (D4), and the cap is shown in the plan line.
- **Verify every proposed form.** Each conlang word the reply contains (a token that segments
  into the inventory or that the reply marks with `*…*` or a gloss line) goes through
  `Analyzer::analyze` and `oracle::check_word`. A failing form is marked inline, `⚠ not a valid
  form: …`, with the finding. Under D4 the companion may also send a single repair turn that
  feeds the findings back.
- **The companion on the cached model.** Every companion command reads `model::cached`. The
  corpus cache is invalidated by the book stamp, so it can no longer go stale mid-session.
- **Parity where it counts.** Companion commands `/paradigm`, `/gloss`, `/syllabify`,
  `/romanize`, `/sentence`, `/harmony`, `/distribution`, `/sketch`, `/rules` (LP-A) and `/at
  <year>` (LP-E), each a thin call into the existing CLI function, rendered in the Preview pane.

> **Built 2026-12-23** (`507414cd`). `linguistic::grounding` holds the capped
> summary (`GROUNDING_CAP` 4,000 chars; the status line shows size, cap and
> passage count), `verify` / `mark` / `repair_prompt`. The companion verifies a
> finished turn in `poll_async` and sends at most one repair (`repair_turn`
> marks it). Every companion command reads `model::cached` through
> `lang_model`, which reloads the hierarchy first; the corpus cache is keyed by
> the language book's `ModelStamp`. The Preview-pane commands run the CLI
> handlers themselves: `cli::language::capture` points their `open_lang_book` at
> the companion's store and collects what they print (`out!` / `outn!` replace
> `println!` / `eprintln!` in those handlers, so the CLI output is unchanged).
> Deviations:
> 1. **A coinage is not a failure.** The Oracle's morphology level calls every
>    unlisted word "no analysis"; checking that would repair every new word, so
>    a form fails only on phonotactics or on LP-C's impossible inflection.
> 2. **Candidates are conservative:** a marked token counts only when it is made
>    entirely of the inventory (an emphasised working-language word usually is
>    not), and an unmarked one only when it parses to a listed root with
>    affixes. A marked form with a sound outside the inventory is therefore not
>    caught.
> 3. **Marking is inline after the form**, `⚠ not a valid form: …`, and the
>    repair turn is shown as `↻ <the findings prompt>`.
> 4. `/rules` (LP-A) keeps rendering in the chat; the other commands go to the
>    Preview pane. `/sentence` takes the short form `<subject> <verb> [object]`
>    with the CLI defaults.

### LP-G — Leftovers the suite owes
- **Translation negation and questions.** `EnglishClause` gains `negated` and `question`
  (`do/does/did not`, `n't`, `never`; a trailing `?` and auxiliary inversion). They are passed
  into `Clause`, so the generator's negation and question strategies finally run on translated
  text. `translate eval` gains negated and interrogative cases.
- **Translation-memory index.** An exact-match hash and a token-bucket prefilter before the
  cosine scan, which removes the O(n²) bulk insert.
- **Tone is used.** `ToneSystem.kind` is validated (a contour system requires tone-bearing
  units), and a lexical tone on an entry reaches its surface form and the hover card.
- **Housekeeping.**
  - The `linguistic/mod.rs` header still says metrics, typology and the Oracle "land in later
    waves".
  - The Index Verborum heading needs fr and es (`index_verborum.rs:148`).
  - The `wordnet/fetch.rs:7` comment is stale.
  - `types/` gets unit tests for tone, stress, constraint, template and romanization.

> **LP-G built 2026-12-23** (`3045f65a`). `EnglishClause` carries `negated` and
> `question` (`strip_polarity`: `do/does/did not`, `n't`, `not`, `never`; a leading
> `do`-form inverts; a trailing `?`, also from the clause terminator). The negator and
> the question particle are the lexicon's own function words
> (`GlossIndex::function_word` over `NEGATOR_GLOSSES` / `QUESTION_GLOSSES`), traced as
> `negation` / `question`; `assemble`'s `?` is dropped so the source terminator is the
> only one. `reverse` reads the particles back, un-fuses an affixed negator and emits
> do-support English, so the eval round-trips them; the bundled pool ends with six
> polar cases. The translation memory has an `Index` (`OnceLock`, rebuilt on load):
> an exact hash over the token sequence and token buckets that score Jaccard from
> shared counts, the same results as the linear scan (tested against it), and a
> 20 000-pair seed in linear time. Tone: `ToneSystem.kind` is validated,
> `DictionaryEntry.tone` is parsed per syllable (`tone_eval::parse_lexical`), checked
> by `language doctor` (`entry_tone_findings`), run through sandhi and marked on the
> card's surface line and a new `tone` line (`hover::pronounce_toned`), and in the
> dictionary book (`pronounce_entry`). Housekeeping as listed; the Index Verborum is
> `Index des termes` / `Índice de términos`, and the five `types/` files have tests.
> Deviations:
> 1. **TBU means syllable.** "A contour system requires tone-bearing units" is read
>    as: every kind needs a vowel to bear tone (error), a contour system must list its
>    contours (error), and a pitch accent has at most two labels (warning) and one
>    accent per word (the first label). There is no `tbu: mora` setting.
> 2. **The semantic scan is not prefiltered.** The token buckets serve the exact and
>    lexical paths; a paraphrase can share no word with its match, so the cosine scan
>    still reads every cached vector (linear per lookup, no longer quadratic to seed).
> 3. **Only `do` inverts.** Copula and modal inversion (*is the bird …*) are not
>    questions without the `?`; the clause model has no copula or modal to carry.
> 4. **Inflected forms keep the root's melody** on the root syllables when the form
>    starts with the root; affix tone and floating tones stay in LP-H. Tone marks are
>    fixed (`H L M R F`, digits, else `^label`), not configurable.

### LP-H — Stress, tone and morphology as real phonology and grammar
- **Stress.**
  - `secondary: alternating | none` with a direction, so stress falls on every second syllable
    from the primary.
  - `weight: { heavy: [CVC, CVV], attract: true }`, so a heavy syllable draws stress. It uses
    the mora weight `metrics.rs` already computes.
  - `exceptions:` per root or per affix: stress-attracting (pre-stressing) or stress-neutral
    affixes.
  - The surface form, `language stress`, scansion and the LP-B card all read the same result.
- **Tone in the word.**
  - A lexical tone melody on an entry (`tone: "HL"`), mapped onto tone-bearing units
    left to right.
  - Affixes may carry tone (floating tones dock on the nearest TBU), and sandhi runs during
    word assembly, not only over labels typed in by hand.
  - `ToneSystem.kind` (`level | contour | pitch_accent`) decides which mappings are legal
    (LP-G's validation, made generative).
- **Templatic morphology.** A `root_pattern` paradigm: a consonantal root (`k t b`) is
  interleaved with a vocalic pattern (`CaCiC`, `maCCuuC`) per cell, with gemination (`CC`
  from one root consonant) and the existing affixes around it. The generator, the analyser and
  the LP-B card all understand it.
- **Suprasegmental morphology.** A cell may mark a category by a stress shift (`stress: final`)
  or a tone replacement (`tone: "L"`) instead of, or as well as, a segmental affix.
- **A real analyser.**
  - Paradigms compile into an inverse lookup: every affix chain and its cell as a trie over
    segments, so analysis no longer generates every form of every root.
  - Candidate parses are scored against a morphotactic grammar: allowed slot order, at most
    one affix per slot, and the required slots of the word class (closing `parse.rs:13`).
  - An unlisted word whose edges match affixes is glossed as *`?ROOT`-3SG.PST*. This feeds
    the LP-C check under D3's stricter or looser setting.
  - A word whose entry declares no paradigm is glossed through its word class's default
    paradigm.
- **Tests.** Fixture languages for each: a weight-sensitive stress system, an
  African-style tone language with floating tones, a Semitic-style root-and-pattern language,
  and a stress-shift category. The analyser's results must match the generator's (generate
  every cell, analyse it back, get the same cell).

> **LP-H built 2026-12-23** (`90bb566c`). `StressRule` gains `secondary`
> (alternating, `direction`), `weight` (`heavy: [CVC, CVV]`, `attract`) and
> `exceptions` (affix `attract` / `pre_stressing` / `neutral`, root `syllable`);
> `stress_eval::pattern_in` applies them with the word's morphology. The new
> `phonology::prosody` maps tone autosegmentally while the word is assembled:
> - a melody spreads, and extra tones form a declared contour;
> - a `pitch_accent` melody leaves the rest of the word unaccented;
> - affixes carry `tone`, and a vowelless affix's tone floats and docks on its
>   neighbour;
> - sandhi runs over the whole word.
>
> Every `ParadigmRow` (and `FormHit`) carries its `Prosody`, which the card,
> `language stress`, `ink.lang.stress` and `language scan` all read. LP-G's
> count check now allows spreading. Morphology gains:
> - a `root_pattern` process;
> - cell `stress:` / `tone:`;
> - `word_classes` (a default paradigm and `required` categories), with
>   `Morphology::paradigm_for` used by the forms, the gloss index, reverse
>   translation, diachronics and grounding;
> - `Morphology::validate`, reported by `language doctor`.
>
> The `Analyzer` compiles every cell into prefix and suffix tries (each chain as
> written and with its allophony surface), undoes the cell's stem-internal
> morphemes and verifies the candidate by `paradigm::generate_cell`. Free stripping
> remains for stacks no cell lists, and its parses carry morphotactic
> `violations`. `ParseReport.guesses` holds `?ROOT` cells. The fixtures cover a
> weight-sensitive stress system with an attracting affix, floating tones, a
> Semitic root and pattern, a stress-shift category, and the concatenative
> morphology with allophony. Each one round-trips: every cell is generated,
> analysed back, and gives the same cell. Deviations:
> 1. **A pattern is a morpheme** (`process: root_pattern`, `pattern: "CaCiC"`) that
>    a cell lists, so it has a gloss like any morpheme, not a paradigm kind.
>    Gemination is written with numbered slots (`Ca22aC`), because `CC` already
>    means two radicals in `maCCuuC`.
> 2. **Weight is syllable shape.** `heavy` takes `CVC` / `CVV`, the same criterion
>    `metrics.rs` counts moras by; there is no separate mora table. Attraction looks at
>    the three syllables at the stressed edge.
> 3. **Guesses do not feed LP-C.** D3 was confirmed strict, so there is no looser
>    setting: `?ROOT` guesses show on the card and in `parse` / `/parse` only.
> 4. **The trie is not the only path.** The older free stripping runs beside it for
>    affix stacks no cell lists, scored rather than replaced. Allophony that changes
>    the stem itself at a boundary still defeats both.
> 5. **Suprasegmental cells are homographs in writing.** The analyser returns every
>    cell a stress-shifted or retoned form could be; it cannot read stress or tone
>    from the spelling.

### LP-I — Syntax and translation wide enough for a novel
- **Verb features.** `Clause` gains `tense`, `aspect`, `mood`, `evidential` and
  `polarity`. They are passed into the verb's paradigm cell (no longer an empty map), and the
  Grammar chapter declares which a language marks and how (affix, auxiliary or particle; an
  auxiliary is a separate word with its own paradigm).
- **More arguments.**
  - Ditransitive clauses (`indirect_object`, with dative, secundative or double-object
    alignment) and oblique phrases (location, instrument, time) marked by case or by
    adposition. Adposition order follows head direction.
  - Possessives (`NP's NP` → genitive case, a possessive affix, or a construct form).
  - Noun phrases with any number of adjectives, numerals and demonstratives, ordered by the
    Grammar's `np_order`.
- **Alignment.**
  - Tripartite, active–stative (by the verb's `verb_classes` entry) and split ergativity
    (by person, or by aspect).
  - Case names and spellings come from the Grammar chapter's `cases` list, not the
    hard-coded set. The default list stays for languages that declare none.
- **Glosses in the project language.** The literal gloss line follows the Leipzig
  conventions (`NEG`, `Q`, `PST`) instead of English paraphrase ("does not"). The free
  translation is in the project language, and the glossing labels come from the existing
  five-language label tables.
- **Source languages beyond English (D7).** The English analyser becomes one implementation
  of a `SourceAnalyzer`. A Russian, German, French or Spanish analyser of the same reach
  (articles or none, plural and case endings, person endings, negation particles, question
  form) maps to the same `Clause`, so an author can translate from the language they write
  in. The glosses-to-headword lookup (`lexmap.rs`) is already four-language.
- **Into a variety.** `language translate --variety <id>` (and the TUI's `Ctrl+B D` when the
  cursor's span names a variety, LP-D) applies the variety's sound changes and lexical
  overrides after assembly. With LP-E, `--at <year>` translates into the language as it stood
  then.
- **Subordinate clauses in translation.** The relative, complement and coordinate builders
  already exist in `syntax.rs`. The source analysers detect `who/which/that`, `that` and
  `said that`, and `and/but` with one level of embedding, so a two-clause sentence no longer
  splits into two unrelated ones. Deeper nesting stays the neural tier's question (LANG-3).
- **Tests.** `translate eval` gains negated, interrogative, ditransitive, oblique, possessive,
  relative-clause and variety cases, and a round-trip fixture for each source language.

> **LP-I built 2026-12-23** (`87feaccc`). `Clause` gains `tense`, `aspect`,
> `mood`, `evidential`, `indirect_object`, `obliques` and `verb_number`;
> `NounPhrase` takes adjectives, a numeral, a demonstrative, a possessor and a
> relative clause. The Grammar chapter gains `verb_features`, `cases` and
> `split_ergativity`, and verb classes gain `subject` and `verbs`, all checked
> by `grammar-check`. Alignment adds tripartite, active–stative and split
> ergativity; `ditransitive`, `adposition`, `possessive`, `genitive_order` and
> `np_order` are read. The literal line uses Leipzig labels. `translate/source.rs`
> holds the `SourceAnalyzer` trait with English, Russian, German, French and
> Spanish analysers and one shared structuring pass. `translate --from
> --variety --at`, `eval --from --variety`, the new `sentence` flags, and
> `Ctrl+B D` in a span. Suite 3603 passed. Deviations:
> 1. **Polarity** is the existing `negated` flag; no separate field.
> 2. **Glosses.** The grammatical labels are Leipzig, which are the same in
>    every language; the lexical glosses are the lexicon's own (so the
>    project language when the dictionary is written in it). The free
>    translation is the source sentence as written, labelled in the project
>    language; no free translation is generated.
> 3. **Source reach.** Roles are positional subject–verb–object in all five
>    languages. Articles and endings only break the tie between two bare
>    objects (`dem Kind`, a Russian dative). Russian object-first order,
>    German verb-final subordinate clauses and separable verbs, and French and
>    Spanish object clitics are not read. Lemmas are suffix-stripping
>    candidates checked against the lexicon, with a small irregular table per
>    language.
> 4. **Eval.** The round trip is scored only for English sources without a
>    variety, since `reverse` reads the base language into English; a
>    variety or another source reports coverage only. The variety and
>    per-language cases live in the unit fixtures and the pool.
> 5. **`--at`** rewrites the translated words after assembly through the same
>    per-word step as `language at` (`word_at`), not inside the syntax engine.
>    Translation memory is skipped with `--variety` or `--at`.
> 6. **Inflection with nothing asked** now takes a featureless cell or the bare
>    root, not the paradigm's first cell; the secundative theme takes the
>    instrumental.
> 7. **`Ctrl+B D` in a span** translates the span's own text (drafted inside
>    the span) into the span's language and variety.

## Dependency and cost posture
- **No new crates, no network.** The feature table, the analyser, the Timeline calendar and
  transliteration are already in the tree.
- **LLM calls** only in LP-F, which is the companion chat that already exists. The optional
  repair turn (D4) is at most one extra call per reply and is counted in the session cost.
- **On-disk shape.** Optional `since` / `attested` / `until` / `eras` / `direction` / `iterative`
  / `variants` fields, all serde defaults. Existing rules, entries and books open unchanged.
  The new Output kind is `conlang_form`. The span markup (D1) is plain text in the paragraph.
- **Performance.** The morphology check on save reuses the analyser built once per lexicon
  state. The hover card is one `analyze` call. The rule-interaction report is O(rules ×
  lexicon) and runs only on request.

## Recommended order
1. **LP-A**: the rule engine the others derive forms with (LP-E needs dated chains, LP-B the
   variants).
2. **LP-B**: the hover card, the surface every later phase reports into.
3. **LP-C**: the morphology check, which opens the LP-B card.
4. **LP-D**: language spans, which make B, C and E precise.
5. **LP-E**: the headline feature, which needs A (dated chains) and D (spans).
6. **LP-F**, then **LP-G**.
7. **LP-H**: its analyser work also tightens LP-C, but it is independent of B–F, so it can run
   in parallel with any of them after LP-A (it needs LP-A's `+` morpheme boundary).
8. **LP-I**: last, because it uses LP-H's paradigm cells (tense, aspect and mood need real
   cells), LP-D's spans (variety targeting) and LP-E's dating (`--at`).

LP-H and LP-I make this a large track, nine phases against six in RESRCH-READ. If 3.26 should
stay at RESRCH-READ's size, the natural cut is **A–G in 3.26** and **H–I as the next track**,
since nothing in A–G depends on them.

## Decisions — confirmed 2026-12-22 (all eight as proposed)
- **D1 ✓ — span markup.** Decided: `#lang("kel")[…]` as a Typst function the export pipeline
  defines (so Typst/PDF render it natively), shown in the editor with a faint language badge.
  Alternative: a lightweight inline form `⟦kel: …⟧` converted on export. It is easier to type,
  but it is a new syntax for every exporter and for the Typst checker.
- **D2 ✓ — how dates are written.** Decided: years in the project's Timeline calendar, plus
  named eras that map to year ranges in the language's Meta block, so the existing
  `era: third_age` entries gain meaning without edits. Alternative: years only, and `era`
  stays a free label.
- **D3 ✓ — strictness of the morphology check.** Decided: flag only a word whose **root is
  listed** and whose form no paradigm produces. An unknown root stays phonotactics-only, which
  keeps false alarms near zero. Alternative: also flag unknown roots that look inflected
  (affix-shaped edges). It catches more but is noisier.
- **D4 ✓ — what the Inner Linguist does with a failing form.** Decided: mark it inline and send
  **one** automatic repair turn with the findings, counted in the session cost. Alternative:
  mark only, with no extra call.
- **D5 ✓ — chords.** `Ctrl+V` letters are all taken (RESRCH-LOOP D3), so the hover gloss needs a
  new home. Decided: `Ctrl+B ;` for the card and passage gloss, and `Ctrl+B '` for script
  input and the display toggle inside a span. Both are to be confirmed against
  `KEYBINDING.md` at build time.
- **D6 ✓ — rule syntax.** Decided: feature brackets, `( )`, `*`, `$`, `+` and `{ , }` inside
  the existing SPE string, with a load-time error for anything ambiguous. Alternative: a
  structured HJSON form for complex rules, keeping the string for simple ones.

- **D7 ✓ — source languages for translation.** Decided: all four project languages
  (ru/de/fr/es) beside English, at English's present reach, in LP-I. Alternative: Russian only
  first (the most inflected, so the hardest test of the `Clause` mapping), and the rest
  later.
- **D8 ✓ — track size.** Decided: one track A–I for 3.26. Alternative: A–G in 3.26, and LP-H +
  LP-I as a follow-on track (LANG-DEPTH) in 3.27.

## Relationship to the other tracks
LANG-1 built the language, LANG-2 put it in a society, LANG-3 translated it, and LING-1 gave
it a companion. LANG-PROSE turns the suite toward the manuscript, the same move RESRCH-LOOP
made for the research corpus: the tool stops being a reference beside the book and starts
reading the book. It also closes LANG-2's deferred code-switching (as language spans) and
LING-1's Inner Linguist (as the self-checking chat, not a separate database). Kept for later:
the deferred W4–W5 analyses (lexicostatistics, colexification, paper mode, diffusion
simulation) and the natural-language **shared lemmatizer** (ru/de/fr/es). The lemmatizer is the
strongest candidate for its own track, pending a decision about data and its licence.
