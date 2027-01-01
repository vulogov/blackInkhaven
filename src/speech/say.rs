//! 3.28 VL-G — pronunciation overrides: the `say:` field.
//!
//! A Characters, Places or Glossary entry may say how its name is spoken,
//! as a respelling in the book's language (Russian may carry the acute mark):
//!
//! ```hjson
//! { say: "Ара́ни" }                                   // the entry's own name
//! { say: { Кайрен: "Ка́йрен", Кайрена: "Ка́йрена" } } // one per word form
//! ```
//!
//! A Typst entry body may carry it on a line of its own, `// say: Ара́ни`.
//! The name of a Characters or Places entry is its title; a Glossary entry's
//! is its `term`. [`Say::apply`] replaces each form whole-word and
//! case-insensitively in the read-aloud text, before the stress pass, so the
//! author's marks win. The longest form wins where two overlap
//! ("Kel Varan" before "Kel").

use std::collections::BTreeMap;

use serde::Deserialize;

/// The value of a `say:` field.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum SayValue {
    /// How the entry's own name is said.
    One(String),
    /// How each listed word form is said (declined names).
    Forms(BTreeMap<String, String>),
}

impl SayValue {
    /// `(form, respelling)` pairs, the bare value applying to `name`.
    pub fn pairs(&self, name: &str) -> Vec<(String, String)> {
        match self {
            SayValue::One(s) => vec![(name.to_string(), s.clone())],
            SayValue::Forms(m) => m.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        }
    }
}

/// The `say:` of an entry body: an HJSON field, else a `say:` line (a Typst
/// comment or plain).
pub fn parse_body(body: &str) -> Option<SayValue> {
    #[derive(Deserialize)]
    struct Entry {
        #[serde(default)]
        say: Option<SayValue>,
    }
    let body = strip_heading(body);
    if body.trim_start().starts_with('{') {
        if let Ok(e) = crate::hjson_guard::from_str::<Entry>(body) {
            return e.say;
        }
    }
    body.lines().find_map(|l| {
        let l = l.trim();
        let l = l.strip_prefix("//").map(str::trim_start).unwrap_or(l);
        let v = l.strip_prefix("say:")?.trim().trim_matches('"').trim();
        (!v.is_empty()).then(|| SayValue::One(v.to_string()))
    })
}

fn strip_heading(body: &str) -> &str {
    if body.trim_start().starts_with("= ") { body.split_once('\n').map(|(_, r)| r).unwrap_or("") } else { body }
}

/// The overrides of a project.
#[derive(Debug, Clone, Default)]
pub struct Say {
    /// (lowercase form as chars, respelling), longest form first.
    rules: Vec<(Vec<char>, String)>,
    /// 3.28 audit P7 — rule indexes by first character, in rule order, so
    /// a word start looks only at the rules that can match it.
    by_first: std::collections::HashMap<char, Vec<usize>>,
}

fn lower(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '\u{301}' || c == '\u{300}'
}

/// The longest respelling a `say:` value may give, in characters.
const MAX_RESPELLING: usize = 200;

impl Say {
    pub fn from_pairs(pairs: impl IntoIterator<Item = (String, String)>) -> Say {
        let mut rules: Vec<(Vec<char>, String)> = pairs
            .into_iter()
            .filter_map(|(form, to)| {
                let f: Vec<char> = form.trim().chars().map(lower).collect();
                // 3.28 audit S3 — project data: no control characters or
                // noncharacters (forged language switches), and a cap.
                let to: String = to
                    .trim()
                    .chars()
                    .filter(|c| !c.is_control() && !('\u{FDD0}'..='\u{FDEF}').contains(c))
                    .take(MAX_RESPELLING)
                    .collect();
                (!f.is_empty() && !to.is_empty()).then_some((f, to))
            })
            .collect();
        rules.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then_with(|| a.0.cmp(&b.0)));
        rules.dedup_by(|a, b| a.0 == b.0);
        let mut by_first: std::collections::HashMap<char, Vec<usize>> = std::collections::HashMap::new();
        for (k, (f, _)) in rules.iter().enumerate() {
            by_first.entry(f[0]).or_default().push(k);
        }
        Say { rules, by_first }
    }

    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    pub fn len(&self) -> usize {
        self.rules.len()
    }

    /// The overrides of the Characters, Places and Glossary books.
    pub fn from_project(store: &crate::store::Store, h: &crate::store::hierarchy::Hierarchy) -> Say {
        use crate::store::NodeKind;
        let mut pairs = Vec::new();
        for tag in [crate::store::SYSTEM_TAG_CHARACTERS, crate::store::SYSTEM_TAG_PLACES] {
            let Some(book) = h.iter().find(|n| n.kind == NodeKind::Book && n.system_tag.as_deref() == Some(tag)) else {
                continue;
            };
            for id in h.collect_subtree(book.id) {
                let Some(node) = h.get(id) else { continue };
                if node.kind != NodeKind::Paragraph || node.title.trim().is_empty() {
                    continue;
                }
                let Some(rel) = node.file.as_ref() else { continue };
                let Ok(body) = std::fs::read_to_string(store.project_root().join(rel)) else { continue };
                if let Some(v) = parse_body(&body) {
                    pairs.extend(v.pairs(node.title.trim()));
                }
            }
        }
        for e in crate::glossary::glossary_entries_from_store(store, h, None) {
            if let Some(v) = &e.say {
                pairs.extend(v.pairs(e.term.trim()));
            }
        }
        Say::from_pairs(pairs)
    }

    /// `text` with every form replaced, whole-word and case-insensitively.
    /// Language-switch tags are skipped.
    pub fn apply(&self, text: &str) -> String {
        if self.rules.is_empty() {
            return text.to_string();
        }
        let chars: Vec<char> = text.chars().collect();
        let low: Vec<char> = chars.iter().copied().map(lower).collect();
        let mut out = String::with_capacity(text.len());
        let mut i = 0;
        let mut in_tag = false;
        while i < chars.len() {
            let c = chars[i];
            if c == crate::speech::LANG_OPEN {
                in_tag = true;
            } else if c == crate::speech::LANG_CLOSE {
                in_tag = false;
            }
            let at_start = !in_tag && is_word(c) && (i == 0 || !is_word(chars[i - 1]));
            if at_start {
                let hit = self.by_first.get(&low[i]).into_iter().flatten().map(|&k| &self.rules[k]).find(|(f, _)| {
                    low.get(i..i + f.len()) == Some(f.as_slice()) && chars.get(i + f.len()).is_none_or(|n| !is_word(*n))
                });
                if let Some((f, to)) = hit {
                    out.push_str(to);
                    i += f.len();
                    continue;
                }
            }
            out.push(c);
            i += 1;
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn say(pairs: &[(&str, &str)]) -> Say {
        Say::from_pairs(pairs.iter().map(|(a, b)| (a.to_string(), b.to_string())))
    }

    #[test]
    fn whole_words_case_insensitive_longest_first() {
        let s = say(&[("Kel", "Kell"), ("Kel Varan", "Kell Vah-RAHN"), ("Арани", "Ара́ни")]);
        assert_eq!(s.apply("Kel Varan met kel, not Kelvin. АРАНИ, Арании."), "Kell Vah-RAHN met Kell, not Kelvin. Ара́ни, Арании.");
    }

    #[test]
    fn language_tags_are_skipped() {
        let s = say(&[("de", "dee")]);
        let t = format!("{}de{}de la", crate::speech::LANG_OPEN, crate::speech::LANG_CLOSE);
        assert_eq!(s.apply(&t), format!("{}de{}dee la", crate::speech::LANG_OPEN, crate::speech::LANG_CLOSE));
    }

    #[test]
    fn bodies_in_hjson_and_typst() {
        assert_eq!(parse_body("{\n  say: Ара́ни\n}"), Some(SayValue::One("Ара́ни".into())));
        assert_eq!(parse_body("= Mara\n{\n  say: \"MAH-rah\"\n  role: lead\n}"), Some(SayValue::One("MAH-rah".into())));
        let forms = parse_body("{\n  say: {\n    Кайрен: Ка́йрен\n    Кайрена: Ка́йрена\n  }\n}").unwrap();
        assert_eq!(forms.pairs("Кайрен").len(), 2);
        assert_eq!(parse_body("= Ostrel\nA harbour town.\n// say: OST-rel\n"), Some(SayValue::One("OST-rel".into())));
        assert_eq!(parse_body("{\n  role: lead\n}"), None);
        assert_eq!(parse_body("A town with no say line."), None);
    }

    #[test]
    fn the_bare_value_belongs_to_the_entry_name() {
        let v = SayValue::One("Ара́ни".into());
        assert_eq!(v.pairs("Арани"), vec![("Арани".to_string(), "Ара́ни".to_string())]);
    }
}
