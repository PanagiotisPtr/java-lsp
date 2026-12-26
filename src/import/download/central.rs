//! Public source classifiers for unmanaged dependencies. Keep all URLs under
//! fixed HTTPS endpoints. Never upload an archive or follow a URL from a POM.
use super::{artifact::Artifact, *};
use crate::cache;
use aws_lc_rs::digest::{Context, SHA1_FOR_LEGACY_USE_ONLY};
use lru::LruCache;
use std::{
    fmt::Write as _,
    io::{Read, Write},
    sync::{LazyLock, Mutex},
};
use zip::ZipArchive;

const MAX_SOURCE: u64 = 64 * 1024 * 1024;

// Maven repository IDs are SHA-1 fingerprints. Authenticate the repository
// over TLS, and use its fingerprints to distinguish versions and repackaging.
fn fingerprint(path: &Path) -> Option<String> {
    static HASHES: LazyLock<Mutex<LruCache<u64, String>>> =
        LazyLock::new(|| Mutex::new(LruCache::new(128.try_into().unwrap())));
    let key = cache::stamp(path)?;
    if let Some(hit) = HASHES.lock().ok()?.get(&key).cloned() {
        return Some(hit);
    }
    let mut file = fs::File::open(path).ok()?;
    if file.metadata().ok()?.len() > 512 * 1024 * 1024 {
        return None;
    }
    let mut hash = Context::new(&SHA1_FOR_LEGACY_USE_ONLY);
    let mut buf = [0; 65536];
    loop {
        let n = file.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
    }
    if cache::stamp(path)? != key {
        return None;
    }
    let mut result = String::with_capacity(40);
    for b in hash.finish().as_ref() {
        let _ = write!(result, "{b:02x}");
    }
    HASHES.lock().ok()?.put(key, result.clone());
    Some(result)
}

pub(super) fn cached(archive: &Path) -> Option<PathBuf> {
    let dir = cache::subdir("source-jars-v1")?;
    if !dir.read_dir().ok()?.any(|p| p.is_ok()) {
        return None;
    }
    let hash = fingerprint(archive)?;
    let path = dir.join(format!("{hash}-sources.jar"));
    let expected: String = cache::read(&path.with_extension("idx"), cache::hash(&hash))?;
    (!path.is_symlink() && fingerprint(&path)? == expected).then_some(path)
}

struct Central {
    agent: ureq::Agent,
    deadline: Instant,
}
impl Central {
    fn new() -> Self {
        let agent = ureq::Agent::config_builder()
            .https_only(true)
            .max_redirects(0)
            .timeout_connect(Some(Duration::from_secs(3)))
            .build()
            .into();
        Self {
            agent,
            deadline: Instant::now() + Duration::from_secs(12),
        }
    }
    fn get(&self, url: &str, limit: u64) -> Result<Vec<u8>> {
        let left = self
            .deadline
            .checked_duration_since(Instant::now())
            .ok_or("Download timed out")?;
        let mut r = self
            .agent
            .get(url)
            .config()
            .timeout_global(Some(left))
            .build()
            .call()?;
        if r.status() != 200 {
            return Err("Source not found".into());
        }
        Ok(r.body_mut().with_config().limit(limit).read_to_vec()?)
    }
    fn lookup(&self, hash: &str) -> Result<Artifact> {
        // Gradle-built and renamed JARs often lack Maven metadata.
        let data = self.get(
            &format!(
                "https://central.sonatype.com/solrsearch/select?q=1:%22{hash}%22&rows=8&wt=json"
            ),
            64 * 1024,
        )?;
        let json: Value = serde_json::from_slice(&data)?;
        let docs = json["response"]["docs"].as_array().ok_or("No metadata")?;
        docs.iter()
            .find_map(|doc| {
                Artifact::new(doc["g"].as_str()?, doc["a"].as_str()?, doc["v"].as_str()?)
            })
            .ok_or_else(|| "No matching Maven artifact".into())
    }
    fn verified(&self, dir: &Path, url: &str, expected: &str) -> Result<tempfile::NamedTempFile> {
        let mut temp = tempfile::NamedTempFile::new_in(dir)?;
        temp.write_all(&self.get(url, MAX_SOURCE)?)?;
        if fingerprint(temp.path()).as_deref() != Some(expected) {
            return Err("Archive mismatch".into());
        }
        Ok(temp)
    }
    fn checksum(&self, url: &str) -> Result<String> {
        let data = self.get(&format!("{url}.sha1"), 512)?;
        let hash = std::str::from_utf8(&data)?
            .split_whitespace()
            .next()
            .unwrap_or_default();
        if hash.len() != 40 || !hash.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err("Invalid repository checksum".into());
        }
        Ok(hash.to_ascii_lowercase())
    }
}

// Distributions sometimes rebuild the same release with a different
// timestamp, compression or resource set. Require identical JVM classes
// and language metadata, including multi-release entries. Never execute
// either binary or install the comparison copy in the project.
fn same_classes(local: &Path, published: &Path) -> Result<bool> {
    type Jar = ZipArchive<std::io::BufReader<fs::File>>;
    fn entries(jar: &Jar) -> Result<Vec<String>> {
        let mut names = vec![];
        for name in jar.file_names() {
            let name = name?;
            if name.ends_with(".class")
                || name.ends_with(".tasty")
                || name.ends_with(".kotlin_module")
            {
                names.push(name.into());
            }
        }
        names.sort_unstable();
        Ok(names)
    }
    fn read(jar: &mut Jar, name: &str, remaining: &mut u64) -> Result<Vec<u8>> {
        let part = jar.by_name(name)?;
        let size = part.size();
        if size > 16 * 1024 * 1024 || size > *remaining {
            return Err("Archive verification limit exceeded".into());
        }
        let mut bytes = Vec::new();
        if part.take(size + 1).read_to_end(&mut bytes)? as u64 != size {
            return Err("Invalid entry size".into());
        }
        *remaining -= size;
        Ok(bytes)
    }
    let open = |p: &Path| -> Result<Jar> {
        Ok(ZipArchive::new(std::io::BufReader::new(fs::File::open(
            p,
        )?))?)
    };
    let (mut a, mut b) = (open(local)?, open(published)?);
    let names = entries(&a)?;
    if !names.iter().any(|s| s.ends_with(".class")) || names != entries(&b)? {
        return Ok(false);
    }
    let mut remaining = 512 * 1024 * 1024;
    for name in names {
        if read(&mut a, &name, &mut remaining)? != read(&mut b, &name, &mut remaining)? {
            return Ok(false);
        }
    }
    Ok(true)
}

pub(super) fn fetch(archive: &Path) -> Result<()> {
    let dir = cache::subdir("source-jars-v1").ok_or("No local cache")?;
    let hash = fingerprint(archive).ok_or("Unreadable library")?;
    let client = Central::new();
    let id = match Artifact::identify(archive) {
        Some(id) => id,
        None => client.lookup(&hash)?,
    };
    let base = format!(
        "https://repo.maven.apache.org/maven2/{}/{}",
        id.relative().display(),
        id.stem()
    );
    let binary = format!("{base}.jar");
    let published = client.checksum(&binary)?;
    if published != hash
        && (fs::metadata(archive)?.len() > MAX_SOURCE
            || !same_classes(archive, client.verified(&dir, &binary, &published)?.path())?)
    {
        return Err("Different binary".into());
    }
    let url = format!("{base}-sources.jar");
    let expected = client.checksum(&url)?;
    let temp = client.verified(&dir, &url, &expected)?;
    if fingerprint(archive).as_ref() != Some(&hash) {
        return Err("Archive mismatch".into());
    }
    ZipArchive::new(std::io::BufReader::new(temp.reopen()?))?;
    let path = dir.join(format!("{hash}-sources.jar"));
    temp.persist(&path)?;
    cache::write(&path.with_extension("idx"), cache::hash(&hash), &expected)
        .ok_or("Cache write failed")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use zip::{ZipWriter, write::SimpleFileOptions};

    #[test]
    fn repackaged_jar_requires_all_classes_and_metadata() -> Result<()> {
        fn jar(files: &[(&str, &str)]) -> Result<tempfile::NamedTempFile> {
            let mut out = ZipWriter::new(tempfile::NamedTempFile::new()?);
            for (name, value) in files {
                out.start_file(*name, SimpleFileOptions::default())?;
                out.write_all(value.as_bytes())?;
            }
            Ok(out.finish()?)
        }
        let mut files = [
            ("p/Tool.class", "api"),
            ("p/Other.class", "impl"),
            ("META-INF/versions/11/p/Tool.class", "newer"),
            ("p/Tool.tasty", "scala"),
            ("META-INF/main.kotlin_module", "kotlin"),
            ("build.properties", "timestamp"),
        ];
        let original = jar(&files)?;
        files.last_mut().unwrap().1 = "another timestamp";
        files.reverse();
        assert!(same_classes(original.path(), jar(&files)?.path())?);
        for i in 1..files.len() {
            let mut changed = files;
            changed[i].1 = "different";
            assert!(!same_classes(original.path(), jar(&changed)?.path())?);
        }
        let shorter = jar(&files[..files.len() - 1])?;
        assert!(!same_classes(original.path(), shorter.path())?);
        assert!(!same_classes(shorter.path(), original.path())?);
        let empty = jar(&files[..1])?;
        assert!(!same_classes(empty.path(), empty.path())?);
        Ok(())
    }
}
