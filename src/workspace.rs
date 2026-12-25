//! Build complete immutable workspace views off the protocol thread. A snapshot
//! is always installed as a unit. The protocol thread preserves open overlays.
mod linked;
mod local;
use crate::{
    binary::Libraries,
    import::{self, Plan, Target},
    project::{LocalClasspath, Project},
    syntax::File,
};
use local::Local;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::Arc,
};
use url::Url;

#[derive(Clone, Debug)]
pub struct Root {
    pub path: PathBuf,
    pub(crate) physical: PathBuf,
    pub uri: String,
    pub trust: Option<bool>,
    pub classpath: Vec<PathBuf>,
    pub release: Option<u8>,
    pub jdk: Option<PathBuf>,
    excluded: Vec<PathBuf>,
    peers: Vec<PathBuf>,
}

impl Root {
    pub fn new(path: PathBuf, options: &Value) -> Option<Self> {
        let physical = path.canonicalize().unwrap_or_else(|_| path.clone());
        if !path.is_absolute() || path.parent().is_none() || physical.parent().is_none() {
            return None;
        }
        let uri = crate::dir_uri(&path)?;
        let trust = options["trusted"].as_bool().or_else(|| {
            options["trustedRoots"].as_array().map(|roots| {
                roots.iter().any(|r| {
                    r.as_str().is_some_and(|s| {
                        Path::new(s) == path || crate::file_path(s).is_some_and(|p| p == path)
                    })
                })
            })
        });
        let classpath = options["classpath"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|s| s.as_str())
            .map(|s| path.join(s))
            .collect();
        let release = options["release"]
            .as_u64()
            .and_then(|v| u8::try_from(v).ok())
            .filter(|v| (8..=25).contains(v));
        let jdk = options["javaHome"]
            .as_str()
            .map(PathBuf::from)
            .filter(|p| p.is_absolute());
        Some(Self {
            physical,
            path,
            uri,
            trust,
            classpath,
            release,
            jdk,
            excluded: vec![],
            peers: vec![],
        })
    }

    // A path selected at startup must not authorize imports from a different
    // checkout after a workspace symlink is replaced.
    pub fn current(&self) -> bool {
        self.path
            .canonicalize()
            .is_ok_and(|path| path == self.physical)
    }

    // A folder that the client opened separately owns its build execution.
    // Keep that boundary after removal so closing it cannot grant trust.
    pub fn separate(roots: &mut [Self]) {
        if roots.len() < 2 {
            return;
        }
        let paths = roots.iter().map(|r| r.physical.clone()).collect::<Vec<_>>();
        for (root, base) in roots.iter_mut().zip(&paths) {
            for other in &paths {
                if other != base && !root.peers.contains(other) {
                    root.peers.push(other.clone());
                }
                if let Ok(rel) = other.strip_prefix(base)
                    && !rel.as_os_str().is_empty()
                {
                    let child = root.path.join(rel);
                    if !root.excluded.contains(&child) {
                        root.excluded.push(child);
                    }
                }
            }
        }
    }

    fn excludes(&self, uri: &str) -> bool {
        !self.excluded.is_empty()
            && uri.starts_with(&self.uri)
            && Url::parse(uri)
                .ok()
                .and_then(|u| u.to_file_path().ok())
                .is_some_and(|p| self.excluded.iter().any(|d| p.starts_with(d)))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Watch {
    Input,
    Build,
    Sources,
    Classes,
}

#[derive(Clone)]
pub struct Folder {
    pub root: Root,
    locals: Vec<Local>,
    primary: Local,
    linked: Vec<String>,
    pub watches: BTreeMap<PathBuf, Watch>,
    additional: Vec<String>,
    pub targets: Vec<Target>,
    pub builds: Vec<PathBuf>,
    external: bool,
    stale: BTreeSet<PathBuf>,
    pub incomplete: bool,
}
impl Folder {
    pub fn needs_trust(&self) -> bool {
        !self.builds.is_empty() || self.external
    }
    fn local(&self, uri: &str) -> &Local {
        self.locals
            .iter()
            .find(|l| uri.starts_with(&l.uri))
            .unwrap_or(&self.primary)
    }
    pub fn local_root(&self, uri: &str) -> &str {
        &self.local(uri).uri
    }
    pub fn local_roots(&self, uri: &str) -> Option<&Vec<String>> {
        let roots = &self.local(uri).roots;
        (!roots.is_empty()).then_some(roots)
    }
    pub fn local_scope(&self, uri: &str) -> Option<&'static str> {
        self.local(uri).scope(uri)
    }
    pub fn local_visible(&self, from: &str, to: &str) -> bool {
        let local = self.local(from);
        local.uri == self.local(to).uri
            && local.contains(to)
            && (local.scope(to) != Some("test") || local.scope(from) == Some("test"))
    }
    pub fn libraries(&self, uri: &str) -> &Arc<Libraries> {
        if let Some(t) = self.target(uri) {
            return &t.libraries;
        }
        self.local(uri).libraries(uri)
    }
    fn included_by(&self, plan: &Plan) -> Option<&PathBuf> {
        self.targets
            .iter()
            .find(|t| t.root != plan.root && t.set.build_root.as_ref() == Some(&plan.root))
            .map(|t| &t.root)
    }
    pub fn stale(&self, uri: &str) -> bool {
        if self.stale.is_empty() {
            return false;
        }
        if let Some(t) = self.target(uri) {
            return self.stale.contains(&t.root);
        }
        let Some(path) = Url::parse(uri).ok().and_then(|u| u.to_file_path().ok()) else {
            return false;
        };
        self.builds
            .iter()
            .rev()
            .find(|r| path.starts_with(r))
            .is_some_and(|root| self.stale.contains(root))
    }
    pub fn unresolved(&self, uri: &str) -> Vec<&str> {
        match self.target(uri) {
            Some(t) => t.set.unresolved.iter().map(String::as_str).collect(),
            None => self.local(uri).unresolved(uri).collect(),
        }
    }
    pub fn incomplete(&self, uri: &str) -> bool {
        self.incomplete
            || self.stale(uri)
            || self.target(uri).map_or_else(
                || self.local(uri).unresolved(uri).next().is_some(),
                |t| t.incomplete,
            )
    }
    pub fn incomplete_for_edit(&self, uri: &str) -> bool {
        // An edit can change callers in another source set of the build.
        self.incomplete(uri)
            || self.target(uri).map_or_else(
                || self.local(uri).partial(),
                |t| {
                    self.targets
                        .iter()
                        .any(|other| other.same_project(t) && other.incomplete)
                },
            )
    }
    pub fn target(&self, uri: &str) -> Option<&Target> {
        self.targets
            .iter()
            .flat_map(|t| t.roots.iter().map(move |r| (r, t)))
            .filter(|(r, t)| {
                uri.starts_with(r.as_str())
                    && (t.build().is_some() || self.local(uri).contains(uri))
            })
            .max_by_key(|(r, _)| r.len())
            .map(|(_, t)| t)
    }
}

#[derive(Clone, Default)]
pub struct Snapshot {
    pub folders: Vec<Folder>,
    pub files: BTreeMap<String, Arc<File>>,
    pub fallback: Arc<Libraries>,
    pub count: usize,
    pub cached: usize,
    pub failed: usize,
    pub model_received: Option<std::time::Instant>,
}

fn fallback(options: &Value) -> Arc<Libraries> {
    let cp = options["classpath"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| s.as_str().map(PathBuf::from))
        .collect::<Vec<_>>();
    let release = options["release"]
        .as_u64()
        .and_then(|n| u8::try_from(n).ok());
    let home = options["javaHome"]
        .as_str()
        .map(PathBuf::from)
        .or_else(|| crate::project::select_home(release));
    Arc::new(LocalClasspath::default().libraries_for(&cp, home, release))
}

impl Snapshot {
    pub fn scan(roots: &[Root], options: &Value, force: bool, initial: bool) -> (Self, Vec<Plan>) {
        let mut view = Self::default();
        let mut work = vec![];
        for root in roots {
            if !root.current() {
                continue;
            }
            let access = crate::project::Access {
                explicit: !root.classpath.is_empty(),
                trusted: root.trust == Some(true) && root.classpath.is_empty(),
                peers: &root.peers,
            };
            let project = Project::discover_in(&root.path, &root.excluded, access);
            let plans = if root.classpath.is_empty() {
                import::plans(&project)
            } else {
                vec![]
            };
            let (primary, locals, targets) = local::index(root, &project, &mut view.count);
            view.files.extend(project.files);
            let mut folder = Folder {
                root: root.clone(),
                locals,
                primary,
                linked: vec![],
                watches: BTreeMap::new(),
                additional: vec![],
                external: root.classpath.is_empty()
                    && project.classpaths.values().any(|c| c.needs_trust),
                builds: plans.iter().map(|p| p.root.clone()).collect(),
                targets,
                stale: BTreeSet::new(),
                incomplete: project.incomplete,
            };
            for plan in plans {
                let mut refresh = true;
                let mut retry = false;
                if let Some(owner) = folder.included_by(&plan) {
                    refresh = folder.stale.contains(owner);
                } else {
                    if let Some((targets, stale)) = plan.cached(root.trust == Some(true)) {
                        refresh = stale;
                        retry = initial && targets.iter().any(|t| !t.set.unresolved.is_empty());
                        view.cached += targets.len();
                        folder.targets.extend(targets);
                    }
                    if refresh {
                        folder.stale.insert(plan.root.clone());
                    }
                }
                if (refresh || retry || force) && root.trust == Some(true) {
                    work.push(plan)
                }
            }
            folder.attach_sources(&mut view.files);
            view.folders.push(folder);
        }
        view.fallback = if view.folders.len() == 1 {
            view.folders[0].primary.main.clone()
        } else {
            fallback(options)
        };
        if roots.is_empty() {
            view.count = view.fallback.count()
        }
        (view, work)
    }

    pub fn refresh(&mut self, plans: Vec<Plan>, offline: bool) -> usize {
        let mut count = 0;
        for folder in &mut self.folders {
            let mut updated = false;
            for plan in plans.iter().filter(|p| folder.builds.contains(&p.root)) {
                if folder.included_by(plan).is_some() {
                    continue;
                }
                if !folder.root.current() {
                    self.failed += 1;
                    folder.stale.insert(plan.root.clone());
                    break;
                }
                match plan.import(offline) {
                    Ok((targets, received)) => {
                        self.model_received = Some(received);
                        count += targets.len();
                        folder.stale.remove(&plan.root);
                        for root in targets.iter().filter_map(|t| t.set.build_root.as_ref()) {
                            folder.stale.remove(root);
                        }
                        folder.targets.retain(|t| {
                            t.root != plan.root
                                && !targets
                                    .iter()
                                    .any(|new| new.set.build_root.as_ref() == Some(&t.root))
                        });
                        folder.targets.extend(targets);
                        updated = true;
                    }
                    Err(_) => {
                        folder.stale.insert(plan.root.clone());
                        self.failed += 1;
                    }
                }
            }
            if updated {
                folder.attach_sources(&mut self.files);
            }
        }
        count
    }
}

pub fn folder<'a>(folders: &'a [Folder], uri: &str) -> Option<&'a Folder> {
    folders
        .iter()
        .filter(|s| uri.starts_with(&s.root.uri) && !s.root.excludes(uri))
        .max_by_key(|s| s.root.uri.len())
        .or_else(|| {
            let mut owners = folders
                .iter()
                .filter(|s| s.linked.iter().any(|r| uri.starts_with(r)));
            let owner = owners.next()?;
            owners.next().is_none().then_some(owner)
        })
}

pub fn share_workspace(folders: &[Folder], a: &str, b: &str) -> bool {
    match folders {
        [] => true,
        // A scratch buffer outside the checkout can use a single workspace.
        [s] => !s.root.excludes(a) && !s.root.excludes(b),
        _ => folder(folders, a).map(|w| &w.root.uri) == folder(folders, b).map(|w| &w.root.uri),
    }
}

pub fn editor_file(path: &Path) -> bool {
    path.ends_with(".settings/org.eclipse.jdt.core.prefs")
        || path.ends_with(".vscode/settings.json")
        || path.extension().is_some_and(|e| e == "iml")
        || path.ends_with(".idea/modules.xml")
        || path.ends_with(".idea/misc.xml")
        || path
            .parent()
            .is_some_and(|p| p.ends_with(".idea/libraries"))
            && path.extension().is_some_and(|e| e == "xml")
}
pub fn watch(path: &Path) -> bool {
    if path
        .iter()
        .any(|s| s == ".git" || s == "node_modules" || s == ".gradle")
    {
        return false;
    }
    if editor_file(path) {
        return true;
    }
    if path.iter().any(|s| s == ".idea") {
        return false;
    }
    import::input(path)
        || path
            .extension()
            .is_some_and(|ext| matches!(ext.to_str(), Some("java" | "kt" | "scala" | "jar")))
}
