//! 3.26 LANG-PROSE (LP-F) — the Inner Linguist checks what it says.
//!
//! * [`summary`] — a compact, capped description of the cached model, put in
//!   the system prompt ahead of the RAG passages: the inventory and classes,
//!   the phonotactic constraints, the stress rule, the paradigm cells with one
//!   example each, the word order and alignment, and the rules by name.
//! * [`verify`] — after a reply, every form it proposes in the language is
//!   checked: a token the reply marks (`*…*`, `_…_`, `` `…` ``, a fenced block)
//!   that segments entirely into the inventory, and an unmarked token that parses to a
//!   listed root with affixes. A form fails when it breaks the phonotactics or
//!   is no form its listed root produces (LP-C). A coinage — a well-formed word
//!   the lexicon does not have — is not a failure.
//! * [`mark`] puts `⚠ not a valid form: …` after each failing form;
//!   [`repair_prompt`] is the one automatic repair turn (decision D4).

use std::collections::BTreeSet;

use crate::conlang::model::LanguageModel;

/// The grounding block's cap, in characters (D4). The plan line shows it.
pub(crate) const GROUNDING_CAP: usize = 4_000;

/// The grounding block for `language`, and its length before the cap.
pub(crate) fn summary(language: &str, model: &LanguageModel, cap: usize) -> (String, usize) {
    let mut s = format!("--- {language}: the language as defined (authoritative) ---\n");
    if let Some(p) = model.phonology.as_ref() {
        let show = |kind: crate::conlang::types::PhonemeKind| {
            p.phonemes
                .iter()
                .filter(|ph| ph.kind == kind)
                .map(|ph| {
                    let g = ph.grapheme();
                    if g == ph.ipa { ph.ipa.clone() } else { format!("{}⟨{g}⟩", ph.ipa) }
                })
                .collect::<Vec<_>>()
                .join(" ")
        };
        s.push_str(&format!("consonants: {}\n", show(crate::conlang::types::PhonemeKind::Consonant)));
        s.push_str(&format!("vowels: {}\n", show(crate::conlang::types::PhonemeKind::Vowel)));
        if !p.classes.is_empty() {
            let c: Vec<String> = p.classes.iter().map(|(k, v)| format!("{k}={{{}}}", v.join(","))).collect();
            s.push_str(&format!("classes: {}\n", c.join(" ")));
        }
        if !p.constraints.is_empty() {
            let c: Vec<String> = p.constraints.iter().map(|c| format!("{c:?}")).collect();
            s.push_str(&format!("phonotactics: {}\n", c.join("; ")));
        }
        if let Some(st) = &p.stress {
            s.push_str(&format!("stress: {:?}\n", st.primary).to_lowercase());
        }
        if !p.allophony.is_empty() {
            let r: Vec<&str> = p.allophony.iter().map(|r| r.source.as_str()).collect();
            s.push_str(&format!("allophony (in order): {}\n", r.join(" · ")));
        }
    }
    if let Some(d) = model.diachronics.as_ref() {
        let r: Vec<String> = d
            .rules
            .iter()
            .map(|r| match &r.since {
                Some(y) => format!("{} (since {y})", r.source),
                None => r.source.clone(),
            })
            .collect();
        let proto = d.proto.as_deref().map(|p| format!(" from {p}")).unwrap_or_default();
        s.push_str(&format!("sound changes{proto}: {}\n", r.join(" · ")));
    }
    let morph = model.morph();
    for tmpl in &morph.paradigms {
        // One example: the first entry that inflects by this paradigm.
        let example = model
            .entries
            .iter()
            .find(|e| morph.paradigm_for(e.paradigm.as_deref(), &e.pos).is_some_and(|t| t.name == tmpl.name));
        let rows = example
            .map(|e| crate::conlang::morphology::paradigm::generate(model.phon(), morph, tmpl, e.word.trim(), &e.translation))
            .unwrap_or_default();
        let cells: Vec<String> = tmpl
            .cells
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let feats: Vec<String> = c.features.iter().map(|(k, v)| format!("{k}={v}")).collect();
                match rows.get(i) {
                    Some(r) => format!("{} → {}", feats.join(","), r.form),
                    None => format!("{} → {}", feats.join(","), c.morphemes.join("+")),
                }
            })
            .collect();
        let of = example.map(|e| format!(" (e.g. {})", e.word.trim())).unwrap_or_default();
        s.push_str(&format!("paradigm {}{of}: {}\n", tmpl.name, cells.join("; ")));
    }
    if !model.grammar.grammar.is_empty() {
        let g: Vec<String> = model.grammar.grammar.iter().map(|(k, v)| format!("{k}={v}")).collect();
        s.push_str(&format!("grammar: {}\n", g.join(" · ")));
    }
    if !morph.agreement.is_empty() {
        let a: Vec<String> =
            morph.agreement.iter().map(|r| format!("{} agrees with {} in {}", r.dependent, r.head, r.features.join("+"))).collect();
        s.push_str(&format!("agreement: {}\n", a.join(" · ")));
    }
    s.push_str(&format!("lexicon: {} entr{}\n", model.entries.len(), if model.entries.len() == 1 { "y" } else { "ies" }));
    s.push_str("A form you propose must use only this inventory, obey these phonotactics, and inflect by these paradigms; inkhaven checks every one.\n");
    let full = s.chars().count();
    if full > cap {
        let mut cut: String = s.chars().take(cap.saturating_sub(16)).collect();
        cut.push_str("\n… (capped)\n");
        s = cut;
    }
    (s, full)
}

/// One proposed form that failed, with why.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Failure {
    pub word: String,
    pub finding: String,
}

/// The tokens a reply marks as forms: inside `*…*`, `_…_`, `` `…` `` and fenced blocks.
fn marked_tokens(reply: &str) -> BTreeSet<String> {
    use unicode_segmentation::UnicodeSegmentation;
    let mut out = BTreeSet::new();
    let mut in_fence = false;
    for line in reply.lines() {
        if line.trim_start().starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            out.extend(line.unicode_words().map(str::to_string));
            continue;
        }
        for marker in ['*', '_', '`'] {
            let parts: Vec<&str> = line.split(marker).collect();
            // Odd-indexed pieces sit between a pair of markers.
            for (i, part) in parts.iter().enumerate() {
                if i % 2 == 1 && i + 1 < parts.len() {
                    out.extend(part.unicode_words().map(str::to_string));
                }
            }
        }
    }
    out
}

/// Check every form `reply` proposes in the language of `model`.
pub(crate) fn verify(model: &LanguageModel, reply: &str) -> Vec<Failure> {
    use unicode_segmentation::UnicodeSegmentation;
    let Some(phon) = model.phonology.as_ref() else { return Vec::new() };
    let (analyzer, forms) = (model.analyzer(), model.forms());
    let native = |w: &str| {
        let seq = phon.segment(w);
        seq.len() >= 2 && seq.iter().all(|s| phon.phoneme(s).is_some())
    };
    let known = |w: &str| forms.contains(w) || analyzer.is_known_surface(w) || analyzer.is_listed(w);
    let marked = marked_tokens(reply);
    let mut candidates: BTreeSet<String> = BTreeSet::new();
    for w in reply.unicode_words() {
        let lc = w.to_lowercase();
        if known(&lc) {
            continue;
        }
        let is_marked = marked.contains(w);
        // A marked token counts when it is entirely of the inventory (an
        // emphasised working-language word usually is not).
        if is_marked && native(&lc) {
            candidates.insert(lc);
            continue;
        }
        // Unmarked: only a token that parses to a listed root with affixes.
        if native(&lc) && analyzer.analyze(phon, &lc).parses.iter().any(|p| !p.affixes.is_empty()) {
            candidates.insert(lc);
        }
    }
    let mut out = Vec::new();
    for w in candidates {
        let mut why: Vec<String> = crate::conlang::oracle::check_word_with(phon, analyzer, &w)
            .findings
            .into_iter()
            .filter(|f| f.level == "phonotactics")
            .map(|f| f.message)
            .collect();
        if let Some(f) = crate::conlang::oracle::check_form(phon, analyzer, forms, &w) {
            why.push(f.message());
        }
        if !why.is_empty() {
            out.push(Failure { word: w, finding: why.join("; ") });
        }
    }
    out
}

/// `reply` with `⚠ not a valid form: …` after the first occurrence of each
/// failing form (past any closing marker).
/// Byte length of the prefix of `hay` whose lowercase is exactly
/// `needle_lower`, or `None`.
fn ci_prefix_len(hay: &str, needle_lower: &str) -> Option<usize> {
    let mut lowered = String::new();
    for (i, c) in hay.char_indices() {
        lowered.extend(c.to_lowercase());
        if lowered.len() >= needle_lower.len() {
            return (lowered == needle_lower).then_some(i + c.len_utf8());
        }
        if !needle_lower.starts_with(lowered.as_str()) {
            return None;
        }
    }
    None
}

pub(crate) fn mark(reply: &str, failures: &[Failure]) -> String {
    let mut s = reply.to_string();
    for f in failures {
        // 3.26 (audit C11) — match case-insensitively on the ORIGINAL string's
        // char boundaries: offsets found in `s.to_lowercase()` were used on
        // `s`, and lowercasing changes byte length (`İ`, `ẞ`, `K`), so
        // `s[end..]` could split a character and panic.
        let w = f.word.to_lowercase();
        if w.is_empty() {
            continue;
        }
        let mut at = None;
        for (i, _) in s.char_indices() {
            let Some(len) = ci_prefix_len(&s[i..], &w) else { continue };
            let before = s[..i].chars().next_back();
            let after = s[i + len..].chars().next();
            if !before.is_some_and(char::is_alphanumeric) && !after.is_some_and(char::is_alphanumeric) {
                at = Some(i + len);
                break;
            }
        }
        let Some(mut end) = at else { continue };
        while let Some(c) = s[end..].chars().next().filter(|c| matches!(c, '*' | '_' | '`')) {
            end += c.len_utf8();
        }
        s.insert_str(end, &format!(" ⚠ not a valid form: {}", f.finding));
    }
    s
}

/// The repair turn's prompt (D4: one, automatic, counted in the session cost).
pub(crate) fn repair_prompt(language: &str, failures: &[Failure]) -> String {
    let mut s = format!("inkhaven's Oracle rejected these {language} forms in your answer:\n");
    for f in failures {
        s.push_str(&format!("- `{}`: {}\n", f.word, f.finding));
    }
    s.push_str("Give the corrected forms with a one-line reason each, using only the inventory, phonotactics and paradigms above. Do not repeat the rest of the answer.");
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marked_tokens_come_from_markers_and_fences() {
        let t = marked_tokens("The plural is *katan*, the dative `kataki`; not _this one_.\n```text\nkata-n sino\n```\n");
        for w in ["katan", "kataki", "this", "one", "kata", "n", "sino"] {
            assert!(t.contains(w), "{w}: {t:?}");
        }
        assert!(!t.contains("plural"));
    }

    #[test]
    fn mark_survives_case_folds_that_change_byte_length() {
        // 3.26 (audit C11) — `İ` lowercases to 3 bytes, `K` (Kelvin) to 1.
        let f = vec![Failure { word: "kata".into(), finding: "x".into() }];
        let out = mark("İİ *kata*— and KATA", &f);
        assert!(out.starts_with("İİ *kata* ⚠ not a valid form: x—"), "{out}");
        let out = mark("\u{212A}ata", &f);
        assert!(out.contains("⚠"), "{out}");
    }

    #[test]
    fn mark_inserts_after_the_word_and_its_marker() {
        let f = vec![Failure { word: "katanki".into(), finding: "not a form of `kata`".into() }];
        let out = mark("Try *katanki* for 'to the stones'. Also katanki.", &f);
        assert_eq!(out, "Try *katanki* ⚠ not a valid form: not a form of `kata` for 'to the stones'. Also katanki.");
        // A word inside another word is not matched.
        let g = vec![Failure { word: "kat".into(), finding: "x".into() }];
        assert_eq!(mark("katanki", &g), "katanki");
    }

    #[test]
    fn the_repair_prompt_lists_the_findings() {
        let f = vec![Failure { word: "tkk".into(), finding: "contains a geminate".into() }];
        let p = repair_prompt("Kel", &f);
        assert!(p.contains("`tkk`: contains a geminate") && p.contains("Kel"));
    }
}
