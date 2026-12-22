//! 3.25 READ-E — `/anachronism --deep`: the nouns the deterministic pass
//! cannot know.
//!
//! The noun pass of 3.24 sees the Glossary, the rosters, the World, the
//! curated list and capitalised phrases; it cannot see a *crinoline*, a
//! *postal order* or *the cold shoulder* unless the author listed it. `--deep`
//! asks the provider, **once per chapter**, for the period-sensitive words of
//! the chapter's dated paragraphs — objects, materials, foods, institutions,
//! professions, idioms — copied verbatim. A proposed term that does not occur
//! in the text is dropped (no invented vocabulary), the rest join the
//! paragraphs they occur in as `deep` terms and are dated like every other
//! term: Wikidata through the 90-day cache, under the namesake filter.
//!
//! Replies are cached by chapter in `.inkhaven/anachronism-deep.json`, keyed
//! by a fingerprint of the text sent: an unchanged chapter is never asked
//! twice. The plan prints first, `--dry-run` stops there, `--max N` caps the
//! calls (default [`DEFAULT_MAX`]); the TUI also stops at the session budget.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use anyhow::Result;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::anachronism::{contains_word, Candidate, Plan, Span, Term, TermSource};
use crate::project::ProjectLayout;

/// Provider calls per run unless `--max` says otherwise.
pub(crate) const DEFAULT_MAX: usize = 12;
/// Text sent per chapter; a longer chapter is cut here (and the plan says so).
pub(crate) const MAX_CHAPTER_CHARS: usize = 16_000;
/// Terms kept from one reply.
pub(crate) const MAX_TERMS: usize = 30;
/// Bumped when the prompt changes, so cached replies to the old one expire.
const PROMPT_VERSION: u32 = 1;

// ───────────────────────── the chapter cache ─────────────────────────

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct DeepEntry {
    pub path: String,
    pub fingerprint: String,
    pub terms: Vec<String>,
    pub at: String,
}

/// `.inkhaven/anachronism-deep.json` — chapter id → the terms its text gave.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct DeepCache {
    #[serde(default)]
    pub chapters: BTreeMap<String, DeepEntry>,
}

impl DeepCache {
    pub(crate) fn path(layout: &ProjectLayout) -> std::path::PathBuf {
        layout.root.join(".inkhaven").join("anachronism-deep.json")
    }

    pub(crate) fn load(layout: &ProjectLayout) -> DeepCache {
        super::load_sidecar(&DeepCache::path(layout), "anachronism deep cache")
    }

    pub(crate) fn save(&self, layout: &ProjectLayout) -> Result<()> {
        std::fs::create_dir_all(layout.root.join(".inkhaven"))?;
        let json = serde_json::to_string_pretty(self)?;
        crate::io_atomic::write(&DeepCache::path(layout), json.as_bytes())?;
        Ok(())
    }

    /// The cached terms of a chapter whose text is unchanged.
    pub(crate) fn get(&self, chapter: Uuid, fingerprint: &str) -> Option<&Vec<String>> {
        self.chapters.get(&chapter.to_string()).filter(|e| e.fingerprint == fingerprint).map(|e| &e.terms)
    }
}

/// FNV-1a over the prompt version and the text: stable across Rust releases
/// (the std hasher is not), so the cache survives an upgrade.
pub(crate) fn fingerprint(text: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in PROMPT_VERSION.to_le_bytes().iter().chain(text.as_bytes()) {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}

// ───────────────────────── the plan ─────────────────────────

/// One chapter's worth of dated paragraphs, as sent to the provider.
#[derive(Debug, Clone)]
pub(crate) struct Job {
    pub chapter: Uuid,
    pub path: String,
    pub span: Span,
    pub paragraphs: usize,
    pub text: String,
    pub truncated: bool,
    pub fingerprint: String,
}

/// Group the plan's dated paragraphs (with and without terms) by chapter, in
/// manuscript order.
pub(crate) fn jobs(plan: &Plan) -> Vec<Job> {
    let mut order: Vec<Uuid> = Vec::new();
    let mut by: BTreeMap<Uuid, Vec<&Candidate>> = BTreeMap::new();
    // The plan filed paragraphs with and without terms in two lists; `seq`
    // restores the manuscript walk, so chapters and their paragraphs keep
    // their order.
    let mut paras: Vec<&Candidate> = plan.candidates.iter().chain(plan.quiet_paras.iter()).collect();
    paras.sort_by_key(|c| c.seq);
    for c in paras {
        let Some(ch) = c.chapter else { continue };
        if !by.contains_key(&ch) {
            order.push(ch);
        }
        by.entry(ch).or_default().push(c);
    }
    order
        .into_iter()
        .filter_map(|ch| {
            let list = by.remove(&ch)?;
            let mut span = list[0].span;
            span.inherited = false;
            let mut text = String::new();
            for c in &list {
                span.merge(c.span);
                if !text.is_empty() {
                    text.push_str("\n\n");
                }
                text.push_str(c.text.trim());
            }
            let truncated = text.chars().count() > MAX_CHAPTER_CHARS;
            if truncated {
                text = text.chars().take(MAX_CHAPTER_CHARS).collect();
            }
            // The scene years are part of the prompt (`set in …`, `before …`):
            // a Timeline edit that moves the chapter asks again.
            let fingerprint = fingerprint(&format!("{}\u{1f}{text}", years(&span)));
            Some(Job { chapter: ch, path: list[0].chapter_path.clone(), span, paragraphs: list.len(), text, truncated, fingerprint })
        })
        .collect()
}

/// The scene years as the prompt and the plan state them.
fn years(span: &Span) -> String {
    if span.start == span.end { span.start.to_string() } else { format!("{}–{}", span.start, span.end) }
}

pub(crate) fn prompts(job: &Job, language: &str) -> (String, String) {
    let system = format!(
        "You are a historical copy-editor checking a {language} novel for anachronisms. You list words; \
         you do not date them, explain them or judge them."
    );
    let user = format!(
        "The passages below are set in {years}. List the words and short phrases in them that name things \
         whose first appearance can be dated: objects and technologies, materials, foods and drinks, \
         clothing, institutions and organisations, professions, units and currencies, idioms and set \
         expressions.\n\
         Rules:\n\
         - copy each exactly as it appears in the text (1–4 words), one per line, nothing else on the line;\n\
         - leave out people's names and ordinary words for things that plainly existed long before {start};\n\
         - at most {MAX_TERMS} lines; reply NONE if there is nothing.\n\n\
         ---\n{text}\n---",
        years = years(&job.span),
        start = job.span.start,
        text = job.text,
    );
    (system, user)
}

/// The terms of a reply that occur verbatim in the chapter text, deduplicated,
/// at most [`MAX_TERMS`]. Bullets, numbering, quotes, emphasis and a trailing
/// gloss (` — invented 1876`, `: a cloth`) are stripped; preamble lines and
/// `NONE` are skipped.
pub(crate) fn parse_terms(reply: &str, text: &str) -> Vec<String> {
    let hay = text.to_lowercase();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut out = Vec::new();
    for line in reply.lines() {
        let mut t = line.trim();
        if t.is_empty() || t.ends_with(':') || t.starts_with("---") {
            continue;
        }
        t = t.trim_start_matches(['-', '*', '•', '·', ' ']);
        let digits = t.chars().take_while(|c| c.is_ascii_digit()).count();
        if digits > 0 && t[digits..].starts_with(['.', ')']) {
            t = &t[digits + 1..];
        }
        for sep in [" — ", " – ", " - ", ": ", " (", "\t"] {
            if let Some(i) = t.find(sep) {
                t = &t[..i];
            }
        }
        let t = t
            .trim()
            .trim_matches(|c: char| matches!(c, '"' | '\'' | '`' | '*' | '_' | '“' | '”' | '‘' | '’' | '«' | '»'))
            .trim_end_matches(['.', ',', ';'])
            .trim();
        let words = t.split_whitespace().count();
        // `NONE`, `**None.**`, `- none` — checked after the decoration is gone.
        if !(1..=4).contains(&words) || t.chars().count() < 3 || t.eq_ignore_ascii_case("none") {
            continue;
        }
        let key = t.to_lowercase();
        if !contains_word(&hay, &key) || !seen.insert(key) {
            continue;
        }
        out.push(t.to_string());
        if out.len() >= MAX_TERMS {
            break;
        }
    }
    out
}

/// What the deep pass did, for the report.
#[derive(Debug, Clone, Default, Serialize)]
pub(crate) struct Summary {
    pub chapters: usize,
    pub cached: usize,
    pub read: usize,
    pub deferred: usize,
    /// Distinct terms proposed across the chapters.
    pub proposed: usize,
    /// Term mentions added to paragraphs (a term already found by the noun
    /// pass is not added twice).
    pub added: usize,
    pub stopped: Option<String>,
}

/// Add each chapter's proposed terms to the paragraphs they occur in; a quiet
/// paragraph that gains one becomes a candidate. Allowlisted terms are counted
/// as allowed, like every other term. Returns the mentions added.
pub(crate) fn apply(plan: &mut Plan, terms: &BTreeMap<Uuid, Vec<String>>) -> usize {
    let mut added = 0;
    let mut allowed = 0;
    let seen = std::mem::take(&mut plan.allowed_seen);
    let mut add = |c: &mut Candidate, allow: &super::anachronism::AllowList| {
        let Some(list) = c.chapter.and_then(|ch| terms.get(&ch)) else { return };
        let hay = c.text.to_lowercase();
        for t in list {
            let key = t.to_lowercase();
            if c.terms.iter().any(|x| x.key == key) || !contains_word(&hay, &key) {
                continue;
            }
            if allow.allows(&key) {
                // The noun pass may already have counted this very mention.
                if !seen.contains(&(c.paragraph, key.clone())) {
                    allowed += 1;
                }
                continue;
            }
            c.terms.push(Term { text: t.clone(), key, source: TermSource::Deep, year: None });
            added += 1;
        }
    };
    let allow = plan.allow.clone();
    for c in plan.candidates.iter_mut() {
        add(c, &allow);
    }
    let mut still_quiet = Vec::new();
    for mut c in std::mem::take(&mut plan.quiet_paras) {
        add(&mut c, &allow);
        if c.terms.is_empty() {
            still_quiet.push(c);
        } else {
            plan.candidates.push(c);
        }
    }
    plan.quiet = still_quiet.len();
    plan.quiet_paras = still_quiet;
    plan.allowed += allowed;
    plan.allowed_seen = seen;
    added
}

// ───────────────────────── the run ─────────────────────────

/// A `--deep` pass in progress: the TUI drives it one call at a time, the CLI
/// in a loop.
pub(crate) struct Run {
    pub jobs: Vec<Job>,
    queue: VecDeque<usize>,
    cache: DeepCache,
    terms: BTreeMap<Uuid, Vec<String>>,
    /// The job handed out by `next` and not yet recorded (a call in flight).
    current: Option<usize>,
    pub summary: Summary,
}

impl Run {
    pub(crate) fn new(layout: &ProjectLayout, plan: &Plan, max: usize) -> Run {
        let jobs = jobs(plan);
        let cache = DeepCache::load(layout);
        let mut terms = BTreeMap::new();
        let mut queue = VecDeque::new();
        let mut summary = Summary { chapters: jobs.len(), ..Summary::default() };
        for (i, j) in jobs.iter().enumerate() {
            match cache.get(j.chapter, &j.fingerprint) {
                Some(t) => {
                    terms.insert(j.chapter, t.clone());
                    summary.cached += 1;
                }
                None if queue.len() < max => queue.push_back(i),
                None => summary.deferred += 1,
            }
        }
        Run { jobs, queue, cache, terms, current: None, summary }
    }

    /// Provider calls still to make.
    pub(crate) fn calls(&self) -> usize {
        self.queue.len()
    }

    pub(crate) fn next(&mut self) -> Option<usize> {
        self.current = self.queue.pop_front();
        self.current
    }

    /// File one reply: parse it, cache it (saved at once, so a stopped run
    /// keeps what it paid for), and keep its terms.
    pub(crate) fn record(&mut self, layout: &ProjectLayout, idx: usize, reply: &str) -> usize {
        let j = &self.jobs[idx];
        let got = parse_terms(reply, &j.text);
        self.cache.chapters.insert(
            j.chapter.to_string(),
            DeepEntry { path: j.path.clone(), fingerprint: j.fingerprint.clone(), terms: got.clone(), at: chrono::Utc::now().to_rfc3339() },
        );
        if let Err(e) = self.cache.save(layout) {
            tracing::warn!("anachronism deep cache not saved: {e}");
        }
        let n = got.len();
        self.terms.insert(j.chapter, got);
        self.summary.read += 1;
        self.current = None;
        n
    }

    /// End early: the remaining calls are deferred to the next run.
    pub(crate) fn stop(&mut self, why: String) {
        // The chapter whose call failed is deferred too (`next` popped it).
        self.summary.deferred += self.queue.len() + usize::from(self.current.take().is_some());
        self.queue.clear();
        self.summary.stopped = Some(why);
    }

    /// Fold the terms into the plan and attach the summary.
    pub(crate) fn finish(mut self, plan: &mut Plan) {
        let distinct: BTreeSet<String> = self.terms.values().flatten().map(|t| t.to_lowercase()).collect();
        self.summary.proposed = distinct.len();
        self.summary.added = apply(plan, &self.terms);
        plan.deep = Some(self.summary);
    }

    pub(crate) fn render_plan(&self) -> String {
        let mut s = format!(
            "--deep: {} chapter(s) — {} from the cache, {} provider call(s){}\n",
            self.jobs.len(),
            self.summary.cached,
            self.queue.len(),
            if self.summary.deferred > 0 { format!(", {} deferred (--max)", self.summary.deferred) } else { String::new() }
        );
        let calling: BTreeSet<usize> = self.queue.iter().copied().collect();
        for (i, j) in self.jobs.iter().enumerate() {
            let mark = if self.terms.contains_key(&j.chapter) {
                "cached"
            } else if calling.contains(&i) {
                "call"
            } else {
                "deferred"
            };
            s.push_str(&format!(
                "  [{mark}] {} — {} paragraph(s), set {}, {} chars{}\n",
                if j.path.is_empty() { "(no chapter)" } else { &j.path },
                j.paragraphs,
                years(&j.span),
                j.text.chars().count(),
                if j.truncated { " (cut)" } else { "" }
            ));
        }
        s
    }
}

/// The report's `--deep` line.
pub(crate) fn render_summary(s: &Summary) -> String {
    let mut parts = vec![format!("{} chapter(s) read", s.read)];
    if s.cached > 0 {
        parts.push(format!("{} from the cache", s.cached));
    }
    parts.push(format!("{} term(s) proposed, {} mention(s) added", s.proposed, s.added));
    if s.deferred > 0 {
        parts.push(format!("{} chapter(s) deferred — run again", s.deferred));
    }
    let mut line = format!("--deep: {}\n", parts.join(" · "));
    if let Some(why) = &s.stopped {
        line.push_str(&format!("--deep stopped: {why}\n"));
    }
    line
}

/// `/anachronism [scope] [--deep] [--max N] [--dry-run]` → (scope, deep, max, dry run).
pub(crate) fn parse_args(arg: &str) -> Result<(String, bool, Option<usize>, bool), String> {
    let mut scope: Vec<&str> = Vec::new();
    let (mut deep, mut max, mut dry) = (false, None, false);
    let mut it = arg.split_whitespace().peekable();
    while let Some(w) = it.next() {
        match w {
            "--deep" => deep = true,
            "--dry-run" | "--dry" => dry = true,
            "--max" => max = Some(super::claims::parse_max(it.next())?),
            w if w.starts_with("--max=") => max = Some(super::claims::parse_max(Some(&w["--max=".len()..]))?),
            w if w.starts_with("--") => return Err(format!("unknown flag `{w}`")),
            w => scope.push(w),
        }
    }
    if max.is_some() && !deep {
        return Err("--max applies to --deep (the provider calls)".to_string());
    }
    let scope = if scope.is_empty() { "all".to_string() } else { scope.join(" ") };
    Ok((scope, deep, max, dry))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cand(ch: Uuid, path: &str, year: i64, text: &str, terms: Vec<Term>) -> Candidate {
        static SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        Candidate {
            seq: SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            paragraph: Uuid::new_v4(),
            path: path.into(),
            span: Span { start: year, end: year, fuzz: 0, inherited: false },
            terms,
            chapter: Some(ch),
            chapter_path: "harbor/arrival".into(),
            text: text.into(),
        }
    }

    #[test]
    fn parser_keeps_verbatim_terms_only() {
        let text = "She buttoned her mackintosh, checked the wristwatch, and gave him the cold shoulder over a cup of Earl Grey.";
        let reply = "Here are the terms:\n\
                     1. mackintosh — waterproof coat, 1824\n\
                     - **wristwatch**\n\
                     * \"cold shoulder\"\n\
                     • Earl Grey (tea)\n\
                     - zeppelin\n\
                     2) Wristwatch\n\
                     a cup of earl grey tea with lemon and sugar please\n\
                     NONE";
        assert_eq!(parse_terms(reply, text), vec!["mackintosh", "wristwatch", "cold shoulder", "Earl Grey"]);
        assert!(parse_terms("NONE", text).is_empty());
        assert!(parse_terms("", text).is_empty());
    }

    #[test]
    fn fingerprint_is_stable_and_sensitive() {
        assert_eq!(fingerprint("abc"), fingerprint("abc"));
        assert_ne!(fingerprint("abc"), fingerprint("abd"));
        assert_eq!(fingerprint("").len(), 16);
    }

    #[test]
    fn jobs_group_by_chapter_and_cache_by_fingerprint() {
        let tmp = tempfile::tempdir().unwrap();
        let layout = ProjectLayout::new(tmp.path());
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        let mut plan = Plan::default();
        plan.candidates.push(cand(a, "harbor/arrival/quay", 1851, "The telephone rang.", vec![]));
        plan.quiet_paras.push(cand(a, "harbor/arrival/coat", 1852, "He wore a mackintosh.", vec![]));
        plan.quiet_paras.push(cand(b, "harbor/night/fog", 1860, "A crinoline rustled.", vec![]));
        plan.quiet = 2;
        let js = jobs(&plan);
        assert_eq!(js.len(), 2);
        assert_eq!((js[0].chapter, js[0].paragraphs, js[0].span.start, js[0].span.end), (a, 2, 1851, 1852));
        assert!(js[0].text.contains("telephone") && js[0].text.contains("mackintosh"));

        // max 1: one call, one deferred.
        let mut run = Run::new(&layout, &plan, 1);
        assert_eq!((run.calls(), run.summary.deferred), (1, 1));
        assert!(run.render_plan().contains("1 deferred (--max)"), "{}", run.render_plan());
        let i = run.next().unwrap();
        assert_eq!(run.record(&layout, i, "- mackintosh\n- zeppelin"), 1);
        run.finish(&mut plan);
        let s = plan.deep.clone().unwrap();
        assert_eq!((s.read, s.proposed, s.added, s.deferred), (1, 1, 1, 1));
        // The quiet paragraph gained a deep term and became a candidate.
        assert_eq!(plan.candidates.len(), 2);
        assert_eq!(plan.quiet, 1);
        let coat = plan.candidates.iter().find(|c| c.path.ends_with("/coat")).unwrap();
        assert_eq!((coat.terms[0].key.as_str(), coat.terms[0].source), ("mackintosh", TermSource::Deep));

        // Re-run with a fresh plan: chapter A is cached, B is the one call.
        let mut plan2 = Plan::default();
        plan2.candidates.push(cand(a, "harbor/arrival/quay", 1851, "The telephone rang.", vec![]));
        plan2.quiet_paras.push(cand(a, "harbor/arrival/coat", 1852, "He wore a mackintosh.", vec![]));
        plan2.quiet_paras.push(cand(b, "harbor/night/fog", 1860, "A crinoline rustled.", vec![]));
        let run = Run::new(&layout, &plan2, 5);
        assert_eq!((run.summary.cached, run.calls(), run.summary.deferred), (1, 1, 0));
        // An edit to chapter A changes its fingerprint: asked again.
        plan2.candidates[0].text = "The telegraph clicked.".into();
        let run = Run::new(&layout, &plan2, 5);
        assert_eq!((run.summary.cached, run.calls()), (0, 2));
    }

    #[test]
    fn apply_honours_the_allowlist_and_existing_terms() {
        let ch = Uuid::new_v4();
        let mut plan = Plan::default();
        plan.allow.allow = vec!["wristwatch".into()];
        plan.candidates.push(cand(
            ch,
            "b/c/p",
            1851,
            "The telephone and the wristwatch and the mackintosh.",
            vec![Term { text: "telephone".into(), key: "telephone".into(), source: TermSource::Curated, year: Some(1876) }],
        ));
        let mut terms = BTreeMap::new();
        terms.insert(ch, vec!["Telephone".to_string(), "wristwatch".to_string(), "mackintosh".to_string()]);
        assert_eq!(apply(&mut plan, &terms), 1);
        assert_eq!(plan.allowed, 1);
        let keys: Vec<&str> = plan.candidates[0].terms.iter().map(|t| t.key.as_str()).collect();
        assert_eq!(keys, vec!["telephone", "mackintosh"]);
    }

    #[test]
    fn prompt_names_the_years_and_the_rules() {
        let job = Job {
            chapter: Uuid::new_v4(),
            path: "b/c".into(),
            span: Span { start: 1840, end: 1851, fuzz: 0, inherited: false },
            paragraphs: 1,
            text: "A crinoline rustled.".into(),
            truncated: false,
            fingerprint: fingerprint("A crinoline rustled."),
        };
        let (system, user) = prompts(&job, "English");
        assert!(system.contains("English novel"));
        assert!(user.contains("set in 1840–1851") && user.contains("before 1840") && user.contains("A crinoline rustled."));
    }

    #[test]
    fn args_split_scope_and_flags() {
        assert_eq!(parse_args(""), Ok(("all".into(), false, None, false)));
        assert_eq!(parse_args("harbor --deep --max 3"), Ok(("harbor".into(), true, Some(3), false)));
        assert_eq!(parse_args("--deep --dry-run Harbor Lights/arrival"), Ok(("Harbor Lights/arrival".into(), true, None, true)));
        assert_eq!(parse_args("--max=2 --deep"), Ok(("all".into(), true, Some(2), false)));
        for bad in ["--deep --max 0", "--deep --max x", "--max 3", "harbor --deeep"] {
            assert!(parse_args(bad).is_err(), "{bad}");
        }
    }
}
