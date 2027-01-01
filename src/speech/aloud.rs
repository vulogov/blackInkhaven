//! 3.28 VL-F — one read-aloud text for every speech path.
//!
//! Read-aloud, save-as-audio, `ink.tts.speak`, the greeting and goodbye,
//! `inkhaven tts test` and the audiobook export hand their text to [`build`]
//! before any engine sees it. It
//!
//! - drops the paragraph's leading heading, comments, directive blocks
//!   (`#image(…)`, `#pagebreak()`), labels and footnotes;
//! - keeps the words of emphasis, strong, links, `#smallcaps[…]` and any other
//!   content call;
//! - 3.28 VL-D — with `segments`, marks a `#lang` span of a real language as
//!   that language ([`crate::speech::lang_tag`]), reads a conlang span's
//!   romanised text in the model's language-agnostic mode (`na`, decision D4)
//!   and drops one written in a script the model cannot read; without, spans
//!   read as their inner text;
//! - reads a `@key` citation as its CSL in-text form ("Hale 2021") or drops it
//!   (`editor.tts.citations: spoken | silent`); a key the Sources book does not
//!   know is always dropped, so nobody hears "at hale twenty twenty-one";
//! - with `expand`, spells numbers, dates and common abbreviations in the
//!   text's language ([`super::normalise`]).
//!
//! Each paragraph (and each list item) becomes one line.

use std::sync::LazyLock;

use regex::Regex;

use crate::export::html::cites::CiteLinker;

/// `editor.tts.citations`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Citations {
    /// Read as the CSL in-text citation of the project's style.
    Spoken,
    /// Left out.
    Silent,
}

impl Citations {
    /// `silent` (also `off`, `none`) or `spoken`; anything else is `spoken`.
    pub fn parse(s: &str) -> Citations {
        match s.trim().to_ascii_lowercase().as_str() {
            "silent" | "off" | "none" => Citations::Silent,
            _ => Citations::Spoken,
        }
    }
}

/// How to build the text.
#[derive(Debug, Clone, Copy)]
pub struct Options<'a> {
    /// The text's language (en, ru, de, fr, es); `None` detects it.
    pub lang: Option<&'a str>,
    /// Used when detection is unsure.
    pub fallback_lang: &'a str,
    pub citations: Citations,
    /// Spell numbers, dates and abbreviations (the local engine; `say` and
    /// Piper do their own).
    pub expand: bool,
    /// 3.28 VL-D — mark language switches (`#lang` spans, and the base
    /// language at the start) for the local engine.
    pub segments: bool,
    /// 3.28 VL-G — the project's `say:` overrides.
    pub say: Option<&'a super::say::Say>,
}

/// The text to speak and the language it was built for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Aloud {
    pub text: String,
    pub lang: &'static str,
}

/// Build the spoken text of a Typst body. `cites` resolves `@key` citations
/// when [`Citations::Spoken`]; without it every citation is dropped.
pub fn build(body: &str, opts: &Options, cites: Option<&mut CiteLinker>) -> Aloud {
    let body = crate::speech::strip_nonchars(body);
    let body = compose_cyrillic(&body);
    let body = drop_leading_heading(&body);
    let body = BLOCK_COMMENT.replace_all(&body, "").into_owned();
    let body = CITE_CALL
        .replace_all(&body, |c: &regex::Captures| match c.get(2) {
            Some(s) if !s.as_str().trim().is_empty() => format!("@{}[{}]", &c[1], s.as_str()),
            _ => format!("@{}", &c[1]),
        })
        .into_owned();
    let (body, linker) = match (opts.citations, cites) {
        (Citations::Spoken, Some(l)) => (l.stash(&body), Some(l)),
        _ => (body, None),
    };
    let body = drop_cites(&body);
    let body = if opts.segments { tag_spans(&body) } else { crate::conlang::span::unwrap(&body) };

    let mut lines: Vec<String> = Vec::new();
    for block in crate::typst_prose::split_blocks(&body) {
        let trimmed = block.trim();
        if trimmed.is_empty() || crate::typst_prose::is_directive_block(trimmed) {
            continue;
        }
        let mut current = String::new();
        for raw in trimmed.lines() {
            let line = raw.trim();
            if line.starts_with("//") {
                continue;
            }
            let line = strip_line_comment(line);
            let (item, text) = strip_line_marker(line);
            if item && !current.trim().is_empty() {
                lines.push(std::mem::take(&mut current));
            }
            if !current.is_empty() {
                current.push(' ');
            }
            current.push_str(text);
            if item {
                lines.push(std::mem::take(&mut current));
            }
        }
        if !current.trim().is_empty() {
            lines.push(current);
        }
    }
    let mut out: Vec<String> = lines
        .iter()
        .map(|l| tidy(&strip_inline(l)))
        .filter(|l| !l.is_empty())
        .collect();
    if let Some(l) = linker {
        for line in &mut out {
            *line = tidy(&l.restore_spoken(line));
        }
    }
    let mut joined = out.join("\n");
    if let Some(say) = opts.say {
        joined = say.apply(&joined);
        if !opts.segments {
            // Only the local voice reads stress marks. 3.28 audit C19 —
            // only marks on Cyrillic letters: a decomposed French é stays.
            joined = strip_cyrillic_stress(&joined);
        }
    }
    // The base language: the book's, else detected from the text outside the
    // spans of other languages.
    let lang = match opts.lang.filter(|l| crate::speech::BOOK_LANGS.contains(l)) {
        Some(l) => crate::speech::BOOK_LANGS.iter().copied().find(|b| *b == l).unwrap_or("en"),
        None => {
            let base: String = crate::speech::split_lang(&joined, BASE)
                .into_iter()
                .filter(|(l, _)| l == BASE)
                .map(|(_, t)| t)
                .collect();
            crate::speech::detect_lang(&base, opts.fallback_lang)
        }
    };
    if !opts.segments {
        let text = if opts.expand {
            joined.lines().map(|l| super::normalise::expand(l, lang)).collect::<Vec<_>>().join("\n")
        } else {
            joined
        };
        return Aloud { text, lang };
    }
    let mut text = crate::speech::lang_tag(lang);
    for (l, piece) in crate::speech::split_lang(&joined, BASE) {
        let l = if l == BASE { lang.to_string() } else { l };
        let piece = if opts.expand {
            piece.split('\n').map(|line| super::normalise::expand(line, &l)).collect::<Vec<_>>().join("\n")
        } else {
            piece
        };
        if !text.ends_with(&crate::speech::lang_tag(&l)) {
            text.push_str(&crate::speech::lang_tag(&l));
        }
        text.push_str(&piece);
    }
    Aloud { text, lang }
}

/// The switch back to the base language, resolved once it is known.
const BASE: &str = "=";

/// The model language of a `#lang` key when it names a real language
/// (`de`, `de-AT`, `german`); `None` for a conlang.
fn span_language(key: &str) -> Option<&'static str> {
    let k = key.trim().to_lowercase();
    let primary = k.split(['-', '_']).next().unwrap_or("");
    if primary != "na" {
        if let Some(l) = crate::speech::text::MODEL_LANGS.iter().copied().find(|l| *l == primary) {
            return Some(l);
        }
    }
    match crate::prose::ProseLanguage::from_label(&k) {
        crate::prose::ProseLanguage::Other(_) => None,
        // `from_label("")` is English; an empty key is no language.
        _ if k.is_empty() => None,
        l => crate::speech::BOOK_LANGS.iter().copied().find(|b| *b == l.as_code()),
    }
}

/// Replace each `#lang(…)[…]` span by its inner text between language
/// switches: the span's language for a real one, `na` for a romanised conlang
/// span; a conlang span in another script is left out (the model reads Latin
/// and the book languages' scripts only).
fn tag_spans(body: &str) -> String {
    let spans = crate::conlang::span::find_spans(body);
    if spans.is_empty() {
        return body.to_string();
    }
    let mut out = String::with_capacity(body.len() + 16);
    let mut at = 0;
    for sp in spans {
        out.push_str(&body[at..sp.start]);
        let inner = sp.inner(body);
        match span_language(&sp.key) {
            Some(l) => {
                out.push_str(&crate::speech::lang_tag(l));
                out.push_str(inner);
                out.push_str(&crate::speech::lang_tag(BASE));
            }
            None if is_readable_romanisation(inner) => {
                out.push_str(&crate::speech::lang_tag("na"));
                out.push_str(inner);
                out.push_str(&crate::speech::lang_tag(BASE));
            }
            None => {}
        }
        at = sp.end;
    }
    out.push_str(&body[at..]);
    out
}

/// Latin letters (with diacritics) only, apart from marks and punctuation.
fn is_readable_romanisation(s: &str) -> bool {
    s.chars().any(char::is_alphabetic)
        && s.chars().filter(|c| c.is_alphabetic()).all(|c| {
            c.is_ascii_alphabetic() || ('\u{00C0}'..='\u{024F}').contains(&c) || ('\u{1E00}'..='\u{1EFF}').contains(&c)
        })
}

static BLOCK_COMMENT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)/\*.*?\*/").unwrap());
static CITE_CALL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"#cite\(\s*<([^>\s]+)>(?:\s*,\s*supplement:\s*\[([^\]]*)\])?[^)]*\)").unwrap()
});
static SPACE_BEFORE_PUNCT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+([.,;:!?»”)])").unwrap());
static EMPTY_BRACKETS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\(\s*\)|\[\s*\]").unwrap());
static SPACES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+").unwrap());

/// The paragraph's title line (`= …`) and the blank lines after it; a `==`
/// subheading is content and stays (as the exports treat it).
fn drop_leading_heading(body: &str) -> String {
    crate::typst_prose::strip_leading_heading(body.trim_start_matches(['\n', '\r']))
}

/// A `// comment` at the end of a line; `http://` is not one.
fn strip_line_comment(line: &str) -> &str {
    let mut from = 0;
    while let Some(i) = line[from..].find("//") {
        let at = from + i;
        let before = line[..at].chars().next_back();
        if before.is_none_or(char::is_whitespace) {
            return line[..at].trim_end();
        }
        from = at + 2;
    }
    line
}

/// A heading's `=` marks or a list item's `-` / `+` / `/ term:` marker.
/// Returns whether the line is a list item (it is spoken as its own line).
fn strip_line_marker(line: &str) -> (bool, &str) {
    if line.starts_with('=') {
        return (true, line.trim_start_matches('=').trim_start());
    }
    for m in ["- ", "+ "] {
        if let Some(rest) = line.strip_prefix(m) {
            return (true, rest.trim_start());
        }
    }
    if let Some(rest) = line.strip_prefix("/ ") {
        return (true, rest.trim_start());
    }
    (false, line)
}

/// Whether a `@` at `i` may open a citation: at the start, or after
/// whitespace, an opening bracket or a quote (the export's rule).
fn cite_boundary(chars: &[char], i: usize) -> bool {
    i == 0 || matches!(chars[i - 1], ' ' | '\t' | '\n' | '(' | '[' | '"' | '\u{201c}' | '\u{ab}')
}

fn is_key_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '-' | '_' | ':')
}

/// Remove every `@key` / `@key[locus]` still in the text (a citation the
/// Sources book does not know, or all of them when silent).
fn drop_cites(s: &str) -> String {
    if !s.contains('@') {
        return s.to_string();
    }
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '@' && cite_boundary(&chars, i) && chars.get(i + 1).is_some_and(|c| c.is_alphabetic()) {
            let mut j = i + 1;
            while j < chars.len() && is_key_char(chars[j]) {
                j += 1;
            }
            // A key never ends in `:` or `-` (`see @hale2021: the map`).
            while j > i + 2 && matches!(chars[j - 1], ':' | '-') {
                j -= 1;
            }
            if chars.get(j) == Some(&'[') {
                let mut k = j + 1;
                while k < chars.len() && chars[k] != ']' {
                    k += if chars[k] == '\\' { 2 } else { 1 };
                }
                if k < chars.len() {
                    j = k + 1;
                }
            }
            i = j;
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// 3.28 audit C19 — decomposed й and ё (pasted text, some macOS sources)
/// as single letters, so a word is not split at U+0306 / U+0308. Only
/// these two: full NFC would also fold an author's grave stress mark into
/// ѐ / ѝ.
fn compose_cyrillic(s: &str) -> std::borrow::Cow<'_, str> {
    if !s.contains(['\u{306}', '\u{308}']) {
        return std::borrow::Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        let prev = out.chars().next_back();
        let composed = match (prev, c) {
            (Some('и'), '\u{306}') => Some('й'),
            (Some('И'), '\u{306}') => Some('Й'),
            (Some('е'), '\u{308}') => Some('ё'),
            (Some('Е'), '\u{308}') => Some('Ё'),
            _ => None,
        };
        match composed {
            Some(k) => {
                out.pop();
                out.push(k);
            }
            None => out.push(c),
        }
    }
    std::borrow::Cow::Owned(out)
}

/// Acute and grave marks after a Cyrillic letter removed; others kept.
fn strip_cyrillic_stress(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        let after_cyrillic = out.chars().next_back().is_some_and(|p| matches!(p, '\u{0400}'..='\u{04FF}'));
        if matches!(c, '\u{301}' | '\u{300}') && after_cyrillic {
            continue;
        }
        out.push(c);
    }
    out
}

/// Typst inline markup to its spoken words.
fn strip_inline(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    inline_into(&chars, &mut out, 0);
    out
}

/// 3.28 audit P6 — nesting past this is read as text (an untrusted body of
/// `#e[#e[#e[…` would otherwise recurse until the thread's stack overflows).
const MAX_DEPTH: usize = 64;
/// 3.28 audit P6 — how far a call's brackets are searched for their match,
/// so a line full of unclosed `#name(` is not rescanned to its end each time.
const MAX_CALL_SPAN: usize = 20_000;

fn inline_into(chars: &[char], out: &mut String, depth: usize) {
    if depth > MAX_DEPTH {
        // The words only: no call names, brackets or emphasis marks.
        let mut k = 0;
        while k < chars.len() {
            let c = chars[k];
            if c == '#' {
                k += 1;
                while k < chars.len() && (chars[k].is_alphanumeric() || matches!(chars[k], '_' | '-' | '.')) {
                    k += 1;
                }
                continue;
            }
            if !matches!(c, '[' | ']' | '(' | ')' | '*' | '_' | '`' | '$') {
                out.push(c);
            }
            k += 1;
        }
        return;
    }
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match c {
            '\\' => {
                match chars.get(i + 1) {
                    // `\u{301}` — a Unicode escape (an author's stress mark).
                    Some('u') if chars.get(i + 2) == Some(&'{') => {
                        if let Some(end) = chars[i + 3..].iter().position(|&c| c == '}') {
                            let hex: String = chars[i + 3..i + 3 + end].iter().collect();
                            // 3.28 audit S3 — never a language-switch marker.
                            if let Some(ch) = u32::from_str_radix(&hex, 16)
                                .ok()
                                .and_then(char::from_u32)
                                .filter(|c| !('\u{FDD0}'..='\u{FDEF}').contains(c))
                            {
                                out.push(ch);
                            }
                            i += 4 + end;
                            continue;
                        }
                        out.push('u');
                        i += 2;
                    }
                    // A forced line break.
                    Some(n) if n.is_whitespace() => {
                        out.push(' ');
                        i += 2;
                    }
                    Some(&n) => {
                        out.push(n);
                        i += 2;
                    }
                    None => i += 1,
                }
            }
            // A `$` before a digit is money in plain text (`tts test`, the
            // greeting); otherwise it opens or closes Typst maths.
            '$' if chars.get(i + 1).is_some_and(char::is_ascii_digit) => {
                out.push('$');
                i += 1;
            }
            '*' | '_' | '$' => i += 1,
            '`' => i += 1,
            '~' => {
                out.push(' ');
                i += 1;
            }
            '-' if chars.get(i + 1) == Some(&'-') => {
                if chars.get(i + 2) == Some(&'-') {
                    out.push('—');
                    i += 3;
                } else {
                    out.push('–');
                    i += 2;
                }
            }
            '<' => match label_end(chars, i) {
                Some(end) => i = end,
                None => {
                    out.push('<');
                    i += 1;
                }
            },
            '#' => match call(chars, i) {
                Some((name, contents, end)) => {
                    if name != "footnote" {
                        for content in contents {
                            inline_into(content, out, depth + 1);
                        }
                    }
                    i = end;
                }
                None => {
                    out.push('#');
                    i += 1;
                }
            },
            _ => {
                out.push(c);
                i += 1;
            }
        }
    }
}

/// `<label>` from `i`: the index after `>`, when it is one.
fn label_end(chars: &[char], i: usize) -> Option<usize> {
    let mut j = i + 1;
    while j < chars.len() && (chars[j].is_alphanumeric() || matches!(chars[j], '_' | '-' | ':' | '.')) {
        j += 1;
    }
    (j > i + 1 && chars.get(j) == Some(&'>')).then_some(j + 1)
}

/// A `#name(args)[content]…` call at `i`: its name, its content blocks and
/// the index after it. A call without content says nothing.
fn call(chars: &[char], i: usize) -> Option<(String, Vec<&[char]>, usize)> {
    let mut j = i + 1;
    while j < chars.len() && (chars[j].is_alphanumeric() || matches!(chars[j], '_' | '-' | '.')) {
        j += 1;
    }
    if j == i + 1 || !chars[i + 1].is_alphabetic() {
        return None;
    }
    let name: String = chars[i + 1..j].iter().collect();
    let name = name.trim_end_matches('.').to_string();
    if chars.get(j) == Some(&'(') {
        j = matching(chars, j, '(', ')')? + 1;
    }
    let mut contents = Vec::new();
    while chars.get(j) == Some(&'[') {
        let end = matching(chars, j, '[', ']')?;
        contents.push(&chars[j + 1..end]);
        j = end + 1;
    }
    Some((name, contents, j))
}

/// The index of the bracket closing the one at `open`, skipping escapes and
/// (inside parentheses) string literals.
fn matching(chars: &[char], open: usize, l: char, r: char) -> Option<usize> {
    let mut depth = 0usize;
    let mut in_str = false;
    let mut k = open;
    let stop = chars.len().min(open.saturating_add(MAX_CALL_SPAN));
    while k < stop {
        let c = chars[k];
        if c == '\\' {
            k += 2;
            continue;
        }
        if l == '(' && c == '"' {
            in_str = !in_str;
        } else if !in_str {
            if c == l {
                depth += 1;
            } else if c == r {
                depth -= 1;
                if depth == 0 {
                    return Some(k);
                }
            }
        }
        k += 1;
    }
    None
}

/// Collapse whitespace, drop the space a removed footnote or citation left
/// before punctuation, and empty brackets.
fn tidy(s: &str) -> String {
    let s = EMPTY_BRACKETS.replace_all(s, "");
    let s = SPACES.replace_all(&s, " ");
    let s = SPACE_BEFORE_PUNCT.replace_all(&s, "$1");
    s.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(body: &str) -> String {
        let o = Options { lang: Some("en"), fallback_lang: "en", citations: Citations::Silent, expand: false, segments: false, say: None };
        build(body, &o, None).text
    }

    #[test]
    fn markup_is_reduced_to_its_words() {
        let body = "= 001. Approach\n\nHelena _paused_ at the *door*.\\\nShe #emph[knew] it.  // a note\n\n#image(\"map.png\")\n\n== The yard\n\nSee #link(\"https://x.org\")[the map] <fig1> and #smallcaps[Rome].";
        assert_eq!(
            plain(body),
            "Helena paused at the door. She knew it.\nThe yard\nSee the map and Rome."
        );
    }

    /// 3.28 audit P6 — deep nesting is read as text past MAX_DEPTH instead
    /// of recursing once per level.
    #[test]
    fn deep_nesting_is_cut_off_not_recursed() {
        let n = 1_500;
        let body = format!("{}word{}", "#emph[".repeat(n), "]".repeat(n));
        assert_eq!(plain(&body), "word");
        let open = format!("Start {} tail", "#f(".repeat(2_000));
        assert!(plain(&open).ends_with("tail"));
    }

    /// 3.28 audit C19 — Russian stress marks go for `say`, a decomposed
    /// French accent stays, and a decomposed й is one letter.
    #[test]
    fn only_cyrillic_stress_marks_are_stripped() {
        assert_eq!(strip_cyrillic_stress("река\u{301} cafe\u{301}"), "река cafe\u{301}");
        assert_eq!(compose_cyrillic("мои\u{306} е\u{308}ж"), "мой ёж");
        assert_eq!(compose_cyrillic("plain"), "plain");
    }

    #[test]
    fn footnotes_are_left_out_even_with_brackets_inside() {
        assert_eq!(plain("He left.#footnote[See [1] and #emph[that].] Then rain."), "He left. Then rain.");
        assert_eq!(plain("He left #footnote[a note]."), "He left.");
    }

    #[test]
    fn escapes_comments_and_dashes() {
        assert_eq!(plain("A \\*star\\* costs \\$5 /* hidden */ -- or 1914---1918."), "A *star* costs $5 – or 1914—1918.");
        assert_eq!(plain("рекa\\u{301} https://x.org"), "рекa\u{301} https://x.org");
        assert_eq!(plain("It cost $3.50 and $x^2$ more."), "It cost $3.50 and x^2 more.");
    }

    #[test]
    fn list_items_are_lines_of_their_own() {
        assert_eq!(plain("Bring:\n- bread\n- salt\n+ water"), "Bring:\nbread\nsalt\nwater");
    }

    #[test]
    fn citations_are_dropped_when_silent_or_unknown() {
        assert_eq!(plain("As @hale2021[p. 3] says, and #cite(<ross>)."), "As says, and.");
        // An e-mail address is not a citation.
        assert_eq!(plain("Write to ink@example.org."), "Write to ink@example.org.");
        assert_eq!(plain("See @hale2021: it."), "See: it.");
    }

    #[test]
    fn spoken_citations_read_as_the_in_text_form() {
        let entries = vec![crate::sources::BibEntry {
            key: "hale2021".into(),
            author: "Hale, Mara".into(),
            title: "Salt".into(),
            year: "2021".into(),
            ..Default::default()
        }];
        let mut linker = CiteLinker::legacy(entries, false);
        let o = Options { lang: Some("en"), fallback_lang: "en", citations: Citations::Spoken, expand: true, segments: false, say: None };
        let a = build("As @hale2021[p. 3] says, and @nobody too.", &o, Some(&mut linker));
        assert_eq!(a.text, "As (Hale twenty twenty-one, page three) says, and too.");
        // A numeric citation has nothing to say and is dropped.
        let mut numeric = CiteLinker::legacy(
            vec![crate::sources::BibEntry { key: "hale2021".into(), author: "Hale".into(), year: "2021".into(), ..Default::default() }],
            true,
        );
        let a = build("As @hale2021 says.", &o, Some(&mut numeric));
        assert_eq!(a.text, "As says.");
    }

    #[test]
    fn expansion_uses_the_given_or_detected_language() {
        let o = Options { lang: None, fallback_lang: "en", citations: Citations::Silent, expand: true, segments: false, say: None };
        let a = build("В 1984 году он вернулся домой, и это было очень давно, т. е. до войны.", &o, None);
        assert_eq!(a.lang, "ru");
        assert_eq!(a.text, "В тысяча девятьсот восемьдесят четвёртом году он вернулся домой, и это было очень давно, то есть до войны.");
        let o = Options { lang: Some("de"), ..o };
        assert_eq!(build("Am 5. März.", &o, None).text, "Am fünften März.");
    }

    #[test]
    fn lang_spans_become_language_switches() {
        use crate::speech::lang_tag;
        let o = Options { lang: Some("ru"), fallback_lang: "en", citations: Citations::Silent, expand: true, segments: true, say: None };
        let a = build("Он сказал #lang(\"de\")[Guten Tag, Nr. 5] и ушёл в 1984 году.", &o, None);
        assert_eq!(
            a.text,
            format!(
                "{}Он сказал {}Guten Tag, Nummer fünf{} и ушёл в тысяча девятьсот восемьдесят четвёртом году.",
                lang_tag("ru"),
                lang_tag("de"),
                lang_tag("ru")
            )
        );
        // A romanised conlang span is read as `na`; one in its own script is left out.
        let a = build("The ferryman said #lang(\"kel\")[katan sino] and #lang(\"kel\")[\u{E010}\u{E011}] left.", &Options { lang: Some("en"), ..o }, None);
        assert_eq!(
            a.text,
            format!("{}The ferryman said {}katan sino{} and left.", lang_tag("en"), lang_tag("na"), lang_tag("en"))
        );
        // Without segments the spans read as their inner text, as before.
        let flat = Options { segments: false, ..o };
        assert_eq!(build("Он сказал #lang(\"de\")[Guten Tag].", &flat, None).text, "Он сказал Guten Tag.");
    }

    #[test]
    fn the_base_language_is_detected_outside_foreign_spans() {
        let o = Options { lang: None, fallback_lang: "en", citations: Citations::Silent, expand: false, segments: true, say: None };
        let a = build("Река всё лето была низкой, и он сказал #lang(\"en\")[good morning to you, my dear friend] тихо.", &o, None);
        assert_eq!(a.lang, "ru");
    }

    #[test]
    fn span_languages() {
        assert_eq!(span_language("de"), Some("de"));
        assert_eq!(span_language("de-AT"), Some("de"));
        assert_eq!(span_language("German"), Some("de"));
        assert_eq!(span_language("it"), Some("it"));
        assert_eq!(span_language("kel"), None);
        assert_eq!(span_language("art-x-kel"), None);
        assert_eq!(span_language(""), None);
    }

    #[test]
    fn citations_setting_parses() {
        assert_eq!(Citations::parse("silent"), Citations::Silent);
        assert_eq!(Citations::parse(" Off "), Citations::Silent);
        assert_eq!(Citations::parse("spoken"), Citations::Spoken);
        assert_eq!(Citations::parse("bogus"), Citations::Spoken);
    }
}
