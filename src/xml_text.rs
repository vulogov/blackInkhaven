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
    match quick_xml::escape::resolve_predefined_entity(name) {
        Some(s) => Cow::Borrowed(s),
        None => Cow::Owned(format!("&{name};")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
        assert_eq!(read("<t>&nbsp;&foo;</t>"), "&nbsp;&foo;");
        assert_eq!(read("<t>&#xZZ;</t>"), "&#xZZ;");
    }
}
