//! 3.26 LANG-PROSE (LP-E) — the language at a year, and linguistic anachronism.
//!
//! With dates on the diachronic chain (`since`), on varieties (`since`) and on
//! entries (`attested` / `until`, or a named `era`), a language has a history
//! in the project's Timeline calendar:
//!
//! * [`History::form_at`] — a word as it stood in a year: its proto form (from
//!   the proto language's lexicon, else the entry's `*etymology`) run through
//!   only the rules dated by then. Undated rules count as already in effect.
//! * [`check`] — the language stage of `/anachronism`: in a dated scene, a
//!   word attested later (or of a later era), a form that already shows a
//!   sound change dated after the scene (with the older form), a variety used
//!   before its `since`; and, softer, a word already out of use.
//! * [`by_age`] — the light "speakers by age": the form an older or younger
//!   speaker would use, from `axis: age` varieties with a `generation`.

use std::collections::HashMap;

use crate::conlang::dating::Eras;
use crate::conlang::model::LanguageModel;
use crate::conlang::types::AllophonyRule;
use crate::conlang::types::variety::Variety;
use crate::conlang::Phonology;
use crate::language_entry::DictionaryEntry;

/// The rules of `rules` in effect in `year`: undated ones, and those whose
/// `since` starts at or before it.
pub fn rules_at(rules: &[AllophonyRule], eras: &Eras, year: i64) -> Vec<AllophonyRule> {
    rules
        .iter()
        .filter(|r| r.since.as_deref().and_then(|s| eras.start_of(s)).is_none_or(|since| since <= year))
        .cloned()
        .collect()
}

/// A language's history: its eras, its dated chain and where its words came from.
pub struct History<'a> {
    pub model: &'a LanguageModel,
    pub eras: Eras,
    /// The phonology the proto forms segment with (the proto's, else this one's).
    proto_phon: &'a Phonology,
    /// Modern headword (lowercased) → its proto form, from the proto lexicon.
    from_proto: HashMap<String, String>,
}

impl<'a> History<'a> {
    /// `proto` is the model of the language the diachronics derive from, when
    /// the project has it.
    pub fn new(model: &'a LanguageModel, proto: Option<&'a LanguageModel>) -> Self {
        let eras = Eras::new(&model.overview.as_ref().map(|o| o.eras.clone()).unwrap_or_default());
        let rules: &[AllophonyRule] = model.diachronics.as_ref().map(|d| d.rules.as_slice()).unwrap_or(&[]);
        let proto_phon = proto.filter(|p| p.phonology.is_some()).map(|p| p.phon()).unwrap_or_else(|| model.phon());
        let mut from_proto = HashMap::new();
        if let Some(p) = proto {
            for e in &p.entries {
                let w = e.word.trim();
                if w.is_empty() {
                    continue;
                }
                let derived = crate::conlang::diachronic::apply::derive_form(proto_phon, rules, w);
                from_proto.entry(derived.to_lowercase()).or_insert_with(|| w.to_string());
            }
        }
        Self { model, eras, proto_phon, from_proto }
    }

    fn rules(&self) -> &[AllophonyRule] {
        self.model.diachronics.as_ref().map(|d| d.rules.as_slice()).unwrap_or(&[])
    }

    /// The proto form behind a modern headword: the proto lexicon's, else the
    /// first `*form` of the entry's etymology.
    pub fn proto_form(&self, entry: &DictionaryEntry) -> Option<String> {
        if let Some(p) = self.from_proto.get(&entry.word.trim().to_lowercase()) {
            return Some(p.clone());
        }
        let et = entry.etymology.as_deref()?;
        let star = et.split_whitespace().find(|t| t.starts_with('*') && t.len() > 1)?;
        let form: String = star[1..].chars().take_while(|c| c.is_alphanumeric() || *c == '\'').collect();
        (!form.is_empty()).then_some(form)
    }

    /// The headword `entry` as it stood in `year`, when its proto form is known.
    pub fn form_at(&self, entry: &DictionaryEntry, year: i64) -> Option<String> {
        let proto = self.proto_form(entry)?;
        let rules = rules_at(self.rules(), &self.eras, year);
        Some(crate::conlang::diachronic::apply::derive_form(self.proto_phon, &rules, &proto))
    }

    /// The first rule dated after `year` that changes `entry`'s form — the
    /// change the modern form already shows — with its start year.
    pub fn change_after(&self, entry: &DictionaryEntry, year: i64) -> Option<(String, i64)> {
        let proto = self.proto_form(entry)?;
        let mut applied: Vec<AllophonyRule> = Vec::new();
        let mut form = crate::conlang::diachronic::apply::derive_form(self.proto_phon, &applied, &proto);
        for r in self.rules() {
            applied.push(r.clone());
            let next = crate::conlang::diachronic::apply::derive_form(self.proto_phon, &applied, &proto);
            if next != form
                && let Some(since) = r.since.as_deref().and_then(|s| self.eras.start_of(s))
                && since > year
            {
                return Some((r.source.clone(), since));
            }
            form = next;
        }
        None
    }

    /// `(first attested, last in use)` of an entry: `attested`, else the start
    /// of its `era`; `until`.
    pub fn entry_dates(&self, entry: &DictionaryEntry) -> (Option<i64>, Option<i64>) {
        let from = entry
            .attested
            .as_deref()
            .and_then(|a| self.eras.start_of(a))
            .or_else(|| entry.era.as_deref().and_then(|e| self.eras.start_of(e)));
        let until = entry.until.as_deref().and_then(|u| self.eras.end_of(u));
        (from, until)
    }

    /// A variety's start year.
    pub fn variety_since(&self, v: &Variety) -> Option<i64> {
        v.since.as_deref().and_then(|s| self.eras.start_of(s))
    }
}

/// A dated scene: the years it spans and the slack its dating allows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Scene {
    pub start: i64,
    pub end: i64,
    pub fuzz: i64,
}

/// What the language stage found.
#[derive(Debug, Clone, PartialEq)]
pub enum HitKind {
    /// First attested after the scene (`attested` or `era`).
    Attested { from: i64, by_era: Option<String> },
    /// Shows a sound change dated after the scene; `older` is the form then.
    SoundChange { root: String, rule: String, since: i64, older: Option<String> },
    /// A variety used before it arose.
    Variety { variety: String, since: i64 },
    /// Already out of use (`until`) — the softer row.
    OutOfUse { until: i64 },
}

impl HitKind {
    /// A hard hit (exit 1), as opposed to the softer out-of-use row.
    pub fn is_hit(&self) -> bool {
        !matches!(self, HitKind::OutOfUse { .. })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Hit {
    pub word: String,
    pub kind: HitKind,
}

impl Hit {
    pub fn describe(&self) -> String {
        match &self.kind {
            HitKind::Attested { from, by_era: Some(era) } => format!("`{}` belongs to the {era} era (from {from})", self.word),
            HitKind::Attested { from, by_era: None } => format!("`{}` is first attested in {from}", self.word),
            HitKind::SoundChange { root, rule, since, older } => {
                let then = older.as_ref().map(|o| format!("; then it was `{o}`")).unwrap_or_default();
                if root.eq_ignore_ascii_case(&self.word) {
                    format!("`{}` already shows `{rule}` (since {since}){then}", self.word)
                } else {
                    format!("`{}`: its root `{root}` already shows `{rule}` (since {since}){then}", self.word)
                }
            }
            HitKind::Variety { variety, since } => format!("`{}` is {variety} speech, which arises in {since}", self.word),
            HitKind::OutOfUse { until } => format!("`{}` is out of use after {until}", self.word),
        }
    }
}

/// The language stage over one raw paragraph body in `scene`, for the
/// language `title` (its `model`; `proto` when the project has its proto).
/// Judged: the words of this language's `#lang` spans, and the words outside
/// spans that are forms of its lexicon (in a paragraph that already uses it).
pub fn check(title: &str, model: &LanguageModel, proto: Option<&LanguageModel>, body: &str, scene: Scene) -> Vec<Hit> {
    use unicode_segmentation::UnicodeSegmentation;
    let history = History::new(model, proto);
    let forms = model.forms();
    let words_of = |t: &str| -> Vec<String> {
        crate::audiobook::typst_to_plain(t).unicode_words().map(String::from).collect()
    };
    let iso = model.overview.as_ref().map(|o| o.iso_code.trim().to_string()).unwrap_or_default();
    let ours = |key: &str| {
        let k = crate::conlang::span::split_key(key).0;
        k.eq_ignore_ascii_case(title) || (!iso.is_empty() && k.eq_ignore_ascii_case(&iso))
    };

    // (word, variety named by its span)
    let mut words: Vec<(String, Option<String>)> = Vec::new();
    for (key, inner) in crate::conlang::span::texts(body) {
        if ours(&key) {
            let variety = crate::conlang::span::split_key(&key).1.map(str::to_string);
            words.extend(words_of(&inner).into_iter().map(|w| (w, variety.clone())));
        }
    }
    let outside = words_of(&crate::conlang::span::outside(body));
    if outside.iter().any(|w| forms.contains(w)) {
        words.extend(outside.into_iter().filter(|w| forms.contains(w)).map(|w| (w, None)));
    }

    let latest = scene.end + scene.fuzz;
    let earliest = scene.start - scene.fuzz;
    let mut out: Vec<Hit> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for (word, span_variety) in words {
        if !seen.insert((word.to_lowercase(), span_variety.clone())) {
            continue;
        }
        let mut push = |kind: HitKind| out.push(Hit { word: word.clone(), kind });
        // The variety: named by the span, or a word only a variety has.
        let variety = span_variety
            .as_deref()
            .and_then(|v| model.varieties.get(v))
            .or_else(|| model.varieties.varieties.iter().find(|v| v.lexicon.values().any(|f| f.eq_ignore_ascii_case(&word))));
        if let Some(v) = variety
            && let Some(since) = history.variety_since(v)
            && since > latest
        {
            push(HitKind::Variety { variety: v.id.clone(), since });
        }
        let Some(hit) = forms.lookup(&word).first() else { continue };
        let Some(entry) = model.entries.get(hit.entry) else { continue };
        let (from, until) = history.entry_dates(entry);
        if let Some(from) = from
            && from > latest
        {
            let by_era = entry.attested.is_none().then(|| entry.era.clone()).flatten();
            push(HitKind::Attested { from, by_era });
            continue;
        }
        if let Some((rule, since)) = history.change_after(entry, latest) {
            push(HitKind::SoundChange {
                root: entry.word.trim().to_string(),
                rule,
                since,
                older: history.form_at(entry, latest),
            });
            continue;
        }
        if let Some(until) = until
            && until < earliest
        {
            push(HitKind::OutOfUse { until });
        }
    }
    out
}

/// The light "speakers by age": for each `axis: age` variety with a
/// `generation`, the form of `word` an older or younger speaker would use,
/// when it differs. `(label, form)`, oldest first.
pub fn by_age(phon: &Phonology, varieties: &[Variety], word: &str) -> Vec<(String, String)> {
    let mut out: Vec<(i32, String, String)> = varieties
        .iter()
        .filter(|v| v.axis.trim().eq_ignore_ascii_case("age"))
        .filter_map(|v| {
            let g = v.generation?;
            let form = crate::conlang::variety::render_form(phon, v, word);
            if form.eq_ignore_ascii_case(word) {
                return None;
            }
            let who = match g.cmp(&0) {
                std::cmp::Ordering::Less => "older",
                std::cmp::Ordering::Greater => "younger",
                std::cmp::Ordering::Equal => "same age",
            };
            Some((g, format!("{who} ({g:+}, {})", v.id), form))
        })
        .collect();
    out.sort_by_key(|(g, _, _)| *g);
    out.into_iter().map(|(_, l, f)| (l, f)).collect()
}
