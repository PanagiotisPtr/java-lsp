//! Sibling modules of trusted builds may be outside the editor's root.
//! Only index source directories explicitly exported for those modules.
use super::*;

impl Folder {
    pub(super) fn attach_sources(&mut self, files: &mut BTreeMap<String, Arc<File>>) {
        for uri in self.additional.drain(..) {
            files.remove(&uri);
        }
        self.linked.clear();
        self.watches.clear();
        let root = &self.root;
        let mut dirs = BTreeSet::new();
        let mut blocked = BTreeSet::new();
        for t in &self.targets {
            // Track exact custom settings names even if the client only
            // watches source files. Monitor the parent to see atomic saves.
            if root.trust == Some(true) {
                for file in &t.set.config_files {
                    if let Some(dir) = file.parent().filter(|p| p.parent().is_some() && p.is_dir())
                    {
                        self.watches.entry(dir.to_owned()).or_insert(Watch::Build);
                        self.watches.entry(file.clone()).or_insert(Watch::Input);
                    }
                }
            }
            let module = &t.set.dir;
            if module.starts_with(&root.path) {
                continue;
            }
            let Some(kind) = t.build() else {
                continue;
            };
            let build = t.set.build_root.as_ref().unwrap_or(module);
            let permitted = root.trust == Some(true)
                && module.parent().is_some()
                && (module.starts_with(build) && import::detect(build) == Some(kind)
                    || import::detect(module) == Some(kind))
                && !root.peers.iter().any(|peer| module.starts_with(peer));
            if !permitted {
                blocked.insert(t.set.id.clone());
                continue;
            }
            // Watch build files without walking the sibling checkout.
            self.watches.insert(module.clone(), Watch::Build);
            if module.starts_with(build) && build.parent().is_some() {
                self.watches.insert(build.clone(), Watch::Build);
                for name in ["gradle", "project"] {
                    let dir = build.join(name);
                    if dir.is_dir() && !dir.is_symlink() {
                        self.watches.insert(dir, Watch::Build);
                    }
                }
            }
            for path in t.set.roots.iter().chain(&t.set.generated) {
                // A code generator may create a source root after import.
                // Watch its nearest existing parent until that happens.
                if !path.starts_with(module) || path == module {
                    continue;
                }
                let Some(dir) = path.ancestors().find(|p| p.is_dir()) else {
                    continue;
                };
                if !dir.starts_with(module)
                    || !dir.canonicalize().is_ok_and(|real| real == dir)
                    || root.peers.iter().any(|peer| dir.starts_with(peer))
                {
                    continue;
                }
                if path == dir {
                    dirs.insert(path.clone());
                } else {
                    self.watches.insert(dir.to_owned(), Watch::Build);
                }
            }
        }
        if !blocked.is_empty() {
            for t in &mut self.targets {
                if blocked.contains(&t.set.id) || t.set.deps.iter().any(|d| blocked.contains(d)) {
                    t.incomplete = true;
                }
            }
        }
        let dirs: Vec<_> = dirs.into_iter().collect();
        self.watches
            .extend(dirs.iter().map(|p| (p.clone(), Watch::Sources)));
        let locals = self.locals.iter().chain([&self.primary]);
        for dir in locals.clone().flat_map(|l| &l.watch) {
            if dir.is_dir() {
                self.watches.insert(dir.clone(), Watch::Sources);
            } else if let Some(parent) =
                dir.ancestors().find(|p| p.is_dir() && p.parent().is_some())
            {
                self.watches
                    .entry(parent.to_owned())
                    .or_insert(Watch::Build);
            }
        }
        let locals = locals.flat_map(Local::all);
        // Observe replacements of local libraries declared outside the workspace.
        // Imported build caches can be large and have their own refresh cycle.
        for path in locals.clone().flat_map(Libraries::class_path) {
            if !path.starts_with(&root.path)
                && !path.is_dir()
                && let Some(parent) = path.parent().filter(|p| p.parent().is_some())
            {
                self.watches
                    .entry(parent.to_owned())
                    .or_insert(Watch::Build);
            }
        }
        let imported = self.targets.iter().map(|t| t.libraries.as_ref());
        for libs in locals.chain(imported) {
            self.watches
                .extend(libs.class_dirs().map(|p| (p.to_path_buf(), Watch::Classes)));
            // A clean rebuild may remove the entire classpath directory.
            for path in &libs.unavailable {
                if !path.exists()
                    && let Some(parent) = path.ancestors().find(|p| p.is_dir())
                    && parent.parent().is_some()
                {
                    self.watches
                        .entry(parent.to_owned())
                        .or_insert(Watch::Build);
                }
            }
        }
        self.linked = dirs.iter().filter_map(|p| crate::dir_uri(p)).collect();
        let extra = Project::generated(&root.path, &self.targets, &root.excluded, &dirs);
        self.incomplete |= extra.incomplete;
        self.additional = extra.files.keys().cloned().collect();
        files.extend(extra.files);
    }
}
