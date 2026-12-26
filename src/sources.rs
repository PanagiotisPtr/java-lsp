//! Materialize one dependency source on demand, with an outline fallback.
//! Read-only URIs distinguish the originating classpath, archive and verified contents.
use crate::{
    binary::{BinaryClass, Libraries},
    cache,
    syntax::{File, Flags, Method, simple},
    text::{Lang, Text},
    types,
};
use lru::LruCache;
use serde_json::Value;
use std::{
    fmt::Write as _,
    fs,
    io::{Read, Write},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex},
};
use zip::ZipArchive;

static FILES: LazyLock<Mutex<LruCache<u64, Arc<File>>>> =
    LazyLock::new(|| Mutex::new(LruCache::new(24.try_into().unwrap())));

static OUTLINES: LazyLock<Mutex<LruCache<String, PathBuf>>> =
    LazyLock::new(|| Mutex::new(LruCache::new(64.try_into().unwrap())));
pub fn missing(value: &Value) -> Option<PathBuf> {
    let loc = value
        .as_array()
        .map_or(value, |v| v.first().unwrap_or(&Value::Null));
    OUTLINES.lock().ok()?.get(loc["uri"].as_str()?).cloned()
}

pub fn is_library(uri: &str) -> bool {
    uri.contains("/java-lsp/sources-v1/")
}

fn platform(archive: &Path, release: u8) -> Option<PathBuf> {
    let p = match archive.extension()?.to_str()? {
        "jmod" => archive.parent()?.parent()?.join("lib/src.zip"),
        "sym" => {
            let home = crate::project::select_home(Some(release))?;
            if crate::project::jdk_version(&home)? != release {
                return None;
            }
            if release == 8 {
                home.join("src.zip")
            } else {
                home.join("lib/src.zip")
            }
        }
        "jar" if archive.file_name()? == "rt.jar" => {
            archive.parent()?.parent()?.parent()?.join("src.zip")
        }
        _ => return None,
    };
    p.is_file().then_some(p)
}

const MAX_SOURCE: u64 = 4 * 1024 * 1024;

fn source_names(owner: &str, c: &BinaryClass) -> impl Iterator<Item = (Lang, String)> {
    let base = owner.split('$').next().unwrap_or(owner).replace('.', "/");
    let dir = base.rfind('/').map_or("", |i| &base[..=i]).to_owned();
    let exact = c
        .source
        .iter()
        .filter(|s| !s.contains(['\\', '/']))
        .flat_map(move |s| [format!("{dir}{s}"), s.clone()]);
    exact
        .chain(["java", "kt", "scala"].map(|ext| format!("{base}.{ext}")))
        .filter_map(|file| Some((Lang::from_uri(&file)?, file)))
}

fn read_source(input: impl Read, lang: Lang, name: &str) -> Option<(Lang, String, String)> {
    let mut code = String::new();
    input.take(MAX_SOURCE + 1).read_to_string(&mut code).ok()?;
    (code.len() as u64 <= MAX_SOURCE).then(|| (lang, name.into(), code))
}

fn source(
    src: &Path,
    archive: &Path,
    owner: &str,
    c: &BinaryClass,
    version: Option<u8>,
) -> Option<(Lang, String, String)> {
    if let Some(name) = src.file_name().and_then(|n| n.to_str())
        && let Some(lang) = Lang::from_uri(name)
    {
        return read_source(fs::File::open(src).ok()?, lang, name);
    }
    let mut zip = ZipArchive::new(std::io::BufReader::new(fs::File::open(src).ok()?)).ok()?;
    let prefix = if archive.extension().is_some_and(|ext| ext == "jmod") {
        format!("{}/", archive.file_stem()?.to_str()?)
    } else {
        String::new()
    };
    for (lang, file) in source_names(owner, c) {
        let suffix = format!("/{file}");
        let Some(index) = version
            .and_then(|v| zip.index_for_name(&format!("META-INF/versions/{v}/{file}")))
            .or_else(|| zip.index_for_name(&format!("{prefix}{file}")))
            .or_else(|| zip.index_for_name(&format!("jvmMain/{file}")))
            .or_else(|| {
                let mut candidates = zip.file_names().enumerate().filter(|(_, path)| {
                    path.as_ref()
                        .is_ok_and(|s| !s.starts_with("META-INF/versions/") && s.ends_with(&suffix))
                });
                let (index, _) = candidates.next()?;
                candidates.next().is_none().then_some(index)
            })
        else {
            continue;
        };
        let entry = zip.by_index(index).ok()?;
        if entry.size() > MAX_SOURCE {
            return None;
        }
        return read_source(entry, lang, file.rsplit('/').next()?);
    }
    None
}

mod outline;
use outline::outline;

pub fn lookup(
    scope: u64,
    libs: &Libraries,
    owner: &str,
    member: Option<&Method>,
) -> Option<(Arc<File>, usize)> {
    let archive = archive(libs, owner)?;
    let paths = attachments(libs, archive, libs.embedded_sources(owner))?;
    paths.into_iter().find_map(|p| {
        let file = document(scope, libs, archive, owner, Some(&p))?;
        let pkg = owner.rsplit_once('.').map_or("", |p| p.0);
        if !file.pkg.is_empty() && file.pkg != pkg && !pkg.starts_with(&format!("{}.", file.pkg)) {
            return None;
        }
        let i = token(&file, owner, member)?;
        Some((file, i))
    })
}

fn attachments(libs: &Libraries, archive: &Path, embedded: bool) -> Option<Vec<PathBuf>> {
    // Re-check explicit attachments after indexing. An editor or build can
    // replace a previously authorized file or parent with a symbolic link.
    let attachment = libs
        .sources
        .get(archive)
        .filter(|p| p.canonicalize().is_ok_and(|real| real == **p));
    let paths = if archive.is_dir() {
        vec![attachment?.clone()]
    } else if archive.extension()? == "jar" && archive.file_name()? != "rt.jar" {
        let mut paths = Vec::new();
        if let Some(attachment) = attachment {
            paths.push(attachment.clone())
        }
        if embedded {
            paths.push(archive.to_owned())
        }
        paths.extend(crate::import::download::local(libs, archive));
        paths
    } else {
        vec![platform(archive, libs.release)?]
    };
    Some(paths)
}

pub fn descriptor(
    scope: u64,
    libs: &Libraries,
    module: &crate::modules::Module,
) -> Option<Arc<File>> {
    let archive = libs.module_archive(module)?;
    let name = "module-info.java";
    let paths = attachments(libs, archive, true).unwrap_or_default();
    for src in paths {
        let path = if src.is_dir() {
            let Ok(path) = src.join(name).canonicalize() else {
                continue;
            };
            if !path.starts_with(&src) {
                continue;
            }
            path
        } else {
            src
        };
        let load = || {
            let key = cache::hash(("module", scope, archive, cache::stamp(&path)?, &module.name));
            if let Some(file) = FILES.lock().ok()?.get(&key).cloned() {
                return Some(file);
            }
            let file = fs::File::open(&path).ok()?;
            let (_, _, code) = if path.ends_with(name) {
                read_source(file, Lang::Java, name)?
            } else {
                let mut zip = ZipArchive::new(std::io::BufReader::new(file)).ok()?;
                let index = zip
                    .index_for_name(&format!("{}/{name}", module.name))
                    .or_else(|| zip.index_for_name(name))?;
                read_source(zip.by_index(index).ok()?, Lang::Java, name)?
            };
            materialize(scope, archive, key, Lang::Java, name, code)
        };
        if let Some(file) = load()
            && crate::modules::Module::from_source(&file).is_some_and(|m| m.name == module.name)
        {
            return Some(file);
        }
    }
    if module.automatic {
        return None;
    }
    let mut code = format!(
        "// Module outline from bytecode. Only dependencies and exports are shown.\nmodule {} {{\n",
        module.name
    );
    for (dep, transitive) in &module.requires {
        let modifier = if *transitive { "transitive " } else { "" };
        writeln!(code, "    requires {modifier}{dep};").ok()?;
    }
    for (pkg, targets) in &module.exports {
        let to = if targets.is_empty() {
            String::new()
        } else {
            format!(" to {}", targets.join(", "))
        };
        writeln!(code, "    exports {pkg}{to};").ok()?;
    }
    code.push_str("}\n");
    let file = materialize(
        scope,
        archive,
        cache::hash(("module", scope, archive, &code)),
        Lang::Java,
        name,
        code,
    )?;
    if archive.extension().is_some_and(|e| e == "jar") {
        OUTLINES.lock().ok()?.put(file.uri.clone(), archive.into());
    }
    Some(file)
}

pub fn fallback(
    scope: u64,
    libs: &Libraries,
    owner: &str,
    member: Option<&Method>,
) -> Option<(Arc<File>, usize)> {
    let archive = archive(libs, owner)?;
    let file = document(scope, libs, archive, owner, None)?;
    let i = token(&file, owner, member).or_else(|| token(&file, owner, None))?;
    if archive.extension().is_some_and(|ext| ext == "jar") && !archive.is_dir() {
        OUTLINES.lock().ok()?.put(file.uri.clone(), archive.into());
    }
    Some((file, i))
}

fn archive<'a>(libs: &'a Libraries, owner: &str) -> Option<&'a Path> {
    libs.source_archive(owner).or_else(|| {
        libs.intrinsic(owner)?;
        libs.source_archive(if owner.starts_with("scala.") {
            "scala.Option"
        } else {
            "kotlin.Unit"
        })
    })
}

fn document(
    scope: u64,
    libs: &Libraries,
    archive: &Path,
    owner: &str,
    src: Option<&Path>,
) -> Option<Arc<File>> {
    let c = libs.declared(owner).or_else(|| libs.intrinsic(owner))?;
    // Key an unpacked attachment by the selected file. Directory timestamps
    // do not change when an editor writes a file in place.
    let attached;
    let src = if let Some(dir) = src.filter(|p| p.is_dir()) {
        attached = source_names(owner, &c).find_map(|(_, name)| {
            let path = dir.join(name).canonicalize().ok()?;
            (path.starts_with(dir) && path.is_file()).then_some(path)
        })?;
        Some(attached.as_path())
    } else {
        src
    };
    let key = cache::hash((
        scope,
        cache::stamp(archive)
            .or_else(|| cache::stamp(&archive.join(owner.replace('.', "/") + ".class")))?,
        src.map(cache::stamp),
        owner,
        libs.release,
    ));
    if let Some(file) = FILES.lock().ok()?.get(&key).cloned() {
        return Some(file);
    }
    let (lang, name, code) = if let Some(src) = src {
        source(src, archive, owner, &c, libs.source_version(owner))?
    } else {
        (
            Lang::Java,
            format!("{}.java", simple(owner)),
            outline(owner, &c),
        )
    };
    materialize(scope, archive, key, lang, &name, code)
}

fn materialize(
    scope: u64,
    archive: &Path,
    key: u64,
    lang: Lang,
    name: &str,
    code: String,
) -> Option<Arc<File>> {
    let dir =
        cache::subdir("sources-v1")?.join(format!("{:016x}", cache::hash((scope, archive, &code))));
    fs::create_dir_all(&dir).ok()?;
    if dir.is_symlink() {
        return None;
    }
    // Keep a useful tab title. Never use a path supplied by an archive.
    let ext = match lang {
        Lang::Java => "java",
        Lang::Kotlin => "kt",
        Lang::Scala => "scala",
    };
    let stem = name
        .rsplit_once('.')
        .map(|(s, _)| s)
        .filter(|s| {
            !s.is_empty() && s.len() <= 200 && s.chars().all(|c| crate::text::ident(c) || c == '-')
        })
        .unwrap_or("Declaration");
    let path = dir.join(format!("{stem}.{ext}"));
    if !path.exists() {
        let mut tmp = tempfile::NamedTempFile::new_in(&dir).ok()?;
        tmp.write_all(code.as_bytes()).ok()?;
        tmp.as_file()
            .set_permissions(fs::Permissions::from_mode(0o400))
            .ok()?;
        if let Err(e) = tmp.persist_noclobber(&path)
            && e.error.kind() != std::io::ErrorKind::AlreadyExists
        {
            return None;
        }
    }
    if path.is_symlink() || fs::read_to_string(&path).ok()? != code {
        return None;
    }
    let uri = crate::file_uri(&path)?;
    let file = Arc::new(File::parse(&uri, Text::new(code, lang), None));
    if file.text.source.len() <= 1024 * 1024 {
        FILES.lock().ok()?.put(key, file.clone());
    }
    Some(file)
}

fn token(file: &File, owner: &str, member: Option<&Method>) -> Option<usize> {
    let name = owner.trim_end_matches('$').replace('$', ".");
    let matches = |s: &str| s == name || s == owner || simple(s) == simple(&name);
    let class = || {
        file.classes
            .iter()
            .filter(|c| matches(&c.name))
            .min_by_key(|c| {
                (
                    c.name != name && c.name != owner,
                    c.flags.contains(Flags::OBJECT) != owner.ends_with('$'),
                )
            })
    };
    let Some(m) = member else {
        return Some(class()?.token);
    };
    if m.flags.contains(Flags::CTOR)
        && let Some(c) = class()
        && !file.methods.iter().any(|v| {
            v.flags.contains(Flags::CTOR)
                && v.owner == c.name
                && v.args.len() == m.signature().0.len()
        })
    {
        return Some(c.token);
    }
    if m.flags.contains(Flags::TYPE_ALIAS)
        && let Some((i, _)) = file
            .aliases
            .iter()
            .find(|(i, _)| file.text.word(*i) == m.name)
    {
        return Some(*i);
    }
    let args = if m.flags.contains(Flags::CTOR) && m.signature().0.len() != m.args.len() {
        m.signature().0
    } else {
        &m.args
    };
    let mut list = file
        .methods
        .iter()
        .filter(|v| {
            !v.flags.contains(Flags::LOCAL)
                && (v.name == m.name
                    || m.alias.as_ref() == Some(&v.name)
                    || v.flags.contains(Flags::CTOR)
                        && m.flags.contains(Flags::CTOR)
                        && matches(&v.owner))
                && v.args.len() + usize::from(v.receiver.is_some()) == args.len()
        })
        .collect::<Vec<_>>();
    // A concrete Scala forwarder can have an unrelated same-arity overload
    // declared on the class itself. Match its descriptor before its owner.
    let lang = file.text.lang;
    let mut prefer = |test: &dyn Fn(&Method) -> bool| {
        if list.len() > 1 && list.iter().any(|v| test(v)) {
            list.retain(|v| test(v))
        }
    };
    prefer(&|v| v.field() == m.field());
    prefer(&|v| {
        v.receiver
            .iter()
            .chain(&v.args)
            .zip(args)
            .all(|(a, b)| erases_to(lang, v, a, b))
    });
    prefer(&|v| matches(&v.owner));
    prefer(&|v| v.static_() == m.static_());
    let unique = |list: &[&Method]| {
        let first = list.first()?.token;
        list.iter().all(|v| v.token == first).then_some(first)
    };
    if let Some(i) = unique(&list) {
        return Some(i);
    }
    // Distinguish overloaded methods accepting namesakes like java.sql.Date
    // and java.util.Date. A simple source spelling can have a single import.
    list.retain(|v| {
        v.receiver.iter().chain(&v.args).zip(args).all(|(a, b)| {
            if !erases_to(lang, v, a, b) {
                return false;
            }
            let a = types::base(a);
            let b = types::base(b);
            if lang != Lang::Java || !b.contains('.') {
                return true;
            }
            if a.contains('.') {
                return b.replace('$', ".").ends_with(a);
            }
            !file
                .imports
                .iter()
                .any(|imp| simple(&imp.path) == a && imp.path != b.replace('$', "."))
        })
    });
    if let Some(i) = unique(&list) {
        return Some(i);
    }
    // A lambda's generic return type is erased. Inline overloads can
    // therefore have identical arguments but different JVM return types.
    list.retain(|v| erases_to(lang, v, &v.result, &m.result));
    unique(&list)
}

fn erases_to(lang: Lang, v: &Method, src: &str, jvm: &str) -> bool {
    let dst = simple(jvm);
    if let Some(elem) = src.strip_suffix("[]") {
        return dst
            .strip_suffix("[]")
            .is_some_and(|t| erases_to(lang, v, elem, t));
    }
    let name = types::base(src);
    if lang == Lang::Scala && matches!(name, "Array" | "scala.Array") {
        return dst.strip_suffix("[]").is_some_and(|t| {
            types::arguments(src)
                .first()
                .is_some_and(|a| erases_to(lang, v, a, t))
        });
    }
    if lang == Lang::Kotlin && name == "Array" {
        let Some(element) = dst.strip_suffix("[]") else {
            return false;
        };
        let args = types::arguments(src);
        let Some(arg) = args.first() else {
            return false;
        };
        let ty = types::base(arg);
        let erase = if *arg == "*" || arg.starts_with("in ") {
            "Object"
        } else if let Some(t) = v.types.iter().find(|p| p.name == ty) {
            t.bounds.first().map_or("Object", |b| types::base(b))
        } else {
            ty
        };
        return simple(types::boxed(types::mapped(lang, erase))) == element;
    }
    let mut ty = types::mapped(lang, name);
    if let Some(p) = v.types.iter().find(|p| p.name == name) {
        ty = p
            .bounds
            .first()
            .map_or("Object", |b| types::mapped(lang, types::base(b)));
    }
    if types::nullable(src) {
        ty = types::boxed(ty);
    }
    simple(ty) == dst
        || name
            .strip_suffix("Array")
            .is_some_and(|p| dst.strip_suffix("[]") == Some(types::mapped(lang, p)))
        || name == "Array" && dst.strip_suffix("[]").is_some_and(|t| types::boxed(t) == t)
        || lang == Lang::Kotlin
            && name
                .strip_prefix('U')
                .is_some_and(|p| types::mapped(lang, p) == dst && types::boxed(dst) != dst)
        || types::function(src)
            .is_some_and(|(params, _)| dst == format!("Function{}", params.len()))
}
