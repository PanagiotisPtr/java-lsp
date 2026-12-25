use super::entries;
use std::{
    env, fs,
    path::{Path, PathBuf},
};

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
pub(crate) fn jdk_metadata(home: &Path) -> Option<String> {
    let file = home.join("release");
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > 256 * 1024 {
        return None;
    }
    fs::read_to_string(file).ok()
}
pub fn jdk_version(home: &Path) -> Option<u8> {
    if home.join("jre/lib/rt.jar").is_file() {
        return Some(8);
    }
    let metadata = jdk_metadata(home)?;
    metadata
        .lines()
        .find_map(|s| version(s.strip_prefix("JAVA_VERSION=")?))
}

pub const VERSION_FILES: [&str; 5] = [
    ".java-version",
    ".sdkmanrc",
    ".tool-versions",
    ".mise.toml",
    "mise.toml",
];

// Project declarations are data. Never source scripts or execute a JDK path
// taken from an untrusted version file.
pub fn release_hint(root: &Path) -> Option<u8> {
    VERSION_FILES.into_iter().find_map(|name| {
        let path = root.join(name);
        let meta = path.symlink_metadata().ok()?;
        if !meta.is_file() || meta.len() > 64 * 1024 {
            return None;
        }
        let data = fs::read_to_string(path).ok()?;
        let mut tools = false;
        for line in data.lines() {
            let line = line.split('#').next()?.trim();
            if line.is_empty() {
                continue;
            }
            if line.starts_with('[') {
                tools = line == "[tools]";
                continue;
            }
            let spec = match name {
                ".java-version" => line,
                ".tool-versions" => {
                    let mut parts = line.split_whitespace();
                    if parts.next() != Some("java") {
                        continue;
                    }
                    parts.next()?
                }
                _ => {
                    let Some((key, value)) = line.split_once('=') else {
                        continue;
                    };
                    if !(key.trim() == "java" && (name == ".sdkmanrc" || tools)
                        || key.trim() == "tools.java" && name.ends_with("toml"))
                    {
                        continue;
                    }
                    value.trim().trim_matches(['"', '\''])
                }
            };
            if !spec
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-+".contains(&b))
            {
                return None;
            }
            return spec.split('-').find_map(|s| {
                let part = s.trim_start_matches(|c: char| c.is_ascii_alphabetic());
                version(part.split(['+', 'u']).next()?).filter(|v| (8..=25).contains(v))
            });
        }
        None
    })
}

fn bundle(home: PathBuf) -> PathBuf {
    let mac = home.join("Contents/Home");
    if mac.is_dir() { mac } else { home }
}

pub fn select_home(target: Option<u8>) -> Option<PathBuf> {
    let mut homes = Vec::new();
    if let Some(v) = target {
        let arch = if cfg!(target_arch = "aarch64") {
            "ARM64"
        } else {
            "X64"
        };
        for key in [
            format!("JAVA_HOME_{v}"),
            format!("JAVA_HOME_{v}_{arch}"),
            format!("JAVA{v}_HOME"),
            format!("JDK{v}_HOME"),
            format!("JDK{v}"),
        ] {
            homes.extend(env::var_os(key).map(PathBuf::from));
        }
    }
    for key in ["JAVA_HOME", "JDK_HOME"] {
        homes.extend(env::var_os(key).map(PathBuf::from));
    }
    let valid = |p: &Path| p.join("jmods").is_dir() || p.join("jre/lib/rt.jar").is_file();
    let mut fallback = None;
    for home in homes.into_iter().filter(|h| h.is_absolute()).map(bundle) {
        if !valid(&home) {
            continue;
        }
        let release = jdk_version(&home);
        if release.is_some() && (target.is_none() || release == target) {
            return Some(home);
        }
        if release > target {
            fallback.get_or_insert(home);
        }
    }
    let others = installations(target);
    let installed = others
        .into_iter()
        .filter(|h| valid(h))
        .filter_map(|h| Some((jdk_version(&h)?, h)));
    let mut newest = None;
    for (release, home) in installed {
        if Some(release) == target {
            return Some(home);
        }
        if Some(release) > target && newest.as_ref().is_none_or(|(v, _)| release > *v) {
            newest = Some((release, home));
        }
    }
    fallback.or_else(|| newest.map(|(_, h)| h))
}

pub(crate) fn installations(target: Option<u8>) -> Vec<PathBuf> {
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
        PathBuf::from("/usr/jdk"),
        PathBuf::from("/usr/java"),
        PathBuf::from("/usr/local/lib/jvm"),
        PathBuf::from("/opt/java"),
    ];
    let user = env::var_os("HOME").map(PathBuf::from);
    if let Some(home) = &user {
        dirs.push(home.join("Library/Java/JavaVirtualMachines"));
        dirs.push(home.join(".jdks"));
        dirs.push(home.join(".m2/jdks"));
    }
    for (variable, default, path) in [
        ("SDKMAN_DIR", ".sdkman", "candidates/java"),
        ("GRADLE_USER_HOME", ".gradle", "jdks"),
        ("ASDF_DATA_DIR", ".asdf", "installs/java"),
        ("JENV_ROOT", ".jenv", "versions"),
        ("JABBA_HOME", ".jabba", "jdk"),
        ("MISE_DATA_DIR", ".local/share/mise", "installs/java"),
    ] {
        if let Some(base) = env::var_os(variable)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| user.as_ref().map(|h| h.join(default)))
        {
            dirs.push(base.join(path));
        }
    }
    if cfg!(target_os = "macos") {
        for brew in ["/opt/homebrew/opt", "/usr/local/opt"] {
            for name in
                std::iter::once("openjdk".to_owned()).chain(target.map(|v| format!("openjdk@{v}")))
            {
                others.push(
                    Path::new(brew)
                        .join(name)
                        .join("libexec/openjdk.jdk/Contents/Home"),
                );
            }
        }
    }
    for dir in dirs {
        others.extend(entries(&dir).into_iter().map(bundle));
    }
    others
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

#[test]
fn version_manager_pins_are_data_not_commands() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for (name, data, expected) in [
        (".java-version", "1.8.0_382", Some(8)),
        (".java-version", "openjdk64-17.0.12", Some(17)),
        (".sdkmanrc", "java=11.0.22-tem # build\nmaven=3.9", Some(11)),
        (
            ".tool-versions",
            "nodejs 19\njava temurin-17.0.8+7",
            Some(17),
        ),
        (
            ".mise.toml",
            "[env]\njava=8\n[tools]\njava = \"corretto-21\"",
            Some(21),
        ),
        ("mise.toml", "tools.java = '25'", Some(25)),
        ("mise.toml", "[other]\njava=17", None),
        (".sdkmanrc", "java=$(echo 17)", None),
        (".tool-versions", "java path:/usr/local/17", None),
        (".java-version", "26", None),
    ] {
        let path = root.join(name);
        fs::write(&path, data).unwrap();
        assert_eq!(release_hint(root), expected, "{data}");
        fs::remove_file(path).unwrap()
    }
    fs::write(root.join("version.txt"), "17").unwrap();
    std::os::unix::fs::symlink("version.txt", root.join(".java-version")).unwrap();
    assert_eq!(release_hint(root), None);
}
