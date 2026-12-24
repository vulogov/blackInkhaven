//! 3.23 (audit D1) — text decoding for the quick-xml 0.42 readers.
//!
//! quick-xml 0.37+ no longer hands back entity references inside
//! `Event::Text`: `&amp;`, `&#x2014;` and friends arrive as their own
//! `Event::GeneralRef` events between text fragments, and `BytesText` lost
//! its `unescape()`. Every reader in the crate (EPUB package and XHTML,
//! Scrivener binder, WordNet LMF, PolyGlot interchange) appends text to a
//! buffer as it streams, so each one handles the two events the same way:
//! [`text`] for the fragment, [`general_ref`] for the reference.

use std::borrow::Cow;

use quick_xml::events::{BytesRef, BytesText};

/// A text fragment as the author wrote it. Entity references are reported
/// separately by the reader, so this is a pass-through; the fallback
/// unescape covers a dangling `&` the reader was told to allow.
pub(crate) fn text<'a>(t: &'a BytesText<'a>) -> Cow<'a, str> {
    quick_xml::escape::unescape(t).unwrap_or_else(|_| Cow::Borrowed(t))
}

/// The character(s) an entity or character reference stands for: `amp` →
/// `&`, `#x2014` → `—`, `#160` → no-break space. An entity this crate does
/// not know (a DTD-defined one) is kept verbatim as `&name;` so nothing is
/// silently dropped from the imported text.
pub(crate) fn general_ref(r: &BytesRef) -> Cow<'static, str> {
    let name: &str = r;
    if let Some(rest) = name.strip_prefix('#') {
        let code = match rest.strip_prefix(['x', 'X']) {
            Some(hex) => u32::from_str_radix(hex, 16).ok(),
            None => rest.parse::<u32>().ok(),
        };
        if let Some(c) = code.and_then(char::from_u32) {
            return Cow::Owned(c.to_string());
        }
        return Cow::Owned(format!("&{name};"));
    }
    match quick_xml::escape::resolve_predefined_entity(name).or_else(|| html_entity(name)) {
        Some(s) => Cow::Borrowed(s),
        None => Cow::Owned(format!("&{name};")),
    }
}

/// 3.26 (audit C17) — the HTML named entities EPUB 2 books actually use
/// (XHTML 1.1 + the HTML DTD); without these `&nbsp;` / `&mdash;` came in as
/// literal text.
fn html_entity(name: &str) -> Option<&'static str> {
    Some(match name {
        "nbsp" => "\u{a0}",
        "ensp" => "\u{2002}",
        "emsp" => "\u{2003}",
        "thinsp" => "\u{2009}",
        "shy" => "\u{ad}",
        "zwnj" => "\u{200c}",
        "zwj" => "\u{200d}",
        "mdash" => "—",
        "ndash" => "–",
        "hellip" => "…",
        "lsquo" => "‘",
        "rsquo" => "’",
        "sbquo" => "‚",
        "ldquo" => "“",
        "rdquo" => "”",
        "bdquo" => "„",
        "laquo" => "«",
        "raquo" => "»",
        "lsaquo" => "‹",
        "rsaquo" => "›",
        "prime" => "′",
        "Prime" => "″",
        "bull" => "•",
        "middot" => "·",
        "dagger" => "†",
        "Dagger" => "‡",
        "sect" => "§",
        "para" => "¶",
        "copy" => "©",
        "reg" => "®",
        "trade" => "™",
        "deg" => "°",
        "plusmn" => "±",
        "times" => "×",
        "divide" => "÷",
        "frac12" => "½",
        "frac14" => "¼",
        "frac34" => "¾",
        "sup1" => "¹",
        "sup2" => "²",
        "sup3" => "³",
        "micro" => "µ",
        "pound" => "£",
        "euro" => "€",
        "yen" => "¥",
        "cent" => "¢",
        "iexcl" => "¡",
        "iquest" => "¿",
        "ordf" => "ª",
        "ordm" => "º",
        "szlig" => "ß",
        "aelig" => "æ",
        "AElig" => "Æ",
        "oelig" => "œ",
        "OElig" => "Œ",
        "oslash" => "ø",
        "Oslash" => "Ø",
        "aring" => "å",
        "Aring" => "Å",
        "ccedil" => "ç",
        "Ccedil" => "Ç",
        "ntilde" => "ñ",
        "Ntilde" => "Ñ",
        "eth" => "ð",
        "thorn" => "þ",
        "THORN" => "Þ",
        _ => return accented(name),
    })
}

/// `&eacute;`-style vowels with acute / grave / circumflex / umlaut / tilde.
fn accented(name: &str) -> Option<&'static str> {
    const T: &[(&str, &str)] = &[
        ("aacute", "á"), ("eacute", "é"), ("iacute", "í"), ("oacute", "ó"), ("uacute", "ú"), ("yacute", "ý"),
        ("Aacute", "Á"), ("Eacute", "É"), ("Iacute", "Í"), ("Oacute", "Ó"), ("Uacute", "Ú"), ("Yacute", "Ý"),
        ("agrave", "à"), ("egrave", "è"), ("igrave", "ì"), ("ograve", "ò"), ("ugrave", "ù"),
        ("Agrave", "À"), ("Egrave", "È"), ("Igrave", "Ì"), ("Ograve", "Ò"), ("Ugrave", "Ù"),
        ("acirc", "â"), ("ecirc", "ê"), ("icirc", "î"), ("ocirc", "ô"), ("ucirc", "û"),
        ("Acirc", "Â"), ("Ecirc", "Ê"), ("Icirc", "Î"), ("Ocirc", "Ô"), ("Ucirc", "Û"),
        ("auml", "ä"), ("euml", "ë"), ("iuml", "ï"), ("ouml", "ö"), ("uuml", "ü"), ("yuml", "ÿ"),
        ("Auml", "Ä"), ("Euml", "Ë"), ("Iuml", "Ï"), ("Ouml", "Ö"), ("Uuml", "Ü"),
        ("atilde", "ã"), ("otilde", "õ"), ("Atilde", "Ã"), ("Otilde", "Õ"),
    ];
    T.iter().find(|(n, _)| *n == name).map(|(_, v)| *v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_named_entities_resolve() {
        // 3.26 (audit C17)
        assert_eq!(html_entity("mdash"), Some("—"));
        assert_eq!(html_entity("eacute"), Some("é"));
        assert_eq!(html_entity("nosuch"), None);
    }
    use quick_xml::Reader;
    use quick_xml::events::Event;

    /// Read `<t>…</t>` the way the crate's readers do and join the pieces.
    fn read(xml: &str) -> String {
        let mut reader = Reader::from_str(xml);
        let mut buf = Vec::new();
        let mut out = String::new();
        loop {
            match reader.read_event_into(&mut buf).expect("well-formed") {
                Event::Text(t) => out.push_str(&text(&t)),
                Event::GeneralRef(r) => out.push_str(&general_ref(&r)),
                Event::Eof => break,
                _ => {}
            }
            buf.clear();
        }
        out
    }

    #[test]
    fn predefined_entities_and_char_refs_resolve() {
        assert_eq!(read("<t>A &amp; B &lt;C&gt; &quot;D&quot; &apos;E&apos;</t>"), "A & B <C> \"D\" 'E'");
        assert_eq!(read("<t>dash &#x2014; nbsp &#160; emoji &#x1F600;</t>"), "dash — nbsp \u{a0} emoji 😀");
    }

    #[test]
    fn unknown_entities_and_bad_char_refs_are_kept_verbatim() {
        // 3.26 (audit C17): HTML named entities resolve; unknown ones stay.
        assert_eq!(read("<t>&nbsp;&foo;</t>"), "\u{a0}&foo;");
        assert_eq!(read("<t>&#xZZ;</t>"), "&#xZZ;");
    }
}
