//! `inkhaven language` diachronic surface: family tree, cognates, comparative
//! reconstruction, sound-change application, and lexicon derivation across a
//! language family. Split out of the flat handler.

use std::path::Path;

use crate::error::{Error, Result};
use crate::store::hierarchy::Hierarchy;

use super::*;

pub(crate) const RECONSTRUCT_SYSTEM: &str = "You are a historical linguist applying the comparative method. \
Given cognate forms from related daughter languages, propose the single most plausible proto-form. \
Mark the proto-form with a leading asterisk. Then list the key regular sound correspondences you \
relied on, and justify the reconstruction in 2–3 sentences. Be concise; output plain text.";

pub(crate) const REALISM_SYSTEM: &str = "You are a historical phonologist. Assess whether a chain of diachronic \
sound changes is typologically plausible — i.e. whether each change is a naturally attested type \
(lenition, assimilation, final devoicing, palatalization, epenthesis, …) and whether the ordering \
is reasonable. Flag any rule that is unnatural or unattested, and give an overall verdict \
(plausible / mixed / implausible). Be concise; output plain text.";

/// LANG-1 P4.3 — AI comparative reconstruction of a proto-form from cognates.
pub(crate) fn reconstruct(
    project: &Path,
    forms: &str,
    gloss: Option<&str>,
    provider: Option<&str>,
) -> Result<()> {
    let layout = ProjectLayout::new(project);
    layout.require_initialized()?;
    let cfg = Config::load_layered(&layout.config_path())?;
    let ai = crate::ai::AiClient::from_config(&cfg.llm)?;
    let (model, _env) = ai.resolve_provider(&cfg.llm, provider)?;
    eprintln!("inkhaven language reconstruct · model: {model}");

    let gloss_clause = gloss.map(|g| format!(" meaning '{g}'")).unwrap_or_default();
    let prompt = format!(
        "Cognate daughter forms{gloss_clause}: {forms}.\n\nReconstruct the proto-form."
    );
    let raw = crate::ai::stream::collect_blocking(
        ai.client.clone(),
        model.to_string(),
        Some(RECONSTRUCT_SYSTEM.to_string()),
        prompt,
    )
    .map_err(|e| Error::Store(format!("inference error: {e}")))?;
    println!("{}", raw.trim());
    Ok(())
}

/// LANG-1 P4.3 — AI genealogical-realism check of a language's sound-change chain.
pub(crate) fn realism_check(project: &Path, language: &str, provider: Option<&str>) -> Result<()> {
    let (store, hierarchy, lang_book) = open_lang_book(project, language)?;
    let dia = load_diachronics(&store, &hierarchy, &lang_book)?.ok_or_else(|| {
        Error::Config(format!("language `{language}` has no diachronics chain to check"))
    })?;

    let cfg = Config::load_layered(&ProjectLayout::new(project).config_path())?;
    let ai = crate::ai::AiClient::from_config(&cfg.llm)?;
    let (model, _env) = ai.resolve_provider(&cfg.llm, provider)?;
    eprintln!("inkhaven language realism-check · {language} · model: {model}");

    let rules_text = dia
        .rules
        .iter()
        .enumerate()
        .map(|(i, r)| format!("{}. {}", i + 1, r.source))
        .collect::<Vec<_>>()
        .join("\n");
    let proto = dia.proto.as_deref().unwrap_or("the proto-language");
    let prompt = format!(
        "Sound-change chain deriving {language} from {proto} (applied in order):\n{rules_text}\n\n\
         Assess the plausibility, rule by rule, then give an overall verdict."
    );
    let raw = crate::ai::stream::collect_blocking(
        ai.client.clone(),
        model.to_string(),
        Some(REALISM_SYSTEM.to_string()),
        prompt,
    )
    .map_err(|e| Error::Store(format!("inference error: {e}")))?;
    println!("{}", raw.trim());
    Ok(())
}

/// All per-language `Book` nodes under the `Language` system book.
pub(crate) fn all_language_books(hierarchy: &Hierarchy) -> Vec<crate::store::node::Node> {
    let Some(lang_root) = hierarchy
        .iter()
        .find(|n| n.kind == NodeKind::Book && n.system_tag.as_deref() == Some(SYSTEM_TAG_LANGUAGES))
    else {
        return Vec::new();
    };
    hierarchy
        .children_of(Some(lang_root.id))
        .into_iter()
        .filter(|n| n.kind == NodeKind::Book)
        .cloned()
        .collect()
}

/// LANG-1 P4.2 — print the language-family tree.
pub(crate) fn family_tree(project: &Path, json: bool) -> Result<()> {
    let layout = ProjectLayout::new(project);
    layout.require_initialized()?;
    let cfg = Config::load_layered(&layout.config_path())?;
    let store = Store::open(layout, &cfg)?;
    let hierarchy = Hierarchy::load(&store)?;

    let langs = all_language_books(&hierarchy);
    if langs.is_empty() && !json {
        eprintln!("{}", super::wording::NO_LANGUAGES);
        return Ok(());
    }
    let mut pairs: Vec<(String, Option<String>)> = Vec::new();
    for l in &langs {
        let proto = load_diachronics(&store, &hierarchy, l)?.and_then(|d| d.proto);
        pairs.push((l.title.clone(), proto));
    }

    // LANG-2 P3 — horizontal contact edges alongside the vertical inheritance.
    let mut edges: Vec<(String, String, String)> = Vec::new(); // (a, b, region)
    for l in &langs {
        if let Some(c) = load_contact(&store, &hierarchy, l)? {
            for n in &c.with {
                let (mut a, mut b) = (l.title.clone(), n.clone());
                if a.to_lowercase() > b.to_lowercase() {
                    std::mem::swap(&mut a, &mut b);
                }
                edges.push((a, b, c.region.clone()));
            }
        }
    }
    edges.sort();
    edges.dedup_by(|x, y| x.0.eq_ignore_ascii_case(&y.0) && x.1.eq_ignore_ascii_case(&y.1));

    let shape = shapes::FamilyTree {
        languages: pairs.iter().map(|(name, proto)| shapes::Descent { name: name.clone(), proto: proto.clone() }).collect(),
        contact: edges.iter().map(|(a, b, region)| shapes::ContactEdge { a: a.clone(), b: b.clone(), region: region.clone() }).collect(),
    };
    emit(json, &shape, |_| {
        print!("{}", crate::conlang::diachronic::family::render_tree(&pairs));
        if !edges.is_empty() {
            println!("\ncontact (horizontal):");
            for (a, b, region) in &edges {
                let where_ = if region.is_empty() { String::new() } else { format!("  ({region})") };
                println!("  {a} ⇄ {b}{where_}");
            }
        }
    })
}

/// LANG-1 P4.2 — the cognate set of a proto-form across its daughters.
pub(crate) fn cognates(project: &Path, proto: &str, form: &str, json: bool) -> Result<()> {
    let (store, hierarchy, proto_book) = open_lang_book(project, proto)?;
    let proto_phon = load_phonology(&store, &hierarchy, &proto_book)?.unwrap_or_default();

    // Daughters: languages whose diachronics `proto` names this language.
    let mut reflexes: Vec<shapes::Cognate> = Vec::new();
    for l in all_language_books(&hierarchy) {
        if l.id == proto_book.id {
            continue;
        }
        let Some(dia) = load_diachronics(&store, &hierarchy, &l)? else { continue };
        if dia.proto.as_deref().is_some_and(|p| p.eq_ignore_ascii_case(&proto_book.title)) {
            let reflex = crate::conlang::diachronic::apply::derive_form(&proto_phon, &dia.rules, form);
            reflexes.push(shapes::Cognate { language: l.title.clone(), reflex });
        }
    }
    reflexes.sort_by(|a, b| (&a.language, &a.reflex).cmp(&(&b.language, &b.reflex)));

    // `reflexes` carries the same `{language, reflex}` rows `ink.lang.cognates` returns.
    let shape = shapes::CognateSet { proto: proto_book.title.clone(), form: form.to_string(), reflexes };
    emit(json, &shape, |s| {
        println!("cognate set · *{} ({})", s.form, s.proto);
        if s.reflexes.is_empty() {
            println!("  (no daughter languages declare {} as their proto)", s.proto);
            return;
        }
        for c in &s.reflexes {
            println!("  {:<16} {}", c.language, c.reflex);
        }
    })
}

/// Resolve a daughter's proto-language: its `Book` node + phonology (the
/// sound changes are defined on proto sounds, so segmentation + classes come
/// from the proto's inventory).
pub(crate) fn resolve_proto(
    store: &Store,
    hierarchy: &Hierarchy,
    dia: &crate::conlang::types::diachronic::Diachronics,
    daughter: &str,
) -> Result<(crate::store::node::Node, crate::conlang::Phonology, String)> {
    let proto_name = dia.proto.clone().ok_or_else(|| {
        Error::Config(format!(
            "language `{daughter}`'s diachronics block has no `proto` — name the parent language"
        ))
    })?;
    let lang_root = hierarchy
        .iter()
        .find(|n| n.kind == NodeKind::Book && n.system_tag.as_deref() == Some(SYSTEM_TAG_LANGUAGES))
        .ok_or_else(|| Error::Store("Language system book missing".into()))?;
    let proto_book = hierarchy
        .children_of(Some(lang_root.id))
        .into_iter()
        .find(|n| n.kind == NodeKind::Book && n.title.eq_ignore_ascii_case(&proto_name))
        .cloned()
        .ok_or_else(|| super::wording::proto_language_not_found(&proto_name))?;
    let proto_phon = load_phonology(store, hierarchy, &proto_book)?.unwrap_or_default();
    Ok((proto_book, proto_phon, proto_name))
}

/// LANG-1 P4.1 — evolve a single proto-form through a language's sound-change
/// chain (segmented with the proto's inventory).
pub(crate) fn sound_change(project: &Path, language: &str, form: &str, json: bool) -> Result<()> {
    let (store, hierarchy, daughter_book) = open_lang_book(project, language)?;
    let dia = load_diachronics(&store, &hierarchy, &daughter_book)?.ok_or_else(|| {
        Error::Config(format!(
            "language `{language}` has no diachronics — add a `{{ diachronics: {{ proto, rules }} }}` \
             block to its Phonology chapter"
        ))
    })?;
    let (_proto_book, proto_phon, proto_name) = resolve_proto(&store, &hierarchy, &dia, language)?;
    let daughter = crate::conlang::diachronic::apply::derive_form(&proto_phon, &dia.rules, form);
    let shape = shapes::SoundChanged { proto: proto_name, form: form.to_string(), result: daughter, rules: dia.rules.len() };
    emit(json, &shape, |s| {
        println!("{}  >  {}   (from {}, {})", s.form, s.result, s.proto, super::wording::plural(s.rules, "rule", "rules"));
    })
}

/// LING-1 L-P1 — the Consequence Tracer. Preview a pending sound change across
/// the current lexicon (which words shift, which distinctions merge) without
/// committing it.
pub(crate) fn trace(project: &Path, language: &str, rule: &str, limit: usize, json: bool) -> Result<()> {
    let (store, hierarchy, lang_book) = open_lang_book(project, language)?;
    let phon = load_phonology(&store, &hierarchy, &lang_book)?.unwrap_or_default();
    let entries = load_dictionary(&store, &hierarchy, &lang_book)?;
    let report = crate::conlang::trace::trace_sound_change(&phon, &entries, rule, limit.max(1));

    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&report)
                .map_err(|e| Error::Store(format!("serialising trace: {e}")))?
        );
        return Ok(());
    }

    println!("consequence trace · {language} · rule  {rule}");
    print_trace_body(&report);
    Ok(())
}

/// Print the body of a consequence trace — validity, affected count, the sample
/// changes, and any new homophones. Shared by `trace` and the hypothesis
/// consequence check; the caller prints its own header first.
pub(crate) fn print_trace_body(report: &crate::conlang::trace::TraceReport) {
    if !report.rule_valid {
        println!(
            "  ✗ could not parse the rule. Use the form `X > Y / A _ B`, e.g. `s > ʃ / _ i` \
             or `d > t / _ #`."
        );
        return;
    }
    if report.analyzable_words == 0 {
        println!("  (no analysable words — define a phoneme inventory and add dictionary entries)");
        return;
    }
    println!("  affects {} of {} analysable word(s)", report.affected, report.analyzable_words);
    if !report.changes.is_empty() {
        println!("  changes:");
        for c in &report.changes {
            let gloss = if c.gloss.is_empty() { String::new() } else { format!("  ‘{}’", c.gloss) };
            println!("      {}  >  {}{gloss}", c.from, c.to);
        }
    }
    if report.new_homophones.is_empty() {
        println!("  no new homophones — the change merges nothing.");
    } else {
        println!(
            "  ⚠ {} new homophone set(s) ({} words merged):",
            report.new_homophones.len(),
            report.merged_words
        );
        for h in &report.new_homophones {
            println!("      {} ← {}", h.form, h.words.join(", "));
        }
    }
}

/// LANG-1 P4.1 — derive a daughter lexicon from its proto.
/// 3.27 RS-J — `--at` applies only the rules dated up to that point (the
/// daughter's eras); the forms are written in the daughter's orthography, and
/// stress and tone carry where its phonology allows.
pub(crate) fn derive_lexicon_cmd(project: &Path, language: &str, yes: bool, at: Option<&str>) -> Result<()> {
    let (store, hierarchy, daughter_book) = open_lang_book(project, language)?;
    let dia = load_diachronics(&store, &hierarchy, &daughter_book)?.ok_or_else(|| {
        Error::Config(format!("language `{language}` has no diachronics block"))
    })?;
    let (proto_book, proto_phon, proto_name) = resolve_proto(&store, &hierarchy, &dia, language)?;
    let proto_entries = load_dictionary(&store, &hierarchy, &proto_book)?;
    if proto_entries.is_empty() {
        eprintln!("note: proto `{proto_name}` has no dictionary entries to derive from");
    }
    let daughter = crate::conlang::model::LanguageModel::load(&store, &hierarchy, &daughter_book)?;
    let eras = crate::conlang::dating::Eras::new(&daughter.overview.as_ref().map(|o| o.eras.clone()).unwrap_or_default());
    let rules = rules_as_of(&dia.rules, &eras, at, &daughter_book.title)?;
    let daughter_phon = daughter.phonology.as_ref().filter(|p| !p.phonemes.is_empty());
    let derived = crate::conlang::diachronic::apply::derive_lexicon_in(&proto_phon, &rules, &proto_entries, daughter_phon);

    let at_label = at.map(|a| format!(" · as of {a}")).unwrap_or_default();
    println!(
        "derive {language} from {proto_name} · {}{at_label} · {}:",
        super::wording::plural(rules.len(), "rule", "rules"),
        super::wording::entries(derived.len())
    );
    if rules.len() < dia.rules.len() {
        println!("  ({} dated after {} left out)", super::wording::plural(dia.rules.len() - rules.len(), "rule", "rules"), at.unwrap_or(""));
    }
    for d in &derived {
        println!("  {:<14} > {:<14} {}", d.proto_form, d.form, d.gloss);
    }

    if yes {
        let added = write_derived(project, &store, &daughter_book, &derived, &proto_name, at)?;
        eprintln!("\nadded {} derived to {language}'s Dictionary", super::wording::entries(added));
    } else {
        eprintln!("\n(dry run — re-run with --yes to add the {} derived)", super::wording::entries(derived.len()));
    }
    Ok(())
}

/// 3.27 RS-J — the chain as of `at` (a year or an era of `eras`), or the
/// whole chain.
fn rules_as_of(
    rules: &[crate::conlang::types::AllophonyRule],
    eras: &crate::conlang::dating::Eras,
    at: Option<&str>,
    language: &str,
) -> Result<Vec<crate::conlang::types::AllophonyRule>> {
    let Some(at) = at else { return Ok(rules.to_vec()) };
    let year = eras.start_of(at).ok_or_else(|| {
        Error::Config(format!("`{at}` is not a year, a range or an era of {language} (Meta/overview `eras`)"))
    })?;
    // Audit 3.27 C39: a rule dated by an era this language does not define
    // would apply whatever `--at` says; leave it out, and say so.
    let (dated, unknown): (Vec<_>, Vec<_>) = rules
        .iter()
        .cloned()
        .partition(|r| r.since.as_deref().is_none_or(|s| eras.start_of(s).is_some()));
    for r in &unknown {
        eprintln!(
            "  note: a rule dated `{}` is left out — {language} has no such era (add it to Meta/overview `eras`)",
            r.since.as_deref().unwrap_or_default()
        );
    }
    Ok(crate::conlang::history::rules_at(&dated, eras, year))
}

/// Add derived entries to a daughter's Dictionary; returns how many.
fn write_derived(
    project: &Path,
    store: &Store,
    daughter_book: &crate::store::node::Node,
    derived: &[crate::conlang::diachronic::apply::DerivedEntry],
    proto_name: &str,
    at: Option<&str>,
) -> Result<usize> {
    let cfg = Config::load_layered(&ProjectLayout::new(project).config_path())?;
    let mut added = 0usize;
    let mut writer = DictionaryWriter::open(store, &cfg, daughter_book)?;
    let when = at.map(|a| format!(" (as of {a})")).unwrap_or_default();
    for d in derived {
        let entry = ImportEntry {
            word: d.form.clone(),
            pos: d.pos.clone(),
            translation: d.gloss.clone(),
            etymology: format!("from {proto_name} *{} via sound change{when}", d.proto_form),
            stress: d.stress,
            tone: d.tone.clone(),
            ..Default::default()
        };
        match writer.add_imported(&entry) {
            Ok(_) => added += 1,
            Err(e) => eprintln!("  skipped {}: {e}", d.form),
        }
    }
    writer.finish()?;
    Ok(added)
}

/// A `--rule` argument: SPE, optionally `@since`.
fn parse_rule_arg(arg: &str) -> Result<crate::conlang::types::AllophonyRule> {
    let (spe, since) = match arg.rsplit_once('@') {
        Some((r, s)) if !s.trim().is_empty() => (r.trim(), Some(s.trim().to_string())),
        _ => (arg.trim(), None),
    };
    let mut rule = crate::conlang::types::AllophonyRule::parse(spe)
        .map_err(|e| Error::Config(format!("--rule `{arg}`: {e} (use `X > Y / A _ B`)")))?;
    rule.since = since;
    Ok(rule)
}

fn hjson_str(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\"").replace(['\n', '\r'], " "))
}

/// The `{ diachronics: … }` paragraph body.
fn diachronics_body(proto: &str, rules: &[crate::conlang::types::AllophonyRule]) -> String {
    let mut s = format!("{{ diachronics: {{\n    proto: {}\n    rules: [\n", hjson_str(proto));
    for r in rules {
        match &r.since {
            Some(since) => s.push_str(&format!("      {{ rule: {}, since: {} }}\n", hjson_str(&r.source), hjson_str(since))),
            None => s.push_str(&format!("      {{ rule: {} }}\n", hjson_str(&r.source))),
        }
    }
    s.push_str("    ]\n} }\n");
    s
}

/// The daughter's Meta/overview: the scaffold's, pointing at the proto, with
/// the proto's eras (so `since` and `--at` mean the same years).
fn daughter_overview(
    body: &str,
    proto: &str,
    proto_family: &str,
    eras: &std::collections::BTreeMap<String, crate::conlang::dating::EraSpan>,
    at: Option<&str>,
) -> String {
    let family = if proto_family.trim().is_empty() { proto.to_string() } else { format!("{} › {proto}", proto_family.trim()) };
    let mut out = crate::sources::set_hjson_field(body, "family", &family);
    let when = at.map(|a| format!(" as of {a}")).unwrap_or_default();
    out = crate::sources::set_hjson_field(
        &out,
        "notes",
        &format!("Daughter of {proto}{when}: its words derive from {proto}'s through the diachronics block in Phonology."),
    );
    if !eras.is_empty() {
        let items: Vec<String> = eras
            .iter()
            .map(|(k, v)| {
                let mut parts = Vec::new();
                if let Some(f) = v.from {
                    parts.push(format!("from: {f}"));
                }
                if let Some(t) = v.to {
                    parts.push(format!("to: {t}"));
                }
                // Quoted: a proto era such as "Third Age" made an unquoted
                // key serde-hjson rejects, and the whole overview with it
                // (audit 3.27 C16).
                format!("{}: {{ {} }}", hjson_str(k), parts.join(", "))
            })
            .collect();
        let line = format!("  eras: {{ {} }}", items.join(", "));
        let mut lines: Vec<&str> = out.lines().collect();
        if let Some(close) = lines.iter().rposition(|l| l.trim() == "}") {
            lines.insert(close, &line);
            let mut joined = lines.join("\n");
            joined.push('\n');
            out = joined;
        }
    }
    out
}

/// 3.27 RS-J — `inkhaven language new-daughter <proto> <name> [--at] [--rule …]`.
pub(crate) fn new_daughter(project: &Path, proto: &str, name: &str, at: Option<&str>, rule_args: &[String]) -> Result<()> {
    let layout = ProjectLayout::new(project);
    layout.require_initialized()?;
    let cfg = Config::load_layered(&layout.config_path())?;
    let store = Store::open(layout, &cfg)?;
    let hierarchy = Hierarchy::load(&store)?;
    let proto_book = all_language_books(&hierarchy)
        .into_iter()
        .find(|b| b.title.eq_ignore_ascii_case(proto.trim()))
        .ok_or_else(|| super::wording::proto_language_not_found(proto))?;
    let proto_model = crate::conlang::model::LanguageModel::load(&store, &hierarchy, &proto_book)?;
    let proto_phon = proto_model.phon().clone();
    if proto_phon.phonemes.is_empty() {
        return Err(Error::Config(format!(
            "`{}` has no phoneme inventory — a daughter's sounds are derived from the proto's",
            proto_book.title
        )));
    }
    let rules: Vec<_> = rule_args.iter().map(|r| parse_rule_arg(r)).collect::<Result<_>>()?;
    let proto_overview = proto_model.overview.clone().unwrap_or_default();
    let eras = crate::conlang::dating::Eras::new(&proto_overview.eras);
    let effective = rules_as_of(&rules, &eras, at, &proto_book.title)?;

    // The book, its overview, the inventory after the chain, the chain.
    let book = init_language(&store, &cfg, name)?;
    // Audit 3.27 C41: a failure after the book exists takes the half-built
    // language away again, so a re-run does not meet "already exists".
    let built = (|| -> Result<_> {
        let h = Hierarchy::load(&store)?;
        let overview = h
            .children_of(Some(book.id))
            .into_iter()
            .find(|n| n.kind == NodeKind::Chapter && n.title.eq_ignore_ascii_case("Meta"))
            .and_then(|meta| h.children_of(Some(meta.id)).into_iter().find(|n| n.title.eq_ignore_ascii_case("overview")))
            .cloned();
        if let Some(mut node) = overview {
            let body = store.get_content(node.id)?.map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
            let body = crate::sources::set_hjson_field(&body, "name", name);
            let new = daughter_overview(&body, &proto_book.title, &proto_overview.family, &proto_overview.eras, at);
            // The paragraph file and the store both (a later `reindex` reads the file).
            if let Some(rel) = &node.file {
                crate::io_atomic::write(&store.project_root().join(rel), new.as_bytes()).map_err(Error::Io)?;
            }
            store.update_paragraph_content(&mut node, new.as_bytes())?;
        }
        let inventory = crate::conlang::diachronic::apply::inventory_after(&proto_phon, &effective, &proto_model.entries);
        let inv_body = serde_json::to_string_pretty(&serde_json::json!({ "phonemes": inventory }))
            .map_err(|e| Error::Store(format!("serialising the inventory: {e}")))?;
        create_chapter_paragraph(&store, &cfg, &book, "Phonology", "inventory", &format!("{inv_body}\n"))?;
        create_chapter_paragraph(&store, &cfg, &book, "Phonology", "diachronics", &diachronics_body(&proto_book.title, &rules))?;

        // The derivation, in the daughter's orthography.
        let daughter_phon = crate::conlang::Phonology { phonemes: inventory.clone(), ..Default::default() };
        let derived =
            crate::conlang::diachronic::apply::derive_lexicon_in(&proto_phon, &effective, &proto_model.entries, Some(&daughter_phon));
        let added = if derived.is_empty() { 0 } else { write_derived(project, &store, &book, &derived, &proto_book.title, at)? };
        Ok((inventory, derived, added))
    })();
    let (inventory, derived, added) = match built {
        Ok(x) => x,
        Err(e) => {
            if let Ok(h) = Hierarchy::load(&store) {
                if let Some(node) = h.get(book.id) {
                    let ids = h.collect_subtree(book.id);
                    let fs_rel = h.fs_path(node, &crate::project::ProjectLayout::new(project));
                    let _ = store.delete_subtree(&fs_rel, &ids);
                }
            }
            return Err(Error::Store(format!("new-daughter: {e} — the half-built `{name}` was removed")));
        }
    };

    let at_label = at.map(|a| format!(" as of {a}")).unwrap_or_default();
    println!("new daughter `{name}` of {}{at_label}", proto_book.title);
    println!(
        "  inventory: {} ({})",
        super::wording::plural(inventory.len(), "phoneme", "phonemes"),
        inventory.iter().map(|p| p.ipa.as_str()).collect::<Vec<_>>().join(" ")
    );
    if rules.is_empty() {
        let arg = if name.contains(char::is_whitespace) { format!("\"{name}\"") } else { name.to_string() };
        println!("  diachronics: empty — add rules to `{name}/Phonology/diachronics`, then `inkhaven language derive-lexicon {arg} --yes`");
    } else {
        println!(
            "  diachronics: {} ({} in effect)",
            super::wording::plural(rules.len(), "rule", "rules"),
            effective.len()
        );
    }
    println!("  dictionary: {} derived from {}", super::wording::entries(added), proto_book.title);
    for d in derived.iter().take(12) {
        println!("    {:<14} > {:<14} {}", d.proto_form, d.form, d.gloss);
    }
    if derived.len() > 12 {
        println!("    … {} more", derived.len() - 12);
    }
    Ok(())
}

#[cfg(test)]
mod daughter_tests {
    use super::*;

    #[test]
    fn a_rule_argument_parses_with_its_date_and_the_block_round_trips() {
        let r = parse_rule_arg("k > h / V _ V@late_age").unwrap();
        assert_eq!(r.since.as_deref(), Some("late_age"));
        assert_eq!(r.source.trim(), "k > h / V _ V");
        assert!(parse_rule_arg("not a rule").is_err());
        let body = diachronics_body("Proto Kel", &[r, parse_rule_arg("p > f / _ #").unwrap()]);
        let d = crate::conlang::types::diachronic::Diachronics::from_hjson(&body).unwrap().unwrap();
        assert_eq!(d.proto.as_deref(), Some("Proto Kel"));
        assert_eq!(d.rules.len(), 2);
        assert_eq!(d.rules[0].since.as_deref(), Some("late_age"));
        let empty = crate::conlang::types::diachronic::Diachronics::from_hjson(&diachronics_body("Proto Kel", &[])).unwrap();
        assert!(empty.is_some_and(|d| d.rules.is_empty()), "a proto with no rules yet is still a history");
    }

    #[test]
    fn the_overview_points_at_the_proto_and_carries_its_eras() {
        let mut eras = std::collections::BTreeMap::new();
        eras.insert("late_age".to_string(), crate::conlang::dating::EraSpan { from: Some(1450), to: None });
        // Audit 3.27 C16: an era name with a space stays a parseable key.
        eras.insert("Third Age".to_string(), crate::conlang::dating::EraSpan { from: Some(3000), to: Some(3021) });
        let body = "{\n  name: \"Low Kel\"\n  family: \"\"\n  notes: \"\"\n}\n";
        let out = daughter_overview(body, "Kel", "Coastal", &eras, Some("late_age"));
        let o = crate::language_entry::parse_meta_overview(&out).unwrap().unwrap();
        assert_eq!(o.family, "Coastal › Kel");
        assert_eq!(o.eras.get("late_age").and_then(|e| e.from), Some(1450));
        assert_eq!(o.eras.get("Third Age").and_then(|e| e.to), Some(3021));
        assert!(out.contains("Daughter of Kel as of late_age"), "{out}");
    }
}

/// 3.26 LP-E — one word as it stood in `at`: its proto form run through the
/// rules dated by then and re-inflected by its cell, then `variety`'s changes
/// dated by then. Returns the older form and the notes on it. `rules_pending`:
/// some rule is not yet in effect (so a missing proto form is worth a note).
/// Shared with `translate --at` (LP-I).
pub(crate) fn word_at(
    model: &crate::conlang::model::LanguageModel,
    history: &crate::conlang::history::History<'_>,
    w: &str,
    at: i64,
    variety: Option<&crate::conlang::types::variety::Variety>,
    rules_pending: bool,
) -> (String, Vec<String>) {
    use crate::conlang::history::rules_at;
    let forms = model.forms();
    let Some(hit) = forms.lookup(w).first() else {
        return (w.to_string(), vec!["not a word of the lexicon".into()]);
    };
    let Some(entry) = model.entries.get(hit.entry) else {
        return (w.to_string(), Vec::new());
    };
    let mut note = Vec::new();
    let (from, until) = history.entry_dates(entry);
    if let Some(f) = from.filter(|f| *f > at) {
        note.push(format!("not attested until {f}"));
    }
    if let Some(u) = until.filter(|u| *u < at) {
        note.push(format!("out of use after {u}"));
    }
    let mut then = match history.form_at(entry, at) {
        Some(root) if hit.cell.is_empty() => root,
        Some(root) => {
            // Re-inflect the older root by the same cell.
            let older = model
                .morph()
                .paradigm_for(entry.paradigm.as_deref(), &entry.pos)
                .and_then(|t| {
                    crate::conlang::morphology::paradigm::generate(model.phon(), model.morph(), t, &root, &entry.translation)
                        .into_iter()
                        .find(|r| r.features == hit.features && !hit.features.is_empty())
                })
                .map(|r| r.form);
            match older {
                Some(f) => f,
                None => {
                    note.push(format!("root then `{root}`; the inflection is not re-derived"));
                    w.to_string()
                }
            }
        }
        None => {
            if rules_pending {
                note.push("no proto form (proto lexicon or `*etymology`) to derive from".into());
            }
            w.to_string()
        }
    };
    if let Some(v) = variety {
        let changes = rules_at(&v.sound_changes, &history.eras, at);
        then = crate::conlang::diachronic::apply::derive_form(model.phon(), &changes, &then);
    }
    (then, note)
}

/// 3.26 LP-E — `inkhaven language at <lang> <year> <text>`: the words as they
/// stood in `year` (a Timeline year or an era name). Each word's proto form —
/// from the proto language's lexicon, else the entry's `*etymology` — runs
/// through only the diachronic rules dated by then (undated rules count as in
/// effect); an inflected form is re-inflected on the older root by its cell.
/// `--variety` adds that variety's changes dated by then.
pub(crate) fn language_at(project: &Path, language: &str, year: &str, text: &str, variety: Option<&str>, json: bool) -> Result<()> {
    use unicode_segmentation::UnicodeSegmentation;
    use crate::conlang::history::History;
    let (store, hierarchy, lang_book) = open_lang_book(project, language)?;
    let model = crate::conlang::model::LanguageModel::load(&store, &hierarchy, &lang_book)?;
    let proto_model = model
        .diachronics
        .as_ref()
        .and_then(|d| d.proto.clone())
        .and_then(|p| all_language_books(&hierarchy).into_iter().find(|b| b.title.eq_ignore_ascii_case(p.trim())))
        .and_then(|b| crate::conlang::model::LanguageModel::load(&store, &hierarchy, &b).ok());
    let history = History::new(&model, proto_model.as_ref());
    let at = history.eras.start_of(year).ok_or_else(|| {
        Error::Config(format!(
            "`{year}` is not a year, a range or an era of {} (Meta/overview `eras`)",
            lang_book.title
        ))
    })?;
    let rules: &[crate::conlang::types::AllophonyRule] = model.diachronics.as_ref().map(|d| d.rules.as_slice()).unwrap_or(&[]);
    let pending: Vec<String> = rules
        .iter()
        .filter_map(|r| {
            let since = history.eras.start_of(r.since.as_deref()?)?;
            (since > at).then(|| format!("{} (since {since})", r.source))
        })
        .collect();
    let var = match variety {
        Some(v) => Some(model.varieties.get(v).ok_or_else(|| Error::Config(format!("{} has no variety `{v}`", lang_book.title)))?),
        None => None,
    };
    let mut notes: Vec<String> = Vec::new();
    if let Some(v) = var
        && let Some(since) = history.variety_since(v)
        && since > at
    {
        notes.push(format!("the {} variety only arises in {since}", v.id));
    }

    let mut rows: Vec<(String, String, String)> = Vec::new();
    for w in text.unicode_words() {
        let (then, note) = word_at(&model, &history, w, at, var, !pending.is_empty());
        rows.push((w.to_string(), then, note.join("; ")));
    }

    if json {
        let v = serde_json::json!({
            "language": lang_book.title,
            "year": at,
            "variety": var.map(|v| v.id.clone()),
            "not_yet": pending,
            "notes": notes,
            "words": rows.iter().map(|(w, t, n)| serde_json::json!({ "word": w, "then": t, "note": n })).collect::<Vec<_>>(),
        });
        out!("{}", serde_json::to_string_pretty(&v).map_err(|e| Error::Store(format!("serialising: {e}")))?);
        return Ok(());
    }
    let var_label = var.map(|v| format!(" ({})", v.id)).unwrap_or_default();
    out!("{}{var_label} in {at}", lang_book.title);
    let wl = rows.iter().map(|(w, _, _)| w.chars().count()).max().unwrap_or(0);
    let tl = rows.iter().map(|(_, t, _)| t.chars().count()).max().unwrap_or(0);
    for (w, t, n) in &rows {
        let n = if n.is_empty() { String::new() } else { format!("  ({n})") };
        out!("  {w:<wl$}  →  {t:<tl$}{n}");
    }
    if !pending.is_empty() {
        out!("\n  not yet in effect: {}", pending.join(" · "));
    }
    for n in &notes {
        out!("  note: {n}");
    }
    Ok(())
}
