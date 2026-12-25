//! Explicitly trusted build imports. No build is started from a document path.
//! Output stays private to the importing process and is never echoed to the client.
mod discover;
pub mod download;
mod gradle;
pub use discover::{Plan, input, plans};
mod maven;
mod sbt;
#[cfg(test)]
mod tests;
mod tool;
use crate::{Result, binary::Libraries, project};
use gradle::gradle;
use maven::maven;
use sbt::sbt;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Arc,
    thread,
    time::{Duration, Instant},
};
use url::Url;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Build {
    Gradle,
    Maven,
    Sbt,
}
pub fn detect(root: &Path) -> Option<Build> {
    if [
        "settings.gradle",
        "settings.gradle.kts",
        "build.gradle",
        "build.gradle.kts",
    ]
    .iter()
    .any(|name| root.join(name).is_file())
    {
        Some(Build::Gradle)
    } else if root.join("pom.xml").is_file() {
        Some(Build::Maven)
    } else if root.join("build.sbt").is_file() {
        Some(Build::Sbt)
    } else {
        None
    }
}

/// A tool-neutral source set. Persist only the information needed for analysis,
/// never raw command output, repository URLs or credentials.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SourceSet {
    pub id: String,
    pub dir: PathBuf,
    pub build_root: Option<PathBuf>,
    pub scope: String,
    pub roots: Vec<PathBuf>,
    pub generated: Vec<PathBuf>,
    pub outputs: Vec<PathBuf>,
    pub classpath: Vec<PathBuf>,
    // Managed archives whose location does not identify their coordinate.
    pub artifacts: BTreeMap<PathBuf, String>,
    pub unresolved: Vec<String>,
    pub deps: Vec<String>,
    pub jdk: Option<PathBuf>,
    pub release: Option<u8>,
    pub scala: Option<String>,
    pub kotlin: Option<String>,
    pub kotlin_module: Option<String>,
    pub kotlin_flags: Vec<String>,
    pub preview: bool,
    // Settings chosen by the launcher (possibly outside the checkout).
    // Only paths and names are persistent, never settings or values.
    pub config_files: Vec<PathBuf>,
    pub config_env: Vec<String>,
}
pub type Model = Vec<SourceSet>;

// Editor projects share analysis targets without a build command.
#[derive(Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(untagged)]
pub enum Provider {
    Build(Build),
    Editor(&'static str),
}

impl Target {
    pub fn same_project(&self, other: &Self) -> bool {
        self.provider == other.provider && self.root == other.root
    }
    pub fn build(&self) -> Option<Build> {
        match self.provider {
            Provider::Build(kind) => Some(kind),
            Provider::Editor(_) => None,
        }
    }
}

#[derive(Clone)]
pub struct Target {
    pub provider: Provider,
    pub root: PathBuf,
    pub set: SourceSet,
    pub roots: Vec<String>,
    pub libraries: Arc<Libraries>,
    pub incomplete: bool,
}

// Compiler options can be supplied as flags independently of build-tool defaults.
pub fn javac_release(args: &[&str]) -> Option<u8> {
    ["--release", "--target", "-target", "--source", "-source"]
        .into_iter()
        .find_map(|name| {
            args.iter().enumerate().rev().find_map(|(i, arg)| {
                let value = if *arg == name {
                    *args.get(i + 1)?
                } else {
                    arg.strip_prefix(name)?.strip_prefix('=')?
                };
                project::version(value)
            })
        })
}

fn targets(root: &Path, kind: Build, mut sets: Model, trusted: bool) -> Result<Vec<Target>> {
    if sets.is_empty() {
        return Err("No build targets".into());
    }
    let real = root.canonicalize().unwrap_or_else(|_| root.to_owned());
    let mut outputs = HashMap::new();
    for set in &mut sets {
        for p in set
            .roots
            .iter_mut()
            .chain(&mut set.generated)
            .chain(&mut set.outputs)
            .chain(&mut set.classpath)
            .chain(std::iter::once(&mut set.dir))
            .chain(set.build_root.iter_mut())
        {
            if let Ok(local) = p.strip_prefix(&real) {
                *p = root.join(local)
            }
        }
        set.artifacts = std::mem::take(&mut set.artifacts)
            .into_iter()
            .map(|(p, id)| {
                (
                    p.strip_prefix(&real)
                        .map(|local| root.join(local))
                        .unwrap_or(p),
                    id,
                )
            })
            .collect();
        if set.id.is_empty() {
            set.id = format!("{}#{}", set.dir.display(), set.scope)
        }
        for path in &set.outputs {
            outputs.insert(path.clone(), set.id.clone());
        }
    }
    let mut indexes = HashMap::new();
    let mut ids = std::collections::HashSet::new();
    for set in &sets {
        if !ids.insert(&set.id)
            || !set.dir.is_absolute()
            || set.roots.iter().any(|r| !r.is_absolute())
        {
            return Err("Invalid build model".into());
        }
    }
    let mut targets = vec![];
    let mut homes = HashMap::new();
    let hint = project::release_hint(root);
    for mut set in sets {
        if set.release.is_none() && set.jdk.is_none() {
            set.release = hint;
        }
        let home = set
            .jdk
            .take()
            .filter(|h| {
                let usable =
                    project::jdk_version(h).is_some_and(|v| set.release.is_none_or(|r| v >= r));
                if !usable {
                    set.unresolved
                        .push("Configured JDK cannot provide the requested Java release".into());
                }
                usable
            })
            .or_else(|| {
                homes
                    .entry(set.release)
                    .or_insert_with(|| project::select_home(set.release))
                    .clone()
            });
        let release = set
            .release
            .or_else(|| home.as_ref().and_then(|h| project::jdk_version(h)))
            .unwrap_or(21);
        let mut incomplete = home.is_none() || !set.unresolved.is_empty();
        let mut cp = home
            .as_ref()
            .map_or_else(Vec::new, |p| project::platform(p, release));
        set.jdk = home;
        set.release = Some(release);
        for path in &set.classpath {
            if let Some(dep) = outputs.get(path) {
                if dep != &set.id && !set.deps.contains(dep) {
                    set.deps.push(dep.clone())
                }
            } else if path.is_dir() {
                if trusted || path.canonicalize().is_ok_and(|p| p.starts_with(&real)) {
                    cp.push(path.clone());
                } else {
                    incomplete = true;
                }
            } else if path.extension().is_some_and(|s| s == "jar") {
                if path.is_file() {
                    cp.push(path.clone())
                } else {
                    incomplete = true;
                    if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                        set.unresolved.push(name.into());
                    }
                }
            }
        }
        let artifacts = std::mem::take(&mut set.artifacts);
        let libraries = indexes
            .entry((cp.clone(), release, artifacts))
            .or_insert_with_key(|(_, _, artifacts)| {
                let mut libs = Libraries::index_for(cp, release, set.jdk.clone());
                libs.artifacts.clone_from(artifacts);
                Arc::new(libs)
            })
            .clone();
        incomplete |= !libraries.unavailable.is_empty();
        set.unresolved
            .extend(libraries.missing_names().map(str::to_owned));
        let roots = set
            .roots
            .iter()
            .chain(&set.generated)
            .filter_map(|path| {
                if path.is_file() {
                    crate::file_uri(path)
                } else {
                    crate::dir_uri(path)
                }
            })
            .collect();
        targets.push(Target {
            provider: Provider::Build(kind),
            root: root.into(),
            set,
            roots,
            libraries,
            incomplete,
        })
    }
    Ok(targets)
}

#[cfg(test)]
fn load(root: &Path, kind: Build, offline: bool) -> Result<Vec<Target>> {
    targets(root, kind, resolve(root, kind, offline)?, true)
}
fn resolve(root: &Path, kind: Build, offline: bool) -> Result<Model> {
    let dir = tempfile::tempdir()?;
    let model = match kind {
        Build::Gradle => gradle(root, dir.path(), offline)?,
        Build::Maven => maven(root, dir.path(), offline)?,
        Build::Sbt => sbt(root, dir.path(), offline)?,
    };
    Ok(model)
}

fn run(cmd: &mut Command) -> Result<()> {
    use std::os::unix::process::CommandExt;
    let mut child = cmd.process_group(0).spawn()?;
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            if status.success() {
                return Ok(());
            }
            return Err("Build import failed".into());
        }
        if start.elapsed() > Duration::from_secs(120) {
            let _ = nix::sys::signal::killpg(
                nix::unistd::Pid::from_raw(child.id() as i32),
                nix::sys::signal::Signal::SIGKILL,
            );
            let _ = child.wait();
            return Err("Build import timed out".into());
        }
        thread::sleep(Duration::from_millis(50));
    }
}
