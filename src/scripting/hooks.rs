//! Bund hook dispatch.
//!
//! Every `Store` mutation that has a corresponding well-known hook
//! name (`hook.on_save`, `hook.on_rename`, …) calls [`fire`] after
//! the mutation succeeds. If the user has defined a Bund lambda
//! with that name (via the bootstrap script in `inkhaven.hjson`),
//! we push the supplied args onto the workbench and run it.
//!
//! ## Failure model
//!
//! Hooks must not break the editor. Every failure path is logged
//! at WARN and swallowed — a misbehaving hook never aborts a save,
//! a rename, or a snapshot. The user sees the log line and the
//! store mutation still completes.
//!
//! ## Recursion guard
//!
//! A hook lambda can in principle invoke an `ink.*` write word in
//! a future phase (P5+), which would re-enter the store mutation
//! that fired the hook — and recurse. We track depth in a
//! thread-local counter and refuse to dispatch past [`MAX_DEPTH`].
//! Today's read-only `ink.*` words can't trigger this, but the
//! guard is forward-looking.
//!
//! ## Single-threaded by design
//!
//! Hooks fire synchronously on the calling thread, which holds
//! Adam's write lock for the duration. That means a slow hook is
//! a slow save — felt by the writer. Backgrounding via an
//! ephemeral worker pool is P6.

use std::cell::Cell;

use rust_dynamic::value::Value;

/// Recursion cap. Picked to be large enough that legitimate
/// nested workflows (a save hook that calls a rename hook that
/// calls a snapshot hook) keep working, small enough that a
/// runaway recursion is bounded in cost.
const MAX_DEPTH: u32 = 4;

thread_local! {
    static DEPTH: Cell<u32> = const { Cell::new(0) };
}

/// Fire `name` against Adam if a lambda with that name is defined.
/// Silent no-op when:
///
/// - Nothing could have defined a lambda: no `scripting.bootstrap`,
///   no `Script` node in the store, and Adam not built yet
///   ([`super::scripting_present`], 3.18 LI-1). The CLI pays no VM
///   build for `language add-word` in a project without scripts.
/// - No lambda named `name` is registered.
/// - The recursion depth cap has been reached.
///
/// `args` are pushed onto the workbench stack **in order** before
/// the lambda runs, so the lambda body sees the first arg at the
/// bottom of its workbench and the last on top. Hooks that need
/// no args pass an empty `Vec`.
pub fn fire(name: &str, args: Vec<Value>) {
    // If we're already inside a `bund::eval` on this thread, the
    // mutation that triggered the hook originated from the script
    // itself. Firing the hook now would re-enter Adam's write
    // lock and deadlock. Skip silently — the script is in
    // explicit control of its own side effects.
    if super::is_in_eval() {
        return;
    }
    let depth = DEPTH.with(|c| c.get());
    if depth >= MAX_DEPTH {
        tracing::warn!(
            target: "inkhaven::scripting::hooks",
            "hook {} skipped: depth {} >= max {}",
            name,
            depth,
            MAX_DEPTH
        );
        return;
    }

    // 3.18 LI-1 — a project with no scripts and no bootstrap has
    // nothing that could answer this hook. Skip before paying for
    // the VM build (stdlib registration, policy, store scan). The
    // TUI still builds Adam eagerly at startup, so this only
    // decides for the CLI and for `Store` writes made before that.
    if !super::scripting_present() {
        return;
    }

    // Lazy init — first hook fire after register_active_store
    // builds Adam, applies policy, evals bootstrap (which is
    // where the user's hook lambdas typically come from).
    if let Err(e) = super::init_adam() {
        tracing::warn!(
            target: "inkhaven::scripting::hooks",
            "hook {} init_adam failed: {}",
            name,
            e
        );
        return;
    }

    // No-op when the user hasn't installed this hook — decided under the
    // read lock (3.22). Taking the write lock first deadlocked the TUI when
    // a store mutation inside a key-bound lambda fired `hook.on_create`.
    if !super::hook_defined(name) {
        return;
    }

    DEPTH.with(|c| c.set(depth + 1));
    // 1.2.6+ — drain anything in the print buffer BEFORE
    // the hook eval so we can attribute output that arrived
    // afterwards to this specific fire.
    let _ = super::stdlib::io::drain_print_buffer();
    // 3.27 (audit P11) — a hook runs on the editor's thread: a runaway loop or
    // recursion in it stops with an error instead of freezing the editor.
    let _budget = super::budget::Budget::start_ms(
        super::POLICY.get().map(|p| p.hook_timeout_ms).unwrap_or(super::DEFAULT_HOOK_TIMEOUT_MS),
    );
    let outcome = super::with_adam(|bund| {
        // 3.22 — a store mutation inside the lambda must not re-enter the
        // write lock we hold: nested hooks are skipped, like from a script.
        let _in_hook = super::EvalGuard::enter();
        for arg in args {
            let _ = bund.vm.stack.push(arg);
        }
        // H5 — a panic inside a user hook (VM stack underflow, an
        // `ink.*` word that panics, arithmetic overflow) must not unwind
        // through the save path and kill the editor. Catch it and
        // convert to the same WARN-and-swallow path as an Err; the
        // suppression flag keeps the crash hook from restoring the
        // terminal for a fault we're recovering. The reborrow + moves
        // let the FnOnce panic-closure take `bund` out of the enclosing
        // FnMut without it escaping.
        let bund_ref = &mut *bund;
        let hook_name = name.to_string();
        let evaluated = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            crate::crash::suppress_panic_report(move || {
                bund_ref.eval(hook_name).map(|_| ()).map_err(|e| e.to_string())
            })
        }));
        // 3.22 — arguments the lambda did not consume (and anything it left
        // behind) must not leak into the next eval or hook.
        super::drain_current_stack(&mut bund.vm);
        match evaluated {
            Ok(Ok(_)) => Ok(()),
            Ok(Err(e)) => Err(anyhow::anyhow!(
                "eval: {}",
                super::budget::take_stop_reason().map(str::to_string).unwrap_or(e)
            )),
            Err(_) => Err(anyhow::anyhow!("hook panicked (isolated)")),
        }
    });
    DEPTH.with(|c| c.set(depth));
    // Surface any print / println output the hook produced.
    // CLI / TUI surfaces don't drain this buffer on their
    // own; without this drain, hook stdout vanishes
    // silently. We route through tracing::info so the
    // output respects RUST_LOG (and in the TUI lands in
    // .inkhaven.log; in the CLI it flushes to stderr).
    let stdout = super::stdlib::io::drain_print_buffer();
    if !stdout.is_empty() {
        for line in stdout.lines() {
            if !line.is_empty() {
                tracing::info!(target: "inkhaven::hook::out", hook = name, "{line}");
            }
        }
    }

    match outcome {
        Some(Ok(())) => {}
        Some(Err(e)) => {
            tracing::warn!(
                target: "inkhaven::scripting::hooks",
                "hook {} failed: {}",
                name,
                e
            );
        }
        None => {
            // Adam wasn't constructed yet — init_adam should have
            // built it above, so this only happens if init_adam
            // succeeded but ADAM didn't get installed (race we
            // can't actually hit with OnceLock). Be safe.
        }
    }
}
