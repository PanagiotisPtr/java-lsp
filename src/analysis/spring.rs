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
}
struct SiteInfo {
    token: usize,
    header: Range<usize>,
    qualifier: Option<usize>,
    ty: String,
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
        }
    }
    fn matches(&self, f: &File, s: &str) -> bool {
        self.names.iter().any(|(name, _)| name == s)
            || self.qualifier.and_then(|i| literal(f, i)) == Some(s)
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
                let injection =
                    named(f, head.clone(), INJECT).or_else(|| named(f, head.clone(), RESOURCE));
                if m.field() {
                    if injection.is_some() && !m.static_() {
                        out.site(f, head, m.token, &m.result, None)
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
                        out.site(f, start..p.token, p.token, ty, q);
                    }
                }
            }
        }
        if t.source.contains("getBean") {
            for i in 2..t.tokens.len() {
                if t.word(i - 2) == "getBean" && t.word(i - 1) == "(" && literal(f, i).is_some() {
                    out.sites.push(SiteInfo {
                        token: i,
                        header: i..i,
                        qualifier: Some(i),
                        ty: String::new(),
                    });
                }
            }
        }
        (!out.beans.is_empty() || !out.sites.is_empty()).then_some(out)
    }
    fn site(&mut self, f: &File, header: Range<usize>, token: usize, ty: &str, q: Option<usize>) {
        let qualifier = qualifier(f, header.clone()).or(q);
        self.sites.push(SiteInfo {
            token,
            header,
            qualifier,
            ty: ty.into(),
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
        if site.ty.is_empty()
            && !Resolver::new(self.w, from)
                .receiver(site.token.saturating_sub(2))
                .is_some_and(|obj| {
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
        let ty = self.w.ty(from, &site.ty);
        let mut multiple = false;
        let element = match types::base(&ty) {
            "java.util.List" | "java.util.Set" | "java.util.Collection" | "java.util.Map" => {
                multiple = true;
                types::arguments(&ty).last().copied().unwrap_or(&ty)
            }
            "java.util.Optional"
            | "org.springframework.beans.factory.ObjectProvider"
            | "jakarta.inject.Provider"
            | "javax.inject.Provider" => types::arguments(&ty).first().copied().unwrap_or(&ty),
            _ => {
                if let Some(inner) = ty.strip_suffix("[]") {
                    multiple = true;
                    inner
                } else {
                    &ty
                }
            }
        };
        let parent = types::base(element);
        let qualifier = site.qualifier.and_then(|q| literal(from, q));
        let property = from.text.word(site.token);
        let mut values = vec![];
        for (uri, info) in &self.w.spring {
            self.checkpoint()?;
            if info.beans.is_empty() || !self.w.visible(from, uri) {
                continue;
            }
            let src = &self.w.files[uri];
            for bean in &info.beans {
                if (!bean.candidate && !site.ty.is_empty())
                    || !complete && qualifier.is_some_and(|q| !bean.matches(src, q))
                {
                    continue;
                }
                if !site.ty.is_empty() {
                    let actual = self.w.ty(src, &bean.ty);
                    let Some(as_parent) = self.w.supertype(src, &actual, parent) else {
                        continue;
                    };
                    if !types::arguments(element).is_empty()
                        && types::arguments(element)
                            .iter()
                            .zip(types::arguments(&as_parent))
                            .any(|(x, y)| *x != "?" && *x != y)
                    {
                        continue;
                    }
                }
                values.push(Target(src, bean));
            }
        }
        if !multiple && !complete && values.len() > 1 {
            if values.iter().any(|t| t.1.primary) {
                values.retain(|t| t.1.primary);
            } else {
                if values.iter().filter(|t| !t.1.fallback).count() == 1 {
                    values.retain(|t| !t.1.fallback)
                }
                if values.len() > 1
                    && values
                        .iter()
                        .any(|t| t.1.names.iter().any(|(n, _)| n == property))
                {
                    values.retain(|t| t.1.names.iter().any(|(n, _)| n == property))
                }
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
                || (custom || implementation) && s.header.contains(&i)
        })?;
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
                for name in b
                    .names
                    .iter()
                    .map(|(n, _)| n.as_str())
                    .chain(b.qualifier.and_then(|q| literal(src, q)))
                {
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
                let Some(i) = site.qualifier.filter(|&j| literal(src, j) == Some(name)) else {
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
    pub(super) fn implicit_bean(
        &self,
        patch: &mut Patch,
        f: &File,
        token: usize,
        new: &str,
    ) -> Result<(), &'static str> {
        let Some(bean) = self.w.spring.get(&f.uri).and_then(|s| {
            s.beans
                .iter()
                .find(|b| b.token == token && b.names[0].1.is_none())
        }) else {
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
        for (f, i) in self
            .consumers(target, name)?
            .into_iter()
            .chain(token.map(|i| (target.0, i)))
        {
            let span = f.text.tokens[i].bytes();
            patch.edit(f, span.start + 1..span.end - 1, new)?;
        }
        Ok(())
    }
}
