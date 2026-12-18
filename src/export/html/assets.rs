//! TDOC-4 — image assets. Rewrite `<img src="…">` for local images to
//! `assets/<name>` and record the sources so the orchestrator can copy them
//! into the site. External URLs and already-rewritten paths are left alone.
//!
//! 3.22 — `<name>` is the source's basename made unique across the site:
//! `img/a/map.png` and `img/b/map.png` used to both become `assets/map.png`,
//! so the second copy overwrote the first and every page showed the wrong map.
//! Now the second becomes `assets/1-map.png` (the bundle exporter's scheme).

use std::collections::BTreeMap;
use std::path::Path;

/// Rewrite local `<img src>` to `assets/<name>`, recording each original
/// (project-relative) source and the site name it was given in `collected`.
/// The same source always maps to the same name, across pages.
pub fn rewrite_images(html: &str, collected: &mut BTreeMap<String, String>) -> String {
    let mut out = String::new();
    let mut rest = html;
    while let Some(pos) = rest.find("<img ") {
        out.push_str(&rest[..pos]);
        let tag = &rest[pos..];
        if let Some(src_rel) = tag.find("src=\"") {
            let abs = src_rel + 5;
            if let Some(end) = tag[abs..].find('"') {
                let src = &tag[abs..abs + end];
                if is_local(src) {
                    if let Some(base) = Path::new(src).file_name().and_then(|s| s.to_str()) {
                        let name = match collected.get(src) {
                            Some(name) => name.clone(),
                            None => {
                                let name = unique_name(base, collected);
                                collected.insert(src.to_string(), name.clone());
                                name
                            }
                        };
                        out.push_str(&tag[..abs]);
                        out.push_str("assets/");
                        out.push_str(&name);
                        rest = &tag[abs + end..];
                        continue;
                    }
                }
            }
        }
        // No rewrite — emit `<img ` and keep scanning after it.
        out.push_str("<img ");
        rest = &tag[5..];
    }
    out.push_str(rest);
    out
}

/// `base` if no other source has claimed it, else `1-base`, `2-base`, …
fn unique_name(base: &str, collected: &BTreeMap<String, String>) -> String {
    let taken = |n: &str| collected.values().any(|v| v == n);
    if !taken(base) {
        return base.to_string();
    }
    (1..)
        .map(|i| format!("{i}-{base}"))
        .find(|cand| !taken(cand))
        .expect("an unused numbered name exists")
}

fn is_local(src: &str) -> bool {
    !src.starts_with("http://")
        && !src.starts_with("https://")
        && !src.starts_with("data:")
        && !src.starts_with("assets/")
}

/// Copy every collected image into `<out_dir>/assets/<name>`. Missing files
/// warn, never fail.
pub fn copy_assets(
    project_root: &Path,
    out_dir: &Path,
    collected: &BTreeMap<String, String>,
) -> std::io::Result<()> {
    if collected.is_empty() {
        return Ok(());
    }
    let assets = out_dir.join("assets");
    std::fs::create_dir_all(&assets)?;
    for (src, name) in collected {
        // 3.23 (audit S6) — the source comes from `#image("…")` in paragraph
        // prose; confine it to the project so an absolute or `..` path cannot
        // copy an arbitrary host file into the published site.
        let from = match crate::path_safety::resolve_within_str(project_root, src) {
            Ok(p) => p,
            Err(e) => {
                tracing::warn!(target: "inkhaven::html", "html: image `{src}` rejected — {e}");
                continue;
            }
        };
        if from.exists() {
            let _ = std::fs::copy(&from, assets.join(name));
        } else {
            tracing::warn!(target: "inkhaven::html", "html: image `{}` not found — skipped", from.display());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rewrites_local_leaves_remote() {
        let mut c = BTreeMap::new();
        let html = rewrite_images(
            "<p><img src=\"img/map.png\" alt=\"m\"> and <img src=\"https://x/y.png\" alt=\"r\"></p>",
            &mut c,
        );
        assert!(html.contains("src=\"assets/map.png\""));
        assert!(html.contains("src=\"https://x/y.png\""));
        assert_eq!(c.get("img/map.png").map(String::as_str), Some("map.png"));
        assert_eq!(c.len(), 1);
    }

    #[test]
    fn same_basename_in_two_folders_gets_two_assets() {
        let mut c = BTreeMap::new();
        let page1 = rewrite_images("<img src=\"img/a/map.png\">", &mut c);
        let page2 = rewrite_images("<img src=\"img/b/map.png\"> <img src=\"img/a/map.png\">", &mut c);
        assert!(page1.contains("assets/map.png"), "{page1}");
        assert!(page2.contains("assets/1-map.png"), "{page2}");
        // The first source keeps its name on every page.
        assert_eq!(page2.matches("assets/map.png").count(), 1, "{page2}");
        assert_eq!(c.len(), 2);
        // Copies land under the names the pages reference.
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("img/a")).unwrap();
        std::fs::create_dir_all(tmp.path().join("img/b")).unwrap();
        std::fs::write(tmp.path().join("img/a/map.png"), b"A").unwrap();
        std::fs::write(tmp.path().join("img/b/map.png"), b"B").unwrap();
        let out = tmp.path().join("site");
        copy_assets(tmp.path(), &out, &c).unwrap();
        assert_eq!(std::fs::read(out.join("assets/map.png")).unwrap(), b"A");
        assert_eq!(std::fs::read(out.join("assets/1-map.png")).unwrap(), b"B");
    }
}
