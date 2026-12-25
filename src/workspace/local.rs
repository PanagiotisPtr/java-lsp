//! Classpaths for source trees without an imported compiler target.
use super::*;

#[derive(Clone)]
pub(super) struct Local {
    pub uri: String,
    pub main: Arc<Libraries>,
    test: Option<Arc<Libraries>>,
    test_roots: Vec<String>,
    blocked: Vec<(bool, String)>,
}

impl Local {
    pub(super) fn all(&self) -> impl Iterator<Item = &Libraries> + Clone {
        std::iter::once(self.main.as_ref()).chain(self.test.as_deref())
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

pub(super) fn index(root: &Root, project: &Project, count: &mut usize) -> (Local, Vec<Local>) {
    let primary = project.primary(&root.path);
    let default = LocalClasspath::default();
    let mut platforms = BTreeMap::new();
    let mut load = |dir: &Path| {
        let local = project.classpaths.get(dir).unwrap_or(&default);
        let release = root.release.or_else(|| crate::project::release_hint(dir));
        let mut build = || {
            let home = root
                .jdk
                .clone()
                .or_else(|| crate::project::select_home(release));
            let libs = Arc::new(local.libraries_for(&root.classpath, home, release));
            *count += libs.count();
            libs
        };
        let main = if local.entries.is_empty() {
            platforms.entry(release).or_insert_with(build).clone()
        } else {
            build()
        };
        let uri = Url::from_directory_path(dir)
            .map(String::from)
            .unwrap_or_else(|_| root.uri.clone());
        let mut ctx = Local {
            uri,
            main,
            test: None,
            test_roots: vec![],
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
                        Url::from_directory_path(dir.join(rel))
                            .ok()
                            .map(String::from)
                    })
                    .collect();
                ctx.test_roots.push(format!("{}src/test/", ctx.uri));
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
    (default, locals)
}
