//! `inkhaven event …` subcommands (1.2.6+).
//!
//! Phase 1 of the timeline feature exposes three operations:
//!
//!   * `event add` — create a new event paragraph under the
//!     book's auto-created Timeline chapter.
//!   * `event list` — chronological listing across the project
//!     (filterable by book / track).
//!   * `event show` — print event details + linked
//!     paragraphs for one slug-path.
//!
//! 3.22 adds `event set` — change an event's start, end,
//! precision or track in place (the editor's status bar has
//! pointed here for timing edits since 1.2.6).
//!
//! All of them early-out with a clear error when
//! `timeline.enabled = false` in HJSON so users don't
//! accidentally seed events into a project that hasn't opted
//! in.

use std::path::Path;

use anyhow::{anyhow, Result};

use crate::cli::EventCommand;
use crate::config::Config;
use crate::project::ProjectLayout;
use crate::store::hierarchy::Hierarchy;
use crate::store::node::{EventData, Node, NodeKind};
use crate::store::{reconcile_event_orphan_tag, InsertPosition, Store};
use crate::timeline::{Calendar, Precision};

pub fn run(project: &Path, cmd: EventCommand) -> Result<()> {
    let layout = ProjectLayout::new(project);
    layout.require_initialized()?;
    let cfg = Config::load_layered(&layout.config_path())?;
    if !cfg.timeline.enabled {
        return Err(anyhow!(
            "`inkhaven event` requires `timeline.enabled: true` in inkhaven.hjson"
        ));
    }
    let store = Store::open(layout.clone(), &cfg)?;
    let calendar = Calendar::from_config(cfg.timeline.calendar.clone());

    match cmd {
        EventCommand::Add {
            title,
            start,
            end,
            precision,
            track,
            book_name,
        } => add(&cfg, &store, &calendar, &title, &start, end.as_deref(), precision.as_deref(), track.as_deref(), book_name.as_deref()),
        EventCommand::List { book_name, track } => {
            list(&store, &calendar, book_name.as_deref(), track.as_deref())
        }
        EventCommand::Show { path } => show(&store, &calendar, &path),
        EventCommand::Set {
            path,
            start,
            end,
            clear_end,
            precision,
            track,
            clear_track,
        } => {
            let changes = SetChanges {
                start: start.as_deref(),
                end: end.as_deref(),
                clear_end,
                precision: precision.as_deref(),
                track: track.as_deref(),
                clear_track,
            };
            set(&store, &calendar, &path, &changes)
        }
        EventCommand::Critique {
            track,
            book_name,
            legacy,
            migration_check,
            diff,
            no_elaborate,
            force,
        } => crate::cli::event_critique::run(
            &cfg,
            &store,
            &calendar,
            track.as_deref(),
            book_name.as_deref(),
            legacy,
            migration_check,
            diff,
            no_elaborate,
            force,
        ),
        EventCommand::LinkCharacter { path, name } => {
            link_entity(&store, &path, &name, false)
        }
        EventCommand::LinkPlace { path, name } => link_entity(&store, &path, &name, true),
    }
}

/// Resolve an event paragraph by its slug-path (as printed by `event show` /
/// `inkhaven list`). Errors if the path is unknown or not an event.
fn resolve_event_node(hierarchy: &Hierarchy, path: &str) -> Result<Node> {
    let needle = path.trim().trim_matches('/');
    let node = hierarchy
        .flatten()
        .into_iter()
        .find_map(|(n, _)| {
            let mut parts: Vec<&str> = n.path.iter().map(String::as_str).collect();
            parts.push(n.slug.as_str());
            if parts.join("/").eq_ignore_ascii_case(needle) {
                Some(n.clone())
            } else {
                None
            }
        })
        .ok_or_else(|| anyhow!("no node at `{path}`"))?;
    if node.event.is_none() {
        return Err(anyhow!("`{path}` is not an event (no event metadata attached)"));
    }
    Ok(node)
}

/// Find an entry (case-insensitive title match) under a system book.
fn resolve_entity(
    hierarchy: &Hierarchy,
    system_tag: &str,
    label: &str,
    name: &str,
) -> Result<(uuid::Uuid, String)> {
    let root = hierarchy
        .iter()
        .find(|n| n.system_tag.as_deref() == Some(system_tag))
        .ok_or_else(|| anyhow!("this project has no {label} book"))?;
    let needle = name.trim();
    let mut stack: Vec<uuid::Uuid> =
        hierarchy.children_of(Some(root.id)).iter().map(|n| n.id).collect();
    while let Some(id) = stack.pop() {
        let Some(n) = hierarchy.get(id) else { continue };
        if matches!(n.kind, NodeKind::Paragraph) && n.title.trim().eq_ignore_ascii_case(needle) {
            return Ok((n.id, n.title.clone()));
        }
        stack.extend(hierarchy.children_of(Some(id)).iter().map(|n| n.id));
    }
    Err(anyhow!("no entry titled `{name}` under the {label} book"))
}

/// Attach an explicit Character/Place participant to an event. These explicit
/// lists are what KEN's presence grants read (the advisory co-location check
/// additionally derives participants from linked scenes).
fn link_entity(store: &Store, path: &str, name: &str, is_place: bool) -> Result<()> {
    let hierarchy = Hierarchy::load(store)?;
    let mut node = resolve_event_node(&hierarchy, path)?;
    let (system_tag, label, kind) = if is_place {
        (crate::store::SYSTEM_TAG_PLACES, "Places", "place")
    } else {
        (crate::store::SYSTEM_TAG_CHARACTERS, "Characters", "character")
    };
    let (entity_id, entity_title) = resolve_entity(&hierarchy, system_tag, label, name)?;

    let already = node
        .event
        .as_ref()
        .map(|ev| {
            let list = if is_place { &ev.places } else { &ev.characters };
            list.contains(&entity_id)
        })
        .unwrap_or(false);
    if already {
        println!("`{entity_title}` is already linked to `{}`.", node.title);
        return Ok(());
    }
    if let Some(ev) = node.event.as_mut() {
        if is_place {
            ev.places.push(entity_id);
        } else {
            ev.characters.push(entity_id);
        }
    }
    reconcile_event_orphan_tag(&mut node);
    node.modified_at = chrono::Utc::now();
    store
        .raw()
        .update_metadata(node.id, node.to_json())
        .map_err(|e| anyhow!("stamp event metadata: {e}"))?;
    store.sync()?;
    println!("linked {kind} `{entity_title}` to event `{}`.", node.title);
    Ok(())
}

/// What `add_event` created, for the caller's own message.
pub(crate) struct AddedEvent {
    pub id: uuid::Uuid,
    pub title: String,
    pub book: String,
    pub start: String,
    pub end: Option<String>,
    pub precision: String,
}

#[allow(clippy::too_many_arguments)]
fn add(
    cfg: &Config,
    store: &Store,
    calendar: &Calendar,
    title: &str,
    start: &str,
    end: Option<&str>,
    precision_override: Option<&str>,
    track: Option<&str>,
    book_name: Option<&str>,
) -> Result<()> {
    let added = add_event(cfg, store, calendar, title, start, end, precision_override, track, book_name)?;
    let end_label = added.end.as_deref().map(|e| format!(" → {e}")).unwrap_or_default();
    println!(
        "event `{}` added under `{}` at {}{end_label} (precision {})",
        added.title, added.book, added.start, added.precision
    );
    Ok(())
}

/// Create an event paragraph in `book_name`'s Timeline chapter (the one user
/// book when `None`), stamp its `EventData`, sync, and fire
/// `hook.on_event_added`. The shared path of `inkhaven event add` and the
/// research assistant's `/event` (3.23 RESRCH-LOOP E).
#[allow(clippy::too_many_arguments)]
pub(crate) fn add_event(
    cfg: &Config,
    store: &Store,
    calendar: &Calendar,
    title: &str,
    start: &str,
    end: Option<&str>,
    precision_override: Option<&str>,
    track: Option<&str>,
    book_name: Option<&str>,
) -> Result<AddedEvent> {
    let (start_point, inferred_prec) = calendar
        .parse(start)
        .map_err(|e| anyhow!("--start: {e}"))?;
    let end_point = match end {
        Some(s) => Some(
            calendar
                .parse(s)
                .map_err(|e| anyhow!("--end: {e}"))?
                .0
                .ticks(),
        ),
        None => None,
    };
    let precision = match precision_override {
        Some(s) => Precision::from_str(s)
            .ok_or_else(|| anyhow!("--precision: unknown precision `{s}`"))?,
        None => inferred_prec,
    };
    if let Some(end_t) = end_point {
        if end_t < start_point.ticks() {
            return Err(anyhow!(
                "--end ({end_t}) is before --start ({}) — events can't run backwards",
                start_point.ticks(),
            ));
        }
    }

    let hierarchy = Hierarchy::load(store)?;
    let book = crate::cli::resolve_user_book(&hierarchy, book_name, "event")
        .map_err(|m| anyhow!(m))?;
    let timeline_chapter_id = store.ensure_timeline_chapter(cfg, book.id)?;

    // Reload hierarchy so the freshly-created Timeline
    // chapter (if it didn't already exist) is visible.
    let hierarchy = Hierarchy::load(store)?;
    let timeline_chapter = hierarchy
        .get(timeline_chapter_id)
        .cloned()
        .ok_or_else(|| anyhow!("Timeline chapter went missing right after creation"))?;

    let mut node = store.create_node(
        cfg,
        &hierarchy,
        NodeKind::Paragraph,
        title,
        Some(&timeline_chapter),
        None,
        InsertPosition::End,
    )?;
    node.event = Some(EventData {
        start_ticks: start_point.ticks(),
        end_ticks: end_point,
        precision,
        characters: Vec::new(),
        places: Vec::new(),
        track: track.map(str::to_owned),
    });
    reconcile_event_orphan_tag(&mut node);
    node.modified_at = chrono::Utc::now();
    store
        .raw()
        .update_metadata(node.id, node.to_json())
        .map_err(|e| anyhow!("stamp event metadata: {e}"))?;
    store.sync()?;

    // 1.2.6+ Phase 4 — fire `hook.on_event_added` so Bund
    // scripts can react (timeline-aware indexing, automated
    // critique, etc.).
    crate::scripting::hooks::fire(
        "hook.on_event_added",
        vec![rust_dynamic::value::Value::from_string(
            node.id.to_string(),
        )],
    );

    Ok(AddedEvent {
        id: node.id,
        title: title.to_string(),
        book: book.title.clone(),
        start: calendar.format(start_point, precision),
        end: end_point.map(|t| calendar.format(crate::timeline::TimelinePoint::from_ticks(t), precision)),
        precision: precision.as_str().to_string(),
    })
}

fn list(
    store: &Store,
    calendar: &Calendar,
    book_filter: Option<&str>,
    track_filter: Option<&str>,
) -> Result<()> {
    let hierarchy = Hierarchy::load(store)?;
    let book_filter_id = match book_filter {
        Some(name) => Some(
            crate::cli::resolve_user_book(&hierarchy, Some(name), "event")
                .map_err(|m| anyhow!(m))?
                .id,
        ),
        None => None,
    };
    let mut rows: Vec<(&Node, &EventData)> = hierarchy
        .flatten()
        .into_iter()
        .filter_map(|(n, _)| n.event.as_ref().map(|e| (n, e)))
        .collect();
    if let Some(id) = book_filter_id {
        rows.retain(|(n, _)| {
            // Walk up the parent chain until we hit a Book.
            let mut cur = *n;
            loop {
                if cur.kind == NodeKind::Book {
                    return cur.id == id;
                }
                let Some(parent_id) = cur.parent_id else {
                    return false;
                };
                match hierarchy.get(parent_id) {
                    Some(p) => cur = p,
                    None => return false,
                }
            }
        });
    }
    if let Some(track) = track_filter {
        rows.retain(|(_, ev)| {
            ev.track
                .as_deref()
                .map(|t| t.eq_ignore_ascii_case(track))
                .unwrap_or(false)
        });
    }
    rows.sort_by_key(|(_, ev)| ev.start_ticks);

    if rows.is_empty() {
        eprintln!("(no events match)");
        return Ok(());
    }
    for (n, ev) in &rows {
        let start = calendar.format(
            crate::timeline::TimelinePoint::from_ticks(ev.start_ticks),
            ev.precision,
        );
        let glyph = if ev.end_ticks.is_some() {
            "─"
        } else if n.tags.iter().any(|t| t == "orphan") {
            "◌"
        } else {
            "●"
        };
        let track = ev.track.as_deref().unwrap_or("—");
        let mut path_parts: Vec<&str> =
            n.path.iter().map(String::as_str).collect();
        path_parts.push(n.slug.as_str());
        println!(
            "  {start:>14} {glyph}  {title:<40}  track={track}  path={path}",
            start = start,
            glyph = glyph,
            title = n.title,
            track = track,
            path = path_parts.join("/"),
        );
    }
    Ok(())
}

/// The options `event set` accepts; `None` / `false` means "keep".
pub struct SetChanges<'a> {
    pub start: Option<&'a str>,
    pub end: Option<&'a str>,
    pub clear_end: bool,
    pub precision: Option<&'a str>,
    pub track: Option<&'a str>,
    pub clear_track: bool,
}

impl SetChanges<'_> {
    fn is_empty(&self) -> bool {
        self.start.is_none()
            && self.end.is_none()
            && !self.clear_end
            && self.precision.is_none()
            && self.track.is_none()
            && !self.clear_track
    }
}

/// Apply `changes` to an existing event's metadata. Pure over the
/// `EventData` so the rules are testable: a new start without an
/// explicit precision re-infers it from the start's shape (as `add`
/// does); the end may never precede the start; `clear_*` wins over
/// the matching value because clap already refuses both together.
pub(crate) fn apply_set(
    calendar: &Calendar,
    event: &mut EventData,
    changes: &SetChanges<'_>,
) -> Result<()> {
    if changes.is_empty() {
        return Err(anyhow!(
            "event set: nothing to change — pass --start, --end, --clear-end, --precision, --track or --clear-track"
        ));
    }
    if let Some(s) = changes.start {
        let (point, inferred) = calendar.parse(s).map_err(|e| anyhow!("--start: {e}"))?;
        event.start_ticks = point.ticks();
        if changes.precision.is_none() {
            event.precision = inferred;
        }
    }
    if changes.clear_end {
        event.end_ticks = None;
    } else if let Some(s) = changes.end {
        let (point, _) = calendar.parse(s).map_err(|e| anyhow!("--end: {e}"))?;
        event.end_ticks = Some(point.ticks());
    }
    if let Some(p) = changes.precision {
        event.precision =
            Precision::from_str(p).ok_or_else(|| anyhow!("--precision: unknown precision `{p}`"))?;
    }
    if changes.clear_track {
        event.track = None;
    } else if let Some(t) = changes.track {
        let t = t.trim();
        if t.is_empty() {
            return Err(anyhow!("--track: empty label — use --clear-track to drop it"));
        }
        event.track = Some(t.to_owned());
    }
    if let Some(end_t) = event.end_ticks {
        if end_t < event.start_ticks {
            return Err(anyhow!(
                "end ({end_t}) is before start ({}) — events can't run backwards",
                event.start_ticks,
            ));
        }
    }
    Ok(())
}

/// `inkhaven event set <path> …` — see [`apply_set`] for the rules.
fn set(store: &Store, calendar: &Calendar, path: &str, changes: &SetChanges<'_>) -> Result<()> {
    let hierarchy = Hierarchy::load(store)?;
    let mut node = resolve_event_node(&hierarchy, path)?;
    let mut event = node.event.clone().expect("resolve_event_node guarantees event metadata");
    apply_set(calendar, &mut event, changes)?;
    node.event = Some(event);
    reconcile_event_orphan_tag(&mut node);
    node.modified_at = chrono::Utc::now();
    store
        .raw()
        .update_metadata(node.id, node.to_json())
        .map_err(|e| anyhow!("stamp event metadata: {e}"))?;
    store.sync()?;
    println!("event `{}` updated", node.title);
    show(store, calendar, path)
}

fn show(store: &Store, calendar: &Calendar, path: &str) -> Result<()> {
    let hierarchy = Hierarchy::load(store)?;
    let needle = path.trim().trim_matches('/');
    let target = hierarchy.flatten().into_iter().find_map(|(n, _)| {
        let mut parts: Vec<&str> = n.path.iter().map(String::as_str).collect();
        parts.push(n.slug.as_str());
        let joined = parts.join("/");
        if joined.eq_ignore_ascii_case(needle) {
            Some(n.clone())
        } else {
            None
        }
    });
    let node = target.ok_or_else(|| anyhow!("no node at `{path}`"))?;
    let event = node.event.as_ref().ok_or_else(|| {
        anyhow!("`{path}` is not an event (no event metadata attached)")
    })?;
    let start_p = crate::timeline::TimelinePoint::from_ticks(event.start_ticks);
    println!("title:      {}", node.title);
    println!("slug:       {}", node.slug);
    println!("start:      {}", calendar.format(start_p, event.precision));
    if let Some(end_ticks) = event.end_ticks {
        let end_p = crate::timeline::TimelinePoint::from_ticks(end_ticks);
        println!("end:        {}", calendar.format(end_p, event.precision));
    } else {
        println!("end:        — (instant)");
    }
    println!("precision:  {}", event.precision.as_str());
    println!(
        "track:      {}",
        event.track.as_deref().unwrap_or("(default)")
    );
    println!("characters: {}", event.characters.len());
    println!("places:     {}", event.places.len());
    println!("paragraphs: {}", node.linked_paragraphs.len());
    if !node.tags.is_empty() {
        println!("tags:       {}", node.tags.join(", "));
    }
    Ok(())
}


#[cfg(test)]
mod tests {
    use super::*;

    fn cal() -> Calendar {
        Calendar::from_config(crate::timeline::calendar::CalendarConfig {
            preset: "gregorian".into(),
            ..Default::default()
        })
    }

    fn storm() -> EventData {
        let (start, prec) = cal().parse("2026.3.10").unwrap();
        EventData {
            start_ticks: start.ticks(),
            end_ticks: None,
            precision: prec,
            characters: vec![],
            places: vec![],
            track: Some("main".into()),
        }
    }

    fn none() -> SetChanges<'static> {
        SetChanges { start: None, end: None, clear_end: false, precision: None, track: None, clear_track: false }
    }

    #[test]
    fn nothing_to_change_is_refused() {
        let mut ev = storm();
        let err = apply_set(&cal(), &mut ev, &none()).unwrap_err().to_string();
        assert!(err.contains("nothing to change"), "{err}");
    }

    #[test]
    fn end_and_track_change_and_clear() {
        let c = cal();
        let mut ev = storm();
        apply_set(&c, &mut ev, &SetChanges { end: Some("2026.3.12"), track: Some("  side "), ..none() }).unwrap();
        assert_eq!(ev.end_ticks, Some(c.parse("2026.3.12").unwrap().0.ticks()));
        assert_eq!(ev.track.as_deref(), Some("side"));
        apply_set(&c, &mut ev, &SetChanges { clear_end: true, clear_track: true, ..none() }).unwrap();
        assert_eq!(ev.end_ticks, None);
        assert_eq!(ev.track, None);
        let err = apply_set(&c, &mut ev, &SetChanges { track: Some("   "), ..none() }).unwrap_err().to_string();
        assert!(err.contains("--clear-track"), "{err}");
    }

    #[test]
    fn a_new_start_reinfers_precision_unless_given() {
        let c = cal();
        let mut ev = storm();
        assert_eq!(ev.precision, Precision::Day);
        apply_set(&c, &mut ev, &SetChanges { start: Some("2026.4"), ..none() }).unwrap();
        assert_eq!(ev.precision, Precision::Month);
        apply_set(&c, &mut ev, &SetChanges { start: Some("2026.4.2"), precision: Some("week"), ..none() }).unwrap();
        assert_eq!(ev.precision, Precision::Week);
        let err = apply_set(&c, &mut ev, &SetChanges { precision: Some("fortnight"), ..none() }).unwrap_err().to_string();
        assert!(err.contains("unknown precision"), "{err}");
    }

    #[test]
    fn the_end_may_not_precede_the_start() {
        let c = cal();
        let mut ev = storm();
        let err = apply_set(&c, &mut ev, &SetChanges { end: Some("2026.3.1"), ..none() }).unwrap_err().to_string();
        assert!(err.contains("before start"), "{err}");
        // Moving the start past an existing end is refused too.
        apply_set(&c, &mut ev, &SetChanges { end: Some("2026.3.12"), ..none() }).unwrap();
        let err = apply_set(&c, &mut ev, &SetChanges { start: Some("2026.3.20"), ..none() }).unwrap_err().to_string();
        assert!(err.contains("before start"), "{err}");
        let err = apply_set(&c, &mut ev, &SetChanges { start: Some("not a date"), ..none() }).unwrap_err().to_string();
        assert!(err.starts_with("--start:"), "{err}");
    }
}
