//! Local discovery is read-only. Never execute commands from workspace files here.
mod eclipse;
mod graph;
mod idea;
mod jdk;
mod metadata;
mod vscode;
use crate::{
    binary::Libraries,
    cache,
    syntax::File,
    text::{Lang, Text},
};
pub(crate) use eclipse::Filters;
pub use jdk::{VERSION_FILES, jdk_version, platform, release_hint, select_home, version};
pub(crate) use jdk::{installations, jdk_metadata};
pub use metadata::Access;
use rayon::prelude::*;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Default)]
pub struct Project {
    pub files: BTreeMap<String, Arc<File>>,
    pub classpaths: BTreeMap<PathBuf, LocalClasspath>,
    pub builds: Vec<PathBuf>,
    pub inputs: Vec<PathBuf>,
    pub incomplete: bool,
    pub reused: usize,
    paths: Vec<PathBuf>,
    bytes: u64,
    attached: BTreeSet<PathBuf>,
    catalogs: BTreeSet<PathBuf>,
    eclipse: Vec<(String, PathBuf)>,
}
#[derive(Default)]
pub struct LocalClasspath {
    pub module: Option<Module>,
    pub entries: Vec<PathBuf>,
    pub sources: BTreeMap<PathBuf, PathBuf>,
    pub test_entries: BTreeSet<PathBuf>,
    pub test_roots: Vec<PathBuf>,
    pub source_roots: Vec<PathBuf>,
    pub excluded: Vec<PathBuf>,
    pub filters: Filters,
    pub watch: BTreeSet<PathBuf>,
    pub runtime: Option<u8>,
    pub preview: bool,
    pub jdk: Option<PathBuf>,
    pub declared: bool,
    pub needs_trust: bool,
    pub blocked: Vec<(bool, String)>,
}

pub struct Module {
    pub kind: &'static str,
    pub project: PathBuf,
    pub name: String,
    pub main: Vec<String>,
    pub tests: Vec<String>,
}

fn binary_jar(path: &Path) -> bool {
    path.file_name().and_then(|n| n.to_str()).is_some_and(|s| {
        s.ends_with(".jar") && !s.ends_with("-sources.jar") && !s.ends_with("-javadoc.jar")
    })
}
fn entries(dir: &Path) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Ok(read) = dir.read_dir() {
        for e in read.flatten() {
            paths.push(e.path())
        }
    }
    paths.sort();
    paths
}
pub fn classpath_dir(dir: &Path) -> Vec<PathBuf> {
    entries(dir)
        .into_iter()
        .filter(|p| p.extension().is_some_and(|s| s == "jar") && p.is_file() && !p.is_symlink())
        .collect()
}
impl Project {
    pub fn discover(root: &Path) -> Self {
        Self::discover_in(root, &[], Default::default())
    }
    pub fn discover_in(root: &Path, excluded: &[PathBuf], access: Access<'_>) -> Self {
        let mut p = Self::default();
        if root.parent().is_some() && root.is_dir() {
            let real = root.canonicalize().unwrap_or_else(|_| root.to_owned());
            if real.parent().is_none() {
                return p;
            }
            p.scan(&real, root, 0, excluded, access);
            if !p.eclipse.is_empty() {
                eclipse::finish(&mut p, &real, root, access);
            }
            // The build model is authoritative within a managed project.
            for path in p.builds.iter().filter_map(|p| p.parent()) {
                p.classpaths
                    .insert(path.to_owned(), LocalClasspath::default());
            }
            if p.classpaths
                .values()
                .any(|cp| !cp.source_roots.is_empty() || !cp.excluded.is_empty())
            {
                p.paths.retain(|file| {
                    file.ancestors()
                        .find_map(|dir| p.classpaths.get(dir))
                        .is_none_or(|cp| {
                            (cp.source_roots.is_empty()
                                || cp.source_roots.iter().any(|s| file.starts_with(s)))
                                && cp.filters.matches(file)
                                && !cp.excluded.iter().any(|s| file.starts_with(s))
                        })
                });
            }
            p.load_sources(&real);
            for cp in p.classpaths.values_mut() {
                let mut seen = std::collections::HashSet::new();
                cp.entries.retain(|p| seen.insert(p.clone()));
            }
        }
        p
    }
    pub fn primary<'a>(&'a self, root: &'a Path) -> &'a Path {
        // A single unmanaged project may be opened from a containing folder.
        if self.classpaths.len() == 1 && self.builds.is_empty() {
            self.classpaths.first_key_value().unwrap().0.as_path()
        } else {
            root
        }
    }
    pub fn generated(
        root: &Path,
        targets: &[crate::import::Target],
        excluded: &[PathBuf],
        linked: &[PathBuf],
    ) -> Self {
        let mut p = Self::default();
        let dirs: std::collections::BTreeSet<_> = targets
            .iter()
            .filter(|t| t.build().is_some())
            .flat_map(|t| t.set.roots.iter().chain(&t.set.generated))
            .filter(|p| {
                p.is_dir()
                    && p.strip_prefix(root).is_ok_and(|r| {
                        r.iter().any(|c| {
                            matches!(
                                c.to_str(),
                                Some("build" | "target" | "out" | "vendor" | "dist")
                            )
                        })
                    })
            })
            .collect();
        for path in dirs {
            if path
                .canonicalize()
                .is_ok_and(|p| root.canonicalize().is_ok_and(|r| p.starts_with(r)))
            {
                p.scan(root, path, 0, excluded, Default::default());
            }
        }
        // Linked project roots have already been checked by the importer.
        // Discover only the declared sources, never new builds from here.
        for path in linked {
            p.scan(path, path, 0, excluded, Default::default());
        }
        p.paths.sort();
        p.paths.dedup();
        if !p.paths.is_empty() {
            p.load_sources(&root.join(".java-lsp-generated"))
        }
        p
    }
    fn scan(
        &mut self,
        root: &Path,
        dir: &Path,
        depth: u32,
        excluded: &[PathBuf],
        access: Access<'_>,
    ) {
        if self.attached.contains(dir) || excluded.iter().any(|d| dir.starts_with(d)) {
            return;
        }
        if depth > 40 || self.paths.len() >= 80000 || self.bytes > 224 * 1024 * 1024 {
            self.incomplete = true;
            return;
        }
        let paths = entries(dir);
        if !access.explicit
            && paths
                .iter()
                .any(|p| p.ends_with(".idea") || p.extension().is_some_and(|e| e == "iml"))
        {
            idea::load(self, root, dir, &paths, access);
        }
        let mut local = self.classpaths.remove(dir).unwrap_or_default();
        if local.module.is_none()
            && paths.iter().any(|p| p.ends_with(".classpath"))
            && paths.iter().any(|p| p.ends_with(".project"))
            && let Some(name) = eclipse::describe(root, dir, &mut local, access)
        {
            self.attached.extend(local.excluded.iter().cloned());
            if self.eclipse.len() < 1024 {
                self.eclipse.push((name, dir.to_owned()));
            } else {
                self.incomplete = true;
            }
        } else if local.module.is_none() {
            eclipse::load(root, dir, &mut local, access);
            eclipse::load(root, &dir.join(".jdtls"), &mut local, access);
            vscode::load(root, dir, &mut local, access);
        }
        // Unpacked source attachments are dependencies, not editable project files.
        self.attached.extend(local.attachments(dir));
        if local.declared
            || !local.test_roots.is_empty()
            || !local.source_roots.is_empty()
            || !local.excluded.is_empty()
            || local.runtime.is_some()
        {
            self.classpaths.insert(dir.to_owned(), local);
        }
        for path in paths {
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if !path.is_symlink() && crate::import::input(&path) && path.is_file() {
                self.inputs.push(path.clone());
                if name == ".classpath"
                    || VERSION_FILES.contains(&name) && release_hint(dir).is_some()
                {
                    self.classpaths.entry(dir.to_owned()).or_default();
                }
            }
            if path.is_symlink() || name.starts_with('.') {
                continue;
            }
            if path.is_dir() {
                if dir
                    .ancestors()
                    .find_map(|dir| self.classpaths.get(dir))
                    .is_some_and(|cp| cp.source_roots.iter().any(|s| s.starts_with(&path)))
                    || root
                        .file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| matches!(n, "src" | "java" | "kotlin" | "scala"))
                    || dir
                        .strip_prefix(root)
                        .unwrap_or(dir)
                        .iter()
                        .any(|c| c == "src")
                    || !matches!(
                        name,
                        "target" | "build" | "out" | "node_modules" | "vendor" | "dist"
                    )
                {
                    self.scan(root, &path, depth + 1, excluded, access)
                }
            } else if matches!(
                name,
                "pom.xml"
                    | "build.gradle"
                    | "build.gradle.kts"
                    | "build.sbt"
                    | "settings.gradle"
                    | "settings.gradle.kts"
            ) {
                for extra in [
                    ".mvn/wrapper/maven-wrapper.properties",
                    ".mvn/maven.config",
                    ".mvn/settings.xml",
                    ".mvn/jvm.config",
                    ".mvn/wrapper/maven-wrapper.jar",
                    ".mvn/extensions.xml",
                    ".bsp/sbt.json",
                ] {
                    let file = dir.join(extra);
                    if file.is_file() && !file.is_symlink() {
                        self.inputs.push(file)
                    }
                }
                self.builds.push(path);
            } else if binary_jar(&path) {
                // A distribution may group dependencies in version or platform
                // subfolders under lib. Do not cross a nested project boundary.
                for (i, ancestor) in dir.ancestors().take(depth as usize + 1).enumerate() {
                    if ancestor
                        .file_name()
                        .is_some_and(|n| n == "lib" || n == "libs" || n == "jars")
                    {
                        let owner = if depth as usize == i {
                            ancestor
                        } else {
                            ancestor.parent().unwrap_or(ancestor)
                        };
                        let cp = self.classpaths.entry(owner.to_owned()).or_default();
                        if !cp.declared {
                            cp.entries.push(path);
                        }
                        break;
                    }
                    if self.classpaths.contains_key(ancestor) {
                        break;
                    }
                }
            } else if Lang::from_uri(name).is_some() && !name.ends_with(".kts") {
                if self.paths.len() >= 80000 || self.bytes > 224 * 1024 * 1024 {
                    self.incomplete = true;
                    return;
                }
                let Ok(meta) = path.metadata() else {
                    self.incomplete = true;
                    continue;
                };
                if !meta.is_file() || meta.len() > 2 * 1024 * 1024 {
                    self.incomplete = true;
                    continue;
                }
                self.bytes += meta.len();
                self.paths.push(path);
            }
        }
    }
    fn load_sources(&mut self, root: &Path) {
        let cache_dir = cache::subdir(&format!("outlines-v1/{:016x}", cache::hash(root)));
        let mut shards = vec![vec![]; 64];
        for path in std::mem::take(&mut self.paths) {
            let bucket = cache::hash(&path) as usize % shards.len();
            shards[bucket].push(path)
        }
        let workers = std::thread::available_parallelism()
            .map_or(2, |n| n.get().saturating_sub(2).clamp(1, 6));
        let load = |(shard, paths): (usize, Vec<PathBuf>)| {
            let path = cache_dir
                .as_ref()
                .map(|dir| dir.join(format!("{shard}.idx")));
            load_shard(path.as_deref(), paths)
        };
        let results: Vec<_> =
            if let Ok(pool) = rayon::ThreadPoolBuilder::new().num_threads(workers).build() {
                pool.install(|| shards.into_par_iter().enumerate().map(load).collect())
            } else {
                shards.into_iter().enumerate().map(load).collect()
            };
        for (files, reused, incomplete) in results {
            self.reused += reused;
            self.incomplete |= incomplete;
            self.files
                .extend(files.into_iter().map(|(_, f)| (f.uri.clone(), Arc::new(f))))
        }
    }
}
impl LocalClasspath {
    fn attachments(&self, dir: &Path) -> Vec<PathBuf> {
        if self.sources.is_empty() {
            return vec![];
        }
        let Ok(real) = dir.canonicalize() else {
            return vec![];
        };
        self.sources
            .values()
            .filter(|p| p.is_dir() && *p != &real)
            .filter_map(|p| Some(dir.join(p.strip_prefix(&real).ok()?)))
            .collect()
    }

    pub fn libraries_for(
        &self,
        extra: &[PathBuf],
        home: Option<PathBuf>,
        release: Option<u8>,
    ) -> Libraries {
        self.index(extra, home, release, false)
    }

    pub fn index(
        &self,
        extra: &[PathBuf],
        home: Option<PathBuf>,
        release: Option<u8>,
        tests: bool,
    ) -> Libraries {
        let release = release
            .or_else(|| home.as_ref().and_then(|h| jdk_version(h)))
            .unwrap_or(21);
        let mut cp = home.as_deref().map_or(Vec::new(), |p| platform(p, release));
        if extra.is_empty() {
            cp.extend(
                self.entries
                    .iter()
                    .filter(|p| tests || !self.test_entries.contains(*p))
                    .cloned(),
            )
        } else {
            for p in extra {
                cp.push(p.clone());
                if p.is_dir() {
                    cp.extend(classpath_dir(p))
                }
            }
        }
        let mut libs = Libraries::index_for(cp, release, home);
        libs.sources.clone_from(&self.sources);
        libs
    }
}

// Batch small outlines so opening a workspace doesn't require a second file
// descriptor per source file. Each digest is still checked independently.
type Outline = ([u8; 32], File);
fn load_shard(path: Option<&Path>, paths: Vec<PathBuf>) -> (Vec<Outline>, usize, bool) {
    // Change the schema when the persisted declaration model or lowering changes.
    const SCHEMA: u64 = 112;
    let key = cache::hash((SCHEMA, path));
    let old: Vec<Outline> = path.and_then(|p| cache::read(p, key)).unwrap_or_default();
    let mut previous: BTreeMap<_, _> = old
        .into_iter()
        .map(|(h, f)| (f.uri.clone(), (h, f)))
        .collect();
    let mut files = Vec::with_capacity(paths.len());
    let mut reused = 0;
    let mut incomplete = false;
    for source in paths {
        let (Some(uri), Ok(s)) = (crate::file_uri(&source), fs::read_to_string(&source)) else {
            incomplete = true;
            continue;
        };
        let digest = *blake3::hash(s.as_bytes()).as_bytes();
        let Some(lang) = Lang::from_uri(uri.as_str()) else {
            incomplete = true;
            continue;
        };
        let file = if let Some((_, mut f)) = previous
            .remove(uri.as_str())
            .filter(|(h, f)| *h == digest && f.text.lang == lang && f.ver.is_none())
        {
            f.text.source = s;
            reused += 1;
            f
        } else {
            File::parse(uri.as_str(), Text::new(s, lang), None)
        };
        incomplete |= file.text.timed_out();
        files.push((digest, file));
    }
    if !incomplete
        && (reused != files.len() || !previous.is_empty())
        && let Some(path) = path
    {
        cache::write(path, key, &files);
    }
    (files, reused, incomplete)
}

#[test]
fn caches_only_unchanged_sources_and_recovers() {
    let dir = tempfile::tempdir().unwrap();
    let idx = dir.path().join("test.idx");
    let a = dir.path().join("A.java");
    let b = dir.path().join("B.java");
    fs::write(&a, "class A {}").unwrap();
    fs::write(&b, "class B {}").unwrap();
    let get = || load_shard(Some(&idx), vec![a.clone(), b.clone()]);
    assert_eq!(get().1, 0);
    assert_eq!(get().1, 2);
    fs::write(&a, "class C {}").unwrap();
    let (files, hits, broken) = get();
    assert_eq!(hits, 1);
    assert!(!broken);
    assert_eq!(files[0].1.classes[0].name, "C");
    assert_eq!(files[1].1.text.word(1), "B");
    fs::write(&idx, "broken").unwrap();
    assert_eq!(get().1, 0);
    assert_eq!(get().1, 2);
}

#[test]
fn output_directory_names_inside_packages() {
    let dir = tempfile::tempdir().unwrap();
    for folder in ["src/main/java/com/build/vendor", "build", "target"] {
        let path = dir.path().join(folder);
        fs::create_dir_all(&path).unwrap();
        fs::write(
            path.join("Api.java"),
            "package com.build.vendor; class Api {}",
        )
        .unwrap();
    }
    let project = Project::discover(dir.path());
    assert_eq!(project.files.len(), 1);
    for root in ["src", "src/main/java"] {
        let direct = Project::discover(&dir.path().join(root));
        assert_eq!(direct.files.len(), 1);
    }
    assert_eq!(
        project.files.values().next().unwrap().classes[0].name,
        "com.build.vendor.Api"
    )
}
