//! Environment that belongs to a checkout, not to a project or a launch.
//!
//! A worktree's setup gives it ports (`docs/reference/worktrees.md`), exported
//! as variables to everything that runs in that worktree: its terminals, its
//! services and its hooks. Those three are launched from different crates, and
//! what they share is the directory they start in. So the daemon records the
//! variables against the checkout's root here, and each launcher asks by
//! working directory ([`for_cwd`]).
//!
//! Process-wide, because one process hosts one daemon.

use std::path::{Path, PathBuf};
use std::sync::RwLock;

struct Entry {
    /// The root as recorded and, when it differs, with symlinks resolved.
    roots: Vec<PathBuf>,
    vars: Vec<(String, String)>,
}

static ENTRIES: RwLock<Vec<Entry>> = RwLock::new(Vec::new());

fn same_root(entry: &Entry, root: &Path) -> bool {
    entry.roots.first().is_some_and(|recorded| recorded == root)
}

/// Record the variables of the checkout at `root`, replacing what was there.
/// No variables forgets the checkout.
pub fn set(root: &Path, vars: Vec<(String, String)>) {
    let mut entries = ENTRIES.write().unwrap_or_else(|e| e.into_inner());
    entries.retain(|entry| !same_root(entry, root));
    if vars.is_empty() {
        return;
    }
    let mut roots = vec![root.to_path_buf()];
    if let Ok(resolved) = std::fs::canonicalize(root)
        && resolved != root
    {
        roots.push(resolved);
    }
    entries.push(Entry { roots, vars });
}

/// Forget the checkout at `root`.
pub fn clear(root: &Path) {
    set(root, Vec::new());
}

/// The roots that have variables recorded.
pub fn roots() -> Vec<PathBuf> {
    let entries = ENTRIES.read().unwrap_or_else(|e| e.into_inner());
    entries
        .iter()
        .filter_map(|entry| entry.roots.first().cloned())
        .collect()
}

/// The variables of the checkout `cwd` is in: the deepest recorded root that
/// is `cwd` or one of its ancestors. Empty when there is none.
pub fn for_cwd(cwd: &Path) -> Vec<(String, String)> {
    let entries = ENTRIES.read().unwrap_or_else(|e| e.into_inner());
    if entries.is_empty() {
        return Vec::new();
    }
    let lookup = |cwd: &Path| {
        entries
            .iter()
            .filter_map(|entry| {
                entry
                    .roots
                    .iter()
                    .filter(|root| cwd.starts_with(root))
                    .map(|root| root.components().count())
                    .max()
                    .map(|depth| (depth, entry))
            })
            .max_by_key(|(depth, _)| *depth)
            .map(|(_, entry)| entry.vars.clone())
    };
    lookup(cwd)
        .or_else(|| {
            std::fs::canonicalize(cwd)
                .ok()
                .and_then(|resolved| lookup(&resolved))
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars(port: &str) -> Vec<(String, String)> {
        vec![("PORT".to_string(), port.to_string())]
    }

    #[test]
    fn a_directory_gets_the_variables_of_the_deepest_checkout_around_it() {
        let outer = Path::new("/okena-checkout-env-test/outer");
        let inner = Path::new("/okena-checkout-env-test/outer/nested/inner");
        set(outer, vars("41001"));
        set(inner, vars("41002"));

        assert_eq!(for_cwd(outer), vars("41001"));
        assert_eq!(for_cwd(&outer.join("apps/web")), vars("41001"));
        assert_eq!(for_cwd(&inner.join("src")), vars("41002"));
        assert!(for_cwd(Path::new("/okena-checkout-env-test/outer-sibling")).is_empty());
        assert!(for_cwd(Path::new("/okena-checkout-env-test")).is_empty());

        set(outer, vars("41003"));
        assert_eq!(for_cwd(outer), vars("41003"));

        clear(inner);
        assert_eq!(for_cwd(&inner.join("src")), vars("41003"));
        clear(outer);
        assert!(for_cwd(outer).is_empty());
        assert!(!roots().contains(&outer.to_path_buf()));
    }
}
