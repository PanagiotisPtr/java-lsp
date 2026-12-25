//! Classpaths for source trees without an imported compiler target.
use super::*;

#[derive(Clone)]
pub(super) struct Local {
    pub uri: String,
    pub main: Arc<Libraries>,
    test: Option<Arc<Libraries>>,
    test_roots: Vec<String>,
    pub(super) roots: Vec<String>,
    excluded: Vec<String>,
    filters: crate::project::Filters,
    pub(super) watch: Vec<PathBuf>,
    blocked: Vec<(bool, String)>,
}

impl Local {
    pub(super) fn all(&self) -> impl Iterator<Item = &Libraries> + Clone {
        std::iter::once(self.main.as_ref()).chain(self.test.as_deref())
    }

    pub(super) fn contains(&self, uri: &str) -> bool {
        (self.roots.is_empty() || self.roots.iter().any(|r| uri.starts_with(r)))
            && self.filters.contains(uri)
            && !self.excluded.iter().any(|r| uri.starts_with(r))
    }

    pub fn scope(&self, uri: &str) -> Option<&'static str> {
        if self.test_roots.is_empty() {
            None
        } else if self.test_roots.iter().any(|r| uri.starts_with(r)) {
            Some("test")
        } else {
            Some("main")
        }
    }

    pub fn unresolved(&self, uri: &str) -> impl Iterator<Item = &str> {
        let tests = self.scope(uri) == Some("test");
        self.libraries(uri).missing_names().chain(
            self.blocked
                .iter()
                .filter(move |(test, _)| !*test || tests)
                .map(|(_, n)| n.as_str()),
        )
    }

    pub fn partial(&self) -> bool {
        !self.blocked.is_empty() || self.all().any(|l| !l.unavailable.is_empty())
    }

    pub fn libraries(&self, uri: &str) -> &Arc<Libraries> {
        if self.scope(uri) == Some("test") {
            self.test.as_ref().unwrap_or(&self.main)
        } else {
            &self.main
        }
    }
}

pub(super) fn index(
    root: &Root,
    project: &Project,
    count: &mut usize,
) -> (Local, Vec<Local>, Vec<Target>) {
    let mut targets = Vec::new();
    let primary = project.primary(&root.path);
    let default = LocalClasspath::default();
    let mut platforms = BTreeMap::new();
    let mut load = |dir: &Path| {
        let local = project.classpaths.get(dir).unwrap_or(&default);
        let release = root
            .release
            .or_else(|| crate::project::release_hint(dir))
            .or(local.runtime);
        let selected = local.jdk.as_ref().filter(|_| release == local.runtime);
        let mut build = || {
            let home = root
                .jdk
                .clone()
                .or_else(|| selected.cloned())
                .or_else(|| crate::project::select_home(release));
            let libs = Arc::new(local.libraries_for(&root.classpath, home, release));
            *count += libs.count();
            libs
        };
        let main = if local.entries.is_empty() {
            platforms
                .entry((release, selected))
                .or_insert_with(build)
                .clone()
        } else {
            build()
        };
        let uri = crate::dir_uri(dir).unwrap_or_else(|| root.uri.clone());
        let uris = |paths: &[PathBuf]| paths.iter().filter_map(|p| crate::dir_uri(p)).collect();
        let mut ctx = Local {
            uri,
            main,
            test: None,
            test_roots: vec![],
            roots: uris(&local.source_roots),
            excluded: uris(&local.excluded),
            filters: local.filters.clone(),
            watch: local.watch.iter().cloned().collect(),
            blocked: vec![],
        };
        if root.classpath.is_empty() {
            ctx.blocked.clone_from(&local.blocked);
            if !local.test_entries.is_empty() {
                ctx.test = Some(Arc::new(local.index(
                    &[],
                    ctx.main.home.clone(),
                    release,
                    true,
                )));
            }
            if ctx.test.is_some() || !local.test_roots.is_empty() || ctx.blocked.iter().any(|p| p.0)
            {
                let real = dir.canonicalize().unwrap_or_else(|_| dir.to_owned());
                ctx.test_roots = local
                    .test_roots
                    .iter()
                    .filter_map(|p| {
                        let rel = p.strip_prefix(&real).ok()?;
                        crate::dir_uri(&dir.join(rel))
                    })
                    .collect();
                ctx.test_roots.push(format!("{}src/test/", ctx.uri));
            }
        }
        if let Some(module) = &local.module {
            for (tests, scope, deps) in
                [(false, "main", &module.main), (true, "test", &module.tests)]
            {
                let roots: Vec<_> = local
                    .source_roots
                    .iter()
                    .filter(|r| local.test_roots.contains(r) == tests)
                    .cloned()
                    .collect();
                if roots.is_empty() {
                    continue;
                }
                let libraries = if tests {
                    ctx.test.as_ref().unwrap_or(&ctx.main)
                } else {
                    &ctx.main
                };
                let unresolved = local
                    .blocked
                    .iter()
                    .filter(|(test, _)| tests || !*test)
                    .map(|(_, n)| n.clone())
                    .chain(libraries.missing_names().map(str::to_owned))
                    .collect::<Vec<_>>();
                let incomplete = libraries.home.is_none() || !unresolved.is_empty();
                targets.push(Target {
                    provider: import::Provider::Editor(module.kind),
                    root: module.project.clone(),
                    roots: uris(&roots),
                    set: import::SourceSet {
                        id: format!("{}#{scope}", module.name),
                        dir: dir.to_owned(),
                        scope: scope.into(),
                        roots,
                        unresolved,
                        deps: deps.clone(),
                        jdk: libraries.home.clone(),
                        release: Some(libraries.release),
                        preview: local.preview && local.runtime == Some(libraries.release),
                        kotlin_module: Some(module.name.clone()),
                        ..Default::default()
                    },
                    libraries: libraries.clone(),
                    incomplete,
                });
            }
        }
        ctx
    };
    let default = load(primary);
    // Descendants precede parents when matching an open document.
    let locals = project
        .classpaths
        .keys()
        .rev()
        .filter(|dir| root.classpath.is_empty() && *dir != primary)
        .map(|dir| load(dir))
        .collect();
    (default, locals, targets)
}
