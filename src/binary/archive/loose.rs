//! Exploded classpath roots, read in place. A file replaced after the scan
//! belongs to the next workspace snapshot.
use super::*;
use crate::cache;

pub(super) fn scan(root: &Path) -> Option<Directory> {
    root.canonicalize().ok()?.parent()?;
    let mut dir = Directory::default();
    let mut todo = vec![root.to_owned()];
    let mut budget = 200_000usize;
    let mut metadata_budget = 8 * 1024 * 1024;
    while let Some(folder) = todo.pop() {
        for item in folder.read_dir().ok()? {
            budget = budget.checked_sub(1)?;
            let item = item.ok()?;
            let ty = item.file_type().ok()?;
            let path = item.path();
            let relative = path.strip_prefix(root).ok()?;
            let Some(name) = relative.to_str() else {
                continue;
            };
            if ty.is_symlink() {
                // The compiler's own directory provider follows links.
                // Keep both providers inside the same classpath boundary.
                if path.is_dir() || name.ends_with(".class") {
                    return None;
                }
                continue;
            }
            if ty.is_dir() {
                if !name.contains('.') && name.len() < 4096 && relative.components().count() <= 64 {
                    todo.push(path);
                }
                continue;
            }
            if !ty.is_file() {
                continue;
            }
            if name.starts_with("META-INF/") {
                if name.ends_with(".kotlin_module")
                    && let Some(data) = metadata_bytes(&path, &mut metadata_budget)
                {
                    metadata::facades(&data, &mut dir.facades);
                }
                continue;
            }
            if name == "module-info.class" {
                if let Some(data) = metadata_bytes(&path, &mut metadata_budget)
                    && let Some(mut module) = classfile::module(&data)
                {
                    if let Some(info) = classfile::parse(&data, "module-info") {
                        module.null_scope = info.flags & Flags::NULL_SCOPE;
                    }
                    dir.modules.push(module)
                }
                continue;
            }
            let tasty = name.ends_with(".tasty");
            let Some(name) = name.strip_suffix(if tasty { ".tasty" } else { ".class" }) else {
                continue;
            };
            if name.contains(['.', '\\']) || name.is_empty() {
                continue;
            }
            let name = name.replace('/', ".");
            if split(&name).1 == "package-info" {
                if let Some(data) = metadata_bytes(&path, &mut metadata_budget)
                    && let Some(info) = classfile::parse(&data, &name)
                    && info.flags.intersects(Flags::NULL_SCOPE)
                {
                    dir.defaults
                        .insert(split(&name).0.into(), info.flags & Flags::NULL_SCOPE);
                }
                continue;
            }
            let size = item.metadata().ok()?.len();
            if size > 16 * 1024 * 1024 {
                return None;
            }
            let data = Location::File {
                stamp: cache::stamp(&path)?,
                size: size as u32,
            };
            if tasty {
                dir.tasty.insert(name, data);
            } else {
                dir.entries.push(Entry {
                    name,
                    data,
                    access: AtomicU64::new(0),
                });
            }
        }
    }
    dir.entries.sort_unstable_by(|a, b| a.name.cmp(&b.name));
    // A clean rebuild can briefly leave the root empty. Keep the root
    // registered so the next class creation refreshes the same target.
    Some(dir)
}

fn metadata_bytes(path: &Path, budget: &mut usize) -> Option<Vec<u8>> {
    let size = usize::try_from(path.metadata().ok()?.len()).ok()?;
    if size > 1024 * 1024 || size > *budget {
        return None;
    }
    *budget -= size;
    let mut bytes = Vec::with_capacity(size);
    File::open(path)
        .ok()?
        .take(size as u64)
        .read_to_end(&mut bytes)
        .ok()?;
    Some(bytes)
}

pub(super) fn read(
    root: &Path,
    name: &str,
    suffix: &str,
    stamp: u64,
    size: u32,
) -> Option<Vec<u8>> {
    let path = root.join(name.replace('.', "/") + suffix);
    if cache::stamp(&path)? != stamp {
        return None;
    }
    let mut data = Vec::with_capacity(size as usize);
    File::open(&path)
        .ok()?
        .take(size.into())
        .read_to_end(&mut data)
        .ok()?;
    (data.len() == size as usize && cache::stamp(&path)? == stamp).then_some(data)
}

#[test]
fn changed_files_and_linked_packages_require_a_new_index() {
    use std::{fs, os::unix::fs::symlink};
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("classes");
    fs::create_dir_all(dir.join("app")).unwrap();
    let file = dir.join("app/Lib.class");
    fs::write(&file, b"first").unwrap();
    let archive = Archive::load(dir.clone(), 17, None).unwrap();
    let slot = archive.slot("app.Lib").unwrap();
    assert_eq!(archive.read(slot).unwrap(), b"first");
    fs::write(&file, b"changed").unwrap();
    assert!(archive.read(slot).is_none());
    let rebuilt = Archive::load(dir.clone(), 17, None).unwrap();
    assert_eq!(rebuilt.read(slot).unwrap(), b"changed");
    symlink(temp.path(), dir.join("external")).unwrap();
    assert!(Archive::load(dir, 17, None).is_none());
}
