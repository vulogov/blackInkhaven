//! RESRCH-1 — the Research Assistant application state + event loop.
//!
//! R-P1 — a synchronous crossterm `poll()`/`read()` loop (the writing TUI's
//! pattern), focus cycling, the hints toggle, and `q` / `Ctrl+C` exit. The
//! panes are placeholders; later phases fill them (Facts tree R-P4, chat R-P6,
//! query prompt R-P5) and add the streaming receiver drained per tick (R-P7).

use anyhow::{Context, Result};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::Terminal;
use ratatui::backend::Backend;

use crate::config::Config;
use crate::project::ProjectLayout;
use crate::store::Store;
use crate::store::hierarchy::Hierarchy;

use tokio::sync::mpsc;
use tui_textarea::TextArea;
use uuid::Uuid;

use crate::ai::stream::{ChatTurn as AiTurn, StreamMsg, spawn_chat_stream};

use super::Focus;
use super::chat::ChatTurn;
use super::extract::{self, TargetBook};
use super::facts_tree::FactsTree;
use super::llm;
use super::anachronism;
use super::drift;
use super::upgrade;
use super::render;
use super::thread::{self, ResearchThread, ResearchTurn, TurnKind};
use crate::tui::theme::Theme;

/// G7 — the inline manual fact-entry overlay: title first, then body.
pub(super) struct ManualEntry {
    pub stage: ManualStage,
    pub title: String,
    pub body: String,
}

#[derive(PartialEq, Eq)]
pub(super) enum ManualStage {
    Title,
    Body,
}

/// RESRCH-2.1 — provenance metadata carried from extraction through to insert.
#[derive(Clone, Default)]
pub(super) struct ProvMeta {
    pub origin: String, // model | manual | promoted
    pub query: String,  // the source research query (for `model`)
    pub detail: String, // the notes path (for `promoted`)
    /// READ-B — the page(s) of a one-paper full-text answer (`p. 12`).
    pub locus: String,
    /// READ-B — the section those passages share (`3.2`).
    pub section: String,
}

/// R-P10/R-P11 — an in-flight extraction stream feeding the confirmation overlay.
pub(super) struct ExtractState {
    rx: mpsc::UnboundedReceiver<StreamMsg>,
    buf: String,
    book: TargetBook,
    book_id: Uuid,
    target: Option<Uuid>,
    command: String,
    prov: ProvMeta,
    /// R2-E — index of the transient streaming preview turn (the extraction's
    /// tokens render live, dim); removed when the confirmation overlay opens.
    preview_idx: Option<usize>,
}

/// G1/G2 — the editable insertion confirmation overlay.
pub(super) struct ConfirmationState {
    pub title: TextArea<'static>,
    pub body: TextArea<'static>,
    pub book: TargetBook,
    pub book_id: Uuid,
    pub target: Option<Uuid>,
    pub field: ConfirmField,
    pub command: String,
    pub prov: ProvMeta,
    /// RESRCH-2.1 (T-P4) — a near-duplicate warning that must be confirmed twice.
    pub dup_warning: Option<String>,
    /// UX-P4 — the near-duplicate fact's body, shown beside the pending fact.
    pub dup_body: Option<String>,
    /// R2-C (WC-P3) — the pre-commit fact-check verdict for a web fact (set once);
    /// a non-ACCURATE verdict requires a second confirm.
    pub fc_checked: bool,
    pub fc_verdict: Option<String>,
    /// UX-P4 — the full multi-line verdict text (per-source triangulation lines /
    /// the fact-check reason), rendered in the overlay evidence panel.
    pub fc_detail: Option<String>,
}

#[derive(PartialEq, Eq, Clone, Copy)]
pub(super) enum ConfirmField {
    Title,
    Body,
}

/// G8 — chat search state.
pub(super) struct ChatSearch {
    pub query: String,
    pub current: usize,
}

/// Tree-edit single-line input overlay (rename / add chapter / add subchapter).
pub(super) struct TreeInput {
    pub kind: TreeInputKind,
    pub buf: String,
    /// For rename: the node being renamed. For add: the parent to create under.
    pub target: Uuid,
}

#[derive(PartialEq, Eq, Clone, Copy)]
pub(super) enum TreeInputKind {
    Rename,
    NewChapter,
    NewSubchapter,
}

/// Tree clipboard mode (copy keeps the source; move relocates it).
#[derive(PartialEq, Eq, Clone, Copy)]
pub(super) enum ClipMode {
    Copy,
    Move,
}

impl TreeInputKind {
    pub(super) fn label(self) -> &'static str {
        match self {
            TreeInputKind::Rename => "Rename",
            TreeInputKind::NewChapter => "New chapter",
            TreeInputKind::NewSubchapter => "New subchapter",
        }
    }
}

/// `/web` (R2-C) — an in-flight web search; on completion the results either
/// ground an LLM chat answer (`ingest=false`) or are embedded as research
/// sources (`ingest=true`).
pub(super) struct WebState {
    rx: mpsc::UnboundedReceiver<std::result::Result<Vec<super::web::WebResult>, String>>,
    ingest: bool,
    query: String,
}

/// R3-A — an in-flight `/wikidata` fetch (async task → single-result channel).
pub(super) struct WikidataState {
    rx: mpsc::UnboundedReceiver<std::result::Result<super::wikidata::WdEntity, String>>,
    query: String,
}

/// RESRCH-6-lite — an in-flight `/geonames` place lookup.
pub(super) struct GeonamesState {
    rx: mpsc::UnboundedReceiver<std::result::Result<super::geonames::GeoPlace, String>>,
    query: String,
}

/// RESRCH-5 (R5-F) — an in-flight `/deadsources` sweep. `checked` is the number
/// of sources examined, for the summary line.
/// 3.27 RS-L — an in-flight `/sources health` lookup.
pub(super) struct HealthState {
    rx: mpsc::UnboundedReceiver<anyhow::Result<super::health::Found>>,
    refresh: bool,
    preview_idx: usize,
}

pub(super) struct DeadLinksState {
    rx: mpsc::UnboundedReceiver<std::result::Result<Vec<super::deadlinks::DeadLink>, String>>,
    checked: usize,
}

/// RESRCH-GUTENBERG — an in-flight `/gutenberg` search + text fetch. Carries the
/// optional `--chapter` selector (PG-P4) through to ingestion.
type GutenbergFetch = (super::gutenberg::GutenbergBook, String, Vec<super::gutenberg::GutenbergBook>);
pub(super) struct GutenbergState {
    rx: mpsc::UnboundedReceiver<std::result::Result<GutenbergFetch, String>>,
    query: String,
    chapter: Option<usize>,
}

/// RESRCH-ARCHIVE — an in-flight `/archive` fetch.
type ArchiveFetch = (super::archive::ArchiveItem, String, Vec<super::archive::ArchiveItem>);
pub(super) struct ArchiveState {
    rx: mpsc::UnboundedReceiver<std::result::Result<ArchiveFetch, String>>,
    query: String,
}

/// RESRCH-WIKISOURCE — an in-flight `/wikisource` fetch.
type WikisourceFetch = (
    super::wikisource::WikisourcePage,
    String,
    Vec<super::wikisource::WikisourcePage>,
);
pub(super) struct WikisourceState {
    rx: mpsc::UnboundedReceiver<std::result::Result<WikisourceFetch, String>>,
    query: String,
}

/// RESRCH-SCRIPTURE — an in-flight `/bible` / `/quran` / `/bookofmormon` fetch.
pub(super) struct ScriptureState {
    rx: mpsc::UnboundedReceiver<std::result::Result<super::scripture::ScripturePassage, String>>,
    work: super::scripture::Work,
    query: String,
}

/// 3.25 READ-A — an in-flight `/fulltext` fetch (resolve → download → extract).
pub(super) struct FulltextState {
    rx: mpsc::UnboundedReceiver<std::result::Result<super::fulltext::Acquired, String>>,
    target: String,
}

/// R3-B — an in-flight `/openalex` or `/arxiv` fetch.
pub(super) struct ScholarlyState {
    rx: mpsc::UnboundedReceiver<std::result::Result<super::scholarly::Paper, String>>,
    query: String,
}

/// R3-E — the evidence-gathering phase of `/triangulate` (source label → text);
/// once it arrives, an LLM judges each source and the answer streams as usual.
pub(super) struct TriangulateState {
    rx: mpsc::UnboundedReceiver<Vec<(String, String)>>,
    claim: String,
}

/// R3-E — the `/fact` triangulation gate: gather evidence, then have the LLM
/// judge it; a weak verdict requires a second confirm (like the web gate).
enum TriGatePhase {
    Gather(mpsc::UnboundedReceiver<Vec<(String, String)>>),
    Judge { rx: mpsc::UnboundedReceiver<StreamMsg>, buf: String },
}
pub(super) struct TriGate {
    phase: TriGatePhase,
    claim: String,
}

/// RESRCH-5 (R5-E) — `/upgrade`: gather structured-source evidence about a
/// `model` fact, then judge which source corroborates it and raise its
/// provenance tier. Non-destructive to the fact text.
enum UpgradePhase {
    Gather(mpsc::UnboundedReceiver<Vec<(String, String)>>),
    Judge { rx: mpsc::UnboundedReceiver<StreamMsg>, buf: String, model: String, user: String },
}

/// 3.24 ANSWER-E — an in-flight `/upgrade all`: the facts still to run, the
/// rows so far, and the preview turn that becomes the table. Each fact goes
/// through the single `/upgrade` state machine (`self.upgrade`); when it
/// finishes, the next one starts, until the queue, `--max` or the session
/// budget ends the run.
pub(super) struct UpgradeAllState {
    scope: String,
    queue: std::collections::VecDeque<upgrade::Candidate>,
    rows: Vec<upgrade::Row>,
    max: usize,
    preview_idx: usize,
}
/// 3.25 READ-C — an in-flight `/claims`: the plan, the next section, the
/// rows so far, and the one provider call under way.
pub(super) struct ClaimsState {
    plan: super::claims::Plan,
    next: usize,
    rows: Vec<super::claims::Row>,
    seen: std::collections::HashSet<String>,
    preview_idx: usize,
    call: Option<ClaimsCall>,
}
pub(super) struct ClaimsCall {
    rx: mpsc::UnboundedReceiver<StreamMsg>,
    buf: String,
    model: String,
    user: String,
    section: usize,
}
/// 3.24 RESRCH-ANSWER (ANSWER-C) — `/drift` in flight: the changed paragraphs
/// still to judge, the call under way, and what the judge has said so far.
/// 3.24 ANSWER-D — an in-flight `/anachronism`: the plan is built at once;
/// the Wikidata lookups run on a task and send the refreshed cache back.
pub(super) struct AnachronismState {
    plan: anachronism::Plan,
    rx: mpsc::UnboundedReceiver<(anachronism::Cache, usize, Vec<String>)>,
    preview_idx: usize,
}
/// 3.25 READ-E — `/anachronism --deep` before its lookups: the plan, the
/// per-chapter run, and the one provider call under way.
pub(super) struct AnachronismDeepState {
    plan: anachronism::Plan,
    run: super::anachronism_deep::Run,
    preview_idx: usize,
    call: Option<AnachronismDeepCall>,
}
pub(super) struct AnachronismDeepCall {
    rx: mpsc::UnboundedReceiver<StreamMsg>,
    buf: String,
    model: String,
    user: String,
    job: usize,
}

pub(super) struct DriftState {
    scope: String,
    queue: std::collections::VecDeque<drift::DriftCandidate>,
    current: Option<DriftCall>,
    judged: Vec<drift::Judged>,
    preview_idx: usize,
}

struct DriftCall {
    candidate: drift::DriftCandidate,
    rx: mpsc::UnboundedReceiver<StreamMsg>,
    buf: String,
    model: String,
    user: String,
}

/// The confirm step after a `/drift` run (decision D4): still-supported links
/// keep their flag until `y`; `n` / Esc keeps every flag.
pub(super) struct DriftReview {
    scope: String,
    judged: Vec<drift::Judged>,
    preview_idx: usize,
}

pub(super) struct UpgradeState {
    node_id: Uuid,
    claim: String,
    query: String,
    phase: UpgradePhase,
    preview_idx: Option<usize>,
}

/// `/factcheck` — a multi-call corpus audit: truth (per-fact, chunked) then
/// consistency (the whole set). Drained in the run loop like the chain.
pub(super) struct FactCheckState {
    facts: Vec<super::factcheck::FactEntry>,
    /// `true` while running truth chunks; `false` during the consistency pass.
    truth_phase: bool,
    chunk_idx: usize,
    truth_report: String,
    /// R3 — verdicts parsed per truth chunk against that chunk's own facts, as each
    /// call returns. Accumulated here rather than re-parsing the concatenated
    /// report, whose cross-chunk numbering a model can't be trusted to preserve.
    truth_verdicts: std::collections::BTreeMap<String, super::verdicts::Verdict>,
    /// R2-E — the bounded consistency calls (built when the truth pass ends).
    consist_groups: Vec<super::factcheck::ConsistGroup>,
    consist_idx: usize,
    consist_report: String,
    rx: Option<mpsc::UnboundedReceiver<StreamMsg>>,
    buf: String,
    /// R2-E — index of the streaming turn showing the in-flight call's tokens
    /// (dim); reused to hold the final report when the audit completes.
    preview_idx: Option<usize>,
    /// RESRCH-UNDISPUTED (UD-P2) — count of authorial facts excluded from this
    /// audit, reported in the final report.
    undisputed: usize,
}

/// SCHOLAR P1 — an in-flight `/contradict` scan (a self-drained multi-group
/// consistency pass over source-attributed facts, mirroring `FactCheckState`).
pub(super) struct ContradictState {
    /// All Facts, joined with provenance (indexed by the group idxs).
    sourced: Vec<super::contradiction::SourcedFact>,
    groups: Vec<super::factcheck::ConsistGroup>,
    group_idx: usize,
    /// The group currently being judged (its reply is parsed against these).
    current: Vec<super::contradiction::SourcedFact>,
    clashes: Vec<super::contradiction::Clash>,
    rx: Option<mpsc::UnboundedReceiver<StreamMsg>>,
    buf: String,
    preview_idx: Option<usize>,
    /// `false` → `/contradict` (contradictions); `true` → `/converge` (agreement).
    converge: bool,
}

/// R6-P5 — the `/review` triage queue: the untrusted, agentic-emitted facts the
/// author steps through, keeping / deleting / marking undisputed.
pub(super) struct ReviewState {
    pub(super) items: Vec<ReviewItem>,
    pub(super) cursor: usize,
    /// How many the author has already acted on this session (for the header).
    pub(super) done: usize,
}

pub(super) struct ReviewItem {
    pub(super) id: Uuid,
    pub(super) text: String,
    /// The provenance source line (e.g. `model (unchecked)`).
    pub(super) source: String,
    /// True when this fact appears in a recorded `/contradict` clash.
    pub(super) in_contradiction: bool,
}

/// R6-P5 — the three triage decisions in the `/review` queue.
enum ReviewAction {
    /// Trust it: tag `fact:reviewed` so it leaves the queue for good.
    Accept,
    /// Remove the fact entirely.
    Delete,
    /// Tag `fact:undisputed` (excluded from `/factcheck`, authorial truth).
    Undisputed,
}

/// A short, single-line preview of a fact for status messages.
fn review_snippet(text: &str) -> String {
    let one = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() > 48 {
        format!("{}…", one.chars().take(47).collect::<String>())
    } else {
        one
    }
}

/// SCHOLAR P2 — an in-flight `/relate` judge (a single graded-stance call over
/// retrieved facts + source passages for one claim).
pub(super) struct RelateState {
    claim: String,
    evidence: Vec<super::contradiction::Evidence>,
    rx: Option<mpsc::UnboundedReceiver<StreamMsg>>,
    buf: String,
    preview_idx: Option<usize>,
}

/// SCHOLAR — an in-flight `/socrates` reading (a single Dialectician call over a
/// facts block; the reply is parsed into Socratic questions).
pub(super) struct SocratesState {
    topic: String,
    persona_id: String,
    rx: Option<mpsc::UnboundedReceiver<StreamMsg>>,
    buf: String,
    preview_idx: Option<usize>,
}

/// RESRCH-5 (R5-A/B/C) — the kind of grounded output over the retrieved facts.
#[derive(Clone, Copy)]
pub(super) enum GroundedKind {
    Synthesize,
    Outline,
    Gaps,
}

impl GroundedKind {
    fn command(self) -> &'static str {
        match self {
            GroundedKind::Synthesize => "synthesize",
            GroundedKind::Outline => "outline",
            GroundedKind::Gaps => "gaps",
        }
    }

    fn gerund(self) -> &'static str {
        match self {
            GroundedKind::Synthesize => "synthesizing",
            GroundedKind::Outline => "outlining",
            GroundedKind::Gaps => "finding gaps",
        }
    }

    fn system_prompt(self, language: &str) -> String {
        match self {
            GroundedKind::Synthesize => format!(
                "You are synthesizing a grounded overview from a writer's own VERIFIED facts. Use ONLY the \
                 facts below — do not add outside knowledge. Weave them into a clear, coherent synthesis of \
                 the topic, and CITE each claim by its [breadcrumb]. Where the facts are thin or silent on \
                 part of the topic, say so explicitly rather than inventing. Write in {language}."
            ),
            GroundedKind::Outline => format!(
                "You are drafting a STRUCTURED OUTLINE for writing about a topic, drawing ONLY on the \
                 writer's verified facts below — do not add outside knowledge. Produce nested bullet \
                 points / sections; under each point, CITE the supporting fact by its [breadcrumb]. Mark \
                 any point the facts don't cover with '(needs research)'. Write in {language}."
            ),
            GroundedKind::Gaps => format!(
                "You are finding what is MISSING to write well about a topic. Given ONLY the writer's \
                 facts below, list the OPEN QUESTIONS and gaps — specific things the corpus does NOT \
                 answer — as a numbered list, each a single concrete question. Do NOT answer them and do \
                 NOT invent facts; only identify what's absent. Write in {language}."
            ),
        }
    }
}

/// UX-P5 — the fact quick-view modal: Enter on a fact opens a scrollable view of
/// its body; Esc closes. Read-only.
pub(super) struct PeekState {
    pub title: String,
    pub body: String,
    pub scroll: u16,
}

/// RESRCH-UNDISPUTED (UD-P3) — the `/undisputed` common-sense pass over the
/// authorial facts (chunked, like `/factcheck`'s truth phase; read-only).
pub(super) struct UndisputedState {
    facts: Vec<super::factcheck::FactEntry>,
    chunk_idx: usize,
    report: String,
    /// R3 — verdicts parsed per chunk against that chunk's own facts (chunk-relative
    /// numbering), like the truth pass. Accumulated as each call returns.
    verdicts: std::collections::BTreeMap<String, super::verdicts::Verdict>,
    rx: Option<mpsc::UnboundedReceiver<StreamMsg>>,
    buf: String,
    preview_idx: Option<usize>,
}

/// R-P15 — `/chain`: a sequential research pipeline. Each step's response is
/// accumulated as context for the next.
pub(super) struct ChainState {
    steps: Vec<String>,
    current: usize,
    accumulated: Vec<String>,
    rx: Option<mpsc::UnboundedReceiver<StreamMsg>>,
    turn_idx: usize,
}

pub(crate) struct ResearchApp {
    pub(super) layout: ProjectLayout,
    pub(super) cfg: Config,
    pub(super) store: Store,
    pub(super) hierarchy: Hierarchy,
    /// Decoded colour scheme from the project / global `theme:` config.
    pub(super) theme: Theme,

    /// The open, persistent research thread (R-P2).
    pub(super) thread: ResearchThread,

    /// The Facts tree pane (R-P4).
    pub(super) facts_tree: FactsTree,
    /// RE-P5 — per-fact `/factcheck` verdicts (✓ / ? / ✗ glyphs in the tree;
    /// seed for `/whatswrong`). Loaded from the sidecar, refreshed each audit.
    pub(super) fact_verdicts: super::verdicts::Verdicts,
    /// UX-P2 — per-fact provenance (source-tier glyph in the tree). Reloaded on
    /// each `reload_hierarchy` so newly-inserted facts show their tier.
    pub(super) fact_provenance: super::provenance::Provenance,
    /// UD-P4 — per-fact `/undisputed` common-sense verdicts; colours the `※`
    /// glyph (plausible/odd/incoherent).
    pub(super) undisputed_verdicts: super::verdicts::Verdicts,
    /// Pinned Facts nodes (G4); RAG injection lands in R-P8.
    pub(super) pinned_nodes: Vec<Uuid>,
    /// The inline manual-entry overlay, when active (G7).
    pub(super) manual: Option<ManualEntry>,
    /// Tree-edit input overlay (rename / add branch), when active.
    pub(super) tree_input: Option<TreeInput>,
    /// A pending delete awaiting y/N confirmation (the target node id).
    pub(super) pending_delete: Option<Uuid>,
    /// Yanked / cut node awaiting paste (copy/move from the Outline, RFC parity).
    pub(super) tree_clipboard: Option<(Uuid, ClipMode)>,

    /// The two-line query prompt (R-P5).
    pub(super) query: TextArea<'static>,
    /// Recallable prompt history (newest first), with the cursor into it.
    pub(super) prompt_history: Vec<String>,
    pub(super) prompt_history_idx: Option<usize>,
    /// The in-progress draft saved when history recall begins (restored on ↓).
    pub(super) draft_backup: String,

    /// The chat transcript (R-P6) + scroll offset (lines from the bottom).
    pub(super) chat_history: Vec<ChatTurn>,
    pub(super) chat_scroll: u16,
    /// G8 — chat search: the query + current-match ordinal (render finds the
    /// matching lines, where the window height is known).
    pub(super) chat_search: Option<ChatSearch>,

    /// In-flight stream (R-P7): the receiver + the chat-turn index it feeds.
    stream_rx: Option<mpsc::UnboundedReceiver<StreamMsg>>,
    streaming_turn: Option<usize>,
    /// In-flight extraction (R-P10/R-P11) feeding the confirmation overlay.
    extracting: Option<ExtractState>,
    /// In-flight `/verify` probe (R-P14): receiver + accumulated buffer.
    verify_rx: Option<(mpsc::UnboundedReceiver<StreamMsg>, String)>,
    /// In-flight `/chain` pipeline (R-P15).
    chain: Option<ChainState>,
    /// In-flight `/factcheck` corpus audit.
    factcheck: Option<FactCheckState>,
    contradict: Option<ContradictState>,
    relate: Option<RelateState>,
    /// R6-P5 — the active `/review` triage queue (over untrusted agentic facts).
    pub(super) review: Option<ReviewState>,
    socrates: Option<SocratesState>,
    undisputed_check: Option<UndisputedState>,
    /// In-flight `/web` search (R2-C).
    web: Option<WebState>,
    wikidata_state: Option<WikidataState>,
    geonames_state: Option<GeonamesState>,
    deadlinks_state: Option<DeadLinksState>,
    health_state: Option<HealthState>,
    gutenberg_state: Option<GutenbergState>,
    archive_state: Option<ArchiveState>,
    wikisource_state: Option<WikisourceState>,
    scripture_state: Option<ScriptureState>,
    scholarly_state: Option<ScholarlyState>,
    fulltext_state: Option<FulltextState>,
    /// 3.25 READ-C — `/claims` in flight.
    claims: Option<ClaimsState>,
    triangulate: Option<TriangulateState>,
    tri_gate: Option<TriGate>,
    upgrade: Option<UpgradeState>,
    upgrade_all: Option<UpgradeAllState>,
    drift: Option<DriftState>,
    anachronism: Option<AnachronismState>,
    anachronism_deep: Option<AnachronismDeepState>,
    drift_review: Option<DriftReview>,
    /// R3-B — a pending SOURCES-1 citation to write when the current `/fact` from
    /// a paper is confirmed (set at extraction, consumed on insert).
    pending_cite: Option<crate::sources::BibEntry>,
    /// In-flight pre-commit fact-check for a web fact (WC-P3): receiver + buffer.
    fc_confirm: Option<(mpsc::UnboundedReceiver<StreamMsg>, String)>,
    /// R6-A — in-flight adversarial refutation pass before commit: receiver + buffer.
    refute_confirm: Option<(mpsc::UnboundedReceiver<StreamMsg>, String)>,
    /// The editable insertion confirmation overlay (G1/G2).
    pub(super) confirmation: Option<ConfirmationState>,
    /// UX-P3 — spinner frame counter + when the current async op began (for the
    /// status-bar spinner + elapsed timer while a fetch/stream is in flight).
    pub(super) spin_tick: usize,
    pub(super) async_started: Option<std::time::Instant>,
    /// Accumulated session cost estimate (USD).
    pub(super) session_cost: f64,
    /// R2-E — true while every turn so far was priced from real provider token
    /// usage; flips false once any turn falls back to the char heuristic (drives
    /// the `$` vs `~$` status-bar prefix).
    pub(super) session_cost_exact: bool,
    /// Whether the `session_budget_warn` notice has fired this session.
    budget_warned: bool,

    pub(super) focus: Focus,
    pub(super) show_hints: bool,
    pub(super) split_ratio: u32,
    /// UX-P5 — the fact quick-view modal (Enter on a fact), when open.
    pub(super) peek: Option<PeekState>,
    /// UX-P5 — a zoomed (full-screen) pane, when active (FactsTree or AiChat).
    pub(super) zoom: Option<Focus>,
    pub(super) status_message: Option<String>,
    /// `Ctrl+B` prefix is armed, waiting for the second key (e.g. `h`).
    ctrl_b_pending: bool,
    /// The full quick-reference overlay (Ctrl+B h) is open.
    pub(super) show_help: bool,

    should_quit: bool,
    /// 3.23 (audit P3) — something changed since the last frame. Set by every
    /// key and by any frame that started with work in flight (a poll result
    /// may have landed); cleared after a draw. With nothing in flight and no
    /// input the loop no longer redraws every 100 ms.
    dirty: bool,
}

impl crate::tui_host::TuiHost for ResearchApp {
    fn should_quit(&self) -> bool {
        self.should_quit
    }

    fn poll_async(&mut self) {
        let was_busy = self.is_busy();
        self.poll_all();
        if was_busy || self.is_busy() {
            self.dirty = true;
        }
    }

    fn needs_redraw(&self) -> bool {
        self.dirty || self.is_busy()
    }

    fn after_draw(&mut self) {
        self.dirty = false;
    }

    fn tick(&mut self) {
        // UX-P3 — drive the status-bar spinner: start the timer when work is in
        // flight, clear it when the last async op finishes.
        self.spin_tick = self.spin_tick.wrapping_add(1);
        if self.is_busy() {
            if self.async_started.is_none() {
                self.async_started = Some(std::time::Instant::now());
            }
        } else {
            self.async_started = None;
        }
    }

    fn render(&self, frame: &mut Frame) {
        render::render(frame, self);
    }

    fn on_key(&mut self, key: KeyEvent) {
        self.dirty = true;
        self.handle_key(key);
    }
}

impl ResearchApp {
    pub(crate) fn new(
        layout: ProjectLayout,
        cfg: Config,
        store: Store,
        hierarchy: Hierarchy,
        thread_name: Option<String>,
    ) -> Result<ResearchApp> {
        // R-P2: open (or create) the requested thread; default when unnamed.
        // The full thread picker for the >1-thread case lands in R-P3.
        let name = thread_name.unwrap_or_else(|| "default".to_string());
        let now = chrono::Utc::now().to_rfc3339();
        let thread = ResearchThread::open_or_create(&layout, &name, now)?;
        let facts_tree = FactsTree::new(&hierarchy, crate::store::SYSTEM_TAG_FACTS);
        // G4 — restore pins persisted in the thread (skip any that no longer exist).
        let pinned_nodes: Vec<Uuid> = thread
            .pinned_nodes
            .iter()
            .filter_map(|s| Uuid::parse_str(s).ok())
            .filter(|id| hierarchy.get(*id).is_some())
            .collect();
        let prompt_history = build_prompt_history(&thread);
        let show_hints = cfg.research.show_keybind_hints;
        let split_ratio = cfg.research.split_ratio;
        let theme = Theme::from_config(&cfg.theme);
        let fact_verdicts = super::verdicts::Verdicts::load(&layout);
        let fact_provenance = super::provenance::Provenance::load(&layout);
        let undisputed_verdicts = super::verdicts::Verdicts::load_undisputed(&layout);
        Ok(ResearchApp {
            layout,
            cfg,
            store,
            hierarchy,
            theme,
            thread,
            facts_tree,
            fact_verdicts,
            fact_provenance,
            undisputed_verdicts,
            pinned_nodes,
            manual: None,
            tree_input: None,
            pending_delete: None,
            tree_clipboard: None,
            query: TextArea::default(),
            prompt_history,
            prompt_history_idx: None,
            draft_backup: String::new(),
            chat_history: Vec::new(),
            chat_scroll: 0,
            chat_search: None,
            stream_rx: None,
            streaming_turn: None,
            extracting: None,
            verify_rx: None,
            chain: None,
            factcheck: None,
            contradict: None,
            relate: None,
            review: None,
            socrates: None,
            undisputed_check: None,
            web: None,
            wikidata_state: None,
            geonames_state: None,
            deadlinks_state: None,
            health_state: None,
            gutenberg_state: None,
            archive_state: None,
            wikisource_state: None,
            scripture_state: None,
            scholarly_state: None,
            fulltext_state: None,
            claims: None,
            triangulate: None,
            tri_gate: None,
            upgrade: None,
            upgrade_all: None,
            pending_cite: None,
            fc_confirm: None,
            drift: None,
            anachronism: None,
            anachronism_deep: None,
            drift_review: None,
            refute_confirm: None,
            confirmation: None,
            spin_tick: 0,
            async_started: None,
            session_cost: 0.0,
            session_cost_exact: true,
            budget_warned: false,
            focus: Focus::QueryPrompt,
            show_hints,
            split_ratio,
            peek: None,
            zoom: None,
            status_message: None,
            ctrl_b_pending: false,
            show_help: false,
            should_quit: false,
            dirty: true,
        })
    }

    /// Cap on pinned nodes (`research.max_pinned_nodes`).
    fn max_pinned(&self) -> usize {
        self.cfg.research.max_pinned_nodes.max(1)
    }

    /// UX-P3 — is any async operation (stream / fetch / gate) in flight?
    pub(super) fn is_busy(&self) -> bool {
        self.stream_rx.is_some()
            || self.extracting.is_some()
            || self.verify_rx.is_some()
            || self.chain.is_some()
            || self.factcheck.is_some()
            || self.contradict.is_some()
            || self.relate.is_some()
            || self.socrates.is_some()
            || self.undisputed_check.is_some()
            || self.web.is_some()
            || self.wikidata_state.is_some()
            || self.geonames_state.is_some()
            || self.gutenberg_state.is_some()
            || self.archive_state.is_some()
            || self.wikisource_state.is_some()
            || self.scripture_state.is_some()
            || self.deadlinks_state.is_some()
            || self.health_state.is_some()
            || self.scholarly_state.is_some()
            || self.fulltext_state.is_some()
            || self.claims.is_some()
            || self.triangulate.is_some()
            || self.tri_gate.is_some()
            || self.upgrade.is_some()
            || self.upgrade_all.is_some()
            || self.drift.is_some()
            || self.drift_review.is_some()
            || self.anachronism.is_some()
            || self.anachronism_deep.is_some()
            || self.fc_confirm.is_some()
            || self.refute_confirm.is_some()
    }

    /// 3.23 — is a chat *answer* in flight: a live stream, or a `/web` or
    /// `/triangulate` gather whose second phase will open one? Only one answer
    /// streams at a time: a second `stream_rx` assignment would orphan the
    /// first turn (`streaming = true` forever, never saved to the thread).
    fn answer_in_flight(&self) -> bool {
        self.stream_rx.is_some()
            || self.web.is_some()
            || self.triangulate.is_some()
            // The judge workers stream too; a question over them would race
            // for the status line and double the spend.
            || self.drift.is_some()
            || self.upgrade.is_some()
            || self.upgrade_all.is_some()
            || self.claims.is_some()
            || self.anachronism_deep.is_some()
    }

    /// 3.23 — a `/web` or `/triangulate` gather finished while another answer
    /// is streaming (should be unreachable now that the starters refuse, but
    /// the async gap makes it worth guarding): record the gathered material as
    /// a finished turn instead of spawning a second stream over the first.
    fn note_results_kept(&mut self, prompt: String, body: String) {
        self.chat_history.push(ChatTurn::with_response(
            prompt,
            format!("another answer was streaming; web results kept above\n\n{body}"),
        ));
        self.chat_scroll = 0;
        self.status_message = Some("another answer was streaming — results kept in the chat".to_string());
    }

    /// The synchronous event loop: draw, then block up to 100 ms for a key.
    /// Later phases also drain the `StreamMsg` receiver here each tick (R-P7).
    pub(crate) fn run<B: Backend>(&mut self, terminal: &mut Terminal<B>) -> Result<()> {
        crate::tui_host::run_loop(self, terminal)
    }

    /// Drain every async worker. Called once per frame by the shell before the
    /// draw; each `poll_*` is a non-blocking channel drain that advances one
    /// research subsystem's in-flight work.
    fn poll_all(&mut self) {
        self.poll_stream();
        self.poll_extraction();
        self.poll_verify();
        self.poll_chain();
        self.poll_factcheck();
        self.poll_contradict();
        self.poll_relate();
        self.poll_socrates();
        self.poll_undisputed();
        self.poll_web();
        self.poll_wikidata();
        self.poll_geonames();
        self.poll_deadlinks();
        self.poll_health();
        self.poll_gutenberg();
        self.poll_archive();
        self.poll_wikisource();
        self.poll_scripture();
        self.poll_scholarly();
        self.poll_fulltext();
        self.poll_claims();
        self.poll_triangulate();
        self.poll_tri_gate();
        self.poll_upgrade();
        self.poll_drift();
        self.poll_anachronism();
        self.poll_anachronism_deep();
        self.poll_fc_confirm();
        self.poll_refute();
    }

    fn handle_key(&mut self, key: KeyEvent) {
        // Ctrl+C and Ctrl+Q always exit, from any pane or overlay (the plain `q`
        // only quits outside a text field; Ctrl+Q is the universal escape hatch).
        if key.modifiers.contains(KeyModifiers::CONTROL)
            && matches!(key.code, KeyCode::Char('c') | KeyCode::Char('q'))
        {
            self.should_quit = true;
            return;
        }
        // The quick-reference overlay (Ctrl+B h) swallows the next key to close.
        if self.show_help {
            self.show_help = false;
            return;
        }
        // `Ctrl+B` arms a prefix; the next key resolves it (`h` = help).
        if self.ctrl_b_pending {
            self.ctrl_b_pending = false;
            if matches!(key.code, KeyCode::Char('h') | KeyCode::Char('H')) {
                self.show_help = true;
            }
            return;
        }
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('b') {
            self.ctrl_b_pending = true;
            return;
        }
        // The manual-entry overlay (G7) captures all keys while active.
        if self.manual.is_some() {
            self.manual_entry_key(key);
            return;
        }
        // The confirmation overlay (G1/G2) captures all keys while active.
        if self.confirmation.is_some() {
            self.confirmation_key(key);
            return;
        }
        // 3.24 RESRCH-ANSWER (ANSWER-C) — the `/drift` confirm step owns the keys.
        if self.drift_review.is_some() {
            self.drift_review_key(key);
            return;
        }
        // Tree-edit input overlay + delete confirmation capture keys too.
        if self.tree_input.is_some() {
            self.tree_input_key(key);
            return;
        }
        if self.pending_delete.is_some() {
            self.delete_confirm_key(key);
            return;
        }
        // R6-P5 — the `/review` triage queue captures all keys while open.
        if self.review.is_some() {
            self.review_key(key);
            return;
        }
        // UX-P5 — the fact quick-view modal captures keys while open.
        if self.peek.is_some() {
            self.peek_key(key);
            return;
        }
        // UX-P5 — pane zoom (Ctrl+Z), from anywhere. (Split resize is `<`/`>`,
        // pane-scoped — Ctrl+←/→ is taken by macOS Mission Control.)
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('z') {
            self.zoom = match self.zoom {
                Some(_) => None,
                None if matches!(self.focus, Focus::FactsTree) => Some(Focus::FactsTree),
                None => Some(Focus::AiChat),
            };
            return;
        }
        // Tab / Shift+Tab cycle focus — except in the prompt, where Tab first
        // tries to complete a Facts slug path (`/goto …`, `… → …`); R2-E.
        match key.code {
            KeyCode::Tab => {
                if matches!(self.focus, Focus::QueryPrompt)
                    && (self.try_command_completion() || self.try_path_completion())
                {
                    return;
                }
                self.focus = self.focus.next();
                return;
            }
            KeyCode::BackTab => {
                self.focus = self.focus.prev();
                return;
            }
            // F10 cycles the RAG mode from any pane (RFC §8).
            KeyCode::F(10) => {
                self.thread.rag_mode = self.thread.rag_mode.next();
                let _ = self.thread.save(&self.layout);
                self.status_message = Some(format!("RAG: {}", self.thread.rag_mode.label()));
                return;
            }
            _ => {}
        }
        // Pane-specific keys.
        match self.focus {
            Focus::FactsTree => {
                if self.facts_tree_key(key) {
                    return;
                }
            }
            Focus::QueryPrompt => {
                self.query_prompt_key(key);
                return;
            }
            Focus::AiChat => {
                if self.chat_key(key) {
                    return;
                }
            }
            Focus::ConfirmationOverlay => {}
        }
        // Globals (only reached for unconsumed keys outside the text prompt).
        match key.code {
            KeyCode::Char('q') => self.should_quit = true,
            // 3.22 — `?` opens the quick reference in every companion;
            // Ctrl+B h stays as the older alias. The hints bar follows
            // `research.show_keybind_hints`.
            KeyCode::Char('?') => self.show_help = true,
            _ => {}
        }
    }

    /// R-P5 — the query prompt: a full editable text field. Enter submits;
    /// Alt+Enter inserts a newline (multi-line queries). ←/→/Home/End and
    /// Backspace/Delete edit; ↑/↓ move the cursor between lines and fall through
    /// to prompt-history recall only at the top / bottom edge (shell-style).
    fn query_prompt_key(&mut self, key: KeyEvent) {
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        match key.code {
            // Alt+Enter (or Ctrl+Enter) inserts a newline; plain Enter submits.
            KeyCode::Enter if alt || key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.prompt_history_idx = None;
                self.query.insert_newline();
            }
            KeyCode::Enter => self.submit_query(),
            KeyCode::Up => {
                let (row, _) = self.query.cursor();
                if row == 0 {
                    self.history_back();
                } else {
                    self.query.move_cursor(tui_textarea::CursorMove::Up);
                }
            }
            KeyCode::Down => {
                let (row, _) = self.query.cursor();
                let last = self.query.lines().len().saturating_sub(1);
                if row >= last {
                    self.history_forward();
                } else {
                    self.query.move_cursor(tui_textarea::CursorMove::Down);
                }
            }
            // Horizontal cursor movement — `input_without_shortcuts` does NOT
            // perform arrow moves, so drive the cursor explicitly (like the editor).
            KeyCode::Left => self.query.move_cursor(tui_textarea::CursorMove::Back),
            KeyCode::Right => self.query.move_cursor(tui_textarea::CursorMove::Forward),
            KeyCode::Home => self.query.move_cursor(tui_textarea::CursorMove::Head),
            KeyCode::End => self.query.move_cursor(tui_textarea::CursorMove::End),
            KeyCode::Esc => {
                if self.query_text().trim().is_empty() {
                    self.focus = Focus::FactsTree;
                } else {
                    self.query = TextArea::default();
                    self.prompt_history_idx = None;
                }
            }
            _ => {
                // History navigation resets once the user edits/moves the draft.
                self.prompt_history_idx = None;
                let input: tui_textarea::Input = key.into();
                self.query.input_without_shortcuts(input);
            }
        }
    }

    /// R-P6 / G8 — chat pane keys: scroll, plus `Ctrl+F` search.
    fn chat_key(&mut self, key: KeyEvent) -> bool {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        // The search bar captures input while open.
        if let Some(search) = self.chat_search.as_mut() {
            match key.code {
                KeyCode::Esc => self.chat_search = None,
                KeyCode::Char('f') if ctrl => self.chat_search = None,
                KeyCode::Char('n') => search.current = search.current.wrapping_add(1),
                KeyCode::Char('N') => search.current = search.current.wrapping_sub(1),
                KeyCode::Backspace => {
                    search.query.pop();
                    search.current = 0;
                }
                KeyCode::Char(c) => {
                    search.query.push(c);
                    search.current = 0;
                }
                _ => {}
            }
            return true;
        }
        match key.code {
            KeyCode::Char('f') if ctrl => {
                self.chat_search = Some(ChatSearch { query: String::new(), current: 0 });
            }
            KeyCode::Up | KeyCode::Char('k') => self.chat_scroll = self.chat_scroll.saturating_add(1),
            KeyCode::Down | KeyCode::Char('j') => self.chat_scroll = self.chat_scroll.saturating_sub(1),
            KeyCode::Char('g') => self.chat_scroll = u16::MAX, // clamped to top by render
            KeyCode::Char('G') => self.chat_scroll = 0,        // bottom (latest)
            // UX-P5 — copy the last response to the system clipboard.
            KeyCode::Char('y') => self.yank_last_response(),
            // UX-P5 — resize the split (`>` widens the tree, `<` narrows it).
            KeyCode::Char('>') => self.resize_split(true),
            KeyCode::Char('<') => self.resize_split(false),
            KeyCode::Esc => self.focus = Focus::QueryPrompt,
            _ => return false,
        }
        true
    }

    /// The current prompt text (lines joined).
    pub(super) fn query_text(&self) -> String {
        self.query.lines().join("\n")
    }

    fn set_query_text(&mut self, text: &str) {
        let mut ta = TextArea::default();
        ta.insert_str(text);
        self.query = ta;
    }

    /// UX-P1 — Tab-complete a `/command` name when the cursor sits in the command
    /// word (`/` prefix, before the first space). Returns `true` when it handled
    /// Tab. Single match completes + adds a space; several splice the common
    /// prefix and list the options.
    fn try_command_completion(&mut self) -> bool {
        let (row, col) = self.query.cursor();
        if row != 0 {
            return false;
        }
        let text = self.query_text();
        if !text.starts_with('/') {
            return false;
        }
        // The command word spans char 1..first-whitespace; only complete when the
        // cursor is inside it.
        let first_ws = text.find(char::is_whitespace).map(|b| text[..b].chars().count()).unwrap_or_else(|| text.chars().count());
        if col == 0 || col > first_ws {
            return false;
        }
        let typed: String = text.chars().skip(1).take(first_ws - 1).collect::<String>().to_ascii_lowercase();
        let matches: Vec<&str> =
            super::command::SPECS.iter().map(|s| s.name).filter(|n| n.starts_with(&typed)).collect();
        match matches.len() {
            0 => self.status_message = Some(format!("/{typed} — no such command")),
            1 => self.splice_command(matches[0], first_ws),
            _ => {
                let owned: Vec<String> = matches.iter().map(|s| s.to_string()).collect();
                let lcp = longest_common_prefix(&owned);
                if lcp.chars().count() > typed.chars().count() {
                    self.splice_command(&lcp, first_ws);
                }
                self.status_message = Some(format!("{} commands: {}", matches.len(), matches.join(" · ")));
            }
        }
        true
    }

    /// Replace the command word (`chars[1..end]`) with `name`; add a trailing
    /// space when it fully names a command and no args follow yet.
    fn splice_command(&mut self, name: &str, end: usize) {
        let chars: Vec<char> = self.query_text().chars().collect();
        let suffix: String = chars[end.min(chars.len())..].iter().collect();
        let is_full = super::command::SPECS.iter().any(|s| s.name == name);
        let tail = if is_full && suffix.is_empty() { " " } else { suffix.as_str() };
        self.set_query_text(&format!("/{name}{tail}"));
    }

    /// R2-E — Tab-complete a Facts slug path under the cursor (after `/goto ` or
    /// after `→`/`->`). Returns `true` when it handled Tab, so the dispatcher
    /// doesn't fall through to focus-cycling. Single-line prompts only.
    fn try_path_completion(&mut self) -> bool {
        let (row, col) = self.query.cursor();
        if row != 0 {
            return false;
        }
        let text = self.query_text();
        let Some(path_start) = completable_path_start(&text) else { return false };
        if col < path_start {
            return false;
        }
        let typed: String = text.chars().skip(path_start).take(col - path_start).collect();
        let (parent, partial) = match typed.rfind('/') {
            Some(i) => (typed[..i].to_string(), typed[i + 1..].to_string()),
            None => (String::new(), typed.clone()),
        };
        let candidates = self.facts_slug_candidates(&parent, &partial);
        match candidates.len() {
            0 => {
                self.status_message = Some("no matching Facts path".to_string());
            }
            1 => {
                self.apply_completion(path_start, col, &parent, &candidates[0], true);
            }
            _ => {
                let lcp = longest_common_prefix(&candidates);
                if lcp.chars().count() > partial.chars().count() {
                    self.apply_completion(path_start, col, &parent, &lcp, false);
                }
                let shown: Vec<&str> = candidates.iter().take(8).map(String::as_str).collect();
                self.status_message =
                    Some(format!("{} matches: {}", candidates.len(), shown.join("  ")));
            }
        }
        true
    }

    /// Child slugs of the node at `parent` (a slug path; empty = the Facts book
    /// root) whose slug starts with `partial`, sorted.
    fn facts_slug_candidates(&self, parent: &str, partial: &str) -> Vec<String> {
        let parent_id = if parent.is_empty() {
            self.facts_tree.root
        } else {
            let p = parent.trim_start_matches('/');
            self.hierarchy
                .find_by_path(p)
                .or_else(|| {
                    let stripped =
                        p.strip_prefix("facts/").or_else(|| p.strip_prefix("notes/")).unwrap_or(p);
                    self.hierarchy.find_by_path(stripped)
                })
                .map(|n| n.id)
        };
        let Some(pid) = parent_id else { return Vec::new() };
        let mut out: Vec<String> = self
            .hierarchy
            .children_of(Some(pid))
            .iter()
            .filter(|n| n.slug.starts_with(partial))
            .map(|n| n.slug.clone())
            .collect();
        out.sort();
        out.dedup();
        out
    }

    /// Splice a completed slug into the prompt, replacing the typed path token
    /// (`chars[path_start..end]`) with `parent/leaf` (descend → trailing `/`).
    fn apply_completion(&mut self, path_start: usize, end: usize, parent: &str, leaf: &str, descend: bool) {
        let chars: Vec<char> = self.query_text().chars().collect();
        let prefix: String = chars[..path_start].iter().collect();
        let suffix: String = chars[end.min(chars.len())..].iter().collect();
        let mut replacement = String::new();
        if !parent.is_empty() {
            replacement.push_str(parent);
            replacement.push('/');
        }
        replacement.push_str(leaf);
        if descend {
            replacement.push('/');
        }
        self.set_query_text(&format!("{prefix}{replacement}{suffix}"));
    }

    /// Submit the prompt. Commands (`/…`) route to the dispatcher (R-P9); plain
    /// text becomes a chat query. R-P7 replaces the placeholder with a real
    /// streamed response.
    fn submit_query(&mut self) {
        let text = self.query_text().trim().to_string();
        if text.is_empty() {
            return;
        }
        self.query = TextArea::default();
        self.prompt_history_idx = None;
        self.chat_scroll = 0;
        // 3.22 — the status line belongs to this submission: a command that
        // answers in the chat (`/sources`, `/import`, `/stale`…) used to leave
        // the previous command's status on screen.
        self.status_message = None;

        if let Some(cmd) = super::command::parse(&text) {
            self.dispatch_command(cmd);
            return;
        }
        self.start_query(text);
    }

    /// R-P9 — route a parsed `/command`. The simple commands act here; the
    /// heavier ones land in their phases (R-P10..R-P15).
    fn dispatch_command(&mut self, cmd: super::command::Command) {
        use super::command::Command;
        match cmd {
            Command::Clear => {
                // 3.23 — every in-flight worker addresses its turn by index
                // (`streaming_turn`, the fact-check / contradict / extraction /
                // upgrade / relate previews…); emptying the transcript under it
                // would re-point the worker at a future turn or orphan it.
                if self.is_busy() {
                    self.status_message =
                        Some("finish or cancel the running work before /clear".to_string());
                    return;
                }
                self.chat_history.clear();
                self.chat_scroll = 0;
                self.status_message = Some("chat cleared".to_string());
            }
            Command::Rag(arg) => self.set_rag_mode(arg.as_deref()),
            Command::Save(name) => self.save_thread_as(name.as_deref()),
            Command::Unknown(name) => {
                self.status_message = Some(format!("unknown command: /{name}"));
            }
            Command::Usage(usage) => self.status_message = Some(usage),
            Command::Fact { prompt, path } => {
                self.start_extraction(TargetBook::Facts, prompt, path, "/fact")
            }
            Command::Note { prompt, path } => {
                self.start_extraction(TargetBook::Notes, prompt, path, "/note")
            }
            Command::Goto(path) => self.goto_path(&path),
            Command::Diff => self.run_diff(),
            Command::Verify => self.run_verify(),
            Command::FactCheck => self.start_factcheck(),
            Command::Contradict => self.start_contradict(),
            Command::Converge => self.start_converge(),
            Command::Relate(claim) => self.start_relate(claim),
            Command::Socrates(topic) => self.start_socrates(topic),
            Command::Report => self.show_report(),
            Command::Undisputed => self.start_undisputed(),
            Command::Review => self.start_review(),
            Command::Synthesize(topic) => self.run_grounded(&topic, GroundedKind::Synthesize),
            Command::Outline(topic) => self.run_grounded(&topic, GroundedKind::Outline),
            Command::Gaps(topic) => self.run_grounded(&topic, GroundedKind::Gaps),
            Command::Bibliography => self.run_bibliography(),
            Command::Upgrade(path) => self.start_upgrade(path.as_deref()),
            Command::UpgradeAll { path, max, dry_run } => self.start_upgrade_all(path.as_deref(), max, dry_run),
            Command::Stale(arg) => self.run_stale(arg.as_deref()),
            Command::Drift(arg) => self.run_drift(arg.as_deref()),
            Command::Anachronism(arg) => self.run_anachronism(arg.as_deref()),
            Command::Used(arg) => self.run_used(arg.as_deref()),
            Command::Unsupported(arg) => self.run_unsupported(arg.as_deref()),
            Command::Questions(arg) => self.run_questions(arg.as_deref()),
            Command::Event(raw) => self.run_event(&raw),
            Command::About(name) => self.run_about(&name),
            Command::DeadSources => self.start_deadlinks(),
            Command::Sources => self.run_sources(),
            Command::SourcesHealth { refresh } => self.start_health(refresh),
            Command::Promote { note, path } => self.start_promote(note, path),
            Command::Import(path) => match path {
                Some(p) => self.run_import(&p),
                None => self.run_imports_list(),
            },
            Command::Forget(name) => self.run_forget(&name),
            Command::Web { ingest, query } => self.start_web(ingest, query),
            Command::Calc(expr) => self.run_calc(&expr),
            Command::World(arg) => self.run_world(&arg),
            Command::Wikidata(query) => self.start_wikidata(query),
            Command::Geonames(query) => self.start_geonames(query),
            Command::Gutenberg(query) => self.start_gutenberg(query),
            Command::Archive(query) => self.start_archive(query),
            Command::Wikisource(query) => self.start_wikisource(query),
            Command::Bible(query) => self.start_scripture(super::scripture::Work::Bible, query),
            Command::Quran(query) => self.start_scripture(super::scripture::Work::Quran, query),
            Command::BookOfMormon(query) => {
                self.start_scripture(super::scripture::Work::BookOfMormon, query)
            }
            Command::OpenAlex(query) => self.start_scholarly("openalex", query),
            Command::FullText(target) => self.start_fulltext(target),
            Command::Claims(arg) => self.start_claims(&arg),
            Command::Arxiv(query) => self.start_scholarly("arxiv", query),
            Command::Triangulate(claim) => self.start_triangulate(claim),
            Command::WhatsWrong(path) => self.run_whatswrong(path.as_deref()),
            Command::Chain(steps) => self.start_chain(steps),
        }
    }

    /// RE-P5 — `/whatswrong [facts/path]`: AI explanation of a fact flagged by
    /// `/factcheck`. Targets the given path, else the selected/cursor fact; seeds
    /// the prompt with the recorded verdict, and streams the answer into chat.
    fn run_whatswrong(&mut self, path: Option<&str>) {
        if self.stream_rx.is_some() {
            self.status_message = Some("a response is already streaming".to_string());
            return;
        }
        let target = match path {
            Some(p) if !p.trim().is_empty() => match self.resolve_insertion_target(TargetBook::Facts, Some(p)) {
                Ok(t) => t,
                Err(e) => {
                    self.status_message = Some(e);
                    return;
                }
            },
            _ => self.facts_tree.selected(),
        };
        let Some(id) = target else {
            self.status_message =
                Some("usage: /whatswrong [facts/path] — or select a fact in the tree".to_string());
            return;
        };
        let text = match self.store.get_content(id) {
            Ok(Some(b)) => String::from_utf8_lossy(&b).trim().to_string(),
            _ => String::new(),
        };
        if text.is_empty() {
            self.status_message =
                Some("/whatswrong: select a fact paragraph (this node has no text)".to_string());
            return;
        }
        let loc = self.hierarchy.get(id).map(|n| self.hierarchy.slug_path(n)).unwrap_or_default();
        let verdict_line = match self.fact_verdicts.get(id) {
            Some(v) if !v.reason.is_empty() => {
                format!("Prior fact-check verdict: {} — {}", v.level.label(), v.reason)
            }
            Some(v) => format!("Prior fact-check verdict: {}", v.level.label()),
            None => "No prior fact-check verdict is on record for this fact.".to_string(),
        };

        let (lang, _note) = crate::prose::resolve_prose_language(None, &self.cfg.language);
        let language = super::extract::language_name(&lang);
        let system = format!(
            "You are a meticulous fact-checking assistant reviewing one statement from a writer's \
             reference database. Explain SPECIFICALLY what is inaccurate or questionable about it and \
             state the correct information, concisely and concretely (names, dates, figures). If the \
             statement is in fact accurate, say so plainly and briefly. Do not fabricate citations. \
             Write in {language}."
        );
        let user = format!(
            "Statement:\n{text}\n\n{verdict_line}\n\nWhat, if anything, is wrong with this statement?"
        );

        let ai = match crate::ai::AiClient::from_config(&self.cfg.llm) {
            Ok(a) => a,
            Err(e) => {
                self.status_message = Some(format!("no LLM provider: {e}"));
                return;
            }
        };
        let (model, _env) = match ai.resolve_provider(&self.cfg.llm, None) {
            Ok(m) => m,
            Err(e) => {
                self.status_message = Some(format!("provider error: {e}"));
                return;
            }
        };
        let mut turn = ChatTurn::new(format!("/whatswrong {loc}"));
        turn.streaming = true;
        turn.model = model.to_string();
        self.chat_history.push(turn);
        self.streaming_turn = Some(self.chat_history.len() - 1);
        self.chat_scroll = 0;
        let rx = spawn_chat_stream(
            ai.client.clone(),
            model.to_string(),
            Some(system),
            Vec::new(),
            user,
            llm::CATEGORY,
        );
        self.stream_rx = Some(rx);
        self.status_message = Some("analysing the flagged fact…".to_string());
    }

    /// RESRCH-5 (R5-A/B/C) — retrieve the facts related to a topic and stream a
    /// grounded output over them (synthesis / outline / gaps). Read-only,
    /// language-aware; cites each fact by its breadcrumb.
    fn run_grounded(&mut self, topic: &str, kind: GroundedKind) {
        if self.stream_rx.is_some() {
            self.status_message = Some("a response is already streaming".to_string());
            return;
        }
        let topic = topic.trim();
        if topic.is_empty() {
            self.status_message = Some(format!("usage: /{} <topic>", kind.command()));
            return;
        }
        let Some(book_id) = self.facts_tree.root else {
            self.status_message = Some("no Facts book".to_string());
            return;
        };
        let passages = match crate::book_rag::retrieval::retrieve(
            &self.store,
            &self.hierarchy,
            &self.cfg.book_rag,
            book_id,
            topic,
        ) {
            Ok(p) => p,
            Err(e) => {
                self.status_message = Some(format!("{}: {e}", kind.command()));
                return;
            }
        };
        if passages.is_empty() {
            self.status_message = Some(format!("no facts related to `{topic}` — add some first"));
            return;
        }
        // Build the cited context: `[breadcrumb · tier] body` per fact.
        let mut ctx = String::new();
        let n = passages.len().min(24);
        for p in passages.iter().take(n) {
            let tier = self
                .fact_provenance
                .for_node(&p.id.to_string())
                .map(|r| r.origin.as_str())
                .unwrap_or("—");
            let body: String = p.body.chars().take(600).collect();
            ctx.push_str(&format!("[{} · {tier}]\n{}\n\n", p.breadcrumb, body.trim()));
        }

        let (lang, _note) = crate::prose::resolve_prose_language(None, &self.cfg.language);
        let language = super::extract::language_name(&lang);
        let system = kind.system_prompt(language);
        let user = format!("Topic: {topic}\n\nFacts (breadcrumb · provenance):\n{ctx}");

        let ai = match crate::ai::AiClient::from_config(&self.cfg.llm) {
            Ok(a) => a,
            Err(e) => {
                self.status_message = Some(format!("no LLM provider: {e}"));
                return;
            }
        };
        let (model, _env) = match ai.resolve_provider(&self.cfg.llm, None) {
            Ok(m) => m,
            Err(e) => {
                self.status_message = Some(format!("provider error: {e}"));
                return;
            }
        };
        let mut turn = ChatTurn::new(format!("/{} {topic}", kind.command()));
        turn.streaming = true;
        turn.model = model.to_string();
        self.chat_history.push(turn);
        self.streaming_turn = Some(self.chat_history.len() - 1);
        self.chat_scroll = 0;
        let rx = spawn_chat_stream(ai.client.clone(), model.to_string(), Some(system), Vec::new(), user, llm::CATEGORY);
        self.stream_rx = Some(rx);
        self.status_message = Some(format!("{} from {n} fact(s)…", kind.gerund()));
    }

    /// RESRCH-5 (R5-D) — `/bibliography`: emit the Sources book's Research chapter
    /// (the auto-cited entries) as BibTeX into the chat.
    fn run_bibliography(&mut self) {
        let entries = collect_research_bibentries(&self.store, &self.hierarchy);
        if entries.is_empty() {
            self.status_message =
                Some("no citations yet — /openalex /arxiv /import <.bib> file them first".to_string());
            return;
        }
        let (bibtex, n) = crate::sources::compile_bibtex(&entries);
        let body = format!(
            "[/bibliography — {n} entr{}]\n\n{bibtex}\n\nCited facts can leave with the prose: `inkhaven export pdf --citations footnotes` (or `endnotes` / `keys`; `export.citations` in inkhaven.hjson sets it once).",
            if n == 1 { "y" } else { "ies" }
        );
        self.chat_history.push(ChatTurn::with_response("/bibliography".to_string(), body));
        self.chat_scroll = 0;
        self.status_message = Some(format!("{n} citation(s) · y to copy the BibTeX"));
    }

    /// 3.23 RESRCH-LOOP — `/used [facts/path]`: the manuscript paragraphs that
    /// cite a fact (incoming `Cites` edges). Bare → the fact selected in the tree.
    fn run_used(&mut self, arg: Option<&str>) {
        use super::manuscript as ms;
        let fact = match arg.map(str::trim).filter(|a| !a.is_empty()) {
            Some(a) => match ms::resolve_fact(&self.hierarchy, a) {
                Ok(id) => id,
                Err(e) => {
                    self.status_message = Some(e);
                    return;
                }
            },
            None => match self
                .facts_tree
                .selected()
                .filter(|id| {
                    self.hierarchy.get(*id).is_some_and(|n| n.kind == crate::store::node::NodeKind::Paragraph)
                })
            {
                Some(id) => id,
                None => {
                    self.status_message =
                        Some("usage: /used <facts/path> (or select a fact in the tree)".to_string());
                    return;
                }
            },
        };
        let path = self.hierarchy.get(fact).map(|n| self.hierarchy.slug_path(n)).unwrap_or_default();
        let body = match ms::users_of(&self.store, &self.layout, &self.hierarchy, fact) {
            Ok(rows) => ms::render_used(&path, &rows),
            Err(e) => {
                self.status_message = Some(format!("/used: {e}"));
                return;
            }
        };
        self.chat_history.push(ChatTurn::with_response(format!("/used {path}"), body));
        self.chat_scroll = 0;
    }

    /// 3.23 RESRCH-LOOP — `/unsupported [book|book/chapter|all]`: manuscript
    /// paragraphs with a checkable claim (number, date, a known name beside one)
    /// and no cited fact. Deterministic — no provider, no network.
    fn run_unsupported(&mut self, arg: Option<&str>) {
        use super::manuscript as ms;
        let scope = arg.map(str::trim).unwrap_or("").to_string();
        let roots = match ms::resolve_scan_roots(&self.hierarchy, &scope) {
            Ok(r) => r,
            Err(e) => {
                self.status_message = Some(format!("/unsupported: {e}"));
                return;
            }
        };
        let ctx = ms::ClaimContext::build(&self.store, &self.layout, &self.hierarchy, &self.cfg);
        let mut rows = Vec::new();
        for root in roots {
            match ms::unsupported(&self.store, &self.layout, &self.hierarchy, &ctx, root) {
                Ok(r) => rows.extend(r),
                Err(e) => {
                    self.status_message = Some(format!("/unsupported: {e}"));
                    return;
                }
            }
        }
        let label = if scope.is_empty() || scope.eq_ignore_ascii_case("all") || scope == "*" {
            "the manuscript".to_string()
        } else {
            format!("`{scope}`")
        };
        let body = ms::render_unsupported(&label, &rows);
        let shown = if scope.is_empty() { "/unsupported".to_string() } else { format!("/unsupported {scope}") };
        self.chat_history.push(ChatTurn::with_response(shown, body));
        self.chat_scroll = 0;
    }

    /// 3.23 RESRCH-LOOP F — `/about <name>`: the facts that mention a glossary
    /// term, character, place or declared World place, with provenance and the
    /// paragraphs and events that rest on each. Indexes the corpus on first use.
    fn run_about(&mut self, name: &str) {
        use super::manuscript as ms;
        if name.trim().is_empty() {
            self.status_message = Some("usage: /about <name>".to_string());
            return;
        }
        match ms::about(&self.store, &self.layout, &self.hierarchy, name) {
            Ok(a) => {
                if a.facts.is_empty() {
                    self.status_message = Some(format!(
                        "/about {}: nothing in the corpus mentions it{}",
                        a.name,
                        if a.kinds.is_empty() { " (and the project knows no such name)" } else { "" }
                    ));
                    return;
                }
                self.chat_history.push(ChatTurn::with_response(format!("/about {}", name.trim()), ms::render_about(&a)));
                self.chat_scroll = 0;
            }
            Err(e) => self.status_message = Some(format!("/about: {e}")),
        }
    }

    /// 3.23 RESRCH-LOOP E — `/event [fact] [--book] [--track] [--start]`: the
    /// fact's first date (or `--start`) becomes a Timeline event in the user
    /// book, through the same path as `inkhaven event add`, with an evidence
    /// edge back to the fact. Bare → the fact selected in the tree.
    fn run_event(&mut self, raw: &str) {
        use super::manuscript as ms;
        let (fact_ref, book, track, start) = ms::parse_event_args(raw);
        let fact = if fact_ref.is_empty() {
            match self.facts_tree.selected().filter(|id| {
                self.hierarchy.get(*id).is_some_and(|n| n.kind == crate::store::node::NodeKind::Paragraph)
            }) {
                Some(id) => id,
                None => {
                    self.status_message =
                        Some("usage: /event <facts/path> [--book name] [--track name] [--start date] (or select a fact)".to_string());
                    return;
                }
            }
        } else {
            match ms::resolve_fact(&self.hierarchy, &fact_ref) {
                Ok(id) => id,
                Err(e) => {
                    self.status_message = Some(e);
                    return;
                }
            }
        };
        let opts = ms::EventOptions { book: book.as_deref(), track: track.as_deref(), start: start.as_deref() };
        match ms::promote_to_event(&self.cfg, &self.store, &self.layout, &self.hierarchy, fact, opts) {
            Ok(p) => {
                self.reload_hierarchy();
                let shown = if raw.trim().is_empty() { "/event".to_string() } else { format!("/event {}", raw.trim()) };
                self.chat_history.push(ChatTurn::with_response(shown, ms::render_event(&p)));
                self.chat_scroll = 0;
                self.status_message = Some(format!("event `{}` at {} · open the Timeline in the editor to see it", p.title, p.start));
            }
            Err(e) => self.status_message = Some(format!("/event: {e}")),
        }
    }

    /// 3.23 RESRCH-LOOP C — `/questions [scope]`: the manuscript's claim-bearing
    /// sentences as a `--batch` file under `.inkhaven/`, each line targeted at
    /// `facts/<book>/<chapter>`. Deterministic; the file is the deliverable.
    fn run_questions(&mut self, arg: Option<&str>) {
        use super::manuscript as ms;
        let scope = arg.map(str::trim).unwrap_or("").to_string();
        let roots = match ms::resolve_scan_roots(&self.hierarchy, &scope) {
            Ok(r) => r,
            Err(e) => {
                self.status_message = Some(format!("/questions: {e}"));
                return;
            }
        };
        let ctx = ms::ClaimContext::build(&self.store, &self.layout, &self.hierarchy, &self.cfg);
        let mut lines = Vec::new();
        for root in roots {
            match ms::questions_for(&self.store, &self.layout, &self.hierarchy, &ctx, root) {
                Ok(l) => lines.extend(l),
                Err(e) => {
                    self.status_message = Some(format!("/questions: {e}"));
                    return;
                }
            }
        }
        let label = if scope.is_empty() || scope.eq_ignore_ascii_case("all") || scope == "*" {
            "the manuscript".to_string()
        } else {
            format!("`{scope}`")
        };
        if lines.is_empty() {
            self.status_message = Some(format!("/questions: nothing to ask — no checkable claims in {label}"));
            return;
        }
        let slug: String = if scope.is_empty() || scope.eq_ignore_ascii_case("all") || scope == "*" {
            "all".into()
        } else {
            scope.chars().map(|c| if c.is_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect()
        };
        let dir = self.layout.root.join(".inkhaven");
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join(format!("questions-{slug}.txt"));
        if let Err(e) = std::fs::write(&path, ms::render_questions_file(&label, &lines)) {
            self.status_message = Some(format!("/questions: write {}: {e}", path.display()));
            return;
        }
        let shown = path.display().to_string();
        let mut body = format!(
            "[/questions — {} question{} from {label} → {shown}]\n",
            lines.len(),
            if lines.len() == 1 { "" } else { "s" }
        );
        for l in lines.iter().take(8) {
            body.push_str(&format!("· {}  → {}\n", l.question, l.target.as_deref().unwrap_or("")));
        }
        if lines.len() > 8 {
            body.push_str(&format!("· … {} more in the file\n", lines.len() - 8));
        }
        body.push_str(&format!("\nRun: inkhaven research --batch {shown} [--auto-confirm --confidence 0.8]"));
        let cmd = if scope.is_empty() { "/questions".to_string() } else { format!("/questions {scope}") };
        self.chat_history.push(ChatTurn::with_response(cmd, body));
        self.chat_scroll = 0;
    }

    /// RESRCH-5 (R5-F) — `/stale [days]`: list `model` / `web` facts older than
    /// `days` (default 90) from their provenance `created_at`, so you can
    /// re-verify aging claims. Read-only.
    fn run_stale(&mut self, arg: Option<&str>) {
        // 3.23 — strict: a missing argument means 90 days; anything that is not
        // a positive integer is a usage error, not a silent 90.
        let days: i64 = match arg.map(str::trim).filter(|a| !a.is_empty()) {
            None => 90,
            Some(a) => match a.parse::<i64>() {
                Ok(n) if n >= 1 => n,
                _ => {
                    self.status_message = Some("usage: /stale [days ≥ 1]".to_string());
                    return;
                }
            },
        };
        // 3.23 RESRCH-LOOP (LOOP-D) — two halves: aging model/web facts, then
        // citations whose paragraph changed after it was cited.
        use super::manuscript as ms;
        let aging = ms::aging_facts(&self.fact_provenance, &self.hierarchy, days);
        let changed = ms::stale_links(&self.store, &self.layout, &self.hierarchy).unwrap_or_default();
        let body = ms::render_stale_report(days, &aging, &changed);
        self.chat_history.push(ChatTurn::with_response(format!("/stale {days}"), body));
        self.chat_scroll = 0;
    }

    /// 3.24 RESRCH-ANSWER (ANSWER-D) — `/anachronism [book|book/chapter|all]`:
    /// date every scope paragraph from the Timeline, gather its nouns, date
    /// them (curated list, then Wikidata through the 90-day cache) and report
    /// the terms younger than their scene. 3.25 READ-E — `--deep` first asks
    /// the provider, once per uncached chapter, for the period-sensitive words
    /// the noun pass cannot know (`--max N` calls, the session budget);
    /// `--dry-run` shows the plan and stops.
    fn run_anachronism(&mut self, arg: Option<&str>) {
        use super::anachronism_deep as deep_pass;
        if self.anachronism.is_some() || self.anachronism_deep.is_some() {
            self.status_message = Some("anachronism: a run is still in progress".to_string());
            return;
        }
        // 3.26 LP-E — `--language`: the project languages' stage (any calendar,
        // no network), synchronous.
        let words: Vec<&str> = arg.unwrap_or("").split_whitespace().collect();
        if words.contains(&"--language") {
            let rest: Vec<&str> = words.into_iter().filter(|w| *w != "--language").collect();
            let scope = if rest.is_empty() { "all".to_string() } else { rest.join(" ") };
            let prompt = format!("/anachronism {scope} --language");
            let body = match super::anachronism_lang::run(&self.store, &self.layout, &self.hierarchy, &self.cfg, &scope) {
                Ok(r) => {
                    self.status_message = Some(format!("anachronism --language: {} hit(s)", r.hits()));
                    super::anachronism_lang::render(&r)
                }
                Err(e) => {
                    self.status_message = Some("anachronism --language: skipped".to_string());
                    format!("anachronism --language: {e}")
                }
            };
            self.chat_history.push(ChatTurn::with_response(prompt, body));
            self.chat_scroll = 0;
            return;
        }
        let (scope, deep, max, dry_run) = match deep_pass::parse_args(arg.unwrap_or("")) {
            Ok(v) => v,
            Err(why) => {
                self.status_message =
                    Some(format!("{why} — usage: /anachronism [book|book/chapter|all] [--deep [--max N]] [--dry-run] [--language]"));
                return;
            }
        };
        let prompt = format!("/anachronism {scope}{}", if deep { " --deep" } else { "" });
        if deep && !dry_run && self.answer_in_flight() {
            self.status_message = Some("a response is already in flight".to_string());
            return;
        }
        let mut plan = match anachronism::plan(&self.store, &self.layout, &self.hierarchy, &self.cfg, &scope) {
            Ok(p) => p,
            Err(e) => {
                self.chat_history.push(ChatTurn::with_response(prompt, format!("anachronism: {e}")));
                self.chat_scroll = 0;
                self.status_message = Some("anachronism: skipped".to_string());
                return;
            }
        };
        let run = deep.then(|| deep_pass::Run::new(&self.layout, &plan, max.unwrap_or(deep_pass::DEFAULT_MAX)));
        if dry_run {
            let cache = anachronism::Cache::load(&self.layout);
            let enabled = super::wikidata::available(&self.cfg.research.wikidata);
            let pending = if enabled { plan.pending(&cache, chrono::Utc::now()).len().min(anachronism::MAX_LOOKUPS) } else { 0 };
            let mut body = anachronism::render_plan(&plan, pending);
            let calls = run.as_ref().map(|r| r.calls()).unwrap_or(0);
            if let Some(r) = &run {
                body.push_str(&r.render_plan());
            }
            body.push_str("\nDry run — no provider call, no lookup, nothing changed.\n");
            self.chat_history.push(ChatTurn::with_response(format!("{prompt} --dry-run"), body));
            self.chat_scroll = 0;
            self.status_message = Some(format!("dry run — {calls} provider call(s), {pending} lookup(s) would be made"));
            return;
        }
        match run {
            Some(run) if run.calls() > 0 => {
                let mut turn = ChatTurn::new(prompt);
                turn.response = format!("{}{}", anachronism::render_plan(&plan, 0), run.render_plan());
                turn.streaming = true;
                self.chat_history.push(turn);
                let preview_idx = self.chat_history.len() - 1;
                self.chat_scroll = 0;
                self.anachronism_deep = Some(AnachronismDeepState { plan, run, preview_idx, call: None });
                self.advance_anachronism_deep(None);
            }
            Some(run) => {
                run.finish(&mut plan);
                self.start_anachronism_lookups(plan, prompt, None);
            }
            None => self.start_anachronism_lookups(plan, prompt, None),
        }
    }

    /// Look the plan's pending terms up on Wikidata (or report at once when
    /// nothing is pending), into `preview_idx` when a turn is already showing.
    fn start_anachronism_lookups(&mut self, plan: anachronism::Plan, prompt: String, preview_idx: Option<usize>) {
        let cache = anachronism::Cache::load(&self.layout);
        let now = chrono::Utc::now();
        let pending = plan.pending(&cache, now);
        let enabled = super::wikidata::available(&self.cfg.research.wikidata);
        if pending.is_empty() || !enabled {
            let outcome = anachronism::compare(&plan, &cache, now, 0);
            let hits = outcome.findings.iter().filter(|f| f.kind == anachronism::FindingKind::Hit).count();
            let mut body = anachronism::render_report(&plan, &outcome, &[], enabled);
            // 3.27 RS-M — kept for the Editorial Pass, posted for the gutter.
            if let Err(e) = anachronism::remember(&self.layout, &self.store, &plan, &outcome) {
                body.push_str(&format!("\nfindings not kept: {e}\n"));
            }
            match preview_idx.and_then(|i| self.chat_history.get_mut(i)) {
                Some(t) => {
                    t.response = body;
                    t.streaming = false;
                }
                None => self.chat_history.push(ChatTurn::with_response(prompt, body)),
            }
            self.chat_scroll = 0;
            self.status_message = Some(format!("anachronism: {hits} hit(s) · no lookup needed"));
            return;
        }
        let n = pending.len().min(anachronism::MAX_LOOKUPS);
        let preview_idx = match preview_idx.filter(|i| *i < self.chat_history.len()) {
            Some(i) => {
                // The `--deep` preview already shows the plan (with 0 lookups):
                // replace it with the plan as it now stands, not a second copy.
                let t = &mut self.chat_history[i];
                t.response = anachronism::render_plan(&plan, n);
                t.streaming = true;
                i
            }
            None => {
                let mut turn = ChatTurn::new(prompt);
                turn.response = anachronism::render_plan(&plan, n);
                turn.streaming = true;
                self.chat_history.push(turn);
                self.chat_history.len() - 1
            }
        };
        self.chat_scroll = 0;
        let wd = self.cfg.research.wikidata.clone();
        let lang = anachronism::language_code(&self.cfg);
        let (tx, rx) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            let mut cache = cache;
            let (looked_up, errors) = anachronism::resolve(wd, lang, pending, &mut cache).await;
            let _ = tx.send((cache, looked_up, errors));
        });
        self.anachronism = Some(AnachronismState { plan, rx, preview_idx });
        self.status_message = Some(format!("anachronism: looking {n} term(s) up on Wikidata…"));
    }

    /// Start the next chapter's `--deep` call, or hand the plan on to the
    /// lookups: the queue is empty, the session budget is passed, or `stopped`
    /// names a failure.
    fn advance_anachronism_deep(&mut self, stopped: Option<String>) {
        let budget = self.cfg.research.session_budget_warn;
        let cost = self.session_cost;
        let mut stopped = stopped.or_else(|| {
            (budget > 0.0 && cost > budget)
                .then(|| format!("session cost ~${cost:.3} passed the ${budget:.2} budget note (research.session_budget_warn)"))
        });
        let Some(st) = self.anachronism_deep.as_mut() else { return };
        let next = if stopped.is_some() { None } else { st.run.next() };
        let ai = next.map(|_| {
            crate::ai::AiClient::from_config(&self.cfg.llm)
                .map_err(|e| format!("no LLM provider: {e}"))
                .and_then(|ai| ai.resolve_provider(&self.cfg.llm, None).map(|(m, _)| (ai.client.clone(), m.to_string())).map_err(|e| format!("provider: {e}")))
        });
        if let Some(Err(e)) = &ai {
            stopped = Some(e.clone());
        }
        let Some(st) = self.anachronism_deep.as_mut() else { return };
        match (next, ai) {
            (Some(job), Some(Ok((client, model)))) if stopped.is_none() => {
                let (lang, _note) = crate::prose::resolve_prose_language(None, &self.cfg.language);
                let language = super::extract::language_name(&lang);
                let j = &st.run.jobs[job];
                let (system, user) = super::anachronism_deep::prompts(j, language);
                let rx = spawn_chat_stream(client, model.clone(), Some(system), Vec::new(), user.clone(), llm::CATEGORY);
                let done = st.run.summary.read + 1;
                self.status_message = Some(format!("anachronism --deep: {done}/{} — {}", done + st.run.calls(), j.path));
                st.call = Some(AnachronismDeepCall { rx, buf: String::new(), model, user, job });
            }
            _ => {
                let AnachronismDeepState { mut plan, mut run, preview_idx, .. } = self.anachronism_deep.take().unwrap();
                if let Some(why) = stopped {
                    run.stop(why);
                }
                run.finish(&mut plan);
                self.maybe_warn_budget();
                let prompt = format!("/anachronism {} --deep", plan.scope);
                self.start_anachronism_lookups(plan, prompt, Some(preview_idx));
            }
        }
    }

    /// Drain the `--deep` call under way; on completion file the reply and
    /// start the next chapter. A stream error ends the deep pass (the lookups
    /// and the report still run on what was gathered).
    fn poll_anachronism_deep(&mut self) {
        let Some(AnachronismDeepCall { rx, buf, .. }) = self.anachronism_deep.as_mut().and_then(|s| s.call.as_mut()) else { return };
        let mut done = None;
        let mut failed = None;
        loop {
            match rx.try_recv() {
                Ok(StreamMsg::Token(t)) => buf.push_str(&t),
                Ok(StreamMsg::Done(u)) => {
                    done = Some(u);
                    break;
                }
                Ok(StreamMsg::Error(e)) => {
                    failed = Some(e);
                    break;
                }
                Err(mpsc::error::TryRecvError::Disconnected) => {
                    failed = Some("the stream closed".to_string());
                    break;
                }
                Err(mpsc::error::TryRecvError::Empty) => break,
            }
        }
        if let Some(why) = failed {
            let path = self
                .anachronism_deep
                .as_mut()
                .and_then(|s| s.call.take().map(|c| s.run.jobs[c.job].path.clone()))
                .unwrap_or_default();
            self.advance_anachronism_deep(Some(format!("provider failed on {path}: {why}")));
            return;
        }
        let Some(usage) = done else { return };
        let Some(st) = self.anachronism_deep.as_mut() else { return };
        let Some(call) = st.call.take() else { return };
        let (cost, exact) = llm::cost_for(&self.cfg.cost, &call.model, usage, &call.user, &call.buf);
        self.session_cost += cost;
        self.session_cost_exact &= exact;
        let n = st.run.record(&self.layout, call.job, &call.buf);
        let line = format!("  {} — {n} term(s)\n", st.run.jobs[call.job].path);
        if let Some(t) = self.chat_history.get_mut(st.preview_idx) {
            t.response.push_str(&line);
        }
        self.advance_anachronism_deep(None);
    }

    fn poll_anachronism(&mut self) {
        let Some(st) = self.anachronism.as_mut() else { return };
        let (cache, looked_up, errors) = match st.rx.try_recv() {
            Ok(r) => r,
            Err(mpsc::error::TryRecvError::Empty) => return,
            Err(mpsc::error::TryRecvError::Disconnected) => {
                let st = self.anachronism.take().unwrap();
                if let Some(t) = self.chat_history.get_mut(st.preview_idx) {
                    t.streaming = false;
                    t.response.push_str("\nThe lookup ended without a result.\n");
                }
                self.status_message = Some("anachronism: lookup cancelled".to_string());
                return;
            }
        };
        let AnachronismState { plan, preview_idx, .. } = self.anachronism.take().unwrap();
        if looked_up > 0 {
            if let Err(e) = cache.save(&self.layout) {
                self.status_message = Some(format!("anachronism: cache not saved: {e}"));
            }
        }
        let outcome = anachronism::compare(&plan, &cache, chrono::Utc::now(), looked_up);
        let hits = outcome.findings.iter().filter(|f| f.kind == anachronism::FindingKind::Hit).count();
        let mut body = anachronism::render_report(&plan, &outcome, &errors, true);
        if let Err(e) = anachronism::remember(&self.layout, &self.store, &plan, &outcome) {
            body.push_str(&format!("\nfindings not kept: {e}\n"));
        }
        if let Some(t) = self.chat_history.get_mut(preview_idx) {
            t.response = body;
            t.streaming = false;
        }
        self.chat_scroll = 0;
        self.status_message = Some(format!("anachronism: {hits} hit(s), {} dissolved · {looked_up} looked up", outcome.findings.len() - hits));
    }

    /// 3.24 RESRCH-ANSWER (ANSWER-C) — `/drift [book|book/chapter|all]`: re-judge
    /// every citation whose paragraph changed since it was cited. One Confront
    /// call per paragraph, findings recorded as they arrive, flags cleared only
    /// after the `y` confirm (decision D4).
    fn run_drift(&mut self, arg: Option<&str>) {
        if self.drift.is_some() || self.drift_review.is_some() {
            self.status_message = Some("drift: a run is still in progress (y / n to finish the review)".to_string());
            return;
        }
        if self.answer_in_flight() {
            self.status_message = Some("a response is already in flight".to_string());
            return;
        }
        let scope = arg.map(str::trim).filter(|s| !s.is_empty()).unwrap_or("all").to_string();
        let cands = match drift::candidates(&self.store, &self.layout, &self.hierarchy, &scope) {
            Ok(c) => c,
            Err(e) => {
                self.status_message = Some(format!("drift: {e}"));
                return;
            }
        };
        if cands.is_empty() {
            self.chat_history.push(ChatTurn::with_response(
                format!("/drift {scope}"),
                format!("No flagged citation under `{scope}` — nothing to judge. (/stale lists the flags; a flag appears when a cited paragraph is saved with different text.)"),
            ));
            self.chat_scroll = 0;
            return;
        }
        let provider_ok = crate::ai::AiClient::from_config(&self.cfg.llm)
            .ok()
            .and_then(|ai| ai.resolve_provider(&self.cfg.llm, None).ok())
            .is_some();
        if !provider_ok {
            self.status_message = Some("drift: no LLM provider for the judge — configure `llm` first".to_string());
            return;
        }
        let mut preview = ChatTurn::new(format!("/drift {scope}"));
        preview.response = drift::render_plan(&scope, &cands);
        preview.streaming = true;
        self.chat_history.push(preview);
        self.chat_scroll = 0;
        let preview_idx = self.chat_history.len() - 1;
        self.drift = Some(DriftState { scope, queue: cands.into(), current: None, judged: Vec::new(), preview_idx });
        self.drift_next();
    }

    /// Start the judge on the next changed paragraph, or finish the run.
    fn drift_next(&mut self) {
        let next = match self.drift.as_mut() {
            Some(st) => st.queue.pop_front(),
            None => return,
        };
        let Some(c) = next else {
            self.finish_drift();
            return;
        };
        let ai = match crate::ai::AiClient::from_config(&self.cfg.llm) {
            Ok(a) => a,
            Err(_) => {
                self.finish_drift_aborted("no LLM provider for the judge");
                return;
            }
        };
        let (model, _env) = match ai.resolve_provider(&self.cfg.llm, None) {
            Ok(m) => m,
            Err(_) => {
                self.finish_drift_aborted("LLM provider error");
                return;
            }
        };
        let (lang, _note) = crate::prose::resolve_prose_language(None, &self.cfg.language);
        let language = super::extract::language_name(&lang);
        let (system, user) = c.prompts(language);
        let rx = spawn_chat_stream(ai.client.clone(), model.to_string(), Some(system), Vec::new(), user.clone(), llm::CATEGORY);
        let to_go = self.drift.as_ref().map(|st| st.queue.len()).unwrap_or(0);
        self.status_message = Some(format!(
            "drift: judging {} ({} link{})… {to_go} to go",
            c.path,
            c.links.len(),
            if c.links.len() == 1 { "" } else { "s" }
        ));
        if let Some(st) = self.drift.as_mut() {
            st.current = Some(DriftCall { candidate: c, rx, buf: String::new(), model: model.to_string(), user });
        }
    }

    fn poll_drift(&mut self) {
        let (done, aborted, path) = {
            let Some(st) = self.drift.as_mut() else { return };
            let Some(call) = st.current.as_mut() else { return };
            let mut done = None;
            let mut aborted: Option<String> = None;
            loop {
                match call.rx.try_recv() {
                    Ok(StreamMsg::Token(t)) => call.buf.push_str(&t),
                    Ok(StreamMsg::Done(usage)) => {
                        done = Some(usage);
                        break;
                    }
                    // Keep the provider's words: "judge interrupted" alone
                    // hid a bad API key behind a shrug.
                    Ok(StreamMsg::Error(e)) => {
                        aborted = Some(e);
                        break;
                    }
                    Err(mpsc::error::TryRecvError::Disconnected) => {
                        aborted = Some("the judge stream closed".to_string());
                        break;
                    }
                    Err(mpsc::error::TryRecvError::Empty) => break,
                }
            }
            (done, aborted, call.candidate.path.clone())
        };
        if let Some(why) = aborted {
            self.finish_drift_aborted(&format!("judge interrupted at {path}: {why}"));
            return;
        }
        let Some(usage) = done else { return };
        let Some(DriftCall { candidate, buf, model, user, .. }) = self.drift.as_mut().and_then(|st| st.current.take()) else { return };
        // One provider call per paragraph: it counts toward the session cost
        // like any other (3.24 stability — `/drift` used to show $0).
        let (cost, exact) = llm::cost_for(&self.cfg.cost, &model, usage, &user, &buf);
        self.session_cost += cost;
        self.session_cost_exact &= exact;
        let v = drift::verdicts(&buf, &candidate);
        // Findings are observations: recorded now, whatever the confirm says.
        if let Err(e) = drift::record_findings(&self.store, &self.layout, &candidate, &v) {
            self.status_message = Some(format!("drift: recording findings failed: {e}"));
        }
        if let Some(st) = self.drift.as_mut() {
            st.judged.push(drift::Judged { candidate, verdicts: v, cleared: Vec::new() });
        }
        self.drift_next();
    }

    fn drift_set_preview(&mut self, idx: usize, prompt: &str, report: String) {
        match self.chat_history.get_mut(idx) {
            Some(t) if t.prompt == prompt => {
                t.response = report;
                t.streaming = false;
            }
            _ => self.chat_history.push(ChatTurn::with_response(prompt.to_string(), report)),
        }
        self.chat_scroll = 0;
    }

    fn finish_drift(&mut self) {
        let Some(st) = self.drift.take() else { return };
        let pending = st
            .judged
            .iter()
            .flat_map(|j| j.verdicts.iter())
            .filter(|v| v.verdict == drift::Verdict::StillSupported)
            .count();
        let report = drift::render_report(&st.scope, &st.judged, Some(pending));
        let prompt = format!("/drift {}", st.scope);
        self.drift_set_preview(st.preview_idx, &prompt, report);
        let t = drift::tally(&st.judged);
        if pending > 0 {
            self.status_message = Some(format!(
                "drift: {pending} still supported — y clears the flag{}, n keeps · {} contradict{}",
                if pending == 1 { "" } else { "s" },
                t.contradicted,
                if t.contradicted == 1 { "s" } else { "" }
            ));
            self.drift_review = Some(DriftReview { scope: st.scope, judged: st.judged, preview_idx: st.preview_idx });
        } else {
            self.status_message = Some(format!(
                "drift: {} paragraph{} judged · {} contradict{} · nothing to clear",
                t.paragraphs,
                if t.paragraphs == 1 { "" } else { "s" },
                t.contradicted,
                if t.contradicted == 1 { "s" } else { "" }
            ));
        }
    }

    fn finish_drift_aborted(&mut self, why: &str) {
        let Some(st) = self.drift.take() else { return };
        let left = st.queue.len() + usize::from(st.current.is_some());
        let mut report = if st.judged.is_empty() { String::new() } else { drift::render_report(&st.scope, &st.judged, Some(0)) };
        report.push_str(&format!(
            "\n/drift stopped: {why} — {left} paragraph{} not judged; no flag was cleared.\n",
            if left == 1 { "" } else { "s" }
        ));
        let prompt = format!("/drift {}", st.scope);
        self.drift_set_preview(st.preview_idx, &prompt, report);
        self.status_message = Some(format!("drift: {why}"));
    }

    /// `y` clears every still-supported flag (re-cite with the current
    /// fingerprint); `n` / Esc keeps them all. Anything else repeats the hint.
    fn drift_review_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Char('y') | KeyCode::Char('Y') => {
                let Some(mut rv) = self.drift_review.take() else { return };
                let mut failed = 0usize;
                for j in rv.judged.iter_mut() {
                    match drift::clear_supported(&self.store, &j.candidate, &j.verdicts) {
                        Ok(c) => j.cleared = c,
                        Err(_) => failed += 1,
                    }
                }
                let t = drift::tally(&rv.judged);
                let report = drift::render_report(&rv.scope, &rv.judged, Some(0));
                let prompt = format!("/drift {}", rv.scope);
                self.drift_set_preview(rv.preview_idx, &prompt, report);
                self.status_message = Some(if failed == 0 {
                    format!("drift: {} flag{} cleared — fingerprint refreshed", t.cleared, if t.cleared == 1 { "" } else { "s" })
                } else {
                    format!("drift: {} cleared, {failed} paragraph{} failed to re-cite", t.cleared, if failed == 1 { "" } else { "s" })
                });
            }
            // The report under review lives in the chat pane; reading it
            // must not wait for the decision.
            KeyCode::Up | KeyCode::Char('k') => self.chat_scroll = self.chat_scroll.saturating_add(1),
            KeyCode::Down | KeyCode::Char('j') => self.chat_scroll = self.chat_scroll.saturating_sub(1),
            KeyCode::PageUp => self.chat_scroll = self.chat_scroll.saturating_add(10),
            KeyCode::PageDown => self.chat_scroll = self.chat_scroll.saturating_sub(10),
            KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
                let Some(rv) = self.drift_review.take() else { return };
                let mut report = drift::render_report(&rv.scope, &rv.judged, Some(0));
                report.push_str("\nFlags kept — re-cite by hand (Ctrl+V = in the editor) or run /drift again later.\n");
                let prompt = format!("/drift {}", rv.scope);
                self.drift_set_preview(rv.preview_idx, &prompt, report);
                self.status_message = Some("drift: flags kept".to_string());
            }
            _ => {
                self.status_message = Some("drift: y clears the still-supported flags · n keeps them".to_string());
            }
        }
    }

    /// RESRCH-5 (R5-E) — `/upgrade [facts/path]`: try to re-ground a `model` fact
    /// on a structured source (Wikidata / scholarly, via the triangulation engine)
    /// and, when corroborated, **raise its provenance tier**. The fact text is
    /// never changed — only the provenance. Bare targets the selected fact.
    fn start_upgrade(&mut self, path: Option<&str>) {
        if self.answer_in_flight() {
            self.status_message = Some("a response is already in flight".to_string());
            return;
        }
        let target = match path {
            Some(p) if !p.trim().is_empty() => match self.resolve_insertion_target(TargetBook::Facts, Some(p)) {
                Ok(t) => t,
                Err(e) => {
                    self.status_message = Some(e);
                    return;
                }
            },
            _ => self.facts_tree.selected(),
        };
        let Some(id) = target else {
            self.status_message =
                Some("usage: /upgrade [facts/path] — or select a model fact in the tree".to_string());
            return;
        };
        let origin = self
            .fact_provenance
            .for_node(&id.to_string())
            .map(|r| r.origin.clone())
            .unwrap_or_else(|| "model".to_string());
        if upgrade::is_structured(&origin) {
            self.status_message = Some(format!("already structured ({origin}) — nothing to upgrade"));
            return;
        }
        let claim = match self.store.get_content(id) {
            Ok(Some(b)) => String::from_utf8_lossy(&b).trim().to_string(),
            _ => String::new(),
        };
        if claim.is_empty() {
            self.status_message = Some("/upgrade: select a fact paragraph with text".to_string());
            return;
        }
        if upgrade::enabled_sources(&self.cfg).is_empty() {
            self.status_message = Some("/upgrade: no structured sources enabled".to_string());
            return;
        }
        let loc = self.hierarchy.get(id).map(|n| self.hierarchy.slug_path(n)).unwrap_or_default();
        let mut preview = ChatTurn::new(format!("/upgrade {loc}"));
        preview.streaming = true;
        self.chat_history.push(preview);
        self.chat_scroll = 0;
        let preview_idx = Some(self.chat_history.len() - 1);
        self.spawn_upgrade_gather(id, claim, loc, preview_idx);
    }

    /// Start one fact's gather (Wikidata / OpenAlex / arXiv, keyless) and park
    /// it in `self.upgrade`; `poll_upgrade` takes it from there. Shared by the
    /// single `/upgrade` and `/upgrade all` (3.24 ANSWER-E).
    fn spawn_upgrade_gather(&mut self, id: Uuid, claim: String, loc: String, preview_idx: Option<usize>) {
        let wd_cfg = self.cfg.research.wikidata.clone();
        let sc_cfg = self.cfg.research.scholarly.clone();
        let code = super::anachronism::language_code(&self.cfg);
        let q = claim.clone();
        let (tx, rx) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            let _ = tx.send(upgrade::gather(wd_cfg, sc_cfg, q, code).await);
        });
        self.upgrade = Some(UpgradeState { node_id: id, claim, query: loc, phase: UpgradePhase::Gather(rx), preview_idx });
        self.status_message = Some("upgrade: gathering structured evidence…".to_string());
    }

    /// 3.24 ANSWER-E — `/upgrade all [facts/path] [--max N] [--dry-run]`: the
    /// single `/upgrade` over every `model` fact under the target (default the
    /// whole Facts book), at most `--max` (default 25) this run, stopping early
    /// when the session passes `research.session_budget_warn`. Prints the plan
    /// first (and only the plan with `--dry-run`), then a table.
    fn start_upgrade_all(&mut self, path: Option<&str>, max: Option<usize>, dry_run: bool) {
        if self.answer_in_flight() {
            self.status_message = Some("a response is already in flight".to_string());
            return;
        }
        let max = max.unwrap_or(upgrade::DEFAULT_MAX);
        let plan = match upgrade::plan(&self.store, &self.hierarchy, &self.fact_provenance, &self.cfg, path, max) {
            Ok(p) => p,
            Err(e) => {
                self.status_message = Some(format!("/upgrade all: {e}"));
                return;
            }
        };
        let scope = plan.scope.clone();
        if plan.candidates.is_empty() {
            self.status_message = Some(format!("no model fact under `{scope}` — nothing to upgrade"));
            return;
        }
        let plan_text = upgrade::render_plan(&plan);
        if dry_run {
            self.chat_history.push(ChatTurn::with_response(format!("/upgrade all {scope} --dry-run"), plan_text));
            self.chat_scroll = 0;
            self.status_message = Some(format!("dry run — {} judge call(s) would be made, nothing changed", plan.calls()));
            return;
        }
        let mut preview = ChatTurn::new(format!("/upgrade all {scope}"));
        preview.response = plan_text;
        preview.streaming = true;
        self.chat_history.push(preview);
        self.chat_scroll = 0;
        let preview_idx = self.chat_history.len() - 1;
        self.upgrade_all = Some(UpgradeAllState {
            scope,
            queue: plan.candidates.into_iter().collect(),
            rows: Vec::new(),
            max: plan.max,
            preview_idx,
        });
        self.advance_upgrade_all(None);
    }

    /// Start the next fact of `/upgrade all`, or finish the run: the queue is
    /// empty, `--max` is reached, the session budget is passed, or `stopped`
    /// names a provider failure.
    fn advance_upgrade_all(&mut self, stopped: Option<String>) {
        let budget = self.cfg.research.session_budget_warn;
        let cost = self.session_cost;
        let next = {
            let Some(st) = self.upgrade_all.as_mut() else { return };
            let stopped = stopped.or_else(|| {
                (budget > 0.0 && cost > budget)
                    .then(|| format!("session cost ~${cost:.3} passed the ${budget:.2} budget note (research.session_budget_warn)"))
            });
            match stopped {
                Some(why) => Err(Some(why)),
                None if st.rows.len() >= st.max => Err(None),
                None => match st.queue.pop_front() {
                    Some(c) => Ok((c, st.rows.len() + 1, st.max.min(st.rows.len() + 1 + st.queue.len()))),
                    None => Err(None),
                },
            }
        };
        match next {
            Ok((c, n, total)) => {
                self.status_message = Some(format!("upgrade all: {n}/{total} — {}", c.path));
                self.spawn_upgrade_gather(c.node, c.claim, c.path, None);
            }
            Err(why) => self.finish_upgrade_all(why),
        }
    }

    /// Replace the `/upgrade all` preview with the table.
    fn finish_upgrade_all(&mut self, stopped: Option<String>) {
        let Some(st) = self.upgrade_all.take() else { return };
        let t = upgrade::tally(&st.rows, st.queue.len());
        let report = upgrade::render_report(&st.scope, &st.rows, &t, stopped.as_deref());
        match self.chat_history.get_mut(st.preview_idx) {
            Some(turn) => {
                turn.response = report;
                turn.streaming = false;
            }
            None => self.chat_history.push(ChatTurn::with_response(format!("/upgrade all {}", st.scope), report)),
        }
        self.chat_scroll = 0;
        self.status_message = Some(format!(
            "upgrade all: {} upgraded · {} no corroboration · {} contradicted · {} skipped",
            t.upgraded, t.no_corroboration, t.contradicted, t.skipped
        ));
        self.maybe_warn_budget();
    }

    /// A provider failure ends the single `/upgrade` as "skipped" and stops a
    /// `/upgrade all` run (the next call would fail the same way).
    fn abort_upgrade(&mut self, why: &str) {
        if self.upgrade_all.is_some() {
            if let Some(up) = self.upgrade.take() {
                if let Some(st) = self.upgrade_all.as_mut() {
                    st.rows.push(upgrade::Row { node: up.node_id, path: up.query, outcome: upgrade::Outcome::Skipped(why.to_string()) });
                }
            }
            self.finish_upgrade_all(Some(why.to_string()));
        } else {
            self.finish_upgrade(upgrade::Outcome::Skipped(why.to_string()));
        }
    }

    /// Drive the `/upgrade` pipeline: gather → judge → (on corroboration) raise
    /// the fact's provenance tier.
    fn poll_upgrade(&mut self) {
        // Phase 1 — evidence gathered?
        let gathered =
            if let Some(UpgradeState { phase: UpgradePhase::Gather(rx), .. }) = self.upgrade.as_mut() {
                match rx.try_recv() {
                    Ok(e) => Some(Ok(e)),
                    Err(mpsc::error::TryRecvError::Empty) => return,
                    Err(_) => Some(Err(())),
                }
            } else {
                None
            };
        if let Some(res) = gathered {
            match res {
                // BUG-5 — finalise the preview turn (not just drop state) so its
                // spinner resolves instead of streaming forever.
                Err(()) => self.finish_upgrade(upgrade::Outcome::Skipped("evidence gathering failed".to_string())),
                Ok(ev) if ev.is_empty() => self.finish_upgrade(upgrade::no_evidence()),
                Ok(ev) => {
                    let claim = self.upgrade.as_ref().unwrap().claim.clone();
                    self.start_upgrade_judge(&claim, &ev);
                }
            }
            return;
        }
        // Phase 2 — the judge stream. BUG-4 — a clean `Done` yields a verdict; an
        // `Error`/`Disconnected` mid-stream must NOT parse the partial buffer as a
        // verdict (it could raise the tier on half the evidence).
        let preview_idx = self.upgrade.as_ref().and_then(|u| u.preview_idx);
        let mut done = false;
        let mut usage = None;
        let mut aborted: Option<String> = None;
        let mut new_tokens = String::new();
        if let Some(UpgradeState { phase: UpgradePhase::Judge { rx, buf, .. }, .. }) = self.upgrade.as_mut() {
            loop {
                match rx.try_recv() {
                    Ok(StreamMsg::Token(t)) => {
                        new_tokens.push_str(&t);
                        buf.push_str(&t);
                    }
                    Ok(StreamMsg::Done(u)) => {
                        done = true;
                        usage = u;
                        break;
                    }
                    Ok(StreamMsg::Error(e)) => {
                        aborted = Some(e);
                        break;
                    }
                    Err(mpsc::error::TryRecvError::Disconnected) => {
                        aborted = Some("the judge stream closed".to_string());
                        break;
                    }
                    Err(mpsc::error::TryRecvError::Empty) => break,
                }
            }
        } else {
            return;
        }
        if !new_tokens.is_empty() {
            if let Some(i) = preview_idx {
                if let Some(t) = self.chat_history.get_mut(i) {
                    t.response.push_str(&new_tokens);
                }
            }
        }
        if let Some(why) = aborted {
            self.abort_upgrade(&format!("judge interrupted — not upgraded ({why})"));
            return;
        }
        if !done {
            return;
        }
        let (buf, model, user, cand) = match self.upgrade.as_ref() {
            Some(UpgradeState { phase: UpgradePhase::Judge { buf, model, user, .. }, node_id, claim, query, .. }) => (
                buf.clone(),
                model.clone(),
                user.clone(),
                upgrade::Candidate { node: *node_id, path: query.clone(), claim: claim.clone() },
            ),
            _ => return,
        };
        // The judge call is a provider call like any other: it counts toward the
        // session cost that gates `/upgrade all` (3.24 ANSWER-E).
        let (cost, exact) = llm::cost_for(&self.cfg.cost, &model, usage, &user, &buf);
        self.session_cost += cost;
        self.session_cost_exact &= exact;
        let outcome = upgrade::settle(&self.layout, &cand, upgrade::judgement(&buf), &self.thread.name);
        if matches!(outcome, upgrade::Outcome::Upgraded(_)) {
            self.fact_provenance = super::provenance::Provenance::load(&self.layout);
        }
        self.finish_upgrade(outcome);
    }

    /// Spawn the `/upgrade` corroboration-judge over the gathered evidence.
    fn start_upgrade_judge(&mut self, claim: &str, evidence: &[(String, String)]) {
        // BUG-5 — on a provider error, finalise the preview turn (spinner off)
        // rather than dropping state and leaving it streaming forever.
        let ai = match crate::ai::AiClient::from_config(&self.cfg.llm) {
            Ok(a) => a,
            Err(_) => {
                self.abort_upgrade("no LLM provider for the judge");
                return;
            }
        };
        let (model, _env) = match ai.resolve_provider(&self.cfg.llm, None) {
            Ok(m) => m,
            Err(_) => {
                self.abort_upgrade("LLM provider error");
                return;
            }
        };
        let (lang, _note) = crate::prose::resolve_prose_language(None, &self.cfg.language);
        let language = super::extract::language_name(&lang);
        let (system, user) = upgrade::judge_prompts(claim, evidence, language);
        let rx = spawn_chat_stream(ai.client.clone(), model.to_string(), Some(system), Vec::new(), user.clone(), llm::CATEGORY);
        if let Some(up) = self.upgrade.as_mut() {
            up.phase = UpgradePhase::Judge { rx, buf: String::new(), model: model.to_string(), user };
        }
        self.status_message = Some(format!("upgrade: judging {} source(s)…", evidence.len()));
    }

    /// Finalise one `/upgrade`: the writes already happened in `upgrade::settle`
    /// (the text is never touched); this reports. Inside `/upgrade all` the
    /// outcome becomes a table row and the next fact starts.
    fn finish_upgrade(&mut self, outcome: upgrade::Outcome) {
        let Some(up) = self.upgrade.take() else { return };
        if let Some(st) = self.upgrade_all.as_mut() {
            let line = format!("  {} {}  {}\n", outcome.glyph(), up.query, outcome.describe());
            st.rows.push(upgrade::Row { node: up.node_id, path: up.query, outcome });
            let idx = st.preview_idx;
            if let Some(t) = self.chat_history.get_mut(idx) {
                t.response.push_str(&line);
            }
            self.advance_upgrade_all(None);
            return;
        }
        let (report, status) = match &outcome {
            upgrade::Outcome::Upgraded(origin) => (
                format!("[/upgrade] ✓ corroborated by {origin} — provenance raised to `{origin}` (the fact text is unchanged)."),
                format!("upgraded → {origin}"),
            ),
            upgrade::Outcome::Contradicted(why) => {
                let tail = if why.is_empty() { String::new() } else { format!(" — {why}") };
                (
                    format!("[/upgrade] ✗ a structured source contradicts the claim{tail}; stays `model`. A research_upgrade Output row marks the fact — /confront or /triangulate it."),
                    "contradicted — not upgraded".to_string(),
                )
            }
            upgrade::Outcome::NoCorroboration(why) => (
                format!("[/upgrade] — {why}; stays `model`. Verify it by hand, or /triangulate it."),
                "not upgraded".to_string(),
            ),
            upgrade::Outcome::Skipped(why) => (format!("[/upgrade] — {why}; stays `model`."), "not upgraded".to_string()),
        };
        match up.preview_idx.and_then(|i| self.chat_history.get_mut(i)) {
            Some(turn) => {
                turn.response = report;
                turn.streaming = false;
            }
            None => self.chat_history.push(ChatTurn::with_response("/upgrade".to_string(), report)),
        }
        self.chat_scroll = 0;
        self.status_message = Some(status);
    }

    /// `/sources` — list each Facts node with its recorded provenance (T-P3).
    fn run_sources(&mut self) {
        let prov = super::provenance::Provenance::load(&self.layout);
        let Some(book_id) = self.facts_tree.root else {
            self.status_message = Some("no Facts book".to_string());
            return;
        };
        let mut out = String::new();
        let mut n = 0usize;
        for id in self.hierarchy.collect_subtree(book_id) {
            let Some(node) = self.hierarchy.get(id) else { continue };
            if node.kind != crate::store::NodeKind::Paragraph {
                continue;
            }
            let loc = self.hierarchy.slug_path(node);
            match prov.for_node(&id.to_string()) {
                Some(rec) => out.push_str(&format!("• {loc}\n    {}\n", rec.summary())),
                None => out.push_str(&format!("• {loc}\n    (no recorded source)\n")),
            }
            n += 1;
        }
        if n == 0 {
            out = "No facts yet.".to_string();
        }
        self.chat_history
            .push(ChatTurn::with_response(format!("[/sources — {n} fact(s)]"), out));
        self.chat_scroll = 0;
    }

    /// `/import <path>` (R2-B) — read a Markdown / text / PDF file, chunk it, and
    /// embed the chunks into the shared vector store as research sources, so they
    /// ground answers and `/fact` can cite them.
    fn run_import(&mut self, path: &str) {
        // READ-D — `/import zotero [path] [--collection NAME] [--dry-run]`.
        let trimmed = path.trim();
        if trimmed.eq_ignore_ascii_case("zotero") || trimmed.to_ascii_lowercase().starts_with("zotero ") {
            self.run_import_zotero(trimmed[6..].trim());
            return;
        }
        let p = std::path::Path::new(path);
        let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        if matches!(ext.as_str(), "bib" | "bibtex" | "json") {
            // R3-D — a BibTeX / CSL-JSON file imports its entries into the Sources book.
            let result = if ext == "json" {
                import_csl_json(&self.cfg, &self.store, p)
            } else {
                import_bibtex(&self.cfg, &self.store, p)
            };
            match result {
                Ok((added, total)) => {
                    self.reload_hierarchy();
                    self.status_message =
                        Some(format!("✓ imported {added}/{total} citation(s) → Sources"));
                }
                Err(e) => self.status_message = Some(format!("citation import: {e}")),
            }
            return;
        }
        if p.is_dir() {
            // Folder / vault import (R3-D, brought forward): recurse over the
            // supported files.
            let mut files = 0usize;
            let mut chunks = 0usize;
            let mut errors = 0usize;
            // 3.26 (audit S11) — symlinks are not followed.
            for fp in super::imports::importable_files(p) {
                match self.import_one_file(&fp) {
                    Ok(r) => {
                        files += 1;
                        chunks += r.chunks;
                    }
                    Err(_) => errors += 1,
                }
            }
            self.status_message = Some(format!(
                "✓ imported {files} file(s), {chunks} chunk(s) from `{}`{}",
                p.display(),
                if errors > 0 { format!(" ({errors} skipped)") } else { String::new() }
            ));
            return;
        }
        match self.import_one_file(p) {
            Ok(r) => {
                self.status_message =
                    Some(format!("✓ imported `{}` — {} chunk(s) as a research source", r.name, r.chunks));
            }
            Err(e) => self.status_message = Some(format!("import: {e}")),
        }
    }

    /// Read + chunk + embed one file as a research source; returns the chunk
    /// count. Re-import drops the same-named source's previous chunks first.
    fn import_one_file(&mut self, p: &std::path::Path) -> std::result::Result<super::imports::FileImport, String> {
        // 3.26 (audit C6) — the shared all-or-nothing path.
        super::imports::import_file(
            &self.layout,
            &self.store,
            self.cfg.research.import_chunk_chars,
            p,
            &self.thread.name,
            false,
        )
        .map_err(|e| e.to_string())
    }

    /// `/import` (bare) — list the imported research sources.
    fn run_imports_list(&mut self) {
        let store = super::imports::Imports::load(&self.layout);
        let mut out = String::new();
        if store.sources.is_empty() {
            out.push_str("No documents imported. Use /import <path> (md / txt / pdf).");
        } else {
            for s in store.sources.values() {
                out.push_str(&format!("• {} — {} chunk(s)\n    {}\n", s.name, s.chunks, s.path));
            }
            out.push_str("─────\n/forget <name> removes one.");
        }
        self.chat_history.push(ChatTurn::with_response(
            format!("[/import — {} source(s)]", store.sources.len()),
            out,
        ));
        self.chat_scroll = 0;
    }

    /// `/forget <name>` — drop an imported source's chunks from the index.
    fn run_forget(&mut self, name: &str) {
        let key = super::imports::source_name(std::path::Path::new(name));
        let mut store = super::imports::Imports::load(&self.layout);
        // Accept either the slug or the raw name as typed.
        let found = store.sources.remove(name).or_else(|| store.sources.remove(&key));
        match found {
            Some(src) => {
                for id in &src.doc_ids {
                    if let Ok(uuid) = uuid::Uuid::parse_str(id) {
                        let _ = self.store.raw().delete_document(uuid);
                    }
                }
                let _ = store.save(&self.layout);
                self.status_message = Some(format!("forgot `{}` ({} chunk(s))", src.name, src.doc_ids.len()));
            }
            None => self.status_message = Some(format!("no imported source named `{name}`")),
        }
    }

    /// `/calc <expr>` (R3-C) — evaluate a deterministic Bund expression
    /// (constants + unit conversions in the `calc.*` words). The result is its
    /// own proof; a `/fact` from it records `origin=computed` (no gate).
    fn run_calc(&mut self, expr: &str) {
        let expr = expr.trim();
        if expr.is_empty() {
            self.status_message =
                Some("usage: /calc <expr>  e.g. /calc 100 mi2km   ·   /calc 4.2 ly2km".to_string());
            return;
        }
        // R4-D — clear any stale World-read trail before evaluating.
        let _ = crate::scripting::take_world_reads();
        match crate::scripting::eval(expr) {
            Ok(out) => {
                let world_reads = crate::scripting::take_world_reads();
                let mut body = String::new();
                if !out.stdout.trim().is_empty() {
                    body.push_str(out.stdout.trim());
                    body.push('\n');
                }
                // R4-D — echo each World fact this calc read, transparently.
                for (path, rendered) in &world_reads {
                    body.push_str(&format!("world: {path} = {rendered}\n"));
                }
                match &out.top {
                    Some(v) => body.push_str(&format!("= {}", crate::scripting::format_value(v))),
                    None if body.is_empty() => body.push_str("(no result)"),
                    None => {}
                }
                let mut turn = ChatTurn::with_response(format!("/calc {expr}"), body);
                turn.computed = true;
                // R4-D — a World-grounded calc cites its source paths in provenance.
                if !world_reads.is_empty() {
                    let paths: Vec<&str> = world_reads.iter().map(|(p, _)| p.as_str()).collect();
                    turn.world_detail = format!("world:{}", paths.join(","));
                }
                self.chat_history.push(turn);
                self.chat_scroll = 0;
                let note = if world_reads.is_empty() {
                    "computed (deterministic) — /fact to record it"
                } else {
                    "computed from World facts — /fact to record it"
                };
                self.status_message = Some(note.to_string());
            }
            Err(e) => self.status_message = Some(format!("calc: {e}")),
        }
    }

    /// `/world [layer]` (R3-C) — surface the project's own World-simulation facts
    /// (WORLD-4). Bare lists the layers; `/world <layer>` shows that layer's facts
    /// (read from the materialized book, or recomputed from `world.hjson`). A
    /// `/fact` from it records `origin=simulation` and skips the gate.
    fn run_world(&mut self, arg: &str) {
        const LAYERS: [&str; 5] = ["Astronomy", "Geology", "Climate", "Hydrology", "Demographics"];
        let arg = arg.trim();
        if arg.is_empty() {
            let mut body = String::from("World layers — use /world <layer>:\n");
            for l in LAYERS {
                let has = crate::world::calc_read::chapter(&self.store, l).is_some();
                body.push_str(&format!("• {l}{}\n", if has { "" } else { "  (no data)" }));
            }
            body.push_str("\nA /fact from a /world result records origin=simulation (deterministic).");
            self.chat_history.push(ChatTurn::with_response("/world".to_string(), body));
            self.chat_scroll = 0;
            return;
        }
        match crate::world::calc_read::chapter(&self.store, arg) {
            Some(json) => {
                let pretty = serde_json::to_string_pretty(&json).unwrap_or_default();
                let clipped: String = pretty.chars().take(2400).collect();
                let body = format!("World / {arg}\n{clipped}");
                let mut turn = ChatTurn::with_response(format!("/world {arg}"), body);
                turn.simulation = true;
                turn.sources = vec![format!("simulation:{arg}")];
                self.chat_history.push(turn);
                self.chat_scroll = 0;
                self.status_message =
                    Some(format!("{arg} — simulation facts · /fact to record (gate-skipped)"));
            }
            None => {
                self.status_message = Some(format!(
                    "no World data for `{arg}` — try /world for the layers, or `realworld compile --materialize`"
                ));
            }
        }
    }

    /// `/web [--ingest|--chat] <query>` (R2-C) — spawn a web search; the result
    /// either grounds an LLM chat answer or is embedded as research sources.
    fn start_web(&mut self, ingest: Option<bool>, query: String) {
        if self.web.is_some() {
            self.status_message = Some("a web search is already running".to_string());
            return;
        }
        if self.answer_in_flight() {
            self.status_message = Some("a query is still streaming…".to_string());
            return;
        }
        let query = query.trim().to_string();
        if query.is_empty() {
            self.status_message = Some("usage: /web [--ingest|--chat] <query>".to_string());
            return;
        }
        if !super::web::available(&self.cfg.research.web) {
            self.status_message = Some(
                "web search not configured — set research.web (provider + key/endpoint)".to_string(),
            );
            return;
        }
        let ingest = ingest.unwrap_or_else(|| self.cfg.research.web.pipeline == "ingest");
        let web_cfg = self.cfg.research.web.clone();
        let q = query.clone();
        let (tx, rx) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            let r = super::web::search(web_cfg, q).await.map_err(|e| e.to_string());
            let _ = tx.send(r);
        });
        self.web = Some(WebState { rx, ingest, query });
        self.status_message = Some("Searching the web…".to_string());
    }

    /// `/wikidata <query>` (R3-A) — spawn a Wikidata entity fetch. The result is
    /// structured triples (no LLM); a `/fact` from it records `origin=wikidata`
    /// (+ Q-ID) and skips the fact-check gate (top of the trust ladder).
    fn start_wikidata(&mut self, query: String) {
        if self.wikidata_state.is_some() {
            self.status_message = Some("a Wikidata query is already running".to_string());
            return;
        }
        let query = query.trim().to_string();
        if query.is_empty() {
            self.status_message = Some("usage: /wikidata <query>  e.g. /wikidata Roman aqueduct".to_string());
            return;
        }
        if !super::wikidata::available(&self.cfg.research.wikidata) {
            self.status_message = Some("wikidata disabled (research.wikidata.enabled)".to_string());
            return;
        }
        let (lang, _note) = crate::prose::resolve_prose_language(None, &self.cfg.language);
        // Wikidata wants an ISO code; unsupported → English labels.
        let code = match lang.as_code() {
            "other" => "en".to_string(),
            c => c.to_string(),
        };
        let cfg = self.cfg.research.wikidata.clone();
        let q = query.clone();
        let (tx, rx) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            let r = super::wikidata::fetch(cfg, q, code).await.map_err(|e| e.to_string());
            let _ = tx.send(r);
        });
        self.wikidata_state = Some(WikidataState { rx, query });
        self.status_message = Some("Querying Wikidata…".to_string());
    }

    /// RESRCH-GUTENBERG — `/gutenberg <query>`: search the Gutendex catalogue and
    /// fetch the top public-domain book's text (async). Ingested in
    /// `poll_gutenberg` via the `/import` pipeline.
    fn start_gutenberg(&mut self, query: String) {
        if self.gutenberg_state.is_some() {
            self.status_message = Some("a Gutenberg fetch is already running".to_string());
            return;
        }
        // PG-P4 — an optional `--chapter N` selector may lead the argument.
        let (chapter, query) = parse_chapter_flag(query.trim());
        if query.is_empty() {
            self.status_message = Some("usage: /gutenberg [--chapter N] <query|PG#>".to_string());
            return;
        }
        if !super::gutenberg::available(&self.cfg.research.gutenberg) {
            self.status_message = Some("gutenberg disabled (research.gutenberg.enabled)".to_string());
            return;
        }
        let (lang, _note) = crate::prose::resolve_prose_language(None, &self.cfg.language);
        let code = match lang.as_code() {
            "other" => String::new(),
            c => c.to_string(),
        };
        let cfg = self.cfg.research.gutenberg.clone();
        let q = query.clone();
        let (tx, rx) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            let r = super::gutenberg::fetch(cfg, q, code).await.map_err(|e| e.to_string());
            let _ = tx.send(r);
        });
        self.gutenberg_state = Some(GutenbergState { rx, query, chapter });
        self.status_message = Some("Searching Project Gutenberg…".to_string());
    }

    /// Drain the in-flight Gutenberg fetch; on success, ingest the book's text as
    /// a research source (chunked, `origin=gutenberg`).
    fn poll_gutenberg(&mut self) {
        let Some(gb) = self.gutenberg_state.as_mut() else { return };
        let result = match gb.rx.try_recv() {
            Ok(r) => r,
            Err(mpsc::error::TryRecvError::Empty) => return,
            Err(mpsc::error::TryRecvError::Disconnected) => {
                self.gutenberg_state = None;
                self.status_message = Some("gutenberg: request cancelled".to_string());
                return;
            }
        };
        let GutenbergState { query, chapter, .. } = self.gutenberg_state.take().unwrap();
        let (book, text, alternatives) = match result {
            Ok(bt) => bt,
            Err(e) => {
                self.status_message = Some(format!("gutenberg: {e}"));
                return;
            }
        };
        self.ingest_gutenberg(&query, &book, &text, chapter, &alternatives);
    }

    /// Ingest a Gutenberg book's text as a `research_source` (mirrors the `/web
    /// --ingest` / `/import` embed path); `origin=gutenberg`. PG-P3 auto-cites the
    /// book; PG-P4 ingests only `chapter` when given and lists `alternatives`.
    fn ingest_gutenberg(
        &mut self,
        query: &str,
        book: &super::gutenberg::GutenbergBook,
        text: &str,
        chapter: Option<usize>,
        alternatives: &[super::gutenberg::GutenbergBook],
    ) {
        use super::imports;
        if text.trim().is_empty() {
            self.status_message = Some("gutenberg: no text extracted".to_string());
            return;
        }
        // PG-P4 — narrow to a single chapter when requested.
        let (body_text, chapter_note) = match chapter {
            // BUG-9 — chapters are 1-indexed; `--chapter 0` is invalid (it used to
            // silently ingest chapter 1 labelled "chapter 0").
            Some(0) => {
                self.status_message = Some("chapter numbers start at 1".to_string());
                return;
            }
            Some(n) => {
                let chapters = super::gutenberg::split_chapters(text);
                match chapters.get(n - 1) {
                    Some(c) => (c.clone(), format!(" · chapter {n}/{}", chapters.len())),
                    None => {
                        self.status_message =
                            Some(format!("chapter {n} out of range (book has {})", chapters.len()));
                        return;
                    }
                }
            }
            None => (text.to_string(), String::new()),
        };
        // `research.gutenberg.max_chars` applies AFTER chapter selection (fetch
        // returns the whole book), so `--chapter N` reaches late chapters of a
        // long book instead of only what fell inside the first `max_chars`.
        let body_text = super::gutenberg::cap_chars(&body_text, self.cfg.research.gutenberg.max_chars);
        let text = body_text.as_str();
        let chunk_chars = self.cfg.research.import_chunk_chars.max(200);
        let now = chrono::Utc::now().to_rfc3339();
        let name = match chapter {
            Some(n) => format!("{} ch.{n} (PG#{})", book.title, book.id),
            None => format!("{} (PG#{})", book.title, book.id),
        };
        let source_url = format!("https://www.gutenberg.org/ebooks/{}", book.id);
        let chunks = imports::chunk_text(text, chunk_chars);
        let (chunks_n, saved) = imports::ingest_chunks(
            &self.layout,
            &self.store,
            &imports::IngestSpec { name: &name, source: &source_url, thread: &self.thread.name, imported_at: &now },
            serde_json::json!({ "origin": "gutenberg", "title": book.title }),
            &chunks,
        );

        // PG-P3 — auto-cite the book as a SOURCES-1 BibEntry (feeds /bibliography).
        let mut cite_note = String::new();
        if self.cfg.research.gutenberg.auto_cite {
            let entry = book.to_bibentry();
            if let Ok(true) = add_bibentry(&self.store, &self.cfg, &entry) {
                self.reload_hierarchy();
                cite_note = format!("\nCited as `@{}` (see /bibliography).", entry.key);
            }
        }
        // PG-P4 — offer the runner-up matches for a re-run by PG id.
        let mut alt_note = String::new();
        if !alternatives.is_empty() {
            alt_note.push_str("\n\nOther matches (re-run `/gutenberg <PG#>`):");
            for a in alternatives {
                let who = a.authors.first().map(|s| format!(" — {s}")).unwrap_or_default();
                alt_note.push_str(&format!("\n  · PG#{}  {}{who}", a.id, a.title));
            }
        }

        let who = if book.authors.is_empty() { String::new() } else { format!(" · {}", book.authors.join(", ")) };
        let body = format!(
            "Ingested **{}**{who}{chapter_note} as a research source ({chunks_n} chunk(s)).\n{source_url}\n\n\
             Ask about it — the relevant passages are now retrieved and cited `[source: {}]`.{cite_note}{alt_note}",
            book.title, name
        );
        self.chat_history.push(ChatTurn::with_response(format!("/gutenberg {query}"), body));
        self.chat_scroll = 0;
        self.status_message = Some(format!("✓ Project Gutenberg: {chunks_n} chunk(s) from `{}`", book.title));
        if let Err(e) = &saved {
            // The embed failed: nothing was added and the earlier copy stands.
            self.status_message = Some(format!("⚠ {e:#}"));
        }
    }

    /// RESRCH-ARCHIVE — `/archive <query>`: search the Internet Archive for a
    /// public-domain text and ingest it. Mirrors `start_gutenberg` (no `--chapter`).
    fn start_archive(&mut self, query: String) {
        if self.archive_state.is_some() {
            self.status_message = Some("an Internet Archive fetch is already running".to_string());
            return;
        }
        let query = query.trim().to_string();
        if query.is_empty() {
            self.status_message = Some("usage: /archive <query>".to_string());
            return;
        }
        if !super::archive::available(&self.cfg.research.archive) {
            self.status_message = Some("archive disabled (research.archive.enabled)".to_string());
            return;
        }
        let (lang, _note) = crate::prose::resolve_prose_language(None, &self.cfg.language);
        let code = match lang.as_code() {
            "other" => String::new(),
            c => c.to_string(),
        };
        let cfg = self.cfg.research.archive.clone();
        let q = query.clone();
        let (tx, rx) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            let r = super::archive::fetch(cfg, q, code).await.map_err(|e| e.to_string());
            let _ = tx.send(r);
        });
        self.archive_state = Some(ArchiveState { rx, query });
        self.status_message = Some("Searching the Internet Archive…".to_string());
    }

    /// Drain the in-flight `/archive` fetch; on success, ingest the text as a
    /// research source (chunked, `origin=archive`).
    fn poll_archive(&mut self) {
        let Some(ar) = self.archive_state.as_mut() else { return };
        let result = match ar.rx.try_recv() {
            Ok(r) => r,
            Err(mpsc::error::TryRecvError::Empty) => return,
            Err(mpsc::error::TryRecvError::Disconnected) => {
                self.archive_state = None;
                self.status_message = Some("archive: request cancelled".to_string());
                return;
            }
        };
        let ArchiveState { query, .. } = self.archive_state.take().unwrap();
        let (item, text, alternatives) = match result {
            Ok(it) => it,
            Err(e) => {
                self.status_message = Some(format!("archive: {e}"));
                return;
            }
        };
        self.ingest_archive(&query, &item, &text, &alternatives);
    }

    /// Ingest an Internet Archive text as a `research_source` (mirrors the Gutenberg
    /// path); `origin=archive`. Auto-cites the item as a SOURCES-1 `BibEntry`.
    fn ingest_archive(
        &mut self,
        query: &str,
        item: &super::archive::ArchiveItem,
        text: &str,
        alternatives: &[super::archive::ArchiveItem],
    ) {
        use super::imports;
        if text.trim().is_empty() {
            self.status_message = Some("archive: no text extracted".to_string());
            return;
        }
        let chunk_chars = self.cfg.research.import_chunk_chars.max(200);
        let now = chrono::Utc::now().to_rfc3339();
        let name = format!("{} (IA:{})", item.title, item.identifier);
        let source_url = format!("https://archive.org/details/{}", item.identifier);
        let chunks = imports::chunk_text(text, chunk_chars);
        let (chunks_n, saved) = imports::ingest_chunks(
            &self.layout,
            &self.store,
            &imports::IngestSpec { name: &name, source: &source_url, thread: &self.thread.name, imported_at: &now },
            serde_json::json!({ "origin": "archive", "title": item.title }),
            &chunks,
        );

        // Auto-cite the text as a SOURCES-1 BibEntry (feeds /bibliography).
        let mut cite_note = String::new();
        if self.cfg.research.archive.auto_cite {
            let entry = item.to_bibentry();
            if let Ok(true) = add_bibentry(&self.store, &self.cfg, &entry) {
                self.reload_hierarchy();
                cite_note = format!("\nCited as `@{}` (see /bibliography).", entry.key);
            }
        }
        // Offer the runner-up matches for a re-run.
        let mut alt_note = String::new();
        if !alternatives.is_empty() {
            alt_note.push_str("\n\nOther matches (re-run `/archive <exact title>`):");
            for a in alternatives {
                let who = a.authors.first().map(|s| format!(" — {s}")).unwrap_or_default();
                alt_note.push_str(&format!("\n  · IA:{}  {}{who}", a.identifier, a.title));
            }
        }

        let who = if item.authors.is_empty() { String::new() } else { format!(" · {}", item.authors.join(", ")) };
        let body = format!(
            "Ingested **{}**{who} as a research source ({chunks_n} chunk(s)).\n{source_url}\n\n\
             Ask about it — the relevant passages are now retrieved and cited `[source: {}]`.{cite_note}{alt_note}",
            item.title, name
        );
        self.chat_history.push(ChatTurn::with_response(format!("/archive {query}"), body));
        self.chat_scroll = 0;
        self.status_message = Some(format!("✓ Internet Archive: {chunks_n} chunk(s) from `{}`", item.title));
        if let Err(e) = &saved {
            // The embed failed: nothing was added and the earlier copy stands.
            self.status_message = Some(format!("⚠ {e:#}"));
        }
    }

    /// RESRCH-WIKISOURCE — `/wikisource <query>`: search `{lang}.wikisource.org`
    /// (the book's language) for a public-domain page and ingest its plain text.
    fn start_wikisource(&mut self, query: String) {
        if self.wikisource_state.is_some() {
            self.status_message = Some("a Wikisource fetch is already running".to_string());
            return;
        }
        let query = query.trim().to_string();
        if query.is_empty() {
            self.status_message = Some("usage: /wikisource <query>".to_string());
            return;
        }
        if !super::wikisource::available(&self.cfg.research.wikisource) {
            self.status_message = Some("wikisource disabled (research.wikisource.enabled)".to_string());
            return;
        }
        let (lang, _note) = crate::prose::resolve_prose_language(None, &self.cfg.language);
        let code = match lang.as_code() {
            "other" => String::new(),
            c => c.to_string(),
        };
        let cfg = self.cfg.research.wikisource.clone();
        let q = query.clone();
        let (tx, rx) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            let r = super::wikisource::fetch(cfg, q, code).await.map_err(|e| e.to_string());
            let _ = tx.send(r);
        });
        self.wikisource_state = Some(WikisourceState { rx, query });
        self.status_message = Some("Searching Wikisource…".to_string());
    }

    /// Drain the in-flight `/wikisource` fetch; on success, ingest the page text
    /// as a research source (chunked, `origin=wikisource`).
    fn poll_wikisource(&mut self) {
        let Some(ws) = self.wikisource_state.as_mut() else { return };
        let result = match ws.rx.try_recv() {
            Ok(r) => r,
            Err(mpsc::error::TryRecvError::Empty) => return,
            Err(mpsc::error::TryRecvError::Disconnected) => {
                self.wikisource_state = None;
                self.status_message = Some("wikisource: request cancelled".to_string());
                return;
            }
        };
        let WikisourceState { query, .. } = self.wikisource_state.take().unwrap();
        let (page, text, alternatives) = match result {
            Ok(p) => p,
            Err(e) => {
                self.status_message = Some(format!("wikisource: {e}"));
                return;
            }
        };
        self.ingest_wikisource(&query, &page, &text, &alternatives);
    }

    /// Ingest a Wikisource page as a `research_source`; `origin=wikisource`.
    /// Auto-cites the page as a SOURCES-1 `BibEntry`.
    fn ingest_wikisource(
        &mut self,
        query: &str,
        page: &super::wikisource::WikisourcePage,
        text: &str,
        alternatives: &[super::wikisource::WikisourcePage],
    ) {
        use super::imports;
        if text.trim().is_empty() {
            self.status_message = Some("wikisource: no text extracted".to_string());
            return;
        }
        let chunk_chars = self.cfg.research.import_chunk_chars.max(200);
        let now = chrono::Utc::now().to_rfc3339();
        let name = format!("{} (WS:{})", page.title, page.lang);
        let source_url = page.url();
        let chunks = imports::chunk_text(text, chunk_chars);
        let (chunks_n, saved) = imports::ingest_chunks(
            &self.layout,
            &self.store,
            &imports::IngestSpec { name: &name, source: &source_url, thread: &self.thread.name, imported_at: &now },
            serde_json::json!({ "origin": "wikisource", "title": page.title }),
            &chunks,
        );

        let mut cite_note = String::new();
        if self.cfg.research.wikisource.auto_cite {
            let entry = page.to_bibentry();
            if let Ok(true) = add_bibentry(&self.store, &self.cfg, &entry) {
                self.reload_hierarchy();
                cite_note = format!("\nCited as `@{}` (see /bibliography).", entry.key);
            }
        }
        let mut alt_note = String::new();
        if !alternatives.is_empty() {
            alt_note.push_str("\n\nOther matches (re-run `/wikisource <exact title>`):");
            for a in alternatives {
                alt_note.push_str(&format!("\n  · {} ({})", a.title, a.lang));
            }
        }

        let body = format!(
            "Ingested **{}** (Wikisource {}) as a research source ({chunks_n} chunk(s)).\n{source_url}\n\n\
             Ask about it — the relevant passages are now retrieved and cited `[source: {}]`.{cite_note}{alt_note}",
            page.title, page.lang, name
        );
        self.chat_history.push(ChatTurn::with_response(format!("/wikisource {query}"), body));
        self.chat_scroll = 0;
        self.status_message = Some(format!("✓ Wikisource: {chunks_n} chunk(s) from `{}`", page.title));
        if let Err(e) = &saved {
            // The embed failed: nothing was added and the earlier copy stands.
            self.status_message = Some(format!("⚠ {e:#}"));
        }
    }

    /// RESRCH-SCRIPTURE — `/bible` / `/quran` / `/bookofmormon`: fetch a
    /// verse-structured public-domain passage for the project language and ingest
    /// it as a research source with a stable cite key (so `@bible[John 3:16]`
    /// loci resolve).
    fn start_scripture(&mut self, work: super::scripture::Work, query: String) {
        if self.scripture_state.is_some() {
            self.status_message = Some("a scripture fetch is already running".to_string());
            return;
        }
        let query = query.trim().to_string();
        if query.is_empty() {
            let ex = match work {
                super::scripture::Work::Bible => "John 3",
                super::scripture::Work::Quran => "2",
                super::scripture::Work::BookOfMormon => "1 Nephi 3",
            };
            self.status_message = Some(format!("usage: {} <{ex}>", work.command()));
            return;
        }
        if !super::scripture::available(&self.cfg.research.scripture) {
            self.status_message = Some("scripture disabled (research.scripture.enabled)".to_string());
            return;
        }
        let (lang, _note) = crate::prose::resolve_prose_language(None, &self.cfg.language);
        let code = match lang.as_code() {
            "other" => String::new(),
            c => c.to_string(),
        };
        let cfg = self.cfg.research.scripture.clone();
        let q = query.clone();
        let (tx, rx) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            let r = super::scripture::fetch(cfg, work, q, code).await.map_err(|e| e.to_string());
            let _ = tx.send(r);
        });
        self.scripture_state = Some(ScriptureState { rx, work, query });
        self.status_message = Some(format!("Fetching {}…", work.command().trim_start_matches('/')));
    }

    /// Drain the in-flight scripture fetch; on success, ingest the passage.
    fn poll_scripture(&mut self) {
        let Some(sc) = self.scripture_state.as_mut() else { return };
        let result = match sc.rx.try_recv() {
            Ok(r) => r,
            Err(mpsc::error::TryRecvError::Empty) => return,
            Err(mpsc::error::TryRecvError::Disconnected) => {
                self.scripture_state = None;
                self.status_message = Some("scripture: request cancelled".to_string());
                return;
            }
        };
        let ScriptureState { work, query, .. } = self.scripture_state.take().unwrap();
        let passage = match result {
            Ok(p) => p,
            Err(e) => {
                self.status_message = Some(format!("{}: {e}", work.id()));
                return;
            }
        };
        self.ingest_scripture(&query, &passage);
    }

    /// Ingest a scripture passage as a `research_source` (`origin=scripture`,
    /// `work=<id>`), verse-chunked, auto-citing the work's stable SOURCES-1 key.
    fn ingest_scripture(&mut self, query: &str, passage: &super::scripture::ScripturePassage) {
        use super::imports;
        let body: String = passage.body_text().chars().take(self.cfg.research.scripture.max_chars.max(1000)).collect();
        if body.trim().is_empty() {
            self.status_message = Some("scripture: no text extracted".to_string());
            return;
        }
        let chunk_chars = self.cfg.research.import_chunk_chars.max(200);
        let now = chrono::Utc::now().to_rfc3339();
        let name = passage.source_name();
        let source_url = passage.source_url.clone();
        let chunks = imports::chunk_text(&body, chunk_chars);
        let (chunks_n, saved) = imports::ingest_chunks(
            &self.layout,
            &self.store,
            &imports::IngestSpec { name: &name, source: &source_url, thread: &self.thread.name, imported_at: &now },
            serde_json::json!({ "origin": "scripture", "work": passage.work.id(), "translation": passage.translation, "reference": passage.reference }),
            &chunks,
        );

        // Auto-cite under the work's stable key so loci group in the Index Locorum.
        let mut cite_note = String::new();
        if self.cfg.research.scripture.auto_cite {
            let entry = passage.to_bibentry();
            if let Ok(true) = add_bibentry(&self.store, &self.cfg, &entry) {
                self.reload_hierarchy();
                cite_note = format!(
                    "\nCited as `@{}` — reference a locus with `{}`.",
                    passage.work.cite_key(),
                    passage.locus_hint(),
                );
            }
        }

        let body_msg = format!(
            "Ingested **{}** ({} verses, {chunks_n} chunk(s)) as a research source.\n{source_url}\n\n\
             Ask about it — the relevant verses are now retrieved and cited `[source: {}]`.{cite_note}",
            name,
            passage.verses.len(),
            name,
        );
        self.chat_history.push(ChatTurn::with_response(format!("{} {query}", passage.work.command()), body_msg));
        self.chat_scroll = 0;
        self.status_message =
            Some(format!("✓ {}: {chunks_n} chunk(s) from `{}`", passage.work.id(), passage.reference));
        if let Err(e) = &saved {
            // The embed failed: nothing was added and the earlier copy stands.
            self.status_message = Some(format!("⚠ {e:#}"));
        }
    }

    /// Drain the in-flight Wikidata fetch; on success, show the structured entity.
    fn poll_wikidata(&mut self) {
        let Some(wd) = self.wikidata_state.as_mut() else { return };
        let result = match wd.rx.try_recv() {
            Ok(r) => r,
            Err(mpsc::error::TryRecvError::Empty) => return,
            Err(mpsc::error::TryRecvError::Disconnected) => {
                self.wikidata_state = None;
                self.status_message = Some("wikidata: request cancelled".to_string());
                return;
            }
        };
        let WikidataState { query, .. } = self.wikidata_state.take().unwrap();
        match result {
            Ok(entity) => {
                let body = super::wikidata::render(&entity);
                let mut turn = ChatTurn::with_response(format!("/wikidata {query}"), body);
                turn.wikidata = Some(entity.qid.clone());
                turn.sources = vec![format!("Wikidata {}", entity.qid)];
                self.chat_history.push(turn);
                self.chat_scroll = 0;
                self.status_message = Some(format!(
                    "{} ({}) — structured facts · /fact to record (gate-skipped)",
                    entity.label, entity.qid
                ));
            }
            Err(e) => self.status_message = Some(format!("wikidata: {e}")),
        }
    }

    /// RESRCH-6-lite — `/geonames <query>`: look a real-world place up in the
    /// GeoNames gazetteer (structured tier). A `/fact` from it records
    /// `origin=geonames` (+ id) and skips the gate.
    fn start_geonames(&mut self, query: String) {
        if self.geonames_state.is_some() {
            self.status_message = Some("a GeoNames query is already running".to_string());
            return;
        }
        let query = query.trim().to_string();
        if query.is_empty() {
            self.status_message = Some("usage: /geonames <query>  e.g. /geonames Rome".to_string());
            return;
        }
        if !super::geonames::available(&self.cfg.research.geonames) {
            self.status_message =
                Some("geonames unavailable — set research.geonames.username (free at geonames.org)".to_string());
            return;
        }
        let (lang, _note) = crate::prose::resolve_prose_language(None, &self.cfg.language);
        let code = match lang.as_code() {
            "other" => String::new(),
            c => c.to_string(),
        };
        let cfg = self.cfg.research.geonames.clone();
        let q = query.clone();
        let (tx, rx) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            let r = super::geonames::fetch(cfg, q, code).await.map_err(|e| e.to_string());
            let _ = tx.send(r);
        });
        self.geonames_state = Some(GeonamesState { rx, query });
        self.status_message = Some("Querying GeoNames…".to_string());
    }

    /// Drain the in-flight GeoNames lookup; on success, show the place card.
    fn poll_geonames(&mut self) {
        let Some(gn) = self.geonames_state.as_mut() else { return };
        let result = match gn.rx.try_recv() {
            Ok(r) => r,
            Err(mpsc::error::TryRecvError::Empty) => return,
            Err(mpsc::error::TryRecvError::Disconnected) => {
                self.geonames_state = None;
                self.status_message = Some("geonames: request cancelled".to_string());
                return;
            }
        };
        let GeonamesState { query, .. } = self.geonames_state.take().unwrap();
        match result {
            Ok(place) => {
                let body = super::geonames::render(&place);
                let mut turn = ChatTurn::with_response(format!("/geonames {query}"), body);
                turn.geonames = Some(place.id.to_string());
                turn.sources = vec![format!("GeoNames {}", place.id)];
                self.chat_history.push(turn);
                self.chat_scroll = 0;
                self.status_message = Some(format!(
                    "{} — real place · /fact to record (gate-skipped)",
                    place.name
                ));
            }
            Err(e) => self.status_message = Some(format!("geonames: {e}")),
        }
    }

    /// RESRCH-5 (R5-F) — `/deadsources`: check every `web` URL (HTTP) and
    /// `document` file (disk) in the provenance sidecar and report the ones that
    /// no longer resolve. Read-only; runs async so the UI stays responsive.
    fn start_deadlinks(&mut self) {
        if self.deadlinks_state.is_some() {
            self.status_message = Some("a dead-source sweep is already running".to_string());
            return;
        }
        // 3.23 — gather + sweep + report are shared with the headless twin
        // (`inkhaven research --deadsources`) in `deadlinks`.
        let h = &self.hierarchy;
        let loc_of = |id: &str| {
            uuid::Uuid::parse_str(id)
                .ok()
                .and_then(|u| h.get(u))
                .map(|n| h.slug_path(n))
                .unwrap_or_else(|| id.to_string())
        };
        let sweep = super::deadlinks::collect(&self.fact_provenance, &self.layout.root, loc_of);
        let checked = sweep.checked;
        if checked == 0 {
            self.chat_history.push(ChatTurn::with_response(
                "/deadsources".to_string(),
                "No web or document sources to check — the corpus has no external links.".to_string(),
            ));
            self.chat_scroll = 0;
            return;
        }

        let (tx, rx) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            let _ = tx.send(super::deadlinks::sweep(sweep).await);
        });
        self.deadlinks_state = Some(DeadLinksState { rx, checked });
        self.status_message = Some(format!("Checking {checked} source(s) for link rot…"));
    }

    /// 3.27 RS-L — `/sources health`: look the cited works up on OpenAlex
    /// (on a task), then write statuses and post rows here.
    fn start_health(&mut self, refresh: bool) {
        if self.health_state.is_some() {
            self.status_message = Some("a health check is already running".to_string());
            return;
        }
        let prompt = format!("/sources health{}", if refresh { " --refresh" } else { "" });
        let pending = super::health::pending(&self.layout, &self.store, refresh);
        if pending.is_empty() || !super::scholarly::available(&self.cfg.research.scholarly) {
            self.finish_health(prompt, None, refresh, |_, _| Ok(super::health::Found::new()));
            return;
        }
        let mut turn = ChatTurn::new(prompt);
        turn.response = format!("Looking {} DOI(s) up on OpenAlex…\n", pending.len());
        turn.streaming = true;
        self.chat_history.push(turn);
        let preview_idx = self.chat_history.len() - 1;
        self.chat_scroll = 0;
        let sc = self.cfg.research.scholarly.clone();
        let (tx, rx) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            let _ = tx.send(super::health::lookup(sc, pending).await);
        });
        self.health_state = Some(HealthState { rx, refresh, preview_idx });
        self.status_message = Some("sources health: looking up…".to_string());
    }

    fn poll_health(&mut self) {
        let Some(st) = self.health_state.as_mut() else { return };
        let found = match st.rx.try_recv() {
            Ok(r) => r,
            Err(mpsc::error::TryRecvError::Empty) => return,
            Err(mpsc::error::TryRecvError::Disconnected) => Err(anyhow::anyhow!("the lookup ended without a result")),
        };
        let HealthState { refresh, preview_idx, .. } = self.health_state.take().unwrap();
        let prompt = self.chat_history.get(preview_idx).map(|t| t.prompt.clone()).unwrap_or_default();
        self.finish_health(prompt, Some(preview_idx), refresh, move |_, _| found);
    }

    fn finish_health(
        &mut self,
        prompt: String,
        preview_idx: Option<usize>,
        refresh: bool,
        look: impl FnOnce(crate::config::ScholarlyConfig, Vec<String>) -> anyhow::Result<super::health::Found>,
    ) {
        let (body, status) = match super::health::run_with(&self.layout, &self.cfg, &self.store, refresh, false, look) {
            Ok(r) => {
                let cited = r.retracted.iter().filter(|x| !x.cited_by.is_empty()).count();
                (super::health::render(&r), format!("sources health: {} retracted, {cited} cited", r.retracted.len()))
            }
            Err(e) => (format!("sources health: {e}"), "sources health failed".to_string()),
        };
        match preview_idx.and_then(|i| self.chat_history.get_mut(i)) {
            Some(t) => {
                t.response = body;
                t.streaming = false;
            }
            None => self.chat_history.push(ChatTurn::with_response(prompt, body)),
        }
        self.chat_scroll = 0;
        self.status_message = Some(status);
    }

    /// Drain the in-flight dead-source sweep and report.
    fn poll_deadlinks(&mut self) {
        let Some(st) = self.deadlinks_state.as_mut() else { return };
        let result = match st.rx.try_recv() {
            Ok(r) => r,
            Err(mpsc::error::TryRecvError::Empty) => return,
            Err(mpsc::error::TryRecvError::Disconnected) => {
                self.deadlinks_state = None;
                self.status_message = Some("deadsources: request cancelled".to_string());
                return;
            }
        };
        let checked = self.deadlinks_state.take().unwrap().checked;
        match result {
            Ok(dead) => {
                let body = super::deadlinks::render(checked, &dead);
                self.status_message = Some(format!("dead-source sweep: {} dead of {checked}", dead.len()));
                self.chat_history.push(ChatTurn::with_response("/deadsources".to_string(), body));
                self.chat_scroll = 0;
            }
            Err(e) => self.status_message = Some(format!("deadsources: {e}")),
        }
    }

    /// `/openalex` / `/arxiv` (R3-B) — spawn a scholarly fetch. The result is a
    /// paper's metadata + abstract; a `/fact` from it records `origin=<source>`,
    /// skips the gate (authoritative metadata), and auto-creates a `BibEntry`.
    fn start_scholarly(&mut self, source: &'static str, query: String) {
        if self.scholarly_state.is_some() {
            self.status_message = Some("a scholarly query is already running".to_string());
            return;
        }
        let query = query.trim().to_string();
        if query.is_empty() {
            self.status_message = Some(format!("usage: /{source} <query>"));
            return;
        }
        if !super::scholarly::available(&self.cfg.research.scholarly) {
            self.status_message = Some("scholarly search disabled (research.scholarly.enabled)".to_string());
            return;
        }
        let cfg = self.cfg.research.scholarly.clone();
        let q = query.clone();
        let (tx, rx) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            let r = match source {
                "arxiv" => super::scholarly::arxiv(q).await,
                _ => super::scholarly::openalex(cfg, q).await,
            }
            .map_err(|e| e.to_string());
            let _ = tx.send(r);
        });
        self.scholarly_state = Some(ScholarlyState { rx, query });
        self.status_message = Some(format!("Querying {source}…"));
    }

    /// Drain the in-flight scholarly fetch; on success, show the paper.
    fn poll_scholarly(&mut self) {
        let Some(sc) = self.scholarly_state.as_mut() else { return };
        let result = match sc.rx.try_recv() {
            Ok(r) => r,
            Err(mpsc::error::TryRecvError::Empty) => return,
            Err(mpsc::error::TryRecvError::Disconnected) => {
                self.scholarly_state = None;
                return;
            }
        };
        let ScholarlyState { query, .. } = self.scholarly_state.take().unwrap();
        match result {
            Ok(paper) => {
                let body = super::scholarly::render(&paper);
                let ident = paper.cite_detail();
                let mut turn = ChatTurn::with_response(format!("/{} {query}", paper.source), body);
                turn.sources = vec![format!("{} {ident}", paper.source)];
                turn.paper = Some(paper);
                self.chat_history.push(turn);
                self.chat_scroll = 0;
                self.status_message =
                    Some(format!("{ident} — /fact to record (auto-cites to Sources)"));
            }
            Err(e) => self.status_message = Some(format!("scholarly: {e}")),
        }
    }

    /// 3.25 READ-A — `/fulltext [target]`: fetch a paper's open-access copy and
    /// ingest it. Bare → the last paper an `/openalex` / `/arxiv` turn showed.
    fn start_fulltext(&mut self, target: String) {
        if self.fulltext_state.is_some() {
            self.status_message = Some("a full-text fetch is already running".to_string());
            return;
        }
        if !super::scholarly::available(&self.cfg.research.scholarly) {
            self.status_message = Some("scholarly sources disabled (research.scholarly.enabled)".to_string());
            return;
        }
        let mut target = target.trim().to_string();
        if target.is_empty() {
            // The paper's own id, so the bare form never re-searches by title.
            if let Some(p) = self.chat_history.iter().rev().find_map(|t| t.paper.as_ref()) {
                target = if p.source == "arxiv" { format!("arxiv:{}", p.id) } else { p.id.clone() };
            }
        }
        if target.is_empty() {
            self.status_message =
                Some("usage: /fulltext <doi | W-id | arXiv id | title>  (bare: the last /openalex or /arxiv paper)".to_string());
            return;
        }
        let (cfg, root, t) = (self.cfg.research.scholarly.clone(), self.layout.root.clone(), target.clone());
        let (tx, rx) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            let _ = tx.send(super::fulltext::acquire(cfg, root, t).await);
        });
        self.fulltext_state = Some(FulltextState { rx, target });
        self.status_message = Some("Looking for an open-access copy…".to_string());
    }

    /// 3.25 READ-C — `/claims [source] [--section S] [--max N] [--dry-run]`:
    /// read a full-text or library paper into candidate facts, one provider
    /// call per section, stopping at `--max` or the session budget. Bare →
    /// the paper the last answer was grounded on, else the last `/fulltext`.
    fn start_claims(&mut self, arg: &str) {
        if self.claims.is_some() || self.answer_in_flight() {
            self.status_message = Some("a response is already in flight".to_string());
            return;
        }
        let (mut source, section, max, dry_run) = match super::claims::parse_args(arg) {
            Ok(v) => v,
            Err(why) => {
                self.status_message =
                    Some(format!("{why} — usage: /claims <source | doi | arXiv id> [--section S] [--max N] [--dry-run]"));
                return;
            }
        };
        if source.is_empty() {
            for t in self.chat_history.iter().rev() {
                if let Some(h) = t.grounding.first().filter(|h| matches!(h.origin.as_str(), "fulltext" | "library")) {
                    source = h.name.clone();
                    break;
                }
                if let Some(p) = &t.paper {
                    source = super::fulltext::source_name(p);
                    break;
                }
            }
        }
        if source.is_empty() {
            self.status_message = Some(
                "usage: /claims <source | doi | arXiv id> [--section S] [--max N] [--dry-run]  (bare: the last paper)".to_string(),
            );
            return;
        }
        let plan = match super::claims::plan(
            &self.layout,
            &self.store,
            &source,
            section.as_deref(),
            max.unwrap_or(super::claims::DEFAULT_MAX),
        ) {
            Ok(p) => p,
            Err(e) => {
                self.status_message = Some(format!("/claims: {e}"));
                return;
            }
        };
        let plan_text = super::claims::render_plan(&plan);
        let prompt = format!("/claims {}", plan.paper.name);
        if dry_run {
            self.chat_history.push(ChatTurn::with_response(format!("{prompt} --dry-run"), plan_text));
            self.chat_scroll = 0;
            self.status_message = Some(format!("dry run — {} call(s) would be made, nothing changed", plan.calls()));
            return;
        }
        let mut preview = ChatTurn::new(prompt);
        preview.response = plan_text;
        preview.streaming = true;
        self.chat_history.push(preview);
        self.chat_scroll = 0;
        let preview_idx = self.chat_history.len() - 1;
        self.claims = Some(ClaimsState {
            plan,
            next: 0,
            rows: Vec::new(),
            seen: Default::default(),
            preview_idx,
            call: None,
        });
        self.advance_claims(None);
    }

    /// Start the next section's call, or finish: the plan or `--max` is
    /// exhausted, the session budget is passed, or `stopped` names a failure.
    fn advance_claims(&mut self, stopped: Option<String>) {
        let budget = self.cfg.research.session_budget_warn;
        let cost = self.session_cost;
        let stopped = stopped.or_else(|| {
            (budget > 0.0 && cost > budget)
                .then(|| format!("session cost ~${cost:.3} passed the ${budget:.2} budget note (research.session_budget_warn)"))
        });
        let Some(st) = self.claims.as_ref() else { return };
        if stopped.is_some() || st.next >= st.plan.calls() {
            self.finish_claims(stopped);
            return;
        }
        let ai = match crate::ai::AiClient::from_config(&self.cfg.llm) {
            Ok(a) => a,
            Err(e) => return self.finish_claims(Some(format!("no LLM provider: {e}"))),
        };
        let (model, _env) = match ai.resolve_provider(&self.cfg.llm, None) {
            Ok(m) => m,
            Err(e) => return self.finish_claims(Some(format!("provider: {e}"))),
        };
        let (lang, _note) = crate::prose::resolve_prose_language(None, &self.cfg.language);
        let language = super::extract::language_name(&lang);
        let Some(st) = self.claims.as_mut() else { return };
        let idx = st.next;
        st.next += 1;
        let sec = &st.plan.sections[idx];
        let (system, user) = super::claims::prompts(&st.plan.paper, sec, language);
        let rx = spawn_chat_stream(ai.client.clone(), model.to_string(), Some(system), Vec::new(), user.clone(), llm::CATEGORY);
        self.status_message = Some(format!("claims: {}/{} — § {}", idx + 1, st.plan.calls(), sec.label));
        st.call = Some(ClaimsCall { rx, buf: String::new(), model: model.to_string(), user, section: idx });
    }

    /// Drain the call under way; on completion parse, insert, report the row
    /// and start the next section. A stream error stops the run.
    fn poll_claims(&mut self) {
        let Some(ClaimsCall { rx, buf, .. }) = self.claims.as_mut().and_then(|s| s.call.as_mut()) else { return };
        let mut done = None;
        let mut failed = None;
        loop {
            match rx.try_recv() {
                Ok(StreamMsg::Token(t)) => buf.push_str(&t),
                Ok(StreamMsg::Done(u)) => {
                    done = Some(u);
                    break;
                }
                Ok(StreamMsg::Error(e)) => {
                    failed = Some(e);
                    break;
                }
                Err(mpsc::error::TryRecvError::Disconnected) => {
                    failed = Some("the stream closed".to_string());
                    break;
                }
                Err(mpsc::error::TryRecvError::Empty) => break,
            }
        }
        if let Some(why) = failed {
            let label = self
                .claims
                .as_mut()
                .and_then(|s| s.call.take().map(|c| s.plan.sections[c.section].label.clone()))
                .unwrap_or_default();
            self.finish_claims(Some(format!("provider failed on § {label}: {why}")));
            return;
        }
        let Some(usage) = done else { return };
        let Some(st) = self.claims.as_mut() else { return };
        let Some(call) = st.call.take() else { return };
        let (cost, exact) = llm::cost_for(&self.cfg.cost, &call.model, usage, &call.user, &call.buf);
        self.session_cost += cost;
        self.session_cost_exact &= exact;
        let sec = st.plan.sections[call.section].clone();
        let found = super::claims::parse_claims(&call.buf, &sec);
        let row = super::claims::insert_claims(&self.layout, &self.cfg, &self.store, &st.plan, &sec, &found, &mut st.seen);
        let line = super::claims::render_row(&row);
        let inserted = !row.inserted.is_empty();
        st.rows.push(row);
        let idx = st.preview_idx;
        if let Some(t) = self.chat_history.get_mut(idx) {
            t.response.push_str(&line);
        }
        // The facts are in the store now: a `/fact` confirmed or a `/review`
        // opened before the run ends must see them (and the paper's chapter).
        if inserted {
            self.reload_hierarchy();
            self.fact_provenance = super::provenance::Provenance::load(&self.layout);
        }
        self.advance_claims(None);
    }

    /// Replace the `/claims` preview with the report.
    fn finish_claims(&mut self, stopped: Option<String>) {
        let Some(st) = self.claims.take() else { return };
        let report = super::claims::render_report(&st.plan, &st.rows, stopped.as_deref());
        let t = super::claims::tally(&st.plan, &st.rows);
        match self.chat_history.get_mut(st.preview_idx) {
            Some(turn) => {
                turn.response = report;
                turn.streaming = false;
            }
            None => self.chat_history.push(ChatTurn::with_response(format!("/claims {}", st.plan.paper.name), report)),
        }
        self.chat_scroll = 0;
        // Always: the paper's chapter may have been created even when every
        // paragraph insert failed.
        self.reload_hierarchy();
        self.fact_provenance = super::provenance::Provenance::load(&self.layout);
        self.status_message = Some(match stopped {
            Some(why) => format!("claims: {} new, {} already in Facts — stopped: {why}", t.inserted, t.duplicates),
            None => format!("✓ claims: {} new fact(s), {} already in Facts — /review them", t.inserted, t.duplicates),
        });
        self.maybe_warn_budget();
    }

    /// Drain the in-flight `/fulltext`; ingest the text, or report a closed work.
    fn poll_fulltext(&mut self) {
        use super::fulltext::{self, Acquired};
        let Some(st) = self.fulltext_state.as_mut() else { return };
        let result = match st.rx.try_recv() {
            Ok(r) => r,
            Err(mpsc::error::TryRecvError::Empty) => return,
            Err(mpsc::error::TryRecvError::Disconnected) => {
                self.fulltext_state = None;
                self.status_message = Some("fulltext: request cancelled".to_string());
                return;
            }
        };
        let FulltextState { target, .. } = self.fulltext_state.take().unwrap();
        let prompt = format!("/fulltext {target}");
        match result {
            Err(e) => self.status_message = Some(format!("fulltext: {e}")),
            Ok(Acquired::Closed(p)) => {
                let mut turn = ChatTurn::with_response(prompt, fulltext::render_closed(&p));
                turn.sources = vec![format!("{} {}", p.source, p.cite_detail())];
                self.status_message = Some(format!("{} — no open-access copy; nothing fetched", p.cite_detail()));
                turn.paper = Some(p);
                self.chat_history.push(turn);
                self.chat_scroll = 0;
            }
            Ok(Acquired::Read(f)) => {
                match fulltext::ingest(&self.layout, &self.cfg, &self.store, &self.thread.name, &f) {
                    Ok(ing) => {
                        if ing.cite_new {
                            self.reload_hierarchy();
                        }
                        let mut turn = ChatTurn::with_response(prompt, fulltext::render_read(&f, &ing));
                        turn.sources = vec![format!("{} {}", f.paper.source, f.paper.cite_detail())];
                        turn.paper = Some(f.paper.clone());
                        self.chat_history.push(turn);
                        self.chat_scroll = 0;
                        self.status_message =
                            Some(format!("✓ full text: {} chunk(s) from `{}`", ing.chunks, f.paper.title));
                    }
                    Err(e) => self.status_message = Some(format!("fulltext: {e}")),
                }
            }
        }
    }

    /// READ-D — read the Zotero library (read-only, immutable) into the Sources
    /// book and the corpus. Synchronous, as a folder `/import` is: embedding
    /// goes through the store this screen owns.
    fn run_import_zotero(&mut self, rest: &str) {
        let (path, collection, dry_run, update) = super::zotero::parse_args_update(rest);
        let result = super::zotero::resolve_db_path(path.as_deref()).and_then(|db| {
            super::zotero::import(&self.layout, &self.cfg, &self.store, &db, collection.as_deref(), dry_run, update)
        });
        match result {
            Ok(rep) => {
                if !dry_run {
                    self.reload_hierarchy();
                }
                self.status_message = Some(super::zotero::status_line(&rep));
            }
            Err(e) => self.status_message = Some(format!("zotero: {e}")),
        }
    }

    /// R3-B — write a SOURCES-1 `BibEntry` into the Sources book under a
    /// "Research" chapter (dedup by cite key). Mirrors the `sources import` path.
    fn add_bibentry(&self, entry: &crate::sources::BibEntry) -> anyhow::Result<bool> {
        add_bibentry(&self.store, &self.cfg, entry)
    }

    /// `/triangulate [claim]` (R3-E) — cross-check a claim against the independent
    /// structured sources (Wikidata + OpenAlex + arXiv). Phase 1 gathers each
    /// source's evidence concurrently; phase 2 (in `poll_triangulate`) has the LLM
    /// judge each source SUPPORTS / CONTRADICTS / SILENT — a far stronger check
    /// than the model grading its own output.
    fn start_triangulate(&mut self, claim: String) {
        if self.answer_in_flight() {
            self.status_message = Some("a query is still streaming…".to_string());
            return;
        }
        let claim = if claim.trim().is_empty() {
            self.chat_history.last().map(|t| t.response.clone()).unwrap_or_default()
        } else {
            claim
        };
        let claim = claim.trim().to_string();
        if claim.is_empty() {
            self.status_message =
                Some("usage: /triangulate <claim>  (bare: cross-check the last response)".to_string());
            return;
        }
        let wd_cfg = self.cfg.research.wikidata.clone();
        let sc_cfg = self.cfg.research.scholarly.clone();
        let wd_on = super::wikidata::available(&wd_cfg);
        let sc_on = super::scholarly::available(&sc_cfg);
        if !wd_on && !sc_on {
            self.status_message =
                Some("triangulate: no structured sources enabled (wikidata / scholarly)".to_string());
            return;
        }
        let (lang, _note) = crate::prose::resolve_prose_language(None, &self.cfg.language);
        let code = match lang.as_code() {
            "other" => "en".to_string(),
            c => c.to_string(),
        };
        let q = claim.clone();
        let (tx, rx) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            let mut evidence: Vec<(String, String)> = Vec::new();
            if wd_on {
                if let Ok(e) = super::wikidata::fetch(wd_cfg, q.clone(), code).await {
                    evidence.push(("Wikidata".to_string(), super::wikidata::render(&e)));
                }
            }
            if sc_on {
                if let Ok(p) = super::scholarly::openalex(sc_cfg.clone(), q.clone()).await {
                    evidence.push(("OpenAlex".to_string(), super::scholarly::render(&p)));
                }
                if let Ok(p) = super::scholarly::arxiv(q.clone()).await {
                    evidence.push(("arXiv".to_string(), super::scholarly::render(&p)));
                }
            }
            let _ = tx.send(evidence);
        });
        self.triangulate = Some(TriangulateState { rx, claim });
        self.status_message = Some("Triangulating across sources…".to_string());
    }

    /// Phase 2 of `/triangulate` — evidence gathered; have the LLM judge each
    /// source against the claim and stream the agreement report.
    fn poll_triangulate(&mut self) {
        let Some(tr) = self.triangulate.as_mut() else { return };
        let evidence = match tr.rx.try_recv() {
            Ok(e) => e,
            Err(mpsc::error::TryRecvError::Empty) => return,
            Err(mpsc::error::TryRecvError::Disconnected) => {
                self.triangulate = None;
                return;
            }
        };
        let TriangulateState { claim, .. } = self.triangulate.take().unwrap();
        if evidence.is_empty() {
            self.status_message = Some("triangulate: no source returned evidence".to_string());
            return;
        }
        if self.stream_rx.is_some() {
            // 3.23 — never take over a live stream: keep the evidence as a
            // finished turn instead of orphaning the streaming one.
            let short: String = claim.chars().take(60).collect();
            let body = evidence
                .iter()
                .map(|(label, text)| format!("[{label}]\n{}", text.chars().take(600).collect::<String>().trim()))
                .collect::<Vec<_>>()
                .join("\n\n");
            self.note_results_kept(format!("/triangulate {short}"), body);
            return;
        }
        let ai = match crate::ai::AiClient::from_config(&self.cfg.llm) {
            Ok(a) => a,
            Err(e) => {
                self.status_message = Some(format!("no LLM provider: {e}"));
                return;
            }
        };
        let (model, _env) = match ai.resolve_provider(&self.cfg.llm, None) {
            Ok(m) => m,
            Err(e) => {
                self.status_message = Some(format!("provider error: {e}"));
                return;
            }
        };
        let (lang, _note) = crate::prose::resolve_prose_language(None, &self.cfg.language);
        let language = super::extract::language_name(&lang);
        let mut ev = String::new();
        let mut labels: Vec<String> = Vec::new();
        for (label, text) in &evidence {
            let body: String = text.chars().take(1200).collect();
            ev.push_str(&format!("[{label}]\n{}\n\n", body.trim()));
            labels.push(label.clone());
        }
        let system = format!(
            "You are triangulating a claim against INDEPENDENT sources. Judge ONLY from the sources \
             below — do not use outside knowledge. For EACH source, output one line:\n\
             <source>: SUPPORTS | CONTRADICTS | SILENT — <short reason>\n\
             Then a final line: `Agreement: <n>/<m> support`. Write in {language}."
        );
        let user = format!("Claim:\n{claim}\n\nSources:\n{ev}");
        let short: String = claim.chars().take(60).collect();
        let mut turn = ChatTurn::new(format!("/triangulate {short}"));
        turn.streaming = true;
        turn.model = model.to_string();
        turn.sources = labels;
        self.chat_history.push(turn);
        self.streaming_turn = Some(self.chat_history.len() - 1);
        self.chat_scroll = 0;
        let rx = spawn_chat_stream(
            ai.client.clone(),
            model.to_string(),
            Some(system),
            Vec::new(),
            user,
            llm::CATEGORY,
        );
        self.stream_rx = Some(rx);
        self.status_message =
            Some(format!("Judging {} source(s) against the claim…", evidence.len()));
    }

    /// Drain the in-flight web search; on results, ingest them or ground a chat.
    fn poll_web(&mut self) {
        let Some(web) = self.web.as_mut() else { return };
        let result = match web.rx.try_recv() {
            Ok(r) => r,
            Err(mpsc::error::TryRecvError::Empty) => return,
            Err(mpsc::error::TryRecvError::Disconnected) => {
                self.web = None;
                return;
            }
        };
        let WebState { ingest, query, .. } = self.web.take().unwrap();
        let results = match result {
            Ok(r) if !r.is_empty() => r,
            Ok(_) => {
                self.status_message = Some("web: no results".to_string());
                return;
            }
            Err(e) => {
                self.status_message = Some(format!("web: {e}"));
                return;
            }
        };
        if ingest {
            self.web_ingest(&query, &results);
        } else {
            self.web_chat(&query, &results);
        }
    }

    /// `--ingest` — embed the fetched pages as research sources (origin web).
    fn web_ingest(&mut self, query: &str, results: &[super::web::WebResult]) {
        use super::imports;
        let chunk_chars = self.cfg.research.import_chunk_chars.max(200);
        let now = chrono::Utc::now().to_rfc3339();
        let mut imports_store = imports::Imports::load(&self.layout);
        let mut total = 0usize;
        // BUG-7 — two distinct URLs in one batch can slug to the same name; track
        // names used this batch and disambiguate so the second doesn't delete the
        // first's just-embedded vectors. (Cross-batch re-ingest still replaces.)
        let mut batch_names: std::collections::HashSet<String> = std::collections::HashSet::new();
        for r in results {
            if r.text.trim().is_empty() {
                continue;
            }
            let base = imports::source_name(std::path::Path::new(&r.url));
            let name = if batch_names.insert(base.clone()) {
                base
            } else {
                let mut n = 2;
                loop {
                    let cand = format!("{base}-{n}");
                    if batch_names.insert(cand.clone()) {
                        break cand;
                    }
                    n += 1;
                }
            };
            let chunks = imports::chunk_text(&r.text, chunk_chars);
            let mut doc_ids = Vec::new();
            for (i, chunk) in chunks.iter().enumerate() {
                let meta = serde_json::json!({
                    "kind": imports::SOURCE_KIND, "source": r.url, "name": name,
                    "thread": self.thread.name, "chunk": i, "imported_at": now, "origin": "web",
                    "title": r.title,
                });
                if let Ok(id) = self.store.raw().add_document(meta, chunk.as_bytes()) {
                    doc_ids.push(id.to_string());
                }
            }
            if let Some(old) = imports_store.sources.get(&name) {
                for id in &old.doc_ids {
                    if let Ok(u) = uuid::Uuid::parse_str(id) {
                        let _ = self.store.raw().delete_document(u);
                    }
                }
            }
            total += doc_ids.len();
            let chunks_n = doc_ids.len();
            imports_store.sources.insert(
                name.clone(),
                imports::ImportedSource {
                    name,
                    path: r.url.clone(),
                    doc_ids,
                    thread: self.thread.name.clone(),
                    imported_at: now.clone(),
                    chunks: chunks_n,
                    mtime: None,
                    identity: String::new(),
                },
            );
        }
        let _ = imports_store.save(&self.layout);
        let report: String = results
            .iter()
            .map(|r| format!("• {}\n    {}", r.title, r.url))
            .collect::<Vec<_>>()
            .join("\n");
        self.chat_history.push(ChatTurn::with_response(
            format!("/web --ingest {query}"),
            format!("Ingested {} chunk(s) from {} page(s):\n{report}", total, results.len()),
        ));
        self.chat_scroll = 0;
        self.status_message = Some(format!("✓ web: ingested {total} chunk(s)"));
    }

    /// Default — ground an LLM chat answer on the fetched pages, cited by URL.
    /// The turn is marked web-grounded so a `/fact` from it is fact-checked
    /// before it commits (WC-P3).
    fn web_chat(&mut self, query: &str, results: &[super::web::WebResult]) {
        if self.stream_rx.is_some() {
            // 3.23 — never take over a live stream: keep the fetched sources as
            // a finished turn instead of orphaning the streaming one.
            let body = results
                .iter()
                .map(|r| format!("• {}\n    {}", r.title, r.url))
                .collect::<Vec<_>>()
                .join("\n");
            self.note_results_kept(format!("/web {query}"), body);
            return;
        }
        let ai = match crate::ai::AiClient::from_config(&self.cfg.llm) {
            Ok(a) => a,
            Err(e) => {
                self.status_message = Some(format!("no LLM provider: {e}"));
                return;
            }
        };
        let (model, _env) = match ai.resolve_provider(&self.cfg.llm, None) {
            Ok(m) => m,
            Err(e) => {
                self.status_message = Some(format!("provider error: {e}"));
                return;
            }
        };
        let (lang, _note) = crate::prose::resolve_prose_language(None, &self.cfg.language);
        let language = super::extract::language_name(&lang);
        // Build the web context block (bounded per result).
        let mut ctx = String::new();
        let mut sources: Vec<String> = Vec::new();
        for r in results {
            let body: String = r.text.chars().take(1500).collect();
            ctx.push_str(&format!("[{} — {}]\n{}\n\n", r.title, r.url, body.trim()));
            sources.push(if r.title.is_empty() { r.url.clone() } else { format!("{} ({})", r.title, r.url) });
        }
        let system = format!(
            "You are a research assistant. Answer the question using ONLY these web search results, \
             and cite the sources you use by title and URL. If the results don't answer it, say so. \
             Do not invent facts. Write in {language}.\n\nWeb results:\n{ctx}"
        );
        let mut turn = ChatTurn::new(format!("/web {query}"));
        turn.streaming = true;
        turn.web_grounded = true;
        turn.sources = sources;
        self.chat_history.push(turn);
        self.streaming_turn = Some(self.chat_history.len() - 1);
        self.chat_scroll = 0;
        let rx = spawn_chat_stream(
            ai.client.clone(),
            model.to_string(),
            Some(system),
            Vec::new(),
            query.to_string(),
            llm::CATEGORY,
        );
        self.stream_rx = Some(rx);
        self.status_message = Some(format!("web: grounding answer on {} source(s)…", results.len()));
    }

    /// `/promote [notes/path] [→ facts/path]` — turn a Note into a verified Fact
    /// (T-P5): re-run extraction over the note's text into Facts, with provenance
    /// `origin=promoted`. Non-destructive — the note stays.
    fn start_promote(&mut self, note: Option<String>, path: Option<String>) {
        // Resolve the source note: an explicit path, else the thread's most recent
        // note insertion.
        let note_path = note.or_else(|| {
            self.thread
                .turns
                .iter()
                .rev()
                .find(|t| t.kind == TurnKind::NoteInsertion)
                .and_then(|t| t.insertion_path.clone())
        });
        let Some(note_path) = note_path else {
            self.status_message =
                Some("usage: /promote <notes/path>  (no recent note to promote)".to_string());
            return;
        };
        let trimmed = note_path.trim().trim_start_matches('/');
        let node = self.hierarchy.find_by_path(trimmed).or_else(|| {
            let stripped = trimmed.strip_prefix("notes/").unwrap_or(trimmed);
            self.hierarchy.find_by_path(stripped)
        });
        let Some(node) = node else {
            self.status_message = Some(format!("note not found: {note_path}"));
            return;
        };
        let note_id = node.id;
        let text = match self.store.get_content(note_id) {
            Ok(Some(bytes)) => String::from_utf8_lossy(&bytes).trim().to_string(),
            _ => String::new(),
        };
        if text.is_empty() {
            self.status_message = Some("that note is empty".to_string());
            return;
        }
        let prov = ProvMeta {
            origin: "promoted".to_string(),
            query: String::new(),
            detail: note_path.clone(),
            ..Default::default()
        };
        self.start_extraction_from(TargetBook::Facts, text, None, path, "/promote", prov);
    }

    /// `/factcheck` — audit the Facts corpus: a chunked truth pass over every
    /// fact, then a single consistency pass over the whole set. Multi-call.
    fn start_factcheck(&mut self) {
        if self.factcheck.is_some() {
            self.status_message = Some("a fact-check is already running".to_string());
            return;
        }
        let Some(book_id) = self.facts_tree.root else {
            self.status_message = Some("no Facts book".to_string());
            return;
        };
        let facts = super::factcheck::gather_facts(&self.store, &self.hierarchy, book_id);
        // UD-P2 — authorial facts are excluded from the audit but counted.
        let undisputed = super::factcheck::gather_undisputed(&self.store, &self.hierarchy, book_id).len();
        if facts.is_empty() {
            self.status_message = Some(if undisputed > 0 {
                format!("no disputed facts to check — {undisputed} undisputed (try /undisputed)")
            } else {
                "no facts to check — add some first".to_string()
            });
            return;
        }
        // R2-E — one streaming turn carries the live tokens of each call, then the
        // final report when the audit finishes.
        let mut preview = ChatTurn::new("/factcheck".to_string());
        preview.streaming = true;
        self.chat_history.push(preview);
        self.chat_scroll = 0;
        let preview_idx = Some(self.chat_history.len() - 1);
        self.factcheck = Some(FactCheckState {
            facts,
            truth_phase: true,
            chunk_idx: 0,
            truth_report: String::new(),
            truth_verdicts: std::collections::BTreeMap::new(),
            consist_groups: Vec::new(),
            consist_idx: 0,
            consist_report: String::new(),
            rx: None,
            buf: String::new(),
            preview_idx,
            undisputed,
        });
        self.factcheck_next_call();
    }

    /// Spawn the next `/factcheck` call (a truth chunk, or the consistency pass).
    fn factcheck_next_call(&mut self) {
        let (lang, _note) = crate::prose::resolve_prose_language(None, &self.cfg.language);
        let language = super::extract::language_name(&lang);
        let Some(fc) = self.factcheck.as_mut() else { return };

        let total = fc.facts.len();
        let chunk_size = super::factcheck::TRUTH_CHUNK;
        let n_chunks = total.div_ceil(chunk_size);

        let (system, user, status) = if fc.truth_phase && fc.chunk_idx < n_chunks {
            let base = fc.chunk_idx * chunk_size;
            let chunk: Vec<&super::factcheck::FactEntry> =
                fc.facts[base..(base + chunk_size).min(total)].iter().collect();
            (
                super::factcheck::truth_system(language),
                super::factcheck::truth_user(&chunk),
                format!("fact-check: truth {}/{n_chunks}…", fc.chunk_idx + 1),
            )
        } else {
            // Truth pass done — build the bounded consistency groups once.
            if fc.truth_phase {
                fc.truth_phase = false;
                fc.consist_groups =
                    super::factcheck::consistency_groups(&fc.facts, super::factcheck::CONSIST_MAX);
            }
            if fc.consist_idx >= fc.consist_groups.len() {
                // No (more) consistency calls — assemble + emit the report.
                self.finish_factcheck();
                return;
            }
            let g = &fc.consist_groups[fc.consist_idx];
            let subset: Vec<&super::factcheck::FactEntry> = g.idxs.iter().map(|&i| &fc.facts[i]).collect();
            let status = format!(
                "fact-check: consistency {}/{} ({})…",
                fc.consist_idx + 1,
                fc.consist_groups.len(),
                g.label
            );
            (
                super::factcheck::consistency_system(language),
                super::factcheck::consistency_user(&subset),
                status,
            )
        };

        // 3.23 — on a provider error drop the live preview turn too (as
        // `contradict_error` does); it would otherwise spin forever.
        let preview_idx = self.factcheck.as_ref().and_then(|fc| fc.preview_idx);
        let ai = match crate::ai::AiClient::from_config(&self.cfg.llm) {
            Ok(a) => a,
            Err(e) => {
                self.drop_preview(preview_idx);
                self.status_message = Some(format!("no LLM provider: {e}"));
                self.factcheck = None;
                return;
            }
        };
        let (model, _env) = match ai.resolve_provider(&self.cfg.llm, None) {
            Ok(m) => m,
            Err(e) => {
                self.drop_preview(preview_idx);
                self.status_message = Some(format!("provider error: {e}"));
                self.factcheck = None;
                return;
            }
        };
        let rx = spawn_chat_stream(ai.client.clone(), model.to_string(), Some(system), Vec::new(), user, llm::CATEGORY);
        if let Some(fc) = self.factcheck.as_mut() {
            fc.rx = Some(rx);
            fc.buf.clear();
        }
        // Reset the live preview to this call's header; tokens append below it.
        if let Some(i) = preview_idx {
            if let Some(turn) = self.chat_history.get_mut(i) {
                turn.response = format!("⋯ {status}\n");
            }
        }
        self.status_message = Some(status);
    }

    /// Drain the in-flight `/factcheck` call; advance through truth chunks, then
    /// the consistency pass, then emit the report.
    fn poll_factcheck(&mut self) {
        let Some(fc) = self.factcheck.as_mut() else { return };
        let Some(rx) = fc.rx.as_mut() else { return };
        let preview_idx = fc.preview_idx;
        let mut done = false;
        let mut new_tokens = String::new();
        loop {
            match rx.try_recv() {
                Ok(StreamMsg::Token(t)) => {
                    new_tokens.push_str(&t);
                    fc.buf.push_str(&t);
                }
                Ok(StreamMsg::Done(_)) | Err(mpsc::error::TryRecvError::Disconnected) => {
                    done = true;
                    break;
                }
                Ok(StreamMsg::Error(e)) => {
                    self.drop_preview(preview_idx);
                    self.status_message = Some(format!("fact-check error: {e}"));
                    self.factcheck = None;
                    return;
                }
                Err(mpsc::error::TryRecvError::Empty) => break,
            }
        }
        // Mirror the just-arrived tokens into the live preview turn (dim).
        if !new_tokens.is_empty() {
            if let Some(i) = preview_idx {
                if let Some(turn) = self.chat_history.get_mut(i) {
                    turn.response.push_str(&new_tokens);
                }
            }
        }
        if !done {
            return;
        }
        // Record the finished call's output (truth chunk or one consistency group),
        // then spawn the next call — `factcheck_next_call` emits the final report
        // once every group is done.
        {
            let fc = self.factcheck.as_mut().unwrap();
            fc.rx = None;
            let out = std::mem::take(&mut fc.buf);
            if fc.truth_phase {
                // R3 — parse THIS chunk's reply against THIS chunk's facts, with
                // its own 1-based numbering, and merge the verdicts now. (The text
                // is still accumulated for the human-readable report below.)
                let base = fc.chunk_idx * super::factcheck::TRUTH_CHUNK;
                let end = (base + super::factcheck::TRUTH_CHUNK).min(fc.facts.len());
                let chunk_ids: Vec<uuid::Uuid> = fc.facts[base..end].iter().map(|f| f.id).collect();
                let now = chrono::Utc::now().to_rfc3339();
                let parsed = super::verdicts::parse_truth_report(out.trim(), &chunk_ids, &now);
                fc.truth_verdicts.extend(parsed);
                fc.truth_report.push_str(out.trim());
                fc.truth_report.push('\n');
                fc.chunk_idx += 1;
            } else {
                let multi = fc.consist_groups.len() > 1;
                let trimmed = out.trim();
                // Suppress the boilerplate "no contradictions" per-group when there
                // are several groups — only surface the groups that found something.
                let is_clean = trimmed.eq_ignore_ascii_case("No contradictions found.")
                    || trimmed.is_empty();
                if !(multi && is_clean) {
                    if multi {
                        let label = fc.consist_groups[fc.consist_idx].label.clone();
                        fc.consist_report.push_str(&format!("· {label}: "));
                    }
                    fc.consist_report.push_str(trimmed);
                    fc.consist_report.push('\n');
                }
                fc.consist_idx += 1;
            }
        }
        self.factcheck_next_call();
    }

    /// Assemble and emit the final `/factcheck` report, then clear the state.
    fn finish_factcheck(&mut self) {
        let Some(fc) = self.factcheck.as_ref() else { return };
        let total = fc.facts.len();
        let n_groups = fc.consist_groups.len();
        let undisputed = fc.undisputed;

        // RE-P5 — persist the per-fact verdicts (✓ / ? / ✗) accumulated per truth
        // chunk (R3), so the Facts tree can flag problem paragraphs.
        let parsed = fc.truth_verdicts.clone();
        let (mut accurate, mut dubious, mut inaccurate) = (0usize, 0usize, 0usize);
        for v in parsed.values() {
            match v.level {
                super::verdicts::Level::Accurate => accurate += 1,
                super::verdicts::Level::Dubious => dubious += 1,
                super::verdicts::Level::Inaccurate => inaccurate += 1,
            }
        }
        // Refresh only the just-checked facts (leave older marks for untouched nodes).
        for (k, v) in parsed {
            self.fact_verdicts.facts.insert(k, v);
        }
        let _ = self.fact_verdicts.save(&self.layout);
        let consistency = {
            let c = fc.consist_report.trim();
            if c.is_empty() { "No contradictions found.".to_string() } else { c.to_string() }
        };
        let undisputed_note = if undisputed > 0 {
            format!("\n※ {undisputed} undisputed fact(s) excluded (authorial · check with /undisputed)")
        } else {
            String::new()
        };
        let report = format!(
            "[/factcheck — {total} fact(s), {n_groups} consistency group(s)]\n\
             ✓ {accurate} accurate · ? {dubious} questionable · ✗ {inaccurate} inaccurate \
             (flags shown in the Facts tree · /whatswrong on a flagged fact){undisputed_note}\n\n\
             ── Factual accuracy ──\n{}\n\n── Mutual consistency ──\n{consistency}\n",
            fc.truth_report.trim(),
        );
        let preview_idx = fc.preview_idx;
        // Reuse the streaming preview turn for the final report (no duplicate turn).
        match preview_idx.and_then(|i| self.chat_history.get_mut(i)) {
            Some(turn) => {
                turn.response = report;
                turn.streaming = false;
            }
            None => self.chat_history.push(ChatTurn::with_response("/factcheck".to_string(), report)),
        }
        self.chat_scroll = 0;
        self.factcheck = None;
        self.status_message = Some(format!(
            "fact-check complete · {total} fact(s) · ✓{accurate} ?{dubious} ✗{inaccurate}"
        ));
    }

    /// SCHOLAR P1 — `/contradict`: a source-attributed contradiction scan of the
    /// Facts corpus. Self-drained multi-group consistency pass; each group's reply
    /// is parsed into `Clash` objects joined to each fact's provenance.
    fn start_contradict(&mut self) {
        self.start_pair_scan(false);
    }

    /// SCHOLAR — `/converge`: the confirmation counterpart to `/contradict`, over
    /// the same engine — where independent sources triangulate the same claim.
    fn start_converge(&mut self) {
        self.start_pair_scan(true);
    }

    /// The shared multi-group pair scan behind `/contradict` (`converge=false`) and
    /// `/converge` (`converge=true`): same gather + grouping + streaming machinery,
    /// differing only in the per-group prompt, the parse separator, and the render.
    fn start_pair_scan(&mut self, converge: bool) {
        if self.contradict.is_some() {
            self.status_message = Some("a Facts scan is already running".to_string());
            return;
        }
        let Some(book_id) = self.facts_tree.root else {
            self.status_message = Some("no Facts book".to_string());
            return;
        };
        let facts = super::factcheck::gather_facts(&self.store, &self.hierarchy, book_id);
        if facts.len() < 2 {
            self.status_message = Some(format!(
                "need at least 2 facts to scan ({} found — collect sources + /fact first)",
                facts.len()
            ));
            return;
        }
        let prov = super::provenance::Provenance::load(&self.layout);
        let sourced = super::contradiction::join_provenance(&facts, &prov);
        let groups = super::factcheck::consistency_groups(&facts, super::factcheck::CONSIST_MAX);

        let mut preview = ChatTurn::new(if converge { "/converge" } else { "/contradict" }.to_string());
        preview.streaming = true;
        self.chat_history.push(preview);
        let preview_idx = Some(self.chat_history.len() - 1);
        self.chat_scroll = 0;
        self.contradict = Some(ContradictState {
            sourced,
            groups,
            group_idx: 0,
            current: Vec::new(),
            clashes: Vec::new(),
            rx: None,
            buf: String::new(),
            preview_idx,
            converge,
        });
        self.contradict_next_call();
    }

    /// Advance to the next consistency group (or finish when done), spawning its
    /// LLM stream. Skips groups with fewer than two facts.
    fn contradict_next_call(&mut self) {
        loop {
            let (finished, gf, label, group_no, total) = {
                let Some(cs) = self.contradict.as_ref() else { return };
                if cs.group_idx >= cs.groups.len() {
                    (true, Vec::new(), String::new(), 0, 0)
                } else {
                    let g = &cs.groups[cs.group_idx];
                    let gf: Vec<_> = g.idxs.iter().filter_map(|&i| cs.sourced.get(i).cloned()).collect();
                    (false, gf, g.label.clone(), cs.group_idx + 1, cs.groups.len())
                }
            };
            if finished {
                self.finish_contradict();
                return;
            }
            if gf.len() < 2 {
                if let Some(cs) = self.contradict.as_mut() {
                    cs.group_idx += 1;
                }
                continue;
            }
            let converge = self.contradict.as_ref().is_some_and(|c| c.converge);
            let (lang, _n) = crate::prose::resolve_prose_language(None, &self.cfg.language);
            let language = super::extract::language_name(&lang);
            let system = if converge {
                super::contradiction::agreement_system(language)
            } else {
                super::factcheck::consistency_system(language)
            };
            let user = super::contradiction::consistency_user(&gf);
            let ai = match crate::ai::AiClient::from_config(&self.cfg.llm) {
                Ok(a) => a,
                Err(e) => return self.contradict_error(format!("no LLM provider: {e}")),
            };
            let (model, _env) = match ai.resolve_provider(&self.cfg.llm, None) {
                Ok(m) => m,
                Err(e) => return self.contradict_error(format!("provider: {e}")),
            };
            let rx = spawn_chat_stream(
                ai.client.clone(),
                model.to_string(),
                Some(system),
                Vec::new(),
                user,
                llm::CATEGORY,
            );
            let preview_idx = self.contradict.as_ref().and_then(|c| c.preview_idx);
            if let Some(cs) = self.contradict.as_mut() {
                cs.rx = Some(rx);
                cs.buf.clear();
                cs.current = gf;
            }
            if let Some(turn) = preview_idx.and_then(|i| self.chat_history.get_mut(i)) {
                turn.response = format!("⋯ checking {label} ({group_no}/{total})…\n");
            }
            return;
        }
    }

    /// Drain the in-flight group's stream; on completion parse it into clashes and
    /// advance to the next group.
    fn poll_contradict(&mut self) {
        let mut done = false;
        let mut new_tokens = String::new();
        let mut err: Option<String> = None;
        {
            let Some(cs) = self.contradict.as_mut() else { return };
            let Some(rx) = cs.rx.as_mut() else { return };
            loop {
                match rx.try_recv() {
                    Ok(StreamMsg::Token(t)) => {
                        new_tokens.push_str(&t);
                        cs.buf.push_str(&t);
                    }
                    Ok(StreamMsg::Done(_)) => {
                        done = true;
                        break;
                    }
                    Ok(StreamMsg::Error(e)) => {
                        err = Some(e);
                        break;
                    }
                    Err(mpsc::error::TryRecvError::Empty) => break,
                    Err(mpsc::error::TryRecvError::Disconnected) => {
                        done = true;
                        break;
                    }
                }
            }
        }
        if let Some(e) = err {
            return self.contradict_error(e);
        }
        if !new_tokens.is_empty() {
            let idx = self.contradict.as_ref().and_then(|c| c.preview_idx);
            if let Some(turn) = idx.and_then(|i| self.chat_history.get_mut(i)) {
                turn.response.push_str(&new_tokens);
            }
        }
        if !done {
            return;
        }
        let parsed = {
            let cs = self.contradict.as_mut().unwrap();
            cs.rx = None;
            let buf = std::mem::take(&mut cs.buf);
            let current = std::mem::take(&mut cs.current);
            if cs.converge {
                super::contradiction::parse_concords(&buf, &current)
            } else {
                super::contradiction::parse_clashes(&buf, &current)
            }
        };
        if let Some(cs) = self.contradict.as_mut() {
            cs.clashes.extend(parsed);
            cs.group_idx += 1;
        }
        self.contradict_next_call();
    }

    /// Render the accumulated pairs into the preview turn and clear the scan.
    fn finish_contradict(&mut self) {
        let Some(cs) = self.contradict.take() else { return };
        let converge = cs.converge;
        let pairs = super::contradiction::dedupe(cs.clashes);
        // SCHOLAR P3 — persist the topic-clustered findings before they're stringified.
        if let Some(book_id) = self.facts_tree.root {
            let facts = super::factcheck::gather_facts(&self.store, &self.hierarchy, book_id);
            let hash = super::scholar_report::ScholarReport::corpus_hash(&facts);
            super::scholar_report::ScholarReport::record_pairs(
                &self.layout,
                &self.cfg.language,
                converge,
                &pairs,
                hash,
            );
        }
        let n = pairs.len();
        let (report, prompt, verb) = if converge {
            (super::contradiction::render_convergence(&pairs), "/converge", "converge")
        } else {
            (super::contradiction::render_report(&pairs), "/contradict", "contradict")
        };
        match cs.preview_idx.and_then(|i| self.chat_history.get_mut(i)) {
            Some(turn) => {
                turn.response = report;
                turn.streaming = false;
            }
            None => self
                .chat_history
                .push(ChatTurn::with_response(prompt.to_string(), report)),
        }
        self.chat_scroll = 0;
        self.status_message = Some(format!("{verb} complete · {n} finding(s)"));
    }

    /// Abort the scan on an LLM error, dropping the preview turn.
    fn contradict_error(&mut self, msg: String) {
        let idx = self.contradict.as_ref().and_then(|c| c.preview_idx);
        self.drop_preview(idx);
        self.contradict = None;
        self.status_message = Some(format!("contradict: {msg}"));
    }

    /// SCHOLAR P2 — `/relate <claim>`: relate a claim to the corpus (nearest facts
    /// + source passages), grading each as contradiction (a risk) or confirmation
    /// (support to cite). Retrieval is synchronous (local vector queries); only the
    /// graded judge call is async.
    fn start_relate(&mut self, claim: String) {
        if self.relate.is_some() {
            self.status_message = Some("a relate judge is already running".to_string());
            return;
        }
        let claim = claim.trim().to_string();
        if claim.is_empty() {
            self.status_message = Some("usage: /relate <claim>".to_string());
            return;
        }
        // Retrieve evidence: nearest facts + nearest ingested-source passages.
        let mut evidence: Vec<super::contradiction::Evidence> = Vec::new();
        if let Some(book_id) = self.facts_tree.root {
            if let Ok(passages) = crate::book_rag::retrieval::retrieve(
                &self.store,
                &self.hierarchy,
                &self.cfg.book_rag,
                book_id,
                &claim,
            ) {
                for p in passages.into_iter().filter(|p| p.is_hit).take(6) {
                    evidence.push(super::contradiction::Evidence {
                        label: format!("fact: {}", p.breadcrumb),
                        body: p.body,
                    });
                }
            }
        }
        for sp in super::rag::retrieve_source_passages(&self.store, &claim, 6) {
            evidence.push(super::contradiction::Evidence {
                label: format!("source: {}", sp.name),
                body: sp.body,
            });
        }
        if evidence.is_empty() {
            self.status_message = Some(
                "relate: no facts or sources bear on that — collect some (/fact, /archive, …) first"
                    .to_string(),
            );
            return;
        }

        // Resolve the client BEFORE pushing the preview, so a provider error
        // leaves no orphan turn.
        let ai = match crate::ai::AiClient::from_config(&self.cfg.llm) {
            Ok(a) => a,
            Err(e) => {
                self.status_message = Some(format!("relate: no LLM provider: {e}"));
                return;
            }
        };
        let (model, _env) = match ai.resolve_provider(&self.cfg.llm, None) {
            Ok(m) => m,
            Err(e) => {
                self.status_message = Some(format!("relate: provider: {e}"));
                return;
            }
        };
        let (lang, _n) = crate::prose::resolve_prose_language(None, &self.cfg.language);
        let language = super::extract::language_name(&lang);
        let system = super::contradiction::relate_system(language);
        let user = super::contradiction::relate_user(&claim, &evidence);
        let rx = spawn_chat_stream(
            ai.client.clone(),
            model.to_string(),
            Some(system),
            Vec::new(),
            user,
            llm::CATEGORY,
        );

        let mut preview = ChatTurn::new(format!("/relate {claim}"));
        preview.streaming = true;
        self.chat_history.push(preview);
        let preview_idx = Some(self.chat_history.len() - 1);
        self.chat_scroll = 0;
        self.relate = Some(RelateState {
            claim,
            evidence,
            rx: Some(rx),
            buf: String::new(),
            preview_idx,
        });
        self.status_message = Some("Relating claim to the corpus…".to_string());
    }

    /// Drain the graded-judge stream; on completion parse + render the relations.
    fn poll_relate(&mut self) {
        let mut done = false;
        let mut new_tokens = String::new();
        let mut err: Option<String> = None;
        {
            let Some(rs) = self.relate.as_mut() else { return };
            let Some(rx) = rs.rx.as_mut() else { return };
            loop {
                match rx.try_recv() {
                    Ok(StreamMsg::Token(t)) => {
                        new_tokens.push_str(&t);
                        rs.buf.push_str(&t);
                    }
                    Ok(StreamMsg::Done(_)) => {
                        done = true;
                        break;
                    }
                    Ok(StreamMsg::Error(e)) => {
                        err = Some(e);
                        break;
                    }
                    Err(mpsc::error::TryRecvError::Empty) => break,
                    Err(mpsc::error::TryRecvError::Disconnected) => {
                        done = true;
                        break;
                    }
                }
            }
        }
        if let Some(e) = err {
            let idx = self.relate.as_ref().and_then(|r| r.preview_idx);
            self.drop_preview(idx);
            self.relate = None;
            self.status_message = Some(format!("relate: {e}"));
            return;
        }
        if !new_tokens.is_empty() {
            let idx = self.relate.as_ref().and_then(|r| r.preview_idx);
            if let Some(turn) = idx.and_then(|i| self.chat_history.get_mut(i)) {
                turn.response.push_str(&new_tokens);
            }
        }
        if !done {
            return;
        }
        self.finish_relate();
    }

    /// Parse the judge reply into graded relations and render them into the
    /// preview turn (contradictions and confirmations, split).
    fn finish_relate(&mut self) {
        let Some(rs) = self.relate.take() else { return };
        let relations = super::contradiction::parse_relations(&rs.buf, &rs.evidence);
        // SCHOLAR P3 — merge these relations (for this claim) into the persistent report.
        if let Some(book_id) = self.facts_tree.root {
            let facts = super::factcheck::gather_facts(&self.store, &self.hierarchy, book_id);
            let hash = super::scholar_report::ScholarReport::corpus_hash(&facts);
            super::scholar_report::ScholarReport::record_relations(
                &self.layout,
                &self.cfg.language,
                &rs.claim,
                &relations,
                hash,
            );
        }
        let n = relations.len();
        let report = super::contradiction::render_relations(&rs.claim, &relations);
        match rs.preview_idx.and_then(|i| self.chat_history.get_mut(i)) {
            Some(turn) => {
                turn.response = report;
                turn.streaming = false;
            }
            None => self
                .chat_history
                .push(ChatTurn::with_response(format!("/relate {}", rs.claim), report)),
        }
        self.chat_scroll = 0;
        self.status_message = Some(format!("relate complete · {n} relation(s)"));
    }

    /// SCHOLAR P3 — `/report`: render the persisted, topic-clustered SCHOLAR report
    /// (accumulated `/contradict` + `/converge` + `/relate` findings), flagging
    /// staleness if the Facts corpus has changed since.
    fn show_report(&mut self) {
        let body = report_render(
            &self.store,
            &self.hierarchy,
            &self.layout,
            self.facts_tree.root,
            &self.cfg.language,
        );
        self.chat_history.push(ChatTurn::with_response("/report".to_string(), body));
        self.chat_scroll = 0;
        self.status_message = Some("SCHOLAR report".to_string());
    }

    /// SCHOLAR — `/socrates [topic]`: point Inner Socrates' Dialectician at the
    /// Facts corpus. Retrieval is synchronous (nearest facts for a topic, or a
    /// bounded sample of the whole corpus); one async Socratic call follows.
    fn start_socrates(&mut self, topic: String) {
        if self.socrates.is_some() {
            self.status_message = Some("a Socratic reading is already running".to_string());
            return;
        }
        let topic = topic.trim().to_string();
        let Some(book_id) = self.facts_tree.root else {
            self.status_message = Some("no Facts book".to_string());
            return;
        };
        // Build the facts block: nearest facts for a topic, else a bounded sample.
        const CAP: usize = 6000;
        let mut facts_block = String::new();
        if topic.is_empty() {
            let facts = super::factcheck::gather_facts(&self.store, &self.hierarchy, book_id);
            for f in facts.iter() {
                facts_block.push_str(f.text.trim());
                facts_block.push_str("\n\n");
                if facts_block.len() > CAP {
                    break;
                }
            }
        } else {
            match crate::book_rag::retrieval::retrieve(
                &self.store,
                &self.hierarchy,
                &self.cfg.book_rag,
                book_id,
                &topic,
            ) {
                Ok(passages) => {
                    for p in passages.into_iter().filter(|p| p.is_hit) {
                        facts_block.push_str(p.body.trim());
                        facts_block.push_str("\n\n");
                        if facts_block.len() > CAP {
                            break;
                        }
                    }
                }
                Err(e) => {
                    self.status_message = Some(format!("socrates: retrieval failed: {e}"));
                    return;
                }
            }
        }
        if facts_block.trim().is_empty() {
            self.status_message = Some(
                "socrates: no facts to examine — collect some (/fact, /archive, …) first"
                    .to_string(),
            );
            return;
        }

        let persona = super::socrates::dialectician(&self.layout.root);
        // A facts corpus has no fiction frame; prefer the project genre, else academic.
        let genre = self
            .cfg
            .genre
            .as_deref()
            .filter(|g| !g.trim().is_empty())
            .unwrap_or("academic");
        let (system, user) = super::socrates::build_prompts(&persona, Some(genre), &facts_block);

        let ai = match crate::ai::AiClient::from_config(&self.cfg.llm) {
            Ok(a) => a,
            Err(e) => {
                self.status_message = Some(format!("socrates: no LLM provider: {e}"));
                return;
            }
        };
        let (model, _env) = match ai.resolve_provider(&self.cfg.llm, None) {
            Ok(m) => m,
            Err(e) => {
                self.status_message = Some(format!("socrates: provider: {e}"));
                return;
            }
        };
        let rx = spawn_chat_stream(
            ai.client.clone(),
            model.to_string(),
            Some(system),
            Vec::new(),
            user,
            llm::CATEGORY,
        );

        let prompt = if topic.is_empty() {
            "/socrates".to_string()
        } else {
            format!("/socrates {topic}")
        };
        let mut preview = ChatTurn::new(prompt);
        preview.streaming = true;
        preview.response = "⋯ the Dialectician is reading the corpus…".to_string();
        self.chat_history.push(preview);
        let preview_idx = Some(self.chat_history.len() - 1);
        self.chat_scroll = 0;
        self.socrates = Some(SocratesState {
            topic,
            persona_id: persona.id,
            rx: Some(rx),
            buf: String::new(),
            preview_idx,
        });
        self.status_message = Some("Socratic reading of the corpus…".to_string());
    }

    /// Drain the Socratic call; the reply is JSON, so we accumulate silently and
    /// parse on completion (no raw-token mirroring).
    fn poll_socrates(&mut self) {
        let mut done = false;
        let mut err: Option<String> = None;
        {
            let Some(ss) = self.socrates.as_mut() else { return };
            let Some(rx) = ss.rx.as_mut() else { return };
            loop {
                match rx.try_recv() {
                    Ok(StreamMsg::Token(t)) => ss.buf.push_str(&t),
                    Ok(StreamMsg::Done(_)) => {
                        done = true;
                        break;
                    }
                    Ok(StreamMsg::Error(e)) => {
                        err = Some(e);
                        break;
                    }
                    Err(mpsc::error::TryRecvError::Empty) => break,
                    Err(mpsc::error::TryRecvError::Disconnected) => {
                        done = true;
                        break;
                    }
                }
            }
        }
        if let Some(e) = err {
            let idx = self.socrates.as_ref().and_then(|s| s.preview_idx);
            self.drop_preview(idx);
            self.socrates = None;
            self.status_message = Some(format!("socrates: {e}"));
            return;
        }
        if done {
            self.finish_socrates();
        }
    }

    /// Parse the reply into Socratic questions and render them into the preview.
    fn finish_socrates(&mut self) {
        let Some(ss) = self.socrates.take() else { return };
        let findings = super::socrates::parse(&ss.buf, &ss.persona_id);
        let n = findings.len();
        let report = super::socrates::render(&ss.topic, &findings);
        match ss.preview_idx.and_then(|i| self.chat_history.get_mut(i)) {
            Some(turn) => {
                turn.response = report;
                turn.streaming = false;
            }
            None => {
                let prompt = if ss.topic.is_empty() {
                    "/socrates".to_string()
                } else {
                    format!("/socrates {}", ss.topic)
                };
                self.chat_history.push(ChatTurn::with_response(prompt, report));
            }
        }
        self.chat_scroll = 0;
        self.status_message = Some(format!("socrates · {n} question(s)"));
    }

    /// RESRCH-UNDISPUTED (UD-P3) — `/undisputed`: a chunked, language-aware
    /// common-sense check over the authorial (undisputed) facts. Read-only —
    /// reports into the chat, never rewrites. Mirrors `/factcheck`'s truth phase.
    fn start_undisputed(&mut self) {
        if self.undisputed_check.is_some() {
            self.status_message = Some("an undisputed check is already running".to_string());
            return;
        }
        let Some(book_id) = self.facts_tree.root else {
            self.status_message = Some("no Facts book".to_string());
            return;
        };
        let facts = super::factcheck::gather_undisputed(&self.store, &self.hierarchy, book_id);
        if facts.is_empty() {
            self.status_message =
                Some("no undisputed facts — mark one with `u` (※) in the Facts tree first".to_string());
            return;
        }
        let mut preview = ChatTurn::new("/undisputed".to_string());
        preview.streaming = true;
        self.chat_history.push(preview);
        self.chat_scroll = 0;
        let preview_idx = Some(self.chat_history.len() - 1);
        self.undisputed_check = Some(UndisputedState {
            facts,
            chunk_idx: 0,
            report: String::new(),
            verdicts: std::collections::BTreeMap::new(),
            rx: None,
            buf: String::new(),
            preview_idx,
        });
        self.undisputed_next_call();
    }

    /// Spawn the next `/undisputed` common-sense chunk, or finalise.
    fn undisputed_next_call(&mut self) {
        let (lang, _note) = crate::prose::resolve_prose_language(None, &self.cfg.language);
        let language = super::extract::language_name(&lang);
        let (base, chunk_n, total, n_chunks) = {
            let Some(uc) = self.undisputed_check.as_ref() else { return };
            let total = uc.facts.len();
            let n_chunks = total.div_ceil(super::factcheck::TRUTH_CHUNK);
            if uc.chunk_idx >= n_chunks {
                self.finish_undisputed();
                return;
            }
            (uc.chunk_idx * super::factcheck::TRUTH_CHUNK, uc.chunk_idx + 1, total, n_chunks)
        };
        let (system, user) = {
            let uc = self.undisputed_check.as_ref().unwrap();
            let chunk: Vec<&super::factcheck::FactEntry> = uc.facts
                [base..(base + super::factcheck::TRUTH_CHUNK).min(total)]
                .iter()
                .collect();
            (super::factcheck::undisputed_system(language), super::factcheck::truth_user(&chunk))
        };
        let ai = match crate::ai::AiClient::from_config(&self.cfg.llm) {
            Ok(a) => a,
            Err(e) => {
                self.status_message = Some(format!("no LLM provider: {e}"));
                self.undisputed_check = None;
                return;
            }
        };
        let (model, _env) = match ai.resolve_provider(&self.cfg.llm, None) {
            Ok(m) => m,
            Err(e) => {
                self.status_message = Some(format!("provider error: {e}"));
                self.undisputed_check = None;
                return;
            }
        };
        let status = format!("undisputed: common sense {chunk_n}/{n_chunks}…");
        let rx = spawn_chat_stream(ai.client.clone(), model.to_string(), Some(system), Vec::new(), user, llm::CATEGORY);
        let preview_idx = self.undisputed_check.as_ref().and_then(|u| u.preview_idx);
        if let Some(uc) = self.undisputed_check.as_mut() {
            uc.rx = Some(rx);
            uc.buf.clear();
        }
        if let Some(i) = preview_idx {
            if let Some(t) = self.chat_history.get_mut(i) {
                t.response = format!("⋯ {status}\n");
            }
        }
        self.status_message = Some(status);
    }

    /// Drain the in-flight `/undisputed` chunk; advance or finalise.
    fn poll_undisputed(&mut self) {
        let Some(uc) = self.undisputed_check.as_mut() else { return };
        let Some(rx) = uc.rx.as_mut() else { return };
        let preview_idx = uc.preview_idx;
        let mut done = false;
        let mut new_tokens = String::new();
        loop {
            match rx.try_recv() {
                Ok(StreamMsg::Token(t)) => {
                    new_tokens.push_str(&t);
                    uc.buf.push_str(&t);
                }
                Ok(StreamMsg::Done(_)) | Err(mpsc::error::TryRecvError::Disconnected) => {
                    done = true;
                    break;
                }
                Ok(StreamMsg::Error(e)) => {
                    self.drop_preview(preview_idx);
                    self.status_message = Some(format!("undisputed error: {e}"));
                    self.undisputed_check = None;
                    return;
                }
                Err(mpsc::error::TryRecvError::Empty) => break,
            }
        }
        if !new_tokens.is_empty() {
            if let Some(i) = preview_idx {
                if let Some(t) = self.chat_history.get_mut(i) {
                    t.response.push_str(&new_tokens);
                }
            }
        }
        if !done {
            return;
        }
        {
            let uc = self.undisputed_check.as_mut().unwrap();
            uc.rx = None;
            let out = std::mem::take(&mut uc.buf);
            // R3 — parse this chunk's reply against this chunk's facts (its own
            // 1-based numbering) and merge, rather than re-parsing the concatenation.
            let base = uc.chunk_idx * super::factcheck::TRUTH_CHUNK;
            let end = (base + super::factcheck::TRUTH_CHUNK).min(uc.facts.len());
            let chunk_ids: Vec<uuid::Uuid> = uc.facts[base..end].iter().map(|f| f.id).collect();
            let now = chrono::Utc::now().to_rfc3339();
            let parsed = super::verdicts::parse_undisputed_report(out.trim(), &chunk_ids, &now);
            uc.verdicts.extend(parsed);
            uc.report.push_str(out.trim());
            uc.report.push('\n');
            uc.chunk_idx += 1;
        }
        self.undisputed_next_call();
    }

    /// Assemble + emit the `/undisputed` report (with a PLAUSIBLE/ODD/INCOHERENT
    /// tally), then clear the state.
    fn finish_undisputed(&mut self) {
        let Some(uc) = self.undisputed_check.as_ref() else { return };
        let total = uc.facts.len();
        // UD-P4 — persist the per-fact common-sense verdicts accumulated per chunk
        // (R3), and tally from the SAME parsed verdicts so the header count agrees
        // with the persisted ※ glyphs (was a substring scan of the report text).
        let parsed = uc.verdicts.clone();
        let (mut plausible, mut odd, mut incoherent) = (0usize, 0usize, 0usize);
        for v in parsed.values() {
            match v.level {
                super::verdicts::Level::Accurate => plausible += 1,
                super::verdicts::Level::Dubious => odd += 1,
                super::verdicts::Level::Inaccurate => incoherent += 1,
            }
        }
        for (k, v) in parsed {
            self.undisputed_verdicts.facts.insert(k, v);
        }
        let _ = self.undisputed_verdicts.save_undisputed(&self.layout);
        let report = format!(
            "[/undisputed — {total} authorial fact(s)]\n\
             ✓ {plausible} plausible · ? {odd} odd · ✗ {incoherent} incoherent \
             (internal common sense only — real-world truth deliberately not checked)\n\n{}\n",
            uc.report.trim(),
        );
        let preview_idx = uc.preview_idx;
        match preview_idx.and_then(|i| self.chat_history.get_mut(i)) {
            Some(turn) => {
                turn.response = report;
                turn.streaming = false;
            }
            None => self.chat_history.push(ChatTurn::with_response("/undisputed".to_string(), report)),
        }
        self.chat_scroll = 0;
        self.undisputed_check = None;
        self.status_message =
            Some(format!("undisputed check complete · {total} · ✓{plausible} ?{odd} ✗{incoherent}"));
    }

    /// R-P15 — start a `/chain` pipeline (steps already `→`-split + trimmed).
    fn start_chain(&mut self, steps: Vec<String>) {
        if self.chain.is_some() {
            self.status_message = Some("a chain is already running".to_string());
            return;
        }
        if steps.is_empty() {
            self.status_message = Some("usage: /chain q1 → q2 → q3".to_string());
            return;
        }
        self.chain = Some(ChainState { steps, current: 0, accumulated: Vec::new(), rx: None, turn_idx: 0 });
        self.start_chain_step();
    }

    /// Spawn the current chain step's stream (with prior steps as context).
    fn start_chain_step(&mut self) {
        let Some(chain) = self.chain.as_mut() else { return };
        let i = chain.current;
        let total = chain.steps.len();
        let step = chain.steps[i].clone();
        let accumulated = chain.accumulated.join("\n\n");

        let ai = match crate::ai::AiClient::from_config(&self.cfg.llm) {
            Ok(a) => a,
            Err(e) => {
                self.status_message = Some(format!("no LLM provider: {e}"));
                self.chain = None;
                return;
            }
        };
        let (model, _env) = match ai.resolve_provider(&self.cfg.llm, None) {
            Ok(m) => m,
            Err(e) => {
                self.status_message = Some(format!("provider error: {e}"));
                self.chain = None;
                return;
            }
        };

        let (rag, sources, grounding) = super::rag::build_context(
            &self.store,
            &self.cfg,
            &self.hierarchy,
            self.facts_tree.root,
            &self.pinned_nodes,
            self.thread.rag_mode,
            &step,
        );
        let mut system = llm::system_prompt(self.thread.rag_mode, rag.as_deref());
        if i > 0 {
            system.push_str(&format!(
                "\n\nPrevious research (step {}/{}):\n{}",
                i,
                total,
                accumulated
            ));
        }

        let mut turn = ChatTurn::new(format!("[Step {}/{}] {}", i + 1, total, step));
        turn.streaming = true;
        turn.model = model.to_string();
        turn.sources = sources;
        turn.grounding = grounding;
        self.chat_history.push(turn);
        let turn_idx = self.chat_history.len() - 1;
        self.chat_scroll = 0;

        let rx = spawn_chat_stream(
            ai.client.clone(),
            model.to_string(),
            Some(system),
            Vec::new(),
            step,
            llm::CATEGORY,
        );
        if let Some(chain) = self.chain.as_mut() {
            chain.rx = Some(rx);
            chain.turn_idx = turn_idx;
        }
        self.status_message = Some(format!("[Step {}/{} running…]", i + 1, total));
    }

    /// Drain the current chain step; on completion, advance to the next step or
    /// finish the chain.
    fn poll_chain(&mut self) {
        let Some(chain) = self.chain.as_mut() else { return };
        let Some(rx) = chain.rx.as_mut() else { return };
        let idx = chain.turn_idx;
        let mut done = false;
        let mut errored = false;
        loop {
            match rx.try_recv() {
                Ok(StreamMsg::Token(t)) => {
                    if let Some(turn) = self.chat_history.get_mut(idx) {
                        turn.response.push_str(&t);
                    }
                }
                Ok(StreamMsg::Done(usage)) => {
                    if let Some(turn) = self.chat_history.get_mut(idx) {
                        turn.usage = usage;
                    }
                    done = true;
                    break;
                }
                Err(mpsc::error::TryRecvError::Disconnected) => {
                    done = true;
                    break;
                }
                Ok(StreamMsg::Error(e)) => {
                    if let Some(turn) = self.chat_history.get_mut(idx) {
                        turn.response.push_str(&format!("\n[error: {e}]"));
                    }
                    done = true;
                    errored = true;
                    break;
                }
                Err(mpsc::error::TryRecvError::Empty) => break,
            }
        }
        if !done {
            return;
        }
        // Finalise this step.
        let response = self.chat_history.get(idx).map(|t| t.response.clone()).unwrap_or_default();
        if let Some(turn) = self.chat_history.get_mut(idx) {
            turn.streaming = false;
            let (cost, exact) = llm::cost_for(
                &self.cfg.cost,
                &turn.model,
                turn.usage,
                &turn.prompt,
                &turn.response,
            );
            turn.cost = cost;
            self.session_cost += cost;
            self.session_cost_exact &= exact;
        }
        let Some(chain) = self.chain.as_mut() else { return };
        chain.rx = None;
        // A failed step must not feed its `[error: …]` text forward as "previous
        // research" for the next step — stop the chain here instead.
        if errored {
            let step = chain.current + 1;
            self.chain = None;
            self.status_message = Some(format!("chain stopped: step {step} failed"));
            return;
        }
        chain.accumulated.push(response);
        chain.current += 1;
        if chain.current < chain.steps.len() {
            self.start_chain_step();
        } else {
            self.chain = None;
            self.status_message = Some("chain complete".to_string());
        }
    }

    /// `/rag [facts+full|facts|full]` — set the mode explicitly, or cycle when
    /// no argument is given.
    fn set_rag_mode(&mut self, arg: Option<&str>) {
        use super::thread::RagMode;
        let mode = match arg.map(|a| a.trim().to_ascii_lowercase()) {
            Some(a) if a == "facts" || a == "facts-only" || a == "factsonly" => Some(RagMode::FactsOnly),
            Some(a) if a == "full" || a == "full-only" || a == "fullonly" => Some(RagMode::FullOnly),
            Some(a) if a == "facts+full" || a == "both" => Some(RagMode::FactsPlusFull),
            Some(_) => None,
            None => Some(self.thread.rag_mode.next()),
        };
        match mode {
            Some(m) => {
                self.thread.rag_mode = m;
                let _ = self.thread.save(&self.layout);
                self.status_message = Some(format!("RAG: {}", m.label()));
            }
            None => self.status_message = Some("usage: /rag [facts+full|facts|full]".to_string()),
        }
    }

    /// `/save [name]` — rename the current thread (and migrate its file), or
    /// just persist when no name is given.
    fn save_thread_as(&mut self, name: Option<&str>) {
        if let Some(name) = name.map(str::trim).filter(|s| !s.is_empty()) {
            let old_slug = self.thread.name.clone();
            let old_display = self.thread.display_name.clone();
            let new_slug = thread::thread_slug(name);
            // 3.23 — never overwrite another thread's file (and then delete our
            // own): a rename onto an existing slug is refused.
            if new_slug != old_slug && ResearchThread::path(&self.layout, &new_slug).map(|p| p.exists()).unwrap_or(false) {
                self.status_message = Some(format!("a thread named `{name}` already exists"));
                return;
            }
            self.thread.display_name = name.to_string();
            self.thread.name = new_slug.clone();
            match self.thread.save(&self.layout) {
                Ok(()) => {
                    if new_slug != old_slug {
                        let _ = thread::delete_thread(&self.layout, &old_slug);
                    }
                    self.status_message = Some(format!("saved as `{name}`"));
                }
                Err(e) => {
                    // Revert the in-memory rename: the old file is still the
                    // one on disk.
                    self.thread.name = old_slug;
                    self.thread.display_name = old_display;
                    self.status_message = Some(format!("save failed: {e}"));
                }
            }
        } else {
            let _ = self.thread.save(&self.layout);
            self.status_message = Some("thread saved".to_string());
        }
    }

    /// R-P7 — start a streamed research query. Builds the system prompt (RAG
    /// context arrives in R-P8), replays the prior turns, and spawns the stream.
    fn start_query(&mut self, prompt: String) {
        // Already streaming (or a `/web` / `/triangulate` gather about to)?
        // Refuse — one in-flight answer at a time.
        if self.answer_in_flight() {
            self.status_message = Some("a query is still streaming…".to_string());
            return;
        }
        let ai = match crate::ai::AiClient::from_config(&self.cfg.llm) {
            Ok(a) => a,
            Err(e) => {
                self.chat_history
                    .push(ChatTurn::with_response(prompt, format!("[no LLM provider: {e}]")));
                return;
            }
        };
        let (model, _env) = match ai.resolve_provider(&self.cfg.llm, None) {
            Ok(m) => m,
            Err(e) => {
                self.chat_history
                    .push(ChatTurn::with_response(prompt, format!("[provider error: {e}]")));
                return;
            }
        };

        // R8 — replay only genuine Q&A turns, most-recent first, bounded by count
        // and characters. Unbounded replay grows every query until the provider
        // rejects it; and command outputs (`/diff`, `/world`, …) and error
        // placeholders replayed as assistant messages only pollute the context.
        const MAX_REPLAY_TURNS: usize = 12;
        const MAX_REPLAY_CHARS: usize = 24_000;
        let mut picked: Vec<&ChatTurn> = Vec::new();
        let mut budget = MAX_REPLAY_CHARS;
        for t in self.chat_history.iter().rev() {
            if t.streaming || t.prompt.trim_start().starts_with('/') {
                continue; // in-flight, or a slash-command output
            }
            // 3.21 — a failed stream appends `\n[error: …]`: trim before the test.
            let r = t.response.trim_start();
            let is_placeholder = r.starts_with("[no ")
                || r.starts_with("[provider error")
                || r.starts_with("[error");
            if is_placeholder || t.response.trim().is_empty() {
                continue;
            }
            let cost = t.prompt.len() + t.response.len();
            if picked.len() >= MAX_REPLAY_TURNS || cost > budget {
                break;
            }
            budget -= cost;
            picked.push(t);
        }
        picked.reverse();
        let history: Vec<AiTurn> = picked
            .iter()
            .flat_map(|t| {
                [AiTurn::User(t.prompt.clone()), AiTurn::Assistant(t.response.clone())]
            })
            .collect();

        // R-P8 / R2-B — assemble RAG context (pins + Facts + imported sources),
        // gated by mode; `sources` names the imported docs that grounded it.
        let (rag, sources, grounding) = super::rag::build_context(
            &self.store,
            &self.cfg,
            &self.hierarchy,
            self.facts_tree.root,
            &self.pinned_nodes,
            self.thread.rag_mode,
            &prompt,
        );
        let system = llm::system_prompt(self.thread.rag_mode, rag.as_deref());

        let mut turn = ChatTurn::new(prompt.clone());
        turn.streaming = true;
        turn.model = model.to_string();
        turn.sources = sources;
        turn.grounding = grounding;
        self.chat_history.push(turn);
        self.streaming_turn = Some(self.chat_history.len() - 1);

        let rx = spawn_chat_stream(
            ai.client.clone(),
            model.to_string(),
            Some(system),
            history,
            prompt,
            llm::CATEGORY,
        );
        self.stream_rx = Some(rx);
    }

    /// Drain the in-flight stream (R-P7), called each tick.
    fn poll_stream(&mut self) {
        let Some(rx) = self.stream_rx.as_mut() else { return };
        let Some(idx) = self.streaming_turn else { return };
        let mut done = false;
        loop {
            match rx.try_recv() {
                Ok(StreamMsg::Token(t)) => {
                    if let Some(turn) = self.chat_history.get_mut(idx) {
                        turn.response.push_str(&t);
                    }
                }
                Ok(StreamMsg::Done(usage)) => {
                    if let Some(turn) = self.chat_history.get_mut(idx) {
                        turn.usage = usage;
                    }
                    done = true;
                    break;
                }
                Ok(StreamMsg::Error(e)) => {
                    if let Some(turn) = self.chat_history.get_mut(idx) {
                        turn.response.push_str(&format!("\n[error: {e}]"));
                    }
                    done = true;
                    break;
                }
                Err(mpsc::error::TryRecvError::Empty) => break,
                Err(mpsc::error::TryRecvError::Disconnected) => {
                    done = true;
                    break;
                }
            }
        }
        if done {
            self.finish_stream(idx);
        }
    }

    /// Finalise a completed stream: cost, persistence, history rebuild.
    fn finish_stream(&mut self, idx: usize) {
        self.stream_rx = None;
        self.streaming_turn = None;
        let (prompt, response, cost) = match self.chat_history.get_mut(idx) {
            Some(turn) => {
                turn.streaming = false;
                let (cost, exact) = llm::cost_for(
                    &self.cfg.cost,
                    &turn.model,
                    turn.usage,
                    &turn.prompt,
                    &turn.response,
                );
                turn.cost = cost;
                self.session_cost += cost;
                self.session_cost_exact &= exact;
                (turn.prompt.clone(), turn.response.clone(), cost)
            }
            None => return,
        };
        let now = chrono::Utc::now().to_rfc3339();
        let id = uuid::Uuid::now_v7().to_string();
        let _ = self.thread.push_turn(
            ResearchTurn::query(id, prompt, response, cost, now),
            &self.layout,
        );
        self.rebuild_prompt_history();
        self.maybe_warn_budget();
    }

    /// Inform (never block) when the session cost passes `session_budget_warn`.
    fn maybe_warn_budget(&mut self) {
        let warn = self.cfg.research.session_budget_warn;
        if !self.budget_warned && warn > 0.0 && self.session_cost > warn {
            self.budget_warned = true;
            self.status_message =
                Some(format!("session cost ~${:.3} passed the ${warn:.2} budget note", self.session_cost));
        }
    }

    /// R-P12 — `/goto facts/path/slug`: resolve the slug path against the Facts
    /// book, expand its ancestors, place the cursor, and focus the tree.
    fn goto_path(&mut self, path: &str) {
        let trimmed = path.trim().trim_start_matches('/');
        let id = self
            .hierarchy
            .find_by_path(trimmed)
            .or_else(|| {
                let stripped = trimmed.strip_prefix("facts/").unwrap_or(trimmed);
                self.hierarchy.find_by_path(stripped)
            })
            .map(|n| n.id);
        match id {
            Some(id) if self.facts_tree.reveal(&self.hierarchy, id) => {
                self.focus = Focus::FactsTree;
                self.status_message = Some(format!("→ {path}"));
            }
            _ => self.status_message = Some(format!("Path not found: {path}")),
        }
    }

    /// R-P13 — `/diff`: embed the last response and show the most similar Facts
    /// already in the corpus (so the author can spot a near-duplicate before
    /// inserting). Reuses the Facts-scoped retriever; dedups pinned nodes.
    fn run_diff(&mut self) {
        let diff_top_n = self.cfg.research.diff_top_n.max(1);
        let Some(last) = self.chat_history.last() else {
            self.status_message = Some("no research response to compare".to_string());
            return;
        };
        if last.streaming {
            self.status_message = Some("wait for the answer to finish".to_string());
            return;
        }
        let response = last.response.clone();
        let Some(book_id) = self.facts_tree.root else {
            self.status_message = Some("no Facts book".to_string());
            return;
        };
        let passages = crate::book_rag::retrieval::retrieve(
            &self.store,
            &self.hierarchy,
            &self.cfg.book_rag,
            book_id,
            &response,
        )
        .unwrap_or_default();
        let hits: Vec<_> = passages
            .into_iter()
            .filter(|p| p.is_hit && !self.pinned_nodes.contains(&p.id))
            .take(diff_top_n)
            .collect();

        let mut out = String::new();
        if hits.is_empty() {
            out.push_str("No similar facts in your corpus yet.");
        } else {
            for p in &hits {
                let excerpt: String = p.body.chars().take(160).collect();
                out.push_str(&format!("{:.2}  {}\n      {}\n\n", p.score, p.breadcrumb, excerpt.trim()));
            }
            out.push_str("─────\nUse /fact to add a new entry, or /goto <path> to open an existing one.");
        }
        self.chat_history.push(ChatTurn::with_response(
            format!("[/diff — top {diff_top_n} similar facts]"),
            out,
        ));
        self.chat_scroll = 0;
    }

    /// R-P14 — `/verify`: probe the model's confidence in the specific claims of
    /// the last response. Extracts checkable claims, then asks for a HIGH /
    /// MEDIUM / LOW assessment of each.
    fn run_verify(&mut self) {
        let min_words = self.cfg.research.verify_min_sentence_words.max(1);
        if self.verify_rx.is_some() {
            self.status_message = Some("a verification is already running".to_string());
            return;
        }
        let Some(last) = self.chat_history.last() else {
            self.status_message = Some("no research response to verify".to_string());
            return;
        };
        if last.streaming {
            self.status_message = Some("wait for the answer to finish".to_string());
            return;
        }
        let response = last.response.clone();
        let claims = super::verify::extract_claims(&response, min_words);
        if claims.is_empty() {
            self.status_message = Some("no specific claims found to verify".to_string());
            return;
        }
        let ai = match crate::ai::AiClient::from_config(&self.cfg.llm) {
            Ok(a) => a,
            Err(e) => {
                self.status_message = Some(format!("no LLM provider: {e}"));
                return;
            }
        };
        let (model, _env) = match ai.resolve_provider(&self.cfg.llm, None) {
            Ok(m) => m,
            Err(e) => {
                self.status_message = Some(format!("provider error: {e}"));
                return;
            }
        };
        let rx = spawn_chat_stream(
            ai.client.clone(),
            model.to_string(),
            Some(super::verify::PROBE_SYSTEM.to_string()),
            Vec::new(),
            super::verify::probe_user(&claims),
            llm::CATEGORY,
        );
        self.verify_rx = Some((rx, String::new()));
        self.status_message = Some(format!("Verifying {} claim(s)…", claims.len()));
    }

    /// Drain the `/verify` probe; on completion, render the verdicts (LOW marked
    /// with ⚠).
    fn poll_verify(&mut self) {
        let Some((rx, buf)) = self.verify_rx.as_mut() else { return };
        let mut done = false;
        loop {
            match rx.try_recv() {
                Ok(StreamMsg::Token(t)) => buf.push_str(&t),
                Ok(StreamMsg::Done(_)) | Err(mpsc::error::TryRecvError::Disconnected) => {
                    done = true;
                    break;
                }
                Ok(StreamMsg::Error(e)) => {
                    self.status_message = Some(format!("verify error: {e}"));
                    self.verify_rx = None;
                    return;
                }
                Err(mpsc::error::TryRecvError::Empty) => break,
            }
        }
        if done {
            let (_, buf) = self.verify_rx.take().unwrap();
            let mut out = String::new();
            for line in buf.lines() {
                match super::verify::Confidence::parse(line) {
                    Some(super::verify::Confidence::Low) => out.push_str(&format!("⚠ {}\n", line.trim())),
                    Some(_) => out.push_str(&format!("{}\n", line.trim())),
                    None => {
                        if !line.trim().is_empty() {
                            out.push_str(&format!("{}\n", line.trim()));
                        }
                    }
                }
            }
            self.chat_history.push(ChatTurn::with_response("[/verify — claim confidence]".to_string(), out));
            self.chat_scroll = 0;
            self.status_message = None;
        }
    }

    /// The id of a system book by tag.
    fn system_book_id(&self, tag: &str) -> Option<Uuid> {
        self.hierarchy
            .children_of(None)
            .into_iter()
            .find(|n| {
                n.kind == crate::store::NodeKind::Book && n.system_tag.as_deref() == Some(tag)
            })
            .map(|n| n.id)
    }

    /// R-P10/R-P11 — start a `/fact` or `/note` extraction over the last
    /// research response. The result lands in the confirmation overlay.
    /// `/fact` / `/note` over the last research response.
    fn start_extraction(
        &mut self,
        book: TargetBook,
        prompt: Option<String>,
        path: Option<String>,
        command_name: &str,
    ) {
        let Some(last) = self.chat_history.last() else {
            self.status_message = Some("no research response yet — ask a question first".to_string());
            return;
        };
        if last.streaming {
            self.status_message = Some("wait for the answer to finish".to_string());
            return;
        }
        let research = last.response.clone();
        let query = last.prompt.clone();
        // R3-B — a paper `/fact` queues a SOURCES-1 citation (written on confirm).
        let cite = last
            .paper
            .as_ref()
            .filter(|_| self.cfg.research.scholarly.auto_cite)
            .map(|p| p.to_bibentry());
        // Provenance: `web` when the answer was grounded on live web results
        // (R2-C, fact-checked before commit); `document` for imported sources
        // (R2-B); else `model`, from the originating research query.
        let prov = if last.computed {
            // R4-D — carry the `world:<path>` citation when the calc read World facts.
            ProvMeta { origin: "computed".to_string(), query, detail: last.world_detail.clone(), ..Default::default() }
        } else if last.simulation {
            // R3-C — the project's own deterministic World simulation; gate skipped.
            ProvMeta { origin: "simulation".to_string(), query, detail: last.sources.join(", "), ..Default::default() }
        } else if let Some(qid) = last.wikidata.clone() {
            // R3-A — structured Wikidata triple, cited by Q-ID; gate skipped.
            ProvMeta { origin: "wikidata".to_string(), query, detail: qid, ..Default::default() }
        } else if let Some(id) = last.geonames.clone() {
            // RESRCH-6-lite — structured GeoNames place, cited by id; gate skipped.
            ProvMeta { origin: "geonames".to_string(), query, detail: id, ..Default::default() }
        } else if let Some(paper) = &last.paper {
            // R3-B — scholarly paper; gate skipped, auto-cites to Sources on insert.
            ProvMeta { origin: paper.source.to_string(), query, detail: paper.cite_detail(), ..Default::default() }
        } else if last.web_grounded {
            ProvMeta { origin: "web".to_string(), query, detail: last.sources.join(", "), ..Default::default() }
        } else if last.sources.is_empty() {
            ProvMeta { origin: "model".to_string(), query, detail: String::new(), ..Default::default() }
        } else if let Some((origin, detail, locus, section)) = super::rag::single_paper_locus(&last.grounding) {
            // READ-B (D3) — every passage came from one paper's text (fetched,
            // or READ-D the author's Zotero copy): cite the paper (so the
            // export resolves its Sources key) and the page.
            ProvMeta { origin: origin.to_string(), query, detail, locus, section }
        } else {
            ProvMeta { origin: "document".to_string(), query, detail: last.sources.join(", "), ..Default::default() }
        };
        self.pending_cite = cite;
        self.start_extraction_from(book, research, prompt, path, command_name, prov);
    }

    /// The shared extraction launcher: distil `research` into one entry for
    /// `book`, carrying `prov` through to the insert (T-P2).
    fn start_extraction_from(
        &mut self,
        book: TargetBook,
        research: String,
        prompt: Option<String>,
        path: Option<String>,
        command_name: &str,
        prov: ProvMeta,
    ) {
        if self.extracting.is_some() || self.confirmation.is_some() {
            self.status_message = Some("finish the current extraction first".to_string());
            return;
        }
        if research.trim().is_empty() {
            self.status_message = Some("nothing to extract (empty source)".to_string());
            return;
        }

        // Resolve the target book + insertion node.
        let Some(book_id) = self.system_book_id(book.system_tag()) else {
            self.status_message = Some(format!("no {} book in this project", book.label()));
            return;
        };
        // 3.23 — an explicit `→ path` that does not resolve inside the target
        // book aborts here, before any LLM call (no silent root fallback).
        let target = match self.resolve_insertion_target(book, path.as_deref()) {
            Ok(t) => t,
            Err(e) => {
                self.status_message = Some(e);
                return;
            }
        };

        let ai = match crate::ai::AiClient::from_config(&self.cfg.llm) {
            Ok(a) => a,
            Err(e) => {
                self.status_message = Some(format!("no LLM provider: {e}"));
                return;
            }
        };
        let (model, _env) = match ai.resolve_provider(&self.cfg.llm, None) {
            Ok(m) => m,
            Err(e) => {
                self.status_message = Some(format!("provider error: {e}"));
                return;
            }
        };

        let instruction = prompt.unwrap_or_else(|| extract::default_instruction(book).to_string());
        // Key the extraction off the project language so it never drops to
        // English when the research / corpus is in another language.
        let (lang, _note) = crate::prose::resolve_prose_language(None, &self.cfg.language);
        let language = extract::language_name(&lang);
        let system = extract::system_prompt(book, language, &instruction, &research);
        let rx = spawn_chat_stream(
            ai.client.clone(),
            model.to_string(),
            Some(system),
            Vec::new(),
            "Produce the entry as specified.".to_string(),
            llm::CATEGORY,
        );
        // R2-E — a transient streaming turn so the extraction's tokens show live
        // (dim) instead of a silent status line; popped when the overlay opens.
        let command = format!("{command_name} \"{instruction}\"");
        let mut preview = ChatTurn::new(format!("{command}  (extracting {}…)", book.label()));
        preview.streaming = true;
        self.chat_history.push(preview);
        self.chat_scroll = 0;
        let preview_idx = Some(self.chat_history.len() - 1);
        self.extracting = Some(ExtractState {
            rx,
            buf: String::new(),
            book,
            book_id,
            target,
            command,
            prov,
            preview_idx,
        });
        self.status_message = Some(format!("Extracting {}…", book.label()));
    }

    /// R2-E — drop a transient streaming preview turn (pop it if it's still the
    /// last turn; otherwise just stop its streaming marker).
    fn drop_preview(&mut self, idx: Option<usize>) {
        let Some(i) = idx else { return };
        if i + 1 == self.chat_history.len() {
            self.chat_history.pop();
        } else if let Some(t) = self.chat_history.get_mut(i) {
            t.streaming = false;
        }
    }

    /// Resolve where an extraction inserts: an explicit `→ path`, else the Facts
    /// cursor (Facts only), else the book root (`Ok(None)`).
    ///
    /// 3.23 — an explicit path is a contract, not a hint: it must resolve (exact,
    /// then case-insensitively on the slug path, with or without the leading
    /// `facts/` / `notes/`) **and** lie inside the target book, else `Err` with
    /// the reason. Callers abort on `Err` before spawning anything — the old
    /// `None` silently fell back to the book root (`insert.rs`), and a path in
    /// another book inserted there.
    fn resolve_insertion_target(
        &self,
        book: TargetBook,
        path: Option<&str>,
    ) -> std::result::Result<Option<Uuid>, String> {
        let Some(p) = path else {
            return Ok(match book {
                TargetBook::Facts => self.facts_tree.selected(),
                TargetBook::Notes => None,
            });
        };
        let label = book.label();
        let Some(book_id) = self.system_book_id(book.system_tag()) else {
            return Err(format!("no {label} book in this project"));
        };
        let trimmed = p.trim().trim_start_matches('/');
        if trimmed.is_empty() {
            return Err(format!("no node at `{p}` in the {label} book"));
        }
        // Accept the path with or without the book prefix: as typed (from the
        // books root), and relative to the target book.
        let stripped = trimmed
            .strip_prefix("facts/")
            .or_else(|| trimmed.strip_prefix("notes/"))
            .unwrap_or(trimmed);
        let book_slug = self.hierarchy.get(book_id).map(|b| b.slug.clone()).unwrap_or_default();
        let relative = format!("{book_slug}/{stripped}");
        let candidates = [trimmed, relative.as_str()];
        let node = candidates
            .iter()
            .find_map(|c| self.hierarchy.find_by_path(c))
            .or_else(|| candidates.iter().find_map(|c| self.find_by_path_ci(c)));
        let Some(node) = node else {
            return Err(format!("no node at `{p}` in the {label} book"));
        };
        let inside = node.id == book_id || self.hierarchy.ancestors(node).iter().any(|a| a.id == book_id);
        if !inside {
            return Err(format!("`{p}` is outside the {label} book — insertion paths must stay inside it"));
        }
        Ok(Some(node.id))
    }

    /// 3.23 — `Hierarchy::find_by_path` with ASCII-case-insensitive slug
    /// matching (a typed `Facts/Harbor` finds `facts/harbor`).
    fn find_by_path_ci(&self, path: &str) -> Option<&crate::store::node::Node> {
        let segments: Vec<&str> = path.split('/').map(str::trim).filter(|s| !s.is_empty()).collect();
        if segments.is_empty() {
            return None;
        }
        let mut parent: Option<Uuid> = None;
        let mut current = None;
        for seg in segments {
            let next = self
                .hierarchy
                .children_of(parent)
                .into_iter()
                .find(|n| n.slug.eq_ignore_ascii_case(seg))?;
            parent = Some(next.id);
            current = Some(next);
        }
        current
    }

    /// Drain the extraction stream; on completion, open the confirmation overlay.
    fn poll_extraction(&mut self) {
        let Some(ex) = self.extracting.as_mut() else { return };
        let preview_idx = ex.preview_idx;
        let mut done = false;
        let mut new_tokens = String::new();
        loop {
            match ex.rx.try_recv() {
                Ok(StreamMsg::Token(t)) => {
                    new_tokens.push_str(&t);
                    ex.buf.push_str(&t);
                }
                Ok(StreamMsg::Done(_)) | Err(mpsc::error::TryRecvError::Disconnected) => {
                    done = true;
                    break;
                }
                Ok(StreamMsg::Error(e)) => {
                    self.drop_preview(preview_idx);
                    self.status_message = Some(format!("extraction error: {e}"));
                    self.extracting = None;
                    return;
                }
                Err(mpsc::error::TryRecvError::Empty) => break,
            }
        }
        // Mirror the just-arrived tokens into the live preview turn (dim).
        if !new_tokens.is_empty() {
            if let Some(i) = preview_idx {
                if let Some(turn) = self.chat_history.get_mut(i) {
                    turn.response.push_str(&new_tokens);
                }
            }
        }
        if done {
            self.drop_preview(preview_idx);
            let ex = self.extracting.take().unwrap();
            let parsed = extract::parse(&ex.buf);
            let mut title = TextArea::default();
            title.insert_str(&parsed.title);
            let mut body = TextArea::default();
            body.insert_str(&parsed.text);
            self.confirmation = Some(ConfirmationState {
                title,
                body,
                book: ex.book,
                book_id: ex.book_id,
                target: ex.target,
                field: ConfirmField::Title,
                command: ex.command,
                prov: ex.prov,
                dup_warning: None,
                dup_body: None,
                fc_checked: false,
                fc_verdict: None,
                fc_detail: None,
            });
            self.focus = Focus::ConfirmationOverlay;
            self.status_message = None;
        }
    }

    /// G1/G2 — keys for the confirmation overlay. Tab switches field; Ctrl+Enter
    /// (or Ctrl+S) confirms; Esc discards.
    /// BUG-1 — drop every in-flight pre-commit gate receiver (triangulation /
    /// web fact-check / refutation). Called when the confirmation overlay is
    /// discarded so an orphaned gate task can't finalise onto a later insertion.
    fn clear_insertion_gates(&mut self) {
        self.tri_gate = None;
        self.fc_confirm = None;
        self.refute_confirm = None;
    }

    fn confirmation_key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && matches!(key.code, KeyCode::Enter | KeyCode::Char('s')) {
            self.confirm_insertion();
            return;
        }
        match key.code {
            KeyCode::Esc => {
                self.confirmation = None;
                // BUG-1 — also drop any in-flight pre-commit gate receiver, so a
                // stale verdict can't resolve onto the *next* confirmation and
                // force-insert an unvetted fact with the wrong provenance.
                self.clear_insertion_gates();
                self.focus = Focus::QueryPrompt;
                self.status_message = Some("discarded".to_string());
            }
            KeyCode::Tab => {
                if let Some(c) = self.confirmation.as_mut() {
                    c.field = match c.field {
                        ConfirmField::Title => ConfirmField::Body,
                        ConfirmField::Body => ConfirmField::Title,
                    };
                }
            }
            // Arrow / Home / End cursor movement on the focused field
            // (`input_without_shortcuts` doesn't perform cursor moves).
            KeyCode::Left | KeyCode::Right | KeyCode::Home | KeyCode::End | KeyCode::Up | KeyCode::Down => {
                use tui_textarea::CursorMove;
                let mv = match key.code {
                    KeyCode::Left => CursorMove::Back,
                    KeyCode::Right => CursorMove::Forward,
                    KeyCode::Home => CursorMove::Head,
                    KeyCode::End => CursorMove::End,
                    KeyCode::Up => CursorMove::Up,
                    _ => CursorMove::Down,
                };
                if let Some(c) = self.confirmation.as_mut() {
                    match c.field {
                        ConfirmField::Title => c.title.move_cursor(mv),
                        ConfirmField::Body => c.body.move_cursor(mv),
                    }
                }
            }
            _ => {
                if let Some(c) = self.confirmation.as_mut() {
                    let input: tui_textarea::Input = key.into();
                    match c.field {
                        ConfirmField::Title => {
                            // Single-line title — swallow Enter.
                            if key.code != KeyCode::Enter {
                                c.title.input_without_shortcuts(input);
                            }
                        }
                        ConfirmField::Body => {
                            c.body.input_without_shortcuts(input);
                        }
                    }
                }
            }
        }
    }

    /// Commit the confirmed entry into its book, then reload + persist the turn.
    fn confirm_insertion(&mut self) {
        // Peek the fields first: refuse an empty body (the extraction may have
        // produced no `fact`), keeping the editable overlay open rather than
        // inserting a paragraph that is just the seeded `= title` heading.
        let (title, body) = match &self.confirmation {
            Some(c) => (c.title.lines().join(" "), c.body.lines().join("\n")),
            None => return,
        };
        if body.trim().is_empty() {
            self.status_message =
                Some("fact body is empty — type it, or Esc to cancel".to_string());
            return;
        }
        // T-P4 — near-duplicate guard (Facts only): warn once, insert on a
        // second confirm. Skip if a warning is already showing (the second press).
        let already_warned = self.confirmation.as_ref().is_some_and(|c| c.dup_warning.is_some());
        let is_facts = self.confirmation.as_ref().is_some_and(|c| c.book == TargetBook::Facts);
        if is_facts && !already_warned {
            if let Some((dup, dup_body)) = self.find_near_duplicate(&body) {
                // R5-F — a near-duplicate that flips polarity ("X is Y" vs "X is
                // not Y") or changes a numeric value is a contradiction, not a
                // dup. Deterministic; the warn-once → second-confirm UX is shared.
                let contradicts = looks_contradictory(&body, &dup_body);
                if let Some(c) = self.confirmation.as_mut() {
                    c.dup_warning = Some(if contradicts {
                        format!("⚠ contradicts {dup} · Ctrl+S again to insert anyway")
                    } else {
                        format!("similar to {dup} · Ctrl+S again to insert anyway")
                    });
                    c.dup_body = Some(dup_body);
                }
                self.status_message = Some(if contradicts {
                    format!("possible contradiction with {dup}")
                } else {
                    format!("near-duplicate of {dup}")
                });
                return;
            }
        }
        // The pre-commit gate. A `model` / `web` / `document` fact needs checking;
        // `computed` / `wikidata` / `openalex` / `arxiv` are already authoritative
        // (structured / deterministic) and skip it. When `triangulate_gate` is on
        // and a structured source is available, cross-source triangulation (R3-E)
        // is the gate; otherwise the single-source web check (WC-P3). Both run
        // async (spawn + poll-drain) and require a second confirm on a weak verdict.
        let origin = self.confirmation.as_ref().map(|c| c.prov.origin.clone()).unwrap_or_default();
        let needs_gate = matches!(origin.as_str(), "model" | "web" | "document" | "fulltext" | "library");
        let fc_done = self.confirmation.as_ref().is_some_and(|c| c.fc_checked);
        if needs_gate && !fc_done {
            let structured_available = super::wikidata::available(&self.cfg.research.wikidata)
                || super::scholarly::available(&self.cfg.research.scholarly);
            if self.cfg.research.triangulate_gate && structured_available {
                if self.tri_gate.is_none() {
                    self.start_triangulate_gate(&title, &body);
                }
                return; // wait for the triangulation verdict (poll_tri_gate finalises)
            }
            if origin == "web" {
                if self.fc_confirm.is_none() {
                    self.start_fact_check(&body);
                }
                return; // wait for the verdict (poll_fc_confirm finalises)
            }
            // R6-A — otherwise (a plain `model`/`document` fact, no structured gate),
            // an optional adversarial refutation pass tries to disprove it first.
            if self.cfg.research.refute_gate {
                if self.refute_confirm.is_none() {
                    self.start_refute(&body);
                }
                return; // wait for the refutation verdict (poll_refute finalises)
            }
        }
        let c = self.confirmation.take().unwrap();
        match super::insert::insert_paragraph(
            &self.store,
            &self.cfg,
            &self.hierarchy,
            c.book_id,
            c.target,
            &title,
            &body,
        ) {
            Ok(new_id) => {
                self.reload_hierarchy();
                if c.book == TargetBook::Facts {
                    let _ = self.facts_tree.reveal(&self.hierarchy, new_id);
                }
                let path = self
                    .hierarchy
                    .get(new_id)
                    .map(|n| self.hierarchy.slug_path(n))
                    .unwrap_or_default();
                let kind = match c.book {
                    TargetBook::Facts => TurnKind::FactInsertion,
                    TargetBook::Notes => TurnKind::NoteInsertion,
                };
                let now = chrono::Utc::now().to_rfc3339();
                let id = Uuid::now_v7().to_string();
                let _ = self.thread.push_turn(
                    ResearchTurn::insertion(
                        id,
                        kind,
                        c.command,
                        title.trim().to_string(),
                        body,
                        path.clone(),
                        c.book.label().to_string(),
                        now,
                    ),
                    &self.layout,
                );
                // T-P2 — record provenance for Facts inserts.
                let mut prov_note = String::new();
                if c.book == TargetBook::Facts {
                    let now2 = chrono::Utc::now().to_rfc3339();
                    if let Err(e) = super::provenance::Provenance::record(
                        &self.layout,
                        &new_id.to_string(),
                        super::provenance::SourceRecord::new(
                            &c.prov.origin,
                            &c.prov.detail,
                            &c.prov.query,
                            &self.thread.name,
                            now2,
                        )
                        .with_locus(&c.prov.locus, &c.prov.section),
                    ) {
                        prov_note = format!("  · provenance not recorded: {e}");
                    }
                }
                self.rebuild_prompt_history();
                // R3-B — auto-create the SOURCES-1 citation for a scholarly `/fact`.
                let mut cite_note = String::new();
                if matches!(c.prov.origin.as_str(), "openalex" | "arxiv") {
                    if let Some(entry) = self.pending_cite.take() {
                        match self.add_bibentry(&entry) {
                            Ok(true) => {
                                self.reload_hierarchy();
                                cite_note = format!("  · cited `{}` → Sources", entry.key);
                            }
                            Ok(false) => cite_note = "  · citation already in Sources".to_string(),
                            Err(e) => cite_note = format!("  · citation failed: {e}"),
                        }
                    }
                }
                self.status_message = Some(format!(
                    "✓ Inserted: '{}' → {path}{cite_note}{prov_note}",
                    title.trim()
                ));
            }
            Err(e) => self.status_message = Some(format!("insert failed: {e}")),
        }
        self.focus = Focus::QueryPrompt;
    }

    /// T-P4 — the slug-path of the nearest existing Facts paragraph whose body is
    /// a near-duplicate of `body` (score ≥ the configured threshold), if any.
    /// The nearest near-duplicate fact (its breadcrumb + body), if any is at or
    /// above the dedup threshold. UX-P4 shows the body beside the pending fact.
    fn find_near_duplicate(&self, body: &str) -> Option<(String, String)> {
        let book_id = self.facts_tree.root?;
        let threshold = self.cfg.research.dedup_warn_score;
        let passages = crate::book_rag::retrieval::retrieve(
            &self.store,
            &self.hierarchy,
            &self.cfg.book_rag,
            book_id,
            body,
        )
        .ok()?;
        passages
            .into_iter()
            .find(|p| p.is_hit && p.score >= threshold)
            .map(|p| (p.breadcrumb, p.body))
    }

    /// WC-P3 — spawn the single-fact truth check for the pending web fact.
    fn start_fact_check(&mut self, body: &str) {
        let ai = match crate::ai::AiClient::from_config(&self.cfg.llm) {
            Ok(a) => a,
            Err(_) => {
                // No provider — skip the gate (mark checked so the next confirm inserts).
                if let Some(c) = self.confirmation.as_mut() {
                    c.fc_checked = true;
                    c.fc_verdict = Some("unchecked (no LLM provider)".to_string());
                }
                self.status_message = Some("fact-check skipped — Ctrl+S to insert".to_string());
                return;
            }
        };
        let (model, _env) = match ai.resolve_provider(&self.cfg.llm, None) {
            Ok(m) => m,
            Err(e) => {
                // 3.23 — same visible outcome as the no-provider arm: the
                // overlay shows why the gate was skipped before the next Ctrl+S
                // inserts.
                if let Some(c) = self.confirmation.as_mut() {
                    c.fc_checked = true;
                    c.fc_verdict = Some(format!("unchecked (provider error: {e})"));
                }
                self.status_message = Some("fact-check skipped — Ctrl+S to insert".to_string());
                return;
            }
        };
        let (lang, _note) = crate::prose::resolve_prose_language(None, &self.cfg.language);
        let language = super::extract::language_name(&lang);
        let system = super::factcheck::truth_system(language);
        let user = format!("Statements:\n1. {}\n", body.trim());
        let rx = spawn_chat_stream(ai.client.clone(), model.to_string(), Some(system), Vec::new(), user, llm::CATEGORY);
        self.fc_confirm = Some((rx, String::new()));
        self.status_message = Some("fact-checking before commit…".to_string());
    }

    /// Drain the pre-commit fact-check; ACCURATE auto-inserts, otherwise show the
    /// verdict and wait for a second confirm.
    fn poll_fc_confirm(&mut self) {
        let Some((rx, buf)) = self.fc_confirm.as_mut() else { return };
        let mut done = false;
        loop {
            match rx.try_recv() {
                Ok(StreamMsg::Token(t)) => buf.push_str(&t),
                Ok(StreamMsg::Done(_)) | Err(mpsc::error::TryRecvError::Disconnected) => {
                    done = true;
                    break;
                }
                Ok(StreamMsg::Error(_)) => {
                    done = true;
                    break;
                }
                Err(mpsc::error::TryRecvError::Empty) => break,
            }
        }
        if !done {
            return;
        }
        let (_, buf) = self.fc_confirm.take().unwrap();
        // First non-empty verdict line, stripped of the leading "1.".
        let verdict = buf
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .map(|l| l.trim_start_matches(|c: char| c.is_ascii_digit() || c == '.' || c == ' ').to_string())
            .unwrap_or_else(|| "no verdict".to_string());
        let accurate = verdict.to_ascii_uppercase().starts_with("ACCURATE");
        let detail = buf.trim().to_string();
        if let Some(c) = self.confirmation.as_mut() {
            c.fc_checked = true;
            c.fc_verdict = Some(verdict.clone());
            c.fc_detail = Some(detail);
            // Fold the verdict into the provenance detail.
            if c.prov.detail.is_empty() {
                c.prov.detail = format!("fact-check: {verdict}");
            } else {
                c.prov.detail = format!("{} · fact-check: {verdict}", c.prov.detail);
            }
        }
        if accurate {
            self.confirm_insertion(); // gate now skipped → inserts
        } else {
            self.status_message =
                Some(format!("fact-check: {verdict} — Ctrl+S again to insert anyway"));
        }
    }

    /// R6-A — spawn the adversarial refutation pass for the pending fact: one LLM
    /// call prompted to actively *refute* the claim (a skeptic, unlike
    /// `/triangulate`'s corroboration). Advisory — a `REFUTED` verdict just asks
    /// the author to confirm again.
    fn start_refute(&mut self, body: &str) {
        let ai = match crate::ai::AiClient::from_config(&self.cfg.llm) {
            Ok(a) => a,
            Err(_) => {
                if let Some(c) = self.confirmation.as_mut() {
                    c.fc_checked = true;
                    c.fc_verdict = Some("unchecked (no LLM provider)".to_string());
                }
                self.status_message = Some("refutation skipped — Ctrl+S to insert".to_string());
                return;
            }
        };
        let (model, _env) = match ai.resolve_provider(&self.cfg.llm, None) {
            Ok(m) => m,
            Err(e) => {
                // 3.23 — mirror the no-provider arm: a visible verdict + status.
                if let Some(c) = self.confirmation.as_mut() {
                    c.fc_checked = true;
                    c.fc_verdict = Some(format!("unchecked (provider error: {e})"));
                }
                self.status_message = Some("refutation skipped — Ctrl+S to insert".to_string());
                return;
            }
        };
        let (lang, _note) = crate::prose::resolve_prose_language(None, &self.cfg.language);
        let language = super::extract::language_name(&lang);
        let system = format!(
            "You are a rigorous skeptic reviewing ONE statement a writer wants to add to their factual \
             reference database. Actively try to REFUTE it — look for factual errors, anachronisms, \
             internal contradictions, or claims that conflict with well-established knowledge. Answer \
             with a single leading verdict word: SOUND (you could not refute it) or REFUTED (it is \
             likely false or misleading), then ' — ' and a one-sentence reason. Do not fabricate. \
             Write in {language}."
        );
        let user = format!("Statement:\n{}\n", body.trim());
        let rx = spawn_chat_stream(ai.client.clone(), model.to_string(), Some(system), Vec::new(), user, llm::CATEGORY);
        self.refute_confirm = Some((rx, String::new()));
        self.status_message = Some("refuting before commit…".to_string());
    }

    /// Drain the refutation pass; SOUND auto-inserts, REFUTED shows the reason and
    /// waits for a second confirm (advisory — the author always overrides).
    fn poll_refute(&mut self) {
        let Some((rx, buf)) = self.refute_confirm.as_mut() else { return };
        let mut done = false;
        loop {
            match rx.try_recv() {
                Ok(StreamMsg::Token(t)) => buf.push_str(&t),
                Ok(StreamMsg::Done(_)) | Err(mpsc::error::TryRecvError::Disconnected) => {
                    done = true;
                    break;
                }
                Ok(StreamMsg::Error(_)) => {
                    done = true;
                    break;
                }
                Err(mpsc::error::TryRecvError::Empty) => break,
            }
        }
        if !done {
            return;
        }
        let (_, buf) = self.refute_confirm.take().unwrap();
        let verdict = buf
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .map(|l| l.trim_start_matches(|c: char| c.is_ascii_digit() || c == '.' || c == ' ').to_string())
            .unwrap_or_else(|| "no verdict".to_string());
        let sound = verdict.to_ascii_uppercase().starts_with("SOUND");
        let detail = buf.trim().to_string();
        if let Some(c) = self.confirmation.as_mut() {
            c.fc_checked = true;
            c.fc_verdict = Some(verdict.clone());
            c.fc_detail = Some(detail);
            if c.prov.detail.is_empty() {
                c.prov.detail = format!("refutation: {verdict}");
            } else {
                c.prov.detail = format!("{} · refutation: {verdict}", c.prov.detail);
            }
        }
        if sound {
            self.confirm_insertion(); // survived refutation → inserts
        } else {
            self.status_message =
                Some(format!("refutation: {verdict} — Ctrl+S again to insert anyway"));
        }
    }

    /// R3-E — start the triangulation gate for a pending `/fact`: gather evidence
    /// from the structured sources (phase 1); `poll_tri_gate` runs the judge.
    fn start_triangulate_gate(&mut self, title: &str, body: &str) {
        let claim = if title.trim().is_empty() {
            body.trim().to_string()
        } else {
            format!("{}. {}", title.trim(), body.trim())
        };
        let wd_cfg = self.cfg.research.wikidata.clone();
        let sc_cfg = self.cfg.research.scholarly.clone();
        let wd_on = super::wikidata::available(&wd_cfg);
        let sc_on = super::scholarly::available(&sc_cfg);
        let (lang, _note) = crate::prose::resolve_prose_language(None, &self.cfg.language);
        let code = match lang.as_code() {
            "other" => "en".to_string(),
            c => c.to_string(),
        };
        let q = claim.clone();
        let (tx, rx) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            let mut evidence: Vec<(String, String)> = Vec::new();
            if wd_on {
                if let Ok(e) = super::wikidata::fetch(wd_cfg, q.clone(), code).await {
                    evidence.push(("Wikidata".to_string(), super::wikidata::render(&e)));
                }
            }
            if sc_on {
                if let Ok(p) = super::scholarly::openalex(sc_cfg.clone(), q.clone()).await {
                    evidence.push(("OpenAlex".to_string(), super::scholarly::render(&p)));
                }
                if let Ok(p) = super::scholarly::arxiv(q.clone()).await {
                    evidence.push(("arXiv".to_string(), super::scholarly::render(&p)));
                }
            }
            let _ = tx.send(evidence);
        });
        self.tri_gate = Some(TriGate { phase: TriGatePhase::Gather(rx), claim });
        self.status_message = Some("triangulating before commit…".to_string());
    }

    /// R3-E — drive the triangulation gate: gather → judge → verdict. A verdict
    /// with support and no contradiction auto-inserts; otherwise it asks for a
    /// second confirm (like the web / dedup gates).
    fn poll_tri_gate(&mut self) {
        let Some(gate) = self.tri_gate.as_mut() else { return };
        match &mut gate.phase {
            TriGatePhase::Gather(rx) => {
                let evidence = match rx.try_recv() {
                    Ok(e) => e,
                    Err(mpsc::error::TryRecvError::Empty) => return,
                    // BUG-11 — a died gather task must finalise like every other
                    // gate terminus (set fc_checked + a verdict), not silently
                    // drop the gate leaving the user with no way past it.
                    Err(mpsc::error::TryRecvError::Disconnected) => {
                        self.tri_gate = None;
                        if let Some(c) = self.confirmation.as_mut() {
                            c.fc_checked = true;
                            c.fc_verdict = Some("triangulation: gathering failed".to_string());
                        }
                        self.status_message =
                            Some("triangulation: gathering failed — Ctrl+S again to insert".to_string());
                        return;
                    }
                };
                if evidence.is_empty() {
                    // Nothing to corroborate against — pass through, but say so.
                    self.tri_gate = None;
                    if let Some(c) = self.confirmation.as_mut() {
                        c.fc_checked = true;
                        c.fc_verdict = Some("triangulation: no corroborating sources".to_string());
                    }
                    self.status_message =
                        Some("triangulation: no sources found — Ctrl+S again to insert".to_string());
                    return;
                }
                let claim = gate.claim.clone();
                self.start_tri_gate_judge(&claim, &evidence);
            }
            TriGatePhase::Judge { rx, buf } => {
                let mut done = false;
                loop {
                    match rx.try_recv() {
                        Ok(StreamMsg::Token(t)) => buf.push_str(&t),
                        Ok(StreamMsg::Done(_)) | Err(mpsc::error::TryRecvError::Disconnected) => {
                            done = true;
                            break;
                        }
                        Ok(StreamMsg::Error(_)) => {
                            done = true;
                            break;
                        }
                        Err(mpsc::error::TryRecvError::Empty) => break,
                    }
                }
                if !done {
                    return;
                }
                let TriGate { phase, .. } = self.tri_gate.take().unwrap();
                let TriGatePhase::Judge { buf, .. } = phase else { return };
                let (verdict, pass) = summarize_triangulation(&buf);
                let detail = buf.trim().to_string();
                if let Some(c) = self.confirmation.as_mut() {
                    c.fc_checked = true;
                    c.fc_verdict = Some(verdict.clone());
                    c.fc_detail = Some(detail);
                    c.prov.detail = if c.prov.detail.is_empty() {
                        format!("triangulation: {verdict}")
                    } else {
                        format!("{} · triangulation: {verdict}", c.prov.detail)
                    };
                }
                if pass {
                    self.confirm_insertion(); // gate satisfied → inserts
                } else {
                    self.status_message =
                        Some(format!("triangulation: {verdict} — Ctrl+S again to insert anyway"));
                }
            }
        }
    }

    /// Spawn the triangulation-gate judge LLM call over the gathered evidence.
    fn start_tri_gate_judge(&mut self, claim: &str, evidence: &[(String, String)]) {
        let ai = match crate::ai::AiClient::from_config(&self.cfg.llm) {
            Ok(a) => a,
            Err(_) => {
                self.tri_gate = None;
                if let Some(c) = self.confirmation.as_mut() {
                    c.fc_checked = true;
                    c.fc_verdict = Some("triangulation skipped (no LLM provider)".to_string());
                }
                self.status_message = Some("triangulation skipped — Ctrl+S to insert".to_string());
                return;
            }
        };
        let (model, _env) = match ai.resolve_provider(&self.cfg.llm, None) {
            Ok(m) => m,
            Err(_) => {
                self.tri_gate = None;
                if let Some(c) = self.confirmation.as_mut() {
                    c.fc_checked = true;
                }
                return;
            }
        };
        let (lang, _note) = crate::prose::resolve_prose_language(None, &self.cfg.language);
        let language = super::extract::language_name(&lang);
        let mut ev = String::new();
        for (label, text) in evidence {
            let body: String = text.chars().take(1200).collect();
            ev.push_str(&format!("[{label}]\n{}\n\n", body.trim()));
        }
        let system = format!(
            "You are triangulating a claim against INDEPENDENT sources before it enters a knowledge base. \
             Judge ONLY from the sources below — do not use outside knowledge. For EACH source, output one \
             line:\n<source>: SUPPORTS | CONTRADICTS | SILENT — <short reason>\n\
             Then a final line: `Agreement: <n>/<m> support`. Write in {language}."
        );
        let user = format!("Claim:\n{claim}\n\nSources:\n{ev}");
        let rx = spawn_chat_stream(
            ai.client.clone(),
            model.to_string(),
            Some(system),
            Vec::new(),
            user,
            llm::CATEGORY,
        );
        self.tri_gate = Some(TriGate {
            phase: TriGatePhase::Judge { rx, buf: String::new() },
            claim: claim.to_string(),
        });
        self.status_message =
            Some(format!("judging {} source(s) before commit…", evidence.len()));
    }

    fn rebuild_prompt_history(&mut self) {
        self.prompt_history = build_prompt_history(&self.thread);
        // Also include this session's live chat prompts (newest first).
        for turn in self.chat_history.iter().rev() {
            if !self.prompt_history.iter().any(|p| p == &turn.prompt) {
                self.prompt_history.insert(0, turn.prompt.clone());
            }
        }
    }

    fn history_back(&mut self) {
        if self.prompt_history.is_empty() {
            return;
        }
        let next = match self.prompt_history_idx {
            None => {
                self.draft_backup = self.query_text();
                0
            }
            Some(i) => (i + 1).min(self.prompt_history.len() - 1),
        };
        self.prompt_history_idx = Some(next);
        let text = self.prompt_history[next].clone();
        self.set_query_text(&text);
    }

    fn history_forward(&mut self) {
        match history_step_forward(self.prompt_history_idx, self.prompt_history.len()) {
            HistoryStep::Keep => {}
            HistoryStep::RestoreDraft => {
                self.prompt_history_idx = None;
                let draft = self.draft_backup.clone();
                self.set_query_text(&draft);
            }
            HistoryStep::Load(idx) => {
                self.prompt_history_idx = Some(idx);
                let text = self.prompt_history[idx].clone();
                self.set_query_text(&text);
            }
            HistoryStep::Reset => self.prompt_history_idx = None,
        }
    }

    /// Facts-tree navigation + pin + manual-entry trigger (G4 / G7). Returns
    /// whether the key was consumed.
    fn facts_tree_key(&mut self, key: KeyEvent) -> bool {
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => self.facts_tree.move_up(),
            KeyCode::Down | KeyCode::Char('j') => self.facts_tree.move_down(),
            KeyCode::Char('g') => self.facts_tree.to_top(),
            KeyCode::Char('G') => self.facts_tree.to_bottom(),
            KeyCode::Right | KeyCode::Char('l') => self.facts_tree.step_in(&self.hierarchy),
            // Enter — quick-view a fact (leaf) or fold/expand a branch (UX-P5).
            KeyCode::Enter => self.peek_selected(),
            KeyCode::Left | KeyCode::Char('h') => self.facts_tree.step_out(&self.hierarchy),
            // UX-P5 — copy the selected fact's body to the system clipboard.
            KeyCode::Char('Y') => self.yank_selected_body(),
            KeyCode::Char('n') => {
                self.manual = Some(ManualEntry {
                    stage: ManualStage::Title,
                    title: String::new(),
                    body: String::new(),
                });
            }
            // Ctrl+P pins / unpins the cursor node (G4).
            KeyCode::Char('p') if key.modifiers.contains(KeyModifiers::CONTROL) => self.toggle_pin(),
            // Tree-edit operations (on par with the editor's Tree pane).
            KeyCode::Char('R') => self.tree_rename_start(),
            KeyCode::Char('c') => self.tree_add_start(TreeInputKind::NewChapter),
            KeyCode::Char('s') => self.tree_add_start(TreeInputKind::NewSubchapter),
            KeyCode::Char('-') => self.tree_delete_start(false),
            KeyCode::Char('D') => self.tree_delete_start(true),
            KeyCode::Char('K') => self.tree_move(true),
            KeyCode::Char('J') => self.tree_move(false),
            // Copy/move across parents (Outline parity): y yank-copy, x cut-move, p paste.
            KeyCode::Char('y') => self.tree_yank(ClipMode::Copy),
            KeyCode::Char('x') => self.tree_yank(ClipMode::Move),
            KeyCode::Char('p') => self.tree_paste(),
            // RESRCH-UNDISPUTED — toggle the `fact:undisputed` authorial tag.
            KeyCode::Char('u') => self.toggle_undisputed(),
            // UX-P5 — resize the split (`>` widens the tree, `<` narrows it).
            KeyCode::Char('>') => self.resize_split(true),
            KeyCode::Char('<') => self.resize_split(false),
            _ => return false,
        }
        true
    }

    /// G4 — pin / unpin the cursor node (max `max_pinned`, persisted on the thread).
    fn toggle_pin(&mut self) {
        let Some(id) = self.facts_tree.selected() else { return };
        if let Some(pos) = self.pinned_nodes.iter().position(|p| *p == id) {
            self.pinned_nodes.remove(pos);
            self.status_message = Some("unpinned".to_string());
        } else if self.pinned_nodes.len() >= self.max_pinned() {
            self.status_message =
                Some(format!("Max {} nodes pinned — unpin one first", self.max_pinned()));
            return;
        } else {
            self.pinned_nodes.push(id);
            self.status_message = Some(format!("pinned ({}/{})", self.pinned_nodes.len(), self.max_pinned()));
        }
        self.persist_pins();
    }

    /// RESRCH-UNDISPUTED — toggle the `fact:undisputed` tag on the selected fact.
    /// An undisputed fact is the author's creative invention: glyphed `※` in the
    /// tree, excluded from `/factcheck`, and checked instead by `/undisputed`.
    fn toggle_undisputed(&mut self) {
        let Some(id) = self.facts_tree.selected() else { return };
        let Some(node) = self.hierarchy.get(id) else { return };
        if node.kind != crate::store::NodeKind::Paragraph {
            self.status_message = Some("select a fact (a paragraph) to mark undisputed".to_string());
            return;
        }
        let mut updated = node.clone();
        let now_marked = match updated.tags.iter().position(|t| t == super::UNDISPUTED_TAG) {
            Some(pos) => {
                updated.tags.remove(pos);
                false
            }
            None => {
                updated.tags.push(super::UNDISPUTED_TAG.to_string());
                true
            }
        };
        if let Err(e) = self.store.raw().update_metadata(id, updated.to_json()) {
            self.status_message = Some(format!("undisputed: tag write failed: {e}"));
            return;
        }
        self.reload_hierarchy();
        self.status_message = Some(if now_marked {
            "※ marked undisputed — excluded from /factcheck; check with /undisputed".to_string()
        } else {
            "unmarked — this fact is fact-checked normally again".to_string()
        });
    }

    /// R6-P5 — open the `/review` triage queue over untrusted, agentic-emitted
    /// facts: those whose provenance thread is `agentic` and not yet reviewed
    /// (undisputed ones are already excluded by `gather_facts`). Facts appearing in
    /// a recorded `/contradict` clash are flagged so the author sees the
    /// disagreement before deciding.
    fn start_review(&mut self) {
        let Some(book_id) = self.facts_tree.root else {
            self.status_message = Some("no Facts book to review".to_string());
            return;
        };
        self.fact_provenance = super::provenance::Provenance::load(&self.layout);
        let clash_texts = super::scholar_report::ScholarReport::load(&self.layout).contradiction_texts();
        let facts = super::factcheck::gather_facts(&self.store, &self.hierarchy, book_id);
        let mut items = Vec::new();
        for f in facts {
            let rec = self.fact_provenance.for_node(&f.id.to_string());
            // 3.25 READ-C — `/claims` facts are untrusted too (D4).
            let is_agentic = rec.is_some_and(|r| r.thread == "agentic" || r.thread == super::claims::THREAD);
            if !is_agentic {
                continue;
            }
            match self.hierarchy.get(f.id) {
                Some(node) if node.tags.iter().any(|t| t == super::REVIEWED_TAG) => continue,
                Some(_) => {}
                None => continue,
            }
            let source = rec.map(|r| r.summary()).unwrap_or_else(|| "model (unchecked)".to_string());
            let in_contradiction = clash_texts.contains(f.text.trim());
            items.push(ReviewItem { id: f.id, text: f.text, source, in_contradiction });
        }
        if items.is_empty() {
            self.status_message = Some("✓ nothing to review — no untrusted agentic or /claims facts".to_string());
            return;
        }
        let n = items.len();
        let flagged = items.iter().filter(|i| i.in_contradiction).count();
        self.review = Some(ReviewState { items, cursor: 0, done: 0 });
        self.status_message = Some(format!(
            "review: {n} untrusted fact(s){} · a accept · d delete · u undisputed · Esc",
            if flagged > 0 {
                format!(", {flagged} in ≠ contradiction")
            } else {
                String::new()
            }
        ));
    }

    /// R6-P5 — key handling while the `/review` queue is open.
    pub(super) fn review_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.review = None;
                self.status_message = Some("review closed".to_string());
            }
            KeyCode::Down | KeyCode::Char('j') => self.review_move(1),
            KeyCode::Up | KeyCode::Char('k') => self.review_move(-1),
            KeyCode::Char('a') => self.review_apply(ReviewAction::Accept),
            KeyCode::Char('d') => self.review_apply(ReviewAction::Delete),
            KeyCode::Char('u') => self.review_apply(ReviewAction::Undisputed),
            _ => {}
        }
    }

    fn review_move(&mut self, delta: isize) {
        if let Some(r) = &mut self.review {
            let n = r.items.len() as isize;
            if n == 0 {
                return;
            }
            r.cursor = (r.cursor as isize + delta).rem_euclid(n) as usize;
        }
    }

    /// R6-P5 — apply one triage decision to the fact under the cursor, drop it from
    /// the queue, and advance. `Accept` tags it `fact:reviewed` (trusted, leaves the
    /// queue for good); `Undisputed` tags it `fact:undisputed`; `Delete` removes it.
    fn review_apply(&mut self, action: ReviewAction) {
        let Some((id, snippet)) = self
            .review
            .as_ref()
            .and_then(|r| r.items.get(r.cursor))
            .map(|it| (it.id, review_snippet(&it.text)))
        else {
            return;
        };
        let outcome = match action {
            ReviewAction::Accept => self.fact_add_tag(id, super::REVIEWED_TAG).map(|_| "✓ accepted"),
            ReviewAction::Undisputed => self.fact_add_tag(id, super::UNDISPUTED_TAG).map(|_| "※ undisputed"),
            ReviewAction::Delete => self.fact_delete_node(id).map(|_| "deleted"),
        };
        let verb = match outcome {
            Ok(v) => v,
            Err(e) => {
                self.status_message = Some(format!("review: action failed: {e}"));
                return;
            }
        };
        let Some(r) = &mut self.review else { return };
        if r.cursor < r.items.len() {
            r.items.remove(r.cursor);
        }
        r.done += 1;
        if r.cursor >= r.items.len() {
            r.cursor = r.items.len().saturating_sub(1);
        }
        if r.items.is_empty() {
            let done = r.done;
            self.review = None;
            self.status_message = Some(format!("✓ review complete — {done} fact(s) triaged"));
        } else {
            let left = r.items.len();
            self.status_message = Some(format!("{verb}: {snippet} · {left} left"));
        }
    }

    /// R6-P5 — append a tag to a fact node (idempotent) and reload the tree.
    fn fact_add_tag(&mut self, id: Uuid, tag: &str) -> Result<()> {
        let node = self.hierarchy.get(id).context("fact no longer exists")?;
        if node.tags.iter().any(|t| t == tag) {
            return Ok(());
        }
        let mut updated = node.clone();
        updated.tags.push(tag.to_string());
        self.store
            .raw()
            .update_metadata(id, updated.to_json())
            .map_err(|e| anyhow::anyhow!("tag write failed: {e}"))?;
        self.reload_hierarchy();
        Ok(())
    }

    /// R6-P5 — delete a single fact node (mirrors `tree_delete_commit`).
    fn fact_delete_node(&mut self, id: Uuid) -> Result<()> {
        use crate::store::NodeKind;
        let node = self.hierarchy.get(id).cloned().context("fact no longer exists")?;
        let ids = self.hierarchy.collect_subtree(id);
        let fs_rel = if node.kind == NodeKind::Paragraph {
            node.file.as_ref().map(std::path::PathBuf::from).unwrap_or_default()
        } else {
            self.hierarchy.fs_path(&node, &self.layout)
        };
        self.pinned_nodes.retain(|p| !ids.contains(p));
        self.persist_pins();
        self.store
            .delete_subtree(&fs_rel, &ids)
            .map_err(|e| anyhow::anyhow!("delete failed: {e}"))?;
        self.reload_hierarchy();
        Ok(())
    }

    /// Save the current pin set onto the thread.
    fn persist_pins(&mut self) {
        self.thread.pinned_nodes = self.pinned_nodes.iter().map(|u| u.to_string()).collect();
        let _ = self.thread.save(&self.layout);
    }

    /// UX-P5 — Enter on the cursor: quick-view a fact (a leaf paragraph) in a
    /// scrollable modal, or fold/expand a branch.
    fn peek_selected(&mut self) {
        let Some(id) = self.facts_tree.selected() else { return };
        let Some(node) = self.hierarchy.get(id) else { return };
        if node.kind != crate::store::NodeKind::Paragraph {
            // A branch folds / unfolds (as the docs say and the other companions
            // do); 3.21 — it used to step in, so Enter on an open chapter moved
            // onto its first fact and a second Enter opened that fact's view.
            self.facts_tree.toggle(&self.hierarchy);
            return;
        }
        let title = node.title.clone();
        let body = match self.store.get_content(id) {
            Ok(Some(b)) => String::from_utf8_lossy(&b).trim().to_string(),
            _ => String::new(),
        };
        self.peek = Some(PeekState { title, body, scroll: 0 });
    }

    /// UX-P5 — keys for the fact quick-view modal (scroll · Esc/Enter close).
    fn peek_key(&mut self, key: KeyEvent) {
        let Some(p) = self.peek.as_mut() else { return };
        match key.code {
            KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q') => self.peek = None,
            KeyCode::Down | KeyCode::Char('j') => p.scroll = p.scroll.saturating_add(1),
            KeyCode::Up | KeyCode::Char('k') => p.scroll = p.scroll.saturating_sub(1),
            KeyCode::Char('g') => p.scroll = 0,
            KeyCode::Char('G') => p.scroll = u16::MAX, // clamped in render
            KeyCode::Char('Y') => {
                let body = p.body.clone();
                self.copy_to_clipboard(&body);
            }
            _ => {}
        }
    }

    /// UX-P5 — copy the selected fact's body to the system clipboard.
    fn yank_selected_body(&mut self) {
        let Some(id) = self.facts_tree.selected() else { return };
        let body = match self.store.get_content(id) {
            Ok(Some(b)) => String::from_utf8_lossy(&b).trim().to_string(),
            _ => String::new(),
        };
        if body.is_empty() {
            self.status_message = Some("nothing to copy".to_string());
            return;
        }
        self.copy_to_clipboard(&body);
    }

    /// UX-P5 — copy the last chat response to the system clipboard.
    fn yank_last_response(&mut self) {
        match self.chat_history.last().map(|t| t.response.clone()).filter(|r| !r.trim().is_empty()) {
            Some(text) => self.copy_to_clipboard(&text),
            None => self.status_message = Some("no response to copy".to_string()),
        }
    }

    /// UX-P5 — nudge the tree/chat split ratio (`>` widens the tree, `<` narrows).
    fn resize_split(&mut self, wider_tree: bool) {
        self.split_ratio = if wider_tree {
            (self.split_ratio + 1).min(9)
        } else {
            self.split_ratio.saturating_sub(1).max(1)
        };
    }

    /// Reuse the editor's `arboard` clipboard (already a dependency); degrades to
    /// a status note when no clipboard is available (e.g. headless / pure SSH).
    fn copy_to_clipboard(&mut self, text: &str) {
        let ok = arboard::Clipboard::new().and_then(|mut cb| cb.set_text(text.to_string())).is_ok();
        self.status_message = Some(if ok {
            format!("copied {} char(s) to clipboard", text.chars().count())
        } else {
            "clipboard unavailable".to_string()
        });
    }

    /// G7 — keys for the inline manual fact-entry overlay (title → body).
    fn manual_entry_key(&mut self, key: KeyEvent) {
        let Some(m) = self.manual.as_mut() else { return };
        match m.stage {
            ManualStage::Title => match key.code {
                KeyCode::Esc => self.manual = None,
                KeyCode::Enter => {
                    if !m.title.trim().is_empty() {
                        m.stage = ManualStage::Body;
                    }
                }
                KeyCode::Backspace => {
                    m.title.pop();
                }
                KeyCode::Char(c) => m.title.push(c),
                _ => {}
            },
            ManualStage::Body => {
                // Ctrl+S saves; Esc discards; Enter inserts a newline.
                if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('s') {
                    self.save_manual_entry();
                    return;
                }
                match key.code {
                    KeyCode::Esc => self.manual = None,
                    KeyCode::Enter => m.body.push('\n'),
                    KeyCode::Backspace => {
                        m.body.pop();
                    }
                    KeyCode::Char(c) => m.body.push(c),
                    _ => {}
                }
            }
        }
    }

    /// Insert the manual entry as a Facts paragraph, then reload + rebuild.
    fn save_manual_entry(&mut self) {
        // 3.21 — refuse an empty body (the confirmation overlay already does),
        // keeping the entry open instead of inserting a heading-only fact.
        if self.manual.as_ref().is_some_and(|m| m.body.trim().is_empty()) {
            self.status_message = Some("fact body is empty — type it, or Esc to cancel".to_string());
            return;
        }
        let Some(m) = self.manual.take() else { return };
        let Some(book_id) = self.facts_tree.root else {
            self.status_message = Some("no Facts book to insert into".to_string());
            return;
        };
        let target = self.facts_tree.selected();
        match super::insert::insert_paragraph(
            &self.store,
            &self.cfg,
            &self.hierarchy,
            book_id,
            target,
            &m.title,
            &m.body,
        ) {
            Ok(new_id) => {
                self.reload_hierarchy();
                let _ = self.facts_tree.reveal(&self.hierarchy, new_id);
                // T-P2 — manual-entry provenance.
                let prov_note = super::provenance::Provenance::record(
                    &self.layout,
                    &new_id.to_string(),
                    super::provenance::SourceRecord::new(
                        "manual",
                        "",
                        "",
                        &self.thread.name,
                        chrono::Utc::now().to_rfc3339(),
                    ),
                )
                .err()
                .map(|e| format!(" · provenance not recorded: {e}"))
                .unwrap_or_default();
                self.status_message = Some(format!("✓ added fact: {}{prov_note}", m.title.trim()));
            }
            Err(e) => self.status_message = Some(format!("insert failed: {e}")),
        }
    }

    /// Reload the hierarchy after a store mutation and rebuild the Facts tree.
    pub(super) fn reload_hierarchy(&mut self) {
        // UX-P2 — refresh provenance so a newly-inserted fact shows its tier glyph.
        self.fact_provenance = super::provenance::Provenance::load(&self.layout);
        if let Ok(h) = Hierarchy::load(&self.store) {
            self.hierarchy = h;
            self.facts_tree.rebuild(&self.hierarchy);
        }
    }

    // ── tree-edit operations (#5 — on par with the editor's Tree pane) ──────────

    /// `R` — rename the cursor node (prefilled inline input).
    fn tree_rename_start(&mut self) {
        let Some(id) = self.facts_tree.selected() else { return };
        let title = self.hierarchy.get(id).map(|n| n.title.clone()).unwrap_or_default();
        self.tree_input = Some(TreeInput { kind: TreeInputKind::Rename, buf: title, target: id });
    }

    /// `c` / `s` — add a chapter (under the Facts book) or a subchapter (under the
    /// cursor's enclosing chapter). Opens a title input.
    fn tree_add_start(&mut self, kind: TreeInputKind) {
        let parent = match kind {
            TreeInputKind::NewChapter => self.facts_tree.root,
            TreeInputKind::NewSubchapter => self.enclosing_chapter(),
            TreeInputKind::Rename => return,
        };
        match parent {
            Some(p) => self.tree_input = Some(TreeInput { kind, buf: String::new(), target: p }),
            None => {
                self.status_message = Some("no chapter to nest under — add a chapter first".to_string())
            }
        }
    }

    /// The cursor's enclosing Chapter id (walking up), if any.
    fn enclosing_chapter(&self) -> Option<Uuid> {
        use crate::store::NodeKind;
        let mut cur = self.facts_tree.selected();
        while let Some(id) = cur {
            let node = self.hierarchy.get(id)?;
            if node.kind == NodeKind::Chapter {
                return Some(id);
            }
            cur = node.parent_id;
        }
        None
    }

    /// Keys for the tree-edit input overlay.
    fn tree_input_key(&mut self, key: KeyEvent) {
        let Some(ti) = self.tree_input.as_mut() else { return };
        match key.code {
            KeyCode::Esc => self.tree_input = None,
            KeyCode::Enter => {
                let name = ti.buf.trim().to_string();
                if name.is_empty() {
                    self.tree_input = None;
                    return;
                }
                let (kind, target) = (ti.kind, ti.target);
                self.tree_input = None;
                self.tree_input_commit(kind, target, &name);
            }
            KeyCode::Backspace => {
                ti.buf.pop();
            }
            KeyCode::Char(c) => ti.buf.push(c),
            _ => {}
        }
    }

    /// Apply a rename / add-branch operation, then reload + reveal.
    fn tree_input_commit(&mut self, kind: TreeInputKind, target: Uuid, name: &str) {
        use crate::store::{InsertPosition, NodeKind};
        let result: Result<Option<Uuid>, String> = match kind {
            TreeInputKind::Rename => self
                .store
                .rename_node(&self.hierarchy, target, name)
                .map(|_| Some(target))
                .map_err(|e| e.to_string()),
            TreeInputKind::NewChapter | TreeInputKind::NewSubchapter => {
                let nk = if kind == TreeInputKind::NewChapter {
                    NodeKind::Chapter
                } else {
                    NodeKind::Subchapter
                };
                let parent = self.hierarchy.get(target).cloned();
                match parent {
                    Some(p) => self
                        .store
                        .create_node(&self.cfg, &self.hierarchy, nk, name, Some(&p), None, InsertPosition::End)
                        .map(|n| Some(n.id))
                        .map_err(|e| e.to_string()),
                    None => Err("parent missing".to_string()),
                }
            }
        };
        match result {
            Ok(new_id) => {
                self.reload_hierarchy();
                if let Some(id) = new_id {
                    let _ = self.facts_tree.reveal(&self.hierarchy, id);
                }
                self.status_message = Some(format!("{} ✓", kind.label()));
            }
            Err(e) => self.status_message = Some(format!("{}: {e}", kind.label())),
        }
    }

    /// `-` (paragraph) / `D` (branch) — begin a delete (asks for confirmation).
    fn tree_delete_start(&mut self, branch: bool) {
        use crate::store::NodeKind;
        let Some(id) = self.facts_tree.selected() else { return };
        let Some(node) = self.hierarchy.get(id) else { return };
        // Never delete the Facts book itself.
        if Some(id) == self.facts_tree.root {
            self.status_message = Some("can't delete the Facts book".to_string());
            return;
        }
        let is_para = node.kind == NodeKind::Paragraph;
        if branch && is_para {
            self.status_message = Some("press - to delete a paragraph".to_string());
            return;
        }
        if !branch && !is_para {
            self.status_message = Some("press D to delete a branch".to_string());
            return;
        }
        self.pending_delete = Some(id);
        let title = node.title.clone();
        self.status_message = Some(format!("delete `{title}`? y / N"));
    }

    /// y/N for a pending delete.
    fn delete_confirm_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Char('y') | KeyCode::Char('Y') => self.tree_delete_commit(),
            _ => {
                self.pending_delete = None;
                self.status_message = Some("delete cancelled".to_string());
            }
        }
    }

    /// Perform the confirmed delete (the node + its subtree), then reload.
    fn tree_delete_commit(&mut self) {
        use crate::store::NodeKind;
        let Some(id) = self.pending_delete.take() else { return };
        let Some(node) = self.hierarchy.get(id).cloned() else { return };
        let ids = self.hierarchy.collect_subtree(id);
        let fs_rel = if node.kind == NodeKind::Paragraph {
            node.file.as_ref().map(std::path::PathBuf::from).unwrap_or_default()
        } else {
            self.hierarchy.fs_path(&node, &self.layout)
        };
        // Drop any pins inside the deleted subtree.
        self.pinned_nodes.retain(|p| !ids.contains(p));
        self.persist_pins();
        match self.store.delete_subtree(&fs_rel, &ids) {
            Ok(()) => {
                self.reload_hierarchy();
                self.status_message = Some(format!("deleted `{}`", node.title));
            }
            Err(e) => self.status_message = Some(format!("delete failed: {e}")),
        }
    }

    /// `y` / `x` — mark the cursor node for copy / move (paste with `p`).
    fn tree_yank(&mut self, mode: ClipMode) {
        let Some(id) = self.facts_tree.selected() else { return };
        if Some(id) == self.facts_tree.root {
            self.status_message = Some("can't copy/move the Facts book".to_string());
            return;
        }
        self.tree_clipboard = Some((id, mode));
        let title = self.hierarchy.get(id).map(|n| n.title.clone()).unwrap_or_default();
        self.status_message = Some(match mode {
            ClipMode::Copy => format!("yanked `{title}` — p to paste a copy"),
            ClipMode::Move => format!("cut `{title}` — p to paste (move)"),
        });
    }

    /// `p` — paste the clipboard node under the cursor (into a branch, or beside
    /// a paragraph). Copy duplicates a paragraph; move relocates a childless node.
    fn tree_paste(&mut self) {
        use crate::store::NodeKind;
        let Some((src, mode)) = self.tree_clipboard else {
            self.status_message = Some("nothing to paste (y yank / x cut first)".to_string());
            return;
        };
        let Some(cursor) = self.facts_tree.selected() else { return };
        // Target parent: the cursor if it can host content, else the cursor's parent.
        let parent = match self.hierarchy.get(cursor).map(|n| n.kind) {
            Some(NodeKind::Book | NodeKind::Chapter | NodeKind::Subchapter) => Some(cursor),
            _ => self.hierarchy.get(cursor).and_then(|n| n.parent_id),
        };
        let result: Result<Uuid, String> = match mode {
            ClipMode::Copy => self
                .store
                .copy_paragraph_to_parent(&self.cfg, &self.hierarchy, src, parent)
                .map_err(|e| e.to_string()),
            ClipMode::Move => self
                .store
                .move_node_to_parent(&self.cfg, &self.hierarchy, src, parent)
                .map(|_| src)
                .map_err(|e| e.to_string()),
        };
        match result {
            Ok(landed) => {
                if mode == ClipMode::Move {
                    self.tree_clipboard = None;
                }
                self.reload_hierarchy();
                let _ = self.facts_tree.reveal(&self.hierarchy, landed);
                self.status_message =
                    Some(if mode == ClipMode::Copy { "pasted a copy".into() } else { "moved".into() });
            }
            Err(e) => self.status_message = Some(format!("paste failed: {e}")),
        }
    }

    /// `K` / `J` — move the cursor node up / down among its siblings.
    fn tree_move(&mut self, up: bool) {
        use crate::store::NodeKind;
        let Some(id) = self.facts_tree.selected() else { return };
        let Some(node) = self.hierarchy.get(id) else { return };
        let parent = node.parent_id;
        // Content siblings in display order.
        let siblings: Vec<Uuid> = self
            .hierarchy
            .children_of(parent)
            .into_iter()
            .filter(|n| !matches!(n.kind, NodeKind::Image | NodeKind::Script))
            .map(|n| n.id)
            .collect();
        let Some(pos) = siblings.iter().position(|s| *s == id) else { return };
        let other = if up {
            if pos == 0 {
                return;
            }
            siblings[pos - 1]
        } else {
            if pos + 1 >= siblings.len() {
                return;
            }
            siblings[pos + 1]
        };
        match self.store.swap_siblings(&self.hierarchy, id, other) {
            Ok(()) => {
                self.reload_hierarchy();
                let _ = self.facts_tree.reveal(&self.hierarchy, id);
                self.status_message = Some(if up { "moved up".into() } else { "moved down".into() });
            }
            Err(e) => self.status_message = Some(format!("move failed: {e}")),
        }
    }
}

/// Recallable prompts from a thread's turns (newest first): query prompts and
/// the `/command` strings of insertions (RFC §18.3).
fn build_prompt_history(thread: &ResearchThread) -> Vec<String> {
    let mut out = Vec::new();
    for turn in thread.turns.iter().rev() {
        let entry = match turn.kind {
            TurnKind::Query => turn.prompt.clone(),
            TurnKind::FactInsertion | TurnKind::NoteInsertion => turn.command.clone(),
            TurnKind::Unknown => None,
        };
        if let Some(e) = entry {
            if !e.trim().is_empty() && !out.contains(&e) {
                out.push(e);
            }
        }
    }
    out
}

/// `inkhaven research --list-threads`. (R-P19 may extend the formatting.)
/// `inkhaven research --import <path>` — ingest a document non-interactively
/// (R2-B). Thread-agnostic (recorded under thread ""), available to every thread.
pub(crate) fn import_cli(layout: &ProjectLayout, cfg: &Config, store: &Store, path: &str) -> Result<()> {
    let p = std::path::Path::new(path);
    let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    if matches!(ext.as_str(), "bib" | "bibtex") {
        let (added, total) = import_bibtex(cfg, store, p)?;
        println!("imported {added}/{total} citation(s) from `{path}` → Sources");
        return Ok(());
    }
    if ext == "json" {
        let (added, total) = import_csl_json(cfg, store, p)?;
        println!("imported {added}/{total} CSL-JSON citation(s) from `{path}` → Sources");
        return Ok(());
    }
    if p.is_dir() {
        let (mut files, mut chunks, mut unchanged, mut failed) = (0usize, 0usize, 0usize, 0usize);
        // 3.26 (audit S11, P5) — symlinks are not followed, and a file unchanged
        // since its last import is not re-embedded.
        for fp in super::imports::importable_files(p) {
            match super::imports::import_file(layout, store, cfg.research.import_chunk_chars, &fp, "", true) {
                Ok(r) if r.unchanged => unchanged += 1,
                Ok(r) => {
                    files += 1;
                    chunks += r.chunks;
                }
                Err(e) => {
                    failed += 1;
                    eprintln!("  skipped {}: {e}", fp.display());
                }
            }
        }
        println!(
            "imported {files} file(s), {chunks} chunk(s) from `{}`{}",
            p.display(),
            if unchanged > 0 { format!(" ({unchanged} unchanged)") } else { String::new() }
        );
        // 3.26 (audit C6) — a failed file fails the folder, so a sync is not
        // stamped done and is retried next launch.
        if failed > 0 {
            anyhow::bail!("{failed} file(s) under `{}` could not be imported", p.display());
        }
        return Ok(());
    }
    let r = super::imports::import_file(layout, store, cfg.research.import_chunk_chars, p, "", false)?;
    println!("imported `{}` — {} chunk(s) as a research source", r.name, r.chunks);
    Ok(())
}

/// R3-D — parse a BibTeX file and add each entry to the Sources book (a Research
/// chapter, dedup by cite key). Returns `(added, total)`.
pub(crate) fn import_bibtex(cfg: &Config, store: &Store, p: &std::path::Path) -> Result<(usize, usize)> {
    let text = std::fs::read_to_string(p).map_err(|e| anyhow::anyhow!("read {}: {e}", p.display()))?;
    let entries = crate::sources::parse_bibtex(&text);
    let total = entries.len();
    let mut added = 0usize;
    let mut ix = super::zotero::SourcesIndex::load(store);
    for entry in &entries {
        if add_bibentry_in(store, cfg, entry, &mut ix).unwrap_or(false) {
            added += 1;
        }
    }
    Ok((added, total))
}

/// R3-D — parse a CSL-JSON file (an array of citation objects) into `BibEntry`s
/// and add each to the Sources book. Returns `(added, total)`.
pub(crate) fn import_csl_json(cfg: &Config, store: &Store, p: &std::path::Path) -> Result<(usize, usize)> {
    let text = std::fs::read_to_string(p).map_err(|e| anyhow::anyhow!("read {}: {e}", p.display()))?;
    let entries = parse_csl_json(&text)?;
    let total = entries.len();
    let mut added = 0usize;
    let mut ix = super::zotero::SourcesIndex::load(store);
    for entry in &entries {
        if add_bibentry_in(store, cfg, entry, &mut ix).unwrap_or(false) {
            added += 1;
        }
    }
    Ok((added, total))
}

/// Parse a CSL-JSON array (`[{ "type", "title", "author":[{family,given}], … }]`)
/// into `BibEntry`s.
pub(crate) fn parse_csl_json(text: &str) -> Result<Vec<crate::sources::BibEntry>> {
    let arr: serde_json::Value =
        serde_json::from_str(text).map_err(|e| anyhow::anyhow!("CSL-JSON parse: {e}"))?;
    let items = arr.as_array().ok_or_else(|| anyhow::anyhow!("CSL-JSON must be a JSON array"))?;
    Ok(items.iter().filter_map(csl_to_bibentry).collect())
}

/// Map one CSL-JSON object to a `BibEntry`.
fn csl_to_bibentry(obj: &serde_json::Value) -> Option<crate::sources::BibEntry> {
    let s = |k: &str| obj.get(k).and_then(|v| v.as_str()).map(str::to_string);
    let title = s("title")?;
    // Authors: "family, given and family, given …".
    let author = obj
        .get("author")
        .and_then(|a| a.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|a| {
                    let fam = a.get("family").and_then(|v| v.as_str());
                    let giv = a.get("given").and_then(|v| v.as_str());
                    match (fam, giv) {
                        (Some(f), Some(g)) => Some(format!("{f}, {g}")),
                        (Some(f), None) => Some(f.to_string()),
                        _ => a.get("literal").and_then(|v| v.as_str()).map(str::to_string),
                    }
                })
                .collect::<Vec<_>>()
                .join(" and ")
        })
        .unwrap_or_default();
    // Year: issued.date-parts[0][0].
    let year = obj
        .get("issued")
        .and_then(|i| i.get("date-parts"))
        .and_then(|d| d.as_array())
        .and_then(|a| a.first())
        .and_then(|p| p.as_array())
        .and_then(|p| p.first())
        .and_then(|y| y.as_i64())
        .map(|y| y.to_string())
        .unwrap_or_default();
    let entry_type = match obj.get("type").and_then(|v| v.as_str()).unwrap_or("") {
        "article-journal" | "article" => "article",
        "book" => "book",
        "chapter" => "incollection",
        "paper-conference" => "inproceedings",
        "thesis" => "phdthesis",
        _ => "misc",
    }
    .to_string();
    // Cite key: CSL `id`, else family+year slug.
    let key = s("id").unwrap_or_else(|| {
        let fam = author.split(',').next().unwrap_or("ref").trim().to_ascii_lowercase();
        let fam: String = fam.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
        format!("{}{year}", if fam.is_empty() { "ref".to_string() } else { fam })
    });
    Some(crate::sources::BibEntry {
        key,
        entry_type,
        author,
        title,
        year,
        journal: s("container-title"),
        volume: s("volume"),
        number: s("issue"),
        pages: s("page"),
        publisher: s("publisher"),
        url: s("URL"),
        doi: s("DOI"),
        isbn: s("ISBN"),
        abstract_: s("abstract"),
        ..Default::default()
    })
}

/// R3-B/D — write a SOURCES-1 `BibEntry` into the Sources book under a "Research"
/// chapter (dedup by cite key). Returns `true` when a new entry was created.
pub(crate) fn add_bibentry(
    store: &Store,
    cfg: &Config,
    entry: &crate::sources::BibEntry,
) -> anyhow::Result<bool> {
    let mut ix = super::zotero::SourcesIndex::load(store);
    add_bibentry_in(store, cfg, entry, &mut ix)
}

/// [`add_bibentry`] against an index the caller holds — a batch import loads
/// it once (audit P4) instead of once per entry.
///
/// 3.26 (audit C16) — dedup across the **whole** Sources book: a work whose
/// DOI is already there is not added again (whatever its key or chapter);
/// a key already taken by a *different* work gets a letter suffix
/// (`smith2020b`) instead of being reported as present.
pub(crate) fn add_bibentry_in(
    store: &Store,
    cfg: &Config,
    entry: &crate::sources::BibEntry,
    ix: &mut super::zotero::SourcesIndex,
) -> anyhow::Result<bool> {
    use crate::store::{InsertPosition, NodeKind};
    if !entry.is_valid() {
        return Ok(false);
    }
    if entry.doi.as_deref().is_some_and(|d| !d.trim().is_empty() && ix.has_doi(d)) {
        return Ok(false);
    }
    let title_lc = entry.title.trim().to_lowercase();
    let mut entry = entry.clone();
    if let Some(existing) = ix.title_of_key(&entry.key) {
        if existing == title_lc {
            return Ok(false); // the same work under the same key
        }
        let base = entry.key.clone();
        let Some(free) = ('b'..='z').map(|c| format!("{base}{c}")).find(|k| ix.title_of_key(k).is_none()) else {
            return Ok(false);
        };
        entry.key = free;
    }
    let entry = &entry;
    let hier = crate::store::hierarchy::Hierarchy::load(store)?;
    let book = hier
        .iter()
        .find(|n| {
            n.kind == NodeKind::Book && n.system_tag.as_deref() == Some(crate::store::SYSTEM_TAG_SOURCES)
        })
        .ok_or_else(|| anyhow::anyhow!("Sources book missing"))?
        .clone();
    let (chapter, created) = match hier
        .children_of(Some(book.id))
        .into_iter()
        .find(|n| n.kind == NodeKind::Chapter && n.title.eq_ignore_ascii_case("Research"))
        .cloned()
    {
        Some(c) => (c, false),
        None => (store.create_node(cfg, &hier, NodeKind::Chapter, "Research", Some(&book), None, InsertPosition::End)?, true),
    };
    // A paragraph titled with the key (an entry whose body did not parse) is
    // still a collision in this chapter.
    let key_lc = entry.key.to_lowercase();
    if hier.children_of(Some(chapter.id)).into_iter().any(|n| n.title.to_lowercase() == key_lc) {
        return Ok(false);
    }
    // Reload only when the chapter was just created (audit P4).
    let hier = if created { crate::store::hierarchy::Hierarchy::load(store)? } else { hier };
    let mut node =
        store.create_node(cfg, &hier, NodeKind::Paragraph, &entry.key, Some(&chapter), None, InsertPosition::End)?;
    node.content_type = Some("hjson".to_string());
    let body = entry.to_hjson();
    if let Some(rel) = &node.file {
        // The on-disk copy is what `build`/`export`/`sources` read; a swallowed
        // failure here left the citation present in the DB but absent from disk.
        crate::io_atomic::write(&store.project_root().join(rel), body.as_bytes())
            .with_context(|| format!("write citation {}", entry.key))?;
    }
    store.update_paragraph_content(&mut node, body.as_bytes())?;
    ix.insert(entry);
    Ok(true)
}

/// PG-P4 — peel a leading `--chapter N` selector off a `/gutenberg` argument,
/// returning `(chapter, remaining_query)`.
fn parse_chapter_flag(arg: &str) -> (Option<usize>, String) {
    let mut rest = arg.trim();
    let mut chapter = None;
    if let Some(after) = rest.strip_prefix("--chapter").or_else(|| rest.strip_prefix("--ch")) {
        let after = after.trim_start();
        let mut it = after.splitn(2, char::is_whitespace);
        if let Some(n) = it.next().and_then(|t| t.parse::<usize>().ok()) {
            chapter = Some(n);
            rest = it.next().unwrap_or("").trim();
        }
    }
    (chapter, rest.to_string())
}

/// RESRCH-5 (R5-D) — collect the `BibEntry`s under the Sources book's Research
/// chapter (the auto-cited + imported entries), for `/bibliography`.
pub(crate) fn collect_research_bibentries(store: &Store, h: &Hierarchy) -> Vec<crate::sources::BibEntry> {
    use crate::store::NodeKind;
    let Some(book) = h.iter().find(|n| {
        n.kind == NodeKind::Book && n.system_tag.as_deref() == Some(crate::store::SYSTEM_TAG_SOURCES)
    }) else {
        return Vec::new();
    };
    let Some(chapter) = h
        .children_of(Some(book.id))
        .into_iter()
        .find(|n| n.kind == NodeKind::Chapter && n.title.eq_ignore_ascii_case("Research"))
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for pid in h.collect_subtree(chapter.id) {
        let Some(node) = h.get(pid) else { continue };
        if node.kind != NodeKind::Paragraph {
            continue;
        }
        let body = match store.get_content(pid) {
            Ok(Some(b)) => String::from_utf8_lossy(&b).into_owned(),
            _ => continue,
        };
        if let Some(e) = crate::sources::BibEntry::from_hjson(&body) {
            if e.is_valid() {
                out.push(e);
            }
        }
    }
    out
}

/// RESRCH-GUTENBERG (PG-P2, CLI) — `inkhaven research --gutenberg <query|PG#>`:
/// search Gutendex, fetch + strip a public-domain book, and ingest it as a
/// thread-global research source (`origin=gutenberg`). Accepts a leading
/// `--chapter N`. Blocks on the async fetch via the entered runtime handle (the
/// `collect_blocking` pattern). Auto-cites when `research.gutenberg.auto_cite`.
pub(crate) fn gutenberg_cli(layout: &ProjectLayout, cfg: &Config, store: &Store, query: &str) -> Result<()> {
    use super::imports;
    if !super::gutenberg::available(&cfg.research.gutenberg) {
        anyhow::bail!("gutenberg disabled (research.gutenberg.enabled)");
    }
    let (chapter, q) = parse_chapter_flag(query.trim());
    if q.is_empty() {
        anyhow::bail!("usage: --gutenberg [--chapter N] <query|PG#>");
    }
    let (lang, _note) = crate::prose::resolve_prose_language(None, &cfg.language);
    let code = match lang.as_code() {
        "other" => String::new(),
        c => c.to_string(),
    };
    // Spawn the async fetch and block on it (main entered a multi-thread runtime).
    let gcfg = cfg.research.gutenberg.clone();
    let qq = q.clone();
    let (tx, mut rx) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        let r = super::gutenberg::fetch(gcfg, qq, code).await.map_err(|e| e.to_string());
        let _ = tx.send(r);
    });
    let (book, text, _alts) = rx
        .blocking_recv()
        .ok_or_else(|| anyhow::anyhow!("gutenberg fetch cancelled"))?
        .map_err(|e| anyhow::anyhow!("{e}"))?;

    // PG-P4 — narrow to one chapter when asked. BUG-9 — chapters are 1-indexed.
    let body = match chapter {
        Some(0) => anyhow::bail!("chapter numbers start at 1"),
        Some(n) => {
            let chapters = super::gutenberg::split_chapters(&text);
            chapters
                .get(n - 1)
                .cloned()
                .ok_or_else(|| anyhow::anyhow!("chapter {n} out of range (book has {})", chapters.len()))?
        }
        None => text,
    };
    // `max_chars` caps the selected chapter (or the whole book), never the download.
    let body = super::gutenberg::cap_chars(&body, cfg.research.gutenberg.max_chars);
    let chunks = imports::chunk_text(&body, cfg.research.import_chunk_chars.max(200));
    if chunks.is_empty() {
        anyhow::bail!("no text extracted");
    }
    let name = match chapter {
        Some(n) => format!("{} ch.{n} (PG#{})", book.title, book.id),
        None => format!("{} (PG#{})", book.title, book.id),
    };
    let source_url = format!("https://www.gutenberg.org/ebooks/{}", book.id);
    let now = chrono::Utc::now().to_rfc3339();
    let (chunks_n, saved) = imports::ingest_chunks(
        layout,
        store,
        &imports::IngestSpec { name: &name, source: &source_url, thread: "", imported_at: &now },
        serde_json::json!({ "origin": "gutenberg", "title": book.title }),
        &chunks,
    );
    saved?;
    let mut cite = String::new();
    if cfg.research.gutenberg.auto_cite {
        let entry = book.to_bibentry();
        if let Ok(true) = add_bibentry(store, cfg, &entry) {
            cite = format!(" · cited @{}", entry.key);
        }
    }
    eprintln!("✓ ingested {} — {chunks_n} chunk(s){cite}\n  {source_url}", book.title);
    Ok(())
}

/// RESRCH-ARCHIVE — headless `inkhaven research --archive <query>`. Mirrors
/// `gutenberg_cli`: fetch the top public-domain Internet Archive text, ingest it.
pub(crate) fn archive_cli(layout: &ProjectLayout, cfg: &Config, store: &Store, query: &str) -> Result<()> {
    use super::imports;
    if !super::archive::available(&cfg.research.archive) {
        anyhow::bail!("archive disabled (research.archive.enabled)");
    }
    let q = query.trim().to_string();
    if q.is_empty() {
        anyhow::bail!("usage: --archive <query>");
    }
    let (lang, _note) = crate::prose::resolve_prose_language(None, &cfg.language);
    let code = match lang.as_code() {
        "other" => String::new(),
        c => c.to_string(),
    };
    let acfg = cfg.research.archive.clone();
    let qq = q.clone();
    let (tx, mut rx) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        let r = super::archive::fetch(acfg, qq, code).await.map_err(|e| e.to_string());
        let _ = tx.send(r);
    });
    let (item, text, _alts) = rx
        .blocking_recv()
        .ok_or_else(|| anyhow::anyhow!("archive fetch cancelled"))?
        .map_err(|e| anyhow::anyhow!("{e}"))?;

    let chunks = imports::chunk_text(&text, cfg.research.import_chunk_chars.max(200));
    if chunks.is_empty() {
        anyhow::bail!("no text extracted");
    }
    let name = format!("{} (IA:{})", item.title, item.identifier);
    let source_url = format!("https://archive.org/details/{}", item.identifier);
    let now = chrono::Utc::now().to_rfc3339();
    let (chunks_n, saved) = imports::ingest_chunks(
        layout,
        store,
        &imports::IngestSpec { name: &name, source: &source_url, thread: "", imported_at: &now },
        serde_json::json!({ "origin": "archive", "title": item.title }),
        &chunks,
    );
    saved?;
    let mut cite = String::new();
    if cfg.research.archive.auto_cite {
        let entry = item.to_bibentry();
        if let Ok(true) = add_bibentry(store, cfg, &entry) {
            cite = format!(" · cited @{}", entry.key);
        }
    }
    eprintln!("✓ ingested {} — {chunks_n} chunk(s){cite}\n  {source_url}", item.title);
    Ok(())
}

/// RESRCH-WIKISOURCE — headless `inkhaven research --wikisource <query>`.
pub(crate) fn wikisource_cli(layout: &ProjectLayout, cfg: &Config, store: &Store, query: &str) -> Result<()> {
    use super::imports;
    if !super::wikisource::available(&cfg.research.wikisource) {
        anyhow::bail!("wikisource disabled (research.wikisource.enabled)");
    }
    let q = query.trim().to_string();
    if q.is_empty() {
        anyhow::bail!("usage: --wikisource <query>");
    }
    let (lang, _note) = crate::prose::resolve_prose_language(None, &cfg.language);
    let code = match lang.as_code() {
        "other" => String::new(),
        c => c.to_string(),
    };
    let wcfg = cfg.research.wikisource.clone();
    let qq = q.clone();
    let (tx, mut rx) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        let r = super::wikisource::fetch(wcfg, qq, code).await.map_err(|e| e.to_string());
        let _ = tx.send(r);
    });
    let (page, text, _alts) = rx
        .blocking_recv()
        .ok_or_else(|| anyhow::anyhow!("wikisource fetch cancelled"))?
        .map_err(|e| anyhow::anyhow!("{e}"))?;

    let chunks = imports::chunk_text(&text, cfg.research.import_chunk_chars.max(200));
    if chunks.is_empty() {
        anyhow::bail!("no text extracted");
    }
    let name = format!("{} (WS:{})", page.title, page.lang);
    let source_url = page.url();
    let now = chrono::Utc::now().to_rfc3339();
    let (chunks_n, saved) = imports::ingest_chunks(
        layout,
        store,
        &imports::IngestSpec { name: &name, source: &source_url, thread: "", imported_at: &now },
        serde_json::json!({ "origin": "wikisource", "title": page.title }),
        &chunks,
    );
    saved?;
    let mut cite = String::new();
    if cfg.research.wikisource.auto_cite {
        let entry = page.to_bibentry();
        if let Ok(true) = add_bibentry(store, cfg, &entry) {
            cite = format!(" · cited @{}", entry.key);
        }
    }
    eprintln!("✓ ingested {} — {chunks_n} chunk(s){cite}\n  {source_url}", page.title);
    Ok(())
}

/// RESRCH-SCRIPTURE — headless `inkhaven research --bible/--quran/--bookofmormon
/// <ref>`. Fetches a verse-structured public-domain passage for the project
/// language and ingests it, auto-citing the work's stable key.
pub(crate) fn scripture_cli(
    layout: &ProjectLayout,
    cfg: &Config,
    store: &Store,
    work: super::scripture::Work,
    query: &str,
) -> Result<()> {
    use super::imports;
    if !super::scripture::available(&cfg.research.scripture) {
        anyhow::bail!("scripture disabled (research.scripture.enabled)");
    }
    let q = query.trim().to_string();
    if q.is_empty() {
        anyhow::bail!("usage: {} <reference>", work.command());
    }
    let (lang, _note) = crate::prose::resolve_prose_language(None, &cfg.language);
    let code = match lang.as_code() {
        "other" => String::new(),
        c => c.to_string(),
    };
    let scfg = cfg.research.scripture.clone();
    let qq = q.clone();
    let (tx, mut rx) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        let r = super::scripture::fetch(scfg, work, qq, code).await.map_err(|e| e.to_string());
        let _ = tx.send(r);
    });
    let passage = rx
        .blocking_recv()
        .ok_or_else(|| anyhow::anyhow!("scripture fetch cancelled"))?
        .map_err(|e| anyhow::anyhow!("{e}"))?;

    let body: String =
        passage.body_text().chars().take(cfg.research.scripture.max_chars.max(1000)).collect();
    let chunks = imports::chunk_text(&body, cfg.research.import_chunk_chars.max(200));
    if chunks.is_empty() {
        anyhow::bail!("no text extracted");
    }
    let name = passage.source_name();
    let source_url = passage.source_url.clone();
    let now = chrono::Utc::now().to_rfc3339();
    let (chunks_n, saved) = imports::ingest_chunks(
        layout,
        store,
        &imports::IngestSpec { name: &name, source: &source_url, thread: "", imported_at: &now },
        serde_json::json!({ "origin": "scripture", "work": passage.work.id(), "translation": passage.translation, "reference": passage.reference }),
        &chunks,
    );
    saved?;
    let mut cite = String::new();
    if cfg.research.scripture.auto_cite {
        let entry = passage.to_bibentry();
        if let Ok(true) = add_bibentry(store, cfg, &entry) {
            cite = format!(" · cited @{} (loci: {})", entry.key, passage.locus_hint());
        }
    }
    eprintln!(
        "✓ ingested {} — {} verse(s), {chunks_n} chunk(s){cite}\n  {source_url}",
        name,
        passage.verses.len()
    );
    Ok(())
}

/// SCHOLAR — headless `inkhaven research --contradict` / `--converge`. Scans the
/// Facts book for source-attributed contradictions (`converge=false`) or
/// convergence/triangulation (`converge=true`). Blocking LLM calls (one per group).
pub(crate) fn contradict_cli(
    layout: &ProjectLayout,
    cfg: &Config,
    store: &Store,
    converge: bool,
) -> Result<()> {
    use crate::store::NodeKind;
    let h = Hierarchy::load(store).map_err(anyhow::Error::from)?;
    let Some(facts_book) = h.iter().find(|n| {
        n.kind == NodeKind::Book && n.system_tag.as_deref() == Some(crate::store::SYSTEM_TAG_FACTS)
    }) else {
        anyhow::bail!("no Facts book in this project");
    };

    let facts = super::factcheck::gather_facts(store, &h, facts_book.id);
    if facts.len() < 2 {
        eprintln!(
            "need at least 2 facts to scan ({} found — collect sources + /fact first)",
            facts.len()
        );
        return Ok(());
    }
    let prov = super::provenance::Provenance::load(layout);
    let sourced = super::contradiction::join_provenance(&facts, &prov);
    let groups = super::factcheck::consistency_groups(&facts, super::factcheck::CONSIST_MAX);

    let ai = crate::ai::AiClient::from_config(&cfg.llm)
        .map_err(|e| anyhow::anyhow!("no LLM provider: {e}"))?;
    let (model, _env) = ai
        .resolve_provider(&cfg.llm, None)
        .map_err(|e| anyhow::anyhow!("provider: {e}"))?;
    let (lang, _n) = crate::prose::resolve_prose_language(None, &cfg.language);
    let language = super::extract::language_name(&lang);
    let system = if converge {
        super::contradiction::agreement_system(language)
    } else {
        super::factcheck::consistency_system(language)
    };

    let mut pairs = Vec::new();
    for g in &groups {
        let gf: Vec<_> = g.idxs.iter().filter_map(|&i| sourced.get(i).cloned()).collect();
        if gf.len() < 2 {
            continue;
        }
        eprintln!("· scanning {} ({} facts)…", g.label, gf.len());
        let user = super::contradiction::consistency_user(&gf);
        let reply = crate::ai::stream::collect_blocking(
            ai.client.clone(),
            model.to_string(),
            Some(system.clone()),
            user,
        )
        .map_err(|e| anyhow::anyhow!("{e}"))?;
        if converge {
            pairs.extend(super::contradiction::parse_concords(&reply, &gf));
        } else {
            pairs.extend(super::contradiction::parse_clashes(&reply, &gf));
        }
    }
    let pairs = super::contradiction::dedupe(pairs);
    // SCHOLAR P3 — persist the topic-clustered findings to the report sidecar.
    let hash = super::scholar_report::ScholarReport::corpus_hash(&facts);
    super::scholar_report::ScholarReport::record_pairs(layout, &cfg.language, converge, &pairs, hash);
    if converge {
        println!("{}", super::contradiction::render_convergence(&pairs));
    } else {
        println!("{}", super::contradiction::render_report(&pairs));
    }
    Ok(())
}

/// SCHOLAR P3 — `/report` in the TUI: render the persisted, topic-clustered
/// SCHOLAR report, flagging staleness if the Facts corpus moved since the scans.
/// `pub(crate)` so the read-only `ink.research.report` Bund word can render the
/// persisted report to a string (it reads a sidecar — no LLM, no write).
pub(crate) fn report_render(
    store: &Store,
    hierarchy: &Hierarchy,
    layout: &ProjectLayout,
    facts_book: Option<Uuid>,
    project_lang: &str,
) -> String {
    let mut report = super::scholar_report::ScholarReport::load(layout);
    // An unwritten report has no stored language yet — localize its empty-state
    // hint to the project language.
    report.set_language_if_unset(project_lang);
    let current_hash = facts_book
        .map(|id| {
            let facts = super::factcheck::gather_facts(store, hierarchy, id);
            super::scholar_report::ScholarReport::corpus_hash(&facts)
        })
        .unwrap_or(0);
    report.render(current_hash)
}

/// SCHOLAR P3 — headless `inkhaven research --report`: print the persisted report.
pub(crate) fn report_cli(layout: &ProjectLayout, cfg: &Config, store: &Store) -> Result<()> {
    use crate::store::NodeKind;
    let h = Hierarchy::load(store).map_err(anyhow::Error::from)?;
    let facts_book = h
        .iter()
        .find(|n| {
            n.kind == NodeKind::Book && n.system_tag.as_deref() == Some(crate::store::SYSTEM_TAG_FACTS)
        })
        .map(|n| n.id);
    println!("{}", report_render(store, &h, layout, facts_book, &cfg.language));
    Ok(())
}

/// SCHOLAR — headless `inkhaven research --socrates [topic]`. The Dialectician's
/// Socratic questions over the Facts corpus (nearest facts for a topic, else a
/// bounded sample). Blocking LLM call.
pub(crate) fn socrates_cli(layout: &ProjectLayout, cfg: &Config, store: &Store, topic: &str) -> Result<()> {
    use crate::store::NodeKind;
    let h = Hierarchy::load(store).map_err(anyhow::Error::from)?;
    let Some(facts_book) = h.iter().find(|n| {
        n.kind == NodeKind::Book && n.system_tag.as_deref() == Some(crate::store::SYSTEM_TAG_FACTS)
    }) else {
        anyhow::bail!("no Facts book in this project");
    };
    let topic = topic.trim();
    const CAP: usize = 6000;
    let mut facts_block = String::new();
    if topic.is_empty() {
        for f in super::factcheck::gather_facts(store, &h, facts_book.id) {
            facts_block.push_str(f.text.trim());
            facts_block.push_str("\n\n");
            if facts_block.len() > CAP {
                break;
            }
        }
    } else {
        let passages = crate::book_rag::retrieval::retrieve(store, &h, &cfg.book_rag, facts_book.id, topic)
            .map_err(|e| anyhow::anyhow!("retrieval: {e}"))?;
        for p in passages.into_iter().filter(|p| p.is_hit) {
            facts_block.push_str(p.body.trim());
            facts_block.push_str("\n\n");
            if facts_block.len() > CAP {
                break;
            }
        }
    }
    if facts_block.trim().is_empty() {
        anyhow::bail!("no facts to examine — collect some (/fact, /archive, …) first");
    }

    let persona = super::socrates::dialectician(&layout.root);
    let genre = cfg.genre.as_deref().filter(|g| !g.trim().is_empty()).unwrap_or("academic");
    let (system, user) = super::socrates::build_prompts(&persona, Some(genre), &facts_block);
    let ai = crate::ai::AiClient::from_config(&cfg.llm).map_err(|e| anyhow::anyhow!("no LLM provider: {e}"))?;
    let (model, _env) = ai.resolve_provider(&cfg.llm, None).map_err(|e| anyhow::anyhow!("provider: {e}"))?;
    let raw = crate::ai::stream::collect_blocking(ai.client.clone(), model.to_string(), Some(system), user)
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let findings = super::socrates::parse(&raw, &persona.id);
    println!("{}", super::socrates::render(topic, &findings));
    Ok(())
}

pub(crate) fn list_threads_cli(layout: &ProjectLayout, format: Option<&str>) -> Result<()> {
    let summaries = thread::list_threads(layout);
    if format == Some("json") {
        println!("{}", serde_json::to_string_pretty(&summaries)?);
        return Ok(());
    }
    println!("{:<15} {:<13} {:>5}  {}", "Thread", "Last active", "Turns", "Cost");
    if summaries.is_empty() {
        println!("(no research threads yet)");
    }
    for s in &summaries {
        let date = s.last_active.get(0..10).unwrap_or(&s.last_active);
        println!("{:<15} {:<13} {:>5}  ${:.2}", s.name, date, s.turns, s.cost);
    }
    Ok(())
}

/// `inkhaven research --export-thread <name>`. (R-P19 fills in md/json bodies.)
pub(crate) fn export_thread_cli(
    layout: &ProjectLayout,
    name: &str,
    format: Option<&str>,
    out: Option<&str>,
) -> Result<()> {
    let slug = thread::thread_slug(name);
    let thread = ResearchThread::load(layout, &slug)
        .ok_or_else(|| anyhow::anyhow!("thread `{name}` not found"))?;
    let body = match format {
        Some("json") => serde_json::to_string_pretty(&thread)?,
        _ => export_markdown(&thread),
    };
    match out {
        Some(path) => std::fs::write(path, body)?,
        None => println!("{body}"),
    }
    Ok(())
}

/// A thread's history as Markdown (queries, responses, insertions).
fn export_markdown(thread: &ResearchThread) -> String {
    use std::fmt::Write;
    let mut s = String::new();
    let _ = writeln!(s, "# Research thread: {}\n", thread.display_name);
    let _ = writeln!(s, "_Created {} · last active {}_\n", thread.created_at, thread.last_active);
    for turn in &thread.turns {
        match turn.kind {
            super::thread::TurnKind::Query => {
                if let Some(p) = &turn.prompt {
                    let _ = writeln!(s, "## {p}\n");
                }
                if let Some(r) = &turn.response {
                    let _ = writeln!(s, "{r}\n");
                }
            }
            super::thread::TurnKind::FactInsertion | super::thread::TurnKind::NoteInsertion => {
                let book = turn.target_book.as_deref().unwrap_or("Facts");
                let title = turn.extracted_title.as_deref().unwrap_or("");
                let text = turn.extracted_text.as_deref().unwrap_or("");
                let path = turn.insertion_path.as_deref().unwrap_or("");
                let _ = writeln!(s, "> **[{book}] {title}** → `{path}`\n>\n> {text}\n");
            }
            super::thread::TurnKind::Unknown => {
                let _ = writeln!(s, "> _(turn of a kind this build does not know; kept as recorded)_\n");
            }
        }
    }
    s
}

/// R5-F — deterministic insert-time contradiction test between a new fact and an
/// existing near-duplicate (already known topically similar). Flags the clear,
/// cheap cases: an opposite negation parity ("X is Y" vs "X is not Y"), or the
/// same wording with a changed numeric value ("ended in 1918" vs "1945").
/// Semantic contradictions beyond these stay for a future LLM pass.
fn looks_contradictory(new_body: &str, dup_body: &str) -> bool {
    if net_negated(new_body) != net_negated(dup_body) {
        return true;
    }
    let (a, b) = (numbers(new_body), numbers(dup_body));
    if a.is_empty() || b.is_empty() {
        return false;
    }
    // A genuine value mismatch — not one fact merely *adding* numeric detail. If
    // one set is a subset of the other (e.g. "1200 m long" vs "1200 m long, 20 m
    // wide"), that is elaboration, not a contradiction.
    a != b && !a.is_subset(&b) && !b.is_subset(&a)
}

/// Whether the text carries a *net* negation (an odd count of negation words),
/// after stripping idioms whose "no"/"not" does not actually negate the clause.
fn net_negated(s: &str) -> bool {
    const IDIOMS: &[&str] = &[
        "no doubt", "no longer", "not only", "no wonder", "none too", "no fewer", "no less",
        "no more", "no matter",
    ];
    let mut t = s.to_lowercase();
    for idiom in IDIOMS {
        t = t.replace(idiom, " ");
    }
    const NEG: &[&str] = &[
        "not", "no", "never", "cannot", "can't", "without", "neither", "nor", "none", "isn't",
        "aren't", "wasn't", "weren't", "don't", "doesn't", "didn't", "won't", "hasn't", "haven't",
        "hadn't", "couldn't", "wouldn't", "shouldn't",
    ];
    let count = t
        .split(|c: char| !c.is_alphanumeric() && c != '\'')
        .filter(|w| NEG.contains(w))
        .count();
    count % 2 == 1
}

/// Normalized numeric tokens in the text, for value-mismatch detection. Digit
/// runs may carry grouping commas and a decimal point; each is normalized so
/// `1,000,000` == `1000000` and `5.0` == `5` (formatting is not a contradiction).
fn numbers(s: &str) -> std::collections::BTreeSet<String> {
    let mut out = std::collections::BTreeSet::new();
    let mut cur = String::new();
    for ch in s.chars() {
        if ch.is_ascii_digit() || ((ch == ',' || ch == '.') && !cur.is_empty()) {
            cur.push(ch);
        } else if !cur.is_empty() {
            out.insert(normalize_number(std::mem::take(&mut cur)));
        }
    }
    if !cur.is_empty() {
        out.insert(normalize_number(cur));
    }
    out
}

fn normalize_number(raw: String) -> String {
    let cleaned: String = raw.chars().filter(|c| *c != ',').collect();
    let cleaned = cleaned.trim_end_matches('.');
    match cleaned.parse::<f64>() {
        Ok(v) if v.fract() == 0.0 && v.abs() < 1e15 => (v as i64).to_string(),
        Ok(v) => v.to_string(),
        Err(_) => cleaned.to_string(),
    }
}

/// R2-E — the char index where a completable Facts slug path begins in `text`:
/// just after `→` / `->` (the insertion path of `/fact`/`/note`), or after the
/// `/goto ` command word. `None` when there's no completable path token.
fn completable_path_start(text: &str) -> Option<usize> {
    // Arrow form first — it appears after a quoted/bare prompt.
    let arrow = text
        .find('→')
        .map(|i| (i, '→'.len_utf8()))
        .or_else(|| text.find("->").map(|i| (i, 2)));
    if let Some((bi, w)) = arrow {
        let after = &text[bi + w..];
        let lead = after.len() - after.trim_start().len();
        return Some(text[..bi + w + lead].chars().count());
    }
    // `/goto <path>` — require the trailing space so `/gotoX` isn't treated as one.
    let lower = text.to_ascii_lowercase();
    if lower.starts_with("/goto") {
        let after = &text[5..];
        if !after.is_empty() && !after.starts_with(char::is_whitespace) {
            return None;
        }
        let lead = after.len() - after.trim_start().len();
        return Some(text[..5 + lead].chars().count());
    }
    None
}

/// The longest common prefix shared by every string (by `char`).
fn longest_common_prefix(items: &[String]) -> String {
    let Some(first) = items.first() else { return String::new() };
    let mut end = first.chars().count();
    for s in &items[1..] {
        let common = first.chars().zip(s.chars()).take_while(|(a, b)| a == b).count();
        end = end.min(common);
    }
    first.chars().take(end).collect()
}

/// 3.23 — what a `↓` at the bottom edge of the prompt does, as a pure function
/// of the history cursor and the history length (the state machine behind
/// `history_forward`). `Keep`: not recalling → leave the typed text alone
/// (it used to be overwritten by a stale / empty draft backup). `RestoreDraft`:
/// stepping past the newest entry. `Load(i)`: the next-newer entry. `Reset`: the
/// cursor points past a history that shrank → drop the cursor, keep the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HistoryStep {
    Keep,
    RestoreDraft,
    Load(usize),
    Reset,
}

fn history_step_forward(idx: Option<usize>, history_len: usize) -> HistoryStep {
    match idx {
        None => HistoryStep::Keep,
        Some(0) => HistoryStep::RestoreDraft,
        Some(i) if i - 1 < history_len => HistoryStep::Load(i - 1),
        Some(_) => HistoryStep::Reset,
    }
}

#[cfg(test)]
mod probe;

#[cfg(test)]
mod history_tests {
    use super::{HistoryStep, history_step_forward};

    #[test]
    fn down_on_fresh_text_keeps_it() {
        assert_eq!(history_step_forward(None, 0), HistoryStep::Keep);
        assert_eq!(history_step_forward(None, 5), HistoryStep::Keep);
    }

    #[test]
    fn down_past_the_newest_restores_the_draft() {
        assert_eq!(history_step_forward(Some(0), 3), HistoryStep::RestoreDraft);
        assert_eq!(history_step_forward(Some(0), 0), HistoryStep::RestoreDraft);
    }

    #[test]
    fn down_steps_to_the_newer_entry_or_resets_when_history_shrank() {
        assert_eq!(history_step_forward(Some(2), 3), HistoryStep::Load(1));
        assert_eq!(history_step_forward(Some(1), 3), HistoryStep::Load(0));
        // The cursor points past a history that shrank → never index unchecked.
        assert_eq!(history_step_forward(Some(4), 3), HistoryStep::Reset);
        assert_eq!(history_step_forward(Some(1), 0), HistoryStep::Reset);
    }
}

#[cfg(test)]
mod contradiction_tests {
    use super::looks_contradictory;

    #[test]
    fn negation_flip_is_a_contradiction() {
        assert!(looks_contradictory("The treaty was ratified.", "The treaty was not ratified."));
        assert!(looks_contradictory("She never returned to the city.", "She returned to the city."));
    }

    #[test]
    fn changed_number_is_a_contradiction() {
        assert!(looks_contradictory("The war ended in 1918.", "The war ended in 1945."));
        assert!(looks_contradictory("The bridge is 1200 metres long.", "The bridge is 1400 metres long."));
    }

    #[test]
    fn same_polarity_and_numbers_is_not() {
        // A genuine near-duplicate, not a contradiction.
        assert!(!looks_contradictory("The war ended in 1918.", "The war concluded in 1918."));
        assert!(!looks_contradictory("Paris is the capital.", "The capital is Paris."));
        // Incidental negation words ("note"/"know") must not trip the word test.
        assert!(!looks_contradictory("Note that the city grew.", "Note the city grew."));
    }

    #[test]
    fn added_detail_and_formatting_are_not_contradictions() {
        // BUG-6: a more-detailed fact (numeric superset) is elaboration.
        assert!(!looks_contradictory(
            "The bridge is 1200 metres long.",
            "The bridge is 1200 metres long and 20 metres wide."
        ));
        // Comma grouping and a trailing .0 are formatting, not a value change.
        assert!(!looks_contradictory("The population is 1000000.", "The population is 1,000,000."));
        assert!(!looks_contradictory("It is worth 5 million.", "It is worth 5.0 million."));
        // Idiomatic "no" does not flip polarity.
        assert!(!looks_contradictory(
            "There is no doubt the treaty was ratified.",
            "The treaty was ratified."
        ));
    }
}

#[cfg(test)]
mod completion_tests {
    use super::{completable_path_start, longest_common_prefix};

    #[test]
    fn path_start_after_goto() {
        let t = "/goto facts/rom";
        let start = completable_path_start(t).unwrap();
        let typed: String = t.chars().skip(start).collect();
        assert_eq!(typed, "facts/rom");
    }

    #[test]
    fn path_start_after_arrow() {
        for t in ["/fact \"x\" → facts/ro", "/fact \"x\" -> facts/ro"] {
            let start = completable_path_start(t).unwrap();
            let typed: String = t.chars().skip(start).collect();
            assert_eq!(typed, "facts/ro");
        }
    }

    #[test]
    fn non_path_commands_have_no_completion() {
        assert!(completable_path_start("/diff").is_none());
        assert!(completable_path_start("just a question").is_none());
        assert!(completable_path_start("/gotoX").is_none());
    }

    #[test]
    fn lcp_of_candidates() {
        let c = vec!["engineering".to_string(), "engineers".to_string(), "england".to_string()];
        assert_eq!(longest_common_prefix(&c), "eng");
        let d = vec!["rome".to_string(), "ravenna".to_string()];
        assert_eq!(longest_common_prefix(&d), "r");
        assert_eq!(longest_common_prefix(&["solo".to_string()]), "solo");
    }
}

/// BUG-2 — the support classification of one judge line
/// (`<source>: VERDICT — reason`). Robust to **negated** phrasing
/// (`NOT SUPPORTED`, `unsupported`, `no support`) and to a plain-hyphen reason
/// separator (not just the em-dash `—`), which previously slipped through a
/// `contains("SUPPORT")` check and raised a fact's tier with no corroboration.
/// Contradiction is checked first.
#[derive(PartialEq)]
pub(super) enum SupportVerdict {
    Contradict,
    Support,
    Silent,
}

pub(super) fn classify_support(line: &str) -> SupportVerdict {
    let u = line.to_ascii_uppercase();
    // Inspect only the verdict clause: drop the `<source>:` prefix and the
    // reason after the separator (em-dash or ` - `).
    let after_colon = u.splitn(2, ':').nth(1).unwrap_or(&u);
    let clause = after_colon.split('—').next().unwrap_or(after_colon);
    let clause = clause.split(" - ").next().unwrap_or(clause).trim();
    if clause.contains("CONTRADICT") {
        SupportVerdict::Contradict
    } else if clause.contains("SUPPORT")
        && !clause.contains("NOT SUPPORT")
        && !clause.contains("UNSUPPORT")
        && !clause.contains("NO SUPPORT")
    {
        SupportVerdict::Support
    } else {
        SupportVerdict::Silent
    }
}

/// R5-E — from the `/upgrade` corroboration judgement, the origin tier of the
/// best corroborating source (highest tier that SUPPORTS with **no** source
/// CONTRADICTING), or `None`. Priority: wikidata > openalex > arxiv. Since 3.24
/// (ANSWER-E) the parser lives in `upgrade::judgement`, shared with the bulk run.
#[cfg(test)]
fn pick_corroborator(buf: &str) -> Option<String> {
    match super::upgrade::judgement(buf) {
        super::upgrade::Judgement::Corroborated(o) => Some(o),
        _ => None,
    }
}

/// R3-E — parse the triangulation judge's output into a one-line verdict and a
/// pass flag. Pass = at least one source SUPPORTS and none CONTRADICTS; a weak or
/// contradicted verdict requires a second confirm.
fn summarize_triangulation(buf: &str) -> (String, bool) {
    let mut supports = 0usize;
    let mut contradicts = 0usize;
    let mut agreement: Option<String> = None;
    for line in buf.lines() {
        let l = line.trim();
        if l.is_empty() {
            continue;
        }
        if l.to_ascii_lowercase().starts_with("agreement") {
            agreement = Some(l.to_string());
            continue;
        }
        // BUG-2 — negation-aware classification (shared with `pick_corroborator`).
        match classify_support(l) {
            SupportVerdict::Contradict => contradicts += 1,
            SupportVerdict::Support => supports += 1,
            SupportVerdict::Silent => {}
        }
    }
    let verdict =
        agreement.unwrap_or_else(|| format!("{supports} support · {contradicts} contradict"));
    (verdict, supports >= 1 && contradicts == 0)
}

#[cfg(test)]
mod triangulation_tests {
    use super::summarize_triangulation;

    #[test]
    fn passes_on_support_without_contradiction() {
        let buf = "Wikidata: SUPPORTS — matches the triple\narXiv: SILENT — not addressed\nAgreement: 1/2 support";
        let (v, pass) = summarize_triangulation(buf);
        assert!(pass);
        assert!(v.contains("Agreement"));
    }

    #[test]
    fn fails_on_contradiction() {
        let buf = "Wikidata: CONTRADICTS — the date differs\nOpenAlex: SUPPORTS — consistent";
        let (_, pass) = summarize_triangulation(buf);
        assert!(!pass);
    }

    #[test]
    fn fails_when_all_silent() {
        let buf = "Wikidata: SILENT — nothing\narXiv: SILENT — nothing\nAgreement: 0/2 support";
        let (_, pass) = summarize_triangulation(buf);
        assert!(!pass);
    }

    #[test]
    fn corroborator_prefers_highest_tier_and_respects_contradiction() {
        use super::pick_corroborator;
        // Wikidata supports, arXiv silent → wikidata wins (top tier).
        assert_eq!(
            pick_corroborator("Wikidata: SUPPORTS — matches\narXiv: SILENT — n/a").as_deref(),
            Some("wikidata")
        );
        // OpenAlex supports, no wikidata → openalex.
        assert_eq!(
            pick_corroborator("OpenAlex: SUPPORTS — consistent").as_deref(),
            Some("openalex")
        );
        // Any contradiction → no corroboration.
        assert!(pick_corroborator("Wikidata: SUPPORTS — x\narXiv: CONTRADICTS — y").is_none());
        assert!(pick_corroborator("Wikidata: SILENT — nothing").is_none());
    }

    #[test]
    fn bug2_negated_support_is_not_support() {
        use super::{pick_corroborator, summarize_triangulation};
        // "NOT SUPPORTED" / "unsupported" / "does not support" must NOT corroborate.
        assert!(pick_corroborator("Wikidata: NOT SUPPORTED — no such statement").is_none());
        assert!(pick_corroborator("Wikidata: UNSUPPORTED").is_none());
        assert!(pick_corroborator("OpenAlex: SILENT - the source does not support this").is_none());
        // A plain-hyphen reason separator must not fold the reason into the verdict.
        assert_eq!(
            pick_corroborator("Wikidata: SUPPORTS - matches the triple").as_deref(),
            Some("wikidata")
        );
        // Source attribution comes from the name prefix, not a reason mention.
        assert_eq!(
            pick_corroborator("arXiv: SUPPORTS — consistent with the Wikidata figure").as_deref(),
            Some("arxiv")
        );
        // Triangulation gate agrees: negated support does not pass.
        let (_, pass) = summarize_triangulation("Wikidata: NOT SUPPORTED — n/a\narXiv: SILENT — n/a");
        assert!(!pass);
    }
}

#[cfg(test)]
mod csl_tests {
    use super::parse_csl_json;

    #[test]
    fn parses_csl_json_array() {
        let text = r#"[
          {"id":"vaswani2017","type":"paper-conference","title":"Attention Is All You Need",
           "author":[{"family":"Vaswani","given":"Ashish"},{"family":"Shazeer","given":"Noam"}],
           "issued":{"date-parts":[[2017]]},"DOI":"10.5555/x","container-title":"NeurIPS"}
        ]"#;
        let v = parse_csl_json(text).unwrap();
        assert_eq!(v.len(), 1);
        let e = &v[0];
        assert_eq!(e.key, "vaswani2017");
        assert_eq!(e.entry_type, "inproceedings");
        assert_eq!(e.author, "Vaswani, Ashish and Shazeer, Noam");
        assert_eq!(e.year, "2017");
        assert_eq!(e.doi.as_deref(), Some("10.5555/x"));
        assert!(e.is_valid());
    }

    #[test]
    fn derives_key_when_absent_and_rejects_non_array() {
        let text = r#"[{"type":"book","title":"T","author":[{"family":"Roe","given":"J"}],"issued":{"date-parts":[[1999]]}}]"#;
        let v = parse_csl_json(text).unwrap();
        assert_eq!(v[0].key, "roe1999");
        assert!(parse_csl_json("{}").is_err()); // object, not array
    }
}

#[cfg(test)]
mod review_tests {
    use super::review_snippet;

    #[test]
    fn snippet_collapses_whitespace_and_keeps_short_facts_whole() {
        assert_eq!(review_snippet("  the   cat\nsat  "), "the cat sat");
    }

    #[test]
    fn snippet_truncates_long_facts_with_an_ellipsis() {
        let long = "word ".repeat(40);
        let out = review_snippet(&long);
        assert!(out.chars().count() <= 48);
        assert!(out.ends_with('…'));
    }

    #[test]
    fn reviewed_and_undisputed_tags_are_distinct() {
        // R6-P5 relies on these being separate namespaces: `Accept` writes
        // `fact:reviewed`; `Undisputed` writes `fact:undisputed`; the review queue
        // filters on both without conflating them.
        assert_ne!(super::super::REVIEWED_TAG, super::super::UNDISPUTED_TAG);
        assert_eq!(super::super::REVIEWED_TAG, "fact:reviewed");
    }
}
