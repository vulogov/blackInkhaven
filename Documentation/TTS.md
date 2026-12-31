# Speech — the built-in voice

From 3.28 Inkhaven speaks with a neural voice that runs inside the program:
**Supertonic 3**, on the same ONNX Runtime Inkhaven already uses for its
embeddings. It reads English, Russian, German, French and Spanish with ten
preset voices (`F1`–`F5`, `M1`–`M5`). Once the model is installed, no external
program and no network connection is needed to speak.

## Install

```
inkhaven tts model install        # asks to accept the licence; --yes skips the question
inkhaven tts model status         # where it is and which files are present
inkhaven tts model status --verify  # hash every file against the pinned SHA-256s
inkhaven tts model remove         # delete the model's files (nothing else)
```

- **One copy per user**, shared by every project, in
  `<data_dir>/inkhaven/speech/supertonic-3/` (on macOS
  `~/Library/Application Support/dev.inkhaven.inkhaven/speech/supertonic-3/`).
  `editor.tts.local.model_dir` moves it; an untrusted project cannot.
- **About 423 MB**: four ONNX files, ten voices of about 290 KB each, and the 22 MB Russian stress dictionary.
- **Pinned.** The download comes from the Hugging Face archive
  `supertone-oss-archive/supertonic-3` at revision `aafc6e32`, and every
  file's size and SHA-256 are compiled into Inkhaven. A file that does not
  match is refused and nothing is installed in its place.
- **Resumable.** An interrupted install picks up where it stopped: files
  already verified are skipped.
- Downloads go through the same address guard as the research fetchers
  (public addresses only, redirects checked).
- **From the editor** (3.28 VL-H). The first time in a session that you
  read aloud, read on or save as audio while the model is missing and
  `editor.tts.engine` is `auto` or `local`, Inkhaven offers the download and
  shows the licence. `y` downloads in the background (progress on the status
  line) and switches to the built-in voice when it is verified; `n` goes on
  with the current engine and does not ask again that session.
  `editor.tts.engine: "system"` stops the offer.

## Use

`editor.tts.engine: "auto"` (the default) uses the built-in voice when the
model is installed, then the macOS system voice. `"local"` forces it.

**Piper is deprecated** (3.28 VL-I). `auto` no longer tries it, even when a
Piper binary is installed. `engine: "piper"` and the `inkhaven tts binary`,
`tts voice` and `tts catalog` commands still work, with a notice. A Piper
voice id left in `editor.tts.voice` (`en_US-lessac-medium`) under `auto` gets
a notice too, in the editor's status line and in `tts engine`. Piper's code,
its settings (`binary_path`, `voices_dir`, `catalog_url`, `play_command`, …)
and the external player commands (`afplay`, `paplay`, `aplay`, PowerShell)
are removed in 3.29. `inkhaven audiobook` is unchanged in 3.28. Settings live under `editor.tts.local` (threads, idle unload, steps,
pause, fallback language); see [CONFIGURATION.md](CONFIGURATION.md).

- **Language** (3.28 VL-D). A paragraph is read in the book's language
  (the project's `language`, when it is English, Russian, German, French or
  Spanish); other text, such as the greeting or a script's string, is
  detected. A `#lang("de")[…]` span of a real language is read in that
  language (any of the model's 31: `de`, `de-AT`, `german`, `it`, …). A
  conlang span is read as written in the model's language-agnostic mode when
  it is romanised (decision D4); a span in the conlang's own script is left
  out, since the model cannot read it.
- **Voice.** An explicit preset in `editor.tts.voice` (`"M2"`) is used for
  every language. Otherwise each language takes its own:
  `editor.tts.local.voices: { de: "F2" }`, else the built-in choice — **M1
  for Russian** (by ear it is the natural Russian voice; F1 is not), F1 for
  the others. One narrator reads a paragraph: a foreign span changes the
  language, not the voice. A book can have its own voice:
  `editor.tts.local.book_voices: { "the-salt-road": "M3" }` (by book slug).
- **The voice picker** (`Ctrl+B Shift+V`) lists the ten presets. `p` or
  Space plays a sample sentence in the book's language with the selected
  voice; Enter makes it the voice for the session.
- The model loads on the first speech and is dropped after five idle
  minutes, so a session that never speaks never loads it.
- The same text and voice always give the same audio.
- **Playback is inside Inkhaven** (3.28 VL-C), through the same audio output
  as the typewriter sounds: no `afplay`, `paplay`, `aplay` or PowerShell. The
  text is read sentence by sentence; the first sentence starts as soon as it
  is made, and the rest are made while you listen. In the read-aloud window
  `→`/`n` and `←`/`p` move by sentence. With no audio output device, speech
  says so instead of staying silent. Setting `editor.tts.play_command` keeps
  the old route (whole text to a WAV, then that command).
- `inkhaven tts test "A phrase." [--voice M1] [-o out.wav]` tries it, and
  prints the text it actually speaks when that differs from the phrase.
  `inkhaven doctor --tts-test` does the same when the built-in voice is in
  use, and `doctor --voices` lists its presets before the macOS voices.
- **Read on from the cursor** (3.28 VL-H, `Ctrl+B ,` in the editor). Reading
  starts at the cursor's word and goes on through the following paragraphs
  of the book, in order, with no modal: you can keep moving, reading and
  editing while it plays. The paragraph being read is marked `♪` in the tree
  and named on the status line. `Esc`, `Ctrl+B ,` or `Ctrl+B S` stops it.
  It works with every engine.
- **`inkhaven tts engine`** reports, for the built-in voice, the voice for
  each language and any book voices, the project language, threads, steps,
  pause and idle unload, the Russian stress dictionary, and the audio device
  read-aloud will play on.
- **What is read** (3.28 VL-F). Every speech path (read-aloud, save-as-audio,
  `ink.tts.speak`, the greeting and goodbye, `tts test`, the audiobook) reads
  the same text:
  - the paragraph's title, Typst markup, comments, labels, images and
    footnotes are left out; emphasis, links and `#lang` spans keep their
    words;
  - `@key` citations are read in the project's citation style ("Hale 2021,
    page 3") or left out with `editor.tts.citations: "silent"`. A key the
    Sources book does not know is never read as "at hale…";
  - numbers, dates, times, money, percentages and common abbreviations are
    spelt in the text's language, which the model cannot do itself:
    `в 1984 г.` → в тысяча девятьсот восемьдесят четвёртом году, `Am 5. März`
    → am fünften März, `Dr.` → Doctor, `p. 12` → page twelve, `12,50 €` →
    zwölf Euro und fünfzig Cent. Russian years and dates take the case the
    surrounding words ask for (году, года, к восьмому марта).
  - The language is detected per text: mostly Cyrillic is Russian, otherwise
    the best of English, German, French and Spanish. A sentence too short to
    be sure of uses `editor.tts.local.fallback_language`. 3.28 VL-D takes the
    book's language instead.
  - Not handled: Roman numerals, units (`km`, `kg`), and phone numbers, which
    are read as ranges. Write the words out where it matters.
- **Russian stress** (3.28 VL-E). The model reads Russian correctly only when
  each stressed vowel carries a combining acute accent (U+0301), `река́`;
  without it the stress lands wrong and the unstressed vowels are not
  reduced. Inkhaven adds the marks just before synthesis — they never reach
  the manuscript or the exports. Per word:
  1. a mark the author wrote wins;
  2. a word of one syllable gets none;
  3. ё is always the stress, and a word the dictionary spells with ё is read
     with it (четвертом → четвёртом);
  4. the Russian stress dictionary (RUAccent, about 3.2 million word forms,
     installed with the model) gives the stress. A homograph (за́мок /
     замо́к) gets the dictionary's usual reading, except after в / на, where a
     word ending in -у / -ю takes the final stress (в году́, в лесу́), and
     after a genitive preposition (у, до, из, без, для, около, …), where a
     word ending in -и / -ы takes the genitive singular (у реки́, без воды́)
     and a noun with no ending its genitive plural (у воро́т, not во́рот),
     as it does right after the noun that ends a prepositional phrase (на
     берегу́ реки́);
  5. a word the dictionary does not know (an invented name) is left to the
     model.

  `inkhaven tts stress <path>` (a book, chapter or paragraph slug path, `.`
  for every book) or `inkhaven tts stress --text "…"` prints the marked text,
  the unknown words and the homographs, most frequent first (`--json` for
  all of them). Fix a word by writing the mark into the prose (`за́мок`);
  `inkhaven tts test` prints the marked text it speaks. Switch the pass off
  with `editor.tts.local.russian_stress: false`.
- **Russian as it is said** (3.28 VL-E). Even with the stress marked, the
  model gives every Russian letter its full value: unstressed е and я come
  out as "дье-вья-тсот", and the soft т of пятьдесят stays hard. After the
  marks, number words (cardinal and ordinal, written or spelled from
  digits) are rewritten closer to the pronunciation: an unstressed е
  or я after a consonant, outside the last syllable, becomes и, ть before д
  is read as д and ть before с as т (девятьсо́т → дивитсо́т, пятьдеся́т →
  пидися́т, четвёртом → читвёртом). Words with no known stress, and the last
  syllable of every word, are left as written; so is ordinary prose, which
  sounded more foreign rewritten. `inkhaven tts test` prints
  the rewritten text. Switch it off with
  `editor.tts.local.russian_phonetic: false`.
- **Names as the author says them** (3.28 VL-G). A Characters, Places or
  Glossary entry may carry a `say:` field: a respelling in the book's
  language, which may carry the stress mark for Russian.

  ```hjson
  // A Characters entry titled "Арани"
  { say: "Ара́ни" }
  // A declined name: one respelling per word form
  { say: { Кайрен: "Ка́йрен", Кайрена: "Ка́йрена", Кайреном: "Ка́йреном" } }
  // A Glossary entry
  { term: "Ostrel", say: "OST-rel" }
  ```

  An entry body in Typst carries it on a line of its own: `// say: OST-rel`.
  The bare value belongs to the entry's name (its title; a Glossary entry's
  `term`). Each form is replaced whole-word and case-insensitively when the
  manuscript is read aloud or saved as audio, before the stress pass, so the
  author's marks win; the longer form wins where two overlap ("Kel Varan"
  before "Kel"). A declined form not listed is read as written. The other
  engines get the respelling without the stress marks. `inkhaven tts test`
  and `inkhaven tts stress`, run in a project, apply the same overrides and
  `tts test` reports how many there are.
- Numbers after a genitive preposition decline: `около 21 %` → около
  двадцати одного процента, `до 5 человек` → до пяти человек.
- **The Inner Poet** uses the same dictionary when it is installed, so
  Russian metre and rhyme follow real stress where the author has not marked
  a word.

## Convert a TXT or EPUB file (3.28 VL-J)

`inkhaven tts convert <file.txt|file.epub>` reads a file aloud into WAV with
the local voice. It needs no project; run inside one, it uses that
project's `editor.tts.local` settings (model directory, voices, steps).

```sh
inkhaven tts convert river.epub                 # river/01 - The Ferry.wav, …
inkhaven tts convert river.epub --single        # river.wav
inkhaven tts convert kniga.txt                  # kniga.wav
inkhaven tts convert kniga.txt --split -o kniga # one file per "Глава 3" line
inkhaven tts convert river.epub --dry-run       # chapters, languages, length
```

- **EPUB.** The spine is read in order. Each chapter becomes
  `NN - <title>.wav` in a directory named after the file (or `-o <dir>`);
  the title is the chapter's first heading. A document with no text (a
  cover) or titled as a contents page is skipped. Footnote marks and
  footnotes, images and markup are not read out.
- **TXT.** UTF-8, UTF-16 with a byte-order mark, or a legacy 8-bit file
  (Windows-1251 when it reads as Cyrillic, else Windows-1252; the encoding
  is printed). One file, or with `--split` one per heading line: `Chapter 3`,
  `Part II`, `Глава 3`, `Часть 2`, `Kapitel 3`, `Chapitre 3`, `Capítulo 3`,
  optionally followed by a title. `--split-regex '<regex>'` sets your own.
- **Language.** `--lang en|ru|de|fr|es`, or detected per chapter (a chapter
  too short to tell takes the book's). A text reliably in another language
  is refused, naming it, until `--lang` is given.
- **Voice.** `--voice M1` (a preset), or the voice for the language as in
  the editor (`editor.tts.local.voices`, M1 for Russian, F1 otherwise).
  `--rate <wpm>` sets the pace. Russian gets the stress and number passes.
- **Long books.** Audio is written sentence by sentence to
  `<file>.wav.part` and renamed when the chapter is done, so memory stays
  flat. `--resume` keeps every finished chapter file and goes on from the
  next. The progress line shows the chapter, the sentence and the time left.
  One WAV holds at most about 13 hours; split longer books.
- **The summary** names the synthetic voice ("Supertonic 3, voice M1").
- **Tags.** Each WAV carries a `LIST INFO` chunk: the chapter title, the
  book title, the EPUB author, the track number and the voice credit.

## MP3 (3.28 VL-K)

MP3 is encoded in process by `rusty_mp3` (pure Rust, Apache-2.0): no
`ffmpeg`, no LAME, nothing to install, the same on every platform.

```sh
inkhaven tts convert river.epub --format mp3             # river/01 - The Ferry.mp3, …
inkhaven tts convert river.epub --format mp3 --vbr 4     # variable bitrate
inkhaven tts encode river/                               # every .wav in it → .mp3
inkhaven tts encode audio/walk.wav -o walk.mp3 --bitrate 96
```

- **Quality.** 64 kbps mono CBR by default, plenty for one voice (about
  29 MB an hour). `--bitrate <kbps>` (32 … 320) or `--vbr <0-9>` (0 best,
  9 smallest) changes it.
- **Streaming.** Frames go to disk as the encoder releases them, so a long
  chapter keeps memory flat; the Info frame at the start is completed when
  the file is done, so players show the exact length and can seek. `--resume`
  and `--single` work as for WAV.
- **Tags.** Each MP3 starts with an ID3v2.3 tag: title (the chapter, or the
  book in `--single`), album (the book), artist (the EPUB author), track
  (`3/12`) and a comment naming the synthetic voice ("Supertonic 3, voice
  M1 — synthetic speech").
- **`tts encode`** converts WAV files you already have: `convert` output,
  save-as-audio files or any 8/16/24/32-bit or float WAV, mono or stereo, at
  an MP3 sample rate (44.1 or 48 kHz and the lower MPEG rates). The WAV's
  own tags carry over; otherwise `03 - Title.wav` gives the title and track
  and a directory gives the album. The WAV files are kept.
- **In the editor.** `Ctrl+B Shift+R` (save paragraph as audio) offers a
  `.wav` path with the local voice; Tab switches it to `.mp3` and back. The
  MP3 is tagged with the paragraph and book titles and the voice credit.

## Licence

The inference code Inkhaven carries is MIT, like the upstream example it was
ported from. **The model weights are licensed under the BigScience Open
RAIL-M licence**, which Inkhaven does not ship: each user downloads the
weights under that licence, and the full text is saved as `LICENSE` beside
them. Use is free, including commercial use, and redistribution is allowed,
but the licence's use restrictions (its Attachment A) bind you and anyone you
pass the model or its output to. Among them:

- **audio you publish must say clearly that it is machine generated**
  (restriction e). Files Inkhaven converts name the synthetic voice in their
  tags for this reason (decision D9);
- no impersonating a person without their consent (g);
- no use that breaks the law, harms minors, defames or harasses, spreads
  verifiably false information to harm others, or discriminates (a, b, c, f,
  i, k).

Read the full list in `LICENSE` before publishing audio made with it.

The Russian stress dictionary is [RUAccent](https://huggingface.co/ruaccent/accentuator)
by Den4ikAI, under the MIT licence (its statement is saved as
`stress/ru/README.md` beside the model). Inkhaven downloads three of its
files at a pinned revision, checks their SHA-256, and compiles them once into
`stress/ru/ru-stress.bin` (about 24 MB).

The upstream project is archived. Inkhaven pins the weights and carries the
inference code itself, so it does not depend on further upstream releases.
