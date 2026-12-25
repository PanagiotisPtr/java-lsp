//! Optional, rebuildable cache for disk files and archives. Never persist open buffers.
use std::{
    env, fs,
    hash::{DefaultHasher, Hash, Hasher},
    io::Write,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

pub(crate) fn hash(value: impl Hash) -> u64 {
    let mut h = DefaultHasher::new();
    value.hash(&mut h);
    h.finish()
}
pub fn directory() -> Option<PathBuf> {
    subdir("jars-v10")
}
pub fn subdir(name: &str) -> Option<PathBuf> {
    let base = env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))?;
    let dir = base.join("java-lsp").join(name);
    fs::create_dir_all(&dir).ok()?;
    Some(dir)
}
pub fn stamp(path: &Path) -> Option<u64> {
    let m = fs::metadata(path).ok()?;
    if !m.is_file() {
        return None;
    }
    Some(hash((
        path,
        m.dev(),
        m.ino(),
        m.size(),
        m.mtime(),
        m.mtime_nsec(),
        m.ctime(),
        m.ctime_nsec(),
    )))
}
const LIMIT: usize = 32 * 1024 * 1024;
pub fn read<T: serde::de::DeserializeOwned>(path: &Path, key: u64) -> Option<T> {
    if fs::metadata(path).ok()?.len() > LIMIT as u64 {
        return None;
    }
    let data = fs::read(path).ok()?;
    let (header, bytes) = data.split_at_checked(8)?;
    if header != hash((key, bytes)).to_le_bytes() {
        return None;
    }
    bitcode::deserialize(bytes).ok()
}
pub fn write<T: serde::Serialize>(path: &Path, key: u64, data: &T) -> Option<()> {
    let dir = path.parent()?;
    let bytes = bitcode::serialize(data).ok()?;
    if bytes.len() + 8 > LIMIT {
        return None;
    }
    let mut tmp = tempfile::NamedTempFile::new_in(dir).ok()?;
    tmp.write_all(&hash((key, bytes.as_slice())).to_le_bytes())
        .ok()?;
    tmp.write_all(&bytes).ok()?;
    tmp.persist(path).ok()?;
    Some(())
}
pub fn archive<T: serde::Serialize + serde::de::DeserializeOwned>(
    dir: Option<&Path>,
    archive: &Path,
    version: u8,
    scan: impl FnOnce() -> Option<T>,
) -> Option<T> {
    let key = stamp(archive)?;
    let Some(dir) = dir else { return scan() };
    let path = dir.join(format!("{:016x}.idx", hash((archive, version))));
    if let Some(names) = read(&path, key) {
        return Some(names);
    }
    let names = scan()?;
    if stamp(archive) == Some(key) {
        write(&path, key, &names);
    }
    Some(names)
}

#[test]
fn hit_replacement_and_recovery() {
    let dir = tempfile::tempdir().unwrap();
    let jar = dir.path().join("test.jar");
    fs::write(&jar, "v1").unwrap();
    let get = |v: &str| archive(Some(dir.path()), &jar, 17, || Some(vec![v.to_owned()])).unwrap();
    assert_eq!(get("One"), ["One"]);
    assert_eq!(get("Wrong"), ["One"]);
    fs::write(&jar, "second").unwrap();
    assert_eq!(get("Two"), ["Two"]);
    fs::write(
        dir.path()
            .join(format!("{:016x}.idx", hash((jar.as_path(), 17u8)))),
        "truncated",
    )
    .unwrap();
    assert_eq!(get("Recovered"), ["Recovered"]);
}
