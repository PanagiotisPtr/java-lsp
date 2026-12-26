//! Share immutable package directories for identical (archive, release) pairs.
//! Keep open ZIP handles bounded independently of the number of build targets.
mod loose;
use super::*;
use serde::{Deserialize, Serialize};
use std::{
    io::BufReader,
    os::unix::fs::FileExt,
    sync::{
        LazyLock, Weak,
        atomic::{AtomicU64, Ordering},
    },
};

#[derive(Serialize, Deserialize)]
struct Entry {
    name: String,
    data: Location,
    #[serde(skip)]
    access: AtomicU64,
}

#[derive(Serialize, Deserialize)]
enum Location {
    Zip(Slice),
    #[serde(skip)]
    File {
        stamp: u64,
        size: u32,
    },
}

impl Location {
    fn size(&self) -> u32 {
        match self {
            Self::Zip(s) => s.size,
            Self::File { size, .. } => *size,
        }
    }
    fn read(
        &self,
        archive: &Archive,
        file: Option<&File>,
        name: &str,
        suffix: &str,
    ) -> Option<Vec<u8>> {
        match self {
            Self::Zip(data) => {
                if let Some(file) = file {
                    data.read(file)
                } else {
                    data.read(archive.open()?.as_ref())
                }
            }
            Self::File { stamp, size } => loose::read(&archive.path, name, suffix, *stamp, *size),
        }
    }
}

// Store the validated central directory information needed for a bounded read.
// A lookup never needs to scan the entire archive a second time.
#[derive(Serialize, Deserialize)]
struct Slice {
    offset: u64,
    size: u32,
    compressed: u32,
    crc: u32,
}
impl Slice {
    fn new(zip: &Zip, n: usize) -> Option<Self> {
        let entry = zip.by_index_data(n).ok()?;
        if entry.encrypted()
            || entry.size() > 16 * 1024 * 1024
            || entry.compressed_size() > 16 * 1024 * 1024
            || !matches!(
                entry.compression(),
                zip::CompressionMethod::Stored | zip::CompressionMethod::Deflated
            )
        {
            return None;
        }
        Some(Self {
            offset: entry.header_start(),
            size: entry.size() as u32,
            compressed: entry.compressed_size() as u32,
            crc: entry.crc32(),
        })
    }
    fn read(&self, file: &File) -> Option<Vec<u8>> {
        let mut header = [0; 30];
        file.read_exact_at(&mut header, self.offset).ok()?;
        let word = |i: usize| u16::from_le_bytes([header[i], header[i + 1]]);
        if header[..4] != *b"PK\x03\x04" || word(6) & 1 != 0 {
            return None;
        }
        let at = self
            .offset
            .checked_add(30 + u64::from(word(26)) + u64::from(word(28)))?;
        let mut bytes = vec![0; self.compressed as usize];
        file.read_exact_at(&mut bytes, at).ok()?;
        let data = match word(8) {
            0 => bytes,
            8 => {
                let mut out = Vec::with_capacity(self.size as usize);
                flate2::bufread::DeflateDecoder::new(bytes.as_slice())
                    .take(u64::from(self.size) + 1)
                    .read_to_end(&mut out)
                    .ok()?;
                out
            }
            _ => return None,
        };
        (data.len() == self.size as usize && crc32fast::hash(&data) == self.crc).then_some(data)
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Directory {
    embedded_sources: bool,
    versions: BTreeMap<String, u8>,
    entries: Vec<Entry>,
    modules: Vec<Module>,
    defaults: BTreeMap<String, Flags>,
    facades: Vec<String>,
    tasty: BTreeMap<String, Location>,
}

pub(super) struct Archive {
    pub path: PathBuf,
    pub(super) stamp: Option<u64>,
    version: u8,
    headers: std::sync::OnceLock<Vec<(u32, u32)>>,
    dir: Directory,
    package_starts: Vec<u32>,
    short_names: [Vec<u32>; 27],
}

fn bucket(prefix: &str) -> usize {
    match prefix.as_bytes().first().map(u8::to_ascii_lowercase) {
        Some(c @ b'a'..=b'z') => usize::from(c - b'a'),
        _ => 26,
    }
}
type Zip = ZipArchive<BufReader<File>>;
type Handles = LruCache<u64, Arc<File>>;
static OPEN: LazyLock<Mutex<Handles>> = LazyLock::new(|| Mutex::new(lru(48)));
type Shared = HashMap<(u64, u8), Weak<Archive>>;
static SHARED: LazyLock<Mutex<Shared>> = LazyLock::new(Mutex::default);

fn manifest(zip: &mut Zip) -> (bool, Option<String>) {
    let mut data = String::new();
    if let Ok(file) = zip.by_name("META-INF/MANIFEST.MF") {
        let _ = file.take(1024 * 1024).read_to_string(&mut data);
    }
    let mut multi = false;
    let mut module = None;
    for line in data
        .replace("\r\n", "\n")
        .replace("\n ", "")
        .lines()
        .take_while(|l| !l.is_empty())
    {
        if let Some((key, value)) = line.split_once(':') {
            if key.eq_ignore_ascii_case("Multi-Release") {
                multi = value.trim().eq_ignore_ascii_case("true")
            }
            if key.eq_ignore_ascii_case("Automatic-Module-Name") {
                module = Some(value.trim().to_owned())
            }
        }
    }
    (multi, module)
}

fn entry(path: &str, ext: &str, release: u8, multi: bool) -> Option<(u8, String)> {
    let mut version = 0;
    let name = match ext {
        "jmod" => path.strip_prefix("classes/")?.strip_suffix(".class")?,
        "sym" => {
            let (versions, rest) = path.split_once('/')?;
            if !versions.contains(char::from_digit(release.into(), 36)?.to_ascii_uppercase()) {
                return None;
            }
            let rest = match rest.split_once('/') {
                Some((module, name)) if module.contains('.') => name,
                _ => rest,
            };
            rest.strip_suffix(".sig")?
        }
        _ => {
            let mut path = path;
            if path.starts_with("META-INF/") {
                if !multi {
                    return None;
                }
                let (v, rest) = path.strip_prefix("META-INF/versions/")?.split_once('/')?;
                if v.starts_with('0') {
                    return None;
                }
                version = v.parse().ok()?;
                if !(9..=release).contains(&version) {
                    return None;
                }
                path = rest
            }
            path.strip_suffix(".class")?
        }
    };
    if name.is_empty()
        || name.contains(['.', '\\', '\0'])
        || name.starts_with('/')
        || name.contains("//")
    {
        return None;
    }
    Some((version, name.replace('/', ".")))
}
fn directory(path: &Path, release: u8) -> Option<Directory> {
    let mut zip = ZipArchive::new(BufReader::new(File::open(path).ok()?)).ok()?;
    let ext = path.extension()?.to_str()?;
    let (multi, module) = manifest(&mut zip);
    let mut slots = vec![];
    let mut module_version = 0;
    let mut module_slots = vec![];
    let mut kt_slots = vec![];
    let mut tasty = BTreeMap::new();
    let mut embedded_sources = false;
    for (slot, name) in zip.file_names().enumerate() {
        let Ok(raw) = name else { continue };
        let path = raw.as_ref();
        embedded_sources |= ext == "jar"
            && (path.ends_with(".java") || path.ends_with(".scala") || path.ends_with(".kt"));
        if let Some(name) = path.strip_suffix(".tasty")
            && let Some(data) = Slice::new(&zip, slot)
        {
            tasty.insert(name.replace('/', "."), Location::Zip(data));
            continue;
        }
        if path.starts_with("META-INF/") && path.ends_with(".kotlin_module") && kt_slots.len() < 128
        {
            kt_slots.push(slot);
            continue;
        }
        let Some((v, name)) = entry(path, ext, release, multi) else {
            continue;
        };
        if name == "module-info" {
            if v >= module_version {
                if ext != "sym" {
                    module_slots.clear()
                }
                module_slots.push(slot);
                module_version = v;
            }
        } else {
            slots.push((name, std::cmp::Reverse(v), slot as u32));
        }
    }
    let mut modules = vec![];
    for i in module_slots {
        let mut bytes = vec![];
        zip.by_index(i)
            .ok()?
            .take(1024 * 1024)
            .read_to_end(&mut bytes)
            .ok()?;
        if let Some(mut m) = classfile::module(&bytes) {
            m.platform = ext == "jmod" || ext == "sym";
            if !m.platform
                && let Some(info) = classfile::parse(&bytes, "module-info")
            {
                m.null_scope = info.flags & Flags::NULL_SCOPE;
            }
            modules.push(m)
        }
    }
    if modules.is_empty() && ext == "jar" {
        let name = module.unwrap_or_else(|| {
            let stem = path.file_stem().unwrap_or_default().to_string_lossy();
            let cut = stem
                .match_indices('-')
                .find_map(|(i, _)| {
                    stem[i + 1..]
                        .starts_with(|c: char| c.is_ascii_digit())
                        .then_some(i)
                })
                .unwrap_or(stem.len());
            stem[..cut]
                .split(|c: char| !c.is_ascii_alphanumeric())
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(".")
        });
        modules.push(Module {
            name,
            automatic: true,
            ..Module::default()
        });
    }
    let mut facades = vec![];
    for i in kt_slots {
        if let Ok(file) = zip.by_index(i) {
            let mut data = vec![];
            if file.take(1024 * 1024).read_to_end(&mut data).is_ok() {
                metadata::facades(&data, &mut facades);
            }
        }
    }
    slots.sort_unstable();
    slots.dedup_by(|a, b| a.0 == b.0);
    // Keep package metadata out of the type index. Apply the same
    // release selection and classpath precedence as for ordinary classes.
    let mut defaults = BTreeMap::new();
    let mut remaining = 8 * 1024 * 1024u64;
    slots.retain(|(name, _, i)| {
        let (package, simple) = split(name);
        if simple != "package-info" {
            return true;
        }
        if ext == "jar"
            && remaining > 0
            && let Ok(file) = zip.by_index(*i as usize)
        {
            let mut bytes = Vec::new();
            if file
                .take(remaining.min(65536))
                .read_to_end(&mut bytes)
                .is_ok()
                && let Some(info) = classfile::parse(&bytes, name)
                && info.flags.intersects(Flags::NULL_SCOPE)
            {
                defaults.insert(package.to_owned(), info.flags & Flags::NULL_SCOPE);
            }
            remaining -= bytes.len() as u64;
        }
        false
    });
    Some(Directory {
        embedded_sources,
        versions: slots
            .iter()
            .filter(|(_, version, _)| version.0 != 0)
            .map(|(name, v, _)| (name.clone(), v.0))
            .collect(),
        defaults,
        entries: slots
            .into_iter()
            .filter_map(|(name, _, slot)| {
                Some(Entry {
                    name,
                    data: Location::Zip(Slice::new(&zip, slot as usize)?),
                    access: AtomicU64::new(0),
                })
            })
            .collect(),
        tasty,
        modules,
        facades,
    })
}
impl Archive {
    pub fn version(&self, name: &str) -> Option<u8> {
        self.dir.versions.get(name).copied()
    }
    pub fn embedded_sources(&self) -> bool {
        self.dir.embedded_sources
    }
    pub fn null_scope(&self, name: &str) -> Flags {
        let pkg = self
            .dir
            .defaults
            .get(split(name).0)
            .copied()
            .unwrap_or_default();
        let enclosing = self
            .dir
            .modules
            .first()
            .map_or(pkg, |m| pkg.scoped(m.null_scope));
        // Classes inherit the closest annotated enclosing class, including
        // a NullUnmarked opt-out in an otherwise marked package.
        for (i, _) in name.rmatch_indices('$').take(32) {
            let Some(flags) = self.slot(&name[..i]).and_then(|s| self.flags(s)) else {
                break;
            };
            if flags.intersects(Flags::JSPECIFY) {
                return (flags & Flags::JSPECIFY).scoped(enclosing);
            }
        }
        enclosing
    }
    pub fn load(path: PathBuf, release: u8, cache_dir: Option<&Path>) -> Option<Arc<Self>> {
        let version = if path.extension().is_some_and(|s| s == "jmod") {
            0
        } else {
            release
        };
        let stamp = crate::cache::stamp(&path);
        let dir = if let Some(key) = stamp {
            if let Some(archive) = SHARED
                .lock()
                .ok()?
                .get(&(key, version))
                .and_then(Weak::upgrade)
            {
                return Some(archive);
            }
            crate::cache::archive(cache_dir, &path, version, || directory(&path, release))?
        } else {
            loose::scan(&path)?
        };
        let mut package_starts = Vec::new();
        let mut short_names: [Vec<u32>; 27] = Default::default();
        let mut last = None;
        for (i, entry) in dir.entries.iter().enumerate() {
            let (pkg, label) = split(&entry.name);
            if last != Some(pkg) {
                package_starts.push(i as u32);
                last = Some(pkg);
            }
            let short = label.rsplit('$').next().unwrap_or(label);
            if !label.contains('$') || short.starts_with(char::is_uppercase) {
                short_names[bucket(short)].push(i as u32)
            }
        }
        let archive = Arc::new(Self {
            path,
            stamp,
            version,
            headers: Default::default(),
            dir,
            package_starts,
            short_names,
        });
        let Some(stamp) = stamp else {
            return Some(archive);
        };
        let mut shared = SHARED.lock().ok()?;
        if shared.len() > 4096 {
            shared.retain(|_, a| a.strong_count() > 0)
        }
        shared.insert((stamp, version), Arc::downgrade(&archive));
        Some(archive)
    }

    pub fn modules(&self) -> &[Module] {
        &self.dir.modules
    }
    pub fn module(&self, name: &str) -> Option<&Module> {
        match self.modules() {
            [one] => Some(one),
            modules => {
                let pkg = name.rsplit_once('.')?.0;
                modules.iter().find(|m| m.exports.contains_key(pkg))
            }
        }
    }
    pub fn packages(&self) -> impl Iterator<Item = &str> {
        self.package_starts
            .iter()
            .map(|&i| split(&self.dir.entries[i as usize].name).0)
    }
    pub fn matching(&self, prefix: &str) -> impl Iterator<Item = &str> {
        self.short_names[bucket(prefix)]
            .iter()
            .map(|&i| self.dir.entries[i as usize].name.as_str())
    }
    pub fn prefix<'a, 'b>(&'a self, path: &'b str) -> impl Iterator<Item = &'a str> + 'b
    where
        'a: 'b,
    {
        let start = self
            .dir
            .entries
            .partition_point(|entry| entry.name.as_str() < path);
        self.dir.entries[start..]
            .iter()
            .map(|e| e.name.as_str())
            .take_while(move |name| name.starts_with(path))
    }
    pub fn slot(&self, name: &str) -> Option<u32> {
        let i = self
            .dir
            .entries
            .binary_search_by(|e| e.name.as_str().cmp(name))
            .ok()?;
        Some(i as u32)
    }
    pub fn facades(&self) -> &[String] {
        &self.dir.facades
    }
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.dir.entries.iter().map(|e| e.name.as_str())
    }

    fn open(&self) -> Option<Arc<File>> {
        let stamp = self.stamp?;
        if let Some(file) = OPEN.lock().ok()?.get(&stamp) {
            return Some(file.clone());
        }
        if crate::cache::stamp(&self.path) != self.stamp {
            return None;
        }
        let file = Arc::new(File::open(&self.path).ok()?);
        OPEN.lock().ok()?.put(stamp, file.clone());
        Some(file)
    }
    // A previous classpath snapshot may still hold an open descriptor
    // after a build has replaced the file (and its sources) in place.
    pub fn source_path(&self) -> Option<&Path> {
        (self.is_dir() || crate::cache::stamp(&self.path) == self.stamp)
            .then_some(self.path.as_path())
    }
    pub fn is_dir(&self) -> bool {
        self.stamp.is_none()
    }
    pub fn tasty(&self, name: &str) -> Option<Vec<u8>> {
        let name = name.trim_end_matches('$');
        self.dir.tasty.get(name)?.read(self, None, name, ".tasty")
    }
    pub fn read(&self, slot: u32) -> Option<Vec<u8>> {
        let e = self.dir.entries.get(slot as usize)?;
        e.data.read(self, None, &e.name, ".class")
    }

    pub fn header_index(&self, dir: Option<&Path>) {
        self.headers.get_or_init(|| {
            let scan = || {
                let file = self.open();
                let mut out = vec![];
                let mut budget = 1u64 << 30;
                for (i, entry) in self.dir.entries.iter().enumerate() {
                    let size = u64::from(entry.data.size());
                    if out.len() >= 1_000_000 || size > budget {
                        break;
                    }
                    budget -= size;
                    if let Some(bytes) =
                        entry
                            .data
                            .read(self, file.as_deref(), &entry.name, ".class")
                    {
                        classfile::index_headers(&bytes, |key| {
                            out.push((crate::cache::hash(key) as u32, i as u32))
                        });
                    }
                }
                out.sort_unstable();
                out.dedup();
                Some(out)
            };
            if self.is_dir() {
                scan()
            } else if crate::cache::stamp(&self.path) == self.stamp {
                crate::cache::archive(dir, &self.path, self.version, scan)
            } else {
                None
            }
            .unwrap_or_default()
        });
    }

    pub fn headers_ready(&self) -> bool {
        self.headers.get().is_some()
    }
    pub fn owners(&self, key: u32) -> impl Iterator<Item = &str> {
        let index = self.headers.get().map_or(&[][..], Vec::as_slice);
        let start = index.partition_point(|&(hash, _)| hash < key);
        index[start..]
            .iter()
            .take_while(move |&&(hash, _)| hash == key)
            .filter_map(|&(_, i)| self.dir.entries.get(i as usize).map(|e| e.name.as_str()))
    }

    pub fn flags(&self, slot: u32) -> Option<Flags> {
        let entry = self.dir.entries.get(slot as usize)?;
        let cached = entry.access.load(Ordering::Relaxed);
        if cached > 0 {
            return Some(Flags::from_bits_truncate(cached - 1));
        }
        let flags = classfile::access(&self.read(slot)?)?;
        entry.access.store(flags.bits() + 1, Ordering::Relaxed);
        Some(flags)
    }
}

#[test]
fn filters_versioned_entries() {
    for (path, release, enabled, visible) in [
        ("x/A.class", 8, false, true),
        ("META-INF/versions/11/x/A.class", 8, true, false),
        ("META-INF/versions/11/x/A.class", 11, false, false),
        ("META-INF/versions/11/x/A.class", 11, true, true),
        ("META-INF/versions/8/x/A.class", 11, true, false),
        ("META-INF/versions/08/x/A.class", 17, true, false),
    ] {
        assert_eq!(entry(path, "jar", release, enabled).is_some(), visible)
    }
    assert_eq!(
        entry("GHIJK/java.base/java/lang/String.sig", "sym", 17, false),
        Some((0, "java.lang.String".into()))
    );
    assert!(entry("GHIJK/java.base/java/lang/String.sig", "sym", 11, false).is_none());
}
