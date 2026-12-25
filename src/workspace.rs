//! Build complete immutable workspace views off the protocol thread. A snapshot
//! is always installed as a unit. The protocol thread preserves open overlays.
use crate::{
    binary::Libraries,
    import::{self, Plan, Target},
    project::Project,
    syntax::File,
};
use serde_json::Value;
use std::{
    collections::BTreeMap,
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
}

impl Root {
    pub fn new(path: PathBuf, options: &Value) -> Option<Self> {
        if !path.is_absolute() || path.parent().is_none() {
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
        })
    }
}

#[derive(Clone)]
pub struct Folder {
    pub root: Root,
    pub libs: Arc<Libraries>,
    pub targets: Vec<Target>,
    pub builds: Vec<PathBuf>,
    pub stale: bool,
    pub incomplete: bool,
}
impl Folder {
    fn includes(&self, plan: &Plan) -> bool {
        plan.kind == import::Build::Gradle
            && self
                .targets
                .iter()
                .any(|t| t.root != plan.root && t.set.build_root.as_ref() == Some(&plan.root))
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

fn platform(root: Option<&Root>, project: &Project, options: &Value) -> Arc<Libraries> {
    let Some(root) = root else {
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
        return Arc::new(project.libraries_for(&cp, home, release));
    };
    let home = root
        .jdk
        .clone()
        .or_else(|| crate::project::select_home(root.release));
    Arc::new(project.libraries_for(&root.classpath, home, root.release))
}

impl Snapshot {
    pub fn scan(roots: &[Root], options: &Value, force: bool) -> (Self, Vec<Plan>) {
        let mut view = Self::default();
        let mut work = vec![];
        for root in roots {
            let project = Project::discover(&root.path);
            let plans = if root.classpath.is_empty() {
                import::plans(&project)
            } else {
                vec![]
            };
            let libs = platform(Some(root), &project, options);
            view.count += libs.count();
            view.files.extend(project.files);
            let mut folder = Folder {
                root: root.clone(),
                libs,
                builds: plans.iter().map(|p| p.root.clone()).collect(),
                targets: vec![],
                stale: false,
                incomplete: project.incomplete,
            };
            for plan in plans {
                let included = folder.includes(&plan);
                let mut refresh = !included || folder.stale;
                if !included && let Some((targets, stale)) = plan.cached() {
                    refresh = stale;
                    view.cached += targets.len();
                    folder.targets.extend(targets);
                }
                if refresh {
                    folder.stale = true
                }
                if (refresh || force) && root.trust == Some(true) {
                    work.push(plan)
                }
            }
            if !folder.targets.is_empty() {
                let extra = Project::generated(&root.path, &folder.targets);
                view.files.extend(extra.files);
                folder.incomplete |= extra.incomplete;
            }
            view.folders.push(folder);
        }
        view.fallback = if view.folders.len() == 1 {
            view.folders[0].libs.clone()
        } else {
            platform(None, &Project::default(), options)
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
            let mut failed = false;
            for plan in plans.iter().filter(|p| folder.builds.contains(&p.root)) {
                if folder.includes(plan) {
                    continue;
                }
                match plan.import(offline) {
                    Ok((targets, received)) => {
                        self.model_received = Some(received);
                        count += targets.len();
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
                        failed = true;
                        self.failed += 1;
                    }
                }
            }
            if updated {
                let extra = Project::generated(&folder.root.path, &folder.targets);
                folder.incomplete |= extra.incomplete;
                self.files.extend(extra.files);
                folder.stale = false;
            }
            folder.stale |= failed;
        }
        count
    }
}

pub fn folder<'a>(folders: &'a [Folder], uri: &str) -> Option<&'a Folder> {
    folders
        .iter()
        .filter(|s| uri.starts_with(&s.root.uri))
        .max_by_key(|s| s.root.uri.len())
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
