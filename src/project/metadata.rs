//! One path policy for local project descriptions, library entries and source attachments.
use std::{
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
}
