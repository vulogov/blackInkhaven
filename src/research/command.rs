//! RESRCH-1 (R-P9) — the `/command` namespace (RFC §9). A pure parser over the
//! query-prompt text; the dispatcher in `app.rs` routes the parsed `Command`.
//! Unknown commands surface a status-bar error and do nothing.

/// A parsed `/command`. Arguments are pre-split; the app interprets them.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Command {
    /// `/fact "prompt" [→ path]` — extract last response → Facts (R-P10).
    Fact { prompt: Option<String>, path: Option<String> },
    /// `/note "prompt" [→ path]` — extract → Notes (R-P11).
    Note { prompt: Option<String>, path: Option<String> },
    /// `/goto facts/path/slug` — navigate the Facts tree (R-P12).
    Goto(String),
    /// `/diff` — semantic similarity check (R-P13).
    Diff,
    /// `/verify` — LLM confidence probe on the last response (R-P14).
    Verify,
    /// `/factcheck` — audit the whole Facts corpus for truth + mutual
    /// consistency (multi-call).
    FactCheck,
    /// `/contradict` — SCHOLAR P1: structured, source-attributed contradiction
    /// scan of the Facts corpus (cross-source vs within-source; multi-call).
    Contradict,
    /// `/converge` — SCHOLAR: the confirmation counterpart — where independent
    /// sources triangulate the same claim (multi-call).
    Converge,
    /// `/relate <claim>` — SCHOLAR P2: relate a claim to the corpus (facts +
    /// sources), grading each as contradiction or confirmation.
    Relate(String),
    /// `/socrates [topic]` — SCHOLAR: Inner Socrates' Dialectician over the Facts
    /// corpus — the questions the collected facts must answer to stand.
    Socrates(String),
    /// `/report` — SCHOLAR P3: render the persisted, topic-clustered report of the
    /// accumulated contradiction / convergence / relation findings.
    Report,
    /// `/undisputed` — common-sense check of the authorial (undisputed) facts
    /// (RESRCH-UNDISPUTED; read-only, never rewrites).
    Undisputed,
    /// `/review` — the R6-P5 triage queue for untrusted, agentic-emitted facts:
    /// step through them, keep / delete / mark undisputed, contradictions flagged.
    Review,
    /// `/synthesize <topic>` — grounded, cited synthesis over the Facts corpus
    /// (RESRCH-5 / R5-A).
    Synthesize(String),
    /// `/outline <topic>` — a structured, fact-citing outline (R5-B).
    Outline(String),
    /// `/gaps <topic>` — open questions the corpus doesn't answer (R5-C).
    Gaps(String),
    /// `/bibliography` — emit the Sources Research chapter as BibTeX (R5-D).
    Bibliography,
    /// `/upgrade [facts/path]` — try to re-ground a `model`-origin fact on a
    /// structured source and raise its provenance tier (R5-E; non-destructive).
    Upgrade(Option<String>),
    /// `/upgrade all [facts/path] [--max N] [--dry-run]` — the same re-grounding
    /// over every `model` fact under the target (3.24 RESRCH-ANSWER, ANSWER-E).
    UpgradeAll { path: Option<String>, max: Option<usize>, dry_run: bool },
    /// A command whose arguments did not parse: the usage line to show. Never
    /// falls through to the provider as a question.
    Usage(String),
    /// `/stale [days]` — list `model`/`web` facts older than N days (R5-F).
    Stale(Option<String>),
    /// `/drift [book|book/chapter|all]` — re-judge the flagged citations in
    /// scope with the Confront prompt (3.24 RESRCH-ANSWER, ANSWER-C).
    Drift(Option<String>),
    /// 3.24 ANSWER-D — `/anachronism [book|book/chapter|all]`.
    Anachronism(Option<String>),
    /// `/used [facts/path]` — the manuscript paragraphs that cite a fact
    /// (3.23 RESRCH-LOOP); bare → the selected fact.
    Used(Option<String>),
    /// `/unsupported [book|book/chapter|all]` — manuscript paragraphs that make
    /// a checkable claim and cite no fact (3.23 RESRCH-LOOP, deterministic).
    Unsupported(Option<String>),
    /// `/questions [book|book/chapter|all]` — write a `--batch` questions file
    /// from the manuscript's claims (3.23 RESRCH-LOOP C).
    Questions(Option<String>),
    /// `/event [facts/path] [--book name] [--track name] [--start date]` — a
    /// dated fact becomes a Timeline event with an evidence edge (3.23 RESRCH-LOOP E).
    Event(String),
    /// `/about <name>` — every fact that mentions a glossary term, character or
    /// place, with provenance and the paragraphs that rest on it (3.23 RESRCH-LOOP F).
    About(String),
    /// `/deadsources` — check each `web` URL / `document` file source and report
    /// the ones that no longer resolve (R5-F, dead-source detection).
    DeadSources,
    /// `/sources` — list each fact's recorded provenance (RESRCH-2.1).
    Sources,
    /// 3.27 RS-L — `/sources health [--refresh]`: retraction check on OpenAlex.
    SourcesHealth { refresh: bool },
    /// `/import [path]` — ingest a document as a research source, or list the
    /// imported sources when bare (RESRCH-2 / R2-B).
    Import(Option<String>),
    /// `/forget <name>` — remove an imported research source.
    Forget(String),
    /// `/web [--ingest|--chat] <query>` — web search & fetch (RESRCH-2 / R2-C).
    /// `ingest` overrides the configured default pipeline (`None` = use default).
    Web { ingest: Option<bool>, query: String },
    /// `/calc <expr>` — evaluate a deterministic Bund expression (R3-C).
    Calc(String),
    /// `/world [layer]` — surface the project's World simulation facts (R3-C).
    World(String),
    /// `/wikidata <query>` — fetch a Wikidata entity's structured claims (R3-A).
    Wikidata(String),
    /// `/geonames <query>` — look up a real-world place in the GeoNames
    /// gazetteer (RESRCH-6-lite; structured tier).
    Geonames(String),
    /// `/gutenberg <query>` — ingest a public-domain Project Gutenberg book as a
    /// research source (RESRCH-GUTENBERG).
    Gutenberg(String),
    /// `/archive <query>` — ingest a public-domain Internet Archive text as a
    /// research source (RESRCH-ARCHIVE).
    Archive(String),
    /// `/wikisource <query>` — ingest a public-domain Wikisource page (in the
    /// book's language) as a research source (RESRCH-WIKISOURCE).
    Wikisource(String),
    /// `/bible <book> <chapter>` — ingest a public-domain Bible passage
    /// (verse-structured) as a research source (RESRCH-SCRIPTURE).
    Bible(String),
    /// `/quran <surah>` — ingest a public-domain Qur'an surah (verse-structured)
    /// as a research source (RESRCH-SCRIPTURE).
    Quran(String),
    /// `/bookofmormon <book> <chapter>` — ingest a public-domain Book of Mormon
    /// passage (verse-structured) as a research source (RESRCH-SCRIPTURE).
    BookOfMormon(String),
    /// `/openalex <query>` — fetch the top OpenAlex paper (R3-B).
    OpenAlex(String),
    /// `/arxiv <query>` — fetch the top arXiv paper (R3-B).
    Arxiv(String),
    /// 3.25 READ-A — `/fulltext [doi | W-id | arXiv id | title]`: fetch a
    /// paper's open-access text and ingest it. Bare → the last paper shown.
    FullText(String),
    /// 3.25 READ-C — `/claims [source] [--section S] [--max N] [--dry-run]`.
    Claims(String),
    /// `/triangulate [claim]` — cross-check a claim across the structured sources
    /// (Wikidata + OpenAlex + arXiv) and report agreement (R3-E). Bare → the last
    /// response.
    Triangulate(String),
    /// `/whatswrong [facts/path]` — AI explanation of a fact flagged by
    /// `/factcheck` (RE-P5); bare → the selected/cursor fact.
    WhatsWrong(Option<String>),
    /// `/promote [notes/path] [→ facts/path]` — turn a Note into a verified Fact.
    Promote { note: Option<String>, path: Option<String> },
    /// `/chain q1 → q2 → q3` — sequential research pipeline (R-P15).
    Chain(Vec<String>),
    /// `/rag [facts+full|facts|full]` — switch RAG mode.
    Rag(Option<String>),
    /// `/clear` — clear the chat window.
    Clear,
    /// `/save [name]` — save / rename the current thread.
    Save(Option<String>),
    /// An unrecognised `/word`.
    Unknown(String),
}

/// RESRCH-UX (UX-P1) — one command's name, one-line summary, and usage. The
/// single source for the command palette, the live hints bar, and `Ctrl+B h`.
pub(super) struct CommandSpec {
    pub name: &'static str,
    pub summary: &'static str,
    pub usage: &'static str,
}

/// Every `/command`, for completion + hints. Order = display order.
pub(super) const SPECS: &[CommandSpec] = &[
    CommandSpec { name: "fact", summary: "extract last response → Facts (confirm)", usage: "/fact \"…\" [→ path]" },
    CommandSpec { name: "note", summary: "extract → Notes (speculative)", usage: "/note \"…\" [→ path]" },
    CommandSpec { name: "goto", summary: "jump the tree to a node", usage: "/goto facts/path" },
    CommandSpec { name: "diff", summary: "similar facts already in the corpus", usage: "/diff" },
    CommandSpec { name: "verify", summary: "confidence-probe the last response", usage: "/verify" },
    CommandSpec { name: "factcheck", summary: "audit the corpus (truth + consistency)", usage: "/factcheck" },
    CommandSpec { name: "undisputed", summary: "common-sense check of authorial facts", usage: "/undisputed" },
    CommandSpec { name: "review", summary: "triage untrusted agentic-emitted facts", usage: "/review" },
    CommandSpec { name: "synthesize", summary: "grounded, cited synthesis from your facts", usage: "/synthesize <topic>" },
    CommandSpec { name: "outline", summary: "a structured, fact-citing outline", usage: "/outline <topic>" },
    CommandSpec { name: "gaps", summary: "open questions the corpus doesn't answer", usage: "/gaps <topic>" },
    CommandSpec { name: "bibliography", summary: "Sources Research chapter → BibTeX", usage: "/bibliography" },
    CommandSpec { name: "upgrade", summary: "re-ground a model fact on a structured source", usage: "/upgrade [facts/path] | all [facts/path] [--max N] [--dry-run]" },
    CommandSpec { name: "stale", summary: "list aging model/web facts", usage: "/stale [days]" },
    CommandSpec { name: "drift", summary: "re-judge citations whose paragraph changed", usage: "/drift [book|book/chapter|all]" },
    CommandSpec { name: "anachronism", summary: "terms younger than their Timeline-dated scene", usage: "/anachronism [book|book/chapter|all] [--deep] [--max N] [--dry-run] [--language]" },
    CommandSpec { name: "used", summary: "which paragraphs rest on a fact", usage: "/used [facts/path]" },
    CommandSpec { name: "unsupported", summary: "claims in the manuscript that cite no fact", usage: "/unsupported [book|book/chapter|all]" },
    CommandSpec { name: "questions", summary: "write a --batch questions file from the manuscript", usage: "/questions [book|book/chapter|all]" },
    CommandSpec { name: "event", summary: "a dated fact becomes a Timeline event", usage: "/event [facts/path] [--book name] [--track name] [--start date]" },
    CommandSpec { name: "about", summary: "every fact about a character, place or term", usage: "/about <name>" },
    CommandSpec { name: "deadsources", summary: "check web/document sources for link rot", usage: "/deadsources" },
    CommandSpec { name: "whatswrong", summary: "explain a flagged fact (AI)", usage: "/whatswrong [facts/path]" },
    CommandSpec { name: "sources", summary: "list each fact's provenance · health: retracted sources (OpenAlex)", usage: "/sources [health [--refresh]]" },
    CommandSpec { name: "import", summary: "ingest a file / folder / .bib / .json / zotero", usage: "/import [path | zotero [path] [--collection NAME] [--dry-run]]" },
    CommandSpec { name: "forget", summary: "remove an imported source", usage: "/forget <name>" },
    CommandSpec { name: "web", summary: "web search & fetch", usage: "/web [--ingest|--chat] <query>" },
    CommandSpec { name: "wikidata", summary: "structured triples (Q-ID)", usage: "/wikidata <query>" },
    CommandSpec { name: "geonames", summary: "real-world places (GeoNames)", usage: "/geonames <query>" },
    CommandSpec { name: "gutenberg", summary: "ingest a public-domain book (Project Gutenberg)", usage: "/gutenberg <query>" },
    CommandSpec { name: "archive", summary: "ingest a public-domain text (Internet Archive)", usage: "/archive <query>" },
    CommandSpec { name: "wikisource", summary: "ingest a public-domain page (Wikisource, book language)", usage: "/wikisource <query>" },
    CommandSpec { name: "bible", summary: "ingest a public-domain Bible passage (by project language)", usage: "/bible <book> <chapter>" },
    CommandSpec { name: "quran", summary: "ingest a public-domain Qur'an surah (by project language)", usage: "/quran <surah>" },
    CommandSpec { name: "bookofmormon", summary: "ingest a public-domain Book of Mormon passage", usage: "/bookofmormon <book> <chapter>" },
    CommandSpec { name: "contradict", summary: "source-attributed contradiction scan of the Facts", usage: "/contradict" },
    CommandSpec { name: "converge", summary: "where independent sources triangulate the same claim", usage: "/converge" },
    CommandSpec { name: "relate", summary: "relate a claim to the corpus (contradiction + confirmation)", usage: "/relate <claim>" },
    CommandSpec { name: "socrates", summary: "Socratic questions the Facts must answer (the Dialectician)", usage: "/socrates [topic]" },
    CommandSpec { name: "report", summary: "the persisted, topic-clustered SCHOLAR report", usage: "/report" },
    CommandSpec { name: "openalex", summary: "scholarly paper (DOI)", usage: "/openalex <query>" },
    CommandSpec { name: "arxiv", summary: "arXiv preprint", usage: "/arxiv <query>" },
    CommandSpec { name: "claims", summary: "read a paper into candidate facts, one call per section", usage: "/claims [source|doi] [--section S] [--max N] [--dry-run]" },
    CommandSpec { name: "fulltext", summary: "read a paper's open-access text into the corpus", usage: "/fulltext [doi|W-id|arXiv id|title]" },
    CommandSpec { name: "triangulate", summary: "cross-check a claim across sources", usage: "/triangulate [claim]" },
    CommandSpec { name: "calc", summary: "deterministic calc / units / world.get", usage: "/calc <expr>" },
    CommandSpec { name: "world", summary: "your World simulation facts", usage: "/world [layer]" },
    CommandSpec { name: "promote", summary: "turn a Note into a verified Fact", usage: "/promote [note] [→ path]" },
    CommandSpec { name: "chain", summary: "sequential research pipeline", usage: "/chain a → b → c" },
    CommandSpec { name: "rag", summary: "switch RAG mode", usage: "/rag [facts+full|facts|full]" },
    CommandSpec { name: "clear", summary: "clear the chat window", usage: "/clear" },
    CommandSpec { name: "save", summary: "save / rename the thread", usage: "/save [name]" },
];

/// The usage/summary hint for a fully-typed command word, or a list of matches
/// while it's still being typed. `None` when the input isn't a `/command`.
pub(super) fn hint_for(input: &str) -> Option<String> {
    let body = input.trim_start().strip_prefix('/')?;
    let (word, rest) = match body.split_once(char::is_whitespace) {
        Some((w, r)) => (w, Some(r)),
        None => (body, None),
    };
    let word_lc = word.to_ascii_lowercase();
    // A completed command (there's a space after it) → show its usage + summary.
    if rest.is_some() {
        if let Some(s) = SPECS.iter().find(|s| s.name == word_lc) {
            return Some(format!("{}  — {}", s.usage, s.summary));
        }
        return None;
    }
    // Still typing the command word → show matches.
    let matches: Vec<&str> = SPECS.iter().map(|s| s.name).filter(|n| n.starts_with(&word_lc)).collect();
    match matches.len() {
        0 => Some(format!("/{word_lc} — unknown command (Ctrl+B h for the list)")),
        1 => SPECS.iter().find(|s| s.name == matches[0]).map(|s| format!("{}  — {}", s.usage, s.summary)),
        _ => Some(format!("{} commands: {}", matches.len(), matches.join(" · "))),
    }
}

/// Split a command argument into its first quoted string and an optional
/// `→ path` (the arrow may be the unicode `→` or the ASCII `->`). An arrow
/// *inside* the quotes is prompt text (`/fact "convert C->F"`), never a path.
fn split_prompt_and_path(rest: &str) -> (Option<String>, Option<String>) {
    let prompt = first_quoted(rest);
    let path = arrow_tail(rest);
    (prompt, path)
}

/// The first `"…"` substring, unquoted.
fn first_quoted(s: &str) -> Option<String> {
    let start = s.find('"')?;
    let after = &s[start + 1..];
    let end = after.find('"')?;
    let inner = after[..end].trim();
    if inner.is_empty() { None } else { Some(inner.to_string()) }
}

/// The byte offset and width of the first `→` / `->` that is *outside* any
/// `"…"` quoted span — so an arrow inside the quoted prompt is never taken as
/// the separator. `None` when there is no such arrow (an unclosed quote swallows
/// the rest of the line).
fn arrow_outside_quotes(s: &str) -> Option<(usize, usize)> {
    let mut in_quote = false;
    for (i, c) in s.char_indices() {
        match c {
            '"' => in_quote = !in_quote,
            '→' if !in_quote => return Some((i, '→'.len_utf8())),
            '-' if !in_quote && s[i + 1..].starts_with('>') => return Some((i, 2)),
            _ => {}
        }
    }
    None
}

/// The text after the first unquoted `→` / `->`, trimmed (the insertion path).
fn arrow_tail(s: &str) -> Option<String> {
    let (i, w) = arrow_outside_quotes(s)?;
    let tail = s[i + w..].trim();
    if tail.is_empty() { None } else { Some(tail.to_string()) }
}

/// Parse `/command …`. Returns `None` for non-command input (no leading `/`).
const UPGRADE_ALL_USAGE: &str = "usage: /upgrade all [facts/path] [--max N] [--dry-run]";

/// `/upgrade all [facts/path] [--max N] [--dry-run]`: the first word is `all`;
/// the rest is flags and at most one path. A bad `--max`, an unknown flag or a
/// second path is a `Usage` command (shown, never sent to the provider).
fn parse_upgrade_all(rest: &str) -> Command {
    let usage = || Command::Usage(UPGRADE_ALL_USAGE.to_string());
    let mut words = rest.split_whitespace();
    let _all = words.next();
    let mut path = None;
    let mut max = None;
    let mut dry_run = false;
    while let Some(w) = words.next() {
        let n = match w {
            "--dry-run" | "--dry" => {
                dry_run = true;
                continue;
            }
            "--max" => words.next().and_then(|v| v.parse::<usize>().ok()),
            _ if w.starts_with("--max=") => w["--max=".len()..].parse::<usize>().ok(),
            _ if w.starts_with("--") => return usage(),
            _ => {
                if path.is_some() {
                    return usage();
                }
                path = Some(w.to_string());
                continue;
            }
        };
        match n {
            Some(n) if n > 0 => max = Some(n),
            _ => return usage(),
        }
    }
    Command::UpgradeAll { path, max, dry_run }
}

pub(super) fn parse(input: &str) -> Option<Command> {
    let input = input.trim();
    let body = input.strip_prefix('/')?;
    let (name, rest) = match body.split_once(char::is_whitespace) {
        Some((n, r)) => (n, r.trim()),
        None => (body, ""),
    };
    let cmd = match name.to_ascii_lowercase().as_str() {
        "fact" => {
            let (prompt, path) = split_prompt_and_path(rest);
            // Allow a bare unquoted prompt (`/fact extract the figure`) too.
            let prompt = prompt.or_else(|| {
                let head = arrow_head(rest);
                if head.is_empty() { None } else { Some(head) }
            });
            Command::Fact { prompt, path }
        }
        "note" => {
            let (prompt, path) = split_prompt_and_path(rest);
            let prompt = prompt.or_else(|| {
                let head = arrow_head(rest);
                if head.is_empty() { None } else { Some(head) }
            });
            Command::Note { prompt, path }
        }
        "goto" => Command::Goto(rest.to_string()),
        "diff" => Command::Diff,
        "verify" => Command::Verify,
        "factcheck" => Command::FactCheck,
        "undisputed" => Command::Undisputed,
        "review" => Command::Review,
        "synthesize" => Command::Synthesize(rest.to_string()),
        "outline" => Command::Outline(rest.to_string()),
        "gaps" => Command::Gaps(rest.to_string()),
        "bibliography" | "bib" => Command::Bibliography,
        "upgrade" => match rest.split_whitespace().next() {
            Some(first) if first.eq_ignore_ascii_case("all") => parse_upgrade_all(rest),
            _ => Command::Upgrade(if rest.is_empty() { None } else { Some(rest.to_string()) }),
        },
        "stale" => Command::Stale(if rest.is_empty() { None } else { Some(rest.to_string()) }),
        "drift" => Command::Drift(if rest.is_empty() { None } else { Some(rest.to_string()) }),
        "anachronism" | "anachron" => Command::Anachronism(if rest.is_empty() { None } else { Some(rest.to_string()) }),
        "used" => Command::Used(if rest.is_empty() { None } else { Some(rest.to_string()) }),
        "unsupported" => Command::Unsupported(if rest.is_empty() { None } else { Some(rest.to_string()) }),
        "questions" => Command::Questions(if rest.is_empty() { None } else { Some(rest.to_string()) }),
        "event" => Command::Event(rest.to_string()),
        "about" => Command::About(rest.to_string()),
        "deadsources" | "deadlinks" => Command::DeadSources,
        "sources" => match rest.split_whitespace().next() {
            Some(w) if w.eq_ignore_ascii_case("health") => {
                Command::SourcesHealth { refresh: rest.split_whitespace().any(|w| w == "--refresh") }
            }
            _ => Command::Sources,
        },
        "import" => Command::Import(if rest.is_empty() { None } else { Some(rest.to_string()) }),
        "forget" => Command::Forget(rest.to_string()),
        "web" => {
            // Optional leading --ingest / --chat flag.
            let (ingest, q) = if let Some(r) = rest.strip_prefix("--ingest") {
                (Some(true), r.trim())
            } else if let Some(r) = rest.strip_prefix("--chat") {
                (Some(false), r.trim())
            } else {
                (None, rest)
            };
            Command::Web { ingest, query: q.to_string() }
        }
        "calc" => Command::Calc(rest.to_string()),
        "world" => Command::World(rest.to_string()),
        "wikidata" => Command::Wikidata(rest.to_string()),
        "geonames" | "geo" => Command::Geonames(rest.to_string()),
        "gutenberg" | "pg" => Command::Gutenberg(rest.to_string()),
        "archive" | "ia" => Command::Archive(rest.to_string()),
        "wikisource" | "ws" => Command::Wikisource(rest.to_string()),
        "bible" => Command::Bible(rest.to_string()),
        "quran" | "koran" => Command::Quran(rest.to_string()),
        "bookofmormon" | "bom" => Command::BookOfMormon(rest.to_string()),
        "contradict" => Command::Contradict,
        "converge" => Command::Converge,
        "relate" => Command::Relate(rest.to_string()),
        "socrates" => Command::Socrates(rest.to_string()),
        "report" => Command::Report,
        "openalex" => Command::OpenAlex(rest.to_string()),
        "arxiv" => Command::Arxiv(rest.to_string()),
        "fulltext" => Command::FullText(rest.to_string()),
        "claims" => Command::Claims(rest.to_string()),
        "triangulate" | "tri" => Command::Triangulate(rest.to_string()),
        "whatswrong" => Command::WhatsWrong(if rest.is_empty() { None } else { Some(rest.to_string()) }),
        "promote" => {
            // `/promote [notes/path] [→ facts/path]` — both optional.
            let note = arrow_head(rest);
            let path = arrow_tail(rest);
            Command::Promote {
                note: if note.is_empty() { None } else { Some(note) },
                path,
            }
        }
        "chain" => {
            let steps: Vec<String> = split_steps(rest);
            Command::Chain(steps)
        }
        "rag" => Command::Rag(if rest.is_empty() { None } else { Some(rest.to_string()) }),
        "clear" => Command::Clear,
        "save" => Command::Save(if rest.is_empty() { None } else { Some(rest.to_string()) }),
        other => Command::Unknown(other.to_string()),
    };
    Some(cmd)
}

/// The portion of `rest` before any unquoted `→` (for a bare unquoted `/fact`
/// prompt). Never splits inside a `"…"` span.
fn arrow_head(s: &str) -> String {
    let cut = arrow_outside_quotes(s).map(|(i, _)| i).unwrap_or(s.len());
    s[..cut].trim().to_string()
}

/// Split a `/chain` argument on `→` / `->`, trimming and dropping empties.
fn split_steps(s: &str) -> Vec<String> {
    s.split('→')
        .flat_map(|seg| seg.split("->"))
        .map(|seg| seg.trim().to_string())
        .filter(|seg| !seg.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn non_command_is_none() {
        assert!(parse("hello world").is_none());
        assert!(parse("  not a command").is_none());
    }

    #[test]
    fn fact_with_prompt_and_path() {
        let c = parse("/fact \"extract the capacity figure\" → Facts/Rome/Engineering").unwrap();
        assert_eq!(
            c,
            Command::Fact {
                prompt: Some("extract the capacity figure".into()),
                path: Some("Facts/Rome/Engineering".into()),
            }
        );
    }

    #[test]
    fn arrow_inside_quotes_is_prompt_text_not_a_path() {
        // `C->F` is part of the instruction — the old parser took `F"` as the path.
        assert_eq!(
            parse("/fact \"convert C->F\"").unwrap(),
            Command::Fact { prompt: Some("convert C->F".into()), path: None }
        );
        // A unicode arrow inside the quotes, and a real one after them.
        assert_eq!(
            parse("/fact \"map a → b\" → facts/x").unwrap(),
            Command::Fact { prompt: Some("map a → b".into()), path: Some("facts/x".into()) }
        );
        assert_eq!(
            parse("/note \"derive x -> y\" -> notes/ideas").unwrap(),
            Command::Note { prompt: Some("derive x -> y".into()), path: Some("notes/ideas".into()) }
        );
        // Bare (unquoted) prompt with an ASCII arrow still splits.
        assert_eq!(
            parse("/fact prompt -> path").unwrap(),
            Command::Fact { prompt: Some("prompt".into()), path: Some("path".into()) }
        );
        // The head helper itself never cuts inside quotes.
        assert_eq!(arrow_head("\"a -> b\" -> c"), "\"a -> b\"");
        assert_eq!(arrow_tail("\"a -> b\""), None);
    }

    #[test]
    fn fact_bare_prompt_no_path() {
        let c = parse("/fact extract the figure").unwrap();
        assert_eq!(c, Command::Fact { prompt: Some("extract the figure".into()), path: None });
    }

    #[test]
    fn fact_empty_argument() {
        assert_eq!(parse("/fact").unwrap(), Command::Fact { prompt: None, path: None });
    }

    #[test]
    fn goto_and_simple_commands() {
        assert_eq!(parse("/goto facts/rome/eng").unwrap(), Command::Goto("facts/rome/eng".into()));
        assert_eq!(parse("/diff").unwrap(), Command::Diff);
        assert_eq!(parse("/verify").unwrap(), Command::Verify);
        assert_eq!(parse("/factcheck").unwrap(), Command::FactCheck);
        assert_eq!(parse("/undisputed").unwrap(), Command::Undisputed);
        assert_eq!(parse("/synthesize roman roads").unwrap(), Command::Synthesize("roman roads".into()));
        assert_eq!(parse("/outline the siege").unwrap(), Command::Outline("the siege".into()));
        assert_eq!(parse("/gaps the siege").unwrap(), Command::Gaps("the siege".into()));
        assert_eq!(parse("/bibliography").unwrap(), Command::Bibliography);
        assert_eq!(parse("/bib").unwrap(), Command::Bibliography);
        assert_eq!(parse("/upgrade").unwrap(), Command::Upgrade(None));
        // 3.24 ANSWER-E — `all` switches to the bulk form.
        assert_eq!(parse("/upgrade all").unwrap(), Command::UpgradeAll { path: None, max: None, dry_run: false });
        assert_eq!(
            parse("/upgrade all facts/harbor --max 5 --dry-run").unwrap(),
            Command::UpgradeAll { path: Some("facts/harbor".into()), max: Some(5), dry_run: true }
        );
        assert_eq!(parse("/upgrade ALL --max=3").unwrap(), Command::UpgradeAll { path: None, max: Some(3), dry_run: false });
        // A malformed bulk form is a usage line, never a question for the provider.
        for bad in ["/upgrade all --max x", "/upgrade all --max", "/upgrade all --max 0", "/upgrade all --bogus", "/upgrade all a b"] {
            assert!(matches!(parse(bad).unwrap(), Command::Usage(u) if u.starts_with("usage: /upgrade all")), "{bad}");
        }
        assert_eq!(parse("/upgrade facts/harbor/allusion").unwrap(), Command::Upgrade(Some("facts/harbor/allusion".into())));
        assert_eq!(parse("/stale 30").unwrap(), Command::Stale(Some("30".into())));
        assert_eq!(parse("/drift").unwrap(), Command::Drift(None));
        assert_eq!(parse("/drift harbor/arrival").unwrap(), Command::Drift(Some("harbor/arrival".into())));
        assert_eq!(parse("/anachronism").unwrap(), Command::Anachronism(None));
        assert_eq!(parse("/anachronism harbor").unwrap(), Command::Anachronism(Some("harbor".into())));
        assert_eq!(parse("/anachronism harbor --deep --max 2").unwrap(), Command::Anachronism(Some("harbor --deep --max 2".into())));
        assert_eq!(parse("/sources").unwrap(), Command::Sources);
        assert_eq!(parse("/sources health").unwrap(), Command::SourcesHealth { refresh: false });
        assert_eq!(parse("/sources health --refresh").unwrap(), Command::SourcesHealth { refresh: true });
        assert_eq!(parse("/import /docs/rome.md").unwrap(), Command::Import(Some("/docs/rome.md".into())));
        assert_eq!(parse("/import").unwrap(), Command::Import(None));
        assert_eq!(parse("/forget rome").unwrap(), Command::Forget("rome".into()));
        assert_eq!(
            parse("/web roman aqueduct capacity").unwrap(),
            Command::Web { ingest: None, query: "roman aqueduct capacity".into() }
        );
        assert_eq!(
            parse("/web --ingest roman history").unwrap(),
            Command::Web { ingest: Some(true), query: "roman history".into() }
        );
        assert_eq!(
            parse("/web --chat q").unwrap(),
            Command::Web { ingest: Some(false), query: "q".into() }
        );
        assert_eq!(parse("/calc 100 mi2km").unwrap(), Command::Calc("100 mi2km".into()));
        assert_eq!(parse("/world Astronomy").unwrap(), Command::World("Astronomy".into()));
        assert_eq!(parse("/world").unwrap(), Command::World(String::new()));
        assert_eq!(parse("/wikidata Rome").unwrap(), Command::Wikidata("Rome".into()));
        assert_eq!(parse("/geonames Rome").unwrap(), Command::Geonames("Rome".into()));
        assert_eq!(parse("/geo Rome").unwrap(), Command::Geonames("Rome".into()));
        assert_eq!(parse("/gutenberg pride and prejudice").unwrap(), Command::Gutenberg("pride and prejudice".into()));
        assert_eq!(parse("/pg dickens").unwrap(), Command::Gutenberg("dickens".into()));
        assert_eq!(parse("/archive bhagavad gita").unwrap(), Command::Archive("bhagavad gita".into()));
        assert_eq!(parse("/ia charaka samhita").unwrap(), Command::Archive("charaka samhita".into()));
        assert_eq!(parse("/wikisource meditations").unwrap(), Command::Wikisource("meditations".into()));
        assert_eq!(parse("/ws война и мир").unwrap(), Command::Wikisource("война и мир".into()));
        assert_eq!(parse("/openalex aqueduct").unwrap(), Command::OpenAlex("aqueduct".into()));
        assert_eq!(parse("/arxiv attention").unwrap(), Command::Arxiv("attention".into()));
        assert_eq!(parse("/fulltext 10.1/x").unwrap(), Command::FullText("10.1/x".into()));
        assert_eq!(parse("/fulltext").unwrap(), Command::FullText(String::new()));
        assert_eq!(parse("/claims attention --max 2").unwrap(), Command::Claims("attention --max 2".into()));
        assert_eq!(parse("/triangulate the sky is blue").unwrap(), Command::Triangulate("the sky is blue".into()));
        assert_eq!(parse("/tri x").unwrap(), Command::Triangulate("x".into()));
        assert_eq!(parse("/whatswrong").unwrap(), Command::WhatsWrong(None));
        assert_eq!(
            parse("/whatswrong facts/rome/fall").unwrap(),
            Command::WhatsWrong(Some("facts/rome/fall".into()))
        );
        assert_eq!(
            parse("/promote notes/rome/idea → Facts/Rome").unwrap(),
            Command::Promote { note: Some("notes/rome/idea".into()), path: Some("Facts/Rome".into()) }
        );
        assert_eq!(parse("/promote").unwrap(), Command::Promote { note: None, path: None });
        assert_eq!(parse("/clear").unwrap(), Command::Clear);
        assert_eq!(parse("/rag facts").unwrap(), Command::Rag(Some("facts".into())));
        assert_eq!(parse("/save rome").unwrap(), Command::Save(Some("rome".into())));
    }

    #[test]
    fn chain_splits_on_arrows() {
        let c = parse("/chain a? → b? -> c?").unwrap();
        assert_eq!(c, Command::Chain(vec!["a?".into(), "b?".into(), "c?".into()]));
        // Empty steps rejected.
        let c2 = parse("/chain a → → b").unwrap();
        assert_eq!(c2, Command::Chain(vec!["a".into(), "b".into()]));
    }

    #[test]
    fn unknown_command() {
        assert_eq!(parse("/frobnicate x").unwrap(), Command::Unknown("frobnicate".into()));
    }

    #[test]
    fn specs_all_parse_and_hint() {
        for s in SPECS {
            assert!(
                !matches!(parse(&format!("/{}", s.name)), Some(Command::Unknown(_))),
                "spec `{}` doesn't parse to a real command",
                s.name
            );
        }
        assert!(hint_for("/web ").unwrap().contains("query")); // completed → usage
        assert!(hint_for("/wik").unwrap().to_lowercase().contains("wikidata")); // one match
        assert!(hint_for("/w").unwrap().contains("commands")); // several matches
        assert!(hint_for("plain text").is_none());
    }
}
