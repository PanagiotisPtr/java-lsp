//! Explain classpath precedence without searching unrelated local caches.
use super::*;

impl World {
    /// Multiple files may legitimately contribute to one Kotlin class.
    /// Apply the same rules as normal source lookup before reporting conflicts.
    pub(super) fn duplicates(&self, f: &File, owner: &str) -> Option<Vec<Value>> {
        let entries = self.classes.get(owner)?;
        if entries.len() < 2 || self.sources(f, owner).is_some() {
            return None;
        }
        let mut candidates: Vec<_> = entries
            .iter()
            .filter(|(src, _)| self.visible(f, &src.uri))
            .collect();
        if candidates.len() < 2 {
            return None;
        }
        candidates.sort_unstable_by_key(|(src, _)| &src.uri);
        Some(
            candidates
                .into_iter()
                .map(|(src, i)| json!({"uri":src.uri,"range":src.text.range(*i)}))
                .collect(),
        )
    }

    pub(super) fn duplicate_class(&self, f: &File) -> bool {
        f.classes
            .iter()
            .any(|c| self.duplicates(f, &c.name).is_some())
    }

    fn owner_at(&self, f: &File, position: &Value) -> Option<String> {
        let i = f.text.at(f.text.offset(position)?)?;
        let e = Resolver::new(self, f).at(i)?;
        let ty = e.member.as_ref().map_or(e.site.ty.as_str(), |m| &m.m.owner);
        let name = types::base(ty);
        self.class_at(f, i, name)
            .or_else(|| self.contains(f, name).then(|| name.to_owned()))
    }

    pub(super) fn model(&self, uri: &str, params: &Value) -> Value {
        let name = params["className"]
            .as_str()
            .map(str::to_owned)
            .or_else(|| self.owner_at(self.files.get(uri)?, params.get("position")?));
        let name = name.as_deref();
        let target = self.target(uri);
        let libs = self.libs_at(uri);
        let (scala, kotlin) = self.languages(uri);
        let source = name
            .and_then(|n| self.source(self.files.get(uri)?, n))
            .filter(|(path, _, _)| !crate::sources::is_library(path));
        let dependency = source.and_then(|(uri, _, _)| self.target(uri));
        let candidates = name.and_then(|n| self.duplicates(self.files.get(uri)?, n));
        let mut archives = name.into_iter().flat_map(|n| libs.archives(n));
        let archive = if source.is_some() || candidates.is_some() {
            None
        } else {
            archives.next()
        };
        let mut seen: BTreeSet<_> = archive.into_iter().collect();
        let shadowed: Vec<_> = archives.filter(|p| seen.insert(*p)).collect();
        let folder = self.folder(uri);
        let caller = self.origin(uri);
        let origin = source.map(|_| "source").or_else(|| {
            archive.map(|p| {
                if libs.home.as_ref().is_some_and(|home| p.starts_with(home)) {
                    "jdk"
                } else if target.is_some_and(|t| t.build().is_some()) {
                    "build"
                } else if folder.is_none_or(|f| !f.root.classpath.is_empty()) {
                    "classpath"
                } else {
                    "unmanaged"
                }
            })
        });
        json!({
           "scalaVersion":scala, "kotlinVersion":kotlin,"kotlinModule":self.kotlin_module(uri),
           "stale":self.stale_source(uri) || folder.is_some_and(|s|s.stale(caller)),
           "localRoot":folder.map(|s|s.local_root(caller)),
           "unresolved":folder.map(|s|s.unresolved(caller)),
           "target":target.map(|t|&t.set.id),"build":target.map(|t| t.provider),
           "scope":target.map(|t|t.set.scope.as_str()).or_else(||folder?.local_scope(caller)),"release":libs.release, "preview": self.preview_enabled(uri),
           "jdk":libs.home,
           "buildRoot":target.map(|t|t.set.build_root.as_ref().unwrap_or(&t.root)),
           "sourceRoots":target.map(|t|&t.roots).or_else(|| folder?.local_roots(caller)),
           "sourceDependencies":target.map(|t|&t.set.deps),
           "module":self.module(uri).map(|m|&m.name),
           "className":name, "ambiguous":candidates.is_some(), "sourceCandidates":candidates.unwrap_or_default(), "shadowed":shadowed,
           "origin":origin, "dependencyTarget":dependency.map(|t| &t.set.id),
           "source":source.map(|(uri,f,i)|json!({"uri":uri,"range":f.text.range(i)})),
           "dependencyModule":source.and_then(|(uri,_,_)|self.module(uri))
               .or_else(||name.filter(|_|archive.is_some()).and_then(|s|libs.module(s))).map(|m|&m.name),
           "archive":archive, "coordinates":archive.and_then(|p|libs.artifacts.get(p).cloned().or_else(||crate::import::download::coordinates(p))),
           "incomplete":folder.is_some_and(|s|s.incomplete(caller)) || libs.home.is_none() || !libs.unavailable.is_empty(),
        })
    }
}
