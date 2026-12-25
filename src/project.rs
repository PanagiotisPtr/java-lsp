//! Local discovery is read-only. Never execute commands from workspace files here.
use crate::{
    binary::Libraries,
    cache,
    syntax::File,
    text::{Lang, Text},
};
use rayon::prelude::*;
use std::{
    collections::BTreeMap,
    env, fs,
    path::{Path, PathBuf},
    sync::Arc,
};
use url::Url;

#[derive(Default)]
pub struct Project {
    pub files: BTreeMap<String, Arc<File>>,
    pub jars: Vec<PathBuf>,
    pub builds: Vec<PathBuf>,
    sources: BTreeMap<PathBuf, PathBuf>,
    pub inputs: Vec<PathBuf>,
    pub incomplete: bool,
    pub reused: usize,
    paths: Vec<PathBuf>,
    bytes: u64,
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
pub fn version(value: &str) -> Option<u8> {
    let s = value.trim_matches(['"', ' ']);
    let v = s
        .strip_prefix("1.")
        .unwrap_or(s)
        .split(['.', '-', '_'])
        .next()?
        .parse()
        .ok()?;
    (6..=35).contains(&v).then_some(v)
}
pub fn jdk_version(home: &Path) -> Option<u8> {
    if home.join("jre/lib/rt.jar").is_file() {
        return Some(8);
    }
    let metadata = fs::read_to_string(home.join("release")).ok()?;
    metadata
        .lines()
        .find_map(|s| version(s.strip_prefix("JAVA_VERSION=")?))
}

pub fn select_home(target: Option<u8>) -> Option<PathBuf> {
    let mut homes = vec![];
    if let Some(v) = target {
        for key in [
            format!("JAVA_HOME_{v}"),
            format!("JAVA{v}_HOME"),
            format!("JDK{v}_HOME"),
        ] {
            homes.extend(env::var_os(key).map(PathBuf::from));
        }
    }
    for key in ["JAVA_HOME", "JDK_HOME"] {
        homes.extend(env::var_os(key).map(PathBuf::from));
    }
    let mut others = vec![];
    if let Some(path) = env::var_os("PATH") {
        for dir in env::split_paths(&path).filter(|dir| dir.is_absolute()) {
            if let Ok(java) = fs::canonicalize(dir.join("java"))
                && let Some(home) = java.parent().and_then(Path::parent)
            {
                others.push(home.to_owned())
            }
        }
    }
    let mut dirs = vec![
        PathBuf::from("/Library/Java/JavaVirtualMachines"),
        PathBuf::from("/usr/lib/jvm"),
        PathBuf::from("/opt/java"),
    ];
    if let Some(home) = env::var_os("HOME") {
        for dir in [
            "Library/Java/JavaVirtualMachines",
            ".sdkman/candidates/java",
            ".gradle/jdks",
            ".asdf/installs/java",
            ".jenv/versions",
        ] {
            dirs.push(Path::new(&home).join(dir))
        }
    }
    for dir in dirs {
        for path in entries(&dir) {
            let mac = path.join("Contents/Home");
            others.push(if mac.is_dir() { mac } else { path })
        }
    }
    others.sort_by_cached_key(|home| std::cmp::Reverse(jdk_version(home)));
    homes.extend(others);
    let valid = |p: &Path| p.join("jmods").is_dir() || p.join("jre/lib/rt.jar").is_file();
    if let Some(v) = target
        && let Some(home) = homes.iter().find(|h| valid(h) && jdk_version(h) == Some(v))
    {
        return Some(home.clone());
    }
    homes.into_iter().find(|h| {
        valid(h) && target.is_none_or(|v| jdk_version(h).is_some_and(|actual| actual >= v))
    })
}

pub fn platform(home: &Path, release: u8) -> Vec<PathBuf> {
    match jdk_version(home) {
        Some(v) if v > release => vec![home.join("lib/ct.sym")],
        Some(v) if v < release => vec![],
        Some(8) => ["rt.jar", "jce.jar", "jsse.jar", "charsets.jar"]
            .iter()
            .map(|name| home.join("jre/lib").join(name))
            .collect(),
        _ => entries(&home.join("jmods"))
            .into_iter()
            .filter(|p| p.extension().is_some_and(|e| e == "jmod"))
            .collect(),
    }
}
pub fn classpath_dir(dir: &Path) -> Vec<PathBuf> {
    entries(dir)
        .into_iter()
        .filter(|p| p.extension().is_some_and(|s| s == "jar") && p.is_file() && !p.is_symlink())
        .collect()
}
impl Project {
    pub fn discover(root: &Path) -> Self {
        let mut p = Self::default();
        if root.parent().is_some() && root.is_dir() {
            let real = root.canonicalize().unwrap_or_else(|_| root.to_owned());
            p.scan(&real, root, 0);
            p.load_sources(&real);
            let mut seen = std::collections::HashSet::new();
            p.jars.retain(|p| seen.insert(p.clone()));
        }
        p
    }
    pub fn generated(root: &Path, targets: &[crate::import::Target]) -> Self {
        let mut p = Self::default();
        let dirs: std::collections::BTreeSet<_> = targets
            .iter()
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
                p.scan(root, path, 0);
            }
        }
        p.paths.sort();
        p.paths.dedup();
        if !p.paths.is_empty() {
            p.load_sources(&root.join(".java-lsp-generated"))
        }
        p
    }
    fn scan(&mut self, root: &Path, dir: &Path, depth: u32) {
        if depth > 40 || self.paths.len() >= 80000 || self.bytes > 224 * 1024 * 1024 {
            self.incomplete = true;
            return;
        }
        let mut local = crate::eclipse::libraries(root, dir, &mut self.sources);
        local.extend(crate::eclipse::libraries(
            root,
            &dir.join(".jdtls"),
            &mut self.sources,
        ));
        for path in entries(dir) {
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if !path.is_symlink() && crate::import::input(&path) && path.is_file() {
                self.inputs.push(path.clone());
            }
            if path.is_symlink() || name.starts_with('.') {
                continue;
            }
            if path.is_dir() {
                if root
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
                    self.scan(root, &path, depth + 1)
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
                    ".java-version",
                    ".sdkmanrc",
                ] {
                    let file = dir.join(extra);
                    if file.is_file() && !file.is_symlink() {
                        self.inputs.push(file)
                    }
                }
                self.builds.push(path);
            } else if name.ends_with(".jar")
                && dir.file_name().is_some_and(|n| n == "lib" || n == "libs")
            {
                local.push(path);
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
        self.jars.extend(local);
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

    pub fn libraries_for(
        &self,
        extra: &[PathBuf],
        home: Option<PathBuf>,
        release: Option<u8>,
    ) -> Libraries {
        let release = release
            .or_else(|| home.as_ref().and_then(|h| jdk_version(h)))
            .unwrap_or(21);
        let mut cp = home.as_deref().map_or(Vec::new(), |p| platform(p, release));
        if extra.is_empty() {
            if self.builds.is_empty() {
                cp.extend(self.jars.iter().cloned())
            }
        } else {
            for p in extra {
                if p.is_dir() {
                    cp.extend(classpath_dir(p))
                } else {
                    cp.push(p.clone())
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
    const SCHEMA: u64 = 109;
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
        let (Ok(uri), Ok(s)) = (Url::from_file_path(&source), fs::read_to_string(&source)) else {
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
