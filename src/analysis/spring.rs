//! Static Spring navigation. Model source declarations and injection sites,
//! never load a container or execute application configuration in the server.
use super::*;
use refactor::Patch;
use std::ops::Range;

const COMPONENTS: &[&str] = &[
    "org.springframework.stereotype.Component",
    "org.springframework.stereotype.Service",
    "org.springframework.stereotype.Repository",
    "org.springframework.stereotype.Controller",
    "org.springframework.web.bind.annotation.RestController",
    "org.springframework.context.annotation.Configuration",
    "org.springframework.boot.autoconfigure.SpringBootApplication",
    "jakarta.inject.Named",
    "javax.inject.Named",
];
const QUALIFIERS: &[&str] = &[
    "org.springframework.beans.factory.annotation.Qualifier",
    "jakarta.inject.Named",
    "javax.inject.Named",
];
const INJECT: &[&str] = &[
    "org.springframework.beans.factory.annotation.Autowired",
    "jakarta.inject.Inject",
    "javax.inject.Inject",
];
const RESOURCE: &[&str] = &["jakarta.annotation.Resource", "javax.annotation.Resource"];
const BEAN: &str = "org.springframework.context.annotation.Bean";

struct Bean {
    token: usize,
    names: Vec<(String, Option<usize>)>,
    qualifier: Option<usize>,
    ty: String,
    primary: bool,
    fallback: bool,
    candidate: bool,
    default: bool,
}
struct SiteInfo {
    token: usize,
    header: Range<usize>,
    qualifier: Option<usize>,
    ty: String,
    resource: Option<usize>,
    lookup: Option<usize>,
}
impl SiteInfo {
    fn lookup(f: &File, at: usize) -> Option<Self> {
        let t = &f.text;
        if !matches!(
            t.word(at),
            "getBean" | "getBeanProvider" | "getBeansOfType" | "getBeanNamesForType"
        ) || t.word(at + 1) != "("
        {
            return None;
        }
        let first = at + 2;
        let qualifier = literal(f, first)
            .map(|_| first)
            .filter(|_| t.word(at) == "getBean" && matches!(t.word(first + 1), "," | ")" | ""));
        let start = if qualifier.is_some() && t.word(first + 1) == "," {
            first + 2
        } else {
            first
        };
        let mut last = start;
        while last < start + 64
            && t.word(last + 1) == "."
            && id(t.word(last + 2))
            && t.word(last + 2) != "class"
        {
            last += 2
        }
        let ty = if t.word(last + 1) == "."
            && t.word(last + 2) == "class"
            && id(t.word(start))
            && matches!(t.word(last + 3), "," | ")" | "")
        {
            (start..=last).map(|i| t.word(i)).collect()
        } else {
            qualifier?;
            String::new()
        };
        Some(Self {
            token: qualifier.unwrap_or(last),
            header: at..last + 1,
            qualifier,
            ty,
            resource: None,
            lookup: Some(at),
        })
    }

    fn by_name(&self) -> bool {
        self.lookup.is_some() && self.qualifier.is_some() || self.resource.is_some()
    }
    fn property(&self, f: &File) -> String {
        if self.lookup.is_some() {
            return String::new();
        }
        let i = self.resource.unwrap_or(self.token);
        let name = f.text.name(i);
        if i != self.token
            && let Some(s) = name.strip_prefix("set").filter(|s| !s.is_empty())
        {
            decap(s)
        } else {
            name.into()
        }
    }
}
#[derive(Default)]
pub(crate) struct Info {
    beans: Vec<Bean>,
    sites: Vec<SiteInfo>,
}
fn literal(f: &File, i: usize) -> Option<&str> {
    let s = f.text.word(i).strip_prefix('"')?.strip_suffix('"')?;
    (!s.contains(['\\', '"', '$'])).then_some(s)
}
fn named(f: &File, r: Range<usize>, types: &[&str]) -> Option<usize> {
    types.iter().find_map(|ty| f.annotated(r.clone(), ty))
}
fn qualifier(f: &File, r: Range<usize>) -> Option<usize> {
    let q = named(f, r.clone(), QUALIFIERS)
        .and_then(|i| f.annotation_arg(i, "value"))
        .or_else(|| named(f, r, RESOURCE).and_then(|i| f.annotation_arg(i, "name")))?;
    (q.len() == 1 && literal(f, q.start).is_some()).then_some(q.start)
}
fn decap(name: &str) -> String {
    let mut chars = name.chars();
    let Some(c) = chars.next() else {
        return String::new();
    };
    if chars.as_str().starts_with(char::is_uppercase) && c.is_uppercase() {
        return name.into();
    }
    format!("{}{}", c.to_lowercase(), chars.as_str())
}
impl Bean {
    fn new(
        f: &File,
        span: Range<usize>,
        at: usize,
        token: usize,
        ty: String,
        factory: bool,
    ) -> Self {
        let mut names = vec![];
        if let Some(args) = f
            .annotation_arg(at, "value")
            .or_else(|| f.annotation_arg(at, "name"))
        {
            for i in args {
                if let Some(s) = literal(f, i).filter(|s| !s.is_empty()) {
                    names.push((s.to_owned(), Some(i)))
                }
            }
        }
        let header = span.start..token;
        let has = |name| f.annotated(header.clone(), name).is_some();
        if names.is_empty() {
            let name = f.text.word(token);
            names.push((if factory { name.into() } else { decap(name) }, None));
        }
        Self {
            token,
            names,
            ty,
            qualifier: qualifier(f, header.clone()),
            primary: has("org.springframework.context.annotation.Primary"),
            fallback: has("org.springframework.context.annotation.Fallback"),
            candidate: f.attribute(at, "autowireCandidate") != Some("false"),
            default: f.attribute(at, "defaultCandidate") != Some("false"),
        }
    }
    fn named(&self, s: &str) -> bool {
        self.names.iter().any(|(name, _)| name == s)
    }
    fn matches(&self, f: &File, s: &str) -> bool {
        self.named(s) || self.qualifier.and_then(|i| literal(f, i)) == Some(s)
    }
}
impl Info {
    pub fn read(f: &File) -> Option<Self> {
        let t = &f.text;
        if ![
            "springframework.",
            "jakarta.inject.",
            "javax.inject.",
            "jakarta.annotation.Resource",
            "javax.annotation.Resource",
        ]
        .iter()
        .any(|s| t.source.contains(s))
        {
            return None;
        }
        let mut out = Self::default();
        for c in &f.classes {
            if c.flags.intersects(
                Flags::BUILDER
                    | Flags::LOCAL
                    | Flags::ANNOTATION
                    | Flags::INTERFACE
                    | Flags::ABSTRACT,
            ) {
                continue;
            }
            let component = named(f, c.span.start..c.token, COMPONENTS);
            if let Some(at) = component {
                out.beans.push(Bean::new(
                    f,
                    c.span.clone(),
                    at,
                    c.token,
                    c.name.clone(),
                    false,
                ));
            }
            let members = || {
                f.methods.iter().filter(|m| {
                    m.owner == c.name
                        && (m.origin == Origin::Declared || m.flags.contains(Flags::CTOR))
                })
            };
            let single = component.is_some()
                && members().filter(|m| m.flags.contains(Flags::CTOR)).count() == 1;
            for m in members() {
                let head = m.span.start..m.token;
                let factory = f.annotated(head.clone(), BEAN);
                if let Some(at) = factory
                    && !m.field()
                    && m.result != "void"
                {
                    out.beans.push(Bean::new(
                        f,
                        m.span.clone(),
                        at,
                        m.token,
                        m.result.clone(),
                        true,
                    ))
                }
                let resource = named(f, head.clone(), RESOURCE).map(|_| m.token);
                let injection = named(f, head.clone(), INJECT).or(resource);
                if m.field() {
                    if injection.is_some() && !m.static_() {
                        out.site(f, head, m.token, &m.result, None, resource)
                    }
                } else if (single && m.flags.contains(Flags::CTOR))
                    || factory.is_some()
                    || injection.is_some()
                {
                    let args = (m.token + 1..m.span.end)
                        .find(|&j| t.word(j) == "(")
                        .and_then(|j| f.arguments(j, true));
                    for (n, (p, ty)) in m.params.iter().zip(&m.args).enumerate() {
                        let start = if m.flags.contains(Flags::LOMBOK) {
                            match f
                                .methods
                                .iter()
                                .find(|field| field.token == p.token && field.field())
                            {
                                Some(field) => field.span.start,
                                None => continue,
                            }
                        } else {
                            args.as_ref()
                                .and_then(|a| a.get(n))
                                .map_or(p.token, |r| r.start)
                        };
                        let q = (m.params.len() == 1)
                            .then(|| qualifier(f, head.clone()))
                            .flatten();
                        out.site(f, start..p.token, p.token, ty, q, resource);
                    }
                }
            }
        }
        if t.source.contains("getBean") {
            out.sites
                .extend((0..t.tokens.len()).filter_map(|i| SiteInfo::lookup(f, i)));
        }
        (!out.beans.is_empty() || !out.sites.is_empty()).then_some(out)
    }
    fn site(
        &mut self,
        f: &File,
        header: Range<usize>,
        token: usize,
        ty: &str,
        q: Option<usize>,
        resource: Option<usize>,
    ) {
        let qualifier = qualifier(f, header.clone()).or(q);
        self.sites.push(SiteInfo {
            token,
            header,
            qualifier,
            ty: ty.into(),
            resource,
            lookup: None,
        });
    }
}

#[derive(Clone, Copy)]
struct Target<'a>(&'a File, &'a Bean);
impl Target<'_> {
    fn location(self) -> Value {
        json!({"uri":self.0.uri,"range":self.0.text.range(self.1.token)})
    }
    fn describe(self, w: &World) -> Value {
        json!({"location":self.location(),"type":w.ty(self.0,&self.1.ty),
            "names":self.1.names.iter().map(|(name,_)|name).collect::<Vec<_>>(),
            "primary":self.1.primary,"fallback":self.1.fallback,
            "autowireCandidate":self.1.candidate,"defaultCandidate":self.1.default,
            "qualifier":self.1.qualifier.and_then(|i|literal(self.0,i))})
    }
    fn same(self, other: Self) -> bool {
        self.0.uri == other.0.uri && self.1.token == other.1.token
    }
}
struct Candidates<'a> {
    values: Vec<Target<'a>>,
    ty: String,
    multiple: bool,
}
impl Candidates<'_> {
    fn status(&self) -> &'static str {
        match self.values.len() {
            0 => "unresolved",
            _ if self.multiple => "collection",
            1 => "unique",
            _ => "ambiguous",
        }
    }
    fn targets(&self, w: &World) -> Value {
        json!({"type":self.ty,"status":self.status(),"targets":self.values.iter().map(|t|t.describe(w)).collect::<Vec<_>>()})
    }
    fn locations(&self) -> Value {
        match self.values.as_slice() {
            [one] => one.location(),
            many => Value::Array(many.iter().map(|x| x.location()).collect()),
        }
    }
}

impl<'a> Search<'a> {
    fn beans(
        &self,
        from: &File,
        site: &SiteInfo,
        complete: bool,
    ) -> Result<Candidates<'a>, &'static str> {
        if let Some(at) = site.lookup
            && !Resolver::new(self.w, from).receiver(at).is_some_and(|obj| {
                self.w
                    .supertype(
                        from,
                        &obj.ty,
                        "org.springframework.beans.factory.BeanFactory",
                    )
                    .is_some()
            })
        {
            return Ok(Candidates {
                values: vec![],
                multiple: false,
                ty: String::new(),
            });
        }
        let all = site.lookup.is_some_and(|at| {
            matches!(from.text.word(at), "getBeansOfType" | "getBeanNamesForType")
        });
        let ty = self.w.ty(from, &site.ty);
        let mut requested = ty.as_str();
        // An Optional or provider can itself wrap a collection request.
        while site.lookup.is_none()
            && matches!(
                types::base(requested),
                "java.util.Optional"
                    | "org.springframework.beans.factory.ObjectProvider"
                    | "org.springframework.beans.factory.ObjectFactory"
                    | "jakarta.inject.Provider"
                    | "javax.inject.Provider"
            )
        {
            let Some(inner) = types::arguments(requested).first().copied() else {
                break;
            };
            requested = inner;
        }
        let args = types::arguments(requested);
        let element = match types::base(requested) {
            "java.util.List" | "java.util.Set" | "java.util.Collection" => args.first().copied(),
            "java.util.Map" if args.first() == Some(&"java.lang.String") => args.get(1).copied(),
            _ => requested.strip_suffix("[]"),
        };
        let qualifier = site.qualifier.and_then(|q| literal(from, q));
        let property = site.property(from);
        let mut named = vec![];
        let mut direct = vec![];
        let mut group = vec![];
        let mut exists = false;
        for (uri, info) in &self.w.spring {
            self.checkpoint()?;
            if info.beans.is_empty() || !self.w.visible(from, uri) {
                continue;
            }
            let src = &self.w.files[uri];
            for bean in &info.beans {
                let target = Target(src, bean);
                // Resource and getBean look up registered names, including
                // aliases. Qualifier labels alone are not registered names.
                let by_name =
                    site.by_name() && (complete || bean.named(qualifier.unwrap_or(&property)));
                if by_name || site.lookup.is_some() && !site.by_name() {
                    exists |= by_name;
                    if site.ty.is_empty()
                        || self
                            .w
                            .conversion(src, &self.w.ty(src, &bean.ty), requested)
                            .is_some()
                    {
                        if by_name {
                            named.push(target)
                        } else {
                            direct.push(target)
                        }
                    }
                    continue;
                }
                if site.lookup.is_some()
                    || site.by_name() && (complete || qualifier.is_some())
                    || !bean.candidate
                    || !complete
                        && (!bean.default && qualifier.is_none()
                            || qualifier.is_some_and(|q| !bean.matches(src, q)))
                {
                    continue;
                }
                let actual = self.w.ty(src, &bean.ty);
                if element.is_some_and(|element| self.w.conversion(src, &actual, element).is_some())
                {
                    group.push(target);
                } else if self.w.conversion(src, &actual, requested).is_some() {
                    direct.push(target);
                }
            }
        }
        let (mut values, multiple) =
            if site.by_name() && (exists || complete || qualifier.is_some()) {
                (named, false)
            } else if !group.is_empty() {
                if complete {
                    group.extend(direct)
                }
                (group, true)
            } else {
                (direct, all)
            };
        if !multiple
            && !site.by_name()
            && site.lookup.is_some()
            && values.iter().any(|t| t.1.candidate)
        {
            values.retain(|t| t.1.candidate)
        }
        if !multiple && !complete && values.len() > 1 {
            if values.iter().any(|t| t.1.primary) {
                values.retain(|t| t.1.primary);
            } else if values.iter().filter(|t| !t.1.fallback).count() == 1 {
                values.retain(|t| !t.1.fallback);
            } else if values.iter().any(|t| t.1.named(&property)) {
                values.retain(|t| t.1.named(&property));
            } else if let Some(q) = qualifier
                && values.iter().any(|t| t.1.named(q))
            {
                values.retain(|t| t.1.named(q));
            }
        }
        Ok(Candidates {
            values,
            ty,
            multiple,
        })
    }
    pub(super) fn bean_query(
        &self,
        method: &str,
        p: &Value,
        f: &'a File,
        i: usize,
        offset: usize,
    ) -> Option<Result<Value, &'static str>> {
        let info = self.w.spring.get(&f.uri)?;
        let t = &f.text;
        let word = literal(f, i);
        let custom = method == "javaLsp/beans";
        let implementation = method == "textDocument/implementation";
        if !custom
            && !implementation
            && word.is_none()
            && !matches!(method, "textDocument/definition" | "textDocument/hover")
        {
            return None;
        }
        let declared = info.beans.iter().find(|b| {
            b.names.iter().any(|(_, j)| *j == Some(i))
                || b.qualifier == Some(i)
                || custom && b.token == i
        });
        if let Some(bean) = declared {
            let target = Target(f, bean);
            if custom {
                return Some(Ok(target.describe(self.w)));
            }
            if method == "textDocument/definition" {
                return Some(Ok(target.location()));
            }
            if let Some(name) = word {
                return self.bean_action(method, p, f, i, name, target);
            }
        }
        let site = info.sites.iter().find(|s| {
            s.token == i
                || s.qualifier == Some(i)
                || (custom || implementation) && (s.header.contains(&i) || s.resource == Some(i))
        })?;
        // Preserve ordinary Java definition and hover on class literals.
        if site.lookup.is_some() && word.is_none() && !custom && !implementation {
            return None;
        }
        let complete = method == "textDocument/completion";
        let candidates = match self.beans(f, site, complete) {
            Ok(v) => v,
            Err(e) => return Some(Err(e)),
        };
        if custom {
            return Some(Ok(candidates.targets(self.w)));
        }
        if complete && let Some(s) = word {
            let start = t.tokens[i].start() + 1;
            let span = start..start + s.len();
            let prefix = t.source.get(start..offset)?;
            let mut rows = BTreeMap::new();
            for Target(src, b) in candidates.values {
                for name in b.names.iter().map(|(n, _)| n.as_str()).chain(
                    b.qualifier
                        .filter(|_| !site.by_name())
                        .and_then(|q| literal(src, q)),
                ) {
                    if name.starts_with(prefix) && !name.is_empty() {
                        rows.entry(name).or_insert_with(||json!({"label":name,"kind":12,"detail":format!("Spring bean · {}",b.ty),"textEdit":t.edit(span.clone(),name)}));
                    }
                }
            }
            return Some(Ok(
                json!({"isIncomplete":false,"items":rows.into_values().collect::<Vec<_>>()}),
            ));
        }
        if candidates.values.is_empty() {
            return None;
        }
        if implementation || method == "textDocument/definition" {
            return Some(Ok(candidates.locations()));
        }
        if method == "textDocument/hover" {
            let names = candidates
                .values
                .iter()
                .map(|t| format!("{} ({})", t.1.names[0].0, t.1.ty))
                .collect::<Vec<_>>()
                .join(", ");
            let message = format!(
                "{} · Spring {} — {names}",
                candidates.ty,
                candidates.status()
            );
            return Some(Ok(
                json!({"contents":{"kind":"plaintext","value":message},"range":t.range(i)}),
            ));
        }
        if let [target] = candidates.values.as_slice() {
            return self.bean_action(method, p, f, i, word?, *target);
        }
        None
    }
    fn bean_action(
        &self,
        method: &str,
        p: &Value,
        f: &File,
        i: usize,
        name: &str,
        target: Target,
    ) -> Option<Result<Value, &'static str>> {
        let decl = target
            .1
            .names
            .iter()
            .find(|(n, _)| n == name)
            .and_then(|(_, j)| *j)
            .or_else(|| {
                target
                    .1
                    .qualifier
                    .filter(|&j| literal(target.0, j) == Some(name))
            });
        match method {
            "textDocument/prepareRename" => {
                let r = f.text.tokens[i].bytes();
                Some(Ok(if decl.is_some() {
                    json!({"range":f.text.span(r.start+1..r.end-1),"placeholder":name})
                } else {
                    Value::Null
                }))
            }
            "textDocument/rename" => Some((|| {
                self.ready(f)?;
                let token = decl.ok_or(
                    "Rename the component class or factory method for an implicit bean name",
                )?;
                let new = p["newName"]
                    .as_str()
                    .filter(|s| {
                        !s.is_empty()
                            && s.len() <= 255
                            && s.chars().all(|c| ident(c) || "-.:".contains(c))
                    })
                    .ok_or("Invalid bean name")?;
                let mut patch = Patch::default();
                self.bean_edits(&mut patch, target, Some(token), name, new)?;
                patch.finish(self)
            })()),
            "textDocument/references" => Some(self.bean_refs(
                target,
                name,
                decl,
                p["context"]["includeDeclaration"] == true,
            )),
            _ => None,
        }
    }

    fn consumers(
        &self,
        target: Target,
        name: &str,
    ) -> Result<Vec<(&'a File, usize)>, &'static str> {
        let mut refs = vec![];
        for (uri, info) in &self.w.spring {
            self.checkpoint()?;
            let src = &self.w.files[uri];
            if !self.w.visible(src, &target.0.uri) {
                continue;
            }
            for site in &info.sites {
                let Some(i) = site
                    .qualifier
                    .filter(|&j| literal(src, j) == Some(name))
                    .or_else(|| {
                        site.resource.filter(|_| {
                            site.qualifier.is_none()
                                && site.property(src) == name
                                && target.1.named(name)
                        })
                    })
                else {
                    continue;
                };
                let selected = self.beans(src, site, false)?;
                if selected.values.iter().any(|t| t.same(target)) {
                    if selected.values.len() != 1 {
                        return Err("The bean name does not resolve uniquely");
                    }
                    refs.push((src.as_ref(), i))
                }
            }
        }
        Ok(refs)
    }
    fn bean_refs(
        &self,
        target: Target,
        name: &str,
        decl: Option<usize>,
        include: bool,
    ) -> Result<Value, &'static str> {
        let mut hits = self
            .consumers(target, name)?
            .into_iter()
            .map(|(f, i)| json!({"uri":f.uri,"range":f.text.range(i)}))
            .collect::<Vec<_>>();
        if include {
            hits.push(json!({"uri":target.0.uri,"range":target.0.text.range(decl.unwrap_or(target.1.token))}))
        }
        Ok(Value::Array(hits))
    }
    // A rename can change an implicit by-name choice without breaking any Java
    // references. Compare declaration identities, even if a type also moved.
    pub(super) fn verify_beans(&self, patch: &Patch, after: &World) -> Result<(), &'static str> {
        let names = &patch.bean_names;
        if names.is_empty() {
            return Ok(());
        }
        let changed = "This rename would change the target of a Spring injection";
        let remap = |f: &File, t| {
            patch
                .remap(self.w, after, Symbol::Source(f.uri.clone(), t))
                .ok_or(changed)
        };
        let updated = Search {
            w: after,
            cancel: self.cancel,
        };
        for (uri, info) in &self.w.spring {
            self.checkpoint()?;
            let src = &self.w.files[uri];
            for site in &info.sites {
                let name = site
                    .qualifier
                    .and_then(|i| literal(src, i))
                    .map(str::to_owned)
                    .unwrap_or_else(|| site.property(src));
                if !names.contains(&name) {
                    continue;
                }
                let before = self.beans(src, site, false)?;
                if before.values.is_empty() {
                    continue;
                }
                let Symbol::Source(path, at) = remap(src, site.token)? else {
                    return Err(changed);
                };
                let new = after
                    .spring
                    .get(&path)
                    .and_then(|info| info.sites.iter().find(|s| s.token == at))
                    .ok_or(changed)?;
                let now = updated.beans(&after.files[&path], new, false)?;
                if before.values.len() != now.values.len() || before.multiple != now.multiple {
                    return Err(changed);
                }
                for Target(f, b) in before.values {
                    let Symbol::Source(path, at) = remap(f, b.token)? else {
                        return Err(changed);
                    };
                    if !now
                        .values
                        .iter()
                        .any(|Target(f, b)| f.uri == path && b.token == at)
                    {
                        return Err(changed);
                    }
                }
            }
        }
        Ok(())
    }
    pub(super) fn implicit_bean(
        &self,
        patch: &mut Patch,
        f: &File,
        token: usize,
        new: &str,
    ) -> Result<(), &'static str> {
        let Some(info) = self.w.spring.get(&f.uri) else {
            return Ok(());
        };
        for s in &info.sites {
            if (s.token == token || s.resource == Some(token)) && s.qualifier.is_none() {
                patch.bean_names.insert(s.property(f));
            }
        }
        let Some(bean) = info
            .beans
            .iter()
            .find(|b| b.token == token && b.names[0].1.is_none())
        else {
            return Ok(());
        };
        let name = if f.classes.iter().any(|c| c.token == token) {
            decap(new)
        } else {
            new.into()
        };
        self.bean_edits(patch, Target(f, bean), None, &bean.names[0].0, &name)
    }
    fn bean_edits(
        &self,
        patch: &mut Patch,
        target: Target,
        token: Option<usize>,
        name: &str,
        new: &str,
    ) -> Result<(), &'static str> {
        self.ready(target.0)?;
        if name == new {
            return Ok(());
        }
        for (uri, info) in &self.w.spring {
            let f = &self.w.files[uri];
            if (self.w.visible(f, &target.0.uri) || self.w.visible(target.0, uri))
                && info.beans.iter().any(|b| b.matches(f, new))
            {
                return Err("A bean already uses that name or qualifier");
            }
        }
        patch.bean_names.extend([name.into(), new.into()]);
        for (f, i) in self
            .consumers(target, name)?
            .into_iter()
            .chain(token.map(|i| (target.0, i)))
        {
            if literal(f, i).is_some() {
                let span = f.text.tokens[i].bytes();
                patch.edit(f, span.start + 1..span.end - 1, new)?;
            } else {
                // Preserve an implicit @Resource field/setter name by making
                // the new bean id explicit. Leave the Java identifier alone.
                let at = f
                    .declared_method(i)
                    .and_then(|m| named(f, m.span.start..i, RESOURCE))
                    .ok_or("Cannot identify the @Resource declaration")?;
                if f.text.word(at + 1) == "(" {
                    if f.annotation_arg(at, "name").is_some() {
                        return Err("Cannot rewrite a computed resource name");
                    }
                    let pos = f.text.tokens[at + 1].end();
                    let comma = if f.text.word(at + 2) == ")" { "" } else { ", " };
                    patch.edit(f, pos..pos, format!(r#"name="{new}"{comma}"#))?;
                } else {
                    let pos = f.text.tokens[at].end();
                    patch.edit(f, pos..pos, format!(r#"(name="{new}")"#))?;
                }
            }
        }
        Ok(())
    }
}
