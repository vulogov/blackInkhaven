//! Text preparation for Supertonic: the normalisation the model was trained on,
//! the language wrapper, and sentence chunking.  Ported from Supertone's archived
//! example (MIT); regexes are compiled once.

use std::sync::LazyLock;

use regex::Regex;
use unicode_normalization::UnicodeNormalization;

/// Languages Supertonic 3 was trained on (`na` = language-agnostic).
pub const MODEL_LANGS: &[&str] = &[
    "en", "ko", "ja", "ar", "bg", "cs", "da", "de", "el", "es", "et", "fi", "fr", "hi", "hr", "hu",
    "id", "it", "lt", "lv", "nl", "pl", "pt", "ro", "ru", "sk", "sl", "sv", "tr", "uk", "vi", "na",
];

pub fn is_model_lang(lang: &str) -> bool {
    MODEL_LANGS.contains(&lang)
}

static EMOJI: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"[\x{1F600}-\x{1F64F}\x{1F300}-\x{1F5FF}\x{1F680}-\x{1F6FF}\x{1F700}-\x{1F77F}\x{1F780}-\x{1F7FF}\x{1F800}-\x{1F8FF}\x{1F900}-\x{1F9FF}\x{1FA00}-\x{1FA6F}\x{1FA70}-\x{1FAFF}\x{2600}-\x{26FF}\x{2700}-\x{27BF}\x{1F1E6}-\x{1F1FF}]+").unwrap()
});
static SPACE_BEFORE_PUNCT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r" ([,.!?;:'])").unwrap());
static WHITESPACE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+").unwrap());
static ENDS_WITH_PUNCT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"[.!?;:,'"\u{201C}\u{201D}\u{2018}\u{2019})\]}…。」』】〉》›»]$"#).unwrap()
});
static PARAGRAPH_BREAK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\n\s*\n").unwrap());
static SENTENCE_END: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"([.!?…])\s+").unwrap());

/// Normalise `text` and wrap it in the model's `<lang>…</lang>` tags.
///
/// NFKD is deliberate: the indexer has entries for combining marks, so ё
/// becomes е + U+0308 and an author's stress mark (U+0301) survives as a
/// separate code point the model reads.
pub fn prepare(text: &str, lang: &str) -> Result<String, String> {
    if !is_model_lang(lang) {
        return Err(format!("the speech model has no language `{lang}`"));
    }
    let mut t: String = text.nfkd().collect();
    t = EMOJI.replace_all(&t, "").into_owned();
    for (from, to) in [
        ("–", "-"),
        ("‑", "-"),
        ("—", "-"),
        ("_", " "),
        ("\u{201C}", "\""),
        ("\u{201D}", "\""),
        ("\u{201E}", "\""),
        ("«", "\""),
        ("»", "\""),
        ("\u{2018}", "'"),
        ("\u{2019}", "'"),
        ("´", "'"),
        ("`", "'"),
        ("[", " "),
        ("]", " "),
        ("|", " "),
        ("/", " "),
        ("#", " "),
        ("→", " "),
        ("←", " "),
        ("@", " at "),
        ("e.g.,", "for example, "),
        ("i.e.,", "that is, "),
    ] {
        t = t.replace(from, to);
    }
    for sym in ["♥", "☆", "♡", "©", "\\"] {
        t = t.replace(sym, "");
    }
    t = SPACE_BEFORE_PUNCT.replace_all(&t, "$1").into_owned();
    while t.contains("\"\"") {
        t = t.replace("\"\"", "\"");
    }
    while t.contains("''") {
        t = t.replace("''", "'");
    }
    t = WHITESPACE.replace_all(&t, " ").trim().to_string();
    if !t.is_empty() && !ENDS_WITH_PUNCT.is_match(&t) {
        t.push('.');
    }
    Ok(format!("<{lang}>{t}</{lang}>"))
}

const ABBREVIATIONS: &[&str] = &[
    "Dr.", "Mr.", "Mrs.", "Ms.", "Prof.", "Sr.", "Jr.", "St.", "Ave.", "Rd.", "Blvd.", "Dept.",
    "Inc.", "Ltd.", "Co.", "Corp.", "etc.", "vs.", "i.e.", "e.g.", "Ph.D.", "т.е.", "т.д.", "т.п.",
    "г.", "z.B.", "bzw.", "usw.", "M.", "Mme.", "Sra.", "Sr.",
];

/// Characters (not bytes) per synthesis chunk.
pub const MAX_CHUNK_CHARS: usize = 300;

fn clen(s: &str) -> usize {
    s.chars().count()
}

/// Split `text` into chunks of at most `max` characters: paragraphs first,
/// then sentences, then commas, then words.  Empty input yields no chunks.
pub fn chunk(text: &str, max: usize) -> Vec<String> {
    let mut chunks = Vec::new();
    for para in PARAGRAPH_BREAK.split(text.trim()) {
        let para = WHITESPACE.replace_all(para.trim(), " ").into_owned();
        if para.is_empty() {
            continue;
        }
        if clen(&para) <= max {
            chunks.push(para);
            continue;
        }
        let mut current = String::new();
        for sentence in split_sentences(&para) {
            let sentence = sentence.trim();
            if sentence.is_empty() {
                continue;
            }
            if clen(sentence) > max {
                flush(&mut current, &mut chunks);
                split_long(sentence, max, &mut chunks);
                continue;
            }
            if !current.is_empty() && clen(&current) + 1 + clen(sentence) > max {
                flush(&mut current, &mut chunks);
            }
            if !current.is_empty() {
                current.push(' ');
            }
            current.push_str(sentence);
        }
        flush(&mut current, &mut chunks);
    }
    chunks
}

fn flush(current: &mut String, chunks: &mut Vec<String>) {
    let t = current.trim();
    if !t.is_empty() {
        chunks.push(t.to_string());
    }
    current.clear();
}

/// A sentence longer than `max`: split at commas, then at spaces.
fn split_long(sentence: &str, max: usize, chunks: &mut Vec<String>) {
    let mut current = String::new();
    let parts: Vec<&str> = sentence.split(',').collect();
    let last = parts.len().saturating_sub(1);
    for (i, part) in parts.iter().enumerate() {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let piece = if i < last { format!("{part},") } else { part.to_string() };
        if clen(&piece) > max {
            flush(&mut current, chunks);
            for word in piece.split_whitespace() {
                // 3.28 audit P3 — one "word" past the cap (a URL, base64)
                // is cut into pieces, or it reaches the model whole.
                if clen(word) > max {
                    flush(&mut current, chunks);
                    let cs: Vec<char> = word.chars().collect();
                    for piece in cs.chunks(max.max(1)) {
                        chunks.push(piece.iter().collect());
                    }
                    continue;
                }
                if !current.is_empty() && clen(&current) + 1 + clen(word) > max {
                    flush(&mut current, chunks);
                }
                if !current.is_empty() {
                    current.push(' ');
                }
                current.push_str(word);
            }
            continue;
        }
        if !current.is_empty() && clen(&current) + 1 + clen(&piece) > max {
            flush(&mut current, chunks);
        }
        if !current.is_empty() {
            current.push(' ');
        }
        current.push_str(&piece);
    }
    flush(&mut current, chunks);
}

/// Sentence split on `.!?…` + whitespace, skipping known abbreviations.
pub fn split_sentences(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut last = 0;
    for m in SENTENCE_END.find_iter(text) {
        let head = text[last..m.start()].trim_end();
        let punct = &text[m.start()..m.start() + m.as_str().trim_end().len()];
        let candidate = format!("{head}{punct}");
        let is_abbrev = ABBREVIATIONS.iter().any(|a| {
            candidate.ends_with(a)
                && candidate[..candidate.len() - a.len()]
                    .chars()
                    .last()
                    .is_none_or(|c| !c.is_alphanumeric())
        });
        if !is_abbrev {
            out.push(text[last..m.end()].to_string());
            last = m.end();
        }
    }
    if last < text.len() {
        out.push(text[last..].to_string());
    }
    out
}

/// The units read aloud one at a time (VL-C): chunks, split into sentences,
/// so playback can skip forward and back by sentence.
pub fn sentences(text: &str) -> Vec<String> {
    chunk(text, MAX_CHUNK_CHARS)
        .iter()
        .flat_map(|c| split_sentences(c))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prepare_wraps_in_language_tags_and_ends_with_a_stop() {
        assert_eq!(prepare("Hello world", "en").unwrap(), "<en>Hello world.</en>");
        assert_eq!(prepare("Hello?", "en").unwrap(), "<en>Hello?</en>");
    }

    #[test]
    fn prepare_rejects_unknown_language() {
        assert!(prepare("x", "tlh").is_err());
    }

    #[test]
    fn prepare_keeps_the_russian_stress_mark_and_decomposes_yo() {
        let p = prepare("река\u{301} ёж", "ru").unwrap();
        assert!(p.contains('\u{301}'), "{p:?}");
        assert!(p.contains("е\u{308}ж"), "{p:?}");
    }

    #[test]
    fn prepare_normalises_dashes_quotes_and_spaces() {
        let p = prepare("«Да» — сказал он ,  тихо", "ru").unwrap();
        assert_eq!(p, "<ru>\"Да\" - сказал он, тихо.</ru>");
    }

    #[test]
    fn chunk_keeps_short_paragraphs_whole_and_splits_paragraphs() {
        let c = chunk("One. Two.\n\nThree.", 300);
        assert_eq!(c, vec!["One. Two.", "Three."]);
        assert!(chunk("   ", 300).is_empty());
    }

    #[test]
    fn chunk_respects_the_limit_in_characters_not_bytes() {
        let s = "Привет мир. ".repeat(40);
        for c in chunk(&s, 50) {
            assert!(c.chars().count() <= 50, "{c:?}");
        }
    }

    #[test]
    fn chunk_splits_an_overlong_sentence_at_commas_then_words() {
        let s = format!("{}, {}.", "a ".repeat(30).trim(), "b ".repeat(30).trim());
        let c = chunk(&s, 40);
        assert!(c.len() >= 2);
        assert!(c.iter().all(|x| x.chars().count() <= 40), "{c:?}");
        let rejoined: String = c.join(" ").split_whitespace().collect::<Vec<_>>().join(" ");
        assert_eq!(rejoined, s.split_whitespace().collect::<Vec<_>>().join(" "));
    }

    #[test]
    fn sentences_are_the_playback_units() {
        assert_eq!(sentences("One. Two!\n\nThree?"), vec!["One.", "Two!", "Three?"]);
        assert!(sentences("  ").is_empty());
        let long = "word ".repeat(200);
        assert!(sentences(&long).iter().all(|s| s.chars().count() <= MAX_CHUNK_CHARS));
        // 3.28 audit P3 — a single 5 000-char word is cut too.
        let blob = "x".repeat(5_000);
        let parts = sentences(&blob);
        assert!(parts.len() >= 17 && parts.iter().all(|s| s.chars().count() <= MAX_CHUNK_CHARS));
    }

    #[test]
    fn sentences_skip_abbreviations() {
        let s = split_sentences("Dr. Smith came. He left.");
        assert_eq!(s.len(), 2, "{s:?}");
        assert!(s[0].starts_with("Dr. Smith"));
    }
}
