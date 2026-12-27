//! 3.24 RESRCH-ANSWER (ANSWER-A) — the fact card and the tree-pane citation
//! glyphs: the paragraph → fact link made readable in the editor.
//!
//! * `open_fact_card` builds `Modal::FactCard` from `manuscript::cited_facts`
//!   plus the provenance file and the Sources `@key` lookup.
//! * `fact_card_handle_key` — `Enter` jumps to the fact, `r` re-cites with the
//!   current fingerprint (clears a LOOP-D stale flag), `u u` uncites, `n`/`p`
//!   page, `↑↓` scroll, `Esc` closes.
//! * `citation_glyph` — `◆` when the paragraph cites a fact (one edge query,
//!   cached in `cited_paragraphs`), `◇` when it carries a checkable claim and
//!   cites nothing (per-paragraph memo keyed by `modified_at`).

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::style::{Color, Modifier, Style};
use uuid::Uuid;

use super::super::modal::{FactCardEntry, Modal};
use super::App;
use crate::research::manuscript as ms;
use crate::store::node::{Node, NodeKind};

/// The memo is dropped past this many paragraphs (a long session over a big
/// project); it refills from the visible rows.
const CLAIM_MEMO_CAP: usize = 4096;

impl App {
    /// Recompute the cited-paragraph set, and drop the claim detector only
    /// when the Glossary / rosters / `world.hjson` it was built from changed.
    /// Runs on every save (autosave included), so it must stay cheap: one edge
    /// query and an in-memory walk. The per-paragraph memo is keyed by
    /// `modified_at` and invalidates itself; clearing it here made every
    /// autosave re-read each visible paragraph on the next frame.
    pub(super) fn refresh_citation_index(&mut self) {
        self.cited_paragraphs = ms::cited_paragraph_ids(&self.store, &self.hierarchy).unwrap_or_default();
        let sig = self.noun_signature();
        let mut ctx = self.claim_ctx.borrow_mut();
        if ctx.as_ref().map(|(s, _)| *s) != Some(sig) {
            *ctx = None;
            self.claim_glyph_cache.borrow_mut().clear();
        }
    }

    /// A hash of what `ClaimContext::build` reads: every node under the
    /// Glossary, Characters and Places books with its `modified_at`, plus the
    /// `world.hjson` size and mtime.
    fn noun_signature(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        let noun_books: Vec<Uuid> = self
            .hierarchy
            .iter()
            .filter(|n| {
                n.kind == NodeKind::Book
                    && matches!(
                        n.system_tag.as_deref(),
                        Some(crate::store::SYSTEM_TAG_GLOSSARY) | Some(crate::store::SYSTEM_TAG_CHARACTERS) | Some(crate::store::SYSTEM_TAG_PLACES)
                    )
            })
            .map(|n| n.id)
            .collect();
        for b in noun_books {
            for id in self.hierarchy.collect_subtree(b) {
                if let Some(n) = self.hierarchy.get(id) {
                    n.id.hash(&mut hasher);
                    n.modified_at.timestamp_micros().hash(&mut hasher);
                }
            }
        }
        if let Ok(meta) = std::fs::metadata(self.layout.root.join("world.hjson")) {
            meta.len().hash(&mut hasher);
            if let Ok(m) = meta.modified() {
                m.hash(&mut hasher);
            }
        }
        hasher.finish()
    }

    /// The tree glyph for a manuscript paragraph, or `None` for a paragraph
    /// that neither cites nor claims (and for system-book and Timeline nodes).
    pub(super) fn citation_glyph(&self, node: &Node) -> Option<(&'static str, Style)> {
        if node.kind != NodeKind::Paragraph {
            return None;
        }
        // A cited paragraph is marked wherever it lives — a dated scene (a
        // paragraph carrying event data) is still prose.
        if self.cited_paragraphs.contains(&node.id) {
            return Some(("◆", Style::default().fg(Color::Cyan)));
        }
        // The claim pass skips system books and the Timeline chapter (its
        // paragraphs are events, not prose — the `/unsupported` rule).
        if self.hierarchy.ancestors(node).iter().any(|a| {
            (a.kind == NodeKind::Book && a.system_tag.is_some())
                || a.system_tag.as_deref() == Some(crate::store::SYSTEM_TAG_BOOK_TIMELINE)
        }) {
            return None;
        }
        let claims = {
            let memo = self.claim_glyph_cache.borrow();
            memo.get(&node.id).filter(|(at, _)| *at == node.modified_at).map(|(_, c)| *c)
        };
        let claims = match claims {
            Some(c) => c,
            None => {
                let text = ms::paragraph_text(&self.store, &self.layout, node).unwrap_or_default();
                let has = {
                    let mut ctx = self.claim_ctx.borrow_mut();
                    let (_, ctx) = ctx.get_or_insert_with(|| {
                        (self.noun_signature(), ms::ClaimContext::build(&self.store, &self.layout, &self.hierarchy, &self.cfg))
                    });
                    !ms::claims_in(&text, ctx).is_empty()
                };
                let mut memo = self.claim_glyph_cache.borrow_mut();
                if memo.len() >= CLAIM_MEMO_CAP {
                    memo.clear();
                }
                memo.insert(node.id, (node.modified_at, has));
                has
            }
        };
        claims.then_some(("◇", Style::default().fg(Color::DarkGray).add_modifier(Modifier::DIM)))
    }

    /// Build and open the card for `paragraph`, selecting `select` when it is
    /// among the cited facts. Says so and stays closed when nothing is cited.
    pub(super) fn open_fact_card(&mut self, paragraph: Uuid, select: Option<Uuid>) {
        let cited = match ms::cited_facts(&self.store, &self.hierarchy, paragraph) {
            Ok(v) => v,
            Err(e) => {
                self.status = format!("fact card: {e}");
                return;
            }
        };
        let prov = crate::research::provenance::Provenance::load(&self.layout);
        let cited_ids: std::collections::HashSet<Uuid> = cited.iter().map(|c| c.fact).collect();
        // 3.27 RS-M — the papers already shown through a cited fact.
        let mut papers_seen: Vec<(Option<String>, Option<String>)> = Vec::new();
        let mut entries = Vec::with_capacity(cited.len());
        for c in &cited {
            let node = self.hierarchy.get(c.fact);
            let path = node.map(|n| self.hierarchy.slug_path(n)).unwrap_or_else(|| c.fact.to_string());
            let body = node
                .and_then(|n| ms::paragraph_text(&self.store, &self.layout, n))
                .unwrap_or_else(|| "(the fact's text could not be read)".to_string());
            let rec = prov.for_node(&c.fact.to_string());
            let provenance = rec.map(|r| r.summary()).unwrap_or_else(|| "manual (typed in the Facts book)".to_string());
            let source_key = rec.and_then(|r| ms::source_key_for_detail(&self.store, &self.hierarchy, &r.detail));
            let paper = rec.and_then(|r| ms::source_matchers(&r.detail));
            let paper_claims = match &paper {
                Some(p) => {
                    let claims = crate::research::claims::claims_of_paper(&prov, &self.store, &self.layout, &self.hierarchy, p, &cited_ids);
                    papers_seen.push(p.clone());
                    claims.into_iter().map(|(_, l)| l).collect()
                }
                None => Vec::new(),
            };
            entries.push(FactCardEntry {
                fact: c.fact,
                path,
                body,
                provenance,
                source_key,
                via: c.via.clone(),
                stale_since: c.stale_since.clone(),
                paper_claims,
                typed_only: false,
            });
        }
        // 3.27 RS-M — a paper cited by a typed `@key` whose claims `/claims`
        // read: listed too, so the sentence can be read against the paper.
        let text = self
            .hierarchy
            .get(paragraph)
            .and_then(|n| ms::paragraph_text(&self.store, &self.layout, n))
            .unwrap_or_default();
        let keys = crate::sources::extract_cite_keys(&text);
        if !keys.is_empty() {
            let bib = crate::export::bundle::collect_bib_entries(&self.layout, &self.hierarchy);
            for key in keys {
                let Some(e) = bib.iter().find(|e| e.key == key) else { continue };
                let Some(doi) = e.doi.as_deref().map(|d| d.trim().trim_start_matches("https://doi.org/").to_lowercase()).filter(|d| !d.is_empty()) else {
                    continue;
                };
                let p = (Some(doi.clone()), None);
                if papers_seen.contains(&p) {
                    continue;
                }
                let claims = crate::research::claims::claims_of_paper(&prov, &self.store, &self.layout, &self.hierarchy, &p, &cited_ids);
                let Some((first, _)) = claims.first().cloned() else { continue };
                papers_seen.push(p);
                let year = if e.year.is_empty() { String::new() } else { format!(" ({})", e.year) };
                entries.push(FactCardEntry {
                    fact: first,
                    path: format!("@{key}"),
                    body: format!("{}{year}\n\nCited by a typed `@{key}`. `/claims` read {} claim(s) from it — Enter opens the first.", e.title, claims.len()),
                    provenance: format!("typed @key · doi:{doi}"),
                    source_key: Some(key.clone()),
                    via: "@key".into(),
                    stale_since: None,
                    paper_claims: claims.into_iter().map(|(_, l)| l).collect(),
                    typed_only: true,
                });
            }
        }
        if entries.is_empty() {
            self.status = "no facts behind this paragraph — Ctrl+V @ then Tab to cite one".into();
            return;
        }
        let index = select.and_then(|f| entries.iter().position(|e| e.fact == f)).unwrap_or(0);
        let n = entries.len();
        self.modal = Modal::FactCard { paragraph, entries, index, scroll: 0, confirm_uncite: false };
        self.status = format!(
            "fact card {}/{n} · Enter jump · r re-cite · u uncite · n/p next/prev · Esc",
            index + 1
        );
    }

    /// The citing paragraph's current fingerprint: the editor buffer when it is
    /// the open document, else the stored body.
    fn fingerprint_for(&self, paragraph: Uuid) -> Option<u64> {
        if let Some(d) = self.opened.as_ref().filter(|d| d.id == paragraph) {
            return Some(ms::fingerprint_lines(d.textarea.lines().iter().map(|s| s.as_str())));
        }
        let node = self.hierarchy.get(paragraph)?;
        ms::paragraph_text(&self.store, &self.layout, node).map(|t| ms::fingerprint_body(&t))
    }

    pub(super) fn fact_card_handle_key(&mut self, key: KeyEvent) {
        let (paragraph, n, index, confirm) = match &self.modal {
            Modal::FactCard { paragraph, entries, index, confirm_uncite, .. } => (*paragraph, entries.len(), *index, *confirm_uncite),
            _ => return,
        };
        let current_fact = match &self.modal {
            Modal::FactCard { entries, .. } => entries.get(index).map(|e| (e.fact, e.path.clone(), e.via.clone())),
            _ => None,
        };
        let typed_only = match &self.modal {
            Modal::FactCard { entries, .. } => entries.get(index).is_some_and(|e| e.typed_only),
            _ => false,
        };
        if typed_only && matches!(key.code, KeyCode::Char('r') | KeyCode::Char('u')) {
            self.status = "a typed @key — no fact link to re-cite or uncite".into();
            return;
        }
        match key.code {
            KeyCode::Esc => {
                self.modal = Modal::None;
                self.status = "fact card closed".into();
                return;
            }
            KeyCode::Up => self.fact_card_scroll(|s| s.saturating_sub(1)),
            KeyCode::Down => self.fact_card_scroll(|s| s + 1),
            KeyCode::PageUp => self.fact_card_scroll(|s| s.saturating_sub(8)),
            KeyCode::PageDown => self.fact_card_scroll(|s| s + 8),
            KeyCode::Home => self.fact_card_scroll(|_| 0),
            KeyCode::Char('n') | KeyCode::Right | KeyCode::Tab if n > 1 => {
                self.fact_card_select((index + 1) % n);
            }
            KeyCode::Char('p') | KeyCode::Left | KeyCode::BackTab if n > 1 => {
                self.fact_card_select((index + n - 1) % n);
            }
            KeyCode::Enter => {
                let Some((fact, path, _)) = current_fact else { return };
                self.modal = Modal::None;
                match self.open_paragraph_by_uuid(fact) {
                    Ok(()) => self.status = format!("opened ◆ {path}"),
                    Err(e) => self.status = format!("jump to fact: {e}"),
                }
                return;
            }
            KeyCode::Char('r') => {
                let Some((fact, path, via)) = current_fact else { return };
                let Some(fp) = self.fingerprint_for(paragraph) else {
                    self.status = "re-cite: the paragraph's text could not be read".into();
                    return;
                };
                let via = if via.is_empty() { ms::VIA_PICKER.to_string() } else { via };
                match ms::cite(&self.store, paragraph, fact, fp, &via) {
                    Ok(_) => {
                        if let Modal::FactCard { entries, .. } = &mut self.modal {
                            if let Some(e) = entries.get_mut(index) {
                                e.stale_since = None;
                            }
                        }
                        self.refresh_citation_index();
                        let short: String = path.chars().take(48).collect();
                        self.status = format!("re-cited ◆ {short} — fingerprint refreshed, flag cleared");
                    }
                    Err(e) => self.status = format!("re-cite failed: {e}"),
                }
            }
            KeyCode::Char('u') => {
                let Some((fact, path, _)) = current_fact else { return };
                if !confirm {
                    if let Modal::FactCard { confirm_uncite, .. } = &mut self.modal {
                        *confirm_uncite = true;
                    }
                    let short: String = path.chars().take(48).collect();
                    self.status = format!("uncite ◆ {short}? press u again to confirm · any other key cancels");
                    return;
                }
                match ms::uncite(&self.store, paragraph, fact) {
                    Ok(_) => {
                        let left = if let Modal::FactCard { entries, index: idx, scroll, confirm_uncite, .. } = &mut self.modal {
                            entries.remove(index);
                            *confirm_uncite = false;
                            *scroll = 0;
                            if *idx >= entries.len() {
                                *idx = entries.len().saturating_sub(1);
                            }
                            entries.len()
                        } else {
                            0
                        };
                        if self.opened.as_ref().map(|d| d.id) == Some(paragraph) {
                            self.cited_count_cache = ms::cited_count(&self.store, &self.hierarchy, paragraph);
                        }
                        self.refresh_citation_index();
                        let short: String = path.chars().take(48).collect();
                        if left == 0 {
                            self.modal = Modal::None;
                            self.status = format!("uncited ◆ {short} — nothing left behind this paragraph");
                        } else {
                            self.status = format!("uncited ◆ {short} — {left} fact{} left", if left == 1 { "" } else { "s" });
                        }
                    }
                    Err(e) => self.status = format!("uncite failed: {e}"),
                }
                return;
            }
            _ => {}
        }
        // Any key other than the second `u` cancels a pending uncite.
        if confirm && key.code != KeyCode::Char('u') {
            if let Modal::FactCard { confirm_uncite, .. } = &mut self.modal {
                *confirm_uncite = false;
            }
            if !matches!(key.code, KeyCode::Char('r') | KeyCode::Char('n') | KeyCode::Char('p')) {
                self.status = "uncite cancelled".into();
            }
        }
    }

    /// Scroll the card, clamped to the entry's text so a run of `Down` past
    /// the end does not have to be undone before `Up` moves again.
    fn fact_card_scroll(&mut self, f: impl FnOnce(usize) -> usize) {
        if let Modal::FactCard { scroll, entries, index, .. } = &mut self.modal {
            let max = entries.get(*index).map(|e| e.body.lines().count() + 8).unwrap_or(0);
            *scroll = f(*scroll).min(max);
        }
    }

    fn fact_card_select(&mut self, new_index: usize) {
        let (n, path) = if let Modal::FactCard { entries, index, scroll, confirm_uncite, .. } = &mut self.modal {
            *index = new_index;
            *scroll = 0;
            *confirm_uncite = false;
            (entries.len(), entries.get(new_index).map(|e| e.path.clone()).unwrap_or_default())
        } else {
            return;
        };
        self.status = format!("fact card {}/{n} · {path}", new_index + 1);
    }
}
