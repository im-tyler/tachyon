use std::env;
use std::fs;
use std::path::{Path, PathBuf};

/// Locate the workspace/crate root by walking up from `start` for `Cargo.toml`.
pub fn find_workspace_root(start: &Path) -> PathBuf {
    let mut cur = start.canonicalize().unwrap_or_else(|_| start.to_path_buf());
    let mut deepest_cargo = None;
    loop {
        if cur.join("Cargo.toml").is_file() {
            deepest_cargo = Some(cur.clone());
        }
        if !cur.pop() {
            break;
        }
    }
    deepest_cargo.unwrap_or_else(|| start.to_path_buf())
}

fn cache_file_path() -> Option<PathBuf> {
    let base = env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))?;
    Some(base.join("tach").join("blaze-skip.txt"))
}

pub fn make_skip_key(root: &Path, blaze_version: &str) -> String {
    format!("{}|{}", root.display(), blaze_version.trim())
}

pub fn is_blaze_skipped(root: &Path, blaze_version: &str) -> bool {
    let Some(path) = cache_file_path() else {
        return false;
    };
    let Ok(contents) = fs::read_to_string(path) else {
        return false;
    };
    let key = make_skip_key(root, blaze_version);
    contents.lines().any(|l| l.trim() == key)
}

pub fn record_blaze_skip(root: &Path, blaze_version: &str) {
    let Some(path) = cache_file_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let key = make_skip_key(root, blaze_version);
    let existing = fs::read_to_string(&path).unwrap_or_default();
    if existing.lines().any(|l| l.trim() == key) {
        return;
    }
    // Replace any stale entry for the same workspace root (older Blaze version)
    let prefix = format!("{}|", root.display());
    let mut lines: Vec<String> = existing
        .lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with(&prefix))
        .map(str::to_string)
        .collect();
    lines.push(key);
    let _ = fs::write(&path, format!("{}\n", lines.join("\n")));
}

pub fn clear_blaze_skip(root: &Path) {
    let Some(path) = cache_file_path() else {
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

pub fn list_blaze_skips() -> Vec<String> {
    let Some(path) = cache_file_path() else {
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
