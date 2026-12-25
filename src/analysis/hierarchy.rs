//! Hierarchy edges join declarations, with class substitutions applied before
//! checking overrides. LSP items also retain the caller's classpath context.
use super::*;
use crate::syntax::Class;
use resolve::Entity;

impl File {
    pub(super) fn enclosing(&self, i: usize) -> Option<&Method> {
        self.enclosing_methods(i).find(|m| !m.field())
    }
    fn class_node(&self, c: &Class) -> Value {
        let mut item = self.symbol(c.token, &c.span, simple(&c.name), c.kind(), &self.pkg);
        item["uri"] = json!(self.uri);
        item
    }
    fn call_item(&self, token: usize, m: &Method) -> Value {
        let span = self
            .methods
            .iter()
            .find(|x| x.token == token)
            .map_or_else(|| token..token + 1, |x| x.span.clone());
        let mut item = self.symbol(token, &span, &m.name, m.kind(), &display(m));
        item["uri"] = json!(self.uri);
        item
    }
}

impl World {
    fn hierarchy_item(&self, f: &File, owner: &str, m: Option<&Method>) -> Option<Value> {
        let loaded;
        let (src, token, context) = if let Some((_, src, token)) = self.source(f, owner) {
            (src, m.map_or(token, |v| v.token), src)
        } else {
            let i;
            (loaded, i) = self.dependency_declaration(f, owner, m)?;
            (loaded.as_ref(), i, f)
        };
        let mut item = if let Some(m) = m {
            src.call_item(token, m)
        } else {
            src.class_node(src.classes.iter().find(|c| c.token == token)?)
        };
        let stamp = crate::cache::hash(&src.text.source);
        item["data"] = json!({"context":context.uri,"owner":owner,"method":m.map(|x|&x.name),"arguments":m.map(|x|&x.args),
        "token":token,"stamp":format!("{stamp:x}")});
        Some(item)
    }

    pub(super) fn canonical<'a>(&'a self, f: &File, item: &Member<'a>) -> Option<Member<'a>> {
        let m = &item.m;
        let class;
        let methods = if let Some(src) = item.source {
            &src.methods
        } else {
            class = self.libraries(f).declared(&m.owner)?;
            &class.members
        };
        let m = methods.iter().find(|v| {
            v.owner == m.owner
                && v.token == m.token
                && v.name == m.name
                && v.args == m.args
                && v.field() == m.field()
        })?;
        Some(Member {
            source: item.source,
            m: m.clone(),
        })
    }
    fn same_type(&self, a: &File, b: &File, name: &str) -> bool {
        match (self.source(a, name), self.source(b, name)) {
            (Some((u, _, _)), Some((v, _, _))) => u == v,
            (None, None) => self
                .libraries(a)
                .archive(name)
                .is_some_and(|path| Some(path) == self.libraries(b).archive(name)),
            _ => false,
        }
    }

    pub(super) fn overrides(
        &self,
        child: &File,
        m: &Method,
        context: &File,
        base: &Member,
    ) -> bool {
        !m.flags.intersects(Flags::STATIC | Flags::PRIVATE)
            && !base.m.flags.intersects(Flags::STATIC | Flags::FINAL)
            && self.inherits_signature(child, m, context, base)
    }

    // A proposed overload can also hide a static method or clash with an
    // inherited final method. Neither relationship is a valid override.
    pub(super) fn inherits_signature(
        &self,
        child: &File,
        m: &Method,
        context: &File,
        base: &Member,
    ) -> bool {
        let b = &base.m;
        let excluded = Flags::FIELD | Flags::CTOR | Flags::LOCAL;
        if m.name != b.name
            || m.owner == b.owner
            || m.args.len() != b.args.len()
            || m.flags.intersects(excluded)
            || b.flags.intersects(excluded | Flags::PRIVATE)
            || !self.same_type(child, context, &b.owner)
        {
            return false;
        }
        let origin = base.source.unwrap_or(context);
        if !b.flags.intersects(Flags::ACCESS) && child.pkg != origin.pkg {
            return false;
        }
        let Some(parent) = self.supertype(child, &m.owner, &b.owner) else {
            return false;
        };
        let mut env = types::bind(&self.parameters(child, &b.owner), &parent);
        if child.text.lang == Lang::Java && base.lang() == Lang::Java {
            // Apply Base<String> before erasing Base<T>.accept(T). Method
            // variables which shadow the class parameter keep their own bound.
            let inherited = b.specialize(&env);
            return m
                .args
                .iter()
                .zip(inherited.signature().0)
                .all(|(ty, expected)| {
                    let parent_ty = inherited.erased_arg(expected);
                    let name = parent_ty.trim_end_matches("[]");
                    let want = if child.type_variable(m.token, name).is_some() && !env.is_empty() {
                        self.erased_parameter(child, m, &parent_ty)
                    } else if let Some(src) = base.source {
                        self.erased_parameter(src, &inherited, expected)
                    } else {
                        parent_ty
                    };
                    self.erased_parameter(child, m, ty) == want
                });
        }
        for (src, dst) in b.types.iter().zip(&m.types) {
            env.insert(src.name.clone(), dst.name.clone());
        }
        m.args.iter().zip(b.signature().0).all(|(ty, expected)| {
            let parent_ty = if base.source.is_some() {
                self.ty(origin, expected)
            } else {
                expected.clone()
            };
            let expected = types::erase(&types::replace(&parent_ty, &env));
            types::erase(&self.ty(child, ty)) == expected
        })
    }
}

impl<'a> Search<'a> {
    fn children(
        &self,
        f: &File,
        owner: &str,
        direct: bool,
    ) -> Result<Vec<(&'a File, &'a Class)>, &'static str> {
        let mut out = vec![];
        for src in self.w.files.values() {
            self.checkpoint()?;
            if crate::sources::is_library(&src.uri) || !self.w.same_type(f, src, owner) {
                continue;
            }
            for c in &src.classes {
                if c.name == owner || c.flags.intersects(Flags::FACADE | Flags::LOCAL) {
                    continue;
                }
                let inherits = if direct {
                    self.w
                        .parents(src, &c.name)
                        .iter()
                        .any(|ty| types::base(ty) == owner)
                } else {
                    self.w.supertype(src, &c.name, owner).is_some()
                };
                if inherits {
                    out.push((src.as_ref(), c))
                }
            }
        }
        Ok(out)
    }
    pub fn implementations(&self, f: &File, e: &Entity) -> Result<Value, &'static str> {
        let mut results = vec![];
        if let Some(item) = &e.member {
            if let Some(base) = self.w.canonical(f, item) {
                for src in self.w.files.values() {
                    self.checkpoint()?;
                    for m in src.methods.iter().filter(|m| {
                        !m.flags.contains(Flags::ABSTRACT) && self.w.overrides(src, m, f, &base)
                    }) {
                        results.push(json!({"uri":src.uri,"range":src.text.range(m.token)}))
                    }
                }
            }
        } else {
            for (file, c) in self.children(f, types::base(&e.site.ty), false)? {
                if !c.flags.intersects(Flags::INTERFACE | Flags::ABSTRACT) {
                    results.push(json!({"uri":file.uri,"range":file.text.range(c.token)}))
                }
            }
        }
        Ok(Value::Array(results))
    }
    pub fn prepare(&self, f: &File, e: &Entity, call: bool) -> Value {
        let item = if call {
            e.member
                .as_ref()
                .filter(|m| !m.m.field())
                .and_then(|item| self.w.canonical(f, item))
                .and_then(|item| self.w.hierarchy_item(f, &item.m.owner, Some(&item.m)))
        } else {
            self.w
                .class_name(f, types::base(&e.site.ty))
                .and_then(|name| self.w.hierarchy_item(f, &name, None))
        };
        item.map_or(Value::Null, |x| json!([x]))
    }
    pub fn hierarchy(&self, method: &str, item: &Value) -> Result<Value, &'static str> {
        let data = &item["data"];
        let invalid = "Stale hierarchy item. Request the hierarchy again.";
        let ctx = data["context"].as_str().ok_or(invalid)?;
        let f = self.w.files.get(ctx).ok_or(invalid)?;
        let owner = data["owner"]
            .as_str()
            .filter(|s| s.len() <= 4096)
            .ok_or(invalid)?;
        if !self.w.contains(f, owner) {
            return Err(invalid);
        }
        let source = self.w.source(f, owner).map(|(_, s, _)| s);
        let class;
        let member = if let Some(name) = data["method"].as_str() {
            let methods = if let Some(src) = source {
                &src.methods
            } else {
                class = self.w.libraries(f).declared(owner).ok_or(invalid)?;
                &class.members
            };
            Some(
                methods
                    .iter()
                    .find(|m| {
                        m.name == name
                            && m.owner == owner
                            && (source.is_none() || data["token"] == m.token)
                            && data["arguments"] == json!(m.args)
                    })
                    .ok_or(invalid)?,
            )
        } else {
            None
        };
        let current = self.w.hierarchy_item(f, owner, member).ok_or(invalid)?;
        if current["data"] != *data
            || current["uri"] != item["uri"]
            || current["selectionRange"] != item["selectionRange"]
        {
            return Err(invalid);
        }
        match method {
            "typeHierarchy/supertypes" => Ok(Value::Array(
                self.w
                    .parents(f, owner)
                    .iter()
                    .filter_map(|ty| self.w.hierarchy_item(f, types::base(ty), None))
                    .collect(),
            )),
            "typeHierarchy/subtypes" => Ok(Value::Array(
                self.children(f, owner, true)?
                    .iter()
                    .filter_map(|(src, c)| self.w.hierarchy_item(src, &c.name, None))
                    .collect(),
            )),
            "callHierarchy/incomingCalls" | "callHierarchy/outgoingCalls" => self.calls(
                f,
                source,
                member.ok_or(invalid)?,
                method == "callHierarchy/incomingCalls",
            ),
            _ => Err("Unknown hierarchy request"),
        }
    }

    fn calls(
        &self,
        f: &File,
        source: Option<&File>,
        m: &Method,
        incoming: bool,
    ) -> Result<Value, &'static str> {
        let mut groups = BTreeMap::new();
        let mut add = |file: &File, method: &Method, range: Value| {
            let key = (
                file.uri.clone(),
                method.owner.clone(),
                method.name.clone(),
                method.args.clone(),
            );
            let (item, ranges) = groups.entry(key).or_insert_with(|| {
                (
                    self.w.hierarchy_item(file, &method.owner, Some(method)),
                    Vec::new(),
                )
            });
            if item.is_some() {
                ranges.push(range)
            }
        };
        if incoming {
            let key = if let Some(src) = source {
                Symbol::Source(src.uri.clone(), m.token)
            } else {
                let libs = self.w.libraries(f);
                let archive = libs.archive(&m.owner).ok_or("Missing class archive")?;
                Symbol::Binary {
                    archive: archive.into(),
                    release: libs.release,
                    owner: m.owner.clone(),
                    member: Some((m.name.clone(), m.field(), m.args.clone())),
                }
            };
            for hit in self.hits(&BTreeSet::from([key]), None, false)? {
                let file = hit.file;
                if !hit.declaration
                    && let Some(caller) = file.enclosing(hit.token)
                {
                    add(file, caller, file.text.range(hit.token));
                }
            }
        } else if let Some(src) = source {
            let r = Resolver::new(self.w, src);
            let t = &src.text;
            for i in m.body.clone() {
                if !id(t.word(i))
                    || !matches!(t.word(i + 1), "(" | "<" | "[")
                        && !matches!(t.word(i.wrapping_sub(1)), "::" | "." | "?.")
                {
                    continue;
                }
                self.checkpoint()?;
                if src.enclosing(i).is_some_and(|c| c.token != m.token) {
                    continue;
                }
                if let Some(e) = r.at(i)
                    && let Some(item) = e.member.filter(|m| !m.m.field())
                    && let Some(method) = self.w.canonical(src, &item)
                {
                    add(method.source.unwrap_or(src), &method.m, t.range(i));
                }
            }
        }
        let edge = if incoming { "from" } else { "to" };
        Ok(Value::Array(
            groups
                .into_values()
                .filter_map(|(item, ranges)| Some(json!({(edge):item?,"fromRanges":ranges})))
                .collect(),
        ))
    }
}
