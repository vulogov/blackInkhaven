//! `inkhaven stats` — per-paragraph table snapshot of the project
//! (1.2.4+).
//!
//! Walks the hierarchy, emits one row per Paragraph node:
//! title · slug · status · words · target% (when set) · last
//! modified (relative). Default output is a fixed-width text
//! table; future variants (`--format=json`) can land without
//! breaking the default behaviour.
//!
//! Excludes system books (Help / Scripts / Typst / Prompts /
//! Places / Characters / Notes / Artefacts / Research) — they're
//! inkhaven internals, not manuscript content. `--book-name`
//! scopes to one user book the same way `inkhaven export` does.

use std::path::Path;

use crate::config::Config;
use crate::error::{Error, Result};
use crate::project::ProjectLayout;
use crate::store::Store;
use crate::store::hierarchy::Hierarchy;
use crate::store::node::{Node, NodeKind};

pub fn run(project: &Path, book_name: Option<&str>) -> Result<()> {
    let layout = ProjectLayout::new(project);
    layout.require_initialized()?;
    let cfg = Config::load_layered(&layout.config_path())?;
    let store = Store::open(layout.clone(), &cfg)?;
    let h = Hierarchy::load(&store)?;
    print!("{}", render(&h, book_name, chrono::Utc::now())?);
    Ok(())
}

/// The table and summary `inkhaven stats` prints, as one string.
/// `now` anchors the AGE column so a caller (or test) can pin it.
/// 3.22 — split from `run` so the output is testable without a
/// store.
pub fn render(
    h: &Hierarchy,
    book_name: Option<&str>,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<String> {
    use std::fmt::Write as _;
    let mut out = String::new();

    // Pick a scope, mirroring `inkhaven export`'s rules. Single
    // user book is implicit; multiple books require `--book-name`.
    let root_id = resolve_scope(&h, book_name)?;
    let candidates: Vec<&Node> = match root_id {
        Some(id) => h
            .collect_subtree(id)
            .into_iter()
            .filter_map(|nid| h.get(nid))
            .filter(|n| n.kind == NodeKind::Paragraph)
            .collect(),
        None => h
            .flatten()
            .into_iter()
            .map(|(n, _)| n)
            .filter(|n| n.kind == NodeKind::Paragraph)
            // No book filter: still drop system-book content
            // since those aren't manuscript paragraphs.
            .filter(|n| !is_in_system_book(&h, n))
            .collect(),
    };

    if candidates.is_empty() {
        out.push_str("(no paragraphs)\n");
        return Ok(out);
    }

    // Column widths
    let title_w = candidates
        .iter()
        .map(|n| display_width(&n.title).min(50))
        .max()
        .unwrap_or(20)
        .max(20);
    let slug_w = candidates
        .iter()
        .map(|n| display_width(&n.slug).min(30))
        .max()
        .unwrap_or(10)
        .max(10);
    let status_w = 6; // Napkin / First / etc., max 6
    let words_w = 7;
    let target_w = 8;
    let age_w = 10;

    let _ = writeln!(
        out,
        "{:<title_w$}  {:<slug_w$}  {:<status_w$}  {:>words_w$}  {:>target_w$}  {:>age_w$}",
        "TITLE",
        "SLUG",
        "STATUS",
        "WORDS",
        "TARGET",
        "AGE",
        title_w = title_w,
        slug_w = slug_w,
        status_w = status_w,
        words_w = words_w,
        target_w = target_w,
        age_w = age_w,
    );
    let _ = writeln!(
        out,
        "{}",
        "─".repeat(title_w + slug_w + status_w + words_w + target_w + age_w + 10)
    );

    // Totals
    let mut total_words: u64 = 0;
    let mut total_target: i64 = 0;
    let mut at_or_above_target: usize = 0;
    let mut with_target: usize = 0;
    let mut by_status: std::collections::BTreeMap<String, usize> =
        std::collections::BTreeMap::new();

    for n in &candidates {
        total_words += n.word_count;
        let target_str = match n.target_words {
            Some(t) if t > 0 => {
                with_target += 1;
                total_target += t as i64;
                let pct = (n.word_count as i64 * 100 / t as i64).clamp(0, 999);
                if pct >= 100 {
                    at_or_above_target += 1;
                }
                format!("{pct}%")
            }
            _ => "—".to_string(),
        };
        let status = n.status.as_deref().unwrap_or("—").to_string();
        *by_status.entry(status.clone()).or_insert(0) += 1;

        let age = humantime_short(
            now.signed_duration_since(n.modified_at).num_seconds().max(0) as u64,
        );

            let _ = writeln!(
            out,
            "{:<title_w$}  {:<slug_w$}  {:<status_w$}  {:>words_w$}  {:>target_w$}  {:>age_w$}",
            truncate(&n.title, title_w),
            truncate(&n.slug, slug_w),
            truncate(&status, status_w),
            n.word_count,
            target_str,
            age,
            title_w = title_w,
            slug_w = slug_w,
            status_w = status_w,
            words_w = words_w,
            target_w = target_w,
            age_w = age_w,
        );
    }

    out.push('\n');
    let _ = writeln!(out, "Summary");
    let _ = writeln!(out, "  paragraphs:    {}", candidates.len());
    let _ = writeln!(out, "  total words:   {}", total_words);
    if with_target > 0 {
        let _ = writeln!(
            out,
            "  target words:  {} ({}/{} paragraphs at-or-above target)",
            total_target, at_or_above_target, with_target,
        );
    }
    let _ = writeln!(out, "  by status:");
    for (k, v) in &by_status {
        let _ = writeln!(out, "    {:<8} {}", k, v);
    }

    Ok(out)
}

fn resolve_scope(
    h: &Hierarchy,
    book_name: Option<&str>,
) -> Result<Option<uuid::Uuid>> {
    let user_books: Vec<&Node> = h
        .children_of(None)
        .into_iter()
        .filter(|n| n.kind == NodeKind::Book && n.system_tag.is_none())
        .collect();
    match book_name {
        Some(name) => {
            let needle = name.trim().to_ascii_lowercase();
            let pick = user_books.iter().copied().find(|b| {
                b.title.to_ascii_lowercase() == needle
                    || b.slug.to_ascii_lowercase() == needle
            });
            match pick {
                Some(book) => Ok(Some(book.id)),
                None => {
                    let listing = user_books
                        .iter()
                        .map(|b| format!("`{}`", b.title))
                        .collect::<Vec<_>>()
                        .join(", ");
                    Err(Error::Store(format!(
                        "stats: no book matches `--book-name {name}`. Available: {listing}"
                    )))
                }
            }
        }
        None => {
            if user_books.len() > 1 {
                let listing = user_books
                    .iter()
                    .map(|b| format!("`{}`", b.title))
                    .collect::<Vec<_>>()
                    .join(", ");
                return Err(Error::Store(format!(
                    "stats: project has {} user books — pass --book-name <name>. Available: {listing}",
                    user_books.len(),
                )));
            }
            Ok(user_books.first().map(|b| b.id))
        }
    }
}

fn is_in_system_book(h: &Hierarchy, n: &Node) -> bool {
    h.ancestors(n)
        .into_iter()
        .any(|a| a.kind == NodeKind::Book && a.system_tag.is_some())
}

fn display_width(s: &str) -> usize {
    s.chars().count()
}

fn truncate(s: &str, max: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= max {
        return s.to_string();
    }
    let cut: String = chars.iter().take(max.saturating_sub(1)).collect();
    format!("{cut}…")
}

fn humantime_short(secs: u64) -> String {
    if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        format!("{}m", secs / 60)
    } else if secs < 86_400 {
        format!("{}h", secs / 3600)
    } else {
        format!("{}d", secs / 86_400)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    /// Hand-built node: `extra` adds `word_count`, `status`,
    /// `target_words`, `system_tag`, … (all `#[serde(default)]`).
    fn node(kind: &str, title: &str, path: &[&str], parent: Option<Uuid>, order: u32, extra: serde_json::Value) -> Node {
        let mut raw = serde_json::json!({
            "id": Uuid::now_v7(),
            "kind": kind,
            "title": title,
            "slug": path.last().unwrap(),
            "path": path,
            "parent_id": parent,
            "order": order,
            "file": null,
            "modified_at": "2026-01-01T00:00:00Z",
        });
        if let (Some(dst), Some(src)) = (raw.as_object_mut(), extra.as_object()) {
            for (k, v) in src {
                dst.insert(k.clone(), v.clone());
            }
        }
        serde_json::from_value(raw).expect("test node deserialises")
    }

    fn now() -> chrono::DateTime<chrono::Utc> {
        "2026-01-03T00:00:00Z".parse().unwrap()
    }

    /// Harbor Lights / Arrival / {Quay 120w target 100 First, Ledger 30w target 60}
    /// plus a system Notes book whose paragraph must never count.
    fn harbor() -> Vec<Node> {
        let book = node("book", "Harbor Lights", &["harbor-lights"], None, 0, serde_json::json!({}));
        let arrival = node("chapter", "Arrival", &["harbor-lights", "arrival"], Some(book.id), 0, serde_json::json!({}));
        let quay = node(
            "paragraph",
            "Quay",
            &["harbor-lights", "arrival", "quay"],
            Some(arrival.id),
            0,
            serde_json::json!({"word_count": 120, "target_words": 100, "status": "First"}),
        );
        let ledger = node(
            "paragraph",
            "Ledger",
            &["harbor-lights", "arrival", "ledger"],
            Some(arrival.id),
            1,
            serde_json::json!({"word_count": 30, "target_words": 60}),
        );
        let notes = node("book", "Notes", &["notes"], None, 9, serde_json::json!({"system_tag": "notes"}));
        let scratch = node("chapter", "Scratch", &["notes", "scratch"], Some(notes.id), 0, serde_json::json!({}));
        let memo = node(
            "paragraph",
            "Memo",
            &["notes", "scratch", "memo"],
            Some(scratch.id),
            0,
            serde_json::json!({"word_count": 999}),
        );
        vec![book, arrival, quay, ledger, notes, scratch, memo]
    }

    #[test]
    fn single_user_book_is_the_implicit_scope_and_system_books_stay_out() {
        let h = Hierarchy::from_nodes_for_test(harbor());
        let got = render(&h, None, now()).unwrap();
        let quay = got.lines().find(|l| l.starts_with("Quay")).expect("Quay row");
        assert!(quay.contains("First") && quay.contains("120") && quay.contains("120%") && quay.ends_with("2d"), "{quay}");
        let ledger = got.lines().find(|l| l.starts_with("Ledger")).expect("Ledger row");
        assert!(ledger.contains("50%") && ledger.contains('—'), "{ledger}");
        assert!(!got.contains("Memo") && !got.contains("999"), "system-book paragraph leaked:\n{got}");
        assert!(got.contains("paragraphs:    2"), "{got}");
        assert!(got.contains("total words:   150"), "{got}");
        assert!(got.contains("target words:  160 (1/2 paragraphs at-or-above target)"), "{got}");
        assert!(got.contains("    First    1") && got.contains("    —        1"), "{got}");
    }

    #[test]
    fn two_user_books_need_book_name_which_matches_title_or_slug() {
        let mut nodes = harbor();
        let field = node("book", "Field Notes", &["field-notes"], None, 1, serde_json::json!({}));
        let walk = node("chapter", "Walk", &["field-notes", "walk"], Some(field.id), 0, serde_json::json!({}));
        let boots = node(
            "paragraph",
            "Boots",
            &["field-notes", "walk", "boots"],
            Some(walk.id),
            0,
            serde_json::json!({"word_count": 7}),
        );
        nodes.extend([field, walk, boots]);
        let h = Hierarchy::from_nodes_for_test(nodes);

        let err = render(&h, None, now()).unwrap_err().to_string();
        assert!(err.contains("pass --book-name") && err.contains("`Harbor Lights`") && err.contains("`Field Notes`"), "{err}");

        let by_slug = render(&h, Some("field-notes"), now()).unwrap();
        assert!(by_slug.contains("Boots") && !by_slug.contains("Quay"), "{by_slug}");
        assert!(by_slug.contains("total words:   7"), "{by_slug}");
        let by_title = render(&h, Some("harbor lights"), now()).unwrap();
        assert!(by_title.contains("Quay") && !by_title.contains("Boots"), "{by_title}");
        // A scope with no target column never prints the target summary line.
        assert!(!by_slug.contains("target words:"), "{by_slug}");

        let err = render(&h, Some("No Such Book"), now()).unwrap_err().to_string();
        assert!(err.contains("no book matches") && err.contains("`Field Notes`"), "{err}");
    }

    #[test]
    fn a_book_without_paragraphs_says_so() {
        let book = node("book", "Empty", &["empty"], None, 0, serde_json::json!({}));
        let h = Hierarchy::from_nodes_for_test(vec![book]);
        assert_eq!(render(&h, None, now()).unwrap(), "(no paragraphs)\n");
    }

    #[test]
    fn target_percent_clamps_and_titles_truncate() {
        let book = node("book", "B", &["b"], None, 0, serde_json::json!({}));
        let ch = node("chapter", "C", &["b", "c"], Some(book.id), 0, serde_json::json!({}));
        let long = "x".repeat(60);
        let p = node(
            "paragraph",
            &long,
            &["b", "c", "p"],
            Some(ch.id),
            0,
            serde_json::json!({"word_count": 5000, "target_words": 1}),
        );
        let h = Hierarchy::from_nodes_for_test(vec![book, ch, p]);
        let got = render(&h, None, now()).unwrap();
        let row = got.lines().find(|l| l.starts_with("xxxx")).unwrap();
        assert!(row.contains("999%"), "{row}");
        assert!(row.contains('…') && !row.contains(&long), "{row}");
        assert_eq!(humantime_short(59), "59s");
        assert_eq!(humantime_short(3600 * 5), "5h");
    }
}
