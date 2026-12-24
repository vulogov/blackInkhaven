//! 3.26 LANG-PROSE (LP-E) — `/anachronism --language`: the project's own
//! languages meet the Timeline.
//!
//! The scene dating is `/anachronism`'s ([`super::anachronism::date_scope`]),
//! but this stage runs on **any** calendar: the years are the project's, and
//! the language history (`since`, `attested`, `until`, named `eras`) is
//! written in them (D2). No network, no provider call. Per language, each
//! dated paragraph's words of that language ([`crate::conlang::history::check`])
//! are judged against the scene. `anachronism.hjson` `allow` and the
//! `#anachronism-ok` tag suppress, as in `/anachronism`; the CLI exits 1 on a
//! hit (an out-of-use word is a softer row and does not fail the run).

use std::sync::Arc;

use anyhow::{Result, anyhow};
use uuid::Uuid;

use super::anachronism::{AllowList, Span, date_scope};
use crate::config::Config;
use crate::conlang::history::{self, Hit, Scene};
use crate::conlang::model::LanguageModel;
use crate::project::ProjectLayout;
use crate::store::Store;
use crate::store::hierarchy::Hierarchy;
use crate::store::node::{Node, NodeKind};

#[derive(Debug, Clone)]
pub(crate) struct LangFinding {
    pub paragraph: Uuid,
    pub path: String,
    pub language: String,
    pub span: Span,
    pub hit: Hit,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct LangReport {
    pub scope: String,
    pub languages: Vec<String>,
    pub paragraphs: usize,
    pub findings: Vec<LangFinding>,
    pub undated: Vec<String>,
    pub exempt: usize,
    pub allowed: usize,
}

impl LangReport {
    pub(crate) fn hits(&self) -> usize {
        self.findings.iter().filter(|f| f.hit.kind.is_hit()).count()
    }
}

fn language_books(h: &Hierarchy) -> Vec<Node> {
    let Some(root) = h
        .iter()
        .find(|n| n.kind == NodeKind::Book && n.system_tag.as_deref() == Some(crate::store::SYSTEM_TAG_LANGUAGES))
    else {
        return Vec::new();
    };
    h.children_of(Some(root.id)).into_iter().filter(|n| n.kind == NodeKind::Book).cloned().collect()
}

/// Run the language stage over `scope`.
pub(crate) fn run(store: &Store, layout: &ProjectLayout, h: &Hierarchy, cfg: &Config, scope: &str) -> std::result::Result<LangReport, String> {
    let books = language_books(h);
    if books.is_empty() {
        return Err("the project has no language books — `inkhaven language init <Name>`".into());
    }
    let allow = AllowList::load(layout)?;
    let dated = date_scope(h, cfg, scope)?;
    let models: Vec<(String, Arc<LanguageModel>)> = books
        .iter()
        .filter_map(|b| crate::conlang::model::cached(store, h, b).ok().map(|(m, _)| (b.title.clone(), m)))
        .collect();
    // Each language's proto, when the project has it.
    let proto_of = |m: &LanguageModel| -> Option<Arc<LanguageModel>> {
        let name = m.diachronics.as_ref()?.proto.as_deref()?.trim().to_string();
        models.iter().find(|(t, _)| t.eq_ignore_ascii_case(&name)).map(|(_, p)| p.clone())
    };

    let mut out = LangReport {
        scope: scope.to_string(),
        languages: models.iter().map(|(t, _)| t.clone()).collect(),
        paragraphs: dated.paragraphs.len(),
        undated: dated.undated,
        exempt: dated.exempt,
        ..LangReport::default()
    };
    for dp in &dated.paragraphs {
        let Some(body) = store.get_content(dp.id).ok().flatten().map(|b| String::from_utf8_lossy(&b).into_owned()) else {
            continue;
        };
        let scene = Scene { start: dp.span.start, end: dp.span.end, fuzz: dp.span.fuzz };
        for (title, m) in &models {
            let proto = proto_of(m);
            for hit in history::check(title, m, proto.as_deref(), &body, scene) {
                if allow.allows(&hit.word) {
                    out.allowed += 1;
                    continue;
                }
                out.findings.push(LangFinding { paragraph: dp.id, path: dp.path.clone(), language: title.clone(), span: dp.span, hit });
            }
        }
    }
    Ok(out)
}

pub(crate) fn render(r: &LangReport) -> String {
    let mut s = format!(
        "/anachronism --language {} · {} paragraph(s) dated · {}\n",
        r.scope,
        r.paragraphs,
        r.languages.join(", ")
    );
    if r.findings.is_empty() {
        s.push_str("  ✓ no word of a project language is out of its time\n");
    }
    for f in &r.findings {
        let mark = if f.hit.kind.is_hit() { "✗" } else { "·" };
        s.push_str(&format!("  {mark} [{}] {} — {} · {}\n", f.language, f.hit.describe(), f.span.describe(), f.path));
    }
    if !r.undated.is_empty() {
        s.push_str(&format!("  (undated, skipped: {})\n", r.undated.join(", ")));
    }
    if r.exempt > 0 || r.allowed > 0 {
        s.push_str(&format!("  ({} paragraph(s) #anachronism-ok · {} word(s) allowed)\n", r.exempt, r.allowed));
    }
    s
}

pub(crate) fn json(r: &LangReport) -> serde_json::Value {
    serde_json::json!({
        "scope": r.scope,
        "languages": r.languages,
        "paragraphs": r.paragraphs,
        "hits": r.hits(),
        "findings": r.findings.iter().map(|f| serde_json::json!({
            "paragraph": f.paragraph.to_string(),
            "path": f.path,
            "language": f.language,
            "word": f.hit.word,
            "hit": f.hit.kind.is_hit(),
            "message": f.hit.describe(),
            "scene": { "start": f.span.start, "end": f.span.end, "fuzz": f.span.fuzz },
        })).collect::<Vec<_>>(),
        "undated": r.undated,
        "exempt": r.exempt,
        "allowed": r.allowed,
    })
}

/// `inkhaven research --anachronism [scope] --language`. Exit 1 on a hit.
pub(crate) fn cli(layout: &ProjectLayout, cfg: &Config, store: &Store, scope: &str, as_json: bool) -> Result<()> {
    let h = Hierarchy::load(store).map_err(|e| anyhow!("{e}"))?;
    let report = run(store, layout, &h, cfg, scope).map_err(|e| anyhow!("anachronism --language: {e}"))?;
    if as_json {
        println!("{}", serde_json::to_string_pretty(&json(&report))?);
    } else {
        print!("{}", render(&report));
    }
    if report.hits() > 0 {
        std::process::exit(1);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::InsertPosition;
    use crate::timeline::{Calendar, Precision};

    const PHONOLOGY: &str = "```hjson\n{\n  phonemes: [\n    { ipa: \"k\", kind: \"consonant\" }, { ipa: \"t\", kind: \"consonant\" }, { ipa: \"d\", kind: \"consonant\" },\n    { ipa: \"s\", kind: \"consonant\" }, { ipa: \"n\", kind: \"consonant\" }, { ipa: \"h\", kind: \"consonant\" },\n    { ipa: \"a\", kind: \"vowel\" }, { ipa: \"i\", kind: \"vowel\" }, { ipa: \"o\", kind: \"vowel\" }\n  ]\n}\n```\n";
    const DIACHRONICS: &str = "```hjson\n{ diachronics: { rules: [ { rule: \"d > t\", since: \"late_age\" } ] } }\n```\n";
    const VARIETIES: &str = "```hjson\n{ varieties: [\n  { id: \"lowland\", since: 1600, sound_changes: [ { rule: \"k > h\" } ], lexicon: { \"river\": \"moru\" } }\n  { id: \"young\", axis: \"age\", generation: 1, sound_changes: [ { rule: \"a > o\" } ] }\n] }\n```\n";
    const OVERVIEW: &str = "```hjson\n{\n  name: \"Kel\"\n  eras: {\n    early_age: { from: 1, to: 1300 }\n    late_age: { from: 1450 }\n  }\n}\n```\n";

    /// Kel with a dated chain (`d > t` since the late age, from 1450), dated
    /// entries and a lowland variety from 1600; one chapter whose Timeline
    /// event is in 1200 of a non-gregorian calendar.
    fn fixture() -> (tempfile::TempDir, Store, ProjectLayout, Config) {
        let tmp = tempfile::tempdir().unwrap();
        let layout = ProjectLayout::new(tmp.path());
        layout.create_layout().unwrap();
        let mut cfg = Config::default();
        cfg.timeline.enabled = true;
        cfg.timeline.calendar = crate::hjson_guard::from_str(
            "{ preset: \"shire\", units: [ { name: \"day\", per_parent: 0 }, { name: \"month\", per_parent: 30 }, { name: \"year\", per_parent: 12 } ] }",
        )
        .unwrap();
        cfg.save(&layout.config_path()).unwrap();
        let store = Store::open(layout.clone(), &cfg).unwrap();

        let kel = crate::cli::language::init_language(&store, &cfg, "Kel").unwrap();
        let write = |title: &str, chapter: &str, body: &str| {
            let h = Hierarchy::load(&store).unwrap();
            let ch = h.children_of(Some(kel.id)).into_iter().find(|n| n.title.eq_ignore_ascii_case(chapter)).cloned().unwrap();
            match h.children_of(Some(ch.id)).into_iter().find(|n| n.title.eq_ignore_ascii_case(title)).cloned() {
                Some(mut n) => store.update_paragraph_content(&mut n, body.as_bytes()).unwrap(),
                None => {
                    store.create_paragraph_with_body(&cfg, &h, title, Some(&ch), InsertPosition::End, body.as_bytes(), None).unwrap();
                }
            }
        };
        write("overview", "Meta", OVERVIEW);
        write("inventory", "Phonology", PHONOLOGY);
        write("history", "Phonology", DIACHRONICS);
        write("varieties", "Grammar", VARIETIES);
        let entry = |word: &str, gloss: &str, extra: &str| {
            let (mut n, _) = crate::cli::language::add_dictionary_entry_impl(&store, &cfg, &kel, word, "noun", gloss, None, None).unwrap();
            let body = String::from_utf8(store.get_content(n.id).unwrap().unwrap()).unwrap();
            let body = body.replacen("translation:  ", &format!("{extra}\n  translation:  "), 1);
            store.update_paragraph_content(&mut n, body.as_bytes()).unwrap();
        };
        entry("kata", "stone", "etymology: \"from *kada\"");
        entry("sino", "river", "attested: 1350");
        entry("tosa", "boat", "era: \"late_age\"");
        entry("nika", "salt", "until: 1100");

        let h = Hierarchy::load(&store).unwrap();
        let book = store.create_node(&cfg, &h, NodeKind::Book, "Tale", None, None, InsertPosition::End).unwrap();
        let h = Hierarchy::load(&store).unwrap();
        let ch = store.create_node(&cfg, &h, NodeKind::Chapter, "Ferry", Some(&book), None, InsertPosition::End).unwrap();
        let h = Hierarchy::load(&store).unwrap();
        let body = "= Crossing\n\nShe said #lang(\"kel\")[kata sino tosa nika] and #lang(\"kel/lowland\")[hino], then #lang(\"kel\")[moru].\n";
        let p = store.create_paragraph_with_body(&cfg, &h, "Crossing", Some(&ch), InsertPosition::End, body.as_bytes(), None).unwrap();
        let tl_id = store.ensure_timeline_chapter(&cfg, book.id).unwrap();
        let h = Hierarchy::load(&store).unwrap();
        let tl = h.get(tl_id).cloned().unwrap();
        let cal = Calendar::from_config(cfg.timeline.calendar.clone());
        let (start, _) = cal.parse("1200.1.1").unwrap();
        assert_eq!(cal.year_of(start), 1200);
        let mut ev = store.create_paragraph_with_body(&cfg, &h, "Crossing day", Some(&tl), InsertPosition::End, b"= Crossing day\n", None).unwrap();
        ev.event = Some(crate::store::node::EventData {
            start_ticks: start.ticks(),
            end_ticks: None,
            precision: Precision::Day,
            characters: vec![],
            places: vec![],
            track: None,
        });
        ev.linked_paragraphs = vec![p.id];
        store.raw().update_metadata(ev.id, ev.to_json()).unwrap();
        (tmp, store, layout, cfg)
    }

    #[test]
    fn the_language_stage_runs_on_a_fictional_calendar() {
        let (_tmp, store, layout, cfg) = fixture();
        assert!(!super::super::anachronism::real_world_calendar(&cfg));
        let h = Hierarchy::load(&store).unwrap();
        let r = run(&store, &layout, &h, &cfg, "all").unwrap();
        let got: Vec<String> = r.findings.iter().map(|f| f.hit.describe()).collect();
        let has = |s: &str| got.iter().any(|g| g.contains(s));
        assert!(has("`sino` is first attested in 1350"), "{got:#?}");
        assert!(has("`tosa` belongs to the late_age era (from 1450)"), "{got:#?}");
        assert!(has("`kata` already shows `d > t` (since 1450); then it was `kada`"), "{got:#?}");
        assert!(has("`hino` is lowland speech, which arises in 1600"), "{got:#?}");
        assert!(has("`moru` is lowland speech"), "a word only the variety has: {got:#?}");
        assert!(has("`nika` is out of use after 1100"), "{got:#?}");
        assert_eq!(r.hits(), 5, "out-of-use is the softer row: {got:#?}");
        let text = render(&r);
        assert!(text.contains("✗ [Kel]") && text.contains("· [Kel]") && text.contains("scene dated 1200"), "{text}");
    }

    #[test]
    fn the_allowlist_suppresses_a_word() {
        let (tmp, store, layout, cfg) = fixture();
        std::fs::write(tmp.path().join("anachronism.hjson"), "{ allow: [ \"sino\" ] }").unwrap();
        let h = Hierarchy::load(&store).unwrap();
        let r = run(&store, &layout, &h, &cfg, "all").unwrap();
        assert!(!r.findings.iter().any(|f| f.hit.word == "sino"));
        assert_eq!(r.allowed, 1);
    }

    #[test]
    fn the_language_at_a_year_and_by_age() {
        let (_tmp, store, _layout, _cfg) = fixture();
        let h = Hierarchy::load(&store).unwrap();
        let kel = language_books(&h).into_iter().find(|b| b.title == "Kel").unwrap();
        let m = LanguageModel::load(&store, &h, &kel).unwrap();
        let hist = history::History::new(&m, None);
        let kata = m.entries.iter().find(|e| e.word == "kata").unwrap();
        assert_eq!(hist.form_at(kata, 1200).as_deref(), Some("kada"));
        assert_eq!(hist.form_at(kata, 1500).as_deref(), Some("kata"));
        assert_eq!(hist.eras.start_of("late_age"), Some(1450));
        let ages = history::by_age(m.phon(), &m.varieties.varieties, "kata");
        assert_eq!(ages, vec![("younger (+1, young)".to_string(), "koto".to_string())]);
    }

    #[test]
    fn language_at_runs_headless() {
        let (tmp, store, _layout, _cfg) = fixture();
        drop(store);
        let ok = crate::cli::language::language_at(tmp.path(), "Kel", "early_age", "kata katan sino", Some("lowland"), true);
        assert!(ok.is_ok(), "{ok:?}");
        let bad = crate::cli::language::language_at(tmp.path(), "Kel", "the_dawn", "kata", None, false);
        assert!(bad.as_ref().is_err_and(|e| e.to_string().contains("not a year, a range or an era")), "{bad:?}");
    }
}
