//! Protocol ownership stays on one thread. Input events publish immutable
//! revisions, and superseded work never publishes a reply or diagnostic.
use crate::{
    METHODS, Result,
    analysis::World,
    file_path,
    syntax::File,
    text::{Lang, Text},
    workspace::{self, Root, Snapshot, Watch},
};
use crossbeam_channel::{Receiver, Sender, bounded, select, unbounded};
use lsp_server::{Connection, Message, Notification, Request, RequestId, Response};
use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

type Flag = Arc<AtomicBool>;
fn navigation(method: &str) -> bool {
    matches!(
        method,
        "textDocument/definition" | "textDocument/typeDefinition"
    )
}
enum Event {
    Downloaded(PathBuf, bool),
    Local(u64, Snapshot, bool),
    Imported(u64, Snapshot, usize),
    Reply(u64, Flag, Response),
    Diagnostics(u64, Vec<Notification>),
}
enum Job {
    Query(Request),
    Check(Vec<String>),
}
struct Work {
    rev: u64,
    world: Arc<World>,
    cancel: Flag,
    job: Job,
}

fn worker(events: Sender<Event>, capacity: usize) -> Sender<Work> {
    let (tx, rx) = bounded::<Work>(capacity);
    thread::spawn(move || {
        for Work {
            rev,
            world,
            cancel,
            job,
        } in rx
        {
            if cancel.load(Ordering::Acquire) {
                continue;
            }
            let event = match job {
                Job::Query(r) => {
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        world.query(&r.method, &r.params, &cancel)
                    }));
                    let response = match result {
                        Ok(Ok(value)) => Response::new_ok(r.id, value),
                        Ok(Err(reason)) => Response::new_err(r.id, -32602, reason.into()),
                        Err(_) => Response::new_err(
                            r.id,
                            -32603,
                            "Analysis failed on this document".into(),
                        ),
                    };
                    Event::Reply(rev, cancel, response)
                }
                Job::Check(uris) => {
                    let notes = uris
                        .into_iter()
                        .take_while(|_| !cancel.load(Ordering::Acquire))
                        .filter_map(|uri| {
                            let f = world.files.get(&uri)?;
                            let results =
                                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                    world.diagnostics(f)
                                }))
                                .ok()?;
                            Some(Notification::new(
                                "textDocument/publishDiagnostics".into(),
                                json!({
                                    "uri":uri,"version":f.ver,"diagnostics":results
                                }),
                            ))
                        })
                        .collect();
                    Event::Diagnostics(rev, notes)
                }
            };
            if events.send(event).is_err() {
                break;
            }
        }
    });
    tx
}

struct SourceOrigin {
    uri: String,
    scope: u64,
    libs: std::sync::Weak<crate::binary::Libraries>,
}
struct Server<'c> {
    conn: &'c Connection,
    world: Arc<World>,
    options: Value,
    roots: Vec<Root>,
    disk: std::collections::BTreeMap<String, Arc<File>>,
    versions: HashMap<String, i32>,
    invalid: HashSet<String>,
    documents: crate::uri::Documents,
    source_origins: lru::LruCache<String, SourceOrigin>,
    source_buffers: bool,
    rev: u64,
    pending: HashMap<RequestId, (Request, Flag)>,
    check: Flag,
    interactive: Sender<Work>,
    search: Sender<Work>,
    diagnostics: Sender<Work>,
    refresh_at: Option<Instant>,
    events: Sender<Event>,
    scan_id: u64,
    active: bool,
    scan_at: Option<Instant>,
    force: bool,
    prompts: HashMap<RequestId, PathBuf>,
    next_prompt: u64,
    downloading: HashMap<PathBuf, Vec<(RequestId, Flag)>>,
    delayed: Vec<(RequestId, Flag)>,
    attempted: HashSet<PathBuf>,
    progress: bool,
    progress_token: Option<(String, bool)>,
    watcher: Option<RecommendedWatcher>,
    paths: BTreeMap<PathBuf, Watch>,
    watched: Sender<()>,
    dynamic: bool,
    pull: bool,
    refresh: bool,
}
fn capabilities(caps: &Value) -> Value {
    let mut result = json!({
        "experimental":{"javaLsp":{"changeSignature":true,"move":true,"extract":true,"inline":true,"generate":true,"beans":true}},
        "positionEncoding":"utf-16","textDocumentSync":{"openClose":true,"change":2,"save":true},
        "codeActionProvider":{"codeActionKinds":["quickfix","refactor.extract","refactor.inline","refactor.rewrite","source.generate","source.organizeImports","source.addMissingImports"]},
        "documentFormattingProvider":true,"documentRangeFormattingProvider":true,
        "foldingRangeProvider":true,"selectionRangeProvider":true,"inlayHintProvider":true,
        "semanticTokensProvider":{"legend":{"tokenTypes":crate::analysis::highlight::TOKENS,"tokenModifiers":crate::analysis::highlight::MODS},"range":true,"full":true},
        "workspaceSymbolProvider":true,"signatureHelpProvider":{"triggerCharacters":["(",","]},
        "implementationProvider":true,"typeHierarchyProvider":true,"callHierarchyProvider":true,
        "definitionProvider":true,"typeDefinitionProvider":true,"referencesProvider":true,"documentHighlightProvider":true,"documentSymbolProvider":true,
        "hoverProvider":true,"completionProvider":{"resolveProvider":true,"triggerCharacters":[".",":"]},"renameProvider":{"prepareProvider":true},
        "executeCommandProvider":{"commands":["javaLsp.trust","javaLsp.reload","javaLsp.offline","javaLsp.showCause","javaLsp.ignoreSizeType"]},
        "workspace":{"workspaceFolders":{"supported":true,"changeNotifications":true}}
    });
    for event in ["willRename", "didRename"] {
        if caps["workspace"]["fileOperations"][event] == true {
            result["workspace"]["fileOperations"][event] = json!({"filters":[{"scheme":"file","pattern":{"glob":"**/*.{java,kt,scala}","matches":"file"}}]});
        }
    }
    if caps["textDocument"]["diagnostic"].is_object() {
        result["diagnosticProvider"] = json!({"identifier":"java-lsp","interFileDependencies":true,"workspaceDiagnostics":false});
    }
    result
}

pub fn serve(conn: &Connection) -> Result<()> {
    let (initialize, init) = conn.initialize_start()?;
    conn.initialize_finish(
        initialize,
        json!({"capabilities":capabilities(&init["capabilities"]),
        "serverInfo":{"name":"java-lsp","version":env!("CARGO_PKG_VERSION")}}),
    )?;
    let options = init["initializationOptions"].clone();
    let mut roots = init["workspaceFolders"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|f| Root::new(file_path(f["uri"].as_str()?)?, &options))
        .collect::<Vec<_>>();
    if roots.is_empty()
        && let Some(root) = init["rootUri"]
            .as_str()
            .and_then(file_path)
            .or_else(|| init["rootPath"].as_str().map(PathBuf::from))
            .and_then(|p| Root::new(p, &options))
    {
        roots.push(root)
    }
    let mut seen = HashSet::new();
    roots.retain(|r| seen.insert(r.physical.clone()));
    Root::separate(&mut roots);
    let caps = &init["capabilities"];
    let edit = &caps["workspace"]["workspaceEdit"];
    let supports = |kind: &str| {
        edit["resourceOperations"]
            .as_array()
            .is_some_and(|xs| xs.iter().any(|x| x == kind))
            && matches!(
                edit["failureHandling"].as_str(),
                Some("transactional" | "undo")
            )
    };
    let disabled: Vec<String> =
        serde_json::from_value(options["disabledInspections"].clone()).unwrap_or_default();
    let world = Arc::new(World {
        preview: options["preview"] == true,
        versions: crate::languages::Versions::options(&options),
        disabled_inspections: Arc::new(disabled.into_iter().collect()),
        ignored_size_types: Arc::new(
            serde_json::from_value(options["ignoredSizeTypes"].clone()).unwrap_or_default(),
        ),
        show_document: caps["window"]["showDocument"]["support"] == true,
        resource_rename: supports("rename"),
        resource_create: supports("create"),
        preview_workspace_edits: caps["experimental"]["javaLsp"]["previewWorkspaceEdits"] == true,
        completion_edits: caps["experimental"]["javaLsp"]["completionEdits"] == true,
        legacy_snippets: caps["experimental"]["javaLsp"]["legacySnippets"] == true,
        markdown: caps["textDocument"]["hover"]["contentFormat"][0] == "markdown",
        completion_markdown: caps["textDocument"]["completion"]["completionItem"]["documentationFormat"]
            [0]
            == "markdown",
        snippets: caps["textDocument"]["completion"]["completionItem"]["snippetSupport"] == true,
        hierarchy: caps["textDocument"]["documentSymbol"]["hierarchicalDocumentSymbolSupport"]
            == true,
        document_changes: caps["workspace"]["workspaceEdit"]["documentChanges"] == true,
        ready: roots.is_empty(),
        ..World::default()
    });
    let (events, rx) = unbounded();
    let (watched, watch) = bounded(1);
    let mut server = Server {
        conn,
        world,
        options,
        roots,
        disk: Default::default(),
        versions: HashMap::new(),
        invalid: HashSet::new(),
        documents: Default::default(),
        source_origins: lru::LruCache::new(512.try_into().unwrap()),
        source_buffers: caps["experimental"]["javaLsp"]["dependencyBuffers"] == true,
        rev: 0,
        pending: HashMap::new(),
        check: Flag::default(),
        interactive: worker(events.clone(), 64),
        search: worker(events.clone(), 64),
        // A refresh can pull one diagnostic report per open buffer. Keep
        // this work off the queue that serves typing, navigation and actions.
        diagnostics: worker(events.clone(), 256),
        refresh_at: None,
        events,
        scan_id: 0,
        active: false,
        scan_at: Some(Instant::now()),
        force: false,
        prompts: HashMap::new(),
        next_prompt: 0,
        downloading: HashMap::new(),
        delayed: vec![],
        attempted: HashSet::new(),
        progress: caps["window"]["workDoneProgress"] == true,
        progress_token: None,
        watcher: None,
        paths: BTreeMap::new(),
        watched,
        pull: caps["textDocument"]["diagnostic"].is_object(),
        refresh: caps["workspace"]["diagnostics"]["refreshSupport"] == true,
        dynamic: caps["workspace"]["didChangeWatchedFiles"]["dynamicRegistration"] == true,
    };
    server.watch()?;
    server.run(rx, watch)
}

impl Server<'_> {
    fn send(&self, m: impl Into<Message>) -> Result<()> {
        let mut message = m.into();
        match &mut message {
            Message::Response(r) => {
                if let Some(v) = &mut r.result {
                    self.documents.output(v)
                }
            }
            Message::Request(r) => self.documents.output(&mut r.params),
            Message::Notification(n) => self.documents.output(&mut n.params),
        }
        Ok(self.conn.sender.send(message)?)
    }
    fn notify(&self, method: &str, params: Value) -> Result<()> {
        self.send(Notification::new(method.into(), params))
    }
    fn log(&self, level: u8, message: impl Into<String>) -> Result<()> {
        self.notify(
            "window/logMessage",
            json!({"type":level,"message":message.into()}),
        )
    }

    fn watch(&mut self) -> Result<()> {
        if self.dynamic {
            let watchers = json!([
              {"globPattern":"**/.settings/org.eclipse.jdt.core.prefs"},
              {"globPattern":"**/.vscode/settings.json"},
              {"globPattern":"**/*.iml"},
              {"globPattern":"**/.idea/{modules,misc}.xml"},
              {"globPattern":"**/.idea/libraries/*.xml"},
              {"globPattern":"**/*.{java,kt,scala,jar,sbt,groovy,gradle,gradle.kts,lockfile,toml}"},
              {"globPattern":"**/{pom.xml,settings.xml,toolchains.xml,gradle.properties,gradle-wrapper.properties,maven-wrapper.properties,build.properties,maven.config,jvm.config,extensions.xml,gradlew,mvnw,verification-metadata.xml,.classpath,.project,.java-version,.sdkmanrc,.tool-versions,sbt.json}"}
            ]);
            self.send(Request::new("java-lsp/register".to_owned().into(),"client/registerCapability".into(),
                json!({"registrations":[{"id":"java-lsp/watch","method":"workspace/didChangeWatchedFiles","registerOptions":{"watchers":watchers}}]})))?;
        } else {
            self.watch_files();
        }
        Ok(())
    }

    fn watch_files(&mut self) {
        if self.options["watchFiles"] == false {
            return;
        }
        let mut paths = BTreeMap::new();
        if !self.dynamic {
            paths.extend(self.roots.iter().map(|r| (r.path.clone(), Watch::Sources)));
        }
        // Client workspace globs do not necessarily include linked projects.
        for folder in self.world.folders.iter() {
            for (p, mode) in &folder.watches {
                paths
                    .entry(p.clone())
                    .and_modify(|v| *v = (*v).max(*mode))
                    .or_insert(*mode);
            }
        }
        if self.paths == paths {
            return;
        }
        if paths.is_empty() {
            self.paths.clear();
            self.watcher = None;
            return;
        }
        let tracked = paths.clone();
        let tx = self.watched.clone();
        let Ok(mut watcher) =
            notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
                if let Ok(e) = res
                    && !e.kind.is_access()
                    && e.paths.iter().any(|p| {
                        workspace::watch(p)
                            || tracked.get(p) == Some(&Watch::Input)
                            || tracked.get(p) == Some(&Watch::Classes) && e.kind.is_remove()
                            || p.parent().is_some_and(|d| tracked.contains_key(d))
                                && p.is_dir()
                                && e.kind.is_create()
                            || matches!(
                                p.extension().and_then(|e| e.to_str()),
                                Some("class" | "tasty" | "kotlin_module")
                            ) && p
                                .ancestors()
                                .any(|d| tracked.get(d) == Some(&Watch::Classes))
                    })
                {
                    let _ = tx.try_send(());
                }
            })
        else {
            return;
        };
        paths.retain(|p, kind| {
            if *kind == Watch::Input {
                return true;
            }
            let mode = if *kind != Watch::Build {
                RecursiveMode::Recursive
            } else {
                RecursiveMode::NonRecursive
            };
            watcher.watch(p, mode).is_ok()
        });
        self.paths = paths;
        self.watcher = Some(watcher);
    }

    fn schedule(&mut self, force: bool) {
        self.force |= force;
        self.scan_at = Some(Instant::now() + Duration::from_millis(if force { 0 } else { 80 }));
    }
    fn scan(&mut self) -> Result<()> {
        if self.active || self.scan_at.is_none_or(|t| t > Instant::now()) {
            return Ok(());
        }
        self.active = true;
        self.scan_at = None;
        self.scan_id += 1;
        let id = self.scan_id;
        if self.progress && self.progress_token.is_none() {
            let token = format!("java-lsp/index/{id}");
            self.send(Request::new(
                token.clone().into(),
                "window/workDoneProgress/create".into(),
                json!({"token":token}),
            ))?;
            self.progress_token = Some((token, false));
        }
        let tx = self.events.clone();
        let roots = self.roots.clone();
        let options = self.options.clone();
        let force = std::mem::take(&mut self.force);
        thread::spawn(move || {
            let (mut snapshot, work) = Snapshot::scan(&roots, &options, force, id == 1);
            if work.is_empty() {
                let _ = tx.send(Event::Local(id, snapshot, false));
            } else if tx.send(Event::Local(id, snapshot.clone(), true)).is_ok() {
                let count = snapshot.refresh(work, options["offline"] == true);
                let _ = tx.send(Event::Imported(id, snapshot, count));
            }
        });
        Ok(())
    }

    fn finish_progress(&mut self) -> Result<()> {
        if !self.active
            && let Some((token, true)) = &self.progress_token
        {
            self.notify(
                "$/progress",
                json!({"token":token,"value":{"kind":"end","message":"Index ready"}}),
            )?;
            self.progress_token = None;
        }
        Ok(())
    }

    fn install(&mut self, view: Snapshot, imported: Option<usize>, busy: bool) -> Result<()> {
        self.active = busy;
        self.finish_progress()?;
        if self.scan_at.is_some() && self.force {
            return Ok(());
        }
        if imported.is_none() {
            if view.folders.len() < self.roots.len() {
                self.log(2, "A workspace path changed or became unavailable. Reopen the folder to index its current location.")?;
            }
            for folder in &view.folders {
                let root = &folder.root;
                if root.trust.is_none()
                    && folder.needs_trust()
                    && !self.prompts.values().any(|p| p == &root.path)
                {
                    self.prompt(&root.path)?;
                }
            }
        }
        let world = Arc::make_mut(&mut self.world);
        for uri in self.disk.keys() {
            if !view.files.contains_key(uri)
                && world.files.get(uri).is_some_and(|f| f.ver.is_none())
            {
                world.remove(uri)
            }
        }
        self.disk = view.files;
        for (uri, file) in &mut self.disk {
            match world.files.get(uri) {
                Some(open) if open.ver.is_some() => (),
                Some(previous)
                    if previous.text.source == file.text.source && !previous.text.timed_out() =>
                {
                    *file = previous.clone()
                }
                _ => world.insert(file.clone()),
            }
        }
        world.catalog = Arc::default();
        world.ancestry = Arc::default();
        world.folders = Arc::new(view.folders);
        world.libs = view.fallback;
        world.ready = !busy;
        self.watch_files();
        self.changed(None)?;
        if let Some(count) = imported {
            if view.failed != 0 {
                self.log(2,"Build import failed. Local analysis is still available. Cached dependencies may be stale. Use javaLsp.reload to retry.")?
            }
            let partial = self
                .world
                .folders
                .iter()
                .flat_map(|f| &f.targets)
                .filter(|t| !t.set.unresolved.is_empty())
                .count();
            if partial != 0 {
                self.log(2, format!("{partial} build targets have unresolved dependencies. See javaLsp/projectModel and retry with javaLsp.reload."))?;
            }
            if let Some(received) = view.model_received {
                let elapsed = received.elapsed().as_micros();
                self.log(
                    3,
                    format!("Imported {count} build targets ({elapsed} µs after last model)"),
                )?
            }
        } else {
            self.log(
                3,
                format!(
                    "Indexed {} JVM classes and {} sources, {} cached build targets",
                    view.count,
                    self.disk.len(),
                    view.cached
                ),
            )?
        }
        Ok(())
    }

    fn reply_error(&self, id: RequestId, code: i32, message: &str) -> Result<()> {
        self.send(Response::new_err(id, code, message.into()))
    }

    fn request(&mut self, mut r: Request) -> Result<()> {
        // Neovim can defer snippet expansion until resolve returns. Items
        // without documentation work, including stale items after didChange,
        // should never wait behind diagnostics for that same edit.
        if r.method == "completionItem/resolve" && self.world.completion_source(&r.params).is_none()
        {
            return self.send(Response::new_ok(r.id, r.params));
        }
        if r.method == "workspace/executeCommand" {
            let args = &r.params["arguments"];
            match r.params["command"].as_str() {
                Some("javaLsp.showCause") if self.world.show_document => {
                    let Some(f) = args[0]
                        .as_str()
                        .and_then(|uri| self.world.files.get(uri))
                        .filter(|f| args[1] == json!(f.ver) && f.text.bytes(&args[2]).is_some())
                    else {
                        return self.reply_error(
                            r.id,
                            -32801,
                            "Cause location is no longer available",
                        );
                    };
                    self.send(Request::new(
                        format!("java-lsp:cause:{}", r.id).into(),
                        "window/showDocument".into(),
                        json!({"uri":f.uri,"takeFocus":true,"selection":args[2]}),
                    ))?;
                    return self.send(Response::new_ok(r.id, Value::Null));
                }
                Some("javaLsp.ignoreSizeType") => {
                    let Some(name) = args[0]
                        .as_str()
                        .filter(|s| !s.is_empty() && s.len() <= 1024)
                    else {
                        return self.reply_error(r.id, -32602, "Missing collection type");
                    };
                    let types =
                        Arc::make_mut(&mut Arc::make_mut(&mut self.world).ignored_size_types);
                    if args[1] == false {
                        types.remove(name);
                    } else {
                        types.insert(name.to_owned());
                    }
                    self.changed(None)?;
                    return self.send(Response::new_ok(r.id, Value::Null));
                }
                Some("javaLsp.trust") => {
                    let path = args[0].as_str().and_then(file_path);
                    let single = self.roots.len() == 1
                        && (args.is_null() || args.as_array().is_some_and(Vec::is_empty));
                    let Some(root) = self
                        .roots
                        .iter_mut()
                        .find(|r| path.as_ref().map_or(single, |p| p == &r.path))
                    else {
                        return self.reply_error(r.id, -32602, "Choose a workspace root URI");
                    };
                    root.trust = Some(true);
                    self.prompts.retain(|_, p| p != &root.path);
                }
                Some("javaLsp.reload") => self.attempted.clear(),
                Some("javaLsp.offline") => {
                    let Some(offline) = args[0].as_bool() else {
                        return self.reply_error(r.id, -32602, "Expected an offline boolean");
                    };
                    if !self.options.is_object() {
                        self.options = json!({})
                    }
                    self.options["offline"] = json!(offline)
                }
                _ => return self.reply_error(r.id, -32602, "Unknown command"),
            }
            self.schedule(true);
            return self.send(Response::new_ok(r.id, Value::Null));
        }
        if !METHODS.contains(&r.method.as_str()) {
            return self.reply_error(r.id, -32601, "Unsupported method");
        }
        let refactor = matches!(
            r.method.as_str(),
            "textDocument/rename"
                | "javaLsp/changeSignature"
                | "javaLsp/move"
                | "javaLsp/extract"
                | "javaLsp/inline"
                | "javaLsp/generate"
                | "workspace/willRenameFiles"
        );
        if !self.documents.request(
            &mut r.params,
            refactor || r.method == "textDocument/codeAction",
            &self.roots,
        ) {
            return self.reply_error(
                r.id,
                -32801,
                "Conflicting file paths. Close duplicate buffers or reopen the workspace.",
            );
        }
        if !self.invalid.is_empty()
            && (refactor
                || r.params["textDocument"]["uri"]
                    .as_str()
                    .is_some_and(|s| self.invalid.contains(s)))
        {
            return self.reply_error(
                r.id,
                -32801,
                "Invalid edit. Reopen the affected buffer or send a full sync.",
            );
        }
        // Early navigation needs the complete classpath, just as a rename
        // needs closed callers. Keep both cancellable during the initial scan.
        if (refactor || navigation(&r.method)) && !self.world.ready && self.active {
            self.pending.insert(r.id.clone(), (r, Flag::default()));
            return Ok(());
        }
        let cancel = Flag::default();
        let tx = if r.method == "textDocument/diagnostic" {
            &self.diagnostics
        } else if refactor
            || matches!(
                r.method.as_str(),
                "workspace/symbol"
                    | "textDocument/references"
                    | "textDocument/implementation"
                    | "typeHierarchy/subtypes"
                    | "typeHierarchy/supertypes"
                    | "callHierarchy/incomingCalls"
                    | "callHierarchy/outgoingCalls"
            )
        {
            &self.search
        } else {
            &self.interactive
        };
        let work = Work {
            rev: self.rev,
            world: self.world.clone(),
            cancel: cancel.clone(),
            job: Job::Query(r.clone()),
        };
        if tx.try_send(work).is_err() {
            return self.reply_error(
                r.id,
                -32802,
                "Busy processing newer requests. Retry after the next edit.",
            );
        }
        self.pending.insert(r.id.clone(), (r, cancel));
        Ok(())
    }

    fn changed(&mut self, edited: Option<&str>) -> Result<()> {
        let index = edited.is_none();
        self.rev += 1;
        self.check.store(true, Ordering::Release);
        self.check = Flag::default();
        let mut open = self
            .versions
            .keys()
            .filter(|uri| !self.invalid.contains(*uri));
        if index && self.world.ready {
            for uri in open.clone() {
                if self
                    .world
                    .files
                    .get(uri)
                    .is_some_and(|f| f.text.lang == Lang::Java)
                {
                    self.world.library_arc(uri).warm_headers();
                }
            }
        }
        if self.pull {
            // The editor already pulls the buffer it edits. Fold a burst of
            // changes into one refresh for the other open buffers. Closing
            // an overlay can change the only document still open.
            if self.refresh && open.any(|uri| edited != Some(uri.as_str())) {
                self.refresh_at = Some(Instant::now() + Duration::from_millis(60));
            }
        } else if !self.versions.is_empty() {
            let work = Work {
                rev: self.rev,
                world: self.world.clone(),
                cancel: self.check.clone(),
                job: Job::Check(open.cloned().collect()),
            };
            if let Err(err) = self.diagnostics.try_send(work) {
                let _ = self.search.try_send(err.into_inner());
            }
        }
        // An edit only invalidates positions in that document. Keep queries
        // on other buffers (including navigation waiting on a download or
        // trust decision). Coalesce any number of changes at reply time.
        let affected = self
            .pending
            .extract_if(|_, (r, _)| {
                index
                    || r.params["textDocument"]["uri"]
                        .as_str()
                        .is_none_or(|uri| Some(uri) == edited)
            })
            .collect::<Vec<_>>();
        for (id, (request, cancel)) in affected {
            cancel.store(true, Ordering::Release);
            if index {
                self.request(request)?
            } else {
                self.reply_error(id, -32801, "Document changed")?
            }
        }
        Ok(())
    }
    fn document(&mut self, method: &str, p: &Value, uri: &str) -> Result<()> {
        if method == "textDocument/didSave" {
            if file_path(uri)
                .is_some_and(|p| crate::import::input(&p) || workspace::editor_file(&p))
            {
                self.schedule(false)
            }
            return Ok(());
        }
        if method == "textDocument/didClose" {
            self.versions.remove(uri);
            self.invalid.remove(uri);
            let world = Arc::make_mut(&mut self.world);
            world.dependencies.remove(uri);
            if let Some(disk) = self.disk.get_mut(uri)
                && let Some(path) = file_path(uri)
                && let Some(lang) = Lang::from_uri(uri)
                && let Ok(code) = std::fs::read_to_string(path)
            {
                if disk.text.source != code || disk.text.timed_out() {
                    *disk = Arc::new(File::parse(uri, Text::new(code, lang), None));
                }
                world.insert(disk.clone());
            } else {
                world.remove(uri);
            }
            if !self.pull {
                self.notify(
                    "textDocument/publishDiagnostics",
                    json!({"uri":uri,"diagnostics":[]}),
                )?;
            }
            return self.changed(Some(uri));
        }
        let doc = &p["textDocument"];
        let Some(ver) = doc["version"].as_i64().and_then(|v| i32::try_from(v).ok()) else {
            return Ok(());
        };
        if self.versions.get(uri).is_some_and(|last| *last >= ver) {
            return Ok(());
        }
        let text = match method {
            "textDocument/didOpen" => {
                let lang = match doc["languageId"].as_str() {
                    Some("java") => Lang::Java,
                    Some("kotlin") => Lang::Kotlin,
                    Some("scala") => Lang::Scala,
                    _ => {
                        let Some(lang) = Lang::from_uri(uri) else {
                            return Ok(());
                        };
                        lang
                    }
                };
                let Some(source) = doc["text"].as_str() else {
                    return Ok(());
                };
                if let Some(origin) = self.source_origins.get(uri) {
                    let libs = origin.libs.upgrade().or_else(|| {
                        (self.world.source_scope(&origin.uri) == origin.scope)
                            .then(|| self.world.library_arc(&origin.uri).clone())
                    });
                    if let Some(libs) = libs {
                        let dep = crate::analysis::Dependency {
                            origin: origin.uri.clone(),
                            scope: origin.scope,
                            libs,
                        };
                        Arc::make_mut(&mut self.world)
                            .dependencies
                            .insert(uri.to_owned(), dep);
                    }
                }
                // Large generated libraries can be opened from their indexed
                // outline. Prepare the incremental parser on a worker while
                // the editor is already free to navigate and query it.
                if lang != Lang::Java
                    && source.len() >= 64 * 1024
                    && let Some(disk) = self.disk.get(uri)
                    && disk.text.lang == lang
                    && disk.text.source == source
                    && !disk.text.timed_out()
                {
                    let mut file = disk.as_ref().clone();
                    file.ver = Some(ver);
                    let file = Arc::new(file);
                    let weak = Arc::downgrade(&file);
                    Arc::make_mut(&mut self.world).insert(file);
                    self.invalid.remove(uri);
                    self.versions.insert(uri.into(), ver);
                    rayon::spawn(move || {
                        if let Some(f) = weak.upgrade() {
                            f.text.warm_tree()
                        }
                    });
                    return self.changed(Some(uri));
                }
                Text::new(source.into(), lang)
            }
            "textDocument/didChange" => {
                let Some(f) = self.world.files.get(uri).filter(|f| f.ver.is_some()) else {
                    return Ok(());
                };
                let Some(edits) = p["contentChanges"].as_array() else {
                    return Ok(());
                };
                if edits.is_empty() || self.invalid.contains(uri) && edits[0].get("range").is_some()
                {
                    return Ok(());
                }
                let Some(t) = f.text.changes(edits) else {
                    self.invalid.insert(uri.into());
                    self.versions.insert(uri.into(), ver);
                    return self.changed(Some(uri));
                };
                t
            }
            _ => return Ok(()),
        };
        self.invalid.remove(uri);
        self.versions.insert(uri.into(), ver);
        if method == "textDocument/didOpen" && text.lang == Lang::Java && self.world.ready {
            self.world.library_arc(uri).warm_headers();
        }
        let file = Arc::new(File::parse(uri, text, Some(ver)));
        Arc::make_mut(&mut self.world).insert(file);
        self.changed(Some(uri))
    }

    fn notification(&mut self, n: Notification) -> Result<()> {
        let p = &n.params;
        match n.method.as_str() {
            "$/cancelRequest" => {
                if let Ok(id) = serde_json::from_value::<RequestId>(p["id"].clone())
                    && let Some((_, cancel)) = self.pending.remove(&id)
                {
                    cancel.store(true, Ordering::Release);
                    self.reply_error(id, -32800, "Cancelled")?;
                }
            }
            "workspace/didRenameFiles" | "workspace/didChangeWatchedFiles" => self.schedule(false),
            "workspace/didChangeWorkspaceFolders" => {
                for item in p["event"]["removed"].as_array().into_iter().flatten() {
                    if let Some(path) = item["uri"].as_str().and_then(file_path) {
                        self.roots.retain(|r| r.path != path);
                        self.prompts.retain(|_, p| p != &path);
                    }
                }
                for item in p["event"]["added"].as_array().into_iter().flatten() {
                    if let Some(root) = item["uri"]
                        .as_str()
                        .and_then(file_path)
                        .and_then(|p| Root::new(p, &self.options))
                        && !self.roots.iter().any(|r| r.physical == root.physical)
                    {
                        self.roots.push(root)
                    }
                }
                Root::separate(&mut self.roots);
                if !self.dynamic {
                    self.watch()?
                }
                self.schedule(true)
            }
            _ => {
                if let Some(uri) = p["textDocument"]["uri"].as_str() {
                    if n.method == "textDocument/didOpen"
                        && !self
                            .documents
                            .open(&self.roots, uri, |key| self.versions.contains_key(key))
                    {
                        return self.log(2, "File open through another path. Close the duplicate before refactoring.");
                    }
                    if !self.documents.conflicting(uri) {
                        let key = self.documents.key(uri).map(str::to_owned);
                        self.document(&n.method, p, key.as_deref().unwrap_or(uri))?;
                    }
                    if n.method == "textDocument/didClose" {
                        self.documents.close(uri);
                    }
                }
            }
        }
        Ok(())
    }

    fn prompt(&mut self, path: &std::path::Path) -> Result<()> {
        self.next_prompt += 1;
        let id = RequestId::from(format!("java-lsp/trust/{}", self.next_prompt));
        self.prompts.insert(id.clone(), path.to_owned());
        let message = format!(
            "Trust {}? Importing dependencies can read external libraries and run project code. Source downloads may send library coordinates or a JAR fingerprint to Maven Central.",
            path.display()
        );
        self.send(Request::new(
            id,
            "window/showMessageRequest".into(),
            json!({
                "type":2,"message":message,
                "actions":[{"title":"Local analysis only"},{"title":"Trust and import"}]
            }),
        ))
    }

    fn client_reply(&mut self, r: Response) -> Result<()> {
        if let Some(path) = self.prompts.remove(&r.id)
            && let Some(root) = self.roots.iter_mut().find(|p| p.path == path)
        {
            let trusted = r.result.is_some_and(|a| a["title"] == "Trust and import");
            root.trust = Some(trusted);
            if trusted
                && self
                    .world
                    .folders
                    .iter()
                    .any(|f| f.root.path == path && f.needs_trust())
            {
                self.schedule(true)
            }
            self.resume(vec![])?;
        } else if let Some((token, started)) = &mut self.progress_token
            && r.id == RequestId::from(token.clone())
        {
            if r.error.is_some() {
                self.progress_token = None;
            } else {
                *started = true;
                let token = token.clone();
                self.notify("$/progress",json!({"token":token,"value":{"kind":"begin","title":"Indexing JVM workspace","cancellable":false}}))?;
                self.finish_progress()?;
            }
        }
        Ok(())
    }

    fn wait_for_navigation(&mut self, r: &Response) -> Option<()> {
        let (request, flag) = self.pending.get(&r.id)?;
        if !navigation(&request.method) {
            return None;
        }
        let result = r.result.as_ref()?;
        let missing = crate::sources::missing(result);
        let source = request.params["textDocument"]["uri"].as_str()?;
        // Keep old buffers on their original versions. Never run a resolver
        // or transfer trust through a superseded project or target.
        if self.world.stale_source(source) {
            return None;
        }
        let uri = self.world.origin(source);
        // A fresh build has no dependency classpath until trust is decided.
        // Keep unresolved navigation cancellable, even offline. Local hits
        // such as a definition in the open buffer can return immediately.
        if (result.is_null() || result.as_array().is_some_and(Vec::is_empty) || missing.is_some())
            && let Some(folder) = self.world.folder(uri)
            && folder.needs_trust()
            && folder.root.trust != Some(true)
            && let Some(root) = self.roots.iter().find(|r| r.path == folder.root.path)
        {
            if root.trust.is_none() && self.prompts.values().any(|p| p == &root.path) {
                self.delayed.push((r.id.clone(), flag.clone()));
                return Some(());
            }
            if root.trust == Some(true) && (self.active || self.scan_at.is_some()) {
                // A just-approved import will reissue this request on install.
                return Some(());
            }
        }
        if self.options["offline"] == true || self.options["downloadSources"] == false {
            return None;
        }
        let archive = missing?;
        if !self.world.libs_at(uri).class_path().any(|p| p == archive) {
            return None;
        }
        let waiting = (r.id.clone(), flag.clone());
        let target = if let Some(folder) = self.world.folder(uri) {
            let root = self.roots.iter().find(|r| r.path == folder.root.path)?;
            if root.trust.is_none() {
                // A plain lib/ directory has no build import to prompt for.
                // Ask once, on demand, and hold the original navigation request.
                if !self.prompts.values().any(|p| p == &root.path) {
                    self.prompt(&root.path.clone()).ok()?;
                }
                self.delayed.push(waiting);
                return Some(());
            }
            if root.trust != Some(true) || !root.current() || folder.stale(uri) {
                return None;
            }
            folder.target(uri).cloned()
        } else if self.roots.is_empty() && self.options["trusted"] == true {
            None
        } else {
            return None;
        };
        if let Some(items) = self.downloading.get_mut(&archive) {
            items.push(waiting);
            return Some(());
        }
        if self.attempted.contains(&archive) {
            return None;
        }
        if self.downloading.len() >= 2 {
            self.delayed.push(waiting);
            return Some(());
        }
        self.attempted.insert(archive.clone());
        let events = self.events.clone();
        self.downloading.insert(archive.clone(), vec![waiting]);
        thread::spawn(move || {
            let loaded = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                crate::import::download::fetch(target.as_ref(), &archive).is_ok()
            }))
            .unwrap_or_default();
            let _ = events.send(Event::Downloaded(archive, loaded));
        });
        Some(())
    }
    fn resume(&mut self, mut ready: Vec<(RequestId, Flag)>) -> Result<()> {
        ready.append(&mut self.delayed);
        for (id, flag) in ready {
            if self
                .pending
                .get(&id)
                .is_some_and(|(_, token)| Arc::ptr_eq(&flag, token))
                && let Some((request, _)) = self.pending.remove(&id)
            {
                self.request(request)?
            }
        }
        Ok(())
    }
    fn bind_sources(&mut self, request: &Request, response: &Response) -> Result<()> {
        let Some(result) = &response.result else {
            return Ok(());
        };
        let Some(from) = request.params["textDocument"]["uri"]
            .as_str()
            .or_else(|| request.params["item"]["data"]["context"].as_str())
        else {
            return Ok(());
        };
        if crate::sources::is_library(from) && !self.world.dependencies.contains_key(from) {
            return Ok(());
        }
        let locations = result
            .as_array()
            .map_or_else(|| std::slice::from_ref(result), Vec::as_slice);
        for loc in locations {
            let Some(uri) = loc
                .get("uri")
                .and_then(Value::as_str)
                .filter(|s| crate::sources::is_library(s))
            else {
                continue;
            };
            self.source_origins.put(
                uri.into(),
                SourceOrigin {
                    uri: self.world.origin(from).into(),
                    scope: self.world.source_scope(from),
                    libs: Arc::downgrade(self.world.library_arc(from)),
                },
            );
            if self.source_buffers {
                self.notify("javaLsp/dependency", json!({"uri":uri}))?;
            }
        }
        Ok(())
    }
    fn event(&mut self, event: Event) -> Result<()> {
        match event {
            Event::Local(id, view, busy) if id == self.scan_id => self.install(view, None, busy)?,
            Event::Imported(id, view, count) if id == self.scan_id => {
                self.install(view, Some(count), false)?
            }
            Event::Downloaded(path, available) => {
                if !available {
                    self.log(
                        3,
                        "No sources were available. Opening the read-only JVM declarations.",
                    )?
                }
                let ready = self.downloading.remove(&path).unwrap_or_default();
                self.resume(ready)?;
            }
            Event::Reply(rev, token, response)
                if self
                    .pending
                    .get(&response.id)
                    .is_some_and(|(_, flag)| Arc::ptr_eq(flag, &token)) =>
            {
                if self.rev != rev {
                    // Another buffer may have changed a referenced declaration.
                    // Never publish the old diagnostics, edits or locations.
                    if let Some((request, _)) = self.pending.remove(&response.id) {
                        self.request(request)?;
                    }
                    return Ok(());
                }
                if self.wait_for_navigation(&response).is_some() {
                    return Ok(());
                }
                if let Some((request, _)) = self.pending.remove(&response.id)
                    && (navigation(&request.method) || request.method.contains("Hierarchy"))
                {
                    self.bind_sources(&request, &response)?;
                }
                self.send(response)?
            }
            Event::Diagnostics(rev, notes) if self.rev == rev => {
                for note in notes {
                    self.send(note)?
                }
            }
            _ => (),
        }
        Ok(())
    }
    // A client may still have queued diagnostics or replies when it shuts down.
    // Reject late requests and drain notifications without logging their payloads.
    fn shutdown(&mut self, id: RequestId) -> Result<()> {
        self.check.store(true, Ordering::Release);
        for (request, (_, flag)) in std::mem::take(&mut self.pending) {
            flag.store(true, Ordering::Release);
            self.reply_error(request, -32800, "Server shutting down")?;
        }
        self.send(Response::new_ok(id, ()))?;
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            match self.conn.receiver.recv_deadline(deadline)? {
                Message::Notification(n) if n.method == "exit" => return Ok(()),
                Message::Request(r) => self.reply_error(r.id, -32600, "Server shutting down")?,
                _ => (),
            }
        }
    }

    fn run(&mut self, rx: Receiver<Event>, watch: Receiver<()>) -> Result<()> {
        loop {
            self.scan()?;
            if self.refresh_at.is_some_and(|t| t <= Instant::now()) {
                self.refresh_at = None;
                if !self.versions.is_empty() {
                    self.send(Request::new(
                        format!("java-lsp:refresh:{}", self.rev).into(),
                        "workspace/diagnostic/refresh".into(),
                        Value::Null,
                    ))?;
                }
            }
            let wake = self
                .scan_at
                .filter(|_| !self.active)
                .into_iter()
                .chain(self.refresh_at)
                .min()
                .map_or_else(crossbeam_channel::never, |t| {
                    crossbeam_channel::after(t.saturating_duration_since(Instant::now()))
                });
            select! {
                recv(rx)->event=>self.event(event?)?,
                recv(watch)->_=>self.schedule(false),
                recv(wake)->_=>(),
                recv(self.conn.receiver)->msg=>match msg?{
                    Message::Request(r) if r.method=="shutdown"=>return self.shutdown(r.id),
                    Message::Request(mut r)=>{
                        crate::uri::normalize(&mut r.params);
                        self.request(r)?
                    },
                    Message::Notification(n) if n.method=="exit"=>return Err("Client exited without shutdown".into()),
                    Message::Notification(mut n)=>{
                        crate::uri::normalize(&mut n.params);
                        self.notification(n)?
                    },
                    Message::Response(r)=>self.client_reply(r)?,
                }
            }
        }
    }
}
