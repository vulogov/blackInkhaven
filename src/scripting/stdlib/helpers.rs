//! Small helpers shared by every `ink.*` word handler. Mirrors the
//! `doc_helpers` pattern from bdslib's `vm/stdlib/db/` tree — pull/
//! push/depth-check/UUID-parse — but bound to anyhow errors and
//! inkhaven's own `Store`.

use anyhow::{anyhow, bail, Result};
use rust_dynamic::value::Value;
use rust_multistackvm::multistackvm::VM;
use uuid::Uuid;

use crate::store::Store;

/// Pull one `Value` off the top of the VM's current stack, or error
/// with the supplied prefix tag.
pub fn pull(vm: &mut VM, err_prefix: &str) -> Result<Value> {
    vm.stack
        .pull()
        .ok_or_else(|| anyhow!("{err_prefix} stack underflow"))
}

/// Push one `Value` onto the top of the VM's current stack.
pub fn push(vm: &mut VM, v: Value) {
    let _ = vm.stack.push(v);
}

/// Assert at least `n` items are on the stack, or bail with the
/// supplied prefix tag.
pub fn require_depth(vm: &mut VM, n: usize, err_prefix: &str) -> Result<()> {
    let depth = vm.stack.current_stack_len();
    if depth < n {
        bail!("{err_prefix} requires {n} item(s) but only {depth} on stack");
    }
    Ok(())
}

/// Cast a `Value` to a `Uuid`, expecting it to have arrived as a
/// string. Yields a tagged error if the cast or parse fails — keeps
/// the script author's debug experience reasonable.
pub fn value_to_uuid(v: Value, err_prefix: &str) -> Result<Uuid> {
    let s = v
        .cast_string()
        .map_err(|e| anyhow!("{err_prefix} UUID string cast failed: {e}"))?;
    Uuid::parse_str(&s).map_err(|e| anyhow!("{err_prefix} UUID parse failed: {e}"))
}

/// Cast a `Value` to an `i64`. Used for the `limit` args of search /
/// listing words.
pub fn value_to_i64(v: Value, field: &str, err_prefix: &str) -> Result<i64> {
    v.cast_int()
        .map_err(|e| anyhow!("{err_prefix} {field} int cast failed: {e}"))
}

/// Cast a `Value` to a `String`.
pub fn value_to_string(v: Value, field: &str, err_prefix: &str) -> Result<String> {
    v.cast_string()
        .map_err(|e| anyhow!("{err_prefix} {field} string cast failed: {e}"))
}

/// Look up the active store. Used by every read-only `ink.*` word.
/// Errors with the supplied prefix when no project is registered —
/// e.g., when the user runs `inkhaven bund` without `--project`.
pub fn active_store(err_prefix: &str) -> Result<&'static Store> {
    crate::scripting::active_store().ok_or_else(|| {
        anyhow!(
            "{err_prefix} no project store registered \
             (run inside the TUI or pass --project on the CLI)"
        )
    })
}

/// Look up the active project config. Used by the tree-mutating
/// `ink.*` words that need `cfg` for hierarchy validation /
/// artefact-path resolution.
pub fn active_config(err_prefix: &str) -> Result<&'static crate::config::Config> {
    crate::scripting::active_config().ok_or_else(|| {
        anyhow!(
            "{err_prefix} no project config registered \
             (run inside the TUI or pass --project on the CLI)"
        )
    })
}

/// 1.2.15+ Phase S.6 — confine a Bund-supplied path to the project
/// root.  Shared by `ink.fs.*` and `ink.pdf.*`.  No active store →
/// reject (can't confine); `scripting.fs_unsandboxed: true` → pass
/// through; otherwise resolve within the project root.
pub(crate) fn resolve_fs_path(tag: &str, raw: &str) -> Result<std::path::PathBuf> {
    let unsandboxed = crate::scripting::active_policy()
        .map(|p| p.fs_unsandboxed)
        .unwrap_or(false);
    if unsandboxed {
        return Ok(std::path::PathBuf::from(raw));
    }
    let store = crate::scripting::active_store().ok_or_else(|| {
        anyhow!(
            "{tag} `{raw}`: rejected — no project store registered; \
             paths can't be confined.  Enable `scripting.fs_unsandboxed: true` \
             to opt out (trusted projects only)."
        )
    })?;
    let root = store.project_root();
    let resolved = crate::path_safety::resolve_within_str(root, raw).map_err(|e| {
        anyhow!(
            "{tag} `{raw}`: rejected by sandbox: {e}.  \
             Enable `scripting.fs_unsandboxed: true` to opt out (trusted projects only)."
        )
    })?;
    // 3.22 — `resolve_within` is lexical and does not follow links, so a
    // symlinked directory inside the project (`assets -> ~/Documents`) let
    // every fs *writer* land outside it; only `ink.fs.read` checked. Walk up
    // to the deepest existing ancestor and compare real paths.
    confine_real_path(root, &resolved).map_err(|why| anyhow!("{tag} `{raw}`: rejected — {why}"))?;
    Ok(resolved)
}

/// 3.23 (audit S8) — the symlink half of the fs sandbox, strict. `resolved` is
/// the lexically confined target; this follows links on the filesystem and
/// refuses the path when:
///
/// * the project root itself cannot be canonicalised (nothing to confine to);
/// * the deepest existing ancestor of the target — or the target — really
///   lives outside the root (a symlinked directory inside the project);
/// * the target or one of its missing ancestors is a *dangling* symlink. The
///   3.22 check treated "cannot canonicalise" as "nothing to escape through",
///   so a dangling link at the target was let through to the writer.
pub(crate) fn confine_real_path(root: &std::path::Path, resolved: &std::path::Path) -> std::result::Result<(), String> {
    let real_root = root
        .canonicalize()
        .map_err(|e| format!("project root {} cannot be resolved: {e}", root.display()))?;
    let mut probe = resolved.to_path_buf();
    while !probe.exists() {
        if probe.symlink_metadata().map(|m| m.file_type().is_symlink()).unwrap_or(false) {
            return Err(format!("{} is a dangling symlink", probe.display()));
        }
        match probe.parent() {
            Some(p) if p != probe && !p.as_os_str().is_empty() => probe = p.to_path_buf(),
            _ => break,
        }
    }
    let real = probe
        .canonicalize()
        .map_err(|e| format!("{} cannot be resolved: {e}", probe.display()))?;
    if !real.starts_with(&real_root) {
        return Err("resolves outside the project via a symlink".to_string());
    }
    Ok(())
}

/// Resolve a slug-path (`"book/chapter/paragraph"`) to a node
/// UUID by walking the hierarchy. Empty path returns `None`
/// (signalling "root").
///
/// Each component is matched against `Node::slug` of the
/// children of the current cursor. Order prefixes (`01-`) are
/// stripped automatically so both `"story/morning-light"` and
/// `"story/01-morning-light"` resolve to the same node.
pub fn resolve_path(
    hierarchy: &crate::store::hierarchy::Hierarchy,
    path: &str,
    err_prefix: &str,
) -> Result<Option<uuid::Uuid>> {
    let trimmed = path.trim().trim_matches('/');
    if trimmed.is_empty() {
        return Ok(None);
    }
    let mut current: Option<uuid::Uuid> = None;
    for raw in trimmed.split('/') {
        // The order-prefix-stripped form (`01-x` → `x`) so a path pasted from
        // `fs_name()` still resolves — but only as a FALLBACK. A real slug like
        // `2024-review` or `3-body-problem` must match itself first, or we'd
        // silently resolve (and delete/rename) the wrong sibling.
        let stripped = raw
            .split_once('-')
            .filter(|(prefix, _)| !prefix.is_empty() && prefix.chars().all(|c| c.is_ascii_digit()))
            .map(|(_, rest)| rest)
            .unwrap_or(raw);
        let candidates = hierarchy.children_of(current);
        let found = candidates
            .iter()
            .find(|n| n.slug == raw)
            .or_else(|| candidates.iter().find(|n| n.slug == stripped))
            .ok_or_else(|| {
                anyhow!(
                    "{err_prefix} segment `{raw}` not found under {}",
                    match current {
                        Some(id) => hierarchy
                            .get(id)
                            .map(|n| n.slug.clone())
                            .unwrap_or_else(|| id.to_string()),
                        None => "<root>".to_string(),
                    }
                )
            })?;
        current = Some(found.id);
    }
    Ok(current)
}

#[cfg(test)]
mod confine_tests {
    use super::confine_real_path;

    fn root() -> tempfile::TempDir {
        let t = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(t.path().join("inside")).unwrap();
        t
    }

    #[test]
    fn plain_paths_pass_whether_or_not_they_exist() {
        let t = root();
        let r = t.path();
        std::fs::write(r.join("inside/a.txt"), b"x").unwrap();
        assert!(confine_real_path(r, &r.join("inside/a.txt")).is_ok());
        assert!(confine_real_path(r, &r.join("inside/new.txt")).is_ok());
        assert!(confine_real_path(r, &r.join("inside/deeper/newer.txt")).is_ok());
    }

    #[test]
    fn unresolvable_root_is_an_error_not_a_pass() {
        let t = root();
        let gone = t.path().join("missing-root");
        assert!(confine_real_path(&gone, &gone.join("x.txt")).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_directory_and_dangling_link_are_refused() {
        use std::os::unix::fs::symlink;
        let t = root();
        let r = t.path();
        let outside = tempfile::tempdir().unwrap();
        symlink(outside.path(), r.join("escape")).unwrap();
        // Existing target through the link, and a new file through the link.
        std::fs::write(outside.path().join("there.txt"), b"x").unwrap();
        assert!(confine_real_path(r, &r.join("escape/there.txt")).is_err());
        assert!(confine_real_path(r, &r.join("escape/fresh.txt")).is_err());
        // A dangling link at the target: 3.22 let this through.
        symlink(outside.path().join("nowhere/target.txt"), r.join("inside/dangling.txt")).unwrap();
        let e = confine_real_path(r, &r.join("inside/dangling.txt")).unwrap_err();
        assert!(e.contains("dangling"), "{e}");
        // A dangling link as an ancestor of the target.
        symlink(outside.path().join("nowhere-dir"), r.join("inside/dangling-dir")).unwrap();
        assert!(confine_real_path(r, &r.join("inside/dangling-dir/x.txt")).is_err());
        // A link that stays inside the project is fine.
        symlink(r.join("inside"), r.join("alias")).unwrap();
        assert!(confine_real_path(r, &r.join("alias/ok.txt")).is_ok());
    }
}
