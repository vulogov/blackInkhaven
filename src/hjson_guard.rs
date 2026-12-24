//! A cheap depth pre-check for untrusted HJSON.
//!
//! `serde_hjson`'s parser (and our comment-preserving config walker) recurse
//! once per object/array nesting level. Deeply-nested input therefore overflows
//! the native stack into an **uncatchable `SIGABRT`** — `std::panic::catch_unwind`
//! does not catch a stack overflow, so the graceful config-load fallbacks cannot
//! save it and the process dies (at startup, if it's `inkhaven.hjson`).
//!
//! Scanning the brace/bracket depth first — before handing the string to the
//! recursive parser — turns that hard crash into a clean, recoverable error.

/// Maximum object/array nesting depth accepted from an HJSON document. Real
/// config / world / lexicon files nest a handful of levels; 128 is far above any
/// legitimate use and far below the stack-overflow threshold.
pub const MAX_HJSON_DEPTH: usize = 128;

/// 3.26 (audit S17) — `serde_hjson::from_str` behind the depth check: the one
/// entry point every HJSON parse in the crate goes through, so a deeply nested
/// sidecar / lexicon / world file returns an error instead of overflowing the
/// stack. Same signature and error type as `serde_hjson::from_str`, so call
/// sites swap one path for the other.
pub fn from_str<T>(s: &str) -> serde_hjson::Result<T>
where
    T: serde::de::DeserializeOwned,
{
    check_hjson_depth(s).map_err(<serde_hjson::Error as serde::de::Error>::custom)?;
    serde_hjson::from_str(s)
}

/// Return an error if `s` nests objects/arrays deeper than [`MAX_HJSON_DEPTH`].
///
/// A single cheap pass that skips braces inside quoted strings and `#` / `//` /
/// `/* */` comments. It is deliberately conservative: a stray unbalanced brace
/// inside a *quoteless* string is counted (leaning toward a false reject rather
/// than under-protecting), but the 128-level headroom absorbs that for any real
/// document — while a genuinely deep `{{{…}}}` payload is caught before it can
/// reach the recursive parser.
pub fn check_hjson_depth(s: &str) -> Result<(), String> {
    let b = s.as_bytes();
    let mut depth: usize = 0;
    let mut in_str: Option<u8> = None; // Some(quote byte) while inside a "…" / '…'
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if let Some(q) = in_str {
            if c == b'\\' {
                i += 2; // skip the escaped char
                continue;
            }
            if c == q {
                in_str = None;
            }
            i += 1;
            continue;
        }
        // 3.26 (audit S17) — a `'''` multiline string (no escapes inside):
        // skip to its closing `'''`. Read as `''` + `'` it left the guard
        // inside a string that never closed, blind to every bracket after it.
        if c == b'\'' && b[i..].starts_with(b"'''") {
            match b[i + 3..].windows(3).position(|w| w == b"'''") {
                Some(end) => {
                    i += 3 + end + 3;
                    continue;
                }
                None => return Err("unterminated ''' string".to_string()),
            }
        }
        match c {
            // A quote opens a string only where a VALUE or KEY can start —
            // after `:` `,` `[` `{` or at a line start. An apostrophe inside a
            // quoteless value (`note: don't`) must not swallow the rest of the
            // document, which would blind the guard to every brace after it.
            b'"' | b'\'' => {
                let prev = b[..i].iter().rev().find(|&&p| p != b' ' && p != b'\t').copied();
                if matches!(prev, None | Some(b':') | Some(b',') | Some(b'[') | Some(b'{') | Some(b'\n')) {
                    in_str = Some(c);
                }
            }
            // After `key:`, a value that does not start a nested object/array,
            // a quoted string, or a comment is a QUOTELESS string running to the
            // end of the line — braces and quotes inside it are text, not
            // structure, so skip the line whole.
            b':' => {
                let mut j = i + 1;
                while j < b.len() && (b[j] == b' ' || b[j] == b'\t') {
                    j += 1;
                }
                let starts_structure = j >= b.len()
                    || matches!(b[j], b'{' | b'[' | b'"' | b'\'' | b'\n' | b'\r' | b'#')
                    || (b[j] == b'/' && j + 1 < b.len() && matches!(b[j + 1], b'/' | b'*'));
                if !starts_structure {
                    while j < b.len() && b[j] != b'\n' {
                        j += 1;
                    }
                    i = j;
                    continue;
                }
            }
            b'#' => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            b'/' if i + 1 < b.len() && b[i + 1] == b'/' => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            b'/' if i + 1 < b.len() && b[i + 1] == b'*' => {
                i += 2;
                while i + 1 < b.len() && !(b[i] == b'*' && b[i + 1] == b'/') {
                    i += 1;
                }
                i += 2;
                continue;
            }
            b'{' | b'[' => {
                depth += 1;
                if depth > MAX_HJSON_DEPTH {
                    return Err(format!(
                        "HJSON nests deeper than {MAX_HJSON_DEPTH} levels — refusing to \
                         parse (stack-overflow guard)"
                    ));
                }
            }
            b'}' | b']' => depth = depth.saturating_sub(1),
            _ => {}
        }
        i += 1;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guarded_from_str_rejects_deep_nesting_and_parses_normal_input() {
        let deep = format!("{}{}", "[".repeat(10_000), "]".repeat(10_000));
        let e = from_str::<serde_json::Value>(&deep).unwrap_err().to_string();
        assert!(e.contains("nest"), "{e}");
        let v: serde_json::Value = from_str("{ a: [1, 2], b: { c: \"x\" } }").unwrap();
        assert_eq!(v["a"][1], 2);
    }

    #[test]
    fn a_triple_quoted_string_does_not_blind_the_guard() {
        // 3.26 (audit S17)
        let deep = format!("a: '''\n\"open\n'''\nx: {}1{}\n", "[".repeat(500), "]".repeat(500));
        assert!(check_hjson_depth(&deep).is_err());
        let fine = "a: '''\n  some [ text { here\n  '''\nb: [1, 2]\n";
        assert!(check_hjson_depth(fine).is_ok());
    }

    #[test]
    fn an_apostrophe_in_a_quoteless_value_does_not_blind_the_guard() {
        let deep = "[".repeat(MAX_HJSON_DEPTH + 5);
        let doc = format!("{{\n  note: don't\n  a: {deep}\n}}");
        assert!(check_hjson_depth(&doc).is_err(), "depth past the apostrophe must still count");
        let doc = format!("{{\n  note: 5\" tall\n  a: {deep}\n}}");
        assert!(check_hjson_depth(&doc).is_err(), "an unbalanced double quote in a quoteless value too");
        // Legit quoteless values with braces/quotes inside stay fine.
        let ok = "{\n  name: The {Ninth} Lantern\n  note: it's \"fine\"\n  n: { x: 1 }\n}";
        assert!(check_hjson_depth(ok).is_ok());
        // Quoted keys/values still open strings normally.
        let ok = "{ \"a\": \"{{{{{{\", 'b': '[[[[', c: [ { d: 1 } ] }";
        assert!(check_hjson_depth(ok).is_ok());
    }

    #[test]
    fn accepts_ordinary_nesting() {
        assert!(check_hjson_depth("{ a: { b: [ { c: 1 } ] } }").is_ok());
        assert!(check_hjson_depth("{}").is_ok());
        // braces inside a quoted string don't count
        assert!(check_hjson_depth(r#"{ url: "http://x/{{{{{{" }"#).is_ok());
        // braces inside a comment don't count
        assert!(check_hjson_depth("{ a: 1 } # {{{{{{{{{").is_ok());
    }

    #[test]
    fn rejects_pathological_nesting() {
        let deep = "{".repeat(MAX_HJSON_DEPTH + 5);
        assert!(check_hjson_depth(&deep).is_err());
    }

    #[test]
    fn boundary_is_inclusive() {
        assert!(check_hjson_depth(&"[".repeat(MAX_HJSON_DEPTH)).is_ok());
        assert!(check_hjson_depth(&"[".repeat(MAX_HJSON_DEPTH + 1)).is_err());
    }
}
