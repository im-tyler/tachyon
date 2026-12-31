use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::tools::find_tools_root_opt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FastLinker {
    pub name: &'static str,
    pub path: PathBuf,
}

/// On Linux, detect `wild` (preferred for Rust), `mold` (battle-tested fallback),
/// or `lld`, checking `TACH_LINKER`, `.tools/`, and `PATH`.
/// On macOS, Apple's `ld-prime` is already fast (~0.7s on Nucleus), so returns None
/// unless `TACH_LINKER=mold` is explicitly requested.
pub fn detect_fast_linker() -> Option<FastLinker> {
    let forced = env::var("TACH_LINKER").ok();
    if matches!(forced.as_deref(), Some("default" | "none" | "off")) {
        return None;
    }

    let order: &[&'static str] = match forced.as_deref() {
        Some("wild") => &["wild"],
        Some("mold") => &["mold"],
        Some("lld") => &["lld"],
        _ if cfg!(target_os = "linux") => &["wild", "mold", "lld"],
        _ => return None,
    };

    let tools_root = find_tools_root_opt();
    for &name in order {
        if let Some(path) = find_linker_binary(name, tools_root.as_deref()) {
            return Some(FastLinker { name, path });
        }
    }
    None
}

/// Merge `-C link-arg=-fuse-ld=<linker>` into `RUSTFLAGS` unless the user already
/// configured a custom linker (`-fuse-ld=` or `-C linker=`).
pub fn merge_linker_rustflags(existing: Option<&str>, linker_name: &str) -> Option<String> {
    let cur = existing.unwrap_or("").trim();
    if cur.contains("-fuse-ld=") || cur.contains("linker=") {
        return None;
    }
    let addition = format!("-C link-arg=-fuse-ld={linker_name}");
    if cur.is_empty() {
        Some(addition)
    } else {
        Some(format!("{cur} {addition}"))
    }
}

pub fn apply_fast_linker(cmd: &mut Command) {
    let Some(linker) = detect_fast_linker() else {
        return;
    };
    let existing = env::var("RUSTFLAGS").ok();
    if let Some(merged) = merge_linker_rustflags(existing.as_deref(), linker.name) {
        cmd.env("RUSTFLAGS", merged);
        // Ensure bundled linkers in `.tools/` are discoverable by cc/clang's `-fuse-ld=`
        if let Some(dir) = linker.path.parent() {
            let mut paths = vec![dir.to_path_buf()];
            if let Some(cur_path) = env::var_os("PATH") {
                paths.extend(env::split_paths(&cur_path));
            }
            if let Ok(joined) = env::join_paths(paths) {
                cmd.env("PATH", joined);
            }
        }
    }
}

fn find_linker_binary(name: &str, tools_root: Option<&Path>) -> Option<PathBuf> {
    // 1. Check PATH first (system-installed wild/mold/lld)
    if let Some(p) = find_on_path(name) {
        return Some(p);
    }
    // 2. Check bundled `.tools/<name>/` (downloaded by `tach update` on Linux)
    let dir = tools_root?.join(name);
    find_binary_recursive(&dir, name, 3)
}

fn find_binary_recursive(dir: &Path, name: &str, depth: usize) -> Option<PathBuf> {
    if depth == 0 || !dir.is_dir() {
        return None;
    }
    let direct = dir.join(name);
    if direct.is_file() {
        return Some(direct);
    }
    for entry in fs::read_dir(dir).ok()?.flatten() {
        let p = entry.path();
        if p.is_dir()
            && let Some(found) = find_binary_recursive(&p, name, depth - 1)
        {
            return Some(found);
        }
    }
    None
}

fn find_on_path(bin: &str) -> Option<PathBuf> {
    let path_var = env::var_os("PATH")?;
    for dir in env::split_paths(&path_var) {
        let p = dir.join(bin);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merges_rustflags_without_clobbering_custom_linker() {
        assert_eq!(
            merge_linker_rustflags(None, "wild").as_deref(),
            Some("-C link-arg=-fuse-ld=wild")
        );
        assert_eq!(
            merge_linker_rustflags(Some("-C target-cpu=native"), "mold").as_deref(),
            Some("-C target-cpu=native -C link-arg=-fuse-ld=mold")
        );
        assert_eq!(
            merge_linker_rustflags(Some("-C link-arg=-fuse-ld=lld"), "wild"),
            None
        );
        assert_eq!(
            merge_linker_rustflags(Some("-C linker=clang"), "wild"),
            None
        );
    }
}
