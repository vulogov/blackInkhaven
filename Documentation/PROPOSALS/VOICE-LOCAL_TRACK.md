# VOICE-LOCAL — The Voice Is Local (3.28.0 track proposal)

_Inkhaven speaks through programs it does not own: macOS `say`, a Piper
binary downloaded per platform, and `afplay`, `paplay` or PowerShell to
play the result. On Linux and Windows that chain breaks easily, and on a
Mac without Piper it is one system voice. 3.28 moves speech inside
Inkhaven. One neural model, Supertonic 3, runs in the ONNX Runtime
Inkhaven already links for its embeddings, and speaks all five book
languages (English, Russian, German, French and Spanish). The audio is
played through the rodio output Inkhaven already uses for its typewriter
sounds. Russian is spoken with its stress marked, and the same stress
data improves the Inner Poet's Russian metre. Once the model is
downloaded, no external program and no network is needed. The same
engine turns any TXT or EPUB file into WAV or MP3, one file per
chapter._

**Status:** proposed 2026-12-28 for 3.28.0 · phases VL-A … VL-K in four strands · decisions D1–D10 **confirmed 2026-12-28 as proposed** · VL-A, VL-B built 2026-12-28 · VL-C, VL-F, VL-E built 2026-12-29 · VL-D built 2026-12-30 · VL-G, VL-J, VL-K, VL-H built 2026-12-30 · VL-I built 2026-12-31 — track complete

## Spike (28 Dec 2026, outside the repository)

Supertone's Rust example was built against Inkhaven's exact ONNX Runtime
build (`ort =2.0.0-rc.13`, features `ndarray std api-24 download-binaries
tls-native`, as `fastembed` 5.17.4 pulls it). It compiled unchanged.

- **Model:** `supertone-oss-archive/supertonic-3`, revision `aafc6e32`.
  - Four ONNX files: duration predictor, text encoder, vector estimator and vocoder, 392 MB in total. There are ten preset voices of about 290 KB each.
  - The input is characters, through `unicode_indexer.json`, so there is no phonemiser and no espeak-ng (GPL).
  - The output is 44.1 kHz mono.
- **Speed** (Apple M5 Max, one paragraph of about 12 s of speech per language, 8 flow steps):

  | Threads | Time to generate vs. speech length |
  |---|---|
  | 2–4 | 0.13–0.15 |
  | 1 | about 0.27 |

  The model loads in 0.23 s, and the process peaked at about 613 MB of memory.
- **Levels:** peaks at −6 to −9 dBFS with no clipping, average level about −25 dBFS.
- **Listening:**
  - English is good.
  - German, French and Spanish were accepted without checking by ear.
  - Russian with no stress marks puts stress in the wrong place (ре́ка for река́, зву́чит for звучи́т). With a combining acute accent (U+0301) after each stressed vowel it is correct.
  - A `+` before the stressed vowel produces garbage.
- **Crates:** `ort`, `ndarray`, `rayon`, `regex` and `unicode-normalization` are already in the tree. The example also used `hound` (WAV writing) and `rand_distr` (Gaussian noise). Both are small enough to replace with our own code.

**MP3 spike** (same day). `rusty_mp3` 1.8.1 is a pure-Rust MP3 encoder and decoder: Apache-2.0, no dependencies, minimum Rust 1.85, about 1.4M downloads. It encoded the 13 s Russian and 12 s English samples in 11–14 ms, about 900× real time on one core.

| Setting | Bitrate |
|---|---|
| CBR | 64 kbps |
| CBR | 128 kbps |
| VBR (quality 4) | about 85 kbps |

macOS `afinfo` reads all three as valid MPEG Layer III files, 1 ch, 44.1 kHz, with the right lengths. MP3 patents expired in 2017. The LAME bindings (`mp3lame-sys`, `mp3lame-encoder`) are LGPL-3.0 C code, and `shine-rs` and `granule-mp3` are LGPL-2.0, so they were set aside.

## Grounding (verified against 3.28.0-dev at `5f5159b3`)

- **Engines** (`src/tui/tts.rs`): `TtsEngine::{System, Piper, Disabled}`, resolved from `editor.tts.engine` ∈ `auto|piper|system`.
  - `System` wraps macOS `/usr/bin/say` (`src/tui/say.rs`) and is unavailable elsewhere.
  - `Piper` runs a downloaded binary (`src/tui/piper/`, about 6,000 lines: binary download, voice catalog, voice download, LRU cache and synthesis).
  - The public surface is uniform: `speak`, `speak_to_file_blocking`, `is_speaking`, `stop`, `is_ready`, `resolve_voice`, `label` and `kind`.
- **Playback** (`src/tui/piper/synth.rs:207`): `select_play_command` shells out to `afplay` (macOS), `paplay` then `aplay` (Linux), or PowerShell `Media.SoundPlayer` (Windows).
- **rodio 0.20 is already a dependency** (`Cargo.toml:300`, `src/tui/sound.rs`). It plays synthesised typewriter sounds and degrades to silence with no audio device. Linux release builds already need `libasound2-dev`.
- **The ONNX Runtime is already linked:** `ort` 2.0.0-rc.13 through `fastembed` (multilingual embeddings), with downloaded static binaries, on every release platform.
- **Who uses speech:**
  - the read-aloud and save-as-audio editor actions (`editor.tts_read_paragraph`, `editor.tts_save_as_audio`);
  - the voice picker (`tts.voice_picker`);
  - `editor.tts.greeting` and `editor.tts.goodbye`;
  - the Bund word `ink.tts.speak` (policy category `AUDIO`);
  - `inkhaven tts engine|binary|voice|catalog|test`;
  - `inkhaven audiobook` (also needs `ffmpeg`).
- **EPUB reading** (`src/epub_import/`): `package.rs` opens the archive and reads the spine. `xhtml.rs` converts chapter XHTML to Typst, which VL-F can reduce to read-aloud text. `whatlang` is already in the tree for language detection.
- **No MP3 encoder** is in the tree. Save-as-audio writes WAV or Piper's output; `inkhaven audiobook` uses `ffmpeg` for AAC.
- **Russian stress in Inkhaven today:** the Inner Poet honours an author's U+0301 mark (`src/poetry/metre.rs:83`, test `marked_russian_stress_drives_the_beats`) and otherwise guesses. There is no Russian stress dictionary in the tree.
- **Book languages:** `ProseLanguage` covers en/ru/de/fr/es. All five are among Supertonic 3's 31 languages.

## Phases

### Strand 1 — The engine inside

#### VL-A — Supertonic in process
- **A `speech` module** holds the inference: the Unicode indexer, text preprocessing, sentence chunking, the four sessions and the flow-matching loop. It is a port of the archived example's roughly 840 lines, written to Inkhaven's style and tested.
- **A new `TtsEngine::Local` variant** behind the existing uniform surface, so no call site changes. `editor.tts.engine` gains `local`. `auto` prefers `local` when the model is installed.
- **Reproducible output.** The noise is seeded from the text and the voice (D6), so the same paragraph sounds the same every time, and audio can be cached by text.
- **No new crates.** A small WAV writer and a Box–Muller Gaussian replace `hound` and `rand_distr`.
- **Lazy loading.** Sessions load on first use and unload after an idle period (`editor.tts.local.idle_unload_secs`), so the 600 MB stays out of a writing session that never speaks. The thread count can be set (`editor.tts.local.threads`, default 2).
- **Built 2026-12-28.**
  - `src/speech/`: `text` (normalisation, chunking), `noise` (seeded Gaussian), `wav`, `model` (the four sessions); `src/tui/local_tts.rs`: the `Local` engine.
  - `editor.tts.local.{model_dir, threads, idle_unload_secs, steps, pause_secs, fallback_language}`. `model_dir` is a trust-guarded key, so an untrusted project cannot choose the ONNX files Inkhaven loads.
  - Until VL-D the language is detected per text (`whatlang`, falling back to `fallback_language`). Until VL-C playback uses the existing player.
  - Measured through `inkhaven tts test -o`: about 5 s of speech per language in about 1 s wall time, process start and model load included. Two runs of the same text produced byte-identical WAVs.

#### VL-B — The model, installed once
- **`inkhaven tts model install|status|remove`**, and a prompt in the TUI on first use.
  - The download is pinned to revision `aafc6e32` and checked against SHA-256 hashes compiled into Inkhaven. It goes through `netguard`.
  - The size (392 MB plus voices) is shown before it starts.
- **Stored per user, not per project** (D1), like the embedding model, so several projects share one copy.
- **The licence is shown.** The weights are OpenRAIL-M, which allows free use and redistribution but carries use restrictions that must be passed on.
  - `install` prints them, and `status` names the licence.
  - `Documentation/TTS.md` carries the notice.
  - The weights never ship inside the crate, so Inkhaven's Apache-2.0/MIT licence is unaffected.
- **Offline afterwards.** No network call is made at speech time.

- **Built 2026-12-28.**
  - `src/speech/install.rs`: a 17-file manifest (sizes and SHA-256s, checked against the repository tree's LFS SHA-256 and git blob SHA-1 first), streamed to `<file>.part` with a running hash, renamed into place only on a match. Files already verified are skipped, so an interrupted install resumes.
  - `inkhaven tts model install [--yes] | status [--verify] | remove [--yes]`. Removal deletes only manifest files.
  - The licence notice names restriction (e), which requires machine-generated content to be disclosed. D9's voice credit in converted files meets it.
  - The TUI's "TTS unavailable" modals point to `inkhaven tts model install`. A download started from inside the TUI is left for VL-H.
  - `Documentation/TTS.md` carries the notice.

#### VL-C — Playback in process
- **rodio plays the samples directly.** No `afplay`, `paplay`, `aplay` or PowerShell.
- **Streaming.** The first sentence plays while the next is generated. At 0.15× real time the listener never waits after the first sentence.
- **Controls.** Stop, and skip to the next or previous sentence (keys confirmed at build time, D8). With no audio device, speech reports that clearly instead of failing silently.

- **Built 2026-12-29.**
  - The text is split into sentences (`speech::text::sentences`). A generator thread synthesises them, starting from the sentence being heard, then any skipped-over ones. A player thread owns the rodio output and plays each sentence as soon as it is ready; audio already made is reused when the listener goes back.
  - D8 keys: in the read-aloud window, `→`/`n` next sentence, `←`/`p` previous; any other key stops, as before. The window shows `sentence i/n`. No editor chord is taken, because the window is modal.
  - With no output device, speech fails with a message naming `editor.tts.play_command` and `tts test -o`. An explicit `play_command` keeps the whole-WAV external-player path.
  - Piper and the macOS voice are unchanged; they leave with VL-I.

#### VL-D — Language and voice
- **Language.** The language comes from the book's language (`ProseLanguage`), and a paragraph inside a `#lang("de")[…]` span of a real language uses that language.
- **Conlang spans.** A conlang span is read according to D4.
- **Voices.** The ten preset voices are F1–F5 and M1–M5. `editor.tts.voice: "F1"` sets the voice, and a book can set its own.
- **The voice picker** lists the presets and plays a sample sentence in the book's language for the selected voice.

**Built 2026-12-30.** The read-aloud text carries language switches (two Unicode noncharacters around a language code, `speech::lang_tag`); the local engine cuts it into per-language pieces with a voice each, and the other engines strip them. Paragraphs take the project's `language` (one of the five), free text is detected outside foreign spans. `#lang` keys naming any of the model's 31 languages are real languages; a conlang span is read in `na` when romanised and dropped when in its own script (D4 — Inkhaven has no script-to-romanisation map). Voice order: an explicit preset in `editor.tts.voice`, then `editor.tts.local.voices[lang]`, then the built-in choice — **M1 for Russian** (the author judged F1 unnatural for Russian by ear on 29 Dec 2026), F1 otherwise; `editor.tts.local.book_voices[<slug>]` gives a book its own. The voice picker shows the presets for the local engine, `p`/Space plays the sample sentence in the book's language, Enter sets the session voice. A foreign span inside a sentence is synthesised as its own piece, without the sentence pause, in the paragraph's voice (one narrator; the first build switched M1 → F1 → M1 mid-sentence for a German span in Russian prose, which is wrong).

### Strand 2 — Said right

#### VL-E — Russian stress
- **A stress pass runs before Russian text reaches the model.** It inserts U+0301 after the stressed vowel of every word of more than one syllable, in this order:
  1. the author's own mark (as the Inner Poet already honours);
  2. ё, which is always stressed;
  3. the stress dictionary (D3);
  4. no mark, leaving the model to guess.
- **Homographs** (за́мок / замо́к) are left to the author.
  - `inkhaven tts stress <paragraph|chapter> [--json]` prints the marked text, the unknown words and the homographs, most frequent first.
  - The author fixes a word once with a pronunciation override (VL-G) or a mark in the prose.
- **The marks never reach the manuscript or the exports.** They exist only in the text handed to the model.
- **The Inner Poet gains the same dictionary,** so Russian metre and rhyme use real stress instead of the heuristic when the author has not marked a word.

**Built 2026-12-29.** D3 settled on **RUAccent** (`ruaccent/accentuator`, MIT, revision `b78ae5ea`): `dictionary/accents.json.gz` (3.19M forms), `omographs.json.gz` (19.7k) and `yo_words.json.gz` (85.6k), pinned by SHA-256 in the model manifest under `stress/ru/` (21.7 MB) and compiled once into a front-coded `stress/ru/ru-stress.bin` (24 MB). Silero Stress was set aside: its code is MIT, but its Russian data ships only inside a TorchScript model (`accentor.pt`), which Inkhaven cannot run. tsnorm's data is Wiktionary's (CC BY-SA). `src/speech/stress.rs` marks on the synthesis thread (`editor.tts.local.russian_stress`, default on). Homographs take the dictionary's default reading and are reported, rather than left unmarked, because the unmarked model guesses worse; after в / на (and through the numerals and adjectives that follow) a homograph ending in -у / -ю takes its final-stress reading (в … году́). `inkhaven tts stress <path>|--text … [--json]` reports unknown words and homographs. Russian numbers after a genitive preposition decline (около двадцати одного процента). The Inner Poet's metre and rhyme use `Stress::mark_for_metre` for unmarked Russian words. Checked against the VL-F sentence: every word marked as a native speaker would.

**Follow-up 2026-12-30** (after listening tests). Even with stress marked, Supertonic gave Russian numbers a foreign accent: unstressed е / я at full value ("дье-вья-тсот") and a hard т in пятьдесят. `src/speech/phonetic.rs` now rewrites **number words only** as they are said, after the marks (девятьсо́т → дивитсо́т, пятьдеся́т → пидися́т, четвёртом → читвёртом; `editor.tts.local.russian_phonetic`, default on). Rewriting all prose was tried and rejected by ear: it sounded more foreign and shifted stress (о́сенью). Homographs gained genitive readings: after a genitive preposition, through adjectives, a word in -и / -ы takes its genitive singular (у реки́) and a noun with no ending its genitive plural (у воро́т); the noun that ends a prepositional phrase is followed by the same genitive (на берегу́ реки́). из-за / из-под are unstressed. The compiled dictionary format is now `INKSTRS3` and rebuilds itself. Known miss: против пу́гал is read пуга́л.

#### VL-F — One read-aloud text
- **One builder for every speech path.** Read-aloud, save-as-audio, `ink.tts.speak` and the voice-picker sample all use it.
- **Markup.** Typst markup and the leading heading are removed; `#lang` spans are handled per VL-D.
- **Citations.** `@key` citations are read as their CSL in-text form ("Hale, 2021") or dropped (`editor.tts.citations: spoken|silent`). Today they are read aloud as written.
- **Footnotes** are left out.
- **Numbers, dates and common abbreviations** are expanded per language. Supertonic's own normaliser is basic, and its source says so ("TODO: Need advanced normalizer").

**Built 2026-12-29.** `src/speech/aloud.rs` (the builder), `src/speech/normalise.rs` (abbreviations, ISO and written dates, ordinals, Russian years in case, times, ranges, money, percentages, numbers) and `src/speech/numbers.rs` (cardinals and ordinals in five languages, Russian ordinals in ten case forms). `editor.tts.citations: spoken|silent`; spoken citations go through `CiteLinker::restore_spoken`, which drops numeric ones. Expansion runs only for the local engine (`say` and Piper spell numbers themselves). The audiobook's `typst_to_plain` now uses the builder too. Language detection was tightened on the way: mostly-Cyrillic text is Russian, and `whatlang` chooses only among the other four, falling back below 0.5 confidence (short German and Spanish sentences had been read as English). There is no voice-picker sample in the code, so that surface does not exist yet. Roman numerals and units are not expanded.

#### VL-G — Pronunciation overrides
- **A `say:` field on Glossary, Characters and Places entries** gives a respelling in the book's language. For Russian it may carry the acute mark.
- It is applied whole-word, case-insensitively, before the stress pass, so an invented name is said the way the author hears it.

**Built 2026-12-30.** `src/speech/say.rs`. `say:` is a string (the entry's own name: a Characters / Places entry's title, a Glossary entry's `term`) or a map of word forms, so a declined Russian name can list its cases; a Typst entry body carries it as a `// say: …` line. Applied to the read-aloud text of the manuscript (read-aloud and save-as-audio in the editor, `tts test` and `tts stress` in a project), longest form first, skipping language tags, before the stress and phonetic passes. Non-local engines get the respelling with the stress marks removed. The greeting, goodbye and `ink.tts.speak` are not manuscript text and do not use it.

### Strand 3 — Where speech is used

#### VL-H — Every speech surface on the local engine
- **These all run on `local`:**
  - read-aloud;
  - save-as-audio (WAV);
  - the greeting and goodbye;
  - `ink.tts.speak`;
  - `inkhaven tts test`.
- **Read from the cursor.** It continues through the following paragraphs, highlights the paragraph being read, and keeps the editor usable while it plays. `Esc` or the read-aloud chord again stops it.
- **`inkhaven tts engine`** reports the model, the voice, the thread count and the playback device.

**Built 2026-12-30.** Every surface already went through `TtsEngine`; `doctor --tts-test` now hands over to `tts test` when the engine is local, and `doctor --voices` lists the presets first. Read from the cursor is **`Ctrl+B ,`** in the editor (D8: `Ctrl+B D` is LANG-3 translate in the editor, so the free `,` was taken; it can be rebound as `editor.tts_read_from_cursor`): the text from the cursor's word, then the book's following prose paragraphs (`App::read_on`, polled each frame), no modal, `♪` on the tree row, Esc / `Ctrl+B ,` / `Ctrl+B S` stop. `tts engine` adds the voice per language and book voices, language, threads, steps, pause, idle unload, the stress dictionary and the default output device (cpal through rodio). The VL-B "prompt on first use" is the `TtsInstallOffer` modal: once a session, when the model is missing and the engine is `auto` or `local`; `y` downloads on a background thread (progress on the status line) and re-resolves the engine when verified.

#### VL-I — The external engines step back
- **`auto` resolves local, then the macOS system voice** (D5). The Piper binary path is deprecated in 3.28:
  - its commands still work, with a notice;
  - its code and the external player commands are removed in 3.29.
- **`inkhaven audiobook` is unchanged** in this track (D7).

**Built 2026-12-31.** `TtsEngine::resolve`: `auto` (and an unknown value) is `Local` when the model is installed, else `System`; the pre-3.28 chain (`resolve_legacy`) is gone, so a working Piper binary no longer pulls `auto` to Piper. Only `engine: "piper"` reaches it. `tui::tts::deprecation_notice` speaks for an explicit `piper`, and for a Piper voice id (`en_US-lessac-medium`) left in `editor.tts.voice` under `auto`, which would otherwise silently become a `say` voice name: the editor opens with the notice on the status line, and `tts engine`, `tts test` and `audiobook` print it. `tts binary|voice|catalog` print `PIPER_DEPRECATED` on stderr and otherwise work as before. `tts engine` looks for the Piper binary only when the engine is `piper`. The audiobook pipeline is untouched; it resolves the engine like every other surface. Removal in 3.29: `src/tui/piper/`, the Piper keys of `editor.tts`, the three CLI groups, the `Ctrl+B Shift+V` Piper catalog view and `select_play_command`.

### Strand 4 — Files to speech

#### VL-J — TXT and EPUB to WAV
- **`inkhaven tts convert <file.txt|file.epub> [-o <file|dir>] [--lang en|ru|de|fr|es] [--voice F1] [--format wav|mp3]`.** It needs no project: it reads any file and writes audio.
- **EPUB.** The spine is read in order through `epub_import::package`. Each chapter becomes one numbered file (`01 - <title>.wav`), and `--single` joins them into one. The navigation titles name the files. Front matter with no text (cover, contents) is skipped.
- **TXT.** The file is UTF-8, or detected and decoded through `encoding_rs`, already in the tree. It produces one file, or with `--split` a file per heading-like line (`Chapter 3`, `Глава 3`, `Kapitel 3`, `Chapitre 3`, `Capítulo 3`, or a custom `--split-regex`).
- **Language.** `--lang` sets it. Without the flag it is detected per chapter with `whatlang` (already in the tree) and printed, and a language outside the five is an error naming the flag.
- **Read-aloud text.** The VL-F builder is used, so EPUB footnote links, page numbers and markup are not read out, and the Russian stress pass (VL-E) applies.
- **Long books.** Audio streams to disk sentence by sentence, so memory stays flat. A finished chapter file is kept, and an interrupted run resumes at the next chapter (`--resume`). Progress shows chapter, sentence and estimated time left.
- **`--dry-run`** prints the chapters, their languages, word counts and the estimated audio length without synthesising anything.
- **In the TUI.** Save-as-audio gains the same WAV/MP3 choice.

**Built 2026-12-30.** `src/speech/convert.rs` (EPUB spine through the importer's `xhtml_to_typst`, TXT decoding and escaping, the heading-line split, strict language detection, file names) and `src/cli/tts_convert.rs` (the synthesis loop; `speech::wav::WavWriter` streams to a `.part` file). Chapter files are titled by the chapter's first heading, not the EPUB navigation document, which the importer does not parse. Front matter is skipped when it has no spoken words or is titled as a contents page. `--format mp3` and the TUI's WAV/MP3 choice wait for VL-K. Checked on a generated EPUB (cover, contents, two chapters with a footnote and a page number) and a Windows-1251 Russian TXT with `--split`, `--resume` and `--single`.

#### VL-K — MP3
- **`--format mp3`** encodes in process with `rusty_mp3`. The default is 64 kbps mono CBR, which is plenty for speech; `--bitrate` and `--vbr <0-9>` change it.
- **Tags.** Each file gets a minimal ID3v2 tag written by Inkhaven: title, album (the book's title), artist (the EPUB author), track number and a comment naming the synthetic voice (D9).
- **A second pass on its own.** `inkhaven tts encode <in.wav|dir> [-o …] [--bitrate …]` converts existing WAV files, including earlier `convert` output and save-as-audio files.
- **No `ffmpeg`, no LAME,** and no external encoder on any platform.

**Built 2026-12-30.** `src/speech/mp3.rs`: `Mp3Writer` streams PCM through `rusty_mp3` 1.8 (CBR frames leave the bit-reservoir assembler as they are made, so memory stays flat) after an ID3v2.3 tag written by Inkhaven (UTF-16 text: TIT2, TALB, TPE1, TRCK, COMM, TSSE), and writes the completed Info/Xing frame over the first frame at `finish`. `speech::wav` gained a `LIST INFO` chunk on `convert`'s WAV files and a streaming `Reader` (8/16/24/32-bit PCM and float, mono or stereo) that `tts encode` uses, so tags carry from WAV to MP3. `tts convert --format mp3 [--bitrate | --vbr]`; `tts encode <wav|dir> [-o] [--bitrate | --vbr]`. In the TUI, save-as-audio defaults to `.wav` with the local voice or Piper (it wrote WAV data under an `.aiff` name before) and Tab switches to `.mp3`; `say` keeps AIFF. Checked: MP3s decode to the input length (rusty_mp3's own decoder in the tests; macOS `afinfo` on real chapters).

## Dependency and cost posture
- **Crates:** one new, `rusty_mp3` (Apache-2.0, pure Rust, no dependencies). `ort`, `ndarray`, `rodio`, `rayon`, `regex`, `unicode-normalization`, `whatlang` and `encoding_rs` are already in the tree.
- **Download:** about 395 MB once per user, on request, pinned and hashed.
- **Stress dictionary:** downloaded with the model if its licence allows (D3).
- **Memory:** about 600 MB while the model is loaded, released when idle.
- **Network:** model installation only, through `netguard`. No LLM calls.
- **On disk:** the model directory, and an optional `say:` field. No format breaks.

## Risks
- **Upstream is archived.** Supertone no longer maintains Supertonic, so the code and weights are frozen and there will be no fixes. Inkhaven carries the inference code itself and pins the weights by revision and hash. D2 decides whether Inkhaven also keeps a mirror in case the archive moves.
- **Unverified:**
  - German, French and Spanish quality, which wasn't checked by ear;
  - speed on a slower x86 laptop;
  - Linux and Windows.

  The build plan starts with a timing run on each release platform.
- **Coupling to `fastembed`.** `ort` is a release candidate pinned by `fastembed`. A `fastembed` upgrade that moves `ort` must be checked against the speech module too.

## Recommended order
1. **VL-A, VL-B** — the engine and the model install, with `inkhaven tts test` working on all three platforms.
2. **VL-C** — in-process playback, which retires the external players.
3. **VL-F, VL-E** — the read-aloud text, then Russian stress (the Inner Poet change last).
4. **VL-D, VL-G** — language, voices, overrides.
5. **VL-J, VL-K** — TXT and EPUB conversion, then MP3. VL-K's `tts encode` can land as soon as VL-A writes WAV.
6. **VL-H, VL-I** — every surface on the local engine, then deprecate Piper.

## Decisions — confirmed 2026-12-28 (all ten as proposed)
- **D1 — where the model lives.**
  - **Confirmed:** one copy per user, in Inkhaven's data directory, shared by all projects.
  - Alternative: inside each project, which is simpler to delete but duplicates 400 MB.
- **D2 — where the weights come from.**
  - **Confirmed:** the Hugging Face archive at the pinned revision, verified by hash.
  - Alternative: also attach a mirror to Inkhaven's GitHub releases. OpenRAIL-M allows redistribution if its restrictions travel with it.
- **D3 — the Russian stress dictionary.** Candidates to verify at build time: Silero Stress (MIT, about 4M word forms), tsnorm (MIT), and the Koziev NLP datasets (reported CC0, unconfirmed).
  - **Confirmed:** the first whose licence checks out as permissive, compiled to a compact file downloaded with the model.
  - Alternative: no dictionary, only author marks and ё.
- **D4 — conlang spans aloud.**
  - **Confirmed:** read the span's romanization in Supertonic's language-agnostic mode (`na`).
  - Alternatives: skip the span silently, or read its gloss instead.
- **D5 — the fallback order.**
  - **Confirmed:** `auto` = local, then macOS `say`. Piper is deprecated in 3.28 and removed in 3.29.
  - Alternative: keep Piper as a supported engine.
- **D6 — reproducible audio.**
  - **Confirmed:** noise seeded from the text and voice.
  - Alternative: random each time, as upstream does.
- **D7 — the audiobook.**
  - **Confirmed:** out of scope for 3.28, unchanged.
  - Alternative: switch it to the local engine and write one WAV per chapter with a chapter list, with no ffmpeg.
- **D8 — keys.** **Confirmed:** the read-from-cursor and sentence-skip keys are confirmed against `KEYBINDING.md` at build time. The existing chords keep their meaning.

- **D9 — the voice credit in converted files.**
  - **Confirmed:** every MP3 tag and the `convert` summary name the synthetic voice ("Supertonic 3, voice F1").
  - Alternative: no credit.
- **D10 — where `convert` lives.**
  - **Confirmed:** under `inkhaven tts`, beside `encode` and `test`.
  - Alternative: a top-level `inkhaven speak`.

## Relationship to the other tracks
REVISE-SHIP sent the book out in every format a reader holds. VOICE-LOCAL makes the book audible without leaving Inkhaven. It reuses:
- the ONNX Runtime from the embeddings, and rodio from the typewriter sounds;
- the CSL formatter (RS-K) for spoken citations;
- the Inner Poet's stress convention, which it repays with a real Russian stress dictionary.

Kept for later: the Bund hook and debugger work, plan-vs-page tension overlays, and (per D7) any audiobook rework.
