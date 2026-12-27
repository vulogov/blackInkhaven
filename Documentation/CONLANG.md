# ConLang Suite reference

The constructed-language workbench (RFC LANG-1), introduced in **1.3.14** and
continuing across 1.3.x. It layers on the existing `Language` system book
(1.2.13): each language is a `Book` under **Language**, scaffolded by
`inkhaven language init <name>` with `Meta / Dictionary / Grammar / Phonology /
Sample texts` chapters. The engines reconstruct an in-memory model from typed
HJSON blocks you add to those chapters; the book stays the home of record.

> **Authoring tip.** In HJSON an unquoted string runs to end-of-line, so quote
> inline enum values: `kind: "consonant"`, `position: "suffix"`. The parser
> gives a clear error otherwise.

## Where each block lives

| Block | Chapter | Drives |
|---|---|---|
| phoneme inventory / classes / templates / constraints / allophony / stress / tone / romanization | **Phonology** | the phonology engine |
| morphemes / paradigms | **Grammar** (or a hand-added Morphology chapter) | paradigm generation |
| dictionary entries (one HJSON paragraph each) | **Dictionary** | lexicon, overlay, generation |
| `iso_code`, alphabet, world context | **Meta/overview** | `:lang:` resolution, buckets |

## Phonology (the `Phonology` chapter)

```hjson
{
  phonemes: [
    { ipa: "p", romanize: "p", kind: "consonant" }
    { ipa: "ʃ", romanize: "sh", kind: "consonant" }
    { ipa: "a", romanize: "a", kind: "vowel" }
  ]
  classes: { C: ["p", "ʃ"], V: ["a"] }            // named phoneme classes
  templates: { root: [ { pattern: "C V (C)", weight: 1.0 } ] }
  constraints: [
    { kind: "max_cluster_size", value: 2 }
    { kind: "no_geminate" }
    { kind: "forbid_in_coda", classes: ["Stop"] }  // syllable-aware
    { kind: "sonority_sequencing" }
  ]
  allophony: [ { name: "palatalization", rule: "k > tʃ / _ i" } ]
  stress: "penultimate"                            // initial|final|penultimate|antepenultimate|latin
  diphthongs: ["ai", "au"]                         // one nucleus each; other vowel pairs are hiatus (a.i.a)
  romanizations: [
    { name: "default", mappings: [ { ipa: "k", roman: "c" }, { ipa: "s", roman: "c" } ],
      contextual: [ { roman: "c", ipa: "s", before: "FrontV" } ] }
  ]
  default_romanization: "default"
  tone: { kind: "contour", tones: ["1","2","3","4"], sandhi: [ { rule: "3 > 2 / _ 3" } ] }
}
```

**SPE rule notation** (allophony, tone sandhi, sound changes, ablaut):
`LHS > RHS / LEFT _ RIGHT`. `_` marks the target, `#` a word boundary, `∅`/`0`
the empty string (insertion on the left, deletion on the right). A token is a
class name when one is declared, else a literal phoneme. Target and
replacement are sequences like the contexts: `a i > e / _ #` monophthongises,
`t > t s / _ i` affricates into two segments. A joined token that is not a
declared phoneme or class (`ai > e`, `t > ts`) is split against the inventory,
so both spellings are the same rule; a declared `ai` phoneme stays one segment.

**Rules in features, sets and boundaries (3.26, LANG-PROSE LP-A).** The same
notation now takes:

| Atom | Where | Meaning |
|---|---|---|
| `[+voice -son]` | target, context, replacement | any segment whose row in the built-in feature table agrees; in the replacement, a **feature change** of the segment at the same place |
| `{p, t, k}` | target, context, replacement | any one member; in the replacement, the member at the same position as the target's |
| `Vl > Vd` | target + replacement | two declared classes of equal size map member by member |
| `(C)`, `(C V)` | context | optional: the group or nothing |
| `C*`, `(C V)*` | context | zero or more |
| `$` | context | a syllable boundary (the word's edges count) |
| `+` | context | a morpheme boundary — set by paradigm assembly between affixes and the stem |

So `[-voice -son -cont] > [+voice] / V _ V` lenites every voiceless stop
between vowels, `{p t k} > {b d g} / V _ V` does the same by listing, and
`t > s / _ + i` palatalises only across a suffix boundary. The bare spelling
`p t k > b d g` still means a **sequence** (LI-4) — write a set or a class to
map. Feature names are `syllabic consonantal sonorant continuant voice nasal
lateral labial coronal dorsal anterior strident high low back round`, or their
short forms (`syl cons son cont voi nas lat lab cor dor ant strid hi lo bk
rd`); the table reads ASCII `g` as `ɡ`, a two-letter affricate as tied, and a
long or diacritic-marked segment by its base. A feature change picks the
inventory segment whose whole row matches (keeping length marks where it
can); a segment with no such target stays unchanged and `language doctor`
says which.

Two optional rule fields: `direction: "rtl"` scans right to left (spreading
from the end of the word) and `iterative: true` re-applies the rule until
nothing changes (bounded at 32 passes), so `e > o / o C* _` with
`iterative: true` spreads rounding through every following `e`. A rule's
contexts are still read off its input, so one pass is simultaneous.

**Optional rules become variants.** A rule with `optional: true` is still
skipped by the canonical surface form, but `ipa --word` lists what each
optional rule (and all of them together) produces — `variants [sodoʔ]` — and
`syllabify --word` prints each variant syllabified.

**How the rules interact — `language rules <lang> [--chain allophony |
diachronics | <variety>] [--json]`.** Runs the chain over every dictionary
word (for `diachronics`, the proto's lexicon through this language's sound
changes) and reports how many words each rule changes, which rules **feed**
a later one (create its input), **bleed** it (destroy its input), or
**counter-feed** it (create its input too late — the earlier rule's
conditions hold on the surface, the classic opacity), and which never fire.
Optional rules are counted where they would apply and kept out of the
interactions. The companion has the same report as `/rules [chain]`.

Inspectors: `generate-word`, `syllabify --word`, `ipa --word` (surface and variants), `rules`,
`stress --word`, `romanize --text [--reverse] [--scheme]`, `tone --tones`.

**Blocks are validated, not just parsed.** An unknown `constraints[].kind`
no longer disables the language: the constraint is ignored and reported.
Every command that loads the phonology prints one `phonology error:` /
`phonology warning:` line per finding to stderr, and `language doctor` lists
the same findings under *Blocks* with their location (`constraints[2]`,
`templates.root[0] "C V N"`, `allophony[1] "ai > e / _"`; `--json` carries
them under `blocks.findings`). Errors are things that silently never apply: an
unknown constraint kind, a class named in a constraint or template but not
declared under `classes`, or a rule target or context that is neither a
phoneme nor a class. Warnings cover a class member or bigram outside the
inventory, a duplicate phoneme, and a joined rule token whose split is
ambiguous (`abc` over an inventory with both `ab` and `bc`: it is read greedily
as `ab c`, and the warning shows the other reading — write it with spaces).
Malformed HJSON under Phonology or Grammar is reported by paragraph title.

**Tone is used (3.26, LANG-PROSE LP-G).** The tone block's `kind` is
validated: every kind needs tone-bearing units (an inventory with no vowel is
an error), a `contour` system must list its contours in `tones` (an error
when empty; `register` / `level` and `pitch_accent` only warn), and a
`pitch_accent` system with more than two labels warns, since a pitch accent
contrasts an accent (the first label) with its absence. A dictionary entry
carries its **lexical tone**, one label per syllable:

```hjson
{ word: "sino", type: "noun", translation: "river", tone: "H L" }   // or "HL", "3.3"
```

Sandhi runs over it, and the pronunciation marks each syllable: `H` acute,
`L` grave, `M` macron, `R` (rising) caron, `F` (falling) circumflex, a
numeric label in superscript (`ma²¹⁴`), anything else as `^label`. The hover
card's `ipa` line shows the marked surface (`[ˈsí.nò]`) and a `tone` line
(`L L → H L (sandhi)` when sandhi changed it); the rendered dictionary and
the AI `tutorial`'s vocabulary brief show the marked form too. `language doctor`
reports an entry tone with an undeclared label, more labels than syllables
(unless they form a declared contour, below), a second pitch accent, or a tone
in a language with no tone system.

**Stress (3.26, LANG-PROSE LP-H).** Besides the shorthand, the stress rule
takes secondary stress, syllable weight and exceptions:

```hjson
stress: {
  primary: "penultimate"
  secondary: "alternating", direction: "left"    // left | right | both (default)
  weight: { heavy: ["CVC", "CVV"], attract: true }   // or weight: true
  exceptions: [
    { affix: "loc", kind: "attract" }          // the affix takes the stress
    { affix: "neg", kind: "pre_stressing" }    // the syllable before it does
    { affix: "def", kind: "neutral" }          // outside the stress domain
    { root: "kalama", syllable: 1 }            // a root's fixed stress (1-based)
  ]
}
```

Secondary stress falls on every second syllable from the primary (`ˌ` in the
pronunciation). With `attract`, a heavy syllable in the three syllables at the
stressed edge (the last three, or the first three for `initial`) takes the
primary; the one nearest the edge wins. `heavy` also sets what the Latin rule
counts as heavy. Exceptions apply in this order: neutral affixes at the word's
edges leave the domain, the rule places stress in what remains, a root's fixed
stress (the entry's `stress`, or a `root` exception) replaces it, and an
attracting or pre-stressing affix moves it (the outermost wins). A
consonant-only affix has no syllable of its own, so it cannot attract.
The generator records each paradigm form's stress as it assembles the word, and
the card's `ipa` line, `language stress`, `ink.lang.stress` and `language scan`
all read that one result.

**Tone in the word (LP-H).** Tone is mapped autosegmentally as the word is
assembled. A morpheme can carry a melody (`tone: "L"`). Each melody (the
root's, an affix's) maps left to right onto its own syllables. A shorter melody
spreads its last tone (`H` on three syllables is `H H H`); in a `pitch_accent`
system the rest are unaccented instead, taking the second label. A longer
melody puts its extra tones on the last syllable, which is legal only when the
result is a declared contour (`H` + `L` → `HL` with `HL` in `tones`). An affix
with no vowel carries a **floating tone**: a suffix's docks on the syllable
before it and a prefix's on the one after. A floating tone forms a contour
with the host's tone when that contour is declared, and replaces it otherwise.
Sandhi then runs over the whole assembled word.

**Segmentation is case- and normalisation-insensitive.** Every word, headword,
grapheme, class member and rule atom is NFC-normalised when loaded or typed, and
the segmenter case-folds its input, so `Pata`, `pata`, and a decomposed `pãta`
(`a` + U+0303) all read as the same phoneme sequence. A segment that still
fails to match prints with its codepoint (`̃ (U+0303)`) so a stray combining
mark is never shown as a bare accent. Graphemes that differ only by case are
therefore not distinguishable.

## Morphology (the `Grammar` chapter)

```hjson
{
  kind: "agglutinative"
  morphemes: [
    { id: "pl",  gloss: "PL",  form: "i",  position: "suffix", precedence: 2, category: "number", value: "plural" }
    { id: "dat", gloss: "DAT", form: "d",  position: "suffix", precedence: 1, category: "case",   value: "dative" }
    { id: "def", gloss: "DEF", form: "na", position: "prefix", category: "definiteness" }
    // non-concatenative: an infix, a circumfix, ablaut, and reduplication
    { id: "ag",  gloss: "AG",   form: "um", position: "infix", anchor: "before_first_vowel" }
    { id: "ptcp", gloss: "PTCP", form: "ge_t", position: "circumfix" }   // ge_ + stem + _t
    { id: "pst", gloss: "PST", process: "ablaut", rules: [ { rule: "i > a" } ] }
    { id: "rdp", gloss: "INTENS", process: "reduplication", reduplicate: "initial_cv" }
  ]
  paradigms: [ { name: "noun", cells: [
    { features: { number: "sg", case: "nom" }, morphemes: [] }
    { features: { number: "pl", case: "dat" }, morphemes: ["dat", "pl"] }
  ] } ]
  agreement: [
    { dependent: "adjective", head: "noun", features: ["number", "case"], paradigm: "adj" }
  ]
}
```

`inkhaven language paradigm <lang> --root kata --template noun --gloss stone`
applies each cell's morphemes to the root, runs allophony across the affix
boundaries, and prints the form + Leipzig gloss.

**Affix types.** A morpheme is either a concatenative affix at a `position`
(`prefix` | `suffix` | `infix` | `circumfix`) or a non-concatenative `process`:
- **infix** — inserted inside the stem; `anchor` is `before_first_vowel` (the
  default, i.e. after the first consonant — `sulat` → `s‑um‑ulat`) or
  `after_first_vowel`.
- **circumfix** — wraps the stem; `form` uses `_` for the stem slot (`ge_t` →
  `ge` + stem + `t`).
- **ablaut** — `process: "ablaut"` with SPE `rules` applied inside the stem
  (`kit` + `i > a` → `kat`).
- **reduplication** — `process: "reduplication"` with `reduplicate`: `full` |
  `initial_cv` | `initial_syllable` | `final_syllable` (`kata` → `kakata`).

**Root and pattern (3.26, LANG-PROSE LP-H).** A `root_pattern` process
interleaves a consonantal root with a vocalic pattern. The root's consonants
fill the `C` slots in order, and a digit names a radical by number, so a
repeated digit geminates it:

```hjson
morphemes: [
  { id: "pfv",  gloss: "PFV",  process: "root_pattern", pattern: "CaCaC" }    // ktb → katab
  { id: "ptcp", gloss: "PTCP", process: "root_pattern", pattern: "maCCuuC" }  // ktb → maktuub
  { id: "int",  gloss: "INT",  process: "root_pattern", pattern: "Ca22aC" }   // ktb → kattab
  { id: "3sgf", gloss: "3SG.F", form: "at", position: "suffix" }              // katab-at
]
```

The dictionary entry is the root (`word: "ktb"`); its consonants are the
radicals. Prefixes and suffixes attach around the patterned stem as usual. A
slot whose radical the root lacks stays empty. A pattern with no slot, or a
`root_pattern` with no pattern, is a `language doctor` warning. So is a cell
that names an undeclared morpheme.

**Stress and tone as morphology (LP-H).** A cell can mark its category by a
stress shift or a tone replacement, instead of or as well as an affix:

```hjson
{ features: { aspect: "pfv" }, morphemes: [], stress: "final" }   // kaˈlama → kalaˈma
{ features: { tense: "pst" },  morphemes: ["pst"], tone: "L" }    // the melody replaces the root's
```

Such cells are often homographs in writing. The analyser returns every cell
they could be.

**Word classes (LP-H).** `word_classes` gives a part of speech its default
paradigm, which is used for every entry of that class that names no
`paradigm`. It also lists the categories every word of the class must mark:

```hjson
word_classes: [ { pos: "verb", paradigm: "verb", required: ["tense"] } ]
```

**`precedence`** controls how close a stacked affix sits to the root: `0` (the
default) = any position (declared order kept); `1` = next to the root; `2` = the
next slot out; … — so `kata` + DAT(1) + PL(2) → `katadi`, `stone-DAT-PL`,
regardless of cell order.

**`category` / `value`** (`number` / `plural`, `case` / `dative`) tag a morpheme
for the reference grammar, which groups affixes by category.

**Agreement (concord).** `agreement` rules make a `dependent` part of speech
copy `features` from its `head`, realised through a named `paradigm`:
`inkhaven language agree <lang> --word mira --pos adjective --gloss bright
--features "number=pl,case=nom"` inflects the adjective to agree (`mira` →
`mirai`, `bright-PL`).

**Auto-gloss.** A dictionary entry can declare the paradigm it inflects by
(`paradigm: "noun"`); then `inkhaven language gloss <lang> --text "kata katai
katat"` prints an aligned interlinear (the words over their Leipzig glosses).
It recognises inflected *and* allophony-altered forms (`katat` → `stone-DAT`)
by generating each entry's paradigm forward and matching.

**The analyser (LP-H).** `inkhaven language parse <lang> --word W` (and the
companion's `/parse`, the card, and the on-save check) reads the paradigms
in reverse:
- Every cell's prefix chain and suffix chain are stored in a trie over
  segments, both as written and with allophony applied to the chain alone. The
  word's edges therefore name the cells it could be.
- The stem between the edges is undone through the cell's stem-internal
  morphemes (a pattern, ablaut, reduplication, an infix or circumfix) to
  candidate roots.
- Each candidate is checked by generating only that cell for that root. A
  verified parse prints its cell (`drs ‘study’ + 3SG.F + PFV  [verb: PFV.3SG.F]`).

The older free affix stripping still runs beside it, for stacks no cell lists,
and its parses are scored against the morphotactics:
- slot order by `precedence`;
- at most one affix per slot or per `category`;
- the categories the word class `required` (a cell that has the feature but no
  affix for it marks it with zero).

Each violation is printed under the parse and sorts it last, and the card
drops parses that have violations. A word that reaches no listed root but
whose edges match a cell gets a **guess**: `guess: ?ROOT-PFV-3SG.F (root
`s-l-m`)` in `parse`, and on the card. The guesses stay apart from the
parses, so the on-save check still judges only listed roots (D3).

**Derived forms.** A `derivations` list in the Morphology block coins new
lexemes (agent nouns, diminutives, …):

```hjson
derivations: [
  { name: "agent", form: "ron", position: "suffix", from_pos: "verb",
    to_pos: "noun", gloss_template: "one who {}s" }
]
```

`inkhaven language derive <lang> --root kata --gloss build --pos verb [--yes]`
applies every rule whose `from_pos` matches, with allophony, and prints the
proposed `form / gloss / pos`. Advisory — `--yes` adds them to the Dictionary
(recording the etymology); dry-run otherwise.

## Grammar (typology)

`inkhaven language grammar <lang>` lists a WALS-aligned catalog of 16
typological features (word order, alignment, case, gender, number,
definiteness, tense/aspect/mood, evidentiality, negation, question formation,
relative clause, …) with the language's current answers and coverage.

```
inkhaven language grammar Eldar --set word_order=sov
inkhaven language grammar Eldar --set alignment=ergative_absolutive
```

Answers are validated against the catalog and stored as a `{ grammar: { … } }`
block in the Grammar chapter; the AI grammar book reads them.

**What the syntax reads (3.26, LANG-PROSE LP-I).** Beside the feature map, the
same block may declare how the language marks its verbs, which cases it has,
and where an ergative language is ergative:

```hjson
{
  grammar: {
    word_order: "sov", alignment: "ergative_absolutive",
    adposition: "postposition", possessive: "genitive", ditransitive: "secundative",
    np_order: "dem num adj noun"
  }
  verb_features: [
    { feature: "tense", by: "affix" }
    { feature: "aspect", by: "auxiliary", words: { pfv: "esa" }, paradigm: "aux" }
    { feature: "evidential", by: "particle", words: { rep: "mi" }, position: "after" }
  ]
  cases: [ "erg", "abs", "dat", { id: "loc", spellings: ["locative", "in"] } ]
  split_ergativity: { by: "aspect", ergative: ["pfv"] }
  verb_classes: [ { name: "fall", valence: "intransitive", subject: "patient", verbs: ["tasa"] } ]
}
```

- `verb_features` names each category the language marks (`tense`, `aspect`,
  `mood`, `evidential`) and how: `affix` (a cell of the verb's paradigm),
  `auxiliary` (a separate word; with a `paradigm` it carries the value and the
  subject agreement in its own cells, and the main verb stays bare) or
  `particle`. `word` serves every value, `words` one per value; `position` is
  `before` or `after` the verb (default: after in a verb-final language).
  A category the language declares but cannot yet spell is marked in the gloss
  only (`see.PFV`). One it does not declare is still tried as a paradigm cell,
  silently.
- `cases` is the language's whole case inventory: a bare id, or an id with the
  spellings its paradigm cells use. Without it the default set applies (`nom`,
  `acc`, `erg`, `abs`, `dat`, `gen`, `loc`, `ins`, `com`, `all`, `abl`,
  `temp`, `agt`, `pat`). With it, a case the language lacks is simply not
  marked.
- `split_ergativity` makes an ergative language ergative only for the listed
  aspects, tenses or agent persons, and accusative elsewhere.
- A verb class's `subject` (`agent` or `patient`) and `verbs` drive
  active–stative alignment.

`inkhaven language grammar-check <lang>` flags an unknown category or
strategy, a word-marked category with no word, a category declared twice, an
unknown split, and a split on a language that is not ergative.

## Syntax (sentences)

`inkhaven language sentence <lang>` assembles a clause from its parts and prints
the surface form, an interlinear gloss, and a literal rendering — putting word
order, case, and agreement together into something speakable:

```
inkhaven language sentence Eldar --subject kira:bird --verb nami:see \
    --object pata:stone --object-adj mira:bright
```

The engine orders the words by the typology `word_order` (`sov`, `svo`, …),
case-marks the nouns by `alignment` (nominative–accusative → subject nominative,
object accusative; ergative–absolutive → subject ergative, object absolutive),
inflects each noun through the `noun` paradigm to its case (and number), and runs
agreement (an adjective takes its noun's case; a verb agrees with its subject via
the `verb` agreement rule). Words are `root` or `root:gloss`; adjective placement
follows the `adjective_order` typology feature. It degrades gracefully — a
missing paradigm or case just leaves a word bare. The **grammar book** uses this
to print a worked example sentence from the lexicon.

**Negation and questions** layer on top, realized by the `negation` and
`question` typology features:

```
inkhaven language sentence Eldar --subject kira:bird --verb nami:see \
    --object pata:stone --negate --negator na:not
inkhaven language sentence Eldar --subject kira:bird --verb nami:see \
    --object pata:stone --question --q-particle ka:Q
```

- `--negate` follows the `negation` strategy: `particle`/`auxiliary` sets the
  negator (`--negator`) as a separate word before the verb (glossed `NEG`);
  `affix` fuses it onto the verb form (`NEG-…`). With no `--negator`, only the
  gloss is marked — the engine never coins a word.
- `--question` follows the `question` strategy: `particle` appends the question
  particle (`--q-particle`, glossed `Q`); `word_order` fronts the verb
  (inversion); `morphology` tags the verb (`.Q`); all add a surface `?`.

**Relative clauses** modify a noun — "the bird that sees the stone":

```
inkhaven language relative Eldar --head kira:bird --role subject \
    --verb nami:see --with pata:stone --relativizer ya:that
```

The head plays a role inside the embedded clause — its `subject` ("the bird that
sees …") or its `object` ("the stone that … sees"); that role is the *gap*, and
`--with` supplies the other argument. The embedded clause is assembled by the
same engine, so it case-marks and agrees correctly (the example yields `kira ya
nami patan` — *bird REL see stone-ACC*). Placement follows the `relative_clause`
typology: `prenominal` puts the clause before the head (Japanese, Chinese),
otherwise after it (English, the default).

**Coordination** joins noun phrases or whole clauses with a conjunction:

```
inkhaven language coordinate Eldar --np kira:bird --np pata:stone --conjunction na:and
inkhaven language coordinate Eldar --conjunction na:and \
    --clause "kira:bird nami:see pata:stone" --clause "muru:river tasa:fall"
```

Give two or more `--np` (each a single `root:gloss` noun) **or** two or more
`--clause` (each space-separated `root:gloss` words — subject, verb, optional
object). The conjunction sits between adjacent conjuncts, glossed by its own
gloss; clause conjuncts are each assembled (so case marking still applies:
`kira nami patan na muru tasa` — *bird see stone-ACC and river fall*).

**Complement clauses** let a whole clause be the object of a verb of speech or
cognition — "I know *that the bird sees the stone*":

```
inkhaven language complement Eldar --subject mi:I --verb tira:know \
    --complementizer ya:that \
    --comp-subject kira:bird --comp-verb nami:see --comp-object pata:stone
```

The matrix subject and verb (`--subject`/`--verb`) wrap an embedded clause
(`--comp-subject`/`--comp-verb`/`--comp-object`) introduced by an optional
complementizer (glossed `COMP`). The embedded clause runs through the same engine
(its object stays accusative), and because the complement fills the matrix
**object** slot, word order positions it correctly: an SVO language prints it
after the matrix verb (`mi tira ya kira nami patan`), a verb-final language before
it (`mi ya kira patan nami tira`).

**Wider clauses (3.26, LANG-PROSE LP-I).** The clause gained everything a
novel's sentences need beyond subject, verb and object:

```
inkhaven language sentence Eldar --subject kira:bird --verb sola:give \
    --indirect tiku:child --object pata:stone --tense pst \
    --oblique loc=muru:river@en:in --subject-possessor tiku:child
```

- **Verb categories.** `--tense`, `--aspect`, `--mood` and `--evidential`
  take Leipzig values (`pst`, `fut`, `pfv`, `prog`, `sbjv`, `cond`, `rep`,
  `infr` …); a cell spelled `past` or `perfective` matches. They are realised
  as `verb_features` declares, together with subject agreement.
- **Ditransitives.** The recipient (`--indirect`) is marked by the
  `ditransitive` feature: `indirective` (the default; dative recipient),
  `secundative` (the recipient takes the object case, the theme the
  instrumental) or `double_object` (both take the object case). It sits just
  before the object.
- **Obliques.** `--oblique relation=noun[@adposition]` (repeatable) adds a
  location (`loc`), instrument (`ins`), companion (`com`), direction (`all`,
  `abl`) or time (`temp`). A case cell of that name marks it if the paradigm
  has one; otherwise the adposition, before or after the noun by `adposition`
  (or by head direction when unset); otherwise the gloss only (`river.INS`).
  `adposition: preposition` / `postposition` prefers the adposition. Obliques
  sit before a final verb, else at the end.
- **Possessors.** `possessive: genitive` (the default) puts the possessor in
  the genitive, before or after the head by `genitive_order`; `affix` marks
  the head with a `possessor` cell (gloss `.POSS` when it has none) and leaves
  the possessor bare; `construct` gives the head a `state: construct` cell.
- **Noun phrases** take any number of adjectives, a numeral and a
  demonstrative, each agreeing with the head. `np_order` (`"dem num adj
  noun"`) orders them; without it the `demonstrative_order`, `numeral_order`
  and `adjective_order` features do, mirror-image after the noun. A relative
  clause can ride inside any noun phrase.
- **Alignment** adds `tripartite` (A ergative, S nominative, P accusative),
  `active_stative` (an agentive S is marked like A, a patientive one, by its
  verb class, like P) and split ergativity.
- **The literal line** is in the glosses' language with Leipzig labels, in
  subject–verb–object order: `bird NEG see.PST child.DAT stone river.LOC`,
  never an English paraphrase such as *does not see*.

## Creative text (compose)

`inkhaven language compose <lang> --kind <kind>` generates creative text. The
deterministic kinds are grounded in what you've built (seed with `--seed` for a
different draw):

```
inkhaven language compose Avesha --kind names  --count 6 --seed 3
inkhaven language compose Avesha --kind prose  --count 3
inkhaven language compose Avesha --kind poem   --meter 5,7,5
```

- **`names`** — phonotactically-valid, capitalised names from the `root`
  templates (the same generator that feeds the lexicon — every name is sayable).
- **`prose`** — grammatical sample sentences assembled through the **syntax
  engine** (word order, case, agreement), each with an interlinear gloss and a
  literal — the language actually speaking.
- **`poem`** — metered verse: one line per `--meter` syllable count (e.g.
  `5,7,5`), each line drawing real words until it scans.

The themed kinds **`blessing`**, **`curse`**, and **`incantation`** are AI-composed
(need `--provider`) but **constrained to the existing lexicon** — the model
arranges real words, never invents them, and emits the native text, an
interlinear gloss, and a translation. Any token not found in the lexicon is
flagged. `compose` only prints — nothing is written to the book.

## Diachronics (sound change)

A language can derive from a proto by an ordered chain of sound changes (same
SPE notation as allophony), declared in a `diachronics` block in the
**Phonology** chapter:

```hjson
{ diachronics: {
    proto: "ProtoEldarin"
    rules: [ { rule: "p > f / _ #" }, { rule: "k > h / V _ V" } ]
} }
```

- `inkhaven language sound-change Eldar --form tap` → `tap > taf` (evolve one
  proto-form through the chain).
- `inkhaven language derive-lexicon Eldar [--yes]` → applies the chain to every
  entry of the proto's dictionary, proposing the daughter's lexicon (with the
  gloss carried forward + an etymology); `--yes` commits.

The proto's inventory drives segmentation and the rule classes (the changes are
defined on proto sounds).

**Daughter languages (3.27).**

- `inkhaven language derive-lexicon Eldar --at late_age [--yes]` applies only
  the rules dated up to that point (a year, a range or an era of the daughter's
  `Meta/overview`; undated rules always apply), so a daughter can be derived as
  it stood mid-history. The derived forms are written in the **daughter's**
  orthography: its default romanization scheme when it declares one, else each
  phoneme's grapheme in its own inventory (a sound it does not list falls back
  to the proto's spelling). A proto entry's lexical `stress` carries over when
  the daughter still has that syllable and declares no stress rule of its own;
  its `tone` carries when the daughter has a tone system and the word kept its
  syllable count. Before 3.27 every rule applied regardless of `since`, and the
  forms came out in the proto's spelling.
- `inkhaven language new-daughter ProtoEldarin Sindarin [--at <year|era>]
  [--rule "p > f / _ #"] [--rule "k > h / V _ V@late_age"]` scaffolds the
  daughter in one step:
  - the language book with the usual chapters;
  - a `Meta/overview` whose `family` names the proto (`<proto family> ›
    <proto>`), with the proto's `eras` copied so `since` and `--at` mean the
    same years, and a note that it is a daughter;
  - a `Phonology/inventory` of the sounds the derived lexicon uses (the proto's
    definitions, new sounds classed vowel or consonant by their IPA);
  - a `Phonology/diachronics` block naming the proto, with the `--rule`s in
    order (`rule@since` dates one), or empty;
  - the derived Dictionary, each entry's etymology naming its proto form.

  With no rules the daughter starts as a copy of the proto's lexicon: add rules
  to `Phonology/diachronics`, then re-run `derive-lexicon --yes`. A
  diachronics block that names its proto but has no rules yet is read as the
  language's history (before 3.27 it was ignored). `family-tree` and
  `cognates` pick the daughter up unchanged.

- `inkhaven language family-tree` prints the genealogical tree (each language
  under its declared `proto`).
- `inkhaven language cognates ProtoEldarin --form takap` traces a proto-form's
  reflex in every daughter (each daughter's chain applied) — e.g. `Eldar takaf`
  vs `Sindarin tahaf`.
- `inkhaven language reconstruct --forms "tava taba" [--gloss water]` — AI
  comparative reconstruction: proposes the proto-form from cognate forms.
- `inkhaven language realism-check Eldar` — AI assessment of whether the
  language's sound-change chain is typologically plausible.

### Dated history (3.26, LANG-PROSE LP-E)

A language's history is written in the project's **Timeline calendar**: a year
(`1200`, `-40`), a range (`1200..1350`), or a **named era** declared in the
`Meta/overview` block, so the `era:` already on dictionary entries means
something without a rewrite:

```hjson
{ name: "Kel"
  eras: {
    early_age: { from: 1, to: 1300 }
    late_age:  { from: 1450 }          // an open end is fine
} }
```

- A diachronic rule gains `since` (`{ rule: "d > t", since: "late_age" }`); a
  variety gains `since` (`since: 1600`); an entry gains `attested` and `until`.
  An entry with no `attested` is dated by the start of its `era`. Undated rules
  count as already in effect.
- **The language at a year.** `inkhaven language at Kel 1200 kata katan`
  prints each word as it stood then: its proto form (the proto language's
  lexicon, else the entry's `*etymology`) runs through only the rules dated by
  1200; an inflected form is re-inflected on the older root by its cell. It
  notes a word not attested yet or already out of use, lists the changes not yet
  in effect, and `--variety lowland` adds that variety's changes dated by then.
- **The check.** `/anachronism --language` in the research TUI, and
  `inkhaven research --anachronism [scope] --language` headless, date every
  paragraph from the Timeline (the same dating as `/anachronism`) on **any**
  calendar, and judge the words of each project language in it: the words of
  its `#lang` spans, and its lexicon's forms outside spans. A hit (✗) is a word
  attested after the scene or of a later era; a form that already shows a sound
  change dated after the scene, with the form it had then; a variety used
  before its `since` (a span keyed `#lang("kel/lowland")[…]`, or a word only the
  variety's lexicon has). A word already out of use (`until`) is a softer row
  (·). `anachronism.hjson` `allow` and the `#anachronism-ok` tag suppress, as in
  `/anachronism`; the headless run exits 1 on a hit. No network.
- **Speakers by age.** A variety with `axis: age` and a `generation` (`-1`
  older, `1` younger) gives the form an older or younger speaker would use. The
  gloss card (`Ctrl+B ;`) shows it on a `by age` line; nothing is enforced.

## Varieties — dialects, registers, sociolects (LANG-2 P1)

A language is not uniform. A **variety** is a *delta* on the base language —
declared in a `varieties` block in the **Grammar** chapter:

```hjson
{ varieties: [
  { id: "lowland", kind: "dialect", axis: "region", prestige: "low",
    sound_changes: [ { rule: "t > d / V _ V" } ],   // SPE, as in diachronics
    lexicon: { "water": "móru" } }                  // suppletive overrides
  { id: "high", kind: "register", axis: "formality", prestige: "high",
    sound_changes: [ { rule: "k > q / # _" } ] }
] }
```

The key idea: **a dialect's sound differences are an ordered set of sound changes
— the same `AllophonyRule` engine as diachronics — applied _synchronously_** (a
living variety) instead of _diachronically_ (a daughter language). A variety may
also override individual words (suppletive forms the sound changes don't derive).

```
inkhaven language varieties Eldar                      # list them
inkhaven language lect Eldar lowland --word kata        # → kada (t > d / V_V)
inkhaven language lect Eldar lowland --text "kata tira" # word by word
inkhaven language dialects Eldar [--count N]            # comparison table
```

`varieties` lists each variety with its axis/prestige and delta sizes; `lect`
renders a form or text *in* a variety; `dialects` prints the classic
dialectology comparison — each headword across the base and every variety (a
trailing `*` marks a word override). All are scriptable from Bund
(`lang.varieties`, `lang.lect`).

## Contact — borrowing (LANG-2 P2)

A loanword is a **phonotactic repair**: a donor word is *perceived* against the
recipient's inventory, then any sequence the recipient forbids is fixed. How a
language nativises borrowings is declared in a `loan_phonology` block in its
**Phonology** chapter:

```hjson
{ loan_phonology: {
  repair: "epenthesis",          // epenthesis (insert a vowel) | deletion
  epenthetic_vowel: "u",         // empty → the first declared vowel
  substitutions: { "θ": "t", "r": "l" }   // a donor sound the recipient lacks → nearest native
} }
```

```
inkhaven language borrow Eldar --form tras --from Drake            # tras → tulasu
inkhaven language borrow Eldar --form θuk --from Drake --gloss demon --yes
```

Adaptation runs in two steps: **perceive** (apply the substitutions, keep sounds
the recipient has, map the rest to the nearest native phoneme by sonority) and
**repair** (consonant runs longer than the recipient's templates allow get the
epenthetic vowel — Japanese *sutoraiku* — or the offending consonant is deleted).
The donor form is given *phonemically* (one symbol per sound). With `--yes` and a
`--gloss`, the adapted word joins the recipient's Dictionary with the donor
recorded in its etymology (so cognates/etymology stay coherent). Scriptable from
Bund as `lang.borrow` (advisory — returns `{ donor, adapted, steps }`; commit
with `lang.add_word`).

### Areal features — Sprachbund (LANG-2 P3)

Languages in contact converge on shared structures. A `contact` block in the
**Grammar** chapter declares a language's membership in a *linguistic area*:

```hjson
{ contact: {
  region: "the Inner Sea"
  with: [ "Sindar", "Khuz" ]                                  // neighbours in contact
  areal_features: { word_order: "sov", alignment: "ergative_absolutive" }
} }
```

```
inkhaven language areal Eldar      # per-language convergence overlay
inkhaven language areal            # the whole-world regional view
```

`areal <lang>` assesses each areal feature against that language's own typology —
**converged** (already has it, `✓`), **shift** (a different value, would change,
`→`), or **adopt** (unanswered, would gain it, `+`). It is an *advisory overlay*:
it never rewrites the grammar. `areal` with no language prints the regional
Sprachbund view — each contact area, its members, and a per-member status for
every shared feature. Contact also shows up as **horizontal edges** in
`language family-tree` (`Eldar ⇄ Sindar`), alongside the vertical inheritance.
Scriptable as `lang.areal` (returns `{ region, with, convergence }`).

### AI advisories (LANG-2 P6)

The AI proposes *choices*, the deterministic engine *applies* them — so the forms
stay legal and nothing is written without `--yes`:

```
inkhaven language propose-dialect Eldar --describe "a harsh mountain dialect" [--yes]
inkhaven language propose-loans Eldar --from Drake --topic seafaring --count 6
inkhaven language areal-check Eldar
```

- **`propose-dialect`** — the model suggests a coherent set of sound changes + a
  few lexical swaps for the requested flavour; each rule is validated against the
  inventory and previewed; `--yes` writes the variety into the Grammar chapter.
- **`propose-loans`** — proposes concepts a language would borrow from a donor in
  a topic domain, with donor forms, then the **deterministic adapter** (the
  borrowing engine) nativises each (so `stɔrm → sitarimi`). Add the ones you like
  with `borrow … --yes`.
- **`areal-check`** — assesses whether a declared Sprachbund is typologically
  plausible (the contact analogue of `realism-check`). All key off the project
  working language.

## Idioms + metaphors

```
inkhaven language idiom-add Eldar --form "kala men" --literal "cold heart" --meaning "unforgiving" [--register formal]
inkhaven language metaphor-add Eldar --source JOURNEY --target LIFE [--example "…"]
inkhaven language idioms Eldar
```

Idioms (a phrase with a literal word-by-word gloss + a separate idiomatic
meaning) and declared conceptual metaphors are stored in the Grammar chapter;
the AI translation consults them to stay idiomatic rather than literal.

## Lexicon

Dictionary entries are HJSON paragraphs under **Dictionary** (created by
`add-word`, the CSV `--import`, or the AI generator):

```hjson
{ word: "makil", type: "noun", translation: "sword",
  register: "formal", domain: ["weapon"], era: "third_age" }
```

**One headword check at every door.** `add-word`, `add-word --import`, the
in-TUI `+` chord and `language import` (Toolbox / PolyGlot) all run the same
check, so a word one accepts the others accept and `export --format csv` →
`--import` is a no-op. A headword must be 1–64 characters with no control
characters. Its spelling is checked against the Phonology inventory when one is
declared (every greedy-matched segment must be a declared phoneme), else
against `Meta/overview.alphabet` (every letter declared, longest-match, case-
and diacritic-insensitive); `--force` skips the spelling check on the CLI. The
headword is keyed once: NFC for the title, case-folded for the duplicate check
(`ŋa` and `Ŋa` are one word), and bucketed on its first alphabet letter — or,
with no alphabet entry covering it, on its first base letter (`ą́tal` and
`atal` both file under `A`). A homograph (same spelling, different `type`) is
allowed and titled `pata (2)`.

**The alphabet orders the book.** Buckets sit in `Meta/overview.alphabet`
order (an undeclared bucket such as `Ŋ` after every declared one), entries
inside a bucket collate letter by letter by the declaration (`Ch` is a letter
between `B` and `D`, `ŋ` sorts after `z`, `pata (2)` follows `pata`), and
`export`, `dictionary` and the two-column render use the same order with one
section per alphabet entry. Every door keeps the order as it adds words;
`language sort-dictionary <lang> [--dry-run]` repairs a dictionary built
before 3.18 or rearranged by hand, renaming the `NN-` file prefixes in one pass
per bucket and listing each move.

| Command | Does |
|---|---|
| `language generate-lexicon --topic … --count … [--semantic] [--yes]` | AI generation behind the dedup gate (illegal / homophone / duplicate-meaning / near-synonym) |
| `language audit [--json]` | phonotactic violations, homophones, duplicate meanings |
| `language query [--register] [--domain] [--era] [--pos] [--text]` | filter by the rich fields |
| `language at <lang> <year> <text> [--variety V] [--json]` | the words as they stood in a Timeline year or era (LP-E) |
| `language scan-manuscript [--json]` | candidate undefined conlang words in the prose, plus the on-save findings (exit 1 on one) |

## Analysis

```
inkhaven language stats Avesha [--json]
```

A descriptive profile of the language (vs `audit`, which hunts for problems):
inventory balance (consonants / vowels), phoneme frequency across the lexicon,
the syllable-length distribution (with bars), which onsets and codas actually
get used, and the part-of-speech spread. Computed over the headwords that
segment cleanly into the inventory. This is the snapshot the grammar book and
dictionary output draw on.

### Semantic-gap finder

```
inkhaven language gaps Avesha [--scope swadesh_100 | scope.hjson] [--json]
```

Diffs the lexicon against a reference *concept scope* and reports which concepts
are still missing, frequency-ranked (most-core first) — the exact list to coin
next. The default scope is the **Swadesh-100** core vocabulary, bundled in every
working language (en/ru/fr/de/es) and matched against your glosses
Unicode-aware (articles and `to`-infinitives don't hide a match, so "the sun"
covers *sun*). Point `--scope` at an HJSON file for a topic of your own:

```hjson
{ name: "Seafaring", concepts: ["hull", "tide", "mast", { label: "harbor", aliases: ["port"] }] }
```

The missing list is shaped to hand straight to `generate-lexicon --topic …`.

**Output paths.** Every `language` command that writes a file the user names
takes `-o, --output <PATH>` (3.18). The older `--out` spelling, and `--svg` on
`ecology`, still parse as hidden aliases. `font-build` without `--output`
writes under `<project>/exports/<lang>/fonts/` and prints the path. See
[`CLI.md`](CLI.md) for the convention.

## Dictionary output

```
inkhaven language dictionary Avesha --format md|typ [-o dict.typ] [--font Eldar]
```

Renders the dictionary as a real document. **Markdown** (`md`) is a clean,
alphabetized listing (headword, pronunciation, POS, gloss, tags, etymology).
**Typst** (`typ`) is the showpiece: a manual-style **B5 book** — a title page, a
table of contents, an overview, and a two-column lexicon where (when the
language has a `font` block) each headword appears in the **native script**
(transliterated by the input method) beside its romanization. Build the font
(`font-build --language … --format ttf`) and compile with `typst compile
--font-path <dir> dict.typ` to get a PDF that embeds and renders the conscript.

```
inkhaven language grammar-book Avesha --format md|typ [-o g.typ] [--font Eldar] \
    [--study --provider …]
```

The companion volume: a **reference grammar**, drawing every section from the
language's own data — phonology (consonant/vowel inventory, syllable structure,
phonotactics, allophony, stress, tone), morphology (affixes, derivation), the
typology answers (with their consequences), a sample sentence, idioms &
metaphors, and the sample texts. When the language declares varieties or contact
(LANG-2), it also gains a **Variation** section (the dialects/registers + a
dialect-comparison table) and a **Contact** section (the linguistic area, shared
areal features, and loanword adaptation). Markdown is a flat reference; **Typst**
is the same manual-style B5 book (title page, contents, sections) as the
dictionary, with the conscript font.

With **`--study`** it also becomes **study material**: an AI-written study guide
leads the book, defining and explaining every linguistic term the reference uses
(phoneme, allophony, grammatical case, SOV word order, nominative–accusative
alignment, agent nouns, …) and how this language applies them. The reference
itself stays deterministic; only the study guide is AI-authored (needs a
provider).

```
inkhaven language tutorial Avesha --format md|typ [-o learn.typ] [--font Eldar] [--provider …]
```

An **AI-written learner's textbook** — a complete graded course the model
authors from the language's own data (the prose is generated, never hardcoded):
a warm introduction, a pronunciation guide, graded lessons that *explain* the
grammar (word order, the cases, word-building) with worked examples, a reading
passage, and a practice exercise per lesson. The model is constrained to the
language's actual sounds, words, and rules — it never invents vocabulary or
grammar. Markdown comes straight from the model; the Typst path converts that to
a paginated A5 book (embedding the conscript font) behind a deterministic page
scaffold, so it always compiles. The gentle on-ramp the dictionary and grammar
back up.

For a complete worked example that builds a language from nothing to all three
books — with an **AI-drawn font** — see
[`examples/conlang/build-sample-language.sh`](../examples/conlang/build-sample-language.sh)
and [Tutorial 74](Tutorials/74-conlang-end-to-end.md).

## Interchange (export)

`inkhaven language export <lang> --format <fmt> [-o F]` writes the lexicon to
a portable artefact:

```
inkhaven language export Avesha --format xliff   > avesha.xlf
inkhaven language export Avesha --format linguex > avesha.tex
inkhaven language export Avesha --format ipa-chart
```

- `json` — full structured dump (dictionary, grammar, phonology, samples).
- `anki` / `csv` — flashcard / round-trippable CSV (the `--import` path re-ingests `csv`).
- `dictionary-twocol` / `grammar` / `phrasebook` — printable Typst (need `--output`).
- **`xliff`** — XLIFF 1.2 translation memory: each entry is a `trans-unit`
  (working-language *source* → invented-word *target*), loadable into CAT tools
  (OmegaT, memoQ, Weblate). The source language code follows the project working
  language; the conlang gets its `iso_code` when that is a valid tag, else the
  private-use `x-<slug>` — the same tag its prose spans export under (3.27; before
  3.27 XLIFF wrote `art-x-<slug>`).
- **`linguex`** — LaTeX using the `linguex` package: bold headword + POS + gloss,
  with any example as a numbered `\ex.` — paste-ready for a paper or grammar sketch.
- **`ipa-chart`** — Markdown IPA inventory: consonants and vowels grouped, each
  with its romanization.

## Interchange (import)

Pull a lexicon in from another tool. `add-word --import <csv>` reads Inkhaven's
own round-trippable CSV; `language import` reads foreign formats:

```
inkhaven language import Avesha --file lexicon.sfm --format toolbox        # preview
inkhaven language import Avesha --file lexicon.sfm --format toolbox --yes  # write
inkhaven language import Avesha --file MyLang.pgd  --format polyglot --yes
```

- **`toolbox`** — Toolbox / MDF **Standard Format** (`\lx … \ps … \ge …`), the
  lingua franca of descriptive lexicography. The same SFM that **SIL Toolbox**,
  **FieldWorks**, and **Lexique Pro** read and write, so all three import here.
- **`polyglot`** — a **PolyGlot** dictionary: pass the native `.pgd` archive (its
  `PGDictionary.xml` is unzipped for you) or a raw exported `.xml`. The
  part-of-speech table is resolved so each word lands with its class.

Import **previews by default** — it prints what it would add and changes nothing
until you pass `--yes`. Duplicate headwords, and words that fail the headword
check above, are skipped with the reason. (Tools that export CSV, such as
ConWorkShop, can come in through `add-word --import`.)

## Worldbuilding links

Stored in `.inkhaven/conlang-links.json` (the prose books are never modified):

```
inkhaven language link-place Tirion Quenya [--secondary] [--variety lowland]
inkhaven language link-character Erendil Quenya native [--native-variety court]
inkhaven language speakers Quenya
```

### Speech communities & ecology (LANG-2 P4)

The links carry **varieties** too: a Place speaks a particular dialect/register
of its language (`--variety`), and a Character has a **native variety** — the
base of their idiolect (`--native-variety`).

```
inkhaven language ecology                 # who speaks what (and which variety) where
inkhaven language ecology --svg atlas.svg  # a node-link atlas of the contact areas
inkhaven language idiolect Tost --text "kata tira"   # render in a character's dialect
```

`ecology` reports the whole speech-community picture — places with their language
+ variety, characters with their commanded languages + native variety, and the
contact areas (P3); `--svg` writes a labelled atlas. `idiolect <character>`
renders a form or text in that character's native variety (their primary language
+ native variety, run through the P1 variety engine) — so a marsh-dweller's
speech comes out in the lowland dialect. Scriptable from Bund as `lang.ecology`
and `lang.idiolect`.

## Writing systems + fonts

A constructed script can be compiled into a usable font from a directory of
glyph SVGs (one per glyph; filename stem = glyph name, and a single-character
stem also becomes the glyph's Unicode codepoint):

A script can be part of the **language definition** — glyphs bound to phonemes
and codepoints in a `font` block, stored in the Phonology chapter:

```hjson
font: {
  family: "Eldar"
  upm: 1000
  glyphs: [
    { name: "a", codepoint: "a", phoneme: "a" }       # printable ASCII → literal
    { name: "o_glyph", codepoint: "U+E000", phoneme: "o" }   # else → hex
  ]
}
```

Glyph artwork lives in the project glyph store
(`.inkhaven/glyphs/<language>/<name>.svg`). The workflow:

```
inkhaven language glyph-lint --svg ./a.svg                 # suitability preflight
inkhaven language glyph-draft Eldar --describe "a vertical stroke \
    with a hook" --phoneme p [-o p.svg] [--yes]            # AI text-to-SVG draft
inkhaven language font-import-glyph Eldar --svg ./a.svg \
    --phoneme a [--codepoint U+E000] [--name a]            # bind + store + record
inkhaven language font-config Eldar [--json]               # show the bindings
inkhaven language font-build --language Eldar \
    [--format ufo|ttf|both] [-o Eldar] [--upm 1000]        # compile from the book
```

- **`glyph-lint`** reports whether an SVG is fit for a font outline (filled
  paths required; stroke-only / image / gradient glyphs are flagged). It also
  warns on non-black fills — a near-white fill among darker ones is almost
  always a counter the author drew with white paint, which a monochrome font
  won't honour (cut counters with a reverse-wound subpath instead).
- **`glyph-draft`** asks the AI to draft an SVG glyph from a description, runs it
  through the same preflight, and previews the result. Advisory: it prints the
  SVG (or writes `--output`) and the verdict; only `--yes` (and only a *usable*
  draft) binds it into the `font` block — the same path as `font-import-glyph`.
- **`font-import-glyph`** preflights the SVG (refusing unusable artwork), copies
  it into the glyph store, and binds it — to a `--phoneme` and a Unicode
  `--codepoint` (a single character or hex; a single-character glyph name
  implies its own codepoint) — recording it in the `font` block.
- **`font-config`** lists every binding with its codepoint, phoneme, and
  artwork status (✓ usable / ⚠ unusable / ✗ missing).
- **`font-build`** runs the preflight on every glyph (skipping unusable ones),
  converts each filled path to font contours (y-flipped + scaled into the em),
  and emits — per `--format`:
  - **`ufo`** (default): a **UFO** font source you can edit or compile with
    `fontc` / `fontmake` / FontForge / Glyphs;
  - **`ttf`**: a ready-to-use **TrueType** binary, compiled fully in-process
    (cubics are quadified for the `glyf` table; a complete OpenType table set
    is assembled — no external tool);
  - **`both`**: the editable source *and* the binary, sharing one stem.

  Source the glyphs from the language's own `font` block (`--language Eldar`,
  family + units-per-em taken from the config) or from a loose directory
  (`font-build Eldar --glyphs ./glyphs/`, filename stem → glyph name).

### Composed blocks (Hangul-style syllables, quadrats)

Some scripts build a unit from several component glyphs arranged in 2D — a
Korean syllable square, an Egyptian quadrat. A **spatial template** names the
cells (each a normalized rectangle in the em, `(0,0)` = top-left); a component
glyph drops into each cell and the whole is baked into one precomposed glyph.

```
inkhaven language font-templates Eldar                     # list templates
inkhaven language font-compose Eldar --template lr \
    --name ka --codepoint U+AC00 --phoneme ka \
    --slot left=lead --slot right=vowel [-o ka.svg] [--yes]
```

Built-in templates: `lr` (left/right), `tb` (top/bottom), `quad` (2×2),
`stack3` (three rows); define your own under `templates` in the `font` block (a
config template overrides a built-in of the same name). `font-compose` places
each `--slot SLOT=GLYPH` component into its cell, runs the composite through the
preflight, and — on `--yes` — binds it like any other glyph (the component
glyphs and the composed block coexist in the font). The composition is baked at
compose time; re-run it after editing a component.

The same template can instead arrange components at **layout time** — for a
hieroglyphic script, where base signs combine contextually and precomposing
every quadrat into the font is impractical:

```
inkhaven language spatial-typst Glyphic --template tb \
    --name quadrat_sunbar --slot top=sun --slot bottom=bar [--size 2em] [-o q.typ]
```

This emits a Typst `#let <name> = box(...)[ … ]` that `place`s each component
(rendered as a character of the generated font) into its cell. Build the font
(`font-build --language … --format ttf`), embed it in your Typst document, and
the quadrat renders with the glyphs arranged spatially — no precomposed glyph
required. (Each component must have a codepoint, since Typst renders by
character.)

### Typing the script (input method)

```
inkhaven language transliterate Eldar --text "katha" [--json]
```

Transliterates romanized/phonemic text into the script's codepoints using the
`font` block's glyph→phoneme bindings: at each position the **longest** glyph
key wins, so a digraph key like `th` or `ka` beats `t`+`h`. The result is a
string of codepoints that renders in the generated font; unmatched characters
pass through and are flagged (bind them with `font-import-glyph --phoneme`).
This is the engine a live editor input mode would drive.

## The Linguistic companion (`inkhaven linguistic`)

A full-screen TUI over the Language book, sibling to `inkhaven research` and
`inkhaven worldbuilder`:

```
inkhaven linguistic [--language <name>] [--session <name>]
```

The tree of your languages sits on the left; the right pane cycles with `Tab`
through **Chat** (a grounded conversation with the Inner Linguist — each answer
is retrieved from the language sub-book that contains your selection), the
node **Preview**, and the **Metrics** (`m`), **Universals** (`u`) and **Minimal
pairs** (`p`) reports for the selected language. `i` or `/` opens the prompt;
`Enter` sends a question or runs one of the local `/commands` (`/trace`,
`/parse`, `/check`, `/tree`, `/clause`, `/igt`, `/texts`, `/settrans`,
`/frequency`, `/kwic`, `/coll`, `/hypotheses`, `/hcheck`, and — into the
Preview pane — `/paradigm`, `/gloss`, `/syllabify`, `/romanize`, `/sentence`,
`/harmony`, `/distribution`, `/sketch`, `/at`); `Esc` leaves the
prompt; `?` shows the key reference (3.22). The chat is a named session under `.inkhaven/linguistic-sessions/`
that replays when you reopen it. The full key table is in
[KEYBINDING.md](KEYBINDING.md#inkhaven-linguistic-170-ling-1).

**The Inner Linguist checks what it says** (3.26, LANG-PROSE LP-F):

- **Structured grounding.** Each question carries a compact summary of the
  selected language, built from the cached model: the inventory (IPA and
  spelling), classes, phonotactic constraints, stress, the allophony and the
  dated sound changes by name, every paradigm's cells with one example, the
  grammar (word order, alignment …) and the agreement rules. The RAG passages
  come after it. The summary is capped at 4,000 characters, and the status line
  shows its size and the passage count when you ask.
- **Every proposed form is checked.** When an answer arrives, the forms it
  proposes in the language are checked: a word it marks (`*…*`, `_…_`,
  backticks, a fenced block) that is made entirely of the language's sounds,
  and any word that parses to a listed root with affixes. A form fails when it
  breaks the phonotactics or is no form its root's paradigm produces (the LP-C
  check), and the answer is marked in place:
  `*maranki* ⚠ not a valid form: not a form of `mara` (parsed as PL.DAT) —
  nearest: `maraki` (DAT)`. A newly coined, well-formed word is not a failure.
- **One repair turn.** When a form fails, the companion sends one automatic
  follow-up (`↻ …`) with the findings and asks for corrected forms. The repair
  is checked too but never repaired again, and it is counted in the session
  cost like any answer.
- **On the cached model.** Every companion command reads the cached language
  model, rebuilt only when the language book changes (also when you edit it in
  the editor while the companion is open); the corpus cache follows the same
  stamp.
- **The `language` commands in the Preview pane.** `/paradigm <root> <template>
  [gloss]`, `/gloss <text>`, `/syllabify <word>`, `/romanize <text>`,
  `/sentence <subject> <verb> [object]`, `/harmony`, `/distribution`, `/sketch`
  and `/at <year | era> <text>` run the CLI command itself for the selected
  language and show its output in the Preview pane (`/rules` stays in the chat).

## In the editor

- **`Ctrl+B X`** — the ConLang hub: a read-only overview of every language
  (inventory, counts, prosody, romanization, lexicon size, speakers).
- **`:lang:`** — type `:<name-or-iso>:` to open a lexicon picker that inserts
  the chosen word in place of the trigger.
- **`Ctrl+B Q` / `Ctrl+B Shift+Q`** (1.2.13) — translate a paragraph to / from
  an invented language.
- **`Ctrl+B ;`** (3.26, LANG-PROSE LP-B) — **the word under the cursor explains
  itself.** The gloss card resolves the word against every language book and
  shows one page per language that knows it:

  ```
  ⟡ katan · Kel
  form of     kata (noun) — stone
  cell        PL
  segments    kata-n
  gloss       stone-PL
  era         third_age
  etymology   from *kat

  ipa         /katan/  [ˈka.tan]
  paradigm    2 cells · p shows them
  ```

  A listed word shows its entry. An inflected form shows the root, the cell and
  the Leipzig gloss. The paradigms are tried first (every cell that produces
  the form, not just the first); the parser follows for a form no single cell
  lists (stacked affixes, marked `(parsed)`). Every card has the pronunciation,
  `/underlying/ [surface]`, syllabified with `ˈ` on the stressed syllable. It
  also lists the optional-rule variants (LP-A), the romanization when it
  differs from the spelling, and the script form when the language has a
  `font` block. An unlisted word gets the phonotactic verdict ("well-formed,
  just not in the lexicon", or the constraints it breaks). It gets this only
  when the paragraph already uses the language, so an ordinary English word is
  never judged by a conlang. A word no language knows says so on the status
  line. In the card, `Enter` opens the entry, `p` toggles the full paradigm
  (the word's cell marked `◀`), `n` / `Tab` page languages, and `Esc` closes.

  **On a selection of several words** the same chord glosses the passage. It
  picks the language that recognises most of it, builds the aligned interlinear
  (segmented surface, gloss line, an empty `''` free line) and posts it to the
  Output pane. `Enter` or `i` on that row inserts it right after the paragraph
  as a `para:igt` structural paragraph (`// igt: Kel` and a raw text block, so
  the PDF keeps the columns). Punctuation is not a column; an unknown word
  passes through as itself.
- **An impossible inflection is flagged on save** (3.26, LANG-PROSE LP-C).
  The on-save Oracle has a second level beside phonotactics. A word whose
  root is listed, but whose form no paradigm cell (and no `inflection` entry)
  of that root produces, becomes a `conlang_form` row in the Output pane:

  ```
  [Kel] `katanki` is not a form of `kata` (parsed as PL.DAT) — nearest: `kataki` (DAT)
  ```

  The parse is what the analyser reached (stacked affixes, a wrong ablaut
  grade, a reduplication the paradigm does not have). The nearest form is the
  closest of the root's own surfaces by edit distance, with its cell. `Enter`
  on the row opens the gloss card for the word, with the same verdict on it.
  The check is deliberately narrow: a word whose root is not listed, or whose
  root declares no paradigm to judge against, is left to the phonotactic level,
  so it does not guess. The review pass posts the same rows book-wide, and
  `inkhaven language scan-manuscript <lang>` lists them headless and exits 1
  when there is one (a pre-push hook beside `research --check`). Paradigm
  forms are also known words now, so a valid `katan` is no longer listed as a
  candidate undefined word.

### Language spans (3.26, LANG-PROSE LP-D)

Mark a passage as being in a project language with a Typst call:

```typst
The ferryman said #lang("kel")[katan sino] and pointed at the water.
```

The key is the language book's name or its `Meta/overview` `iso_code`, in any
case. A span is inline: it may break across lines but not across a blank line.

- **The checks stop guessing.** The words of a span are judged as that
  language's words, with no anchoring listed word needed around them (the
  on-save phonotactic and form checks, the review pass, `scan-manuscript`). The
  gloss card (`Ctrl+B ;`) inside a span asks only that language, and judges an
  unlisted word there without a context word. Words of a span in another
  language are left to that language, and the markup itself (`lang`, `kel`) is
  never read as a word.
- **Agreement in prose (opt-in).** With `oracle.prose_agreement: true`, adjacent
  head–dependent pairs inside a span are checked against the language's
  `agreement` rules (`check-agreement`). A pair is checked only when both words
  have a single reading and the head's paradigm cell carries the features. Off
  by default: prose word order is free, so adjacency is a guess.
- **In the editor** the span's `#lang("kel")[` and `]` are dimmed, so the
  markup reads as a label. `Ctrl+B '` inside a span types the script: letters
  compose romanized and commit as the font block's codepoints on a space or
  punctuation. `Ctrl+B "` shows the span in its other form (script ↔
  romanized) on the editor's bottom border, without changing the text.
- **Export carries the language.**

  | Format | What the span becomes |
  | ------ | --------------------- |
  | Typst / PDF (and the assembled book) | `#text(font: ("Kel Script",), fallback: true, hyphenate: false)[…]` — the writing system's font when the language has glyphs, hyphenation off; (3.27) plus `lang: "qya"` (and `region:`) when the `iso_code` is a real ISO 639 code |
  | HTML | `<span lang="x-kel" class="conlang" data-language="Kel">…</span>` |
  | EPUB | the same, with `xml:lang` |
  | Submission manuscript (`inkhaven manuscript`, `docx`) | (3.27) the inner text in italics, the Shunn convention for foreign words; `manuscript.conlang: "plain"` keeps it roman |
  | Markdown | the markup as written |
  | TeX, plain text, audiobook | the inner text |

  The `lang` value is the `iso_code` when it is a well-formed tag, else the
  private-use `x-<name>`, so screen readers switch voice and the browser does
  not hyphenate the conlang as English. The XLIFF export uses the same tag
  (3.27; it used to write `art-x-<name>`).

  Before 3.27 the manuscript printed the span markup as literal text
  (`#lang("kel")[…]`); it now unwraps it.
- **The script font ships with the book (3.27).** Build the font once with
  `inkhaven language font-build --language Kel --format ttf`; it lands in
  `exports/kel/fonts/`. From then on:
  - **PDF** — the in-process compiler searches every `exports/<lang>/fonts/`
    (and `exports/fonts/`) folder, and `inkhaven export pdf` passes them to
    `typst compile --font-path`. No system-wide install.
  - **HTML** — the fonts of the languages the prose uses are copied into the
    site's `fonts/`, and `theme.css` gains an `@font-face` and a
    `span.conlang[data-language="Kel"]` rule.
  - **EPUB** — the same fonts are packaged under `OEBPS/fonts/`, listed in the
    OPF manifest and declared in `style.css`.

  The font is found as `<family-slug>.ttf` (or `.otf`) in the language's own
  folder, then in `exports/fonts/`, else the only font file in the language's
  folder. A language with no glyphs, or no built font, exports as before.
- **The gloss and the pronunciation travel with the span (3.27).** The first
  time a conlang word appears in a chapter, the export adds a note
  (`export.conlang.first_use`):

  | Value | What the first use gets |
  | ----- | ----------------------- |
  | `footnote` (default) | a note with the word, its `[surface]` pronunciation (stress and tone marked), its gloss, and for an inflected form the root and the cell: _sinoi_ [ˈsi.noi] “stone” (sino, PL) |
  | `gloss` | the gloss in parentheses after the span: katan sino (river stone) |
  | `none` | nothing (the appendix only) |

  Typst and PDF get a real `#footnote`, the EPUB its popup footnotes. The HTML
  site has no footnotes, so the note joins the page's numbered Notes section
  (with the cited facts) behind a superscript marker, and every occurrence of
  the span carries its gloss as a `title` tooltip. A word is noted once per
  chapter: the export forgets at each chapter. Words the dictionary does not
  know get no note. Markdown, TeX, the manuscript and the audiobook get none.

  Two arguments on the span override it:

  ```typst
  #lang("kel", gloss: "the low river")[katan sino]   // the author's gloss
  #lang("kel", note: false)[katan]                    // no note here
  ```

  The author's gloss replaces the dictionary glosses (the pronunciation is still
  added). Both arguments are optional and the editor, the checks and the gloss
  card read the span as before.
- **Interlinear blocks export aligned (3.27).** A `para:igt` paragraph (the
  `// igt: Kel` line and the ```` ```text ```` block that `Ctrl+B ;` inserts)
  used to export as a raw monospace block. Now the surface, gloss and `'free'`
  lines become a Typst grid (the surface line in the language's font, italic,
  with `lang:` for a real ISO code), an HTML / EPUB `<table class="igt">` with
  `lang` (and `xml:lang`) on the source row, and stay a plain block in
  Markdown. Columns are split on whitespace, so keep one word per column.
- **A Language appendix in every format (3.27).** `export.conlang.appendix`:

  | Value | What it lists |
  | ----- | ------------- |
  | `used` (default) | the headwords the prose uses: the words inside `#lang` spans, each inflected form resolved to its root, listed once |
  | `full` | the whole dictionary |
  | `off` | no appendix |

  Each row has the headword, the script form (when the language has glyphs, in
  its font), `/IPA/`, the meaning, the part of speech and the chapter of first
  use. It closes the assembled Typst book (`language.typ`, after the Glossary),
  `inkhaven export typst|pdf`, and the EPUB (a last *Language* chapter; a script
  ships its font). The HTML site's Language page (`docs.html.include.language`)
  uses the same rows, with an IPA column and `lang` on the headword cells,
  instead of the whole dictionary.
  - **Indexes (opt-in).** `sources.index_verborum_conlang: true` adds the used
    headwords to the Index Verborum, each with the language's name, its gloss
    and its chapters (it works with `index_verborum` off too).
    `docs.index.conlang: true` adds them to the back-of-book index (`inkhaven
    index` and the HTML index page) as `Kel — katan`, so a language's words sort
    together under its name.
- **Who speaks what.** A span inside a line of dialogue that the dialogue
  engine attributes to a character with certainty counts toward that
  character's language mix. The ConLang hub (`Ctrl+B X`) and
  `inkhaven language speakers <lang>` show it. A character who declares
  proficiencies, but none in a language they are heard speaking, is reported
  once per chapter: a `conlang_speaker` row in the review pass, and a ⚠ line in
  `language speakers`. A character with no declared proficiency at all is not
  judged.

## Translation — Tier 1 RBMT (LANG-3 P0)

A constructed language can be *translated into*, deterministically and offline,
the moment it has a lexicon. RFC LANG-3 plans a three-tier stack (a rule-based
spine, a per-language neural model, an optional resolver); the first tier — the
pure-Rust **rule-based machine translator (RBMT)** — is in:

```
inkhaven language translate <lang> "the bird sees the stone" [--trace] [--json]
```

Why this is feasible for a conlang where it is not for a natural language: a
LANG-1 language carries a *complete formal description*, so translation is mostly
**orchestration over the existing engines**. An English sentence is analysed into
a simple clause, each word is mapped to a headword **by its lexicon gloss**, and
the result is handed to the **LANG-1 syntax engine** (`language sentence`) — which
already orders by `word_order`, case-marks by `alignment`, inflects via the
morphology spec, and runs agreement. So a translation reorders and inflects for
free:

```
the bird sees the stone   →  kira nami pata   (SVO)
                          →  kira pata nami   (SOV — same lexicon, different word_order)
```

Every word carries a confidence and a decision **trace** (`--trace`): which
lexicon entry, or *untranslatable* — an English word the lexicon does not cover
is passed through marked `«word»`, listed so you can coin it or `add-word` it.
Output is human-readable or `--json`.

**A paragraph is translated sentence by sentence.** Input is split on `.`, `!`,
`?` and line breaks; each clause is analysed and rendered on its own and the
results are re-joined with the source punctuation, so `the stone. the river
flows` gives `«stone». atal sora`, never just the last sentence. A clause the
analyser cannot place at all is kept as `«…»`. The reported confidence is the
*minimum* over the clauses, so one untranslatable sentence is not averaged away.
The same split applies to `reverse` and `cross` (the TUI chord passes the whole
paragraph).

It also runs **in reverse and across languages**:

```
inkhaven language reverse <lang> "kira nami pata"          # → "the bird see the stone"
inkhaven language cross <from> <to> "kira nami pata"       # conlang → conlang via English
```

`reverse` (conlang → English) un-inflects each surface word against the lexicon's
*paradigm-generated* forms (so an inflected word finds its lemma), reads roles off
the language's `word_order`, and generates a plain English clause. `cross`
(conlang A → conlang B) is the documented degraded path — it reverses A into
English, then forwards that English into B, **exposing the English pivot** and
multiplying the two passes' confidence (error compounds). So an SVO language's
`kira nami pata` crosses into an SOV language as `turi moki vela`, reordered for
free.

Source parsing is **lexicon-aware**: a word's part of speech comes from the
lexicon, so the verb is found by meaning (not position) and an attributive
adjective is recovered on a noun phrase (`the bright bird` → `mira kira`, the
adjective agreeing with its noun). Number flows both ways — `the birds see the
stones` inflects to `kirai nami patai`, and reverse re-agrees English number and
tense (`kirai nami patai` → *the birds see the stones*, `kira …` → *the bird
**sees** …*).

**Negation and questions (3.26, LANG-PROSE LP-G).** The analyser reads
`do/does/did not`, an `n't` contraction, `not` and `never` as negation, and a
trailing `?` or `do`-support inversion (*does the bird see the stone*) as a
polar question. Both reach the syntax engine, so the language's own
`negation` and `question` strategies run on translated text:

```
the bird does not see the stone.   →  kira na nami pata.     (negation: particle)
the bird doesn't see the stone     →  kira nanami pata       (negation: affix)
does the bird see the stone?       →  kira nami pata ka?     (question: particle)
                                   →  nami kira pata?        (question: word_order)
```

The negator and the question particle are the lexicon's own: the entry whose
whole gloss is `not` (or `neg`, `negation`, `negative`), and the one glossed
`Q` (or `interrogative`, `question`, `whether`). With none, negation shows
only in the gloss (`NEG see`) and no word is coined. `reverse` reads them
back (*does the bird not see the stone?*), un-fusing an affixed negator, so
`language eval` round-trips negated and interrogative sentences; the bundled
pool ends with a few of each. Only `do` inverts: *is the bird …* and *can the
bird …* are questions only with the `?`.

**Five source languages, wider sentences (3.26, LANG-PROSE LP-I).** The
analyser is now one `SourceAnalyzer` per language: English, Russian, German,
French and Spanish, all at the same reach. Each knows its articles, pronouns,
negation (`not`, `не`, `nicht`, `ne … pas`, `no`), auxiliaries, adpositions,
conjunctions, relativizers, demonstratives, numerals and evidential adverbs,
and offers lemma candidates for its inflected words (`видит` → `видеть`,
`gab` → `geben`, `a donné` → `donner`, `dio` → `dar`), which the lexicon
decides between. So a lexicon glossed in Russian translates Russian text:

```
inkhaven language translate Eldar "птица дала мальчику камень" --from ru
inkhaven language translate Eldar "the bird gave the child the stone"
    → kira solata tikuki patan          (either way)
```

`--from` names the source; without it, Cyrillic is read as Russian, and
anything else in the project language when that is German, French or Spanish,
else English. What the shared pass recovers:

- tense, aspect, mood and evidential from endings and auxiliaries (*saw*,
  *will see*, *has seen*, *is seeing*, *would*, *reportedly*; `будет`,
  `hat … gesehen`, `a vu`, `va a ver`), passed into the verb's cell. The
  unmarked present is passed only to a language that marks tense;
- a recipient (*gave the child the stone*, *to the child*, `dem Kind`,
  `à l'enfant`, `al niño`, a Russian dative) and oblique phrases by their
  adposition (*in*, *with*, *from*, *during*; `в`, `im`, `dans`, `en` …),
  marked in the conlang by its case or the lexicon's own adposition;
- possessors (*the child's bird*, *the bird of the child*, `des`/`von`,
  `de`, `del`, a Russian genitive);
- any number of adjectives (before or after the noun), a numeral (which makes
  the noun plural) and a demonstrative;
- one relative clause (*the bird that sees the stone sleeps*, *the stone that
  the bird sees*; `который`, `qui`, `que`, `welcher`), a complement clause
  after a verb (*I know that …*; `что`, `dass`, `que`), and coordination with
  *and* / *but*, where a conjunct without a subject shares the first one's.
  A two-clause sentence is one sentence, not two unrelated ones. Deeper
  nesting stays the neural tier's question.

The relativizer, complementizer, conjunction and adpositions are the
lexicon's own function words (found by the source word, or by `that`, `and`,
`in` …); without one, the join is left unmarked rather than invented.

The output shows the target, the interlinear words, the literal line in
Leipzig labels, and the **free translation**, which is the source sentence as
written, labelled in the project language (`перевод`, `Übersetzung`,
`traduction`, `traducción`).

**Into a variety, and into the past.** `--variety <id>` renders the assembled
sentence in a variety: its own words for a concept (suppletive, so its sound
changes leave them alone) and its sound changes over every other word.
`--at <year|era>` (LP-E) then rewrites each word as it stood then, re-inflected
by its cell, with the variety's changes dated by then; the notes say what was
not yet attested. Translation memory is skipped for both, since it remembers
the present base language. In the editor, `Ctrl+B D` inside a
`#lang("kel/lowland")[…]` span translates the span's text into that language
and variety.

### Translation memory (Tier 2 — retrieval; LANG-3 Amendment A1)

Tier 2 layers a **translation memory** over the rule-based result rather than a
trained neural model — for a closed conlang the corpus *is* the knowledge, so it
is retrieved at translation time instead of baked into weights (Python-free,
training-free, zero new deps). You confirm a translation and it is reused
**immediately, on the very next call** — no retraining:

```
inkhaven language remember Eldar --english "the bird sees the stone" --conlang "kira pata nami"
inkhaven language translate Eldar "the bird sees the stone"   # → kira pata nami (from memory; RBMT kept as alt)
inkhaven language memory Eldar                                 # list remembered pairs
```

An **exact** remembered translation becomes the primary (the rule-based reading is
kept as an `alt:` so nothing is silently overridden); a **near** match is surfaced
as an alternative to pick. A miss is pure RBMT. Memory lives in the
`.inkhaven/translation-memory/<lang-slug>.json` sidecar — the slug is the
language name lower-cased and reduced to `[a-z0-9._-]`, so a title with spaces
or a `/` still maps to one file (atomic writes; the books are never touched).

Near matches are **semantic**: each remembered English source is embedded once
with the in-tree `fastembed` model (the same one powering manuscript search) and
the vector is cached in the sidecar; a translation embeds only the *query* and
finds the nearest remembered sentence by cosine similarity. So a lexical
paraphrase still recalls a confirmed translation — *"a soldier lifts his blade
toward the sun"* matches a remembered *"the warrior raises his sword to the sun"*
at 92% even with no shared content words. The exact path needs no embedding (a
seeded sentence costs nothing), and the retrieval strategy (exact → semantic →
lexical) lives in one place so the merge policy is identical however the match was
found. The memory is indexed (3.26 LP-G): an exact match is one hash lookup,
and the lexical match scores only the remembered sentences that share a word
with the query, so seeding a large corpus no longer slows down with every
pair added. The semantic scan still reads every cached vector, because a
paraphrase may share no word with its match.

You don't have to seed the memory by hand. **Corpus generation** translates a
pool of English sentences with the RBMT and keeps the ones the language fully
covers:

```
inkhaven language corpus Eldar                 # preview: acceptance rate + samples
inkhaven language corpus Eldar --yes           # seed the accepted pairs into memory
inkhaven language corpus Eldar --pool big.txt  # use a custom English pool
```

A small English pool ships in the binary (core vocabulary); supply a larger one
with `--pool`. The report's **acceptance rate is a reading of lexicon maturity**,
and the **top missing words** tell you exactly what to `add-word` to raise
coverage. Previews by default; `--yes` adds the accepted `(English → conlang)`
pairs to the translation memory.

### Measuring quality (LANG-3 P2)

A conlang has no human reference translations, so quality is gauged without one:

```
inkhaven language eval Eldar                  # coverage + round-trip similarity
inkhaven language eval Eldar --test-set t.txt # against a custom test set
```

**Round-trip** translates each English sentence, reverses the result back to
English, and measures how close the recovered meaning is to the source (embedding
cosine) — a healthy language scores well above 0.7. **Coverage** is the fraction
the lexicon can fully translate (the same maturity signal as `corpus`). The eval
measures the rule-based engine (not the memory, which would echo confirmed pairs);
scriptable as `lang.eval`.

`--from <lang>` evaluates a test set written in Russian, German, French or
Spanish, and `--variety <id>` measures coverage in a variety. The round trip
reads the base language back into English, so it is scored only for English
sources without a variety. The bundled pool now ends with tense, ditransitive,
oblique, possessive, relative, complement and coordinate cases (LP-I).

### Shipping a translation pack (LANG-3 P3)

Because the "model" is the translation memory, the whole translation system
exports as one small, portable file you can publish alongside a book:

```
inkhaven language export-translation Eldar              # → eldar-translation.itm
inkhaven language export-translation Eldar -o qya.itm
```

The `.itm` bundle is a zip of the **translation memory** (`memory.tsv` — the
confirmed `English → conlang` pairs), the **lexicon** (`lexicon.tsv`), a
`manifest.hjson`, and a `README.md`. It is browsable as a phrasebook with no
tools, and re-seedable into another project by replaying the pairs through
`language remember`. Embeddings are left out (large, regenerable). Scriptable as
`lang.export` (`fs_write`).

Scope of Tier 1: declarative clauses with an optional adjective per noun phrase.
Subordinate clauses, multi-word phrases beyond one adjective, and the fluency of
a trained neural model arrive with the later LANG-3 tiers (the rule-based parser
hands off to a neural POS+dependency parser behind the same interface). Scriptable
from Bund as `lang.translate` (`{ surface, gloss, literal, confidence, unresolved }`),
`lang.reverse` (`{ english, gloss, confidence, unresolved }`), and `lang.cross`
(`{ english, target, gloss, confidence, unresolved }`) — all `store_read`.

## Scripting (Bund)

The whole ConLang Suite is reachable from **Bund**, so you can *define and
generate a language from a script* as an alternative to hand-authoring HJSON
blocks — the two are equivalent, and you can mix them freely. The `ink.lang.*`
words run against the active project (`inkhaven bund "<script>" --project .` or
from a Script-book paragraph in the TUI).

Every word is also reachable as `lang.X` (the `ink.` prefix dropped), so the
examples below use the short form.

**Read-only inspectors** (the `store_read` category, allowed by default):

```
lang.list             ( -- names )                  lang.gaps         ( lang scope -- report )
lang.generate_word    ( lang role seed -- word )    lang.audit        ( lang -- report )
lang.syllabify        ( lang word -- list )         lang.query        ( lang text -- entries )
lang.ipa              ( lang word -- surface )      lang.stats        ( lang -- profile )
lang.stress           ( lang word -- marked )       lang.paradigm     ( lang root template gloss -- rows )
lang.tone             ( lang tones -- result )      lang.derive       ( lang root gloss pos -- forms )
lang.transliterate    ( lang text -- script )       lang.agree        ( lang word pos features -- form )
lang.gloss            ( lang text -- gloss )        lang.sound_change ( lang form -- evolved )
lang.sentence         ( lang subj verb obj -- clause )   lang.cognates ( proto form -- reflexes )
lang.translate        ( lang text -- {surface,gloss,literal,confidence,unresolved,alternatives} )  English → conlang (RBMT + memory)
lang.reverse          ( lang surface -- {english,gloss,confidence,unresolved} )       conlang → English
lang.cross            ( from to surface -- {english,target,gloss,confidence,unresolved} )  conlang → conlang via English
lang.memory           ( lang -- list-of-{english,conlang} )    the translation-memory pairs
lang.corpus           ( lang -- {scanned,accepted,acceptance_rate,top_missing,pairs} )  RBMT over the bundled English pool (advisory)
lang.eval             ( lang -- {sentences,covered,coverage,round_trip_similarity} )  translation-quality eval
lang.relative         ( lang head role verb with relativizer -- clause )
lang.complement       ( lang subj verb comp comp-subj comp-verb comp-obj -- clause )
lang.coordinate       ( lang clause-list conjunction -- clause )
lang.family_tree      ( -- tree )                   lang.names        ( lang count seed -- list )
lang.prose            ( lang count seed -- clauses )    lang.poem      ( lang meter seed -- lines )
```

Structured results come back as native Bund dicts/lists (e.g. `lang.sentence`
yields `{ surface, gloss, literal }`; `lang.stats` the full analysis profile),
so a script can pull fields directly.

**Mutators** (the `store_write` category — default-denied; enable with
`scripting: { enabled_categories: ["store_write"] }` in `inkhaven.hjson`, the
same gate as `ink.tree.*`):

```
lang.init        ( name -- )                    lang.grammar_set ( lang feature value -- )
lang.define      ( lang chapter block -- )      lang.idiom_add   ( lang form literal meaning -- )
lang.add_word    ( lang word pos translation -- )   lang.metaphor_add ( lang source target -- )
lang.remove_word ( lang word -- )               lang.derive_add  ( lang root gloss pos -- count )
lang.remember    ( lang english conlang -- )    remember a translation (correction loop)
```

A retrieval-first translation pipeline in a few words: `lang.corpus` to seed (loop
its `pairs` through `lang.remember`), then `lang.translate` returns the memorized
form (with the rule-based reading in `alternatives`); a `lang.remember` correction
takes effect on the very next `lang.translate`.

**AI-backed words** (the `ai_write` category — default-denied; enable
`"ai_write"`). They call the LLM and are **advisory** — they *return* data and
never write the book, so a script commits anything it likes via `add_word`. A
trailing `provider` string picks a non-default provider (empty = the configured
default):

```
lang.compose          ( lang kind provider -- text )           kind = blessing|curse|incantation
lang.reconstruct      ( forms gloss provider -- text )         a proto-form from cognate forms
lang.realism_check    ( lang provider -- text )                plausibility of the sound-change chain
lang.generate_lexicon ( lang topic count provider -- words )   themed words (forms obey phonotactics,
                                                                 AI assigns meaning, dedup-gated)
```

`lang.generate_lexicon` returns survivor `{ word, gloss, pos }` dicts; loop them
through `lang.add_word` to keep the ones you want — forms still come from the
deterministic generator, the AI only assigns meaning.

**Building artefacts natively.** `lang.dict` turns a flat Bund list
`[ key val key val … ]` into a real dict (Bund's `{ … }` is a lambda, not a
dict). It is aliased to self-documenting names — `word`, `rule`, `phoneme`,
`block` — so a script reads like what it builds, e.g.
`[ "ipa" "k" "kind" "consonant" ] phoneme`. Hand a dict (or list of dicts, built
with Bund's `push`) to `lang.define` and it is serialized to the same HJSON the
book stores. For whole blocks the HJSON-string form below is usually simplest.

`lang.define` writes a definition `block` as a paragraph under a chapter
(`Phonology` / `Grammar` / `Sample texts` / `Meta`) — exactly the HJSON the book
stores, so a Bund-built language is byte-for-byte a hand-authored one. The block
is a JSON/HJSON string (write `\"` for each quote); the book ends up with clean
HJSON. A whole language, end to end:

```
"Avesha" ink.lang.init
"Avesha" "Phonology" "{ phonemes:[{ipa:\"k\",kind:\"consonant\"}{ipa:\"a\",kind:\"vowel\"}]
   classes:{C:[\"k\"] V:[\"a\"]} templates:{root:[{pattern:\"C V C V\"}]} }" ink.lang.define
"Avesha" "Grammar" "{ grammar:{word_order:\"sov\",alignment:\"nominative_accusative\"} }" ink.lang.define
"Avesha" "kira" "noun" "bird" ink.lang.add_word
"Avesha" "nami" "verb" "see"  ink.lang.add_word
"Avesha" "pata" "noun" "stone" ink.lang.add_word
"Avesha" "kira:bird" "nami:see" "pata:stone" ink.lang.sentence println
```

The same language then opens, inspects, and renders identically through the
`inkhaven language …` CLI and the editor.

## Command index

Every `inkhaven language` subcommand, one line each, generated from the CLI's own help by `inkhaven language _index-markdown` (regenerate it with the README at release time; the `docs_language_surface` test fails when this file names a command or flag that does not exist). `--json` marks a command whose result also comes as JSON; `-o` marks one that writes a file.

### Set-up and lexicon

- `init` — Scaffold a new language sub-book under the top-level `Language` system book
- `list` — List every defined language with summary counts (dictionary entries, grammar / phonology rules, sample texts) · `--json`
- `doctor` — Health report for a language sub-book · `--json`
- `scaffold` — Scaffold a starter phoneme inventory from a short description (AI), as pasteable Phonology-chapter HJSON · `-o`
- `suggest-phonemes` — Recommend phonemes that would round out the inventory (the voiced counterpart missing beside a voiceless obstruent, a near-universal segment the inventory lacks), via the feature matrix · `--json`
- `define-rule` — Define-or-edit a grammar or phonology rule in `$EDITOR`
- `grammar` — The grammar questionnaire · `--json`
- `add-word` — Add a dictionary entry to a language's `Dictionary` chapter
- `remove-word` — Remove a dictionary entry from a language
- `query` — Query a language's dictionary by the rich entry fields: register, semantic domain, in-world era, part of speech, and a free substring over headword + gloss · `--json`
- `sort-dictionary` — Put a language's Dictionary into the declared alphabet's order
- `import` — Import a dictionary from another conlang/linguistics tool
- `export` — Export a language's content to a portable artefact · `-o`
- `generate-lexicon` — AI-assisted dictionary generation
- `derive-lexicon` — Derive a daughter language's lexicon from its proto by applying the daughter's diachronic sound-change chain to every proto dictionary entry · (3.27) `--at <year|era>` applies only the rules dated by then; forms are written in the daughter's orthography
- `new-daughter` — (3.27) Scaffold a daughter language of a proto: the book, an overview pointing at the proto, the inventory after the chain, the diachronics block, then the derived lexicon · `--at`, `--rule` (repeatable)
- `derive` — Propose derived lexemes for a root: apply the language's derivational rules (agent nouns, diminutives, …) to the root, with allophony, and print the new word + sense + POS for each rule that fires
- `gaps` — Semantic-gap finder · `--json`
- `audit` — Audit a language's dictionary for consistency: headwords that break the phonotactics, homophones (entries sharing a surface form), and duplicate meanings (accidental synonyms) · `--json`
- `stats` — A descriptive profile of a language: inventory balance (consonants / vowels), phoneme frequency across the lexicon, the syllable-length distribution, which onsets/codas get used, and the part-of-speech spread · `--json`
- `scan-manuscript` — Scan the manuscript for candidate **undefined** conlang words: words that look like the language (segment fully into its inventory + pass its phonotactics) but aren't in the dictionary · `--json`

### Phonology

- `generate-word` — Generate candidate words from a language's phonotactic templates · `--json`
- `syllabify` — Syllabify a word against a language's phonology · `--json`
- `ipa` — Derive the surface pronunciation of a word by applying the language's allophony rules to its underlying form · `--json`
- `stress` — Place primary stress on a word per the language's stress rule · `--json`
- `romanize` — Convert between IPA and a named romanization scheme · `--json`
- `tone` — Apply the language's tone-sandhi rules to a sequence of per-syllable tones · `--json`
- `scan` — Scan a line (or several) of verse: syllabify each word, mark it stressed or unstressed, and name the metre (iambic tetrameter, trochaic trimeter, …) · `--json`
- `trace` — The Consequence Tracer · `--json`
- `rules` — How a rule chain's rules interact over the lexicon: how many words each rule changes, which rules feed, bleed or counter-feed one another, and which never fire · `--json`

### Morphology and syntax

- `paradigm` — Generate the full paradigm of a root: apply a paradigm template's morpheme sequence (from the `Morphology` chapter) to the root, run the language's allophony across the affix boundaries, and print the surface form + Leipzig gloss for every cell · `--json`
- `agree` — Apply **agreement** (concord): inflect a dependent word (an adjective, a verb) to agree with the grammatical features of its head (its noun, its subject)
- `sentence` — Assemble a **sentence** from a subject, verb, and object · `--tense`, `--aspect`, `--mood`, `--evidential`, `--indirect`, `--oblique`, `--subject-possessor`, `--json`
- `relative` — Build a noun phrase with a **relative clause** ("the bird that sees the stone"), obeying the `relative_clause` typology (prenominal vs postnominal)
- `complement` — Build a sentence with a **complement clause**: a whole clause serving as the object of a matrix verb of speech or cognition ("I know that the bird sees the stone")
- `coordinate` — **coordinate** noun phrases or clauses with a conjunction ("the bird and the stone", "the bird sees and the river falls")
- `gloss` — Interlinear auto-gloss of conlang text · `--json`
- `igt` — Interlinear glossed text: auto-gloss a sentence and lay it out as an aligned Leipzig block (the morpheme-segmented sentence, the gloss, a literal translation) · `--json`
- `parse` — The morphological parser: analyse a surface word into root + affixes by reversing the morphology (strip known affixes until what remains is a dictionary root) · `--json`
- `tree` — Build the X-bar phrase-structure tree (CP → TP → VP) of a clause from its subject / verb / object(s), placing heads and complements by the language's word order · `--json`
- `movement` — Syntactic movement: front a constituent (wh-movement / topicalisation) over the X-bar tree, leaving a coindexed trace · `--json`
- `binding` — Binding theory: decide whether one argument may refer to another, by c-command and the binding principles (a reflexive object may bind to the subject, a pronoun may not, a name is a Principle-C violation) · `--json`
- `link` — Argument linking: work out a clause's thematic roles, RRG macroroles (actor / undergoer) and grammatical relations from the verb's valence · `--json`
- `check` — The Oracle: judge a candidate word for well-formedness by linguistic level — phonotactics (unknown segments, constraint violations) and morphology (does it analyse as root + affixes?) · `--json`
- `check-clause` — The Oracle over a whole clause (levels 3–4): subject–verb agreement and argument structure · `--json`
- `check-agreement` — The Oracle's agreement check over any head–dependent pair: does a dependent word (an adjective, a determiner, a verb) correctly inflect for its head's features, under the declared agreement rule? · `--json`

### Analysis

- `metrics` — Deterministic quantitative metrics for a language: phoneme-distribution entropy, the Zipf fit of that distribution, phonotactic saturation, and mora weight · `--json`
- `universals` — Judge the language's grammar block against the typological baseline: head-directionality harmony, the classic implicational universals (Greenberg 2/3/4, the OV↔GenN / OV↔RelN correlations), and a word-order + morphotype survey · `--json`
- `grammar-check` — Validate the typed grammar blocks (`ug_parameters`, `verb_classes`) in the Grammar chapter and check them for consistency against the WALS feature answers (e.g · `--json`
- `pairs` — Find minimal pairs in the lexicon and report the distinctive feature each turns on (the functional load of the language's contrasts), via the distinctive-feature matrix · `--json`
- `naturalness` — Judge the phoneme inventory against cross-linguistic tendencies (voicing-pair symmetry, place-series coverage, near-universal segments, size), via the distinctive-feature matrix · `--json`
- `harmony` — Detect vowel harmony (backness, rounding) by measuring how consistently the vowels within a word agree, via the feature matrix · `--json`
- `distribution` — Where each phoneme appears (syllable onset / nucleus / coda and the word edges), and any restricted (defective) distributions — a consonant confined to codas, or barred from a word edge · `--json`
- `sketch` — A one-page grammar sketch: a deterministic prose overview of the language, assembling the phonology, typology and lexicon analyses · `-o`

### Hypotheses

- `hypothesize` — Record a diachronic/comparative hypothesis (a sound change, a cognacy claim, a borrowing) in the language's `Hypotheses` chapter, starting at `proposed` · `--json`
- `hypotheses` — List the language's hypothesis register, optionally filtered by status · `--json`
- `hypothesis` — Show one stored hypothesis in full · `--json`
- `hypothesis-status` — Move a hypothesis along as the evidence comes in (proposed → supported / refuted / retired)
- `hypothesis-check` — Run the Consequence Tracer over a sound-change hypothesis's claim: which words the change predicts, and which merge into homophones · `--json`

### Corpus and texts

- `texts` — The language's stored interlinear texts · `--json`
- `frequency` — A word-frequency list plus descriptive statistics over the language's stored interlinear texts (type–token ratio, Zipf fit) · `--json`
- `concordance` — A KWIC concordance of a word across the stored texts: every occurrence with its context · `--json`
- `collocations` — The collocates of a word: the neighbours that fall within its window across the stored texts, ranked by co-occurrence and scored by PMI (a distinctive collocate outranks a merely-frequent word) · `--json`
- `corpus` — Generate a **synthetic corpus**: translate an English source pool with the RBMT and keep the sentences the language fully covers, seeding the translation memory (Amendment A1) · `--json`
- `eval` — **evaluate** translation quality without a human reference (Amendment A1 / RFC §8.8): *round-trip* semantic similarity (translate then reverse, compared to the source by embedding cosine) and *coverage* (the fraction of the test set the lexicon fully translates) · `--from`, `--variety`, `--json`

### Translation

- `translate` — **translate** English, Russian, German, French or Spanish into the conlang · `--from`, `--variety`, `--at`, `--trace`, `--json`
- `reverse` — **reverse** a conlang sentence back into English (Tier 1 RBMT) · `--json`
- `cross` — **cross-translate** one conlang into another by pivoting through English (reverse the source, then translate into the target) · `--json`
- `remember` — **remember** a confirmed English→conlang translation (the correction loop, Amendment A1)
- `memory` — List a language's **translation memory** (the remembered English→conlang pairs `translate` draws on) · `--json`
- `export-translation` — **export** the language's translation system as a portable `.itm` bundle (Amendment A1 / RFC §8.9): a single zip of the translation memory + lexicon + manifest + README, to ship alongside a published work · `-o`

### Diachronics

- `family-tree` — Print the language-family tree (each language under its declared `proto`) · `--json`
- `cognates` — The cognate set of a proto-form: its reflex in every daughter language (each daughter's sound-change chain applied to the proto-form) · `--json`
- `sound-change` — Apply a language's diachronic sound-change chain to a proto-form and print the resulting daughter form · `--json`
- `reconstruct` — AI comparative reconstruction: given cognate forms from daughter languages, propose the most plausible proto-form (with sound correspondences + reasoning)
- `realism-check` — AI genealogical-realism check: assess whether a language's diachronic sound-change chain is typologically plausible (attested) or unnatural, rule by rule
- `at` — The words as they stood in a year of the Timeline calendar (or a named era from `Meta/overview` `eras`): each word's proto form runs through only the diachronic rules whose `since` is by then (undated rules count as in effect), an inflected form is re-inflected by its cell, and words not yet attested or already out of use are noted · `--json`

### Varieties and contact

- `varieties` — List the **varieties** (dialects / registers / sociolects) declared for a language, with their axis, prestige, and the size of their sound-change + word-override deltas · `--json`
- `lect` — Render a form *in a variety* (`lect`)
- `dialects` — A **dialect-comparison** table: the first `--count` dictionary headwords rendered across the base form and every declared variety (the classic dialectology display) · `--json`
- `propose-dialect` — (AI) **propose a dialect/register**: the model suggests a coherent set of sound changes + a few lexical swaps for the requested flavour; the deterministic engine validates them (so the variety is always phonologically legal) and previews the result
- `borrow` — **borrow** a word into a language: nativise a donor form to the recipient's inventory + phonotactics (perceive → repair via the `loan_phonology` block)
- `propose-loans` — (AI) **propose realistic loanwords**: which concepts a language would borrow from a donor in a topic domain, each with a plausible donor form, then nativised by the deterministic adapter (P2)
- `areal` — Show **areal** (Sprachbund) convergence
- `areal-check` — (AI) assess whether a language's declared **areal** (Sprachbund) features are typologically plausible — the contact analogue of `realism-check`
- `idiolect` — Render a form / text in a **character's idiolect** — their native variety of their primary language (from the links sidecar)
- `link-place` — Link a Place to a language it's spoken in
- `link-character` — Declare a Character's proficiency in a language (native / fluent / conversational / broken / reading_only)
- `speakers` — List the Places and Characters linked to a language
- `ecology` — The language **ecology**: who speaks what (and which variety) where · `-o`

### Creative text and idiom

- `compose` — Creative text generators
- `idioms` — List a language's idioms and declared metaphors
- `idiom-add` — Add an idiom (a phrase with a literal word-by-word gloss and a separate idiomatic meaning)
- `metaphor-add` — Declare a conceptual metaphor (a source→target domain mapping, e.g

### Books

- `dictionary` — Render the dictionary as a document · `-o`
- `grammar-book` — Render a reference grammar as a document · `-o`
- `tutorial` — Generate a learner's textbook with the AI: a complete graded course (pronunciation guide, vocabulary, grammar lessons with worked examples, a reading, and exercises) authored by the model from the language's own data · `-o`

### Writing systems and fonts

- `font-config` — Show a language's `font` config: family, units-per-em, and every glyph binding with its codepoint, phoneme, and artwork status · `--json`
- `font-templates` — List the spatial templates available to a language: built-in arrangements (`lr`/`tb`/`quad`/`stack3`) plus any custom `templates` defined in its `font` block
- `font-import-glyph` — Import a glyph SVG into a language's writing system: preflight it, copy it into the project glyph store, and bind it to a phoneme and/or Unicode codepoint in the language's `font` config block
- `font-build` — Compile a directory of glyph SVGs into a UFO font source · `-o`
- `font-compose` — Compose component glyphs into a precomposed block (a Hangul-style syllable square, an Egyptian quadrat) per a spatial template, baking them into one glyph · `-o`
- `transliterate` — Input method: transliterate romanized/phonemic text into the script's codepoints using the `font` block's glyph→phoneme bindings (longest key wins, so digraph keys like `th`/`ka` beat their prefixes) · `--json`
- `spatial-typst` — Binding-time B: emit a Typst quadrat that arranges component glyphs spatially at layout time (the hieroglyphic path — no precomposed font glyph) · `-o`
- `glyph-draft` — AI text-to-SVG glyph draft: describe a glyph and the model drafts an SVG, which is run through the suitability preflight · `-o`
- `glyph-lint` — Check whether a glyph SVG is suitable for font compilation: does it parse, does it have a fillable outline (not stroke-only / empty), is it free of raster images, is it monochrome

## Principles

- **Forms obey the language; meanings come from the AI; nothing duplicates.**
- AI features are **advisory**: proposal-gated, `--yes`-committed, glosses in
  the project working language.
- **Deterministic everywhere it can be** — generation, validation, allophony,
  stress, romanization, tone, paradigms, and the dedup gate are pure functions;
  the AI calls are thin layers over them.
