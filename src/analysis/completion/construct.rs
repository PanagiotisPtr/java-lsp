//! Java constructor completion at an assignment, argument or return site.
use super::*;

fn short(name: &str) -> &str {
    name.rsplit(['.', '$']).next().unwrap_or(name)
}

impl Expected<'_> {
    // Seed common choices even before the background header scan completes.
    // They pass through the same resolution and accessibility checks as any
    // other implementation, including on reduced JDK classpaths.
    fn standard(&self) -> Option<&'static str> {
        Some(match types::base(&self.goal.ty) {
            "java.util.List" | "java.util.Collection" | "java.lang.Iterable" => {
                "java.util.ArrayList"
            }
            "java.util.Map" => "java.util.HashMap",
            "java.util.Set" => "java.util.HashSet",
            "java.util.Queue" | "java.util.Deque" => "java.util.ArrayDeque",
            "java.util.SortedMap" | "java.util.NavigableMap" => "java.util.TreeMap",
            "java.util.SortedSet" | "java.util.NavigableSet" => "java.util.TreeSet",
            "java.util.concurrent.ConcurrentMap" => "java.util.concurrent.ConcurrentHashMap",
            "java.lang.CharSequence" => "java.lang.String",
            _ => return None,
        })
    }

    fn implementations(&self) -> Vec<&str> {
        // Unqualified source edges are only hints. Recheck the fully
        // instantiated supertype in the requesting target before ranking.
        let mut edges = std::collections::HashMap::<&str, Vec<&str>>::new();
        for src in self.world.files.values() {
            for c in &src.classes {
                for parent in &c.parents {
                    edges
                        .entry(short(types::base(parent)))
                        .or_default()
                        .push(&c.name);
                }
            }
        }
        let libs = self.world.libraries(self.file);
        let mut names = vec![types::base(&self.goal.ty)];
        names.extend(self.standard());
        let mut seen: HashSet<_> = names.iter().copied().collect();
        let mut i = 0;
        while i < names.len() && names.len() < 256 {
            let parent = names[i];
            i += 1;
            let source = edges.remove(short(parent)).unwrap_or_default();
            names.extend(
                source
                    .into_iter()
                    .chain(libs.subtypes(parent))
                    .filter(|n| seen.insert(*n))
                    .take(256 - names.len()),
            );
        }
        names
    }

    pub(super) fn accepts(&self, name: &str) -> bool {
        let w = self.world;
        let f = self.file;
        let target = types::base(&self.goal.ty);
        if name == target {
            return true;
        }
        let Some(mut parent) = w.supertype(f, name, target) else {
            return false;
        };
        if !self.goal.ty.contains('<') {
            return true;
        }
        let params = w.parameters(f, name);
        if !params.is_empty() {
            let vars = params.iter().map(|p| p.name.as_str()).collect::<Vec<_>>();
            let mut env = types::Substitutions::new();
            Resolver::outline(w, f).infer(&parent, &self.goal.ty, &vars, &mut env, 0);
            let src = w.source(f, name).map(|s| s.1);
            for param in &params {
                let Some(actual) = env.get(&param.name) else {
                    continue;
                };
                for bound in &param.bounds {
                    let ty = src.map_or_else(|| bound.clone(), |s| w.ty_at(s, param.token, bound));
                    if w.conversion(f, actual, &types::replace(&ty, &env))
                        .is_none()
                    {
                        return false;
                    }
                }
            }
            parent = types::replace(&parent, &env);
        }
        w.conversion(f, &parent, &self.goal.ty).is_some()
    }
}

impl World {
    pub(super) fn constructors(
        &self,
        f: &File,
        at: usize,
        prefix: &str,
        insert: bool,
        items: &mut Items,
    ) {
        let goal = items.expected.as_ref();
        let mut seen = HashSet::new();
        let expected = goal
            .into_iter()
            .flat_map(Expected::implementations)
            .filter_map(|name| {
                let score = quality(short(name), prefix)?;
                Some((name, self.class_flags_at(f, at, name)?, score))
            });
        let basic = self.matching_types(f, at, prefix, false, false);
        for (name, flags, rank) in expected.chain(basic) {
            if !seen.insert(name) {
                continue;
            }
            let Some((item, empty)) = self.constructor(f, at, name, flags, insert) else {
                continue;
            };
            let mut key = (true, rank + 4);
            if let Some(e) = goal
                && !flags.intersects(Flags::INTERFACE | Flags::ABSTRACT)
                && e.accepts(name)
            {
                let priority = if name == types::base(&e.goal.ty) {
                    0
                } else if Some(name) == e.standard() {
                    1
                } else {
                    2 + u8::from(!empty) * 2 + u8::from(!f.imported_type(self, name))
                };
                key = (false, priority);
            }
            items.rows.push((key, item));
        }
    }

    pub(super) fn constructor_access(
        &self,
        f: &File,
        at: usize,
        source: Option<&File>,
        m: &Method,
        anonymous: bool,
    ) -> bool {
        if m.flags.contains(Flags::PROTECTED) {
            return anonymous || m.package(source) == f.pkg;
        }
        self.accessible(f, at, source, m)
    }

    pub(super) fn construction(
        &self,
        f: &File,
        at: usize,
        name: &str,
        flags: Flags,
    ) -> Option<(bool, bool)> {
        if flags.intersects(Flags::ANNOTATION | Flags::ENUM | Flags::FACADE) {
            return None;
        }
        let anonymous = flags.intersects(Flags::INTERFACE | Flags::ABSTRACT);
        let source = self.source(f, name).map(|s| s.1);
        let parent = match source {
            Some(src) if src.text.lang == Lang::Java => name
                .rsplit_once('.')
                .filter(|(parent, _)| *parent != src.pkg),
            None => name.rsplit_once('$'),
            _ => None,
        };
        if let Some((owner, _)) = parent
            && !flags.intersects(
                Flags::INTERFACE | Flags::STATIC | Flags::RECORD | Flags::ENUM | Flags::LOCAL,
            )
            && !f
                .enclosing_sites(at)
                .any(|(caller, static_)| !static_ && self.supertype(f, caller, owner).is_some())
        {
            return None;
        }
        let binary;
        let (generic, methods) = if let Some(src) = source {
            let class = src.classes.iter().find(|c| c.name == name)?;
            (!class.declared_types().is_empty(), src.methods.as_slice())
        } else {
            binary = self.libraries(f).declared(name)?;
            if anonymous && binary.flags.contains(Flags::SEALED) {
                return None;
            }
            (!binary.types.is_empty(), binary.members.as_slice())
        };
        if anonymous && flags.contains(Flags::SEALED) {
            return None;
        }
        let mut available = false;
        let mut no_args = false;
        let mut implicit = source.is_some() || flags.contains(Flags::INTERFACE);
        for m in methods
            .iter()
            .filter(|m| m.owner == name && m.flags.contains(Flags::CTOR))
        {
            implicit = false;
            if self.constructor_access(f, at, source, m, anonymous) {
                available = true;
                no_args |= m.signature().0.is_empty();
            }
        }
        if !implicit && !available {
            return None;
        }
        Some((generic, implicit || no_args))
    }

    fn constructor(
        &self,
        f: &File,
        at: usize,
        name: &str,
        flags: Flags,
        insert: bool,
    ) -> Option<(Value, bool)> {
        let (generic, empty) = self.construction(f, at, name, flags)?;
        let mut item = f.completion_type(self, at, name, flags);
        if self.snippets && insert {
            let class = item["insertText"]
                .as_str()
                .or_else(|| item["label"].as_str())?
                .replace('$', "\\$");
            let anonymous = flags.intersects(Flags::INTERFACE | Flags::ABSTRACT);
            let diamond = if generic && (!anonymous || self.libraries(f).release >= 9) {
                "<>"
            } else {
                ""
            };
            let args = if empty { "" } else { "$1" };
            let end = if anonymous { " { $0 }" } else { "$0" };
            item["insertText"] = json!(format!("{class}{diamond}({args}){end}"));
            item["insertTextFormat"] = json!(2);
        }
        Some((item, empty))
    }
}
