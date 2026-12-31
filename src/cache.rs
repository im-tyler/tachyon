use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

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

/// The directory a workspace's skip entries are keyed by: its git common
/// directory when it is in a repository, so every worktree of one
/// repository shares what Blaze made of it (a fresh worktree does not
/// pay Blaze's attempt again); else its own path.
pub fn identity_root(root: &Path) -> PathBuf {
    let out = Command::new("git")
        .current_dir(root)
        .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .output();
    if let Ok(o) = &out
        && o.status.success()
    {
        let common = String::from_utf8_lossy(&o.stdout).trim().to_string();
        if !common.is_empty() {
            return PathBuf::from(common);
        }
    }
    root.to_path_buf()
}

pub fn make_skip_key(root: &Path, version: &str) -> String {
    format!("{}|{}", identity_root(root).display(), version.trim())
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
    let prefix = format!("{}|", identity_root(root).display());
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
    let prefix = format!("{}|", identity_root(root).display());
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

    #[test]
    fn worktrees_of_one_repository_share_a_skip() {
        let dir = std::env::temp_dir().join(format!("tach-skips-{}", std::process::id()));
        let main = dir.join("main");
        let other = dir.join("other");
        std::fs::create_dir_all(&main).unwrap();
        let git = |args: &[&str], cwd: &Path| {
            Command::new("git").current_dir(cwd).args(args).output().unwrap()
        };
        assert!(git(&["init", "-q"], &main).status.success());
        std::fs::write(main.join("Cargo.toml"), "[package]\nname=\"a\"\n").unwrap();
        git(&["add", "."], &main);
        git(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "c"], &main);
        assert!(git(&["worktree", "add", "-q", other.to_str().unwrap(), "-b", "w"], &main)
            .status
            .success());
        let key_main = make_skip_key(&main, "blaze 1");
        let key_other = make_skip_key(&other, "blaze 1");
        assert_eq!(key_main, key_other, "one repository, one key");
        assert!(
            key_main.starts_with(&format!("{}|", main.join(".git").display())),
            "{key_main}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
