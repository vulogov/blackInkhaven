//! 3.27 (audit P11) — a time budget and a recursion bound for Bund scripts.
//!
//! The VM (`rust_multistackvm`, pinned) has no step hook, so a runaway
//! `true { true } while` in `hook.on_save` froze the editor, and a word that
//! calls itself (`"f" { f } register f`) overflowed the native stack: an
//! uncatchable abort that took the TUI down with the terminal still raw.
//!
//! Two interceptions close both without copying the VM's loop code:
//!
//! * **Loops.** `while`, `do`, `for`, `loop`, `*loop`, `times` (and their
//!   workbench `.` forms) are re-registered. Each wrapper takes the loop's
//!   lambda, prepends a call to [`TICK`] and hands the wrapped lambda to the
//!   VM's own implementation, so every iteration checks the deadline.
//! * **Words.** `register` wraps a registered lambda's body in
//!   [`ENTER`] … [`LEAVE`], which check the deadline and the native stack left
//!   on the thread. With less than [`STACK_RESERVE`] left (or past
//!   [`MAX_DEPTH`]) the call fails with an ordinary error instead of an
//!   overflow.
//!
//! * **Lambdas run without a name.** `execute` / `execute.` (and `!`, `if`,
//!   which go through it), the four `ifthenelse` forms and `object` (a class
//!   constructor) are wrapped in Rust: depth, native stack and deadline are
//!   checked around the VM's own word, so `"f" var? execute` recursion and
//!   class-method recursion stop like a registered word does.
//!
//! The wrappers call the checks as `$budget.*`: a `$` name goes straight to
//! the inline word, past aliases and registered lambdas, so a script cannot
//! shadow them (audit 3.27 S2); `register` / `alias` also refuse a `budget.`
//! name. A script can still call `$budget.leave` itself, which lowers only the
//! [`MAX_DEPTH`] backstop: the native-stack check is the guard that holds.
//!
//! The deadline is per thread and set by [`Budget::start`] around an
//! interactive eval or a hook fire (`scripting.eval_timeout_ms`,
//! `scripting.hook_timeout_ms`; `0` = no deadline). The depth bound always
//! applies. An error unwinds the whole eval, so the depth counter is reset
//! each time a budget starts.

use std::cell::Cell;
use std::time::{Duration, Instant};

use easy_error::Error;
use rust_dynamic::types::{LAMBDA, Val};
use rust_dynamic::value::Value;
use rust_multistackvm::multistackvm::VM;
use rust_multistackvm::stdlib::lambdas::registry as lambdas;
use rust_multistackvm::stdlib::logic::{do_fun, for_fun, loop_fun, times_fun, while_fun};

/// Internal words the wrappers call. Not `ink.*`: they are plumbing, not API.
pub const TICK: &str = "budget.tick";
pub const ENTER: &str = "budget.enter";
pub const LEAVE: &str = "budget.leave";

/// How a wrapped lambda calls a check: `$` bypasses alias and lambda lookup.
fn direct(name: &str) -> String {
    format!("${name}")
}

/// A name a script may not register or alias: the budget's own words.
fn reserved(name: &str) -> bool {
    name.trim_start_matches('$').starts_with("budget.")
}

/// How deeply registered words may nest: a logical backstop far beyond any
/// real script. The real guard is [`STACK_RESERVE`]: how much native stack a
/// level costs depends on what the word does (recursing through `if` costs
/// several times a bare call), so no fixed depth is safe on every thread.
pub const MAX_DEPTH: usize = 2_000;

/// Refuse to enter another word or loop pass when less than this much native
/// stack is left on the thread (`stacker::remaining_stack`; on a platform
/// where it is unknown only [`MAX_DEPTH`] applies).
pub const STACK_RESERVE: usize = 256 * 1024;

thread_local! {
    static DEADLINE: Cell<Option<Instant>> = const { Cell::new(None) };
    static DEPTH: Cell<usize> = const { Cell::new(0) };
    /// Why the budget stopped the script, if it did. The VM wraps an error once
    /// per nested lambda, so the message that reaches the caller after a deep
    /// recursion is hundreds of KB; [`take_stop_reason`] gives the one line.
    static STOPPED: Cell<Option<&'static str>> = const { Cell::new(None) };
}

const TIME_MSG: &str =
    "script exceeded its time budget (scripting.eval_timeout_ms / scripting.hook_timeout_ms) — stopped";
const DEPTH_MSG: &str = "script recursion too deep — stopped";

fn stop(msg: &'static str) -> Error {
    STOPPED.with(|s| s.set(Some(msg)));
    easy_error::err_msg(msg)
}

/// The budget's own message when it stopped the last script on this thread
/// (and clears it). Callers use it in place of the VM's nested error chain.
pub fn take_stop_reason() -> Option<&'static str> {
    STOPPED.with(|s| s.take())
}

/// A running budget; restores the previous deadline when dropped.
pub struct Budget {
    prev: Option<Instant>,
}

impl Budget {
    /// Start a budget of `limit` on this thread (`None` = no deadline) and reset
    /// the depth counter.
    pub fn start(limit: Option<Duration>) -> Self {
        let prev = DEADLINE.with(|d| d.replace(limit.map(|l| Instant::now() + l)));
        DEPTH.with(|d| d.set(0));
        STOPPED.with(|s| s.set(None));
        Budget { prev }
    }

    /// `ms` from config: `0` means no deadline.
    pub fn start_ms(ms: u64) -> Self {
        Self::start((ms > 0).then(|| Duration::from_millis(ms)))
    }
}

impl Drop for Budget {
    fn drop(&mut self) {
        DEADLINE.with(|d| d.set(self.prev));
        DEPTH.with(|d| d.set(0));
    }
}

fn check_stack() -> Result<(), Error> {
    if let Some(left) = stacker::remaining_stack() {
        if left < STACK_RESERVE {
            return Err(stop(DEPTH_MSG));
        }
    }
    Ok(())
}

fn check_deadline() -> Result<(), Error> {
    if let Some(at) = DEADLINE.with(|d| d.get()) {
        if Instant::now() >= at {
            return Err(stop(TIME_MSG));
        }
    }
    Ok(())
}

fn tick(vm: &mut VM) -> Result<&mut VM, Error> {
    check_stack()?;
    check_deadline()?;
    Ok(vm)
}

fn enter_checks() -> Result<(), Error> {
    let depth = DEPTH.with(|d| d.get()) + 1;
    if depth > MAX_DEPTH {
        return Err(stop(DEPTH_MSG));
    }
    check_stack()?;
    DEPTH.with(|d| d.set(depth));
    check_deadline()
}

fn leave_depth() {
    DEPTH.with(|d| d.set(d.get().saturating_sub(1)));
}

fn enter(vm: &mut VM) -> Result<&mut VM, Error> {
    enter_checks()?;
    Ok(vm)
}

fn leave(vm: &mut VM) -> Result<&mut VM, Error> {
    leave_depth();
    Ok(vm)
}

/// Run a VM word inside one level of the budget (depth, stack, deadline),
/// checked in Rust so no script name can stand in for the check.
fn guarded<'a>(vm: &'a mut VM, orig: rust_multistackvm::multistackvm::VMInlineFn) -> Result<&'a mut VM, Error> {
    enter_checks()?;
    let r = orig(vm);
    leave_depth();
    r
}

macro_rules! guarded {
    ($name:ident, $orig:path) => {
        fn $name(vm: &mut VM) -> Result<&mut VM, Error> {
            guarded(vm, $orig)
        }
    };
}

use rust_multistackvm::stdlib::{bund_object, execute as exec_fun, logic::ifthenelse_fun};
guarded!(g_execute, exec_fun::stdlib_execute_inline);
guarded!(g_execute_wb, exec_fun::stdlib_execute_from_workbench_inline);
guarded!(g_ite, ifthenelse_fun::stdlib_logic_ifthenelse);
guarded!(g_ite_wb, ifthenelse_fun::stdlib_logic_ifthenelse_in_workbench);
guarded!(g_nite, ifthenelse_fun::stdlib_logic_ifthenelse_false);
guarded!(g_nite_wb, ifthenelse_fun::stdlib_logic_ifthenelse_in_workbench_false);
guarded!(g_object, bund_object::stdlib_object_inline);

/// `lambda` with `pre` prepended and `post` appended to its body; anything that
/// is not a lambda comes back unchanged (the VM's word reports the type error).
fn wrap(lambda: Value, pre: &str, post: Option<&str>) -> Value {
    if !lambda.is_type(LAMBDA) {
        return lambda;
    }
    let Ok(body) = lambda.cast_lambda() else { return lambda };
    let mut v = Vec::with_capacity(body.len() + 2);
    v.push(Value::call(direct(pre), Vec::new()));
    v.extend(body);
    if let Some(post) = post {
        v.push(Value::call(direct(post), Vec::new()));
    }
    let mut out = lambda;
    out.data = Val::Lambda(v);
    out
}

/// Wrap the lambda on top of the stack with a deadline tick.
fn tick_top_of_stack(vm: &mut VM) {
    if let Some(l) = vm.stack.pull() {
        vm.stack.push(wrap(l, TICK, None));
    }
}

/// Wrap the lambda on top of the workbench with a deadline tick.
fn tick_top_of_workbench(vm: &mut VM) {
    if let Some(l) = vm.stack.pull_from_workbench() {
        vm.stack.push_to_workbench(wrap(l, TICK, None));
    }
}

macro_rules! ticked {
    ($name:ident, $orig:path, $where:ident) => {
        fn $name(vm: &mut VM) -> Result<&mut VM, Error> {
            $where(vm);
            $orig(vm)
        }
    };
}

// Where each VM word takes its lambda from (read off rust_multistackvm 0.38.0):
// `do.` from the workbench, every other form from the stack.
ticked!(b_while, while_fun::stdlib_logic_while, tick_top_of_stack);
ticked!(b_while_wb, while_fun::stdlib_logic_while_in_workbench, tick_top_of_stack);
ticked!(b_do, do_fun::stdlib_logic_do, tick_top_of_stack);
ticked!(b_do_wb, do_fun::stdlib_logic_do_in_workbench, tick_top_of_workbench);
ticked!(b_for, for_fun::stdlib_logic_for, tick_top_of_stack);
ticked!(b_for_wb, for_fun::stdlib_logic_for_in_workbench, tick_top_of_stack);
ticked!(b_loop, loop_fun::stdlib_logic_loop, tick_top_of_stack);
ticked!(b_loop_wb, loop_fun::stdlib_logic_loop_in_workbench, tick_top_of_stack);
ticked!(b_sloop, loop_fun::stdlib_logic_loop_over_stack, tick_top_of_stack);
ticked!(b_sloop_wb, loop_fun::stdlib_logic_loop_over_workbench, tick_top_of_stack);
ticked!(b_times, times_fun::stdlib_logic_times, tick_top_of_stack);
ticked!(b_times_wb, times_fun::stdlib_logic_times_from_workbench, tick_top_of_stack);

/// `register` with the body wrapped in enter / leave (classes pass through).
fn b_register(vm: &mut VM) -> Result<&mut VM, Error> {
    if let Some(l) = vm.stack.pull() {
        if let Some(name) = vm.stack.peek().and_then(|n| n.cast_string().ok()) {
            if reserved(&name) {
                return Err(easy_error::err_msg(format!("register: `{name}` is reserved for the script budget")));
            }
        }
        vm.stack.push(wrap(l, ENTER, Some(LEAVE)));
    }
    lambdas::stdlib_lambda_register(vm)
}

/// `alias` refusing to alias a budget word (either side).
fn b_alias(vm: &mut VM) -> Result<&mut VM, Error> {
    let alias = vm.stack.peek().and_then(|n| n.cast_string().ok());
    if let Some(a) = alias.filter(|a| reserved(a)) {
        return Err(easy_error::err_msg(format!("alias: `{a}` is reserved for the script budget")));
    }
    rust_multistackvm::stdlib::alias::stdlib_alias_inline(vm)
}

/// Install the budgeted words over the VM's own. Call after the VM's stdlib is
/// registered and before any project code runs.
pub fn install(vm: &mut VM) -> Result<(), Error> {
    vm.register_inline(TICK.to_string(), tick)?;
    vm.register_inline(ENTER.to_string(), enter)?;
    vm.register_inline(LEAVE.to_string(), leave)?;
    let words: [(&str, rust_multistackvm::multistackvm::VMInlineFn); 21] = [
        ("while", b_while),
        ("while.", b_while_wb),
        ("do", b_do),
        ("do.", b_do_wb),
        ("for", b_for),
        ("for.", b_for_wb),
        ("loop", b_loop),
        ("loop.", b_loop_wb),
        ("*loop", b_sloop),
        ("*loop.", b_sloop_wb),
        ("times", b_times),
        ("times.", b_times_wb),
        ("register", b_register),
        ("alias", b_alias),
        ("execute", g_execute),
        ("execute.", g_execute_wb),
        ("ifthenelse", g_ite),
        ("ifthenelse.", g_ite_wb),
        ("notifthenelse", g_nite),
        ("notifthenelse.", g_nite_wb),
        ("object", g_object),
    ];
    for (name, f) in words {
        vm.register_inline(name.to_string(), f)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use bundcore::bundcore::Bund;

    fn vm() -> Bund {
        let mut b = Bund::new();
        install(&mut b.vm).unwrap();
        b
    }

    fn top_int(b: &mut Bund) -> i64 {
        b.vm.stack.pull().expect("a value on the stack").cast_int().expect("an int")
    }

    /// Debug-build frames are large; run on a 2 MiB stack (a spawned thread's
    /// default) so the depth bound is proven to fire before an overflow.
    fn on_small_stack(f: impl FnOnce() + Send + 'static) {
        std::thread::Builder::new().stack_size(2 * 1024 * 1024).spawn(f).unwrap().join().unwrap();
    }

    #[test]
    fn bounded_loops_and_words_behave_as_before() {
        let mut b = vm();
        let _budget = Budget::start(Some(Duration::from_secs(10)));
        b.eval("0 5 { + } times").unwrap();
        assert_eq!(top_int(&mut b), 10, "times sums 0..5");
        b.eval("\"square\" { dup * } register 7 square").unwrap();
        assert_eq!(top_int(&mut b), 49);
        assert_eq!(DEPTH.with(|d| d.get()), 0, "enter / leave balance");
    }

    #[test]
    fn a_runaway_while_stops_at_the_deadline() {
        let mut b = vm();
        let _budget = Budget::start(Some(Duration::from_millis(200)));
        let t = Instant::now();
        let e = b.eval("true { true } while").map(|_| ()).unwrap_err().to_string();
        assert!(e.contains("time budget"), "{e}");
        assert!(t.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn a_runaway_do_and_a_huge_times_stop_too() {
        let mut b = vm();
        let _budget = Budget::start(Some(Duration::from_millis(200)));
        let e = b.eval("1 { 1 } do").map(|_| ()).unwrap_err().to_string();
        assert!(e.contains("time budget"), "{e}");
        let mut b = vm();
        let _budget = Budget::start(Some(Duration::from_millis(200)));
        let e = b.eval("1000000000000 { drop } times").map(|_| ()).unwrap_err().to_string();
        assert!(e.contains("time budget"), "{e}");
    }

    #[test]
    fn unbounded_recursion_is_an_error_not_a_stack_overflow() {
        on_small_stack(|| {
            let mut b = vm();
            {
                let _budget = Budget::start(None);
                let e = b.eval("\"f\" { f } register f").map(|_| ()).unwrap_err().to_string();
                assert!(e.contains("recursion too deep"), "{e}");
            }
            assert_eq!(DEPTH.with(|d| d.get()), 0, "reset when the budget ends");
            // The next eval starts from zero: the word still works when bounded.
            let _budget = Budget::start(None);
            b.eval("\"g\" { 1 + } register 1 g").unwrap();
            assert_eq!(top_int(&mut b), 2);
        });
    }

    #[test]
    fn unbounded_recursion_through_if_is_an_error_on_a_small_stack() {
        // Each level here costs several times a bare call: a depth count
        // alone let this overflow; the remaining-stack check stops it.
        on_small_stack(|| {
            let mut b = vm();
            let _budget = Budget::start(None);
            let e = b.eval("\"f\" { true { f } if } register f").map(|_| ()).unwrap_err().to_string();
            assert!(e.contains("recursion too deep"), "{e}");
            assert_eq!(take_stop_reason(), Some(DEPTH_MSG), "the one-line reason");
            assert_eq!(take_stop_reason(), None, "taken once");
        });
    }

    #[test]
    fn bounded_recursion_completes_on_a_small_stack() {
        on_small_stack(|| {
            let mut b = vm();
            let _budget = Budget::start(None);
            let n = 40;
            // `dup 0 <` is "0 < n" (the VM compares the top against the one
            // below): it recurses n times, ~17 KiB of a debug build's stack each.
            b.eval(format!("\"f\" {{ dup 0 < {{ -1 + f }} if }} register {n} f")).unwrap();
            assert_eq!(top_int(&mut b), 0);
        });
    }

    #[test]
    fn a_script_cannot_shadow_the_budget_words() {
        // Audit 3.27 S2: registering or aliasing a budget word is refused, and
        // the wrappers call `$budget.*`, which no lambda can stand in for.
        let mut b = vm();
        let _budget = Budget::start(Some(Duration::from_millis(200)));
        let e = b.eval("\"budget.tick\" { 1 } register").map(|_| ()).unwrap_err().to_string();
        assert!(e.contains("reserved"), "{e}");
        let e = b.eval("\"nop\" \"budget.enter\" alias").map(|_| ()).unwrap_err().to_string();
        assert!(e.contains("reserved"), "{e}");
        let e = b.eval("true { true } while").map(|_| ()).unwrap_err().to_string();
        assert!(e.contains("time budget"), "{e}");
    }

    #[test]
    fn recursion_through_execute_is_an_error_not_a_stack_overflow() {
        // Audit 3.27 S3: a lambda held in a var and run with `execute` never
        // passes `register`; the Rust-side guard on `execute` bounds it.
        on_small_stack(|| {
            let mut b = vm();
            let _budget = Budget::start(None);
            let e = b
                .eval("\"f\" { \"f\" var? execute } var \"f\" var? execute")
                .map(|_| ())
                .unwrap_err()
                .to_string();
            assert!(e.contains("recursion too deep"), "{e}");
        });
    }

    #[test]
    fn no_budget_means_no_deadline() {
        let _budget = Budget::start_ms(0);
        assert!(check_deadline().is_ok());
    }
}
