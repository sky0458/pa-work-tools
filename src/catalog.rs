//! Explicit, local-only discovery. Never follow symlinks, shell out, or crawl a whole disk.
use crate::launcher::clean;
use serde::Serialize;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

#[derive(Serialize)]
pub struct AppLink {
    name: String,
    target: String,
}

fn visit(
    directory: &Path,
    depth: usize,
    budget: &mut usize,
    list: &mut BTreeMap<String, AppLink>,
) {
    if depth > 4 || *budget == 0 || !directory.is_absolute() {
        return;
    }
    let Some(path) = directory.to_str() else { return };
    if path.starts_with("//") || path.starts_with(r"\\") {
        return;
    }
    let Ok(metadata) = directory.symlink_metadata() else { return };
    if !metadata.is_dir() || metadata.is_symlink() {
        return;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            return; // Reparse point (includes junctions).
        }
    }
    let Ok(entries) = directory.read_dir() else { return };
    for entry in entries.flatten() {
        if *budget == 0 || list.len() >= 1000 {
            break;
        }
        *budget -= 1;
        let path = entry.path();
        let Ok(t) = entry.file_type() else { continue };
        if t.is_symlink() {
            continue;
        }
        let Some(name) = path.file_stem().and_then(|n| n.to_str()) else { continue };
        if name.starts_with('.') || !clean(name, 80) {
            continue;
        }
        let ext = path.extension().and_then(|n| n.to_str()).unwrap_or_default();
        let app = if cfg!(windows) {
            t.is_file() && ext.eq_ignore_ascii_case("lnk")
        } else {
            t.is_dir() && ext.eq_ignore_ascii_case("app")
        };
        if app {
            let Some(target) = path.to_str() else { continue };
            list.entry(target.to_lowercase()).or_insert_with(|| AppLink {
                name: name.to_owned(),
                target: target.to_owned(),
            });
        } else if t.is_dir() {
            visit(&path, depth + 1, budget, list);
        }
    }
}

fn collect(roots: Vec<PathBuf>) -> Vec<AppLink> {
    let mut list = BTreeMap::new();
    let mut budget = 8000;
    for root in roots {
        visit(&root, 0, &mut budget, &mut list);
    }
    let mut links: Vec<_> = list.into_values().collect();
    links.sort_by_cached_key(|link| link.name.to_lowercase());
    links
}

pub fn applications() -> Vec<AppLink> {
    #[cfg(windows)]
    let roots = ["APPDATA", "PROGRAMDATA"]
        .iter()
        .filter_map(std::env::var_os)
        .map(|dir| PathBuf::from(dir).join(r"Microsoft\Windows\Start Menu\Programs"))
        .collect();
    #[cfg(target_os = "macos")]
    let roots = {
        let mut dirs = vec![PathBuf::from("/Applications"), PathBuf::from("/System/Applications")];
        if let Some(dir) = std::env::var_os("HOME") {
            dirs.push(PathBuf::from(dir).join("Applications"));
        }
        dirs
    };
    collect(roots)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_deduplicates_and_skips_unrelated_files() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("Programs");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("not-an-app.txt"), b"").unwrap();
        if cfg!(windows) {
            std::fs::write(root.join("Demo.lnk"), b"").unwrap();
        } else {
            std::fs::create_dir_all(root.join("Demo.app/Contents/Helper.app")).unwrap();
        }
        let entries = collect(vec![root.clone(), root]);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, "Demo");
    }
}
