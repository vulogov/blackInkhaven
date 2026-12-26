//! 3.24 RESRCH-ANSWER-B — cited facts leave the project with the prose.
//!
//! A paragraph that cites facts (`Cites` edges to the Facts book, 3.23
//! RESRCH-LOOP) can carry its evidence into every export built from the
//! combined Typst source — and into the HTML site, which reads bodies itself.
//! Nothing changes unless asked: the mode is `off` until `--citations` or
//! `export.citations` in `inkhaven.hjson` says otherwise.
//!
//! * `footnotes` — one `#footnote[…]` per cited fact after the paragraph's last
//!   prose line; Markdown / DOCX / TeX / PDF render it with their native
//!   footnotes.
//! * `endnotes` — a superscript marker per fact and a trailing `= Notes`
//!   section numbered per chapter, for readers without footnotes.
//! * `keys` — only the Sources `@key` after the last sentence, once per key;
//!   the bibliography then does the rest. Facts without a Sources entry are
//!   silent in this mode.
//!
//! The note text is tiered (D2): `@key` when the fact's provenance resolves to
//! a Sources entry, otherwise the fact's first sentence and its provenance
//! line. `strict` drops the second tier and marks a stale link `(stale)`.

use std::collections::{BTreeSet, HashMap};

use anyhow::Result;
use uuid::Uuid;

use crate::project::ProjectLayout;
use crate::research::manuscript as ms;
use crate::store::hierarchy::Hierarchy;
use crate::store::node::{Node, NodeKind};
use crate::store::Store;

/// How cited facts are attached to exported prose.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CitationMode {
    #[default]
    Off,
    Footnotes,
    Endnotes,
    Keys,
}

impl CitationMode {
    /// Parse a `--citations` / `export.citations` value. Accepts the four modes
    /// and a few obvious spellings; anything else is `None`.
    pub fn parse(s: &str) -> Option<CitationMode> {
        match s.trim().to_ascii_lowercase().as_str() {
            "" | "off" | "none" | "no" | "false" => Some(CitationMode::Off),
            "footnotes" | "footnote" | "fn" => Some(CitationMode::Footnotes),
            "endnotes" | "endnote" | "notes" => Some(CitationMode::Endnotes),
            "keys" | "key" | "bare" => Some(CitationMode::Keys),
            _ => None,
        }
    }

    pub fn is_on(self) -> bool {
        self != CitationMode::Off
    }

    pub fn label(self) -> &'static str {
        match self {
            CitationMode::Off => "off",
            CitationMode::Footnotes => "footnotes",
            CitationMode::Endnotes => "endnotes",
            CitationMode::Keys => "keys",
        }
    }

    pub const VALID: &'static str = "off, footnotes, endnotes, keys";
}

/// One attached note: the Typst text that goes into the note (or the bare key
/// in `keys` mode), the Sources key when the fact resolves to one, and whether
/// the paragraph changed after citing (LOOP-D).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    pub fact: Uuid,
    pub text: String,
    pub key: Option<String>,
    pub stale: bool,
    /// READ-B — where in the source (`p. 12`, `pp. 12–13`, `§ 3.2`), from the
    /// fact's provenance; rides on the key as `@key[p. 12]`.
    pub locus: Option<String>,
}

/// `@key` or `@key[locus]` — Typst's citation supplement, the same form LOCI
/// reads back with `extract_cite_loci`.
pub fn cite_with_locus(key: &str, locus: Option<&str>) -> String {
    match locus.map(str::trim).filter(|l| !l.is_empty()) {
        Some(l) => format!("@{key}[{}]", escape_note(l)),
        None => format!("@{key}"),
    }
}

/// Every exported paragraph's notes, built once per export.
#[derive(Debug, Clone, Default)]
pub struct CitationPlan {
    pub mode: CitationMode,
    pub strict: bool,
    /// The `= Notes` heading in the book's language.
    pub notes_heading: String,
    notes: HashMap<Uuid, Vec<Note>>,
    /// Paragraphs with at least one link that the plan dropped (strict, or
    /// `keys` mode without a source) — reported, never silently lost.
    pub dropped: usize,
}

impl CitationPlan {
    /// The plan that changes nothing — every existing export path uses it.
    pub fn off() -> CitationPlan {
        CitationPlan::default()
    }

    /// Resolve the mode from a flag (which wins) or the project config.
    /// An unknown value is an error naming the valid modes.
    pub fn resolve_mode(flag: Option<&str>, cfg: &crate::config::Config) -> std::result::Result<CitationMode, String> {
        match flag {
            Some(v) => CitationMode::parse(v)
                .ok_or_else(|| format!("export: unknown --citations `{v}`. Valid: {}", CitationMode::VALID)),
            None => CitationMode::parse(&cfg.export.citations).ok_or_else(|| {
                format!(
                    "export: unknown `export.citations` value `{}` in inkhaven.hjson. Valid: {}",
                    cfg.export.citations,
                    CitationMode::VALID
                )
            }),
        }
    }

    /// Build from the project config alone (the TUI export paths): the mode is
    /// `export.citations`, strictness `export.strict_citations`. An unknown
    /// config value is treated as `off` with a warning rather than failing a
    /// Ctrl+B O build.
    pub fn from_config(
        store: &Store,
        layout: &ProjectLayout,
        h: &Hierarchy,
        cfg: &crate::config::Config,
        root: Option<Uuid>,
    ) -> Result<CitationPlan> {
        let mode = match CitationMode::parse(&cfg.export.citations) {
            Some(m) => m,
            None => {
                tracing::warn!(
                    target: "inkhaven::export",
                    "export.citations = `{}` is not a mode ({}); exporting without citations",
                    cfg.export.citations,
                    CitationMode::VALID
                );
                CitationMode::Off
            }
        };
        CitationPlan::build(store, layout, h, cfg, mode, cfg.export.strict_citations, root)
    }

    /// Collect the notes of every cited paragraph under `root` (`None` = the
    /// whole project), so the summary, the `.bib` and the `#bibliography`
    /// line describe what the export actually carries. `Off` touches nothing.
    pub fn build(
        store: &Store,
        layout: &ProjectLayout,
        h: &Hierarchy,
        cfg: &crate::config::Config,
        mode: CitationMode,
        strict: bool,
        root: Option<Uuid>,
    ) -> Result<CitationPlan> {
        let mut plan = CitationPlan {
            mode,
            strict,
            notes_heading: notes_heading(&cfg.language).to_string(),
            notes: HashMap::new(),
            dropped: 0,
        };
        if !mode.is_on() {
            return Ok(plan);
        }
        let prov = crate::research::provenance::Provenance::load(layout);
        let in_scope: Option<std::collections::HashSet<Uuid>> = root.map(|r| h.collect_subtree(r).into_iter().collect());
        let mut cited: Vec<Uuid> = ms::cited_paragraph_ids(store, h)?
            .into_iter()
            .filter(|p| in_scope.as_ref().map_or(true, |s| s.contains(p)))
            .collect();
        cited.sort();
        // The Sources lookup re-reads the Sources book per detail; facts share
        // details (one DOI cited from many paragraphs), so memoise it.
        let mut key_memo: HashMap<String, Option<String>> = HashMap::new();
        for para in cited {
            let mut entries: Vec<(String, Note)> = Vec::new();
            for c in ms::cited_facts(store, h, para)? {
                let node = h.get(c.fact);
                let path = node.map(|n| h.slug_path(n)).unwrap_or_else(|| c.fact.to_string());
                let rec = prov.for_node(&c.fact.to_string());
                let key = rec.and_then(|r| {
                    key_memo
                        .entry(r.detail.clone())
                        .or_insert_with(|| ms::source_key_for_detail(store, h, &r.detail))
                        .clone()
                });
                let stale = c.stale_since.is_some();
                // READ-B — the page, else the section, of a full-text fact.
                let locus = rec.and_then(|r| {
                    if !r.locus.is_empty() {
                        Some(r.locus.clone())
                    } else if !r.section.is_empty() {
                        Some(format!("§ {}", r.section))
                    } else {
                        None
                    }
                });
                let text = match (mode, &key) {
                    (CitationMode::Keys, Some(k)) => k.clone(),
                    (CitationMode::Keys, None) => {
                        plan.dropped += 1;
                        continue;
                    }
                    (_, Some(k)) => cite_with_locus(k, locus.as_deref()),
                    (_, None) if strict => {
                        plan.dropped += 1;
                        continue;
                    }
                    (_, None) => {
                        let body = node
                            .and_then(|n| ms::paragraph_text(store, layout, n))
                            .unwrap_or_default();
                        let sentence = first_sentence(&body);
                        let origin = rec
                            .map(|r| r.summary())
                            .unwrap_or_else(|| "manual (typed in the Facts book)".to_string());
                        let sentence = if sentence.is_empty() { path.clone() } else { sentence };
                        format!("{} — {}", escape_note(&sentence), escape_note(&origin))
                    }
                };
                let text = if strict && stale && mode != CitationMode::Keys {
                    format!("(stale) {text}")
                } else {
                    text
                };
                entries.push((path, Note { fact: c.fact, text, key, stale, locus }));
            }
            if entries.is_empty() {
                continue;
            }
            entries.sort_by(|a, b| a.0.cmp(&b.0));
            plan.notes.insert(para, entries.into_iter().map(|(_, n)| n).collect());
        }
        Ok(plan)
    }

    pub fn is_on(&self) -> bool {
        self.mode.is_on()
    }

    pub fn notes_for(&self, paragraph: Uuid) -> &[Note] {
        self.notes.get(&paragraph).map(Vec::as_slice).unwrap_or(&[])
    }

    /// Paragraphs that carry at least one note.
    pub fn paragraphs(&self) -> usize {
        self.notes.len()
    }

    pub fn note_count(&self) -> usize {
        self.notes.values().map(Vec::len).sum()
    }

    /// Every Sources key the plan will put into the export — the `.bib` the
    /// PDF/Typst export writes beside the output must cover them.
    pub fn keys(&self) -> BTreeSet<String> {
        self.notes
            .values()
            .flatten()
            .filter_map(|n| n.key.clone())
            .collect()
    }

    /// One-line report for stderr / the status bar.
    pub fn summary(&self) -> String {
        let mut s = format!(
            "citations: {} · {} note(s) on {} paragraph(s)",
            self.mode.label(),
            self.note_count(),
            self.paragraphs()
        );
        if self.dropped > 0 {
            s.push_str(&format!(
                " · {} link(s) without a Sources entry left out{}",
                self.dropped,
                if self.strict { " (strict)" } else { "" }
            ));
        }
        s
    }
}

/// The endnote section a paragraph's notes belong to. 3.25 READ-F (K3) —
/// sections key on the chapter's node **id** and print its **title**, so two
/// chapters both titled *Interlude* keep separate notes (keyed by title, the
/// second one's notes used to join the first's and continue its numbering).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct NoteChapter {
    /// The node id (empty for an unnamed section, e.g. one HTML page).
    pub id: String,
    pub title: String,
}

/// The endnotes collected while assembling, grouped by chapter and numbered
/// per chapter.
#[derive(Debug, Default, Clone)]
pub struct Endnotes {
    sections: Vec<(NoteChapter, Vec<String>)>,
}

impl Endnotes {
    /// Add a note under `chapter`; returns its number within that chapter.
    pub fn push(&mut self, chapter: &NoteChapter, text: &str) -> usize {
        let idx = match self.sections.iter().position(|(c, _)| c.id == chapter.id) {
            Some(i) => i,
            None => {
                self.sections.push((chapter.clone(), Vec::new()));
                self.sections.len() - 1
            }
        };
        self.sections[idx].1.push(text.to_string());
        self.sections[idx].1.len()
    }

    pub fn is_empty(&self) -> bool {
        self.sections.is_empty()
    }

    pub fn sections(&self) -> &[(NoteChapter, Vec<String>)] {
        &self.sections
    }

    /// The trailing Typst section: `= <heading>`, one `== <chapter>` per
    /// chapter (omitted when the only chapter is unnamed), numbered items.
    pub fn render_typst(&self, heading: &str) -> String {
        if self.sections.is_empty() {
            return String::new();
        }
        let mut out = format!("= {heading}\n\n");
        let single_unnamed = self.sections.len() == 1 && self.sections[0].0.title.is_empty();
        for (chapter, notes) in &self.sections {
            if !single_unnamed && !chapter.title.is_empty() {
                out.push_str(&format!("== {}\n\n", escape_note(&chapter.title)));
            }
            for (i, n) in notes.iter().enumerate() {
                out.push_str(&format!("{}. {n}\n", i + 1));
            }
            out.push('\n');
        }
        out
    }
}

/// Attach a paragraph's notes to its rendered Typst body. `chapter` names the
/// endnote section the paragraph belongs to; `endnotes` collects them.
pub fn annotate_typst(
    body: &str,
    notes: &[Note],
    mode: CitationMode,
    chapter: &NoteChapter,
    endnotes: &mut Endnotes,
) -> String {
    if notes.is_empty() {
        return body.to_string();
    }
    match mode {
        CitationMode::Off => body.to_string(),
        CitationMode::Footnotes => {
            let suffix: String = notes.iter().map(|n| format!("#footnote[{}]", n.text)).collect();
            attach_after_last_prose(body, &suffix)
        }
        CitationMode::Endnotes => {
            let marks: Vec<String> = notes
                .iter()
                .map(|n| superscript(endnotes.push(chapter, &n.text)))
                .collect();
            attach_after_last_prose(body, &marks.join(","))
        }
        CitationMode::Keys => {
            let present: BTreeSet<String> = crate::sources::extract_cite_keys(body).into_iter().collect();
            let mut suffix = String::new();
            // A key the author already cites is left alone; the same key at
            // two different pages is cited at both.
            let mut cited: BTreeSet<(String, Option<String>)> = BTreeSet::new();
            for n in notes {
                let Some(k) = &n.key else { continue };
                if present.contains(k) {
                    continue;
                }
                if cited.insert((k.clone(), n.locus.clone())) {
                    suffix.push(' ');
                    suffix.push_str(&cite_with_locus(k, n.locus.as_deref()));
                }
            }
            if suffix.is_empty() {
                body.to_string()
            } else {
                attach_after_last_prose(body, &suffix)
            }
        }
    }
}

/// The endnote section a paragraph belongs to: its nearest Chapter ancestor,
/// else its book, else an unnamed section.
pub fn note_chapter_of(h: &Hierarchy, node: &Node) -> NoteChapter {
    let anc = h.ancestors(node);
    anc.iter()
        .find(|a| a.kind == NodeKind::Chapter)
        .or_else(|| anc.iter().find(|a| a.kind == NodeKind::Book))
        // An untitled chapter has no heading to separate its notes, so it
        // joins the unnamed section rather than restarting at 1 unmarked.
        .filter(|n| !n.title.trim().is_empty())
        .map(|n| NoteChapter { id: n.id.to_string(), title: n.title.clone() })
        .unwrap_or_default()
}

/// Insert `suffix` at the end of the body's last prose line — the last
/// non-empty line that is not a heading, a Typst directive, a comment, a
/// template tag, a code fence or inside one, inside a display-math block or
/// inside a multi-line `#call(…)` — so a footnote never attaches to an
/// `#image(…)` that closes the paragraph, lands inside a code block, or sits
/// in a call's arguments. On the chosen line the suffix goes before a trailing
/// hard linebreak `\` (else `\#footnote` would be an escaped hash) and before
/// an inline `// comment` (else the note would be commented out). Falls back
/// to appending.
pub fn attach_after_last_prose(body: &str, suffix: &str) -> String {
    let lines: Vec<&str> = body.split('\n').collect();
    let idx = last_prose_line(&lines);
    let Some(idx) = idx else {
        let mut out = body.trim_end().to_string();
        out.push_str(suffix);
        out.push('\n');
        return out;
    };
    let mut out = String::with_capacity(body.len() + suffix.len());
    for (i, l) in lines.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        if i == idx {
            let trimmed = l.trim_end();
            let cut = suffix_insertion_point(trimmed);
            out.push_str(trimmed[..cut].trim_end());
            out.push_str(suffix);
            if cut < trimmed.len() {
                out.push(' ');
                out.push_str(&trimmed[cut..]);
            }
            out.push_str(&l[trimmed.len()..]);
        } else {
            out.push_str(l);
        }
    }
    out
}

/// The index of the last line that is prose in the sense above, walking
/// forward so fences, math blocks and multi-line calls are tracked as state.
fn last_prose_line(lines: &[&str]) -> Option<usize> {
    let mut in_fence = false;
    let mut in_math = false;
    let mut call_depth: i64 = 0;
    let mut last = None;
    for (i, l) in lines.iter().enumerate() {
        let t = l.trim_start();
        if t.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        if call_depth > 0 {
            call_depth += paren_balance(t);
            continue;
        }
        // Display math: `$ … $` over several lines toggles on an odd count.
        let dollars = t.matches('$').count();
        if in_math {
            if dollars % 2 == 1 {
                in_math = false;
            }
            continue;
        }
        if (t.starts_with("$ ") || t == "$") && dollars % 2 == 1 {
            in_math = true;
            continue;
        }
        if t.starts_with('#') {
            // A call whose arguments run past this line (`#figure(` …) keeps
            // every line until the parens close out of the prose.
            call_depth = paren_balance(t).max(0);
            continue;
        }
        if t.is_empty()
            || t.starts_with("= ")
            || t.starts_with("==")
            || t.starts_with("//")
            || t.starts_with("{%")
            || t.starts_with("$ ")
            || t == "$"
        {
            continue;
        }
        last = Some(i);
    }
    last
}

/// Opening minus closing parens / brackets on a line.
fn paren_balance(t: &str) -> i64 {
    let mut n = 0i64;
    for c in t.chars() {
        match c {
            '(' | '[' => n += 1,
            ')' | ']' => n -= 1,
            _ => {}
        }
    }
    n
}

/// Where on a (right-trimmed) prose line the note goes: before a trailing
/// hard linebreak `\`, and before an inline ` //` comment (a `://` in a URL is
/// not one). Byte offset; always on a char boundary.
fn suffix_insertion_point(t: &str) -> usize {
    let mut cut = t.len();
    if t.ends_with('\\') && !t.ends_with("\\\\") {
        cut = t.len() - 1;
    }
    let mut from = 0;
    while let Some(pos) = t[from..].find("//") {
        let at = from + pos;
        let before = t[..at].chars().next_back();
        if at < cut && (at == 0 || before.map_or(false, char::is_whitespace)) {
            cut = at;
            break;
        }
        from = at + 2;
    }
    cut
}

/// `12` → `¹²`: plain text that survives every converter.
pub fn superscript(n: usize) -> String {
    const DIGITS: [char; 10] = ['⁰', '¹', '²', '³', '⁴', '⁵', '⁶', '⁷', '⁸', '⁹'];
    n.to_string()
        .chars()
        .map(|c| DIGITS[c.to_digit(10).unwrap_or(0) as usize])
        .collect()
}

/// The first sentence of a fact's body: the first line that is neither a
/// heading nor a comment, cut at the first sentence end, capped at 240 chars.
pub fn first_sentence(text: &str) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with("= ") && !l.starts_with("//"))
        .unwrap_or("");
    let mut end = line.len();
    let bytes = line.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        if matches!(b, b'.' | b'!' | b'?') {
            let next = bytes.get(i + 1).copied();
            if next.is_none() || next == Some(b' ') {
                end = i + 1;
                break;
            }
        }
    }
    let s = &line[..end];
    let mut out: String = s.chars().take(240).collect();
    if s.chars().count() > 240 {
        out.push('…');
    }
    out
}

/// Escape what would break the note's `[…]`, start Typst markup or math, or
/// open a comment: a provenance line is often a URL (`https://…` — `//` is a
/// line comment) and a fact sentence can carry `$40`, `@`, `*`, `_`, `` ` ``
/// or `<label>`. Every escaped char reads back as itself in Typst, and the
/// Markdown converter drops the backslashes.
fn escape_note(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    let mut prev_slash = false;
    for c in s.chars() {
        match c {
            '\\' | '[' | ']' | '#' | '$' | '@' | '`' | '<' | '>' | '*' | '_' => {
                out.push('\\');
                out.push(c);
            }
            '/' if prev_slash => out.push_str("\\/"),
            _ => out.push(c),
        }
        prev_slash = c == '/';
    }
    out
}

/// The `= Notes` heading in the book's language (the HTML site's chrome uses
/// the same words).
pub fn notes_heading(language: &str) -> &'static str {
    match language.trim().to_lowercase().as_str() {
        "ru" | "russian" | "русский" => "Примечания",
        "fr" | "french" | "français" | "francais" => "Notes",
        "de" | "german" | "deutsch" => "Anmerkungen",
        "es" | "spanish" | "español" | "espanol" => "Notas",
        _ => "Notes",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(text: &str, key: Option<&str>) -> Note {
        Note { fact: Uuid::new_v4(), text: text.to_string(), key: key.map(String::from), stale: false, locus: None }
    }

    #[test]
    fn mode_parses_the_documented_values_and_rejects_the_rest() {
        assert_eq!(CitationMode::parse("off"), Some(CitationMode::Off));
        assert_eq!(CitationMode::parse(""), Some(CitationMode::Off));
        assert_eq!(CitationMode::parse("Footnotes"), Some(CitationMode::Footnotes));
        assert_eq!(CitationMode::parse("endnotes"), Some(CitationMode::Endnotes));
        assert_eq!(CitationMode::parse("keys"), Some(CitationMode::Keys));
        assert_eq!(CitationMode::parse("sidenotes"), None);
    }

    #[test]
    fn suffix_lands_on_the_last_prose_line_not_the_closing_directive() {
        let body = "= Quay\n\nThe quay held forty ships.  \n\n#image(\"figs/map.png\")\n";
        let out = attach_after_last_prose(body, "¹");
        assert_eq!(out, "= Quay\n\nThe quay held forty ships.¹  \n\n#image(\"figs/map.png\")\n");
        // Heading only: append.
        assert_eq!(attach_after_last_prose("= Quay\n", "¹"), "= Quay¹\n");
        assert_eq!(attach_after_last_prose("", "¹"), "¹\n");
    }

    #[test]
    fn suffix_avoids_linebreaks_comments_fences_math_and_open_calls() {
        // A trailing hard linebreak: the note goes before the `\`.
        assert_eq!(attach_after_last_prose("Roses are red \\\n", "#footnote[k]"), "Roses are red#footnote[k] \\\n");
        // An inline comment: before it, not inside it; a URL's `://` is not a comment.
        assert_eq!(attach_after_last_prose("Forty ships. // check\n", "¹"), "Forty ships.¹ // check\n");
        assert_eq!(attach_after_last_prose("See https://x.y/z now.\n", "¹"), "See https://x.y/z now.¹\n");
        // A code fence closes the paragraph: the prose before it takes the note.
        assert_eq!(attach_after_last_prose("Prose.\n\n```\ncode\n```\n", "¹"), "Prose.¹\n\n```\ncode\n```\n");
        // Display math over several lines is not prose.
        assert_eq!(attach_after_last_prose("Prose.\n\n$ a\n  + b $\n", "¹"), "Prose.¹\n\n$ a\n  + b $\n");
        // A multi-line call's argument lines are not prose either.
        assert_eq!(
            attach_after_last_prose("Prose.\n\n#figure(\n  image(\"a.png\"),\n  caption: [Map],\n)\n", "¹"),
            "Prose.¹\n\n#figure(\n  image(\"a.png\"),\n  caption: [Map],\n)\n"
        );
        // Nothing but a fenced block: append (never inside the fence).
        assert_eq!(attach_after_last_prose("```\ncode\n```\n", "¹"), "```\ncode\n```¹\n");
    }

    #[test]
    fn superscripts_and_first_sentence() {
        assert_eq!(superscript(1), "¹");
        assert_eq!(superscript(12), "¹²");
        assert_eq!(first_sentence("= Title\n\nThe harbour froze. It stayed shut.\n"), "The harbour froze.");
        assert_eq!(first_sentence("Twelve hundred souls in 1847! Then less."), "Twelve hundred souls in 1847!");
        assert_eq!(first_sentence("// note\nNo terminator here"), "No terminator here");
    }

    #[test]
    fn footnotes_endnotes_and_keys_attach_as_promised() {
        let body = "= Ledger\n\nIn 1847 the harbour held forty ships.\n";
        let notes = vec![note("@harbor1847", Some("harbor1847")), note("The ice broke in March. — manual entry", None)];
        let ch = |id: &str, title: &str| NoteChapter { id: id.into(), title: title.into() };
        let none = NoteChapter::default();
        let mut en = Endnotes::default();
        let fnote = annotate_typst(body, &notes, CitationMode::Footnotes, &ch("1", "Arrival"), &mut en);
        assert_eq!(
            fnote,
            "= Ledger\n\nIn 1847 the harbour held forty ships.#footnote[@harbor1847]#footnote[The ice broke in March. — manual entry]\n"
        );
        assert!(en.is_empty());
        let end = annotate_typst(body, &notes, CitationMode::Endnotes, &ch("1", "Arrival"), &mut en);
        assert_eq!(end, "= Ledger\n\nIn 1847 the harbour held forty ships.¹,²\n");
        // A second paragraph in another chapter restarts the numbering.
        let _ = annotate_typst(body, &notes[..1], CitationMode::Endnotes, &ch("2", "Thaw"), &mut en);
        let typ = en.render_typst("Notes");
        assert_eq!(typ, "= Notes\n\n== Arrival\n\n1. @harbor1847\n2. The ice broke in March. — manual entry\n\n== Thaw\n\n1. @harbor1847\n\n");
        let keys = annotate_typst(body, &notes, CitationMode::Keys, &ch("1", "Arrival"), &mut Endnotes::default());
        assert_eq!(keys, "= Ledger\n\nIn 1847 the harbour held forty ships. @harbor1847\n");
        // A key the author already typed is not repeated; no notes → untouched.
        let typed = "Ships, says @harbor1847, filled the quay.\n";
        assert_eq!(annotate_typst(typed, &notes, CitationMode::Keys, &none, &mut Endnotes::default()), typed);
        assert_eq!(annotate_typst(body, &[], CitationMode::Footnotes, &none, &mut Endnotes::default()), body);
        assert_eq!(annotate_typst(body, &notes, CitationMode::Off, &none, &mut Endnotes::default()), body);
    }

    /// READ-F (K3) — two chapters with the same title keep separate sections,
    /// each numbered from 1; a later paragraph of the first chapter rejoins it.
    #[test]
    fn same_titled_chapters_keep_separate_endnotes() {
        let body = "The tide turned.\n";
        let ch = |id: &str| NoteChapter { id: id.into(), title: "Interlude".into() };
        let mut en = Endnotes::default();
        assert_eq!(annotate_typst(body, &[note("first", None)], CitationMode::Endnotes, &ch("a"), &mut en), "The tide turned.¹\n");
        assert_eq!(annotate_typst(body, &[note("second", None)], CitationMode::Endnotes, &ch("b"), &mut en), "The tide turned.¹\n");
        assert_eq!(annotate_typst(body, &[note("third", None)], CitationMode::Endnotes, &ch("a"), &mut en), "The tide turned.²\n");
        assert_eq!(en.sections().len(), 2);
        assert_eq!(
            en.render_typst("Notes"),
            "= Notes\n\n== Interlude\n\n1. first\n2. third\n\n== Interlude\n\n1. second\n\n"
        );
    }

    #[test]
    fn three_notes_three_footnotes() {
        let notes = vec![note("a", None), note("b", None), note("c", None)];
        let out = annotate_typst("One line.\n", &notes, CitationMode::Footnotes, &NoteChapter::default(), &mut Endnotes::default());
        assert_eq!(out.matches("#footnote[").count(), 3);
        assert!(out.starts_with("One line.#footnote[a]"));
    }

    #[test]
    fn note_text_escapes_brackets_and_hashes() {
        assert_eq!(escape_note("see [p. 4] #5"), "see \\[p. 4\\] \\#5");
        // A URL's `//` would open a Typst comment and eat the closing `]`;
        // `$` opens math; `@` a reference; `*`/`_` emphasis.
        assert_eq!(escape_note("web: https://a.b/c"), "web: https:/\\/a.b/c");
        assert_eq!(escape_note("Costs rose to $40 a ton, said @mara_q *loudly*"), "Costs rose to \\$40 a ton, said \\@mara\\_q \\*loudly\\*");
        assert_eq!(escape_note("a///b"), "a/\\/\\/b");
        assert_eq!(notes_heading("ru"), "Примечания");
        assert_eq!(notes_heading("en"), "Notes");
    }

    /// End to end on a temp project: two facts (one with a Sources entry via
    /// its provenance DOI), one cited paragraph, one plain. `off` is byte-equal
    /// to the un-cited assembly; each mode attaches what it promises; strict
    /// drops the sourceless fact and marks the stale link.
    #[test]
    fn plan_over_a_cited_project_in_every_mode() {
        use crate::config::Config;
        use crate::store::{InsertPosition, SYSTEM_TAG_SOURCES};

        let tmp = tempfile::tempdir().unwrap();
        let mut cfg = Config::default();
        cfg.images.preview_enabled = false;
        cfg.sync_interval_seconds = 0;
        // 3.27 RS-K — the site formats in the CSL style every format uses.
        cfg.sources.bibliography_style = "chicago-author-date".into();
        let layout = ProjectLayout::new(tmp.path());
        layout.create_layout().unwrap();
        cfg.save(&layout.config_path()).unwrap();
        let store = Store::open(layout.clone(), &cfg).unwrap();
        let mk = |kind: NodeKind, title: &str, parent: Option<&Node>| -> Node {
            let h = Hierarchy::load(&store).unwrap();
            store.create_node(&cfg, &h, kind, title, parent, None, InsertPosition::End).unwrap()
        };
        let book = mk(NodeKind::Book, "Harbor Lights", None);
        let arrival = mk(NodeKind::Chapter, "Arrival", Some(&book));
        let para = |title: &str, parent: &Node, body: &str| -> Node {
            let h = Hierarchy::load(&store).unwrap();
            let n = store
                .create_paragraph_with_body(&cfg, &h, title, Some(parent), InsertPosition::End, body.as_bytes(), None)
                .unwrap();
            if let Some(rel) = &n.file {
                std::fs::write(tmp.path().join(rel), body).unwrap();
            }
            n
        };
        let ledger_body = "= Ledger\n\nIn 1847 the harbour held forty ships.\n\n#image(\"figs/map.png\")\n";
        let ledger = para("Ledger", &arrival, ledger_body);
        let _plain = para("Lantern", &arrival, "= Lantern\n\nThe lantern burned all night.\n");

        // Facts: one keyed through its provenance DOI, one manual.
        let mut h = Hierarchy::load(&store).unwrap();
        let facts_book = ms::facts_book(&h).expect("Facts book");
        let chapter = ms::ensure_facts_target(&store, &cfg, &mut h, "facts/harbor").unwrap();
        let h = Hierarchy::load(&store).unwrap();
        let keyed = crate::research::insert::insert_paragraph(
            &store, &cfg, &h, facts_book, Some(chapter), "Forty ships",
            "Forty ships wintered in the harbour in 1847. The count is the harbour-master's.",
        ).unwrap();
        let h = Hierarchy::load(&store).unwrap();
        let manual = crate::research::insert::insert_paragraph(
            &store, &cfg, &h, facts_book, Some(chapter), "Harbour freeze",
            "The harbour froze for six weeks [that winter].",
        ).unwrap();
        let prov = serde_json::json!({ "facts": { keyed.to_string(): {
            "origin": "openalex", "detail": "doi:10.1000/harbor", "query": "", "thread": "", "created_at": "2026-12-19T00:00:00Z" } } });
        std::fs::create_dir_all(tmp.path().join(".inkhaven")).unwrap();
        std::fs::write(tmp.path().join(".inkhaven/fact-sources.json"), prov.to_string()).unwrap();
        // The Sources entry the DOI resolves to.
        let h = Hierarchy::load(&store).unwrap();
        let sources = h.iter().find(|n| n.kind == NodeKind::Book && n.system_tag.as_deref() == Some(SYSTEM_TAG_SOURCES)).cloned().expect("Sources book");
        let entry = "= harbor1847\n\n{\n  key: harbor1847\n  type: book\n  title: The Harbour Ledger\n  author: Mara Quill\n  year: 1848\n  doi: 10.1000/harbor\n}\n";
        para("harbor1847", &sources, entry);

        let h = Hierarchy::load(&store).unwrap();
        let fp = ms::fingerprint_body(ledger_body);
        ms::cite(&store, ledger.id, keyed, fp, ms::VIA_CLI).unwrap();
        ms::cite(&store, ledger.id, manual, fp, ms::VIA_CLI).unwrap();

        let assemble = |plan: &CitationPlan| {
            super::super::assemble_typst_source_cited(&layout, &h, Some(book.id), None, None, &[], plan).unwrap()
        };
        let baseline = super::super::assemble_typst_source(&layout, &h, Some(book.id)).unwrap();
        let off = CitationPlan::build(&store, &layout, &h, &cfg, CitationMode::Off, false, None).unwrap();
        assert_eq!(assemble(&off), baseline, "off must be byte-identical");
        assert_eq!(off.note_count(), 0);

        // The plan is scoped to the export root: another book cites nothing, so
        // an export of it carries no notes, no keys and no `.bib` trigger.
        let other = mk(NodeKind::Book, "Elsewhere", None);
        let h2 = Hierarchy::load(&store).unwrap();
        let scoped = CitationPlan::build(&store, &layout, &h2, &cfg, CitationMode::Keys, false, Some(other.id)).unwrap();
        assert_eq!((scoped.note_count(), scoped.keys().len()), (0, 0));
        let whole = CitationPlan::build(&store, &layout, &h2, &cfg, CitationMode::Keys, false, Some(book.id)).unwrap();
        assert_eq!(whole.keys().len(), 1);

        let foot = CitationPlan::build(&store, &layout, &h, &cfg, CitationMode::Footnotes, false, None).unwrap();
        assert_eq!((foot.paragraphs(), foot.note_count(), foot.dropped), (1, 2, 0));
        assert_eq!(foot.keys().into_iter().collect::<Vec<_>>(), vec!["harbor1847".to_string()]);
        let text = assemble(&foot);
        // Notes are ordered by fact path: facts/harbor/forty-ships, then harbour-freeze.
        let want_line = "In 1847 the harbour held forty ships.#footnote[@harbor1847]#footnote[The harbour froze for six weeks \\[that winter\\]. — manual (typed in the Facts book)]";
        assert!(text.contains(want_line), "footnotes:\n{text}");
        assert!(text.contains("\n\n#image(\"figs/map.png\")"), "the directive keeps its own line");
        assert!(text.contains("The lantern burned all night.\n"), "plain paragraph untouched");
        assert!(!text.contains("= Notes"));

        let end = CitationPlan::build(&store, &layout, &h, &cfg, CitationMode::Endnotes, false, None).unwrap();
        let text = assemble(&end);
        assert!(text.contains("held forty ships.¹,²\n"), "endnotes markers:\n{text}");
        assert!(text.ends_with("= Notes\n\n== Arrival\n\n1. @harbor1847\n2. The harbour froze for six weeks \\[that winter\\]. — manual (typed in the Facts book)\n\n"), "notes section:\n{text}");

        let keys = CitationPlan::build(&store, &layout, &h, &cfg, CitationMode::Keys, false, None).unwrap();
        assert_eq!((keys.note_count(), keys.dropped), (1, 1));
        let text = assemble(&keys);
        assert!(text.contains("held forty ships. @harbor1847\n"), "keys:\n{text}");
        assert!(!text.contains("#footnote["));

        // Strict: the manual fact is dropped; a stale link is marked.
        let stale = ms::mark_stale(&store, &h, ledger.id, fp.wrapping_add(1)).unwrap();
        assert_eq!(stale.len(), 2);
        let strict = CitationPlan::build(&store, &layout, &h, &cfg, CitationMode::Footnotes, true, None).unwrap();
        assert_eq!((strict.note_count(), strict.dropped), (1, 1));
        let text = assemble(&strict);
        assert!(text.contains("#footnote[(stale) @harbor1847]"), "strict:\n{text}");
        assert!(!text.contains("manual (typed"));
        assert!(strict.summary().contains("1 link(s) without a Sources entry left out (strict)"), "{}", strict.summary());
        // Not strict: the stale link exports silently.
        let lax = CitationPlan::build(&store, &layout, &h, &cfg, CitationMode::Footnotes, false, None).unwrap();
        assert!(!assemble(&lax).contains("(stale)"));

        // READ-B — a full-text fact grounded on one paper carries its page:
        // `@harbor1847[p. 12]` in every keyed tier, and LOCI reads it back.
        let prov = serde_json::json!({ "facts": { keyed.to_string(): {
            "origin": "fulltext", "detail": "doi:10.1000/harbor", "query": "", "thread": "",
            "created_at": "2026-12-20T00:00:00Z", "locus": "p. 12", "section": "3.2" } } });
        std::fs::write(tmp.path().join(".inkhaven/fact-sources.json"), prov.to_string()).unwrap();
        let foot = CitationPlan::build(&store, &layout, &h, &cfg, CitationMode::Footnotes, false, None).unwrap();
        let text = assemble(&foot);
        assert!(text.contains("#footnote[@harbor1847[p. 12]]"), "footnote locus:\n{text}");
        let end = CitationPlan::build(&store, &layout, &h, &cfg, CitationMode::Endnotes, false, None).unwrap();
        assert!(assemble(&end).contains("1. @harbor1847[p. 12]\n"), "endnote locus");
        let keys = CitationPlan::build(&store, &layout, &h, &cfg, CitationMode::Keys, false, None).unwrap();
        let text = assemble(&keys);
        assert!(text.contains("held forty ships. @harbor1847[p. 12]\n"), "keys locus:\n{text}");
        let loci = crate::sources::extract_cite_loci(&text);
        assert!(loci.contains(&("harbor1847".to_string(), Some("p. 12".to_string()))), "{loci:?}");
        let cites: Vec<crate::index_locorum::LocusCitation> = loci
            .into_iter()
            .map(|(key, locus)| crate::index_locorum::LocusCitation { key, locus, chapter: "Arrival".into() })
            .collect();
        let idx = crate::index_locorum::build(&cites, &std::collections::HashMap::new(), &std::collections::HashMap::new());
        assert!(idx[0].loci.iter().all(|r| r.valid), "a page locus is free text under no scheme");
        // A section-only locus (an HTML version) exports as `§ 3.2`.
        let prov = serde_json::json!({ "facts": { keyed.to_string(): {
            "origin": "fulltext", "detail": "doi:10.1000/harbor", "query": "", "thread": "",
            "created_at": "2026-12-20T00:00:00Z", "section": "3.2" } } });
        std::fs::write(tmp.path().join(".inkhaven/fact-sources.json"), prov.to_string()).unwrap();
        let foot = CitationPlan::build(&store, &layout, &h, &cfg, CitationMode::Footnotes, false, None).unwrap();
        assert!(assemble(&foot).contains("#footnote[@harbor1847[§ 3.2]]"));

        // READ-F (K3) — two chapters both titled *Interlude* keep separate
        // endnote sections, each numbered from 1.
        let prov = serde_json::json!({ "facts": { keyed.to_string(): {
            "origin": "fulltext", "detail": "doi:10.1000/harbor", "query": "", "thread": "",
            "created_at": "2026-12-20T00:00:00Z", "locus": "p. 12" } } });
        std::fs::write(tmp.path().join(".inkhaven/fact-sources.json"), prov.to_string()).unwrap();
        let mut cited = Vec::new();
        for (i, line) in ["The quay emptied at dusk.", "By spring the ships were back."].iter().enumerate() {
            let interlude = mk(NodeKind::Chapter, "Interlude", Some(&book));
            let body = format!("= Beat {i}\n\n{line}\n");
            let n = para(&format!("Beat {i}"), &interlude, &body);
            cited.push((n.id, ms::fingerprint_body(&body)));
        }
        for (id, fp) in &cited {
            ms::cite(&store, *id, keyed, *fp, ms::VIA_CLI).unwrap();
        }
        let h = Hierarchy::load(&store).unwrap();
        let end = CitationPlan::build(&store, &layout, &h, &cfg, CitationMode::Endnotes, false, None).unwrap();
        let text = super::super::assemble_typst_source_cited(&layout, &h, Some(book.id), None, None, &[], &end).unwrap();
        let notes = &text[text.find("= Notes").expect("notes section")..];
        assert_eq!(notes.matches("== Interlude\n\n1. @harbor1847[p. 12]\n\n").count(), 2, "two Interlude sections:\n{notes}");
        assert!(!notes.contains("2. @harbor1847[p. 12]\n\n== Interlude"), "the second Interlude does not continue the first:\n{notes}");

        // READ-F (K2) — the HTML site links a resolved `@key[locus]` (typed by
        // the author or put in an endnote) to `bibliography.html`; an unknown
        // key stays visible.
        let _typed = para("Quote", &arrival, "= Quote\n\nThe ledger, says @harbor1847[p. 3], is complete; @ghost2000 disagrees.\n");
        let h = Hierarchy::load(&store).unwrap();
        let end = CitationPlan::build(&store, &layout, &h, &cfg, CitationMode::Endnotes, false, None).unwrap();
        let site = tmp.path().join("site");
        super::super::html::export_html(&layout, &store, &h, &cfg, Some(book.id), &[], None, &site, None, &end).unwrap();
        let pages: Vec<(String, String)> = std::fs::read_dir(&site)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "html"))
            .map(|p| (p.file_name().unwrap().to_string_lossy().into_owned(), std::fs::read_to_string(&p).unwrap()))
            .collect();
        let all: String = pages.iter().map(|(_, t)| t.as_str()).collect();
        let link = "<a class=\"cite\" href=\"bibliography.html#harbor1847\">(Quill 1848";
        assert!(all.contains(&format!("{link}, p. 3)</a>, is complete")), "typed cite linked: {all}");
        assert!(all.contains(&format!("{link}, p. 12)</a>")), "endnote cite linked: {all}");
        assert!(all.contains("[@ghost2000]"), "an unresolved key stays visible");
        assert!(!all.contains('\u{E002}'), "no placeholder leaks");
        let bib = pages.iter().find(|(f, _)| f == "bibliography.html").map(|(_, t)| t).expect("bibliography.html");
        assert!(bib.contains("<p class=\"ref\" id=\"harbor1847\">Quill, Mara. 1848."), "{bib}");
        assert!(bib.contains("href=\"bibliography.html\""), "the page is in the nav");
    }

    #[test]
    fn cite_with_locus_forms() {
        assert_eq!(cite_with_locus("k", None), "@k");
        assert_eq!(cite_with_locus("k", Some("  ")), "@k");
        assert_eq!(cite_with_locus("k", Some("pp. 12–13")), "@k[pp. 12–13]");
    }

    #[test]
    fn unnamed_single_section_has_no_subheading() {
        let mut en = Endnotes::default();
        en.push(&NoteChapter::default(), "only");
        assert_eq!(en.render_typst("Notes"), "= Notes\n\n1. only\n\n");
    }
}
