//! Existing unmanaged Java projects can declare their classpath in VS Code.
//! Read data only. Do not expand arbitrary editor variables or run tasks.
use super::{Access, LocalClasspath};
use globset::{GlobBuilder, GlobSetBuilder};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

fn relative(s: &str) -> &str {
    s.strip_prefix("${workspaceFolder}/").unwrap_or(s)
}

fn strings(value: &Value) -> impl Iterator<Item = &str> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
}

pub(super) fn load(root: &Path, base: &Path, cp: &mut LocalClasspath, access: Access<'_>) {
    if access.explicit || cp.declared {
        return;
    }
    let Some(mut text) = access.read(root, &base.join(".vscode/settings.json")) else {
        return;
    };
    let Ok(real) = base.canonicalize() else {
        return;
    };
    if real
        .ancestors()
        .take_while(|p| p.starts_with(root))
        .any(|p| crate::import::detect(p).is_some())
        || json_strip_comments::strip(&mut text).is_err()
    {
        return;
    }
    let Ok(data) = serde_json::from_str::<Value>(text.trim_start_matches('\u{feff}')) else {
        return;
    };
    // Keep source URIs in the spelling used by the editor, including a symlinked root.
    let directory = |s: &str| {
        let path = access.path(root, &real.join(relative(s)), &mut false)?;
        Some(base.join(path.strip_prefix(&real).ok()?))
    };
    cp.source_roots.extend(
        strings(&data["java.project.sourcePaths"])
            .take(1024)
            .filter_map(directory),
    );
    if let Some(output) = data["java.project.outputPath"]
        .as_str()
        .and_then(directory)
        .filter(|p| p != base)
    {
        cp.excluded.push(output);
    }
    if let Some(runtime) = data["java.configuration.runtimes"]
        .as_array()
        .and_then(|a| a.iter().find(|r| r["default"] == true))
        && let Some(release) = runtime["name"]
            .as_str()
            .and_then(|s| s.strip_prefix("JavaSE-"))
            .and_then(super::version)
            .filter(|v| (8..=25).contains(v))
    {
        cp.runtime = Some(release);
        if access.trusted
            && let Some(home) = runtime["path"]
                .as_str()
                .and_then(|p| access.path(root, &real.join(relative(p)), &mut false))
            && super::jdk_version(&home) == Some(release)
        {
            cp.jdk = Some(home);
        }
    }
    let libs = &data["java.project.referencedLibraries"];
    let include = if libs.is_array() {
        libs
    } else {
        &libs["include"]
    };
    if !include.is_array() && !libs.is_object() {
        return;
    }
    cp.declared = true;
    if let Some(map) = libs["sources"].as_object() {
        for (jar, source) in map.iter().take(4096) {
            if let Some(jar) = access.path(root, &real.join(relative(jar)), &mut cp.needs_trust)
                && let Some(src) = source
                    .as_str()
                    .and_then(|s| access.path(root, &real.join(relative(s)), &mut cp.needs_trust))
                && (src.is_dir()
                    || matches!(
                        src.extension().and_then(|s| s.to_str()),
                        Some("jar" | "zip")
                    ))
            {
                cp.sources.insert(jar, src);
            }
        }
    }
    let includes = if include.is_array() {
        strings(include).collect()
    } else {
        vec!["lib/**/*.jar"]
    };
    if libraries(root, &real, cp, access, includes, strings(&libs["exclude"])).is_none() {
        cp.blocked
            .push((false, "java.project.referencedLibraries".into()));
    }
}

// Anchor each glob at its literal directory before walking it. Scope and
// canonicalize that directory once, then never follow links during expansion.
fn libraries<'a>(
    root: &Path,
    base: &Path,
    cp: &mut LocalClasspath,
    access: Access<'_>,
    includes: Vec<&'a str>,
    excludes: impl Iterator<Item = &'a str>,
) -> Option<()> {
    let mut globs = GlobSetBuilder::new();
    let mut count = 0;
    let mut dirs = BTreeMap::<PathBuf, bool>::new();
    let mut files = Vec::new();
    let mut budget = 128 * 1024usize;
    let patterns = includes
        .into_iter()
        .map(|s| (s, true))
        .chain(excludes.map(|s| (s, false)));
    for (i, (s, include)) in patterns.enumerate() {
        let s = relative(s);
        let s = Path::new(s)
            .strip_prefix(base)
            .ok()
            .and_then(Path::to_str)
            .unwrap_or(s);
        if i >= 1024 || s.len() > 4096 || s.is_empty() {
            return None;
        }
        let (prefix, tail) = s.find(['*', '?', '[', '{']).map_or((s, ""), |at| {
            let cut = s[..at].rfind('/').map_or(0, |p| p + 1);
            s.split_at(cut)
        });
        let mut external = false;
        let Some(path) = access.path(root, &base.join(prefix), &mut external) else {
            if include {
                cp.needs_trust |= external;
                if let Some(label) = Path::new(s).file_name().and_then(|s| s.to_str()) {
                    cp.blocked.push((false, label.to_owned()));
                }
            }
            continue;
        };
        let mut pattern = globset::escape(path.to_str()?);
        if !tail.is_empty() {
            pattern.push('/');
            pattern.push_str(tail);
        }
        budget = budget.checked_sub(pattern.len())?;
        globs.add(
            GlobBuilder::new(&pattern)
                .literal_separator(true)
                .build()
                .ok()?,
        );
        if include {
            count += 1;
            if tail.is_empty() {
                files.push(path);
            } else {
                *dirs.entry(path).or_default() |= tail.contains('/') || tail.contains("**");
            }
        }
    }
    let globs = globs.build().ok()?;
    let mut visited = BTreeSet::new();
    let mut left = 150_000usize;
    let mut pending: Vec<_> = dirs
        .into_iter()
        .map(|(dir, recurse)| (dir, recurse, 0))
        .collect();
    while let Some((dir, recurse, depth)) = pending.pop() {
        if !visited.insert((dir.clone(), recurse)) {
            continue;
        }
        if depth == 0 && !dir.starts_with(root) {
            cp.watch.insert(dir.clone());
        }
        let Ok(entries) = dir.read_dir() else {
            continue;
        };
        for entry in entries.flatten() {
            left = left.checked_sub(1)?;
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let path = entry.path();
            if !access.permitted(root, &path) {
                continue;
            }
            if kind.is_dir()
                && recurse
                && depth < 40
                && !matches!(entry.file_name().to_str(), Some(".git" | "node_modules"))
            {
                pending.push((path, true, depth + 1));
            } else if kind.is_file() && path.extension().is_some_and(|e| e == "jar") {
                files.push(path);
            }
        }
    }
    let sources: BTreeSet<_> = cp.sources.values().collect();
    let mut selected = Vec::new();
    let mut matches = Vec::new();
    for file in files {
        if !super::binary_jar(&file) || sources.contains(&file) {
            continue;
        }
        globs.matches_into(&file, &mut matches);
        if let [first, ..] = matches.as_slice()
            && matches.last()? < &count
        {
            selected.push((*first, file));
            if selected.len() > 4096 {
                return None;
            }
        }
    }
    // Preserve user classpath order, with stable order inside each pattern.
    selected.sort_unstable();
    cp.entries
        .extend(selected.into_iter().map(|(_, file)| file));
    Some(())
}

#[test]
fn glob_does_not_cross_workspace_ownership_or_follow_links() {
    use std::{fs, os::unix::fs::symlink};
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap().join("app [test]");
    let peer = root.join("other");
    let shared = root.parent().unwrap().join("shared");
    for dir in [&root, &peer, &shared] {
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join("sdk.jar"), "").unwrap();
    }
    fs::create_dir(root.join(".vscode")).unwrap();
    symlink(&shared, root.join("link")).unwrap();
    symlink(shared.join("later.jar"), root.join("missing.jar")).unwrap();
    let settings = root.join(".vscode/settings.json");
    let input = serde_json::json!({"java.project.referencedLibraries":[
        root.join("sdk.jar"),"${workspaceFolder}/**/*.jar","../shared/*.jar","missing.jar"
    ]});
    fs::write(&settings, input.to_string()).unwrap();
    for trusted in [true, false] {
        let mut cp = LocalClasspath::default();
        load(
            &root,
            &root,
            &mut cp,
            Access {
                trusted,
                peers: std::slice::from_ref(&peer),
                ..Default::default()
            },
        );
        assert_eq!(cp.needs_trust, !trusted);
        assert!(
            cp.entries
                .iter()
                .all(|p| p == &root.join("sdk.jar") || trusted && p == &shared.join("sdk.jar"))
        );
        assert!(cp.entries.contains(&root.join("sdk.jar")));
        assert_eq!(cp.entries.contains(&shared.join("sdk.jar")), trusted);
        assert!(cp.blocked.contains(&(false, "missing.jar".to_owned())));
    }
    for list in [vec![], vec!["lib/[bad"]] {
        let mut cp = LocalClasspath::default();
        fs::write(
            &settings,
            serde_json::json!({"java.project.referencedLibraries":list}).to_string(),
        )
        .unwrap();
        load(&root, &root, &mut cp, Access::default());
        assert!(cp.declared && cp.entries.is_empty());
        assert_eq!(cp.blocked.is_empty(), list.is_empty());
    }
}
