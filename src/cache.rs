use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// `p` with links and `..` resolved, in the plain form other tools accept
/// (Windows resolves to `\\?\C:\...`, which many do not).
pub fn real_path(p: &Path) -> PathBuf {
    let real = p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    match real.to_str().and_then(|s| s.strip_prefix(r"\\?\")) {
        Some(plain) if plain.as_bytes().get(1) == Some(&b':') => PathBuf::from(plain),
        _ => real,
    }
}

/// Walk up from `start` to the nearest directory containing `marker`.
pub fn find_nearest_root(start: &Path, marker: &str) -> Option<PathBuf> {
    real_path(start)
        .ancestors()
        .find(|d| d.join(marker).is_file())
        .map(Path::to_path_buf)
}

/// The Cargo workspace `start` is in: the nearest manifest with a
/// `[workspace]` table, else the nearest manifest, else `start`.
pub fn find_workspace_root(start: &Path) -> PathBuf {
    let Some(package) = find_nearest_root(start, "Cargo.toml") else {
        return start.to_path_buf();
    };
    package
        .ancestors()
        .find(|d| {
            fs::read_to_string(d.join("Cargo.toml"))
                .is_ok_and(|t| t.lines().any(|l| l.trim_start().starts_with("[workspace")))
        })
        .map(Path::to_path_buf)
        .unwrap_or(package)
}

fn cache_file_path(tool: &str) -> Option<PathBuf> {
    if let Some(xdg) = env::var_os("XDG_CACHE_HOME").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(xdg).join("tach").join(format!("{tool}-skip.txt")));
    }
    #[cfg(windows)]
    if let Some(local) = env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(local).join("tach").join(format!("{tool}-skip.txt")));
    }
    let home = env::var_os("HOME").or_else(|| env::var_os("USERPROFILE"))?;
    Some(
        PathBuf::from(home)
            .join(".cache")
            .join("tach")
            .join(format!("{tool}-skip.txt")),
    )
}

/// The directory a workspace's skip entries are keyed by: its git common
/// directory (plus the workspace's relative path inside the repository, if any)
/// when it is in a repository, so every worktree of one repository shares what
/// Blaze made of a workspace (a fresh worktree does not pay Blaze's attempt
/// again) without colliding separate subprojects in a monorepo; else its own path.
pub fn identity_root(root: &Path) -> PathBuf {
    let out = Command::new("git")
        .current_dir(root)
        .args([
            "rev-parse",
            "--path-format=absolute",
            "--git-common-dir",
            "--show-prefix",
        ])
        .output();
    if let Ok(o) = &out
        && o.status.success()
    {
        let stdout = String::from_utf8_lossy(&o.stdout);
        let mut lines = stdout.lines();
        if let Some(common) = lines.next().map(str::trim).filter(|s| !s.is_empty()) {
            let mut id = PathBuf::from(common);
            if let Some(prefix) = lines
                .next()
                .map(|s| s.trim().trim_end_matches('/'))
                .filter(|s| !s.is_empty())
            {
                id.push(prefix);
            }
            return id;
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
    let id = identity_root(root);
    let prefix = format!("{}|", id.display());
    let key = format!("{prefix}{}", version.trim());
    let existing = fs::read_to_string(&path).unwrap_or_default();
    if existing.lines().any(|l| l.trim() == key) {
        return;
    }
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
        let _ = std::fs::remove_dir_all(&dir);
        let main = dir.join("main");
        let other = dir.join("other");
        std::fs::create_dir_all(main.join("sub-a")).unwrap();
        std::fs::create_dir_all(main.join("sub-b")).unwrap();
        let git = |args: &[&str], cwd: &Path| {
            Command::new("git").current_dir(cwd).args(args).output().unwrap()
        };
        assert!(git(&["init", "-q"], &main).status.success());
        std::fs::write(main.join("Cargo.toml"), "[package]\nname=\"a\"\n").unwrap();
        std::fs::write(main.join("sub-a/Cargo.toml"), "[package]\nname=\"sa\"\n").unwrap();
        std::fs::write(main.join("sub-b/Cargo.toml"), "[package]\nname=\"sb\"\n").unwrap();
        assert!(git(&["add", "."], &main).status.success());
        assert!(
            git(
                &[
                    "-c",
                    "user.name=t",
                    "-c",
                    "user.email=t@t",
                    "-c",
                    "commit.gpgsign=false",
                    "commit",
                    "-q",
                    "-m",
                    "c",
                ],
                &main,
            )
            .status
            .success()
        );
        assert!(
            git(&["worktree", "add", "-q", other.to_str().unwrap(), "-b", "w"], &main)
                .status
                .success()
        );
        let key_main = make_skip_key(&main, "blaze 1");
        let key_other = make_skip_key(&other, "blaze 1");
        assert_eq!(key_main, key_other, "one repository, one key");
        let (key_root, key_ver) = key_main.split_once('|').unwrap();
        assert_eq!(key_ver, "blaze 1");
        assert_eq!(
            Path::new(key_root).canonicalize().unwrap(),
            main.join(".git").canonicalize().unwrap(),
            "{key_main}"
        );

        // Distinct subprojects in a monorepo share across worktrees without colliding.
        assert_eq!(
            make_skip_key(&main.join("sub-a"), "blaze 1"),
            make_skip_key(&other.join("sub-a"), "blaze 1"),
        );
        assert_ne!(
            make_skip_key(&main.join("sub-a"), "blaze 1"),
            make_skip_key(&main.join("sub-b"), "blaze 1"),
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
