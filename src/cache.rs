use std::env;
use std::fs;
use std::path::{Path, PathBuf};

/// Walk up from `start` to find the outermost directory containing `marker` (e.g. `Cargo.toml` or `tsconfig.json`).
pub fn find_marker_root(start: &Path, marker: &str) -> PathBuf {
    let mut cur = start.canonicalize().unwrap_or_else(|_| start.to_path_buf());
    let mut found = None;
    loop {
        if cur.join(marker).is_file() {
            found = Some(cur.clone());
        }
        if !cur.pop() {
            break;
        }
    }
    found.unwrap_or_else(|| start.to_path_buf())
}

pub fn find_workspace_root(start: &Path) -> PathBuf {
    find_marker_root(start, "Cargo.toml")
}

fn cache_file_path(tool: &str) -> Option<PathBuf> {
    let base = env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))?;
    Some(base.join("tach").join(format!("{tool}-skip.txt")))
}

pub fn make_skip_key(root: &Path, version: &str) -> String {
    format!("{}|{}", root.display(), version.trim())
}

pub fn is_skipped(tool: &str, root: &Path, version: &str) -> bool {
    let Some(path) = cache_file_path(tool) else {
        return false;
    };
    let Ok(contents) = fs::read_to_string(path) else {
        return false;
    };
    let key = make_skip_key(root, version);
    contents.lines().any(|l| l.trim() == key)
}

pub fn record_skip(tool: &str, root: &Path, version: &str) {
    let Some(path) = cache_file_path(tool) else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let key = make_skip_key(root, version);
    let existing = fs::read_to_string(&path).unwrap_or_default();
    if existing.lines().any(|l| l.trim() == key) {
        return;
    }
    let prefix = format!("{}|", root.display());
    let mut lines: Vec<String> = existing
        .lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with(&prefix))
        .map(str::to_string)
        .collect();
    lines.push(key);
    let _ = fs::write(&path, format!("{}\n", lines.join("\n")));
}

pub fn clear_skip(tool: &str, root: &Path) {
    let Some(path) = cache_file_path(tool) else {
        return;
    };
    let Ok(existing) = fs::read_to_string(&path) else {
        return;
    };
    let prefix = format!("{}|", root.display());
    let lines: Vec<&str> = existing
        .lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with(&prefix))
        .collect();
    if lines.is_empty() {
        let _ = fs::remove_file(&path);
    } else {
        let _ = fs::write(&path, format!("{}\n", lines.join("\n")));
    }
}

pub fn list_skips(tool: &str) -> Vec<String> {
    let Some(path) = cache_file_path(tool) else {
        return Vec::new();
    };
    fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skip_key_formats_cleanly() {
        let key = make_skip_key(Path::new("/tmp/foo"), "blaze 0.20261222.2\n");
        assert_eq!(key, "/tmp/foo|blaze 0.20261222.2");
    }
}
