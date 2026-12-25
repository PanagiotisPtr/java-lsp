//! Use installed tools for offline imports. Launching the wrapper to pass
//! --offline is too late: the launcher itself may fetch a distribution.
use super::*;
use std::{env, os::unix::fs::PermissionsExt};

fn directory(key: &str) -> Option<PathBuf> {
    env::var_os(key)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}

impl Build {
    pub(super) fn user_home(self) -> Option<PathBuf> {
        let (key, name) = match self {
            Self::Gradle => ("GRADLE_USER_HOME", ".gradle"),
            Self::Maven => ("MAVEN_USER_HOME", ".m2"),
            Self::Sbt => ("SBT_GLOBAL_BASE", ".sbt"),
        };
        directory(key).or_else(|| Some(directory("HOME")?.join(name)))
    }

    pub(crate) fn tool(self, root: &Path, offline: bool) -> Command {
        let (name, script, home) = match self {
            Self::Gradle => ("gradle", "gradlew", "GRADLE_HOME"),
            Self::Maven => ("mvn", "mvnw", "MAVEN_HOME"),
            Self::Sbt => ("sbt", "sbt", "SBT_HOME"),
        };
        let wrapper = root.join(script);
        let mut cmd = if !offline && wrapper.is_file() {
            if wrapper
                .metadata()
                .is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
            {
                Command::new(wrapper)
            } else {
                // Source archives can lose the executable bit. Leave the file
                // untouched and pass the path as one argument to the shell.
                let mut cmd = Command::new(if self == Self::Sbt {
                    "/bin/bash"
                } else {
                    "/bin/sh"
                });
                cmd.arg(wrapper);
                cmd
            }
        } else {
            let path = self
                .cached(root)
                .or_else(|| {
                    directory(home)
                        .map(|p| p.join("bin").join(name))
                        .filter(|p| p.is_file())
                })
                .unwrap_or_else(|| name.into());
            Command::new(path)
        };
        cmd.current_dir(root)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .stdout(Stdio::null());
        cmd
    }

    fn cached(self, root: &Path) -> Option<PathBuf> {
        let file = root.join(match self {
            Self::Gradle => "gradle/wrapper/gradle-wrapper.properties",
            Self::Maven => ".mvn/wrapper/maven-wrapper.properties",
            Self::Sbt => return None,
        });
        let properties = fs::read_to_string(file).ok()?;
        let url = properties.lines().find_map(|line| {
            let (key, value) = line.split_once('=')?;
            (key.trim() == "distributionUrl").then(|| value.trim().replace("\\:", ":"))
        })?;
        let dists = self.user_home()?.join("wrapper/dists");
        distribution(&dists, self, &url)
    }
}

fn distribution(dists: &Path, kind: Build, url: &str) -> Option<PathBuf> {
    let mut uri = Url::parse(url).ok()?;
    let file = uri.path_segments()?.next_back()?.to_owned();
    let name = file
        .strip_suffix(".zip")
        .or_else(|| file.strip_suffix(".tar.gz"))?;
    let version = name
        .strip_suffix("-bin")
        .or_else(|| name.strip_suffix("-all"))?;
    match kind {
        Build::Gradle if version.starts_with("gradle-") => {
            // PathAssembler keys distributions by the URL without user info.
            let _ = uri.set_password(None);
            let _ = uri.set_username("");
            let dir = dists.join(name).join(gradle_key(uri.as_str()));
            let bin = dir.join(version).join("bin/gradle");
            (dir.join(format!("{file}.ok")).is_file() && bin.is_file()).then_some(bin)
        }
        Build::Maven if version.starts_with("apache-maven-") => {
            // The script-only and Java wrappers use different cache layouts.
            let script = dists
                .join(version)
                .join(format!("{:x}", string_hash(0, url)));
            let bin = script.join("bin/mvn");
            if bin.is_file()
                && fs::read_to_string(script.join("mvnw.url")).is_ok_and(|s| s.trim() == url)
            {
                return Some(bin);
            }
            let java = dists.join(name).join(format!("{:x}", uri_hash(&uri)));
            let bin = java.join(version).join("bin/mvn");
            bin.is_file().then_some(bin)
        }
        _ => None,
    }
}

// This is Gradle's directory naming convention, not a verification hash.
fn gradle_key(url: &str) -> String {
    let mut n = u128::from_be_bytes(md5::compute(url).0);
    let mut digits = vec![];
    loop {
        digits.push(char::from_digit((n % 36) as u32, 36).unwrap());
        n /= 36;
        if n == 0 {
            return digits.into_iter().rev().collect();
        }
    }
}

fn string_hash(seed: u32, s: &str) -> u32 {
    s.encode_utf16()
        .fold(seed, |h, c| h.wrapping_mul(31).wrapping_add(c.into()))
}

// java.net.URI.hashCode for hierarchical wrapper URLs.
fn uri_hash(uri: &Url) -> u32 {
    let mut h = string_hash(0, uri.scheme());
    for part in [uri.fragment(), Some(uri.path()), uri.query()]
        .into_iter()
        .flatten()
    {
        h = h.wrapping_mul(127).wrapping_add(string_hash(0, part));
    }
    if let Some(host) = uri.host_str() {
        let port = uri.port().map_or(u32::MAX, u32::from);
        h = string_hash(h, host).wrapping_add(1949u32.wrapping_mul(port));
    }
    h
}

#[test]
fn offline_wrapper_layouts_use_the_declared_distribution() {
    // Keys from real Gradle 9.7.1 and Maven Wrapper 3.3.4 installations.
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let install = |rel: &str| {
        let path = root.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "").unwrap();
        path
    };
    let gradle = "https://services.gradle.org/distributions/gradle-9.7.1-bin.zip";
    let bin = install("gradle-9.7.1-bin/1w1c7tv4s851m17nbqdsro2tv/gradle-9.7.1/bin/gradle");
    assert!(distribution(root, Build::Gradle, gradle).is_none());
    install("gradle-9.7.1-bin/1w1c7tv4s851m17nbqdsro2tv/gradle-9.7.1-bin.zip.ok");
    assert_eq!(distribution(root, Build::Gradle, gradle), Some(bin));
    assert!(distribution(root, Build::Gradle, &gradle.replace("services", "other")).is_none());
    let maven = "https://repo.maven.apache.org/maven2/org/apache/maven/apache-maven/3.9.9/apache-maven-3.9.9-bin.zip";
    let script = install("apache-maven-3.9.9/3477a4f1/bin/mvn");
    let marker = install("apache-maven-3.9.9/3477a4f1/mvnw.url");
    assert!(distribution(root, Build::Maven, maven).is_none());
    fs::write(marker, maven).unwrap();
    assert_eq!(
        distribution(root, Build::Maven, maven).as_ref(),
        Some(&script)
    );
    fs::remove_file(script).unwrap();
    let java = install("apache-maven-3.9.9-bin/33b4b2b4/apache-maven-3.9.9/bin/mvn");
    assert_eq!(distribution(root, Build::Maven, maven), Some(java));
    assert!(distribution(root, Build::Maven, &maven.replace("repo", "other")).is_none());
}
