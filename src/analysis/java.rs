//! Per-open-file Rust compiler sessions. Changes outside the reachable source
//! graph leave both parsed files and completed semantic queries untouched.
use super::*;
use lru::LruCache;
use ristretto_compiler::{
    Analysis, ClassPathIndex, CompilerOptions, DiagnosticCode, FileId, Severity, Span, Workspace,
};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::{Mutex, Weak},
};

pub struct Engine(Mutex<LruCache<String, Session>>);
impl Default for Engine {
    fn default() -> Self {
        Self(Mutex::new(LruCache::new(48.try_into().unwrap())))
    }
}

impl Libraries {
    fn workspace(&self, roots: Vec<PathBuf>) -> Option<Workspace> {
        let v = self.release.clamp(8, 25).to_string();
        let named = !roots.is_empty();
        let (module_path, class_path) = self
            .class_path()
            .map(Path::to_owned)
            .partition(|p| named && (!p.is_dir() || p.join("module-info.class").is_file()));
        let options = CompilerOptions {
            java_home: self.home.clone(),
            source_version: v.parse().ok()?,
            target_version: v.parse().ok()?,
            no_system: self.home.is_none(),
            use_default_class_path: false,
            release: (self.jdk > self.release).then(|| v.parse().ok()).flatten(),
            class_path,
            module_path,
            module_source_path: roots,
            ..Default::default()
        };
        let mut weak = self.compiler[usize::from(named)].lock().ok()?;
        let cp = if let Some(index) = weak.upgrade() {
            index
        } else {
            let index = Arc::new(ClassPathIndex::from_options(&options).ok()?);
            *weak = Arc::downgrade(&index);
            index
        };
        Some(Workspace::with_classpath(options, cp))
    }
}
struct Session {
    libs: Weak<Libraries>,
    catalog: Weak<Catalog>,
    inputs: HashMap<String, Weak<File>>,
    extra: Vec<String>,
    ws: Workspace,
    view: Arc<View>,
    cost: usize,
    header: u64,
}
pub(super) struct View {
    pub db: Analysis,
    pub id: FileId,
    projected: HashMap<FileId, Arc<projection::SourceMap>>,
    pub partial: bool,
    jdk: u8,
    arguments: std::sync::OnceLock<Vec<u8>>,
    recovered: std::sync::OnceLock<recovery::Bindings>,
    inferred: std::sync::OnceLock<inference::Refinements>,
    completions: complete::Cache,
}
impl View {
    pub fn byte(&self, i: usize) -> u32 {
        let at = i as u32;
        self.projected.get(&self.id).map_or(at, |m| m.generated(at))
    }
    pub fn original(&self, start: u32, end: u32) -> Option<std::ops::Range<usize>> {
        let Some(map) = self.projected.get(&self.id) else {
            return Some(start as usize..end as usize);
        };
        let a = map.original(start)?;
        let b = if start == end {
            a
        } else {
            map.original(end.checked_sub(1)?)? + 1
        };
        Some(a as usize..b as usize)
    }
    pub(in crate::analysis) fn expression_id(
        &self,
        bytes: std::ops::Range<usize>,
    ) -> Option<ristretto_compiler::ast::ExprId> {
        let arena = &self.db.unit(self.id)?.arena;
        arena
            .exprs
            .iter()
            .rev()
            .find(|expr| {
                let span = arena.expr_span(expr.id).range;
                self.original(span.start, span.end).as_ref() == Some(&bytes)
            })
            .map(|expr| expr.id)
    }
    pub fn location<'a>(&self, w: &'a World, span: Span) -> Option<(&'a File, usize)> {
        let path = self.db.file(span.file)?.path.to_str()?;
        let mut src = w
            .files
            .get(path)
            .or_else(|| w.files.get(path.rsplit_once("#scala-package=")?.0))?;
        let at = span.range.start;
        let token = if let Some(map) = self.projected.get(&span.file) {
            if let Some(token) = map.names.get(&at) {
                if let Some((_, uri)) = map.owners.range(..=at).next_back() {
                    src = w.files.get(uri)?;
                }
                *token
            } else {
                src.text.index(map.original(at)? as usize)
            }
        } else {
            src.text.index(at as usize)
        };
        (token < src.text.tokens.len()).then_some((src, token))
    }
    pub fn definition<'a>(&self, w: &'a World, f: &File, i: usize) -> Option<(&'a File, usize)> {
        let at = self.byte(f.text.tokens.get(i)?.start());
        self.location(w, self.db.definition_at(self.id, at)?)
    }
    pub fn hover(&self, f: &File, i: usize) -> Option<String> {
        let at = self.byte(f.text.tokens.get(i)?.start());
        self.db.hover_at(self.id, at).map(|h| h.label)
    }
    pub fn diagnostics(&self, f: &File, incomplete: bool) -> Vec<Value> {
        let t = &f.text;
        let mut out = vec![];
        for (i, d) in self.db.diagnostics(self.id).into_iter().enumerate() {
            if self.recovered().handled.contains(&i) {
                continue;
            }
            if (incomplete || self.partial)
                && matches!(
                    d.code,
                    DiagnosticCode::UNRESOLVED
                        | DiagnosticCode::OVERLOAD
                        | DiagnosticCode::OVERRIDE
                        | DiagnosticCode::HIERARCHY
                )
            {
                continue;
            }
            let Some(std::ops::Range { start, end }) =
                self.original(d.span.range.start, d.span.range.end)
            else {
                continue;
            };
            if t.source.get(start..end).is_none() {
                continue;
            }
            if d.code == DiagnosticCode::OVERLOAD
                && d.message
                    .starts_with("invalid method reference: cannot find matching method")
                && self.delegating_reference(f, t.index(start)).is_some()
            {
                continue;
            }
            let severity = match d.severity {
                Severity::Error => 1,
                Severity::Warning => 2,
                Severity::Note => 3,
            };
            let msg = std::iter::once(&d.message)
                .chain(&d.details)
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join("\n");
            out.push(json!({"range":t.span(start..end),"source":"java-lsp","message":msg,"code":d.code.0,"severity":severity}));
            if out.len() == 100 {
                break;
            }
        }
        out
    }
    // Ristretto 0.37 erases the functional target of this(Type::method)
    // inside an inner class of a generic class. Recheck the declared parameter,
    // SAM, arguments and exceptions before accepting such a reference.
    fn delegating_reference(&self, f: &File, i: usize) -> Option<Call<'static>> {
        use ristretto_compiler::{
            sema::env::is_exception_covered, types::hierarchy::is_assignable,
        };
        let t = &f.text;
        if i < 4
            || t.word(i - 1) != "::"
            || t.word(i - 3) != "("
            || t.word(i - 4) != "this"
            || t.word(i + 1) != ")"
        {
            return None;
        }
        let symbols = self.db.symbols().for_file(self.id);
        let token = f.owner(i)?.token;
        let inner = symbols.source_classes_iter().find(|c| {
            c.file_id == self.id && c.name_span.range.start == self.byte(t.tokens[token].start())
        })?;
        if symbols
            .get_class_sym(inner.enclosing_class?)?
            .type_params
            .is_empty()
        {
            return None;
        }
        let ctor = unique(
            inner
                .methods
                .iter()
                .filter(|m| m.is_constructor() && m.params.len() == 1),
        )?;
        let ft = symbols.resolve_functional_interface(&ctor.params[0])?;
        if ft.sam_return_type != Type::Void {
            return None;
        }
        let owner = unique(
            symbols
                .source_classes_iter()
                .filter(|c| c.simple_name.as_str() == t.word(i - 2)),
        )?;
        let m = unique(
            owner
                .methods
                .iter()
                .filter(|m| m.name.as_str() == t.word(i) && m.is_static()),
        )?;
        if (!m.is_public() && owner.file_id != self.id)
            || m.params.len() != ft.sam_param_types.len()
            || !m
                .params
                .iter()
                .zip(&ft.sam_param_types)
                .all(|(param, arg)| is_assignable(symbols, param, arg))
            || m.throws
                .iter()
                .any(|ex| !is_exception_covered(symbols, ex, &ft.sam_throws))
        {
            return None;
        }
        Some(Call {
            owner: m.owner.as_str().replace('/', "."),
            name: m.name.as_str(),
            descriptor: m.descriptor.as_str(),
            result: m.return_type.erasure().to_string(),
            args: m.params.iter().map(describe).collect(),
            span: Some(m.span),
        })
    }
}
impl Session {
    fn fresh(&self, w: &World) -> bool {
        self.catalog.as_ptr() == Arc::as_ptr(&w.catalog)
            && self.inputs.iter().all(|(uri, weak)| {
                w.files
                    .get(uri)
                    .is_some_and(|s| Arc::as_ptr(s) == weak.as_ptr())
            })
    }
}

impl File {
    /// A caller needs the declarations of referenced classes, including
    /// constant values, annotations and bodies used for return-type inference.
    fn headers(&self) -> impl Iterator<Item = std::ops::Range<usize>> + '_ {
        let classes = self
            .classes
            .iter()
            .filter(|c| !c.flags.contains(Flags::LOCAL))
            .map(|c| c.span.start..c.body.start);
        let methods = self
            .methods
            .iter()
            .filter(|m| m.origin == Origin::Declared && !m.flags.contains(Flags::LOCAL))
            .map(|m| {
                if m.body.is_empty() || m.field() || m.result == "?" {
                    m.span.clone()
                } else {
                    m.span.start..m.span.end.min(m.body.start)
                }
            });
        classes.chain(methods)
    }
    fn header_hash(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::hash::DefaultHasher::new();
        self.pkg.hash(&mut h);
        for imp in &self.imports {
            imp.path.hash(&mut h);
        }
        for r in self
            .headers()
            .filter(|r| !r.is_empty() && r.end <= self.text.tokens.len())
        {
            self.text.source[self.text.tokens[r.start].start()..self.text.tokens[r.end - 1].end()]
                .hash(&mut h);
        }
        h.finish()
    }

    /// Keep offsets stable so cross-file navigation needs no second mapping.
    /// The edited file itself always goes to the compiler verbatim.
    fn declarations(&self) -> String {
        let mut bytes = self.text.source.as_bytes().to_vec();
        for m in &self.methods {
            let r = &m.body;
            // The implicit canonical constructor of a record is scoped to
            // the entire record body. It has no body of its own to omit.
            if m.field()
                || !m.span.contains(&r.start)
                || r.len() <= 2
                || self.text.word(r.start) != "{"
                || self.text.word(r.end - 1) != "}"
            {
                continue;
            }
            let start = self.text.tokens[r.start].end();
            let end = self.text.tokens[r.end - 1].start();
            bytes[start..end].fill(b' ');
        }
        String::from_utf8(bytes).expect("only complete token ranges were replaced")
    }
}
impl World {
    /// Reuse only candidate names. Resolve visibility and the current source
    /// on every walk, as callers may use different build targets.
    fn referenced<'a>(
        &'a self,
        file: &'a File,
        f: &'a File,
        extra: &mut impl FnMut(&'a File),
    ) -> Arc<BTreeSet<String>> {
        let root = f.uri == file.uri;
        let t = &file.text;
        let cache = !root && t.lang == Lang::Java;
        if cache && let Some(names) = self.with_names(file, |n| n.referenced.clone()).flatten() {
            return names;
        }
        let modules = self.imported_packages(file);
        let mut names = HashSet::new();
        // Stable visitation order keeps the partial graph reproducible.
        let mut classes = BTreeSet::new();
        let mut visit = |i: usize| {
            let word = t.word(i);
            if !id(word) {
                return;
            }
            if self.filenames.contains_key(word) && i >= 2 && t.word(i - 1) == "." {
                let mut a = i;
                while a >= 2 && i - a < 64 && t.word(a - 1) == "." && id(t.word(a - 2)) {
                    a -= 2
                }
                if a != i {
                    classes.insert((a..=i).map(|j| t.word(j)).collect::<String>());
                }
            }
            if !names.insert(word) {
                return;
            }
            if self.filenames.contains_key(word) {
                classes.insert(qualified(&file.pkg, word));
                if t.lang == Lang::Scala {
                    for (_, pkg) in &file.scala.packages {
                        let key = qualified(pkg, word);
                        if self.classes.contains_key(&key) {
                            classes.insert(key);
                        }
                    }
                }
                if let Some(packages) = &modules {
                    for pkg in packages.keys() {
                        let key = qualified(pkg, word);
                        if self.classes.contains_key(&key) {
                            classes.insert(key);
                        }
                    }
                }
                for imp in &file.imports {
                    if let Some(pkg) = imp
                        .path
                        .strip_suffix(".*")
                        .or_else(|| imp.path.strip_suffix("._"))
                    {
                        classes.insert(qualified(pkg, word));
                    }
                }
            }
            if t.lang != Lang::Java
                && self.aliases.contains_key(word)
                && let Some((src, _, _)) = self.alias_source(file, 0, word)
                && self.visible(f, &src.uri)
            {
                extra(src)
            }
        };
        if root || !file.aliases.is_empty() {
            (0..t.tokens.len()).for_each(&mut visit);
        } else {
            file.headers().flatten().for_each(&mut visit);
        }
        // Only inferred signatures can reach external top-level functions.
        if t.lang != Lang::Java {
            let mut seen = HashSet::new();
            for m in file
                .methods
                .iter()
                .filter(|m| m.result == "?" && !m.body.is_empty())
            {
                for i in m.body.clone() {
                    let name = t.word(i);
                    if id(name) && seen.insert(name) {
                        for (src, method) in self.exported(file, Some(name)) {
                            if src.uri != file.uri
                                && file.imports_member(usize::MAX, src, method, name)
                                && self.visible(file, &src.uri)
                                && self.visible(f, &src.uri)
                            {
                                extra(src)
                            }
                        }
                    }
                }
            }
        }
        for imp in &file.imports {
            if !root && !imp.static_ && !names.contains(file.import_name(imp)) {
                continue;
            }
            if imp.alias.is_some()
                && let Some((src, _, _)) = self.alias_source(file, 0, file.import_name(imp))
                && self.visible(f, &src.uri)
            {
                extra(src);
            }
            let mut name = imp.path.as_str();
            while !name.is_empty() {
                if self.classes.contains_key(name) {
                    classes.insert(name.to_owned());
                    break;
                }
                name = name.rsplit_once('.').map_or("", |x| x.0)
            }
        }

        let classes = Arc::new(classes);
        if cache && classes.len() <= 512 {
            self.with_names(file, |n| n.referenced = Some(classes.clone()));
        }
        classes
    }
    fn requirements<'a>(&'a self, f: &'a File) -> (HashSet<&'a str>, bool) {
        let mut inputs = HashSet::from([f.uri.as_str()]);
        let mut pending = VecDeque::from([f]);
        let mut bytes = f.text.source.len();
        let mut partial = false;
        while let Some(file) = pending.pop_front() {
            let mut add = |src: &'a File| {
                if inputs.contains(src.uri.as_str()) {
                    return;
                }
                let next = bytes + src.text.source.len();
                if next > 3 * 1024 * 1024 || inputs.len() >= 512 {
                    partial = true;
                    return;
                }
                inputs.insert(&src.uri);
                bytes = next;
                pending.push_back(src);
            };
            if file.uri == f.uri {
                self.module_inputs(f, &mut add)
            }
            for name in self.referenced(file, f, &mut add).iter() {
                if let Some(sources) = self.sources(f, name) {
                    for src in sources.files() {
                        add(src);
                    }
                }
            }
        }
        (inputs, partial)
    }
    pub(crate) fn library_arc(&self, uri: &str) -> &Arc<Libraries> {
        if let Some(dep) = self.dependencies.get(uri) {
            &dep.libs
        } else if let Some(folder) = self.folder(uri) {
            folder.libraries(uri)
        } else {
            &self.libs
        }
    }

    pub(super) fn java(&self, f: &File) -> Option<Arc<View>> {
        if f.text.lang != Lang::Java || f.text.source.len() > 4 * 1024 * 1024 {
            return None;
        }
        let libs = self.library_arc(&f.uri);
        if libs.release == 0 {
            return None;
        }
        let mut cache = self.java_cache.0.lock().ok()?;
        if let Some(s) = cache.get(&f.uri)
            && s.libs.as_ptr() == Arc::as_ptr(libs)
            && s.fresh(self)
        {
            return Some(s.view.clone());
        }
        let old = cache
            .pop(&f.uri)
            .filter(|s| s.libs.as_ptr() == Arc::as_ptr(libs));
        drop(cache);
        let (wanted, partial) = self.requirements(f);
        let roots = if libs.release >= 9 {
            self.module_roots(&wanted)
        } else {
            vec![]
        };
        let old = old.filter(|s| s.ws.options().module_source_path == roots);
        let header = f.header_hash();
        let same_catalog = old.as_ref().is_some_and(|s| {
            s.catalog.as_ptr() == Arc::as_ptr(&self.catalog) && s.header == header
        });
        let (mut ws, mut inputs, mut projected, mut extra) = match old {
            Some(s) => (s.ws, s.inputs, s.view.projected.clone(), s.extra),
            None => (
                libs.workspace(roots)?,
                HashMap::new(),
                HashMap::new(),
                Vec::new(),
            ),
        };
        let reproject = !same_catalog
            || wanted.len() != inputs.len()
            || inputs.iter().any(|(uri, old)| {
                *uri != f.uri
                    && self
                        .files
                        .get(uri)
                        .is_none_or(|src| old.as_ptr() != Arc::as_ptr(src))
            });
        if reproject {
            for path in extra.drain(..) {
                ws.remove_file(Path::new(&path));
            }
        }
        inputs.retain(|uri, _| {
            if wanted.contains(uri.as_str()) {
                return true;
            }
            ws.remove_file(Path::new(uri));
            false
        });
        let mut maps = vec![];
        let mut bytes = 0;
        for uri in wanted {
            let src = self.files.get(uri)?;
            bytes += src.text.source.len();
            if inputs
                .get(uri)
                .is_some_and(|w| w.as_ptr() == Arc::as_ptr(src))
                && uri != f.uri
                && (src.text.lang == Lang::Java || !reproject)
            {
                continue;
            }
            let (stub, map) = if src.text.lang == Lang::Java
                && uri != f.uri
                && !src.text.source.contains("lombok")
            {
                (src.declarations(), None)
            } else {
                self.project(src, &src.pkg)
            };
            // Scala permits multiple package blocks in a file. Java needs
            // one compilation unit for each distinct package.
            if src.text.lang == Lang::Scala {
                let mut seen = HashSet::new();
                for (span, pkg) in &src.scala.packages {
                    if span.end == usize::MAX
                        || src.text.word(span.start + 1) == "object"
                        || pkg == &src.pkg
                        || !seen.insert(pkg)
                    {
                        continue;
                    }
                    let (code, map) = self.project(src, pkg);
                    bytes += code.len();
                    let key = format!("{uri}#scala-package={}", span.start);
                    ws.set_file(&key, code);
                    maps.push((key.clone(), map));
                    extra.push(key);
                }
            }
            bytes += stub.len().saturating_sub(src.text.source.len());
            ws.set_file(uri, stub);
            maps.push((uri.to_owned(), map));
            inputs.insert(uri.into(), Arc::downgrade(src));
        }
        let db = ws.analysis();
        let id = db.file_id(Path::new(&f.uri))?;
        projected.retain(|id, _| db.file(*id).is_some());
        for (uri, map) in maps {
            let id = db.file_id(Path::new(&uri))?;
            if let Some(map) = map {
                projected.insert(id, Arc::new(map));
            } else {
                projected.remove(&id);
            }
        }
        let mut view = View {
            db,
            id,
            projected,
            partial,
            jdk: libs.jdk,
            arguments: Default::default(),
            recovered: Default::default(),
            inferred: Default::default(),
            completions: Default::default(),
        };
        view.check_references(f, &mut ws);
        let view = Arc::new(view);
        let mut cache = self.java_cache.0.lock().ok()?;
        // Bound by size as well as count. Charge shared classpaths only once.
        let cost = bytes * 24 + 128 * 1024;
        cache.put(
            f.uri.clone(),
            Session {
                ws,
                view: view.clone(),
                inputs,
                extra,
                header,
                cost,
                catalog: Arc::downgrade(&self.catalog),
                libs: Arc::downgrade(libs),
            },
        );
        let mut paths = HashSet::new();
        let keep = cache
            .iter()
            .scan(0usize, |sum, (_, s)| {
                *sum += s.cost;
                if paths.insert(s.libs.as_ptr()) {
                    *sum += s
                        .libs
                        .upgrade()
                        .map_or(usize::MAX / 512, |l| l.size_hint() * 300 + 2 * 1024 * 1024)
                }
                (*sum < 512 * 1024 * 1024).then_some(())
            })
            .count()
            .max(1);
        while cache.len() > keep {
            cache.pop_lru();
        }
        Some(view)
    }
}

use ristretto_compiler::{
    ast::{Expr, ExprKind},
    sema::{ClassSymbol, MethodSymbol, Resolution},
    types::{Type, TypeArg},
};
mod binding;
mod complete;
pub(super) mod expected;
mod inference;
mod preview;
mod recovery;
mod witness;
use binding::{Call, describe};

impl View {
    pub fn ty(&self, f: &File, i: usize) -> Option<(String, bool)> {
        self.expression_type(f, i, f.text.tokens.get(i)?.end().checked_sub(1)?)
    }

    /// The last character of a binary expression also belongs to its
    /// right operand. Use the operator when the full type is needed.
    pub fn expression_type(&self, f: &File, i: usize, at: usize) -> Option<(String, bool)> {
        let end = self.byte(f.text.tokens.get(i)?.end().checked_sub(1)?) + 1;
        let expr = self.db.innermost_expr_at_offset(self.id, self.byte(at))?;
        if expr.span.range.end != end {
            return None;
        }
        let sema = self.db.unit_sema(self.id)?;
        let ty = self
            .inferred(f, expr.id)
            .unwrap_or_else(|| sema.get_type(expr.id));
        if ty.is_error() {
            return None;
        }
        let static_ = matches!(sema.get_resolution(expr.id), Some(Resolution::Type(_)));
        Some((self.read_type(f, i, ty), static_))
    }
    pub fn probe(&self, w: &World, f: &File, i: usize) -> Option<Value> {
        if let Some(p) = f.type_parameter(i) {
            return Some(json!({"result":p.name,"sourceOffset":f.text.tokens[p.token].start()}));
        }
        let at = self.byte(f.text.tokens[i].start());
        if let Some(c) = self.call(f, i) {
            return Some(
                json!({"owner":c.owner,"name":c.name,"descriptor":c.descriptor,"result":c.result,"arguments":c.args,
             "sourceOffset":c.span.and_then(|s|self.location(w,s)).map(|(f,token)|f.text.tokens[token].start())}),
            );
        }
        let key = f.text.word(i);
        // Local class identifiers omit the JVM ordinal in display types.
        // Match declaration spans to recover their distinct binary names.
        if f.classes
            .iter()
            .any(|c| c.flags.contains(Flags::LOCAL) && f.text.word(c.token) == key)
            && let Some(span) = self.db.definition_at(self.id, at)
            && let Some(c) = self
                .db
                .symbols()
                .for_file(self.id)
                .source_classes_iter()
                .find(|c| c.name_span == span)
        {
            return Some(json!({"result":c.internal_name.replace('/',".")}));
        }
        let expr = self.db.innermost_expr_at_offset(self.id, at)?;
        let unit = self.db.unit_sema(self.id)?;
        match unit.get_resolution(expr.id)? {
            Resolution::Local { name, .. } if name.as_str() == key => {
                let ty = self
                    .inferred(f, expr.id)
                    .unwrap_or_else(|| unit.get_type(expr.id));
                Some(json!({"result":self.read_type(f,i,ty)}))
            }
            Resolution::Type(owner) if owner.rsplit(['/', '$']).next() == Some(key) => {
                Some(json!({"result":owner.replace('/',".")}))
            }
            Resolution::Field { .. } => {
                let (owner, descriptor, ty, _) = self.field(f, i)?;
                Some(json!({"owner":owner,"name":key,"descriptor":descriptor,"result":ty}))
            }
            Resolution::ArrayLength if key == "length" => {
                Some(json!({"owner":"Array","name":"length","descriptor":"I","result":"int"}))
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{project, text::Text};

    fn put(w: &mut World, name: &str, src: &str) {
        let uri = format!("file:///{name}");
        let ver = w.files.get(&uri).and_then(|f| f.ver).unwrap_or_default() + 1;
        w.insert(Arc::new(File::parse(
            &uri,
            Text::new(src.into(), Lang::from_uri(name).unwrap()),
            Some(ver),
        )));
    }
    fn world() -> World {
        World {
            ready: true,
            libs: Arc::new(project::LocalClasspath::default().libraries_for(
                &[],
                project::select_home(None),
                None,
            )),
            ..World::default()
        }
    }
    #[test]
    fn caller_graph_rechecks_transitive_signatures_and_body_dependencies() {
        let mut w = world();
        put(
            &mut w,
            "Use.java",
            "class Use { Object get(Api a){return a.data().count();}}",
        );
        put(
            &mut w,
            "Api.java",
            "class Api { Value data(){return null;}}",
        );
        put(
            &mut w,
            "Value.java",
            "class Value { int count(){return 3;}}",
        );
        let infer = |w: &World| {
            let f = &w.files["file:///Use.java"];
            let i = f.text.index(f.text.source.find("count").unwrap());
            w.java(f).unwrap().call(f, i).unwrap().result
        };
        assert_eq!(infer(&w), "int");
        let old = w.clone();
        put(
            &mut w,
            "Value.java",
            "class Value { long count(){return 3L;}}",
        );
        assert_eq!(infer(&w), "long");
        put(
            &mut w,
            "Other.java",
            "class Other { static String count(){return null;}}",
        );
        assert_eq!(infer(&w), "long");
        put(
            &mut w,
            "Use.java",
            "class Use { Object get(Api a){return Other.count();}}",
        );
        assert_eq!(infer(&w), "java.lang.String");
        assert_eq!(infer(&old), "int");
    }

    #[test]
    fn wide_dependency_graph_stays_bounded() {
        let mut w = World::default();
        let mut use_all = String::from("class Use {");
        for i in 0..540 {
            put(&mut w, &format!("D{i}.java"), &format!("class D{i} {{}}"));
            use_all.push_str(&format!("D{i} m{i};"));
        }
        put(&mut w, "Use.java", &format!("{use_all}}}"));
        let f = &w.files["file:///Use.java"];
        let (graph, partial) = w.requirements(f);
        assert!(partial && graph.len() == 512 && graph.contains(f.uri.as_str()));
        assert_eq!(graph, w.requirements(f).0);
    }

    #[test]
    fn unrelated_edits_reuse_queries_and_signature_edits_refresh_callers() {
        let mut w = world();
        put(
            &mut w,
            "Use.java",
            "package p; import api.Api; class Use { Object read(Api api) { return api.label(); } }",
        );
        put(
            &mut w,
            "Api.kt",
            "package api\nclass Api { fun label(): Int = 1 }",
        );
        put(&mut w, "Other.java", "class Other { int n() {return 1;} }");
        let f = w.files["file:///Use.java"].clone();
        let token = f.text.index(f.text.source.find("label").unwrap());
        let one = w.java(&f).unwrap();
        assert_eq!(one.call(&f, token).unwrap().result, "int");
        assert_eq!(one.db.files().len(), 2);
        let old = w.clone();
        put(&mut w, "Other.java", "class Other { int n() {return 2;} }");
        assert!(Arc::ptr_eq(&one, &w.java(&f).unwrap()));
        put(
            &mut w,
            "Api.kt",
            "package api\nclass Api { fun label(): String = \"value\" }",
        );
        let two = w.java(&f).unwrap();
        assert!(!Arc::ptr_eq(&one, &two));
        assert_eq!(two.call(&f, token).unwrap().result, "java.lang.String");
        let (target, index) = two.definition(&w, &f, token).unwrap();
        assert_eq!(target.uri, "file:///Api.kt");
        assert_eq!(target.text.word(index), "label");
        assert_eq!(old.java(&f).unwrap().call(&f, token).unwrap().result, "int");
        assert_eq!(
            w.java(&f).unwrap().call(&f, token).unwrap().result,
            "java.lang.String"
        );
    }
    #[test]
    fn indirect_kotlin_signature_changes_and_undo_refresh_java_callers() {
        let mut w = world();
        for (src, api, result, before, after) in [
            (
                "typealias Reply = String",
                "fun get():Reply = TODO()",
                "String",
                "java.lang.String",
                "int",
            ),
            (
                "typealias Reply<T> = List<T>",
                "fun get():Reply<String> = TODO()",
                "java.util.List<String>",
                "java.util.List<java.lang.String>",
                "java.util.Set<java.lang.String>",
            ),
            (
                "fun provide(): String = TODO()",
                "fun get() = provide()",
                "String",
                "java.lang.String",
                "int",
            ),
            (
                "class Impl {fun read():String = TODO()}",
                "fun get() = Impl().read()",
                "String",
                "java.lang.String",
                "int",
            ),
        ] {
            put(
                &mut w,
                "Use.java",
                &format!(
                    "package app; class Use {{ {result} call(Api api){{ return api.get(); }} }}"
                ),
            );
            put(
                &mut w,
                "Api.kt",
                &format!("package app\nclass Api {{ {api} }}"),
            );
            let f = w.files["file:///Use.java"].clone();
            let i = f.text.index(f.text.source.find("get").unwrap());
            for (s, expected) in [
                (src.into(), before),
                (src.replace("String", "Int").replace("List", "Set"), after),
                (src.into(), before),
            ] {
                put(&mut w, "Impl.kt", &format!("package app\n{s}"));
                let view = w.java(&f).unwrap();
                assert_eq!(view.call(&f, i).unwrap().result, expected, "{s}");
                if w.libs.home.is_some() {
                    assert_eq!(
                        view.diagnostics(&f, false).is_empty(),
                        expected == before,
                        "{s}"
                    );
                }
            }
        }
    }
    #[test]
    fn inserting_text_before_a_method_does_not_reuse_its_old_location() {
        let mut w = world();
        put(
            &mut w,
            "Use.java",
            "class Use { int f(Api a){return a.value();} }",
        );
        let f = w.files["file:///Use.java"].clone();
        let i = f.text.index(f.text.source.find("value").unwrap());
        for body in ["", "int a=100;", "int c=1; int n=42;", ""] {
            put(
                &mut w,
                "Api.java",
                &format!("class Api {{ void helper(){{ {body} }} int value(){{return 1;}} }}"),
            );
            let (decl, j) = w.java(&f).unwrap().definition(&w, &f, i).unwrap();
            assert_eq!(decl.text.word(j), "value", "body {body}");
        }
    }
}
