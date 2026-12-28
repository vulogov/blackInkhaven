//! Bund scripting integration.
//!
//! Inkhaven's foothold for Vladimir's Bund language — a stack-based
//! scripting layer (`bundcore` + `bund_language_parser` +
//! `rust_multistackvm`) intended to host user-authored hooks, custom
//! AI prompt templates, and save-time rules.
//!
//! ## Adam
//!
//! "Adam" is the canonical name for the process-wide singleton VM —
//! the first one, the one that already has stdlib loaded. The name
//! comes from bundcore itself (`BundVM::adam`). `init_adam()` is
//! called exactly once per process, lazily on the first `eval()`.
//!
//! ## Active store
//!
//! `ink.*` stdlib words (Phase 1) need access to the project's
//! `Store`. Inkhaven runs single-project-per-process, so we install
//! the store into a global `ACTIVE_STORE` slot once and read it out
//! of each word handler. CLI commands that don't open a project
//! (only `inkhaven bund` so far) simply leave the slot empty and
//! the ink words error gracefully.
//!
//! ## What's wired in each phase
//!
//! - **P0**: `init_adam()`, `eval()` — round-trip a Bund script.
//! - **P1** *(this file)*: `register_active_store()` + read-only
//!   `ink.*` stdlib words via `stdlib::register_ink_stdlib`.
//! - **P3**: sandbox policy.
//! - **P4**: hook points fired from `src/store/mod.rs`.
//! - **P5**: first-class `NodeKind::Script` + Bund-aware editor.
//! - **P6**: ephemeral worker pool + result queue.

pub mod budget;
pub mod hooks;
#[cfg(test)]
mod hooks_probe;
pub mod policy;
pub mod stdlib;
#[cfg(test)]
mod surface;

use std::cell::Cell;

thread_local! {
    /// Set while a `bund::eval` is in progress on this thread.
    /// `hooks::fire` checks this and short-circuits — otherwise
    /// any `ink.*` word that mutates the store (and so fires a
    /// hook) would re-enter `with_adam` and deadlock against
    /// the write lock the current eval is holding.
    static IN_BUND_EVAL: Cell<bool> = const { Cell::new(false) };

    /// Raw pointer to the live `App` set by `App::scripting_eval`
    /// for the duration of one Bund evaluation, then cleared.
    /// Stays null in CLI / non-TUI contexts — `ink.editor.*` /
    /// `ink.ai.*` / `ink.typst.*` words error with a clear
    /// "no active App" message when the slot is null.
    ///
    /// SAFETY contract:
    /// - The pointer is set from a `&mut self` on App; while it
    ///   is non-null, App is borrowed by the call that set it.
    /// - Bund word handlers cast back to `&mut App` via this
    ///   pointer. That creates a *second* mutable reference in
    ///   Rust's eyes — technically aliasing — but the TUI is
    ///   single-threaded and the access is strictly nested
    ///   inside the call that holds the outer borrow.
    /// - Always cleared by the RAII guard on drop, so panics +
    ///   early returns can't leak a stale pointer.
    static ACTIVE_APP: Cell<*mut crate::tui::app::App> = const {
        Cell::new(std::ptr::null_mut())
    };
}

/// True if the current thread is inside a `bund::eval`.
pub(crate) fn is_in_eval() -> bool {
    IN_BUND_EVAL.with(|c| c.get())
}

/// Run `f` with a mutable reference to the active `App`, if one
/// is installed. Returns `None` when called outside an
/// `App::scripting_eval` (e.g., from CLI `inkhaven bund` or from
/// a hook fired without an App in scope). Stdlib words use this
/// to reach App state for editor / AI / Typst mutation.
///
/// SAFETY: see the module-level doc-comment on `ACTIVE_APP`.
pub(crate) fn with_active_app<F, R>(f: F) -> Option<R>
where
    F: FnOnce(&mut crate::tui::app::App) -> R,
{
    let ptr = ACTIVE_APP.with(|c| c.get());
    if ptr.is_null() {
        return None;
    }
    // SAFETY: the pointer is non-null only between
    // App::scripting_eval entry (which sets the slot from
    // `self as *mut _`) and the matching RAII drop. The TUI is
    // single-threaded; nothing else can take a reference to
    // App during that window. The aliasing-with-the-outer-
    // borrow concern is documented in ACTIVE_APP's doc-comment.
    Some(f(unsafe { &mut *ptr }))
}

/// RAII guard for `ACTIVE_APP`. Constructed by
/// `App::scripting_eval`, restores the prior pointer on drop so
/// nested evals (we never nest in practice, but defensively)
/// don't leak the wrong reference.
pub(crate) struct AppGuard {
    prev: *mut crate::tui::app::App,
}

impl AppGuard {
    pub(crate) fn enter(app: &mut crate::tui::app::App) -> Self {
        let new: *mut crate::tui::app::App = app;
        let prev = ACTIVE_APP.with(|c| c.replace(new));
        Self { prev }
    }
}

impl Drop for AppGuard {
    fn drop(&mut self) {
        ACTIVE_APP.with(|c| c.set(self.prev));
    }
}

/// RAII guard that flips `IN_BUND_EVAL` true on construction and
/// resets to its prior value on drop. Used inside `eval` so a
/// panic still clears the flag and subsequent hooks fire
/// normally.
pub(crate) struct EvalGuard {
    prev: bool,
}

impl EvalGuard {
    pub(crate) fn enter() -> Self {
        let prev = IN_BUND_EVAL.with(|c| c.replace(true));
        Self { prev }
    }
}

impl Drop for EvalGuard {
    fn drop(&mut self) {
        IN_BUND_EVAL.with(|c| c.set(self.prev));
    }
}

use anyhow::{anyhow, Result};
use bundcore::bundcore::Bund;
use parking_lot::RwLock;
use rust_dynamic::value::Value;
use std::sync::OnceLock;

use crate::config::Config;
use crate::store::Store;
use policy::Policy;

/// Process-wide singleton Bund VM. Borrows the bundcore "Adam"
/// terminology — see module docs.
static ADAM: OnceLock<RwLock<Bund>> = OnceLock::new();

/// The project store, set once at startup (either when the TUI
/// opens a project or when the CLI's `bund` subcommand chooses to
/// expose the project). `None` is a valid state: scripts that try
/// to use `ink.*` words against a script-only invocation will see
/// a clean "no project store registered" error.
static ACTIVE_STORE: OnceLock<Store> = OnceLock::new();

/// Project Config, set alongside `ACTIVE_STORE`. Several
/// `Store::*` methods (`create_node`, snapshot semantics)
/// require it for hierarchy validation + artefact path
/// resolution.
static ACTIVE_CONFIG: OnceLock<Config> = OnceLock::new();

/// Sandbox policy to apply when Adam is built. Setters land before
/// the first `eval()` triggers lazy init; once Adam exists, the
/// policy is frozen for the process. `None` (no setter called) ⇒
/// the bundcore vanilla default, which deny destructive categories.
static POLICY: OnceLock<Policy> = OnceLock::new();

/// Initialise the Adam VM exactly once. Idempotent — subsequent
/// calls are no-ops. The order matters:
///
/// 1. `Bund::new()` loads bundcore's vanilla stdlib (arithmetic,
///    strings, conditionals, lambdas).
/// 2. `register_ink_stdlib` adds inkhaven's read-only `ink.*` words.
/// 3. `policy::apply_policy` re-registers denied words with a stub.
/// 4. The inline `scripting.bootstrap` HJSON script runs once.
/// 5. Every `NodeKind::Script` in the active store gets eval'd in
///    tree order — that's where most user-authored hook lambdas
///    actually live (P5).
///
/// Steps 4 and 5 are best-effort: a syntax error in a single
/// script logs a WARN and skips that script; the others still
/// run, and Adam still finishes constructing.
pub fn init_adam() -> Result<()> {
    init_adam_with(None).map(|_| ())
}

/// 3.23 (audit P4) — `init_adam` against a hierarchy the caller already
/// holds (the TUI's startup), so the Script-node scan does not reload every
/// node. Returns whether any project Bund code ran (bootstrap or Script
/// nodes) — a caller holding a hierarchy snapshot reloads it only then.
pub fn init_adam_with(hierarchy: Option<&crate::store::hierarchy::Hierarchy>) -> Result<bool> {
    if ADAM.get().is_some() {
        return Ok(false);
    }
    // 3.22 — the bootstrap and the Script nodes run before `ADAM` is set. A
    // store mutation inside them (`ink.tree.add` with `store_write` enabled)
    // fired a hook, which found no Adam yet and called `init_adam` again:
    // unbounded recursion, a new VM and a new node per level, until the stack
    // overflowed at project open. Marking this thread "in eval" makes those
    // hooks short-circuit exactly as they do for an interactive script.
    let _initialising = EvalGuard::enter();
    let mut ran_project_code = false;
    let mut bund = Bund::new();
    stdlib::register_ink_stdlib(&mut bund.vm)
        .map_err(|e| anyhow!("register ink stdlib: {e}"))?;
    // 3.27 (audit P11) — loops and registered words under the time budget
    // and the recursion bound, before any project code can run.
    budget::install(&mut bund.vm).map_err(|e| anyhow!("install script budget: {e}"))?;
    let p = POLICY.get().cloned().unwrap_or_default();
    // The bootstrap and each Script node below run under their own eval
    // budget: a slow early script does not use up a later one's time (audit
    // 3.27 C32).
    if !p.is_open() {
        policy::apply_policy(&mut bund.vm, &p)
            .map_err(|e| anyhow!("apply policy: {e}"))?;
    }
    if !p.bootstrap.trim().is_empty() {
        // The bootstrap string is deserialized from the project's `inkhaven.hjson`,
        // so a copied/untrusted project could inject code that runs at open. Gate
        // it behind the SAME trust decision as store `Script` nodes — do not run
        // it under `deny` / pending-opt-in. (No active store = no project context
        // to distrust, e.g. a headless default eval.)
        let allowed = match active_store() {
            Some(store) => {
                matches!(trust_decision(&p, store.project_root()), TrustOutcome::Trusted)
            }
            None => true,
        };
        if allowed {
            ran_project_code = true;
            let _budget = budget::Budget::start_ms(p.eval_timeout_ms);
            if let Err(e) = bund.eval(p.bootstrap.clone()) {
                tracing::warn!(
                    target: "inkhaven::scripting",
                    "bootstrap script failed: {}",
                    e
                );
            }
        } else {
            tracing::warn!(
                target: "inkhaven::security",
                "scripting.bootstrap NOT run — trust_decision is not \"trust\". \
                 Run `inkhaven trust --grant` (or set `scripting.trust_decision: \
                 \"trust\"` in ~/.config/inkhaven/config.hjson) if you \
                 authored / audited this project."
            );
        }
    }
    ran_project_code |= load_store_scripts(&mut bund, hierarchy);
    let _ = ADAM.set(RwLock::new(bund));
    Ok(ran_project_code)
}

/// Walk the active store for every `NodeKind::Script` node, read
/// its body, and `bund.eval` it against the supplied VM. Errors
/// per-script are logged and continue; no script can break the
/// rest of init.
///
/// No-ops cleanly when no project store is registered (e.g., a
/// pure `inkhaven bund "40 2 +"` invocation outside any project).
///
/// 1.2.15+ Phase S.6 (H1) — scripts are gated by
/// the project-trust decision (`scripting.
/// trust_decision` + the author's trust store (`inkhaven trust --grant`)
/// file).  Opening an untrusted project no longer
/// silently runs arbitrary Bund code.
/// Returns whether any script was evaluated.
fn load_store_scripts(bund: &mut Bund, snapshot: Option<&crate::store::hierarchy::Hierarchy>) -> bool {
    let Some(store) = active_store() else { return false };
    let loaded;
    let hierarchy: &crate::store::hierarchy::Hierarchy = match snapshot {
        Some(h) => h,
        None => match crate::store::hierarchy::Hierarchy::load(store) {
            Ok(h) => {
                loaded = h;
                &loaded
            }
            Err(e) => {
                tracing::warn!(
                    target: "inkhaven::scripting",
                    "load_store_scripts: hierarchy load failed: {}",
                    e
                );
                return false;
            }
        },
    };
    let script_count = hierarchy
        .iter()
        .filter(|n| n.kind == crate::store::NodeKind::Script)
        .count();
    if script_count == 0 {
        return false;
    }
    let policy = POLICY.get().cloned().unwrap_or_default();
    let decision = trust_decision(&policy, store.project_root());
    match decision {
        TrustOutcome::Deny => {
            tracing::warn!(
                target: "inkhaven::security",
                "{} script(s) NOT auto-loaded — scripting.trust_decision = \"deny\"",
                script_count,
            );
            return false;
        }
        TrustOutcome::PendingOptIn => {
            tracing::warn!(
                target: "inkhaven::security",
                "{} script(s) pending opt-in.  Run `inkhaven trust --grant` \
                 to enable if you authored / audited these scripts.",
                script_count,
            );
            return false;
        }
        TrustOutcome::Trusted => {
            tracing::info!(
                target: "inkhaven::security",
                "{} script(s) trusted — loading.",
                script_count,
            );
        }
    }
    for node in hierarchy.iter() {
        if node.kind != crate::store::NodeKind::Script {
            continue;
        }
        let bytes = match store.get_content(node.id) {
            Ok(Some(b)) => b,
            Ok(None) => continue,
            Err(e) => {
                tracing::warn!(
                    target: "inkhaven::scripting",
                    "script {} read failed: {}",
                    node.id,
                    e
                );
                continue;
            }
        };
        let body = String::from_utf8_lossy(&bytes).into_owned();
        if body.trim().is_empty() {
            continue;
        }
        let _budget = budget::Budget::start_ms(POLICY.get().map(|p| p.eval_timeout_ms).unwrap_or(DEFAULT_EVAL_TIMEOUT_MS));
        if let Err(e) = bund.eval(body) {
            tracing::warn!(
                target: "inkhaven::scripting",
                "script `{}` ({}) eval failed: {}",
                node.title,
                node.id,
                e
            );
        }
    }
    true
}

/// 1.2.15+ Phase S.6 (H1) — outcome of the
/// trust-decision lookup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TrustOutcome {
    /// Scripts run.
    Trusted,
    /// Scripts do NOT run; user has not opted in.
    PendingOptIn,
    /// Scripts do NOT run; HJSON explicitly denies.
    Deny,
}

/// 3.23 (audit S2) — the one-line form of [`trust_decision`] for callers that
/// hold a project root and want "may project-authored Bund run right now?":
/// the active policy's `trust_decision` plus the author's trust store.
/// Used by the editor before it evaluates a `bund:` snippet, whose program
/// comes from the project's `inkhaven.hjson`.
pub(crate) fn scripts_trusted_for(project_root: &std::path::Path) -> bool {
    let policy = POLICY.get().cloned().unwrap_or_default();
    matches!(trust_decision(&policy, project_root), TrustOutcome::Trusted)
}

/// Decide whether to auto-load scripts in this
/// project.  HJSON `trust_decision` is the
/// override; absent or `"ask"` falls back to the
/// author's trust store (`crate::project_trust`).
pub(crate) fn trust_decision(policy: &Policy, project_root: &std::path::Path) -> TrustOutcome {
    match policy.trust_decision.trim().to_lowercase().as_str() {
        "trust" => TrustOutcome::Trusted,
        "deny" => TrustOutcome::Deny,
        // `"ask"` and any unrecognised value fall
        // back to the file marker.  Unknown values
        // are logged but don't fail open — we
        // treat them as the safe default.
        other => {
            if !other.is_empty() && other != "ask" {
                tracing::warn!(
                    target: "inkhaven::security",
                    "unknown scripting.trust_decision `{other}` — treating as `ask`",
                );
            }
            if read_trust_file(project_root) {
                TrustOutcome::Trusted
            } else {
                TrustOutcome::PendingOptIn
            }
        }
    }
}

/// Ask the author's trust store (3.26 S1; was `<project>/.inkhaven/trust`).  Returns true
/// only for a project the author granted; anything shipped inside the
/// project is ignored.
fn read_trust_file(project_root: &std::path::Path) -> bool {
    // One reader: the same answer also lifts the config trust boundary.
    crate::project_trust::is_trusted(project_root)
}

#[cfg(test)]
mod eval_tests {
    /// 3.22 — a value left on the workbench by one eval must not feed the
    /// next: `+` on a drained stack underflows instead of adding to a
    /// stale operand (which is how `"title" ink.tree.rename` once renamed
    /// whatever path an earlier eval had left behind).
    #[test]
    fn each_eval_starts_with_an_empty_workbench() {
        let first = super::eval("1 2").expect("eval");
        assert_eq!(super::format_value(&first.top.expect("top")), "2");
        assert!(super::eval("+").is_err(), "a leftover `1` must not be consumed");
        // A failed script leaves nothing behind either.
        let _ = super::eval("40 2 no_such_word_at_all");
        assert!(super::eval("+").is_err());
    }
}

#[cfg(test)]
mod trust_tests {
    use super::*;

    fn temp_dir(label: &str) -> std::path::PathBuf {
        let p = std::env::temp_dir().join(format!(
            "inkhaven-trust-{}-{}",
            label,
            std::process::id()
        ));
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn explicit_trust_in_hjson_bypasses_file() {
        let dir = temp_dir("explicit-trust");
        let policy = Policy {
            trust_decision: "trust".into(),
            ..Policy::default()
        };
        assert_eq!(trust_decision(&policy, &dir), TrustOutcome::Trusted);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn explicit_deny_in_hjson_overrides_file() {
        let dir = temp_dir("explicit-deny");
        // Even with the trust file present, deny wins.
        crate::project_trust::grant(&dir).unwrap();
        let policy = Policy {
            trust_decision: "deny".into(),
            ..Policy::default()
        };
        assert_eq!(trust_decision(&policy, &dir), TrustOutcome::Deny);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ask_without_trust_file_is_pending_opt_in() {
        let dir = temp_dir("ask-no-file");
        let policy = Policy::default(); // trust_decision = "ask"
        assert_eq!(
            trust_decision(&policy, &dir),
            TrustOutcome::PendingOptIn
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ask_with_trust_file_marker_is_trusted() {
        let dir = temp_dir("ask-with-marker");
        crate::project_trust::grant(&dir).unwrap();
        let policy = Policy::default();
        assert_eq!(trust_decision(&policy, &dir), TrustOutcome::Trusted);
        crate::project_trust::revoke(&dir).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn in_project_marker_does_not_grant_trust() {
        // 3.26 (audit S1): a marker shipped inside the project is not trust.
        let dir = temp_dir("no-marker");
        std::fs::create_dir_all(dir.join(".inkhaven")).unwrap();
        std::fs::write(dir.join(".inkhaven/trust"), b"trust\n").unwrap();
        let policy = Policy::default();
        assert_eq!(
            trust_decision(&policy, &dir),
            TrustOutcome::PendingOptIn
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unrecognised_trust_decision_falls_back_to_ask() {
        let dir = temp_dir("unknown");
        let policy = Policy {
            trust_decision: "yes-please-i-trust-everything".into(),
            ..Policy::default()
        };
        assert_eq!(
            trust_decision(&policy, &dir),
            TrustOutcome::PendingOptIn
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Empty the current data stack and nothing else (3.22). See `eval`.
pub(crate) fn drain_current_stack(vm: &mut rust_multistackvm::multistackvm::VM) {
    let mut budget = 100_000usize;
    while vm.stack.pull().is_some() && budget > 0 {
        budget -= 1;
    }
}

/// 3.22 — is a lambda named `name` registered? Takes only the read lock, so
/// `hooks::fire` can answer "nothing to run" without the write lock it would
/// otherwise take — and deadlock on — when the hook fires from inside a
/// key-bound lambda that is already holding it.
pub(crate) fn hook_defined(name: &str) -> bool {
    ADAM.get().is_some_and(|a| a.read().vm.lambdas.contains_key(name))
}

/// Run `f` with a mutable reference to Adam. Returns `None` when
/// Adam hasn't been built yet — callers handle that as "no script
/// runtime available, skip". Used internally by `hooks::fire`.
pub(crate) fn with_adam<F, R>(f: F) -> Option<R>
where
    F: FnOnce(&mut Bund) -> R,
{
    let adam = ADAM.get()?;
    let mut guard = adam.write();
    Some(f(&mut guard))
}

/// Install the sandbox policy. Must be called BEFORE the first
/// `eval()` — otherwise Adam is already constructed under the
/// default policy and the call is a no-op. Idempotent in practice
/// (single-project-per-process).
pub fn set_policy(policy: Policy) {
    let _ = POLICY.set(policy);
}

/// 1.2.15+ Phase S.6 — read access to the active
/// policy for runtime gates (e.g. the `ink.fs.*`
/// sandbox check).  Returns `None` when no policy
/// has been installed yet (CLI flows that don't
/// run the TUI startup).
pub fn active_policy() -> Option<&'static Policy> {
    POLICY.get()
}

/// Install the project store into the global slot. Called by the
/// TUI startup path and by the CLI when a subcommand wants its
/// Bund expressions to see the project. Idempotent in practice —
/// subsequent calls silently no-op (single-project-per-process).
pub fn register_active_store(store: Store) {
    let _ = ACTIVE_STORE.set(store);
}

/// Read access to the active project config. Used by `ink.tree.*`
/// write words that need `cfg` for hierarchy validation.
pub fn active_config() -> Option<&'static Config> {
    ACTIVE_CONFIG.get()
}

/// Install the project config into the global slot. Called from
/// `Store::open` via `configure`.
pub fn register_active_config(cfg: Config) {
    let _ = ACTIVE_CONFIG.set(cfg);
}

/// One-shot helper called from `Store::open` so every code path
/// that opens a project — TUI, `inkhaven bund`, `inkhaven add`,
/// `inkhaven reindex`, etc. — automatically arms the scripting
/// layer. Installs policy + store + config together.
///
/// All three inner calls are idempotent (single-project-per-
/// process), so a second open against the same project is harmless.
pub fn configure(policy: Policy, store: Store, cfg: Config) {
    set_policy(policy);
    register_active_store(store);
    register_active_config(cfg);
}

/// Read access to the active store, used by `ink.*` word handlers.
/// `None` means no project has been opened in this process.
pub fn active_store() -> Option<&'static Store> {
    ACTIVE_STORE.get()
}

/// Has the Adam VM been built in this process?
pub fn adam_initialised() -> bool {
    ADAM.get().is_some()
}

/// 3.18 LI-1 — could a hook lambda possibly be defined right now?
///
/// `hooks::fire` used to call [`init_adam`] unconditionally, which
/// built the whole VM, applied the policy (and, before LI-1, logged
/// ninety WARN lines) and scanned the store for scripts — all to
/// discover, in a project with no scripts, that no lambda exists.
/// This predicate answers that question without building anything:
///
/// - the VM already exists → `true` (a lambda may have been
///   defined interactively);
/// - `scripting.bootstrap` is configured → `true`;
/// - the active store holds at least one `Script` node → `true`
///   (whether it is *trusted* is still decided inside `init_adam`,
///   so the pending-opt-in / deny notices are unchanged);
/// - no store, or a store without scripts → `false`.
///
/// A store error counts as "present" so the hook path degrades to
/// its pre-LI-1 behaviour rather than silently dropping hooks.
pub fn scripting_present() -> bool {
    if adam_initialised() {
        return true;
    }
    let bootstrap_configured = POLICY
        .get()
        .map(|p| !p.bootstrap.trim().is_empty())
        .unwrap_or(false);
    let script_count = active_store()
        .map(|s| s.count_nodes_of_kind(crate::store::NodeKind::Script).map_err(|e| e.to_string()));
    scripting_present_with(bootstrap_configured, script_count)
}

/// The decision behind [`scripting_present`], separated from the
/// process globals so it can be unit-tested.
fn scripting_present_with(
    bootstrap_configured: bool,
    script_count: Option<std::result::Result<usize, String>>,
) -> bool {
    if bootstrap_configured {
        return true;
    }
    match script_count {
        None => false,
        Some(Ok(n)) => n > 0,
        Some(Err(e)) => {
            tracing::debug!(
                target: "inkhaven::scripting",
                "script count failed ({e}); building the VM to be safe"
            );
            true
        }
    }
}

/// Result of an `eval` call: any text written to bundcore's
/// (overridden) `print` / `println` stream, plus whatever value
/// remained on the top of the workbench when the script finished.
///
/// Both fields are optional in spirit:
///   * `stdout` is "" when nothing printed
///   * `top` is `None` when the stack was empty after the script
///
/// Callers decide how to surface them — CLI bund prints stdout to
/// the real terminal and then the top; TUI Ctrl+Z E concatenates
/// them on the status bar.
#[derive(Debug, Default)]
pub struct EvalOutput {
    pub stdout: String,
    pub top: Option<Value>,
}

/// Defaults for `scripting.eval_timeout_ms` / `scripting.hook_timeout_ms`.
pub const DEFAULT_EVAL_TIMEOUT_MS: u64 = 60_000;
pub const DEFAULT_HOOK_TIMEOUT_MS: u64 = 5_000;

/// Parse + evaluate `code` against Adam. Returns an `EvalOutput`
/// containing the captured print buffer and the top of the
/// workbench. Auto-initialises Adam on the first call.
pub fn eval(code: &str) -> Result<EvalOutput> {
    init_adam()?;
    let adam = ADAM.get().ok_or_else(|| anyhow!("Adam VM missing after init"))?;
    let _ = stdlib::io::drain_print_buffer();
    // Mark this thread as "inside eval" so hook fires that
    // originate from Store mutations the script triggers (via
    // `ink.tree.*`, `ink.paragraph.*`, etc.) short-circuit
    // instead of re-entering the write lock we're about to take.
    let _eval_guard = EvalGuard::enter();
    let mut guard = adam.write();
    // 3.27 (audit P11) — a runaway loop or recursion stops with an error.
    // Started once the lock is held: waiting for it is not the script's time
    // (audit 3.27 C32).
    let _budget = budget::Budget::start_ms(POLICY.get().map(|p| p.eval_timeout_ms).unwrap_or(DEFAULT_EVAL_TIMEOUT_MS));
    // `map(|_| ())` drops the VM borrow the Ok value carries.
    // 3.26 (audit P11) — isolate a panic in a word, as hooks do: an
    // interactive eval must not take the editor down with it.
    let bund_ref = &mut *guard;
    let evaluated = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        crate::crash::suppress_panic_report(|| bund_ref.eval(code).map(|_| ()).map_err(|e| e.to_string()))
    })) {
        Ok(Ok(())) => Ok(()),
        // A budget stop: its one line, not the VM's per-level error chain.
        Ok(Err(e)) => Err(anyhow!("bund eval failed: {}", budget::take_stop_reason().map(str::to_string).unwrap_or(e))),
        Err(_) => Err(anyhow!("bund eval panicked (isolated; the editor keeps running)")),
    };
    let top = guard.vm.stack.pull();
    // 3.22 — nothing survives an eval. A value left over from an earlier
    // Ctrl+Z E (or from a failed script) used to be consumed by the next
    // under-supplied word: `"New title" ink.tree.rename` renamed whatever
    // path was still on the workbench instead of failing with underflow.
    // Pull from the current stack only: `TS::clear()` rebuilds the whole
    // multistack and, since variables are namespaced by stack name, that
    // forgets every `var` the bootstrap registered.
    drain_current_stack(&mut guard.vm);
    drop(guard);
    let stdout = stdlib::io::drain_print_buffer();
    evaluated?;
    Ok(EvalOutput { stdout, top })
}

/// Render a `rust_dynamic::Value` as a human-readable string. Used
/// by the CLI subcommand and (eventually) the TUI command output.
///
/// Strategy: scalar variants (string/int/float/bool) render as
/// their bare value so `inkhaven bund "40 2 +"` prints `42` rather
/// than `Value { … }`. Compound variants (list, map) go through
/// rust_dynamic's `cast_value_to_json` and get pretty-printed —
/// suitable for piping into `jq` or eyeballing the structure.
/// R4-D — drain the World-fact paths read during the most recent `eval` (path,
/// rendered value). `/calc` uses this for the source echo + `world:<path>`
/// provenance on a derived `/fact`.
pub fn take_world_reads() -> Vec<(String, String)> {
    stdlib::calc::take_world_reads()
}

pub fn format_value(v: &Value) -> String {
    if let Ok(s) = v.clone().cast_string() {
        return s;
    }
    if let Ok(i) = v.clone().cast_int() {
        return i.to_string();
    }
    if let Ok(f) = v.clone().cast_float() {
        return f.to_string();
    }
    if let Ok(b) = v.clone().cast_bool() {
        return b.to_string();
    }
    let j = value_to_json(v);
    serde_json::to_string_pretty(&j).unwrap_or_else(|_| j.to_string())
}

/// Recursive `Value` → `serde_json::Value` converter that fills the
/// gap in `rust_dynamic::Value::cast_value_to_json`: the upstream
/// helper doesn't handle the STRING variant (it errors at the
/// `_ =>` arm), so a list-of-maps-of-strings — which is exactly
/// what every `ink.*` word returns — comes out as Debug noise.
/// This walks the value ourselves and falls through to a debug
/// stringification only for variants we don't recognise.
pub(crate) fn value_to_json(v: &Value) -> serde_json::Value {
    if let Ok(s) = v.clone().cast_string() {
        return serde_json::Value::String(s);
    }
    if let Ok(i) = v.clone().cast_int() {
        return serde_json::Value::from(i);
    }
    if let Ok(f) = v.clone().cast_float() {
        return serde_json::Value::from(f);
    }
    if let Ok(b) = v.clone().cast_bool() {
        return serde_json::Value::Bool(b);
    }
    if let Ok(list) = v.clone().cast_list() {
        return serde_json::Value::Array(list.iter().map(value_to_json).collect());
    }
    if let Ok(dict) = v.clone().cast_dict() {
        let mut m = serde_json::Map::new();
        for (k, val) in dict.iter() {
            m.insert(k.clone(), value_to_json(val));
        }
        return serde_json::Value::Object(m);
    }
    // Last resort: NONE, NODATA, unrecognised variants.
    serde_json::Value::Null
}

#[cfg(test)]
mod presence_tests {
    use super::scripting_present_with;

    /// 3.18 LI-1 — the hook path builds the VM only when something
    /// could have defined a lambda: a bootstrap script or a Script node.
    #[test]
    fn no_store_and_no_bootstrap_means_nothing_to_fire() {
        assert!(!scripting_present_with(false, None));
    }

    #[test]
    fn a_store_without_scripts_means_nothing_to_fire() {
        assert!(!scripting_present_with(false, Some(Ok(0))));
    }

    #[test]
    fn a_single_script_node_is_enough() {
        assert!(scripting_present_with(false, Some(Ok(1))));
    }

    #[test]
    fn bootstrap_wins_even_without_a_store() {
        assert!(scripting_present_with(true, None));
        assert!(scripting_present_with(true, Some(Ok(0))));
    }

    #[test]
    fn a_store_error_falls_back_to_building_the_vm() {
        assert!(scripting_present_with(false, Some(Err("duckdb: locked".into()))));
    }
}
