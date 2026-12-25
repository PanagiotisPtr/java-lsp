use super::*;
use crate::{cache, project::Project};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    time::Instant,
};

pub fn input(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    project::VERSION_FILES.contains(&name)
        || matches!(
            name,
            "pom.xml"
                | "settings.xml"
                | "toolchains.xml"
                | "gradlew"
                | "mvnw"
                | "maven.config"
                | "jvm.config"
                | "extensions.xml"
                | ".classpath"
                | ".project"
                | "gradle.properties"
                | "build.properties"
                | "gradle-wrapper.properties"
                | "gradle-wrapper.jar"
                | "verification-metadata.xml"
                | "maven-wrapper.properties"
                | "maven-wrapper.jar"
                | "sbt.json"
                | "plugins.sbt"
                | "build.sbt"
                | "release"
        )
        || name.ends_with(".gradle")
        || name.ends_with(".gradle.kts")
        || name.ends_with(".lockfile")
        || name.ends_with(".versions.toml")
        || name.ends_with(".toml") && path.iter().any(|c| c == "gradle")
        || matches!(
            path.extension().and_then(|s| s.to_str()),
            Some("groovy" | "java" | "kt")
        ) && path.iter().any(|s| s == "buildSrc" || s == "build-logic")
        || name.ends_with(".sbt")
        || name.ends_with(".scala") && path.parent().is_some_and(|p| p.ends_with("project"))
}

#[derive(Clone, Debug)]
pub struct Plan {
    pub root: PathBuf,
    pub kind: Build,
    inputs: Arc<BTreeMap<PathBuf, BTreeSet<PathBuf>>>,
}

// A checkout can hold multiple builds. A module served by an aggregator must
// have one authoritative importer, even when it also contains its own POM.
pub fn plans(project: &Project) -> Vec<Plan> {
    let dirs = project
        .builds
        .iter()
        .filter_map(|p| p.parent())
        .collect::<BTreeSet<_>>();
    let mut maven_modules = HashSet::new();
    for dir in &dirs {
        let Ok(xml) = fs::read_to_string(dir.join("pom.xml")) else {
            continue;
        };
        let Ok(p) = roxmltree::Document::parse(&xml) else {
            continue;
        };
        for name in p
            .descendants()
            .filter(|n| n.has_tag_name("module") || n.has_tag_name("subproject"))
            .filter(|n| {
                n.parent()
                    .is_some_and(|p| p.has_tag_name("modules") || p.has_tag_name("subprojects"))
            })
            .filter_map(|n| n.text())
        {
            if let Ok(path) = dir.join(name.trim()).canonicalize() {
                maven_modules.insert(path);
            }
        }
    }
    let mut builds = Vec::<Plan>::new();
    for dir in dirs {
        let Some(kind) = detect(dir) else { continue };
        let covered = match kind {
            Build::Maven => dir.canonicalize().is_ok_and(|d| maven_modules.contains(&d)),
            Build::Gradle => {
                !dir.join("settings.gradle").exists()
                    && !dir.join("settings.gradle.kts").exists()
                    && builds
                        .iter()
                        .any(|b| b.kind == kind && dir.starts_with(&b.root))
            }
            Build::Sbt => builds.iter().any(|b| {
                b.kind == kind
                    && dir.starts_with(&b.root)
                    && !dir.join("project/build.properties").exists()
            }),
        };
        if !covered {
            builds.push(Plan {
                root: dir.into(),
                kind,
                inputs: Arc::default(),
            })
        }
    }
    let mut inputs = BTreeMap::<_, BTreeSet<_>>::new();
    for file in &project.inputs {
        if let Some(b) = builds.iter().rev().find(|p| file.starts_with(&p.root)) {
            inputs
                .entry(b.root.clone())
                .or_default()
                .insert(file.clone());
        }
    }
    let inputs = Arc::new(inputs);
    for b in &mut builds {
        b.inputs = inputs.clone()
    }
    builds
}

#[derive(Serialize, Deserialize)]
struct Stored {
    fingerprint: [u8; 32],
    model: Model,
    archives: Vec<(PathBuf, u64)>,
}

impl Plan {
    fn fingerprint(&self, model: Option<&Model>) -> [u8; 32] {
        let mut hash = blake3::Hasher::new();
        // Settings can select repositories, profiles and toolchains. Keep
        // only a digest of file identity and environment, never their contents.
        let (vars, settings): (&[_], &[_]) = match self.kind {
            Build::Gradle => (
                &["GRADLE_HOME", "GRADLE_OPTS"],
                &["gradle.properties", "init.gradle", "init.gradle.kts"],
            ),
            Build::Maven => (
                &[
                    "MAVEN_HOME",
                    "MAVEN_OPTS",
                    "MAVEN_ARGS",
                    "JAVA_TOOL_OPTIONS",
                    "JDK_JAVA_OPTIONS",
                ],
                &["settings.xml", "toolchains.xml"],
            ),
            Build::Sbt => (
                &["SBT_HOME", "SBT_OPTS", "COURSIER_CACHE"],
                &["repositories", "global.sbt"],
            ),
        };
        for key in ["JAVA_HOME", "JDK_HOME"].iter().chain(vars) {
            hash.update(
                blake3::hash(std::env::var_os(key).unwrap_or_default().as_encoded_bytes())
                    .as_bytes(),
            );
        }
        if let Some(home) = self.kind.user_home() {
            hash.update(home.as_os_str().as_encoded_bytes());
            for name in settings {
                hash.update(
                    &cache::stamp(&home.join(name))
                        .unwrap_or_default()
                        .to_le_bytes(),
                );
            }
        }
        for set in model.into_iter().flatten() {
            for path in &set.config_files {
                hash.update(path.as_os_str().as_encoded_bytes());
                hash.update(&cache::stamp(path).unwrap_or_default().to_le_bytes());
            }
            for key in &set.config_env {
                hash.update(key.as_bytes());
                hash.update(
                    blake3::hash(std::env::var_os(key).unwrap_or_default().as_encoded_bytes())
                        .as_bytes(),
                );
            }
        }
        // A composite has one dependency graph. Changes in included builds
        // invalidate its snapshot, but unrelated nested builds stay independent.
        let included = model
            .into_iter()
            .flatten()
            .filter_map(|s| s.build_root.as_ref())
            .collect::<BTreeSet<_>>();
        let inputs = self.inputs.iter().filter(|(root, _)| {
            **root == self.root
                || self.kind == Build::Gradle
                    && (model.is_none() && root.starts_with(&self.root)
                        || root
                            .strip_prefix(&self.root)
                            .is_ok_and(|p| p.starts_with("buildSrc"))
                        || included.contains(root)
                        || !included.is_empty()
                            && root.canonicalize().is_ok_and(|r| included.contains(&r)))
        });
        // sbt generates its connection file on a clean checkout. Include it
        // in the saved model even if it did not exist during discovery.
        let mut files = inputs.flat_map(|(_, paths)| paths).collect::<BTreeSet<_>>();
        let bsp = self.root.join(".bsp/sbt.json");
        if self.kind == Build::Sbt && model.is_some() && bsp.is_file() && !bsp.is_symlink() {
            files.insert(&bsp);
        }
        for path in files {
            hash.update(path.as_os_str().as_encoded_bytes());
            if let Ok(meta) = path.metadata()
                && meta.len() <= 8 * 1024 * 1024
                && meta.is_file()
                && let Ok(bytes) = fs::read(path)
            {
                hash.update(blake3::hash(&bytes).as_bytes());
            } else {
                hash.update(&cache::stamp(path).unwrap_or_default().to_le_bytes());
            }
        }
        // Linked checkouts can be outside the initial directory walk.
        if let Some(model) = model {
            let real = self
                .root
                .canonicalize()
                .unwrap_or_else(|_| self.root.clone());
            let linked = model
                .iter()
                .flat_map(|t| std::iter::once(&t.dir).chain(&t.build_root))
                .filter(|dir| !dir.starts_with(&real) && !dir.starts_with(&self.root))
                .collect::<BTreeSet<_>>();
            for dir in linked {
                for file in [
                    "settings.gradle",
                    "settings.gradle.kts",
                    "build.gradle",
                    "build.gradle.kts",
                    "gradle.properties",
                    "gradle/libs.versions.toml",
                    "pom.xml",
                    "build.sbt",
                    "project/build.properties",
                ] {
                    hash.update(
                        &cache::stamp(&dir.join(file))
                            .unwrap_or_default()
                            .to_le_bytes(),
                    );
                }
            }
        }
        *hash.finalize().as_bytes()
    }

    fn location(&self) -> Option<(PathBuf, u64)> {
        let key = cache::hash((&self.root, self.kind));
        Some((
            cache::subdir("models-v7")?.join(format!("{key:016x}.idx")),
            key,
        ))
    }

    pub fn cached(&self, trusted: bool) -> Option<(Vec<Target>, bool)> {
        let (path, key) = self.location()?;
        let stored: Stored = cache::read(&path, key)?;
        let stale = stored.fingerprint != self.fingerprint(Some(&stored.model))
            || stored
                .archives
                .iter()
                .any(|(path, stamp)| cache::stamp(path) != Some(*stamp));
        let mut sets = targets(&self.root, self.kind, stored.model, trusted).ok()?;
        if stale {
            for t in &mut sets {
                t.incomplete = true
            }
        }
        Some((sets, stale))
    }

    pub fn import(&self, offline: bool) -> Result<(Vec<Target>, Instant)> {
        let fingerprint = self.fingerprint(None);
        let model = resolve(&self.root, self.kind, offline)?;
        let received = Instant::now();
        if fingerprint != self.fingerprint(None) {
            return Err("Build inputs changed during import".into());
        }
        let result = targets(&self.root, self.kind, model.clone(), true)?;
        if let Some((path, key)) = self.location() {
            let archives = model
                .iter()
                .flat_map(|t| t.classpath.iter())
                .filter(|path| path.is_file())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .filter_map(|p| Some((p.clone(), cache::stamp(p)?)))
                .collect();
            cache::write(
                &path,
                key,
                &Stored {
                    fingerprint: self.fingerprint(Some(&model)),
                    model,
                    archives,
                },
            );
        }
        Ok((result, received))
    }
}

#[test]
fn nested_builds_do_not_duplicate_modules() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    for d in ["one", "other", "child", "other/sub", "sbt"] {
        fs::create_dir(dir.join(d)).unwrap()
    }
    for (name, xml) in [
        (
            "pom.xml",
            "<project><modules><module>one</module></modules></project>",
        ),
        ("one/pom.xml", "<project/>"),
        ("child/pom.xml", "<project/>"),
        ("other/settings.gradle.kts", ""),
        ("other/sub/build.gradle", ""),
        ("sbt/build.sbt", ""),
        ("build.sbt", ""),
    ] {
        fs::write(dir.join(name), xml).unwrap()
    }
    let builds = plans(&Project::discover(dir));
    assert_eq!(builds.len(), 4);
    assert_eq!(builds[0].kind, Build::Maven);
    assert!(builds.iter().any(|b| b.root.ends_with("child")));
    assert!(
        !builds
            .iter()
            .any(|b| b.root.ends_with("one") || b.root.ends_with("sub"))
    );
}
