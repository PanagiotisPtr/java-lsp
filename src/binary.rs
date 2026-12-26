//! Ordered release-specific classpaths. Archive directories are shared across
//! targets, while each target keeps its own classpath order and lookup cache.
mod archive;
mod classfile;
mod metadata;
mod pickle;
mod tasty;

use crate::modules::Module;
use crate::syntax::{Flags, Method};

// Keep qualified JVM owners and type variables. Restore
// Scala value types erased inside any argument, e.g. List[(K,Int)].
fn restore(jvm: &str, source: &str, depth: u8) -> Option<String> {
    if depth > 16 || !jvm.contains("java.lang.Object") {
        return None;
    }
    if jvm == "java.lang.Object" {
        // Array[A] erases to Object when A may be a value type.
        if matches!(types::base(source), "scala.Array" | "Array")
            && let [item] = types::arguments(source).as_slice()
        {
            return Some(format!("{}[]", types::scala_value(item)));
        }
        return (types::scala_value(source) != source || source.starts_with("java.lang."))
            .then(|| source.into());
    }
    if crate::syntax::simple(types::base(jvm)) != crate::syntax::simple(types::base(source)) {
        return None;
    }
    let args = types::arguments(jvm);
    let actual = types::arguments(source);
    if args.len() != actual.len() {
        return None;
    }
    let mut out = None;
    for (i, (a, b)) in args.iter().zip(actual).enumerate() {
        if let Some(t) = restore(a, b, depth + 1) {
            out.get_or_insert_with(|| args.iter().map(|s| s.to_string()).collect::<Vec<_>>())[i] =
                t;
        }
    }
    Some(format!("{}<{}>", types::base(jvm), out?.join(", ")))
}
fn scala_alias(owner: &str, name: &str, result: String, params: Vec<String>) -> Method {
    Method {
        owner: owner.into(),
        name: name.into(),
        result,
        flags: Flags::SCALA | Flags::TYPE_ALIAS | Flags::PUBLIC | Flags::STATIC | Flags::FIELD,
        types: params
            .into_iter()
            .map(|name| crate::syntax::TypeParam {
                name,
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    }
}
use crate::types;
use archive::Archive;
pub use classfile::{BinaryClass, descriptor};
use lru::LruCache;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use zip::ZipArchive;

fn lru<K: std::hash::Hash + Eq, V>(size: usize) -> LruCache<K, V> {
    LruCache::new(size.try_into().unwrap())
}

fn split(name: &str) -> (&str, &str) {
    name.rsplit_once('.').unwrap_or(("", name))
}

#[derive(Default)]
pub struct KotlinPackage {
    methods: BTreeMap<String, Vec<(Arc<BinaryClass>, usize)>>,
    pub aliases: BTreeMap<String, Method>,
}

impl KotlinPackage {
    pub fn functions(
        &self,
        name: Option<&str>,
    ) -> impl Iterator<Item = &(Arc<BinaryClass>, usize)> {
        let all = name
            .is_none()
            .then(|| self.methods.values())
            .into_iter()
            .flatten();
        let direct = name.and_then(|key| self.methods.get(key));
        all.chain(direct).flatten()
    }
}
fn universal(owner: &str, names: &[&str]) -> Arc<BinaryClass> {
    use crate::syntax::{Param, Passing, TypeParam};
    let flags = Flags::PUBLIC | Flags::SCALA;
    let members = names
        .iter()
        .map(|&name| {
            let mut m = Method {
                owner: owner.into(),
                name: name.into(),
                flags: flags | Flags::FINAL,
                token: usize::MAX,
                result: "boolean".into(),
                ..Method::default()
            };
            m.encode_scala_name();
            if name == "##" {
                m.result = "int".into();
            } else if matches!(name, "eq" | "ne" | "==" | "!=") {
                m.args.push("java.lang.Object".into());
            } else {
                m.types.push(TypeParam {
                    name: "T".into(),
                    ..Default::default()
                });
                if name != "isInstanceOf" {
                    m.result = "T".into();
                }
                if name == "synchronized" {
                    m.args.push("scala.Function0<T>".into());
                    m.params.push(Param {
                        passing: Passing::ByName,
                        ..Default::default()
                    });
                }
            }
            m
        })
        .collect();
    Arc::new(BinaryClass {
        flags,
        members,
        ..Default::default()
    })
}

pub type ScalaContext = Arc<Vec<(u8, Method)>>;
// Both searches use one background pass over the class headers. Keys
// only retrieve candidates. Callers verify the visible declaration.
#[derive(Hash)]
enum Header<'a> {
    Static(bool, &'a str),
    Extends(&'a str),
}
const HEADERS: &str = "headers-v1";

pub struct Libraries {
    pub sources: BTreeMap<PathBuf, PathBuf>,
    pub artifacts: BTreeMap<PathBuf, String>,
    pub unavailable: Vec<PathBuf>,
    pub versions: crate::languages::Versions,
    archives: Vec<Arc<Archive>>,
    headers_warm: std::sync::Once,
    source_key: std::sync::OnceLock<u64>,
    builtins: std::sync::OnceLock<HashMap<String, Arc<BinaryClass>>>,
    packages: BTreeMap<String, Vec<usize>>,
    classes: Mutex<LruCache<String, Arc<BinaryClass>>>,
    kotlin: Mutex<LruCache<String, Arc<KotlinPackage>>>,
    members: Mutex<LruCache<String, Arc<Vec<Method>>>>,
    implicit: Mutex<LruCache<String, ScalaContext>>,
    aliases: Mutex<LruCache<String, Arc<Vec<Method>>>>,
    pub release: u8,
    pub jdk: u8,
    pub home: Option<PathBuf>,
    pub compiler: [Mutex<std::sync::Weak<ristretto_compiler::ClassPathIndex>>; 2],
}
impl Default for Libraries {
    fn default() -> Self {
        Self {
            sources: Default::default(),
            artifacts: Default::default(),
            unavailable: vec![],
            versions: Default::default(),
            archives: vec![],
            headers_warm: std::sync::Once::new(),
            source_key: Default::default(),
            builtins: Default::default(),
            packages: BTreeMap::new(),
            classes: Mutex::new(lru(768)),
            kotlin: Mutex::new(lru(48)),
            members: Mutex::new(lru(128)),
            implicit: Mutex::new(lru(256)),
            aliases: Mutex::new(lru(64)),
            release: 0,
            jdk: 0,
            home: None,
            compiler: Default::default(),
        }
    }
}
impl Libraries {
    pub fn index_for(
        paths: impl IntoIterator<Item = PathBuf>,
        release: u8,
        home: Option<PathBuf>,
    ) -> Self {
        let cache = crate::cache::directory();
        let mut archives = vec![];
        let mut unavailable = vec![];
        for path in paths {
            if let Some(archive) = Archive::load(path.clone(), release, cache.as_deref()) {
                archives.push(archive);
            } else {
                unavailable.push(path);
            }
        }
        let mut packages: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        for (i, archive) in archives.iter().enumerate() {
            for pkg in archive.packages() {
                let paths = packages.entry(pkg.to_owned()).or_default();
                if paths.last() != Some(&i) {
                    paths.push(i);
                }
            }
        }
        Self {
            versions: crate::languages::Versions::libraries(
                archives.iter().map(|a| a.path.as_path()),
            ),
            packages,
            unavailable,
            archives,
            jdk: home
                .as_deref()
                .and_then(crate::project::jdk_version)
                .unwrap_or_default(),
            home,
            release,
            ..Self::default()
        }
    }
    // Two targets may share the same source JAR but resolve names in it
    // against different (or differently ordered) transitive dependencies.
    pub fn source_key(&self) -> u64 {
        *self.source_key.get_or_init(|| {
            let paths: Vec<_> = self.archives.iter().map(|a| (&a.path, a.stamp)).collect();
            crate::cache::hash((
                self.release,
                &self.home,
                paths,
                &self.sources,
                &self.artifacts,
            ))
        })
    }
    pub fn missing_names(&self) -> impl Iterator<Item = &str> {
        self.unavailable
            .iter()
            .filter_map(|p| p.file_name()?.to_str())
    }
    pub fn class_dirs(&self) -> impl Iterator<Item = &Path> {
        self.archives
            .iter()
            .filter(|a| a.is_dir())
            .map(|a| a.path.as_path())
    }
    pub fn class_path(&self) -> impl Iterator<Item = &Path> {
        self.archives
            .iter()
            .filter(|a| {
                a.is_dir()
                    || a.path.extension().is_some_and(|e| e == "jar")
                        && self
                            .home
                            .as_ref()
                            .is_none_or(|h| !a.path.starts_with(h.join("jre/lib")))
            })
            .map(|a| a.path.as_path())
    }
    pub fn size_hint(&self) -> usize {
        self.archives.iter().map(|a| a.names().size_hint().0).sum()
    }
    fn matches<'a>(&'a self, name: &str) -> impl Iterator<Item = (&'a Archive, u32)> {
        self.packages
            .get(split(name).0)
            .into_iter()
            .flatten()
            .filter_map(move |&i| {
                let archive = self.archives[i].as_ref();
                Some((archive, archive.slot(name)?))
            })
    }
    fn find(&self, name: &str) -> Option<(&Archive, u32)> {
        self.matches(name).next()
    }
    pub fn archives<'a>(&'a self, name: &str) -> impl Iterator<Item = &'a Path> {
        self.matches(name).map(|(a, _)| a.path.as_path())
    }

    // Start only when Java is open in this target. Don't hold obsolete
    // workspaces alive or delay indexing, completion or diagnostics.
    pub fn warm_headers(self: &Arc<Self>) {
        use rayon::prelude::*;
        self.headers_warm.call_once(|| {
            let archives = self.archives.iter().map(Arc::downgrade).collect::<Vec<_>>();
            rayon::spawn(move || {
                let dir = crate::cache::subdir(HEADERS);
                archives.into_par_iter().for_each(|weak| {
                    if let Some(a) = weak.upgrade() {
                        a.header_index(dir.as_deref());
                    }
                });
            });
        });
    }
    pub fn static_owners(
        &self,
        field: bool,
        name: &str,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> Vec<&str> {
        use rayon::prelude::*;
        let key = crate::cache::hash(Header::Static(field, name)) as u32;
        let dir = crate::cache::subdir(HEADERS);
        self.archives
            .par_iter()
            .filter(|_| !cancel.load(std::sync::atomic::Ordering::Relaxed))
            .flat_map_iter(|a| {
                a.header_index(dir.as_deref());
                a.owners(key)
            })
            .collect()
    }
    // A keystroke must never start a full archive scan or wait for one.
    pub fn headers_ready(&self) -> bool {
        self.archives.iter().all(|a| a.headers_ready())
    }
    pub fn subtypes(&self, parent: &str) -> impl Iterator<Item = &str> {
        let key = crate::cache::hash(Header::Extends(&parent.replace('.', "/"))) as u32;
        self.archives.iter().flat_map(move |a| a.owners(key))
    }
    pub fn matching(&self, prefix: &str) -> impl Iterator<Item = &str> {
        self.archives.iter().flat_map(move |a| a.matching(prefix))
    }

    pub fn packages<'a>(
        &'a self,
        path: &'a str,
    ) -> impl Iterator<Item = (&'a str, Option<&'a Module>)> {
        self.packages
            .range(path.to_owned()..)
            .take_while(move |(pkg, _)| pkg.starts_with(path))
            .flat_map(move |(pkg, indices)| {
                indices.iter().map(move |&i| {
                    let archive = &self.archives[i];
                    (
                        pkg.as_str(),
                        match archive.modules() {
                            [one] => Some(one),
                            others => others.iter().find(|m| m.exports.contains_key(pkg)),
                        },
                    )
                })
            })
    }

    /// Direct children of a package ("java.util.") or member class ("java.util.Map$").
    pub fn in_package<'a, 'b>(&'a self, base: &'b str) -> impl Iterator<Item = &'a str> + 'b
    where
        'a: 'b,
    {
        self.packages
            .get(split(base).0)
            .into_iter()
            .flatten()
            .flat_map(move |&i| self.archives[i].prefix(base))
            .filter(move |name| !name[base.len()..].contains(['.', '$']))
    }
    pub fn source_version(&self, name: &str) -> Option<u8> {
        self.find(name)?.0.version(name)
    }
    pub fn embedded_sources(&self, name: &str) -> bool {
        self.find(name)
            .is_some_and(|(archive, _)| archive.embedded_sources())
    }
    pub fn source_archive(&self, name: &str) -> Option<&Path> {
        self.find(name)?.0.source_path()
    }
    pub fn archive(&self, name: &str) -> Option<&Path> {
        Some(&self.find(name)?.0.path)
    }
    pub fn count(&self) -> usize {
        self.names().collect::<HashSet<_>>().len()
    }
    pub fn intrinsic(&self, name: &str) -> Option<Arc<BinaryClass>> {
        // The Scala compiler defines Any and AnyRef without emitting a
        // classfile. Their declarations are still in library sources.
        if matches!(name, "scala.Any" | "scala.AnyRef") {
            static ANY: std::sync::LazyLock<Arc<BinaryClass>> = std::sync::LazyLock::new(|| {
                universal(
                    "scala.Any",
                    &["asInstanceOf", "isInstanceOf", "##", "==", "!="],
                )
            });
            static REF: std::sync::LazyLock<Arc<BinaryClass>> = std::sync::LazyLock::new(|| {
                universal("scala.AnyRef", &["eq", "ne", "synchronized"])
            });
            return Some(if name == "scala.Any" {
                ANY.clone()
            } else {
                REF.clone()
            });
        }
        name.strip_prefix("kotlin.")?;
        let read = || {
            let path = self.archive("kotlin.Unit")?;
            let mut jar = ZipArchive::new(std::io::BufReader::new(File::open(path).ok()?)).ok()?;
            let file = jar.by_name("kotlin/kotlin.kotlin_builtins").ok()?;
            let mut bytes = vec![];
            file.take(256 * 1024).read_to_end(&mut bytes).ok()?;
            metadata::fragment(&bytes)
        };
        self.builtins
            .get_or_init(|| read().unwrap_or_default())
            .get(name)
            .cloned()
    }
    pub fn contains(&self, name: &str) -> bool {
        self.find(name).is_some()
    }
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.archives.iter().flat_map(|a| a.names())
    }

    /// Index only package parts visible on this ordered classpath. Keep a
    /// handle to the decoded class so large facades cannot thrash the class LRU.
    pub fn kotlin(&self, pkg: &str) -> Option<Arc<KotlinPackage>> {
        let paths = self.packages.get(pkg)?;
        if let Some(index) = self.kotlin.lock().ok()?.get(pkg) {
            return Some(index.clone());
        }
        let mut package = KotlinPackage::default();
        let mut seen = HashSet::new();
        let parts = paths
            .iter()
            .flat_map(|&i| self.archives[i].facades())
            .map(String::as_str);
        for name in parts.chain((pkg == "kotlin").then_some("kotlin.LibraryKt")) {
            if split(name).0 != pkg || !seen.insert(name) {
                continue;
            }
            if seen.len() > 1024 {
                break;
            }
            let Some(class) = self.declared(name).or_else(|| self.intrinsic(name)) else {
                continue;
            };
            for alias in &class.aliases {
                package
                    .aliases
                    .entry(alias.name.clone())
                    .or_insert_with(|| alias.clone());
            }
            for (i, m) in class.api(crate::text::Lang::Kotlin).iter().enumerate() {
                if m.static_()
                    && !m.flags.contains(Flags::KOTLIN_HIDDEN)
                    && m.flags.intersects(Flags::PUBLIC | Flags::INLINE_ONLY)
                {
                    let key = m.alias.as_ref().unwrap_or(&m.name);
                    if name == "kotlin.LibraryKt" && package.methods.contains_key(key) {
                        continue;
                    }
                    package
                        .methods
                        .entry(key.clone())
                        .or_default()
                        .push((class.clone(), i))
                }
            }
        }
        let index = Arc::new(package);
        self.kotlin.lock().ok()?.put(pkg.into(), index.clone());
        Some(index)
    }
    pub fn modules(&self) -> impl Iterator<Item = &Module> {
        self.archives.iter().flat_map(|a| a.modules())
    }
    pub fn module_archive(&self, module: &Module) -> Option<&Path> {
        self.archives
            .iter()
            .find(|a| a.modules().iter().any(|m| std::ptr::eq(m, module)))
            .and_then(|a| a.source_path())
    }
    pub fn module(&self, name: &str) -> Option<&Module> {
        let archive = self.find(name)?.0;
        archive.module(name)
    }

    /// Companion lookup must stay in the archive selected for the mirror.
    pub fn scala_module(&self, name: &str) -> Option<String> {
        if name.ends_with('$') {
            return None;
        }
        let key = format!("{name}$");
        let archive = self.archive(&key)?;
        // An object without a companion may have only Outer$Name$.
        // Require it to come from the same entry as its enclosing type.
        let owner = self
            .archive(name)
            .or_else(|| self.archive(name.split_once('$')?.0));
        if Some(archive) != owner {
            return None;
        }
        self.declared(&key)?
            .members
            .iter()
            .any(|m| m.static_() && m.name == "MODULE$")
            .then_some(key)
    }

    // Static forwarders omit both inherited implicit flags and some
    // overloaded methods. Collect declarations from the module's mixins,
    // substituting their actual type parameters at the import site.
    pub fn scala_context(&self, owner: &str) -> Option<ScalaContext> {
        use crate::text::Lang;
        if let Some(items) = self.implicit.lock().ok()?.get(owner) {
            return Some(items.clone());
        }
        let mut items = Vec::new();
        let mut signatures = HashSet::new();
        let mut seen = HashSet::new();
        // An object may extend the trait with the same name. The static
        // mirror and that trait are distinct steps in the traversal.
        let mut pending = vec![(owner.to_owned(), 0u8, !owner.ends_with('$'))];
        while let Some((ty, depth, mirror)) = pending.pop() {
            let name = types::base(&ty);
            if name == "java.lang.Object"
                || !seen.insert((name.to_owned(), mirror))
                || seen.len() > 64
                || ty.len() > 16384
            {
                continue;
            }
            let Some(bin) = self
                .declared(name)
                .filter(|b| b.flags.contains(Flags::SCALA))
            else {
                continue;
            };
            let env = types::bind(&bin.types, &ty);
            for m in bin.api(Lang::Scala) {
                if m.static_() != mirror
                    || m.receiver.is_none() && !m.flags.contains(Flags::IMPLICIT)
                    || m.flags.intersects(Flags::PRIVATE | Flags::CTOR)
                {
                    continue;
                }
                let mut m = m.specialize(&env);
                if signatures.insert(m.dispatch_key(Lang::Scala, types::erase)) {
                    m.owner = owner.into();
                    m.flags |= Flags::STATIC;
                    items.push((depth, m));
                }
            }
            if mirror {
                pending.extend(self.scala_module(owner).map(|name| (name, 0, false)));
            } else {
                pending.extend(
                    bin.supertypes(Lang::Scala)
                        .iter()
                        .map(|p| (types::replace(p, &env), depth + 1, false)),
                );
            }
        }
        let items = Arc::new(items);
        self.implicit.lock().ok()?.put(owner.into(), items.clone());
        Some(items)
    }

    pub fn flags(&self, name: &str) -> Option<Flags> {
        let (archive, slot) = self.find(name)?;
        archive.flags(slot)
    }
    pub fn declared(&self, name: &str) -> Option<Arc<BinaryClass>> {
        self.read_class(name, true)
    }
    // Read a referenced alias owner without resolving its members again.
    // Alias expansion must never recurse through an arbitrary archive graph.
    fn read_class(&self, name: &str, expand: bool) -> Option<Arc<BinaryClass>> {
        if let Some(c) = self.classes.lock().ok()?.get(name) {
            return Some(c.clone());
        }
        let (archive, slot) = self.find(name)?;
        let mut c = classfile::parse(&archive.read(slot)?, name)?;
        let scope = c.flags.scoped(archive.null_scope(name)) & Flags::NULL_SCOPE;
        if !scope.is_empty() {
            for m in &mut c.members {
                m.flags = m.flags.scoped(scope)
            }
        }
        let resolver = expand.then_some(self);
        if let Some(data) = c.pickle.take() {
            pickle::apply(&data, &mut c, name, resolver);
            c.pickle = Some(data);
        }
        if c.flags.contains(Flags::SCALA)
            && let Some((data, path)) = archive.tasty(name).map(|d| (d, "")).or_else(|| {
                let (outer, _) = name.split_once('$')?;
                archive
                    .tasty(outer)
                    .map(|d| (d, crate::syntax::simple(name.trim_end_matches('$'))))
            })
        {
            tasty::apply(&data, &mut c, name, path);
        }
        // Scala 2 stores the whole nested declaration tree on the
        // top-level mirror. Never cross an archive or mix split versions.
        if expand && c.flags.contains(Flags::SCALA) && c.metadata.is_none() && name.contains('$') {
            let outer = name.split_once('$').map(|(s, _)| s);
            let mirror = name.strip_suffix('$').filter(|s| !s.ends_with('$'));
            for path in [outer, mirror].into_iter().flatten() {
                if self.archive(path) == Some(&archive.path)
                    && let Some(parent) = self.declared(path)
                    && let Some(data) = parent.pickle.as_deref()
                {
                    pickle::apply(data, &mut c, name, resolver);
                    break;
                }
            }
        }
        if c.flags.contains(Flags::SCALA) {
            if expand
                && let Some(params) = &mut c.inner
                && let Some((owner, _)) = name.trim_end_matches('$').rsplit_once('$')
                && !owner.contains('$')
                && self.archive(owner) == Some(&archive.path)
                && let Some(parent) = self.declared(owner)
            {
                for p in &parent.types {
                    if !params.iter().any(|q| q.name == p.name) {
                        params.push(p.clone());
                    }
                }
            }
            for m in c
                .members
                .iter_mut()
                .chain(&mut c.surface)
                .filter(|m| m.alias.is_none())
            {
                m.alias = crate::syntax::scala::decode(&m.name);
            }
        }
        let c = Arc::new(c);
        if expand {
            self.classes.lock().ok()?.put(name.into(), c.clone());
        }
        Some(c)
    }
    fn alias_target(&self, path: &str, budget: &mut usize) -> Option<String> {
        if path.len() > 8192 {
            return None;
        }
        let (owner, name) = types::base(path).rsplit_once('.')?;
        let hit = self.aliases.lock().ok()?.get(owner).cloned();
        let aliases = if let Some(cached) = hit {
            cached
        } else {
            // Share only the aliases. Keeping the full class here
            // would defeat eviction from the member cache.
            if !self.contains(owner) {
                return None;
            }
            *budget = budget.checked_sub(1)?;
            let items = Arc::new(self.read_class(owner, false)?.aliases.clone());
            self.aliases.lock().ok()?.put(owner.into(), items.clone());
            items
        };
        let alias = aliases.iter().find(|m| m.name == name)?;
        let env = types::bind(&alias.types, path);
        Some(types::replace(&alias.result, &env))
    }
    /// Follow re-exported aliases across classfiles. If a JVM type is
    /// available, restore only the parts that were lost during erasure.
    pub fn alias_signature(
        &self,
        mut path: String,
        jvm: Option<&str>,
        budget: &mut usize,
    ) -> Option<String> {
        for _ in 0..6 {
            let Some(next) = self.alias_target(&path, budget) else {
                break;
            };
            path = next;
            if let Some(ty) = jvm.and_then(|s| restore(s, &path, 0)) {
                return Some(ty);
            }
        }
        jvm.is_none().then_some(path)
    }
    pub fn methods(&self, name: &str) -> Option<Arc<Vec<Method>>> {
        if let Some(v) = self.members.lock().ok()?.get(name) {
            return Some(v.clone());
        }
        let mut found = Vec::new();
        let mut seen = HashSet::new();
        let mut signatures = HashSet::new();
        let mut pending = vec![name.to_owned()];
        while let Some(ty) = pending.pop() {
            let owner = types::base(&ty);
            if !seen.insert(owner.to_owned()) || seen.len() > 128 {
                continue;
            }
            let Some(class) = self.declared(owner) else {
                if name == ty {
                    return None;
                }
                continue;
            };
            let env = types::bind(&class.types, &ty);
            for m in &class.members {
                if !m.flags.contains(Flags::PUBLIC) || m.flags.contains(Flags::CTOR) {
                    continue;
                }
                if ty != name
                    && (m.flags.contains(Flags::CTOR)
                        || m.static_() && !m.field() && class.flags.contains(Flags::INTERFACE))
                {
                    continue;
                }
                let m = m.specialize(&env);
                if signatures.insert(m.dispatch_key(crate::text::Lang::Java, |t| m.erased_arg(t))) {
                    found.push(m)
                }
            }
            pending.extend(class.parents.iter().rev().map(|t| types::replace(t, &env)));
        }
        let methods = Arc::new(found);
        self.members.lock().ok()?.put(name.into(), methods.clone());
        Some(methods)
    }
}
