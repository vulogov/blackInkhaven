//! 3.28 VL-J — TXT and EPUB files as chapters to read aloud.
//!
//! The pure half of `inkhaven tts convert`: a file becomes a list of
//! [`Chapter`]s, each a Typst body for the VL-F read-aloud builder (an EPUB
//! chapter through the importer's XHTML converter, a TXT chapter escaped),
//! with a title for its file name. The synthesis loop is in
//! `cli::tts_convert`.

use std::path::Path;

use anyhow::{anyhow, Context, Result};

/// One chapter: its title and its Typst body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chapter {
    pub title: String,
    pub body: String,
}

/// Titles of front matter with nothing to read (a contents page lists the
/// chapter titles, which would be read out as a list).
const CONTENTS_TITLES: &[&str] = &[
    "contents", "table of contents", "оглавление", "содержание", "inhalt", "inhaltsverzeichnis",
    "table des matières", "sommaire", "índice", "indice", "tabla de contenido", "cover", "обложка",
];

pub fn is_front_matter(title: &str) -> bool {
    let t = title.trim().trim_end_matches('.').to_lowercase();
    CONTENTS_TITLES.contains(&t.as_str())
}

// ── EPUB ────────────────────────────────────────────────────────────────

/// The spine documents of an EPUB, in reading order. A document with no
/// heading is titled by its position.
/// An EPUB's title, author (`dc:creator`) and spine documents.
pub struct Book {
    pub title: String,
    pub author: Option<String>,
    pub chapters: Vec<Chapter>,
}

pub fn epub_chapters(path: &Path) -> Result<Book> {
    use crate::epub_import::package::EpubArchive;
    let bytes = std::fs::read(path).with_context(|| format!("read {}", path.display()))?;
    let mut archive = EpubArchive::open(bytes)?;
    let pkg = archive.package()?;
    let mut out = Vec::new();
    // 3.28 audit S1 — the importer's budget: 512 MiB of XHTML across the
    // book, and each spine document once (a spine that repeats one 64 MiB
    // entry would otherwise inflate without limit).
    const MAX_TOTAL_XHTML_BYTES: usize = 512 * 1024 * 1024;
    let mut total = 0usize;
    let mut seen = std::collections::HashSet::new();
    for (i, href) in pkg.spine.iter().take(10_000).enumerate() {
        if !seen.insert(href.clone()) {
            continue;
        }
        let Some(bytes) = archive.read(href) else { continue };
        total += bytes.len();
        if total > MAX_TOTAL_XHTML_BYTES {
            return Err(anyhow!(
                "{}: the book's text is larger than {} MiB",
                path.display(),
                MAX_TOTAL_XHTML_BYTES / (1024 * 1024)
            ));
        }
        let xhtml = String::from_utf8_lossy(&bytes);
        let body = crate::epub_import::import::neutralize_image_refs(&crate::epub_import::xhtml::xhtml_to_typst(&xhtml));
        let title = crate::epub_import::import::first_heading(&body)
            .map(|t| unescape(&t))
            .unwrap_or_else(|| format!("Chapter {}", i + 1));
        out.push(Chapter { title, body });
    }
    let author = pkg.author.clone().map(|a| a.trim().to_string()).filter(|a| !a.is_empty());
    Ok(Book { title: pkg.title, author, chapters: out })
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut esc = false;
    for c in s.chars() {
        if c == '\\' && !esc {
            esc = true;
            continue;
        }
        esc = false;
        out.push(c);
    }
    out
}

// ── TXT ─────────────────────────────────────────────────────────────────

/// Decode a text file: a byte-order mark wins, then UTF-8; otherwise
/// Windows-1251 when it reads as Cyrillic, else Windows-1252. Returns the
/// text and the encoding's name.
pub fn decode_text(bytes: &[u8]) -> (String, &'static str) {
    if let Some((enc, bom)) = encoding_rs::Encoding::for_bom(bytes) {
        let (t, _) = enc.decode_without_bom_handling(&bytes[bom..]);
        return (t.into_owned(), enc.name());
    }
    if let Ok(t) = std::str::from_utf8(bytes) {
        return (t.to_string(), "UTF-8");
    }
    // 3.28 audit C7 — a UTF-8 file with a few stray bytes is still UTF-8
    // (read as Windows-1251 its Cyrillic would still look like words).
    if mostly_utf8(bytes) {
        return (String::from_utf8_lossy(bytes).into_owned(), "UTF-8 (with invalid bytes replaced)");
    }
    // Read as Windows-1251, a Russian text has whole Cyrillic words; a
    // Western text has Latin words with a stray Cyrillic letter ("dйjа").
    let (cp1251, _, _) = encoding_rs::WINDOWS_1251.decode(bytes);
    let cyr = |c: char| ('\u{0410}'..='\u{044F}').contains(&c) || c == 'ё' || c == 'Ё';
    let (mut whole, mut mixed) = (0usize, 0usize);
    for w in cp1251.split(|c: char| !c.is_alphabetic()) {
        let (has_cyr, has_latin) = (w.chars().any(cyr), w.chars().any(|c| c.is_ascii_alphabetic()));
        match (has_cyr, has_latin) {
            (true, false) => whole += 1,
            (true, true) => mixed += 1,
            _ => {}
        }
    }
    if whole > mixed {
        return (cp1251.into_owned(), "windows-1251");
    }
    let (cp1252, _, _) = encoding_rs::WINDOWS_1252.decode(bytes);
    (cp1252.into_owned(), "windows-1252")
}

/// True when at most 1 in 1 000 bytes (and at least one multi-byte
/// sequence is valid) breaks UTF-8.
fn mostly_utf8(bytes: &[u8]) -> bool {
    let (mut bad, mut multi, mut rest) = (0usize, 0usize, bytes);
    loop {
        match std::str::from_utf8(rest) {
            Ok(t) => {
                multi += t.bytes().filter(|b| *b >= 0xC0).count();
                break;
            }
            Err(e) => {
                let (good, after) = rest.split_at(e.valid_up_to());
                multi += good.iter().filter(|b| **b >= 0xC0).count();
                let skip = e.error_len().unwrap_or(after.len()).max(1);
                bad += skip;
                rest = &after[skip.min(after.len())..];
                if rest.is_empty() {
                    break;
                }
            }
        }
    }
    multi > 0 && bad * 1000 <= bytes.len()
}

/// The default chapter heading: a line that is only "Chapter 3",
/// "Глава 3", "Kapitel 3", "Chapitre 3", "Capítulo 3" (or "Part", "Часть",
/// "Teil", "Partie", "Parte"), with an optional title after it.
///
/// 3.28 audit C8 — the word after the keyword is a number: digits (a title
/// may follow), a Roman numeral, or a number or ordinal word in one of the
/// five languages ("Chapter Three", "Глава первая", "Twenty-One"); after
/// a numeral or a word, a title needs a separator (`.`, `:`, a dash). So
/// "Part of me wanted to stay." and "Часть правды в этом есть." are prose.
pub const DEFAULT_SPLIT: &str = concat!(
    r"(?i)^\s*(chapter|part|глава|часть|kapitel|teil|chapitre|partie|cap[ií]tulo|parte)\s+",
    r"(?:[0-9]+\b(?:\s*[.:—–-]?\s*.{0,80})?",
    r"|(?:m{0,4}(?:cm|cd|d?c{0,3})(?:xc|xl|l?x{0,3})(?:ix|iv|v?i{0,3})",
    r"|(?:one|two|three|four|five|six|seven|eight|nine|ten|eleven|twelve|thirteen|fourteen|fifteen|sixteen|seventeen|eighteen|nineteen|twenty|thirty|forty|fifty|sixty|seventy|eighty|ninety|hundred|first|second|third|fourth|fifth|sixth|seventh|eighth|ninth|tenth|eleventh|twelfth|last|final|первая|первый|вторая|второй|третья|третий|четв[её]ртая|четв[её]ртый|пятая|пятый|шестая|шестой|седьмая|седьмой|восьмая|восьмой|девятая|девятый|десятая|десятый|последняя|последний|один|два|три|четыре|пять|шесть|семь|восемь|девять|десять|eins|zwei|drei|vier|fünf|sechs|sieben|acht|neun|zehn|erste|erster|zweite|zweiter|dritte|dritter|vierte|vierter|fünfte|fünfter|letzte|letzter|un|une|deux|trois|quatre|cinq|sept|huit|neuf|dix|premier|première|deuxième|troisième|quatrième|cinquième|dernier|dernière|uno|dos|tres|cuatro|cinco|seis|siete|ocho|nueve|diez|primero|primera|segundo|segunda|tercero|tercera|cuarto|cuarta|quinto|quinta|último|última)(?:[- ](?:one|two|three|four|five|six|seven|eight|nine|ten|eleven|twelve|thirteen|fourteen|fifteen|sixteen|seventeen|eighteen|nineteen|twenty|thirty|forty|fifty|sixty|seventy|eighty|ninety|hundred|first|second|third|fourth|fifth|sixth|seventh|eighth|ninth|tenth|eleventh|twelfth|last|final|первая|первый|вторая|второй|третья|третий|четв[её]ртая|четв[её]ртый|пятая|пятый|шестая|шестой|седьмая|седьмой|восьмая|восьмой|девятая|девятый|десятая|десятый|последняя|последний|один|два|три|четыре|пять|шесть|семь|восемь|девять|десять|eins|zwei|drei|vier|fünf|sechs|sieben|acht|neun|zehn|erste|erster|zweite|zweiter|dritte|dritter|vierte|vierter|fünfte|fünfter|letzte|letzter|un|une|deux|trois|quatre|cinq|sept|huit|neuf|dix|premier|première|deuxième|troisième|quatrième|cinquième|dernier|dernière|uno|dos|tres|cuatro|cinco|seis|siete|ocho|nueve|diez|primero|primera|segundo|segunda|tercero|tercera|cuarto|cuarta|quinto|quinta|último|última))?)\b(?:\s*[.:—–-]\s*.{0,80})?)\s*$",
);

/// Plain text as Typst prose: markup characters are escaped, so a `*` or
/// `#` in the file is read as written.
pub fn text_to_typst(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + text.len() / 16);
    for line in text.lines() {
        let line = line.trim_end();
        let trimmed = line.trim_start();
        if trimmed.starts_with(['=', '-', '+', '/']) {
            out.push('\\');
        }
        let mut prev = ' ';
        for c in trimmed.chars() {
            if matches!(c, '#' | '*' | '_' | '`' | '$' | '\\' | '<' | '>' | '@' | '[' | ']' | '~')
                || (c == '/' && prev == '/')
                || (c == '*' && prev == '/')
            {
                out.push('\\');
            }
            out.push(c);
            prev = c;
        }
        out.push('\n');
    }
    out
}

/// A text as one chapter, or one per heading line when `split` is given.
/// Text before the first heading is its own chapter when it has words.
pub fn text_chapters(text: &str, title: &str, split: Option<&regex::Regex>) -> Vec<Chapter> {
    let Some(re) = split else {
        return vec![Chapter { title: title.to_string(), body: text_to_typst(text) }];
    };
    let mut out: Vec<(String, String)> = Vec::new();
    let mut current = (title.to_string(), String::new());
    for line in text.lines() {
        if re.is_match(line) {
            if current.1.split_whitespace().next().is_some() {
                out.push(std::mem::take(&mut current));
            }
            current = (line.trim().to_string(), String::new());
            // The heading is read at the start of its chapter.
            current.1.push_str(line.trim());
            current.1.push_str(".\n\n");
            continue;
        }
        current.1.push_str(line);
        current.1.push('\n');
    }
    if current.1.split_whitespace().next().is_some() {
        out.push(current);
    }
    out.into_iter().map(|(title, body)| Chapter { title, body: text_to_typst(&body) }).collect()
}

// ── Language and names ──────────────────────────────────────────────────

/// The language of `text` among the five, or the language it is in when it
/// is reliably another (`Err("Italian")`). `Ok(None)` when it cannot be told.
pub fn detect(text: &str) -> std::result::Result<Option<&'static str>, String> {
    let letters = text.chars().filter(|c| c.is_alphabetic()).count();
    if letters < 20 {
        return Ok(None);
    }
    let cyrillic = text.chars().filter(|c| ('\u{0400}'..='\u{04FF}').contains(c)).count();
    if cyrillic * 2 > letters {
        return Ok(Some("ru"));
    }
    match whatlang::detect(text) {
        Some(i) if i.is_reliable() => match i.lang() {
            whatlang::Lang::Eng => Ok(Some("en")),
            whatlang::Lang::Deu => Ok(Some("de")),
            whatlang::Lang::Fra => Ok(Some("fr")),
            whatlang::Lang::Spa => Ok(Some("es")),
            whatlang::Lang::Rus => Ok(Some("ru")),
            other => Err(other.eng_name().to_string()),
        },
        _ => Ok(None),
    }
}

/// `01 - The Salt Road.wav`: the number padded to the chapter count, the
/// title made safe for every file system.
pub fn file_name(n: usize, total: usize, title: &str, ext: &str) -> String {
    let width = total.max(1).to_string().len().max(2);
    let mut t: String = title
        .chars()
        .map(|c| if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control() { ' ' } else { c })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    t = t.trim_matches('.').trim().to_string();
    if t.chars().count() > 80 {
        t = t.chars().take(80).collect::<String>().trim_end().to_string();
    }
    // 3.28 audit C18 — and at most 180 bytes, well under the 255-byte name
    // limit once the number and `.mp3.part` are added.
    if t.len() > 180 {
        let mut end = 180;
        while !t.is_char_boundary(end) {
            end -= 1;
        }
        t = t[..end].trim_end().to_string();
    }
    if t.is_empty() {
        format!("{n:0width$}.{ext}")
    } else {
        format!("{n:0width$} - {t}.{ext}")
    }
}

/// Spoken words in a read-aloud text (language tags removed).
pub fn word_count(text: &str) -> usize {
    crate::speech::strip_lang_tags(text).split_whitespace().filter(|w| w.chars().any(char::is_alphanumeric)).count()
}

/// Minutes of audio for `words` at the model's natural pace (about 180
/// words a minute) and `speed`.
pub fn estimated_minutes(words: usize, speed: f32) -> f64 {
    words as f64 / (180.0 * f64::from(speed.max(0.1)))
}

pub fn split_regex(custom: Option<&str>) -> Result<regex::Regex> {
    let src = custom.unwrap_or(DEFAULT_SPLIT);
    regex::RegexBuilder::new(src).multi_line(false).build().map_err(|e| anyhow!("--split-regex: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_splits_at_chapter_lines_in_five_languages() {
        let re = split_regex(None).unwrap();
        let t = "Preface words here.\n\nChapter 1\nIt began.\n\nГлава 2. Дорога\nОни шли.\n\nKapitel III\nEs regnete.\n";
        let ch = text_chapters(t, "Book", Some(&re));
        let titles: Vec<&str> = ch.iter().map(|c| c.title.as_str()).collect();
        assert_eq!(titles, vec!["Book", "Chapter 1", "Глава 2. Дорога", "Kapitel III"]);
        assert!(ch[1].body.starts_with("Chapter 1.\n"));
        assert!(!re.is_match("The chapter was long and the night was longer than any before it, and so on and on."));
        // 3.28 audit C8 — short prose after the keyword is not a heading.
        for prose in ["Part of me wanted to stay.", "Chapter and verse.", "Часть правды в этом есть.", "Teil des Problems war klar.", "Part did it."] {
            assert!(!re.is_match(prose), "{prose}");
        }
        for heading in ["Chapter Three", "CHAPTER TWENTY-ONE: The Yard", "Глава первая", "Часть вторая. Дорога", "Kapitel 4 Der Hof", "Chapitre premier", "Capítulo XII", "Part II — Home"] {
            assert!(re.is_match(heading), "{heading}");
        }
        assert_eq!(text_chapters(t, "Book", None).len(), 1);
    }

    /// 3.28 audit C7 — one stray byte does not turn Russian UTF-8 into
    /// Windows-1251 mojibake; real cp1251 is still recognised.
    #[test]
    fn a_stray_byte_keeps_utf8() {
        let mut bytes = "Глава первая. Они шли к реке, и было тихо. ".repeat(50).into_bytes();
        bytes.insert(100, 0xFF);
        let (t, enc) = decode_text(&bytes);
        assert!(enc.starts_with("UTF-8"), "{enc}");
        assert!(t.contains("Они шли к реке"));
        let (cp, _, _) = encoding_rs::WINDOWS_1251.encode("Они шли к реке, и было тихо.");
        assert_eq!(decode_text(&cp).1, "windows-1251");
    }

    #[test]
    fn file_names_stay_under_the_name_limit() {
        let name = file_name(1, 9, &"𝔄".repeat(80), "mp3");
        assert!(name.len() + ".part".len() <= 255, "{}", name.len());
    }

    #[test]
    fn plain_text_is_escaped_for_the_builder() {
        let t = text_to_typst("= not a heading\n- not a list\n// not a comment\nA *star*, #hash, $5 and a_b.");
        let opts = crate::speech::aloud::Options {
            lang: Some("en"),
            fallback_lang: "en",
            citations: crate::speech::aloud::Citations::Silent,
            expand: false,
            segments: false,
            say: None,
        };
        let a = crate::speech::aloud::build(&t, &opts, None);
        assert!(a.text.contains("= not a heading"), "{}", a.text);
        assert!(a.text.contains("// not a comment"), "{}", a.text);
        assert!(a.text.contains("*star*") && a.text.contains("#hash") && a.text.contains("a_b"), "{}", a.text);
    }

    #[test]
    fn encodings_are_told_apart() {
        assert_eq!(decode_text("Привет".as_bytes()), ("Привет".to_string(), "UTF-8"));
        let (cp, _, _) = encoding_rs::WINDOWS_1251.encode("Мать и дочь жили у реки.");
        assert_eq!(decode_text(&cp), ("Мать и дочь жили у реки.".to_string(), "windows-1251"));
        let (lat, _, _) = encoding_rs::WINDOWS_1252.encode("Ça déjà été.");
        assert_eq!(decode_text(&lat), ("Ça déjà été.".to_string(), "windows-1252"));
        let mut bom = vec![0xEF, 0xBB, 0xBF];
        bom.extend_from_slice("hi".as_bytes());
        assert_eq!(decode_text(&bom).0, "hi");
    }

    #[test]
    fn languages_outside_the_five_are_named() {
        assert_eq!(detect("Мать и дочь жили у реки, и осенью день был тёмный."), Ok(Some("ru")));
        assert_eq!(detect("The ferryman waited at the river until the light was gone from the sky."), Ok(Some("en")));
        assert!(matches!(detect("Il traghettatore aspettava al fiume finché la luce non era sparita dal cielo e dalla terra."), Err(l) if l == "Italian"));
        assert_eq!(detect("Hi."), Ok(None));
    }

    #[test]
    fn an_epub_reads_its_spine_without_footnote_marks() {
        use std::io::Write;
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("b.epub");
        let mut z = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
        let o = zip::write::SimpleFileOptions::default();
        let x = |b: &str| format!("<?xml version=\"1.0\"?><html xmlns=\"http://www.w3.org/1999/xhtml\" xmlns:epub=\"http://www.idpf.org/2007/ops\"><body>{b}</body></html>");
        for (name, body) in [
            ("META-INF/container.xml", r#"<?xml version="1.0"?><container xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OEBPS/c.opf"/></rootfiles></container>"#.to_string()),
            ("OEBPS/c.opf", r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>The River</dc:title><dc:creator>A. Writer</dc:creator></metadata><manifest><item id="t" href="t.xhtml" media-type="application/xhtml+xml"/><item id="a" href="a.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="t"/><itemref idref="a"/></spine></package>"#.to_string()),
            ("OEBPS/t.xhtml", x("<h1>Contents</h1><p>The Ferry</p>")),
            ("OEBPS/a.xhtml", x(r##"<h1>The Ferry</h1><p>He waited.<a epub:type="noteref" href="#n1">1</a> He paid.</p><aside epub:type="footnote" id="n1"><p>A real ferry.</p></aside>"##)),
        ] {
            z.start_file(name, o).unwrap();
            z.write_all(body.as_bytes()).unwrap();
        }
        z.finish().unwrap();
        let book = epub_chapters(&path).unwrap();
        let (title, ch) = (book.title, book.chapters);
        assert_eq!(title, "The River");
        assert_eq!(book.author.as_deref(), Some("A. Writer"));
        assert_eq!(ch.iter().map(|c| c.title.as_str()).collect::<Vec<_>>(), vec!["Contents", "The Ferry"]);
        assert!(is_front_matter(&ch[0].title));
        let opts = crate::speech::aloud::Options {
            lang: Some("en"),
            fallback_lang: "en",
            citations: crate::speech::aloud::Citations::Silent,
            expand: true,
            segments: false,
            say: None,
        };
        let text = crate::speech::aloud::build(&ch[1].body, &opts, None).text;
        assert!(text.contains("He waited. He paid."), "{text}");
        assert!(!text.contains("real ferry") && !text.contains('1'), "{text}");
    }

    #[test]
    fn file_names_are_numbered_and_safe() {
        assert_eq!(file_name(3, 12, "Part: One / Two?", "wav"), "03 - Part One Two.wav");
        assert_eq!(file_name(7, 120, "Глава 7", "wav"), "007 - Глава 7.wav");
        assert_eq!(file_name(1, 1, "...", "wav"), "01.wav");
        assert!(is_front_matter("Table of Contents"));
        assert!(is_front_matter("Оглавление."));
        assert!(!is_front_matter("Chapter 1"));
    }
}
