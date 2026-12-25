//! One path policy for local project descriptions, library entries and source attachments.
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Default)]
pub struct Access<'a> {
    pub trusted: bool,
    pub explicit: bool,
    pub peers: &'a [PathBuf],
}

impl Access<'_> {
    pub(super) fn read(&self, root: &Path, path: &Path) -> Option<String> {
        let path = path.canonicalize().ok()?;
        let meta = path.metadata().ok()?;
        if !path.starts_with(root)
            || !self.permitted(root, &path)
            || !meta.is_file()
            || meta.len() > 4 * 1024 * 1024
        {
            return None;
        }
        fs::read_to_string(path).ok()
    }

    pub(super) fn permitted(&self, root: &Path, path: &Path) -> bool {
        // A more specific workspace owns its entire subtree, even when
        // this root is trusted. A parent root does not own our files.
        path.parent().is_some()
            && !self.peers.iter().any(|peer| {
                path.starts_with(peer) && (!path.starts_with(root) || peer.starts_with(root))
            })
    }
    pub(super) fn path(
        &self,
        root: &Path,
        location: &Path,
        needs_trust: &mut bool,
    ) -> Option<PathBuf> {
        if !location.is_absolute() {
            return None;
        }
        // A declared source root may only exist in an unsaved document.
        // Resolve its existing ancestor and keep only a plain relative tail.
        let path = match location.canonicalize() {
            Ok(p) => p,
            Err(_) => {
                let base = location
                    .ancestors()
                    .find(|p| p.symlink_metadata().is_ok())?;
                let tail = location.strip_prefix(base).ok()?;
                if !tail
                    .components()
                    .all(|c| matches!(c, std::path::Component::Normal(_)))
                {
                    return None;
                }
                base.canonicalize().ok()?.join(tail)
            }
        };
        if !self.permitted(root, &path) {
            return None;
        }
        if !path.starts_with(root) && !self.trusted {
            *needs_trust = true;
            return None;
        }
        Some(path)
    }
    pub(super) fn jars(
        &self,
        root: &Path,
        dirs: BTreeMap<PathBuf, bool>,
        watch: &mut BTreeSet<PathBuf>,
    ) -> Option<Vec<PathBuf>> {
        let mut files = Vec::new();
        let mut visited = BTreeSet::new();
        let mut left = 150_000usize;
        let mut pending: Vec<_> = dirs
            .into_iter()
            .map(|(dir, recurse)| (dir, recurse, 0))
            .collect();
        while let Some((dir, recurse, depth)) = pending.pop() {
            if !visited.insert((dir.clone(), recurse)) {
                continue;
            }
            if depth == 0 && !dir.starts_with(root) {
                watch.insert(dir.clone());
            }
            let Ok(entries) = dir.read_dir() else {
                continue;
            };
            for entry in entries.flatten() {
                left = left.checked_sub(1)?;
                let Ok(kind) = entry.file_type() else {
                    continue;
                };
                let path = entry.path();
                if !self.permitted(root, &path) {
                    continue;
                }
                if kind.is_dir()
                    && recurse
                    && depth < 40
                    && !matches!(entry.file_name().to_str(), Some(".git" | "node_modules"))
                {
                    pending.push((path, true, depth + 1));
                } else if kind.is_file() && path.extension().is_some_and(|e| e == "jar") {
                    files.push(path);
                }
            }
        }
        Some(files)
    }
}
pub(super) fn managed(root: &Path, real: &Path) -> bool {
    real.ancestors()
        .take_while(|p| p.starts_with(root))
        .any(|p| crate::import::detect(p).is_some())
}
