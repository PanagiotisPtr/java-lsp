//! Determine the exact library version without executing a build or guessing a
//! version from a class name. A shaded JAR can contain many pom.properties.
use super::*;
use crate::cache;
use lru::LruCache;
use std::{
    env,
    io::{BufReader, Read},
    sync::{LazyLock, Mutex},
};
use zip::ZipArchive;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Artifact {
    pub group: String,
    pub name: String,
    pub version: String,
}

impl Artifact {
    pub fn new(group: &str, name: &str, version: &str) -> Option<Self> {
        [group, name, version]
            .iter()
            .all(|s| {
                (1..=240).contains(&s.len())
                    && !s.starts_with('.')
                    && !s.ends_with('.')
                    && !s.contains("..")
                    && s.bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b".-_+".contains(&c))
            })
            .then(|| Self {
                group: group.into(),
                name: name.into(),
                version: version.into(),
            })
    }
    pub fn parse(id: &str) -> Option<Self> {
        let (group, rest) = id.split_once(':')?;
        let (name, version) = rest.split_once(':')?;
        Self::new(group, name, version)
    }
    pub fn managed(libs: &Libraries, path: &Path) -> Option<Self> {
        libs.artifacts
            .get(path)
            .and_then(|id| Self::parse(id))
            .or_else(|| Self::repository(path))
    }
    pub fn id(&self) -> String {
        format!("{}:{}:{}", self.group, self.name, self.version)
    }
    pub fn stem(&self) -> String {
        format!("{}-{}", self.name, self.version)
    }
    pub fn classifier(&self, archive: &Path) -> &'static str {
        if archive
            .file_stem()
            .and_then(|s| s.to_str())
            .and_then(|stem| stem.strip_suffix("-tests"))
            .is_some_and(|s| s == self.stem())
        {
            "test-sources"
        } else {
            "sources"
        }
    }
    pub fn relative(&self) -> PathBuf {
        PathBuf::from(self.group.replace('.', "/"))
            .join(&self.name)
            .join(&self.version)
    }
    pub fn repository(path: &Path) -> Option<Self> {
        let version_dir = path.parent()?;
        let path_str = path.to_str()?;
        let id = if let Some((_, suffix)) = path_str.split_once("/files-2.1/") {
            let mut parts = suffix.split('/');
            Self::new(parts.next()?, parts.next()?, parts.next()?)?
        } else {
            let artifact = version_dir.parent()?;
            let prefix = artifact.parent()?.to_str()?;
            let group = ["/repository/", "/maven2/", "/repo/"]
                .iter()
                .find_map(|sep| prefix.rsplit_once(sep).map(|p| p.1))?;
            Self::new(
                &group.replace('/', "."),
                artifact.file_name()?.to_str()?,
                version_dir.file_name()?.to_str()?,
            )?
        };
        let stem = path.file_stem()?.to_str()?;
        (stem == id.stem() || id.classifier(path) == "test-sources").then_some(id)
    }

    fn metadata(path: &Path) -> Option<Self> {
        let mut zip = ZipArchive::new(BufReader::new(fs::File::open(path).ok()?)).ok()?;
        let stem = path.file_stem()?.to_str()?.trim_end_matches("-sources");
        let poms: Vec<_> = zip
            .file_names()
            .enumerate()
            .filter(|(_, name)| {
                name.as_ref().is_ok_and(|s| {
                    s.starts_with("META-INF/maven/") && s.ends_with("/pom.properties")
                })
            })
            .take(512)
            .map(|(i, _)| i)
            .collect();
        let mut found = None;
        for i in poms {
            let Ok(entry) = zip.by_index(i) else { continue };
            if entry.size() > 16384 {
                continue;
            }
            let mut text = String::new();
            if entry.take(16384).read_to_string(&mut text).is_err() {
                continue;
            }
            let property = |key| {
                text.lines()
                    .filter_map(|s| s.split_once('='))
                    .find(|(k, _)| k.trim() == key)
                    .map(|(_, v)| v.trim())
                    .unwrap_or_default()
            };
            if let Some(id) = Self::new(
                property("groupId"),
                property("artifactId"),
                property("version"),
            ) {
                if stem == id.stem() {
                    return Some(id);
                }
                found = Some(if found.is_none() { Some(id) } else { None });
            }
        }
        found.flatten()
    }

    pub fn identify(path: &Path) -> Option<Self> {
        if path.extension()? != "jar" {
            return None;
        }
        if let Some(id) = Self::repository(path) {
            return Some(id);
        }
        static IDS: LazyLock<Mutex<LruCache<u64, Option<Artifact>>>> =
            LazyLock::new(|| Mutex::new(LruCache::new(128.try_into().unwrap())));
        let key = cache::stamp(path)?;
        if let Some(hit) = IDS.lock().ok()?.get(&key).cloned() {
            return hit;
        }
        let result = Self::metadata(path);
        IDS.lock().ok()?.put(key, result.clone());
        result
    }
}

fn hashed(dir: &Path, file: &str) -> Option<PathBuf> {
    dir.read_dir()
        .ok()?
        .flatten()
        .map(|p| p.path())
        .filter(|p| !p.is_symlink())
        .map(|p| p.join(file))
        .find(|p| p.is_file() && !p.is_symlink())
}

/// Search adjacent sources, build-tool caches and previous verified downloads.
/// This path also runs offline and never invokes an executable.
pub fn local(libs: &Libraries, archive: &Path) -> Vec<PathBuf> {
    let Some(stem) = archive.file_stem().and_then(|s| s.to_str()) else {
        return vec![];
    };
    let mut found = vec![];
    let id = Artifact::managed(libs, archive).or_else(|| Artifact::identify(archive));
    let mut add = |p: PathBuf| {
        if p.is_file() && !p.is_symlink() && !found.contains(&p) {
            // A copied JAR might have the same filename as a different
            // release. Reject conflicting manifest coordinates when present.
            if let Some(ref expected) = id
                && let Some(actual) = Artifact::identify(&p)
                && &actual != expected
            {
                return;
            }
            found.push(p)
        }
    };
    let name = format!("{stem}-sources.jar");
    add(archive.with_file_name(&name));
    for suffix in ["-src.jar", "-sources.zip", "-src.zip"] {
        add(archive.with_file_name(format!("{stem}{suffix}")));
    }
    if archive.components().any(|c| c.as_os_str() == "files-2.1")
        && let Some(base) = archive.parent().and_then(Path::parent)
        && let Some(p) = hashed(base, &name)
    {
        add(p)
    }
    if let Some(ref id) = id {
        let name = format!("{}-{}.jar", id.stem(), id.classifier(archive));
        add(archive.with_file_name(&name));
        if let Some(home) = env::var_os("HOME").map(PathBuf::from) {
            let env_dir = |var, default: &str| {
                env::var_os(var)
                    .map(PathBuf::from)
                    .filter(|p| p.is_absolute())
                    .unwrap_or_else(|| home.join(default))
            };
            let relative = id.relative().join(&name);
            add(env_dir("MAVEN_REPO_LOCAL", ".m2/repository").join(&relative));
            let gradle = env_dir("GRADLE_USER_HOME", ".gradle")
                .join("caches/modules-2/files-2.1")
                .join(&id.group)
                .join(&id.name)
                .join(&id.version);
            if let Some(p) = hashed(&gradle, &name) {
                add(p)
            }
            add(env_dir("IVY_HOME", ".ivy2")
                .join("cache")
                .join(&id.group)
                .join(&id.name)
                .join("srcs")
                .join(&name));
            for base in [
                env_dir("COURSIER_CACHE", ".cache/coursier/v1"),
                home.join("Library/Caches/Coursier/v1"),
            ] {
                for repo in ["repo.maven.apache.org", "repo1.maven.org"] {
                    add(base.join("https").join(repo).join("maven2").join(&relative));
                }
            }
        }
    }
    if let Some(p) = super::central::cached(archive) {
        // This pair has already been checked against the repository.
        found.insert(0, p);
    }
    found
}
