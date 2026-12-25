//! Build complete immutable workspace views off the protocol thread. A snapshot
//! is always installed as a unit. The protocol thread preserves open overlays.
use crate::{
    binary::Libraries,
    import::{self, Plan, Target},
    project::{LocalClasspath, Project},
    syntax::File,
};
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
    pub uri: String,
    pub trust: Option<bool>,
    pub classpath: Vec<PathBuf>,
    pub release: Option<u8>,
    pub jdk: Option<PathBuf>,
    excluded: Vec<PathBuf>,
}

impl Root {
    pub fn new(path: PathBuf, options: &Value) -> Option<Self> {
        if !path.is_absolute()
            || path.parent().is_none()
            || path.canonicalize().is_ok_and(|p| p.parent().is_none())
        {
            return None;
        }
        let uri = Url::from_directory_path(&path).ok()?.to_string();
        let trust = options["trusted"].as_bool().or_else(|| {
            options["trustedRoots"].as_array().map(|roots| {
                roots.iter().any(|r| {
                    r.as_str().is_some_and(|s| {
                        s.trim_end_matches('/') == uri.trim_end_matches('/') || Path::new(s) == path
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
            path,
            uri,
            trust,
            classpath,
            release,
            jdk,
            excluded: vec![],
        })
    }

    // A folder that the client opened separately owns its build execution.
    // Keep that boundary after removal so closing it cannot grant trust.
    pub fn separate(roots: &mut [Self]) {
        if roots.len() < 2 {
            return;
        }
        let paths = roots
            .iter()
            .map(|r| r.path.canonicalize().unwrap_or_else(|_| r.path.clone()))
            .collect::<Vec<_>>();
        for (root, base) in roots.iter_mut().zip(&paths) {
            for other in &paths {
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

#[derive(Clone)]
pub struct Folder {
    pub root: Root,
    pub libs: Arc<Libraries>,
    locals: Vec<(String, Arc<Libraries>)>,
    primary: String,
    pub targets: Vec<Target>,
    pub builds: Vec<PathBuf>,
    stale: BTreeSet<PathBuf>,
    pub incomplete: bool,
}
impl Folder {
    fn local(&self, uri: &str) -> Option<&(String, Arc<Libraries>)> {
        self.locals.iter().find(|(root, _)| uri.starts_with(root))
    }
    pub fn local_root(&self, uri: &str) -> &str {
        self.local(uri).map_or(&self.primary, |(root, _)| root)
    }
    pub fn libraries(&self, uri: &str) -> &Arc<Libraries> {
        if let Some(t) = self.target(uri) {
            return &t.libraries;
        }
        self.local(uri).map_or(&self.libs, |(_, libs)| libs)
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
    pub fn incomplete(&self, uri: &str) -> bool {
        self.incomplete || self.stale(uri) || self.target(uri).is_some_and(|t| t.incomplete)
    }
    pub fn incomplete_for_edit(&self, uri: &str) -> bool {
        // An edit can change callers in another source set of the build.
        self.incomplete(uri)
            || self.target(uri).is_some_and(|t| {
                self.targets
                    .iter()
                    .any(|other| other.root == t.root && other.incomplete)
            })
    }
    pub fn target(&self, uri: &str) -> Option<&Target> {
        self.targets
            .iter()
            .flat_map(|t| t.roots.iter().map(move |r| (r, t)))
            .filter(|(r, _)| uri.starts_with(r.as_str()))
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
            let project = Project::discover_in(&root.path, &root.excluded);
            let plans = if root.classpath.is_empty() {
                import::plans(&project)
            } else {
                vec![]
            };
            let primary = project.primary(&root.path);
            let default = LocalClasspath::default();
            let mut platforms = BTreeMap::new();
            let mut index = |dir: &Path| {
                let local = project.classpaths.get(dir).unwrap_or(&default);
                let release = root.release.or_else(|| crate::project::release_hint(dir));
                let mut build = || {
                    let home = root
                        .jdk
                        .clone()
                        .or_else(|| crate::project::select_home(release));
                    let libs = Arc::new(local.libraries_for(&root.classpath, home, release));
                    view.count += libs.count();
                    libs
                };
                if local.jars.is_empty() {
                    platforms.entry(release).or_insert_with(build).clone()
                } else {
                    build()
                }
            };
            let libs = index(primary);
            let mut locals = vec![];
            if root.classpath.is_empty() {
                for dir in project.classpaths.keys().rev() {
                    if dir != primary
                        && let Ok(uri) = Url::from_directory_path(dir)
                    {
                        locals.push((String::from(uri), index(dir)))
                    }
                }
            }
            let primary = Url::from_directory_path(primary)
                .map(String::from)
                .unwrap_or_else(|_| root.uri.clone());
            view.files.extend(project.files);
            let mut folder = Folder {
                root: root.clone(),
                libs,
                locals,
                primary,
                builds: plans.iter().map(|p| p.root.clone()).collect(),
                targets: vec![],
                stale: BTreeSet::new(),
                incomplete: project.incomplete,
            };
            for plan in plans {
                let mut refresh = true;
                let mut retry = false;
                if let Some(owner) = folder.included_by(&plan) {
                    refresh = folder.stale.contains(owner);
                } else {
                    if let Some((targets, stale)) = plan.cached() {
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
            if !folder.targets.is_empty() {
                let extra = Project::generated(&root.path, &folder.targets, &root.excluded);
                view.files.extend(extra.files);
                folder.incomplete |= extra.incomplete;
            }
            view.folders.push(folder);
        }
        view.fallback = if view.folders.len() == 1 {
            view.folders[0].libs.clone()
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
                let extra =
                    Project::generated(&folder.root.path, &folder.targets, &folder.root.excluded);
                folder.incomplete |= extra.incomplete;
                self.files.extend(extra.files);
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
}

pub fn share_workspace(folders: &[Folder], a: &str, b: &str) -> bool {
    match folders {
        [] => true,
        // A scratch buffer outside the checkout can use a single workspace.
        [s] => !s.root.excludes(a) && !s.root.excludes(b),
        _ => folder(folders, a).map(|w| &w.root.uri) == folder(folders, b).map(|w| &w.root.uri),
    }
}

pub fn watch(path: &Path) -> bool {
    if path
        .iter()
        .any(|s| s == ".git" || s == "node_modules" || s == ".gradle" || s == ".idea")
    {
        return false;
    }
    import::input(path)
        || path
            .extension()
            .is_some_and(|ext| matches!(ext.to_str(), Some("java" | "kt" | "scala" | "jar")))
}
