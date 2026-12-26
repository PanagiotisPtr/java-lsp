//! Resolution against immutable workspace revisions. Class identity includes the package.
//! Unresolved or ambiguous candidates are not safe edit targets.
mod actions;
mod assist;
mod calls;
mod completion;
mod documentation;
mod editor;
mod hierarchy;
pub mod highlight;
mod imports;
mod inspections;
mod java;
mod lookup;
mod model;
mod module_imports;
mod projection;
mod refactor;
mod resolve;
mod scala;
mod search;
mod spring;
use crate::{
    binary::Libraries,
    syntax::{File, Method, getter, id, literal_type, simple},
    text::{Lang, ident},
};
use crate::{
    syntax::{Flags, Origin, qualified},
    types,
};
use lookup::{Member, Site};
use resolve::Resolver;
use search::{Search, Symbol};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

#[derive(Default)]
pub struct Catalog(std::sync::OnceLock<std::sync::Mutex<lru::LruCache<usize, lookup::Names>>>);

// Keep direct references in inverted indexes. All occurrences point to
// this snapshot's file, avoiding a URI allocation and a tree lookup per hit.
type Declarations = imbl::OrdMap<String, Vec<(Arc<File>, usize)>>;

#[derive(Default, Clone)]
pub struct World {
    pub versions: crate::languages::Versions,
    pub preview: bool,
    pub java_cache: Arc<java::Engine>,
    pub catalog: Arc<Catalog>,
    pub ancestry: Arc<lookup::Ancestry>,
    pub(crate) aliases: Declarations,
    pub exports: Declarations,
    pub filenames: imbl::OrdMap<String, u32>,
    pub files: imbl::OrdMap<String, Arc<File>>,
    pub libs: Arc<Libraries>,
    pub(crate) package_defaults: imbl::OrdMap<String, (String, Flags)>,
    pub modules: imbl::OrdMap<String, Arc<crate::modules::Module>>,
    pub folders: Arc<Vec<crate::workspace::Folder>>,
    // Open library buffers borrow their exact classpath from the original jump.
    pub(crate) dependencies: imbl::OrdMap<String, Dependency>,
    pub classes: Declarations,
    pub ready: bool,
    pub(crate) spring: imbl::OrdMap<String, Arc<spring::Info>>,
    pub document_changes: bool,
    pub resource_rename: bool,
    pub resource_create: bool,
    pub preview_workspace_edits: bool,
    pub hierarchy: bool,
    pub snippets: bool,
    pub completion_edits: bool,
    pub legacy_snippets: bool,
    pub completion_markdown: bool,
    pub markdown: bool,
    pub disabled_inspections: Arc<BTreeSet<String>>,
    pub ignored_size_types: Arc<BTreeSet<String>>,
    pub show_document: bool,
}
#[derive(Clone)]
pub(crate) struct Dependency {
    pub origin: String,
    pub scope: u64,
    pub libs: Arc<Libraries>,
}
struct Sources<'a> {
    primary: &'a File,
    token: usize,
    parts: Vec<&'a File>,
}
impl<'a> Sources<'a> {
    fn files(self) -> impl Iterator<Item = &'a File> {
        std::iter::once(self.primary).chain(self.parts)
    }
}
fn unique<T>(mut iter: impl Iterator<Item = T>) -> Option<T> {
    let x = iter.next()?;
    iter.next().is_none().then_some(x)
}
fn display(m: &Method) -> String {
    display_from(m, 0)
}
fn display_from(m: &Method, skip: usize) -> String {
    let (args, ret) = m.signature();
    let args = args.get(skip..).unwrap_or_default();
    let owner = scala::unscoped(&m.owner);
    if m.field() {
        return format!("{} {}.{}", ret, owner, m.name);
    }
    let mut label = if m.flags.contains(Flags::CTOR) {
        format!("{}({})", owner, args.join(", "))
    } else {
        format!("{} {}.{}({})", ret, owner, m.name, args.join(", "))
    };
    if !m.throws.is_empty() {
        label.push_str(" throws ");
        label.push_str(&m.throws.join(", "));
    }
    label
}

impl World {
    fn contract_flags(&self, item: &Member<'_>) -> Flags {
        let flags = item.m.flags;
        item.source
            .filter(|f| f.text.lang == Lang::Java)
            .map_or(flags, |f| flags.scoped(self.null_scope(f)))
    }
    fn null_scope(&self, file: &File) -> Flags {
        let package = file
            .uri
            .rsplit_once('/')
            .and_then(|(dir, _)| self.package_defaults.get(dir))
            .filter(|(name, _)| *name == file.pkg)
            .map_or(Flags::empty(), |(_, scope)| *scope);
        self.module(&file.uri)
            .map_or(package, |m| package.scoped(m.null_scope))
    }
    pub fn insert(&mut self, file: Arc<File>) {
        let unchanged = self.files.get(&file.uri).is_some_and(|f| {
            f.classes
                .iter()
                .map(|c| (&c.name, c.flags,&c.parents))
                .eq(file.classes.iter().map(|c| (&c.name, c.flags,&c.parents)))
                && (f.classes.iter().all(|c|c.parents.is_empty()) || f.imports.iter().map(|i|(&i.path,f.import_name(i))).eq(file.imports.iter().map(|i|(&i.path,file.import_name(i)))))
                // An alias also depends on imports in its defining file.
                // Keep expanded types only while that input is unchanged.
                && (f.aliases.is_empty() && file.aliases.is_empty()
                    || f.text.source==file.text.source)
                && f.exports()
                    .map(|(_, m)| &m.name)
                    .eq(file.exports().map(|(_, m)| &m.name))
        }) && !file.uri.ends_with("module-info.java");
        self.unindex(&file.uri, unchanged);
        if !unchanged {
            self.catalog = Arc::default()
        }
        if let Some(dir) = file.uri.strip_suffix("/package-info.java")
            && let Some(stop) =
                (0..file.text.tokens.len()).find(|&i| file.text.word(i) == "package")
        {
            let scope = file.null_scope(0..stop);
            if !scope.is_empty() {
                self.package_defaults
                    .insert(dir.to_owned(), (file.pkg.clone(), scope));
            }
        }
        if let Some(prefix) = file.uri.strip_suffix("module-info.java")
            && !crate::sources::is_library(&file.uri)
            && let Some(module) = crate::modules::Module::from_source(&file)
        {
            self.modules.insert(prefix.into(), Arc::new(module));
        }
        for c in &file.classes {
            let entries = self.classes.entry(c.name.clone()).or_default();
            if entries.last().is_none_or(|(src, _)| src.uri != file.uri) {
                entries.push((file.clone(), c.token));
                if !unchanged {
                    *self
                        .filenames
                        .entry(simple(&c.name).to_owned())
                        .or_default() += 1;
                }
            }
        }
        for (i, _) in &file.aliases {
            self.aliases
                .entry(file.text.word(*i).into())
                .or_default()
                .push((file.clone(), *i));
        }
        for (i, m) in file.exports() {
            self.exports
                .entry(m.name.clone())
                .or_default()
                .push((file.clone(), i))
        }
        if let Some(info) = spring::Info::read(&file) {
            self.spring.insert(file.uri.clone(), Arc::new(info));
        }
        self.files.insert(file.uri.clone(), file);
    }
    pub fn remove(&mut self, uri: &str) {
        self.catalog = Arc::default();
        self.unindex(uri, false)
    }
    fn unindex(&mut self, uri: &str, unchanged: bool) {
        // An edited base declaration can change distant derived types.
        if self.ancestry.get().is_some() {
            self.ancestry = Arc::default()
        }
        self.spring.remove(uri);
        if let Some(dir) = uri.strip_suffix("/package-info.java") {
            self.package_defaults.remove(dir);
        }
        if let Some(prefix) = uri.strip_suffix("module-info.java") {
            self.modules.remove(prefix);
        }
        if let Some(old) = self.files.remove(uri) {
            for (i, _) in &old.aliases {
                let name = old.text.word(*i);
                if let Some(list) = self.aliases.get_mut(name) {
                    list.retain(|(src, _)| src.uri != uri);
                    if list.is_empty() {
                        self.aliases.remove(name);
                    }
                }
            }
            for (_, m) in old.exports() {
                if let Some(entries) = self.exports.get_mut(&m.name) {
                    entries.retain(|(src, _)| src.uri != uri);
                    if entries.is_empty() {
                        self.exports.remove(&m.name);
                    }
                }
            }
            for c in &old.classes {
                if let Some(entries) = self.classes.get_mut(&c.name) {
                    let old = entries.len();
                    entries.retain(|(src, _)| src.uri != uri);
                    let name = simple(&c.name);
                    if !unchanged
                        && entries.len() != old
                        && let Some(n) = self.filenames.get_mut(name)
                    {
                        *n -= 1;
                        if *n == 0 {
                            self.filenames.remove(name);
                        }
                    }
                    if entries.is_empty() {
                        self.classes.remove(&c.name);
                    }
                }
            }
        }
    }
    pub(crate) fn origin<'a>(&'a self, uri: &'a str) -> &'a str {
        self.dependencies.get(uri).map_or(uri, |d| &d.origin)
    }
    pub(crate) fn stale_source(&self, uri: &str) -> bool {
        crate::sources::is_library(uri)
            && self
                .dependencies
                .get(uri)
                .is_none_or(|dep| dep.scope != self.source_scope(&dep.origin))
    }
    pub(crate) fn source_scope(&self, uri: &str) -> u64 {
        if let Some(dep) = self.dependencies.get(uri) {
            return dep.scope;
        }
        let root = self
            .folder(uri)
            .map(|w| (&w.root.physical, w.local_root(uri), w.local_scope(uri)));
        let target = self.target(uri).map(|t| (&t.root, &t.set.id));
        crate::cache::hash((root, target, self.libs_at(uri).source_key()))
    }
    pub fn folder(&self, uri: &str) -> Option<&crate::workspace::Folder> {
        crate::workspace::folder(&self.folders, self.origin(uri))
    }
    pub fn target(&self, uri: &str) -> Option<&crate::import::Target> {
        self.folder(uri)?.target(self.origin(uri))
    }
    pub(crate) fn libs_at(&self, uri: &str) -> &Libraries {
        self.library_arc(uri)
    }
    fn libraries(&self, f: &File) -> &Libraries {
        self.libs_at(&f.uri)
    }
    fn dependency_source(&self, f: &File, owner: &str, m: Option<&Method>) -> Option<Value> {
        if let Some(locations) = self.duplicates(f, owner) {
            // Do not navigate to a third, binary copy of a conflicted type.
            return m
                .is_none_or(|m| m.flags.contains(Flags::CTOR))
                .then_some(Value::Array(locations));
        }
        let (src, token) = self.dependency_declaration(f, owner, m)?;
        Some(json!({"uri":src.uri,"range":src.text.range(token)}))
    }
    fn dependency_declaration(
        &self,
        f: &File,
        owner: &str,
        m: Option<&Method>,
    ) -> Option<(Arc<File>, usize)> {
        self.dependency_original(f, owner, m).or_else(|| {
            crate::sources::fallback(self.source_scope(&f.uri), self.libraries(f), owner, m)
        })
    }
    fn dependency_original(
        &self,
        f: &File,
        owner: &str,
        m: Option<&Method>,
    ) -> Option<(Arc<File>, usize)> {
        let libs = self.libraries(f);
        if let Some(location) = crate::sources::lookup(self.source_scope(&f.uri), libs, owner, m) {
            return Some(location);
        }
        // Some Scala methods only forward to a declaration in a trait. Look
        // there before resorting to a JVM outline.
        if let Some(m) = m
            && !m.field()
            && !m.flags.contains(Flags::CTOR)
            && libs
                .declared(owner)
                .is_some_and(|c| c.flags.contains(Flags::SCALA))
            && let Some(location) = self.ancestors(f, owner, "").iter().find_map(|ty| {
                let path = types::base(ty);
                let parent = libs.declared(path)?;
                if !parent.flags.contains(Flags::SCALA) {
                    return None;
                }
                let method = parent
                    .members
                    .iter()
                    .find(|p| !p.static_() && !p.field() && p.name == m.name && p.args == m.args)?;
                crate::sources::lookup(self.source_scope(&f.uri), libs, path, Some(method))
            })
        {
            return Some(location);
        }
        None
    }
    fn visible(&self, from: &File, uri: &str) -> bool {
        if from.uri == uri {
            return true;
        }
        // A source archive should resolve against the published API, even
        // if an application file happens to shadow a dependency declaration.
        if crate::sources::is_library(uri) || crate::sources::is_library(&from.uri) {
            return false;
        }
        if let Some(module) = self.module(uri)
            && let Some(src) = self.files.get(uri)
            && !self.can_read(self.libraries(from), &from.uri, module, &src.pkg)
        {
            return false;
        }
        self.in_classpath(from, uri)
    }
    fn in_classpath(&self, from: &File, uri: &str) -> bool {
        if !crate::workspace::share_workspace(&self.folders, &from.uri, uri) {
            return false;
        }
        let (a, b) = (self.target(&from.uri), self.target(uri));
        if let (Some(a), Some(b)) = (a, b) {
            return a.same_project(b) && (a.set.id == b.set.id || a.set.deps.contains(&b.set.id));
        }
        if a.is_some() || b.is_some() {
            return false;
        }
        if let Some(folder) = self.folder(&from.uri).or_else(|| self.folder(uri))
            && !folder.local_visible(&from.uri, uri)
        {
            return false;
        }
        if let Some((module, _)) = uri.split_once("/src/test/") {
            return from
                .uri
                .split_once("/src/test/")
                .is_some_and(|(caller, _)| caller == module);
        }
        true
    }
    fn binary_visible(&self, f: &File, name: &str) -> bool {
        let libs = self.libraries(f);
        libs.module(name).is_none_or(|m| {
            self.can_read(libs, &f.uri, m, name.rsplit_once('.').map_or("", |s| s.0))
        })
    }
    fn contains(&self, f: &File, name: &str) -> bool {
        self.classes
            .get(name)
            .is_some_and(|entries| entries.iter().any(|(src, _)| self.visible(f, &src.uri)))
            || self.libraries(f).contains(name) && self.binary_visible(f, name)
    }
    fn source(&self, f: &File, owner: &str) -> Option<(&str, &File, usize)> {
        let src = self.sources(f, owner)?;
        Some((&src.primary.uri, src.primary, src.token))
    }
    fn sources(&self, f: &File, owner: &str) -> Option<Sources<'_>> {
        let mut visible = self
            .classes
            .get(owner)?
            .iter()
            .filter(|(src, _)| self.visible(f, &src.uri));
        let (primary, token) = visible.next()?;
        let mut sources = Sources {
            primary,
            token: *token,
            parts: Vec::new(),
        };
        // Only Kotlin expect/actual pairs and explicitly shared JVM facades
        // may have multiple source files. Classpath duplicates stay ambiguous.
        let flags = |file: &File| {
            file.classes
                .iter()
                .find(|c| c.name == owner)
                .map(|c| c.flags)
        };
        for (other, token) in visible {
            let uri = &other.uri;
            let a = flags(sources.primary)?;
            let b = flags(other)?;
            if a.contains(Flags::MULTIFILE)
                && b.contains(Flags::MULTIFILE)
                && self.target(&sources.primary.uri).map(|t| &t.set.id)
                    == self.target(uri).map(|t| &t.set.id)
            {
                if uri < &sources.primary.uri {
                    sources.parts.push(sources.primary);
                    sources.primary = other;
                    sources.token = *token;
                } else {
                    sources.parts.push(other)
                }
            } else {
                let (want, other_kind) = if f.kotlin_common() {
                    (Flags::EXPECT, Flags::ACTUAL)
                } else {
                    (Flags::ACTUAL, Flags::EXPECT)
                };
                if a.contains(other_kind) && b.contains(want) {
                    sources.primary = other;
                    sources.token = *token;
                } else if !(a.contains(want) && b.contains(other_kind)) {
                    return None;
                }
            }
        }
        sources.parts.sort_unstable_by_key(|s| &s.uri);
        Some(sources)
    }
    pub fn diagnostics(&self, f: &File) -> Vec<Value> {
        if crate::sources::is_library(&f.uri) {
            return vec![];
        }
        let mut out = self.basic_diagnostics(f);
        if out.len() < 100 {
            out.extend(
                self.inspect(f)
                    .into_iter()
                    .map(|d| d.note)
                    .take(100 - out.len()),
            );
        }
        out
    }
    fn basic_diagnostics(&self, f: &File) -> Vec<Value> {
        if let Some(view) = self.java(f) {
            let folder = self.folder(&f.uri);
            let broken = !self.ready
                || self.libraries(f).home.is_none()
                || folder.is_some_and(|x| x.incomplete(&f.uri));
            let mut out = view.diagnostics(f, broken);
            for c in &f.classes {
                if self.duplicates(f, &c.name).is_some() {
                    out.push(json!({"range":f.text.range(c.token),"severity":1,"source":"java-lsp",
                        "code":"duplicate-class","message":format!("Duplicate class {} in this source set",c.name)}));
                }
            }
            if self.libraries(f).release >= 12 && !self.preview_enabled(&f.uri) {
                view.preview_diagnostics(self, f, &mut out);
            }
            return out;
        }
        let t = &f.text;
        let mut out:Vec<_>=t.errors.iter().map(|(span,msg)|json!({"range":t.span(span.bytes()),"message":msg,"severity":1,"source":"java-lsp","code":"syntax"})).collect();
        out.extend(self.language_error(f));
        self.kotlin_errors(f, &mut out);
        let r = Resolver::outline(self, f);
        for i in 0..t.tokens.len() {
            let prev = t.word(i.wrapping_sub(1));
            if f.interpolation(i)
                && !matches!(t.word(i), "s" | "f" | "raw")
                && self.ready
                && self.contains(f, "scala.StringContext")
                && !self.folder(&f.uri).is_some_and(|x| x.incomplete(&f.uri))
                && r.at(i).is_none()
            {
                out.push(json!({"range":t.range(i),"message":format!("No matching string interpolator named {} in scope", t.word(i)),
                                "severity":1,"source":"java-lsp","code":"unresolved-name"}));
            }
            if t.lang == Lang::Scala
                && prev == "using"
                && id(t.word(i))
                && t.word(i + 1) == ")"
                && t.word(i) != "this"
                && !f
                    .methods
                    .iter()
                    .any(|m| m.params.iter().any(|p| p.token == i))
                && r.at(i).is_none()
            {
                out.push(json!({"range":t.range(i),"message":format!("No contextual argument named {} in scope",t.word(i)),
                                "severity":1,"source":"java-lsp","code":"unresolved-name"}));
            }
            if f.operator(i).is_none()
                && (!id(t.name(i))
                    || !(matches!(prev, "." | "?." | "::")
                        || t.word(i + 1) == "("
                        || matches!(
                            (t.lang, t.word(i + 1)),
                            (Lang::Kotlin, "<" | "{") | (Lang::Scala, "[" | "{")
                        ) && r.open(i).0.is_some()))
                || matches!(prev, "package" | "import" | "fun" | "def")
                || t.lang != Lang::Java
                    && (matches!(
                        t.word(i),
                        "if" | "else"
                            | "while"
                            | "for"
                            | "catch"
                            | "try"
                            | "finally"
                            | "do"
                            | "return"
                            | "throw"
                            | "new"
                            | "class"
                            | "interface"
                    ) || t.lang == Lang::Kotlin
                        && (t.word(i) == "when"
                            || t.word(i) == "suspend"
                                && f.pair(i + 1).is_some_and(|end| t.word(end + 1) == "->")))
                || f.declared_method(i).is_some()
                || t.lang == Lang::Kotlin
                    && matches!(t.word(i), "get" | "set")
                    && !matches!(prev, "." | "?.")
                    && f.pair(i + 1)
                        .is_some_and(|end| matches!(t.word(end + 1), "=" | "{" | ":"))
                    && f.methods.iter().any(|m| m.field() && m.span.contains(&i))
            {
                continue;
            }
            if let Some(e) = r.at(i)
                && let Some(message) = e.issue
            {
                out.push(json!({"range":t.range(i),"message":message,"severity":1,"source":"java-lsp","code":"argument-mismatch"}));
            }
            if out.len() >= 100 {
                break;
            }
        }
        out
    }
    fn workspace_symbols(&self, query: &str) -> Value {
        let mut results = vec![];
        let needle = query.to_lowercase();
        for (uri, f) in &self.files {
            let classes = f
                .classes
                .iter()
                .filter(|c| !c.flags.contains(Flags::FACADE))
                .map(|c| (simple(&c.name), c.kind(), c.token, f.pkg.as_str()));
            let methods = f
                .methods
                .iter()
                .filter(|m| {
                    m.origin == Origin::Declared
                        && !(m.flags.contains(Flags::CTOR)
                            && f.classes.iter().any(|c| c.token == m.token))
                })
                .map(|m| (m.name.as_str(), m.kind(), m.token, m.owner.as_str()));
            for (name, kind, token, container) in classes.chain(methods) {
                if !name.to_lowercase().contains(&needle) {
                    continue;
                }
                results.push(
                    json!({"name":name,"kind":kind,"containerName":scala::unscoped(container),
                    "location":{"uri":uri,"range":f.text.range(token)}}),
                );
                if results.len() == 256 {
                    return Value::Array(results);
                }
            }
        }
        Value::Array(results)
    }

    pub fn query(
        &self,
        method: &str,
        p: &Value,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> Result<Value, &'static str> {
        let search = Search { w: self, cancel };
        if method == "completionItem/resolve" {
            return Ok(self.resolve_completion(p));
        }
        if method.starts_with("typeHierarchy/") || method.starts_with("callHierarchy/") {
            return search.hierarchy(method, &p["item"]);
        }
        if method == "workspace/willRenameFiles" {
            return search.will_rename(&p["files"]);
        }
        if method == "workspace/symbol" {
            return Ok(self.workspace_symbols(p["query"].as_str().unwrap_or_default()));
        }
        let uri = p["textDocument"]["uri"]
            .as_str()
            .ok_or("Missing document URI")?;
        if method == "javaLsp/projectModel" {
            let mut model = self.model(uri, p);
            if p["includeAnalysis"] == true
                && let Some(f) = self.files.get(uri)
            {
                let view = self.java(f);
                let limited = view
                    .as_ref()
                    .map_or(f.text.lang == Lang::Java, |v| v.partial);
                model["analysis"] = json!({"version":f.ver,"limited":limited,
                    "sourceCount":view.as_ref().map(|v|v.db.files().len())});
            }
            return Ok(model);
        }
        let Some(f) = self.files.get(uri) else {
            // Clients may retry a cancelled diagnostic pull after didClose
            // removed the last copy of an unsaved or renamed document.
            return if method == "textDocument/diagnostic" {
                Ok(json!({"kind":"full","items":[]}))
            } else {
                Err("Unknown document")
            };
        };
        let t = &f.text;
        match method {
            "javaLsp/generate" => return search.generate(f, p),
            "javaLsp/inline" => return search.inline(f, p),
            "javaLsp/extract" => return search.extract(f, p),
            "javaLsp/move" => return search.move_source(f, p, false),
            "textDocument/codeAction" => return self.actions(&search, f, p),
            "textDocument/diagnostic" => {
                let items = self.diagnostics(f);
                let result = format!("{:x}", crate::cache::hash(&items));
                if p["previousResultId"] == result {
                    return Ok(json!({"kind":"unchanged","resultId":result}));
                }
                return Ok(json!({"kind":"full","resultId":result,"items":items}));
            }
            "textDocument/documentSymbol" => return Ok(f.symbols(self.hierarchy)),
            "textDocument/formatting" | "textDocument/rangeFormatting" => return f.format(p),
            "textDocument/foldingRange" => return Ok(f.folding()),
            "textDocument/selectionRange" => return f.selections(&p["positions"]),
            "textDocument/semanticTokens/full" | "textDocument/semanticTokens/range" => {
                return self.highlights(f, &p["range"]);
            }
            "textDocument/inlayHint" => return self.hints(f, &p["range"]),
            _ => (),
        }
        let offset = t.offset(&p["position"]).ok_or("Invalid UTF-16 position")?;
        if method == "textDocument/signatureHelp" {
            return Ok(self.signature_help(f, offset).unwrap_or(Value::Null));
        }
        if self.spring.contains_key(uri)
            && let Some(i) = t.at(offset)
            && let Some(answer) = search.bean_query(method, p, f, i, offset)
        {
            return answer;
        }
        if !self.spring.is_empty()
            && matches!(method, "javaLsp/beans" | "textDocument/implementation")
            && let Some(i) = t.at(offset)
            && let Some((src, key)) = Resolver::new(self, f).at(i).and_then(|e| e.decl)
            && (src.uri != f.uri || i != key)
            && let Some(answer) =
                search.bean_query(method, p, src, key, src.text.tokens[key].start())
        {
            return answer;
        }
        if method == "javaLsp/beans" {
            return Ok(Value::Null);
        }
        if method == "textDocument/completion" {
            if p["context"]["triggerCharacter"] == ":" && !t.source[..offset].ends_with("::") {
                return Ok(json!({"isIncomplete":false, "items":[]}));
            }
            return Ok(self.completion(f, offset));
        }
        let (i, doc, linked) = if let Some(i) = t.at(offset) {
            if method == "javaLsp/resolve"
                && let Some(v) = self.java(f)
                && let Some(value) = v.probe(self, f, i)
            {
                return Ok(value);
            }
            (i, None, None)
        } else if let Some(owner) = f.documented_at(offset) {
            if let Some((token, range)) = f
                .parameter_links(owner)
                .into_iter()
                .find(|(_, r)| r.start <= offset && offset <= r.end)
            {
                (token, Some(range), None)
            } else if let Some((range, mut choices)) =
                Resolver::outline(self, f).doc_link(owner, offset)
            {
                if choices.len() != 1 {
                    return Ok(self.link_alternatives(f, method, range, choices));
                }
                (owner, Some(range), choices.pop())
            } else {
                return Ok(Value::Null);
            }
        } else {
            return Ok(Value::Null);
        };
        if doc.is_none()
            && f.text.lang == Lang::Java
            && let Some(answer) = search.module_query(f, i, method, p)?
        {
            return Ok(answer);
        }
        let resolver = if linked.is_some() {
            Resolver::outline(self, f)
        } else {
            Resolver::new(self, f)
        };
        let Some(entity) = linked.or_else(|| resolver.at(i)) else {
            if matches!(method, "textDocument/rename" | "javaLsp/changeSignature") {
                return Err("The symbol could not be resolved");
            }
            return Ok(Value::Null);
        };
        let result = match method {
            "javaLsp/prepareChangeSignature" | "javaLsp/changeSignature" => {
                search.change_signature(&entity, p, method == "javaLsp/prepareChangeSignature")
            }
            "textDocument/implementation" => search.implementations(f, &entity),
            "textDocument/prepareTypeHierarchy" | "textDocument/prepareCallHierarchy" => {
                Ok(search.prepare(f, &entity, method == "textDocument/prepareCallHierarchy"))
            }
            "textDocument/definition" => Ok(entity.location(self, f).unwrap_or_default()),
            "textDocument/hover" => Ok(resolver.hover(i, &entity)),
            "textDocument/typeDefinition" => {
                Ok(self.type_location(f, &entity.site.ty).unwrap_or_default())
            }
            "javaLsp/resolve" => Ok(
                json!({"result":entity.result_type(f.text.lang),"precise":entity.precise,"issue":entity.issue,
               "owner":entity.member.as_ref().map(|m|scala::unscoped(&m.m.owner)),"name":entity.member.as_ref().map(|m|&m.m.name),
               "arguments":entity.member.as_ref().map(|x|if doc.is_some() && x.source.is_none(){ x.m.args.as_slice() } else {x.m.signature().0}),
               "location":if p["includeLocation"]==false || f.text.lang==Lang::Java && p["includeLocation"]!=true{None}else{entity.location(self,f)}}),
            ),
            "textDocument/references" | "textDocument/documentHighlight" => {
                let Some(symbol) = Symbol::of(self, f, i, &entity) else {
                    return Ok(json!([]));
                };
                search.references(
                    f,
                    symbol,
                    method == "textDocument/documentHighlight",
                    p["context"]["includeDeclaration"] == true,
                )
            }
            "textDocument/rename" | "textDocument/prepareRename" => {
                let (file, token): (&File, usize) = if doc.is_some() {
                    let Some(decl) = entity.decl else {
                        return Ok(Value::Null);
                    };
                    decl
                } else {
                    (f, i)
                };
                search.rename(
                    file,
                    token,
                    &entity,
                    if method == "textDocument/rename" {
                        Some(p["newName"].as_str().ok_or("Missing new name")?)
                    } else {
                        None
                    },
                    false,
                )
            }
            _ => Err("Unsupported request"),
        };
        if let Some(range) = doc
            && matches!(method, "textDocument/hover" | "textDocument/prepareRename")
        {
            let mut value = result?;
            if !value.is_null() {
                value["range"] = t.span(range);
            }
            return Ok(value);
        }
        result
    }
}
const KEYWORDS: &str = "abstract assert boolean break byte case catch char class const continue default do double else enum extends final finally float for goto if implements import instanceof int interface long native new package private protected public return short static strictfp super switch synchronized this throw throws transient try void volatile while true false null _ fun object val var when is in as typealias def trait with match implicit lazy sealed override yield forSome extends macro";
