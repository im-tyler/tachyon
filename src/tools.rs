use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone)]
pub struct ToolPaths {
    // Rust
    pub blaze: Option<PathBuf>,
    pub mbx: Option<PathBuf>,
    pub forge: Option<PathBuf>,
    pub forge_home: Option<PathBuf>,
    pub cargo: PathBuf,
    // TypeScript
    pub ftl_ts: Option<PathBuf>,
    pub tsgo: Option<PathBuf>,
    pub bun: Option<PathBuf>,
    pub tsc: Option<PathBuf>,
    // C / C++
    pub ftlc: Option<PathBuf>,
    pub cc: Option<PathBuf>,
    pub cxx: Option<PathBuf>,
}

impl ToolPaths {
    pub fn discover() -> Self {
        let tools_root = find_tools_root();

        let blaze = discover_tool(
            "TACH_BLAZE",
            &[
                tools_root.as_ref().map(|r| r.join("blaze-main/blaze")),
                find_in_path("blaze"),
                home_join(".blaze/bin/blaze"),
                tools_root
                    .as_ref()
                    .and_then(|r| find_named_child(&r.join("blaze"), "blaze")),
            ],
        );

        let mbx = discover_tool(
            "TACH_MBX",
            &[
                find_in_path("mbx"),
                home_join(".cargo/bin/mbx"),
                tools_root.as_ref().map(|r| r.join("mbx/mbx")),
            ],
        );

        let (forge, forge_home) = discover_forge(tools_root.as_deref());
        let cargo = find_in_path("cargo").unwrap_or_else(|| PathBuf::from("cargo"));

        let ftl_ts = discover_tool(
            "TACH_FTL_TS",
            &[
                find_in_path("ftl-ts"),
                home_join(".ftlc/bin/ftl-ts"),
                tools_root.as_ref().map(|r| r.join("ftlc/ftl-ts")),
            ],
        );

        let tsgo = discover_tool("TACH_TSGO", &[find_in_path("tsgo")]);
        let bun = discover_tool(
            "TACH_BUN",
            &[find_in_path("bun"), home_join(".bun/bin/bun")],
        );
        let tsc = discover_tool("TACH_TSC", &[find_in_path("tsc")]);

        let ftlc = discover_tool(
            "TACH_FTLC",
            &[
                find_in_path("ftlc"),
                home_join(".ftlc/bin/ftlc"),
                tools_root.as_ref().map(|r| r.join("ftlc/ftlc")),
            ],
        );

        let cc = find_in_path("clang").or_else(|| find_in_path("gcc")).or_else(|| find_in_path("cc"));
        let cxx = find_in_path("clang++").or_else(|| find_in_path("g++")).or_else(|| find_in_path("c++"));

        Self {
            blaze,
            mbx,
            forge,
            forge_home,
            cargo,
            ftl_ts,
            tsgo,
            bun,
            tsc,
            ftlc,
            cc,
            cxx,
        }
    }
}

/// Walk up from `start` looking for `node_modules/.bin/<bin>`.
pub fn find_local_node_bin(start: &Path, bin: &str) -> Option<PathBuf> {
    let mut cur = start.canonicalize().unwrap_or_else(|_| start.to_path_buf());
    loop {
        let cand = cur.join("node_modules/.bin").join(bin);
        if is_executable(&cand) {
            return Some(cand);
        }
        if !cur.pop() {
            break;
        }
    }
    None
}

/// `bun check` was introduced in Bun 1.5.0.
pub fn bun_supports_check(bun: &Path) -> bool {
    let ver = tool_version(bun);
    parse_semver_major_minor(&ver)
        .map(|(maj, min)| maj > 1 || (maj == 1 && min >= 5))
        .unwrap_or(false)
}

fn parse_semver_major_minor(s: &str) -> Option<(u32, u32)> {
    let token = s.split_whitespace().next()?;
    let trimmed = token.strip_prefix('v').unwrap_or(token);
    let mut parts = trimmed.split('.');
    let maj: u32 = parts.next()?.parse().ok()?;
    let min: u32 = parts.next()?.parse().ok()?;
    Some((maj, min))
}

fn discover_forge(tools_root: Option<&Path>) -> (Option<PathBuf>, Option<PathBuf>) {
    if let Ok(p) = env::var("TACH_FORGE") {
        let path = PathBuf::from(p);
        if is_executable(&path) {
            let home = env::var("FORGE_HOME")
                .ok()
                .map(PathBuf::from)
                .or_else(|| path.parent().and_then(|p| p.parent()).map(Path::to_path_buf));
            return (Some(path), home);
        }
    }

    if let Some(p) = home_join(".forge/bin/forge")
        && is_executable(&p)
    {
        return (Some(p), home_join(".forge"));
    }

    if let Some(r) = tools_root {
        let p = r.join("forge/bin/forge");
        if is_executable(&p) {
            return (Some(p), Some(r.join("forge")));
        }
    }

    if let Some(p) = find_in_path("rforge") {
        let home = env::var("FORGE_HOME")
            .ok()
            .map(PathBuf::from)
            .or_else(|| home_join(".forge"));
        return (Some(p), home);
    }

    if let Some(p) = find_in_path("forge")
        && is_rust_forge(&p)
    {
        let home = env::var("FORGE_HOME")
            .ok()
            .map(PathBuf::from)
            .or_else(|| home_join(".forge"));
        return (Some(p), home);
    }

    (None, None)
}

fn is_rust_forge(path: &Path) -> bool {
    Command::new(path)
        .arg("--version")
        .output()
        .ok()
        .map(|o| {
            let s = String::from_utf8_lossy(&o.stdout);
            s.contains("cargo ") || s.contains("stable channel") || s.contains("nightly channel")
        })
        .unwrap_or(false)
}

pub fn pick_forge_toolchain(forge_home: Option<&Path>) -> Option<String> {
    if let Ok(tc) = env::var("RUSTUP_TOOLCHAIN")
        && !tc.trim().is_empty()
    {
        return Some(tc);
    }

    let installed = list_rustup_toolchains();
    forge_toolchains(forge_home).into_iter().find(|candidate| {
        installed
            .iter()
            .any(|i| i == candidate || i.starts_with(&format!("{candidate}-")))
    })
}

/// True when a toolchain is one Forge has a backend for (by name: a
/// rustup toolchain `1.100.1-x86_64-unknown-linux-gnu` is `1.100.1`).
pub fn toolchain_has_forge_backend(toolchain: &str, forge_home: Option<&Path>) -> bool {
    forge_backends(forge_home)
        .iter()
        .any(|b| toolchain == b || toolchain.starts_with(&format!("{b}-")))
}

/// The rustc versions Forge ships a backend for, newest first and the
/// nightly last: the version-named directories of its `backend/`.
pub fn forge_backends(forge_home: Option<&Path>) -> Vec<String> {
    let mut backends: Vec<(Vec<u64>, String)> = Vec::new();
    if let Some(dir) = forge_home.map(|h| h.join("backend"))
        && let Ok(entries) = fs::read_dir(&dir)
    {
        for entry in entries.flatten() {
            if !entry.path().is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            let version: Vec<u64> = name
                .split('.')
                .map(|part| part.parse().unwrap_or(0))
                .collect();
            backends.push((version, name));
        }
    }
    // A version sorts above the nightly (whose key is all zeros), the
    // newest above the older; ties fall back to the name.
    backends.sort();
    backends.reverse();
    backends.into_iter().map(|(_, name)| name).collect()
}

/// Every toolchain Forge can use, the ones with a backend first; then
/// any its manifest names (the rustc Forge itself was built with), which
/// a build may still run with on LLVM.
fn forge_toolchains(forge_home: Option<&Path>) -> Vec<String> {
    let mut list = forge_backends(forge_home);
    if let Some(home) = forge_home
        && let Ok(manifest) = fs::read_to_string(home.join("manifest.json"))
    {
        for line in manifest.lines() {
            for tc in extract_quoted_versions(line) {
                if !list.contains(&tc) {
                    list.push(tc);
                }
            }
        }
    }
    list
}

fn extract_quoted_versions(line: &str) -> Vec<String> {
    if !line.contains("rustc") && !line.contains("toolchain") {
        return Vec::new();
    }
    line.split('"')
        .map(str::trim)
        .filter(|part| is_toolchain_version(part))
        .map(str::to_string)
        .collect()
}

fn is_toolchain_version(s: &str) -> bool {
    if let Some(rest) = s.strip_prefix("1.") {
        !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit() || c == '.')
    } else if let Some(rest) = s.strip_prefix("nightly-") {
        !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit() || c == '-')
    } else {
        false
    }
}


pub fn has_rustup() -> bool {
    Command::new("rustup")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

pub fn list_rustup_toolchains() -> Vec<String> {
    let out = match Command::new("rustup").args(["toolchain", "list"]).output() {
        Ok(o) if o.status.success() => o.stdout,
        _ => return Vec::new(),
    };
    String::from_utf8_lossy(&out)
        .lines()
        .filter_map(|l| l.split_whitespace().next().map(str::to_string))
        .collect()
}

pub fn tool_version(path: &Path) -> String {
    Command::new(path)
        .arg("--version")
        .output()
        .ok()
        .and_then(|o| {
            let stdout = String::from_utf8_lossy(&o.stdout);
            let stderr = String::from_utf8_lossy(&o.stderr);
            stdout
                .lines()
                .next()
                .or_else(|| stderr.lines().next())
                .map(|l| l.trim().to_string())
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".to_string())
}

fn discover_tool(env_key: &str, candidates: &[Option<PathBuf>]) -> Option<PathBuf> {
    if let Ok(p) = env::var(env_key) {
        let path = PathBuf::from(p);
        if is_executable(&path) {
            return Some(path);
        }
    }
    for cand in candidates.iter().flatten() {
        if is_executable(cand) {
            return Some(cand.clone());
        }
    }
    None
}

pub fn find_tools_root_opt() -> Option<PathBuf> {
    find_tools_root()
}

/// Where `tach update` installs when nothing stands yet.
pub fn find_tools_root_or_default() -> PathBuf {
    if let Ok(p) = env::var("TACH_TOOLS_DIR")
        && !p.trim().is_empty()
    {
        return PathBuf::from(p.trim());
    }
    if let Some(root) = find_tools_root() {
        return root;
    }
    compiled_checkout_tools().unwrap_or_else(user_tools_root)
}

/// Where the tools are, in order: `$TACH_TOOLS_DIR` if it names a
/// directory; a `.tools` directory beside the running `tach` or up to
/// four levels above it (a build run from its source checkout); the
/// user's data directory ([`user_tools_root`], where `cargo install
/// --git` and the like put them); and last the tools of the checkout
/// `tach` was compiled in, when it was compiled in one.
fn find_tools_root() -> Option<PathBuf> {
    if let Ok(p) = env::var("TACH_TOOLS_DIR")
        && !p.trim().is_empty()
    {
        let root = PathBuf::from(p.trim());
        if root.is_dir() {
            return Some(root);
        }
    }
    if let Ok(exe) = env::current_exe() {
        let mut cur = exe.parent();
        for _ in 0..4 {
            if let Some(dir) = cur {
                let candidate = dir.join(".tools");
                if candidate.is_dir() {
                    return Some(candidate);
                }
                cur = dir.parent();
            }
        }
    }
    let user = user_tools_root();
    if user.is_dir() {
        return Some(user);
    }
    if let Some(root) = compiled_checkout_tools()
        && root.is_dir()
    {
        return Some(root);
    }
    None
}

/// The user's tools directory: `$XDG_DATA_HOME/tachyon/tools`, else
/// `%LOCALAPPDATA%/tachyon/tools` on Windows or `~/.local/share/tachyon/tools`.
pub fn user_tools_root() -> PathBuf {
    if let Ok(d) = env::var("XDG_DATA_HOME")
        && !d.trim().is_empty()
    {
        return PathBuf::from(d.trim()).join("tachyon").join("tools");
    }
    #[cfg(windows)]
    if let Ok(d) = env::var("LOCALAPPDATA")
        && !d.trim().is_empty()
    {
        return PathBuf::from(d.trim()).join("tachyon").join("tools");
    }
    home_join(".local/share/tachyon/tools")
        .unwrap_or_else(|| PathBuf::from(".tachyon-tools"))
}

/// The `.tools` of the checkout `tach` was compiled in.
fn compiled_checkout_tools() -> Option<PathBuf> {
    compiled_checkout_tools_in(&PathBuf::from(env!("CARGO_MANIFEST_DIR")))
}

/// That directory for a given manifest directory: `None` when the
/// manifest is one of cargo's own source checkouts (`registry/src` or
/// `git/checkouts`: what `cargo install --git` or `--registry` builds
/// from), where tools would be lost with the source.
fn compiled_checkout_tools_in(manifest: &Path) -> Option<PathBuf> {
    let parts: Vec<String> = manifest
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    let is_cargo_source = parts.windows(2).any(|w| {
        (w[0] == "registry" && w[1] == "src") || (w[0] == "git" && w[1] == "checkouts")
    });
    if is_cargo_source {
        return None;
    }
    Some(manifest.join(".tools"))
}

fn find_named_child(dir: &Path, binary: &str) -> Option<PathBuf> {
    let direct = dir.join(binary);
    if is_executable(&direct) {
        return Some(direct);
    }
    let entries = fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let p = entry.path().join(binary);
        if is_executable(&p) {
            return Some(p);
        }
    }
    None
}

fn home_join(rel: &str) -> Option<PathBuf> {
    env::var_os("HOME")
        .or_else(|| env::var_os("USERPROFILE"))
        .map(|h| PathBuf::from(h).join(rel))
}

fn find_in_path(binary: &str) -> Option<PathBuf> {
    let path_var = env::var_os("PATH")?;
    for dir in env::split_paths(&path_var) {
        let cand = dir.join(binary);
        if is_executable(&cand) {
            return Some(cand);
        }
    }
    None
}

#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path)
        .map(|m| m.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

#[cfg(not(unix))]
fn is_executable(path: &Path) -> bool {
    path.is_file()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(items: &[&str]) -> String {
        PathBuf::from(items.join("/")).to_string_lossy().to_string()
    }

    #[test]
    fn a_registry_or_git_checkout_of_cargo_holds_no_tools() {
        // What `cargo install --git` and `--registry` build from.
        assert_eq!(
            compiled_checkout_tools_in(Path::new(&s(&[
                "/home/t",
                ".cargo",
                "registry",
                "src",
                "index.crates.io-6f17d22bba15001f",
                "tachyon-build-0.3.0"
            ]))),
            None
        );
        assert_eq!(
            compiled_checkout_tools_in(Path::new(&s(&[
                "/home/t",
                ".cargo",
                "git",
                "checkouts",
                "tachyon-abc123",
                "8e18f3c"
            ]))),
            None
        );
        // A source checkout keeps its tools beside it (even under a user folder named `checkouts`).
        assert_eq!(
            compiled_checkout_tools_in(Path::new(&s(&["/home/t", "Workspace", "tachyon"]))),
            Some(PathBuf::from(s(&["/home/t", "Workspace", "tachyon", ".tools"])))
        );
        assert_eq!(
            compiled_checkout_tools_in(Path::new(&s(&["/home/t", "checkouts", "tachyon"]))),
            Some(PathBuf::from(s(&["/home/t", "checkouts", "tachyon", ".tools"])))
        );
    }

    #[test]
    fn backends_come_from_the_backend_dir_newest_first() {
        let dir = std::env::temp_dir().join(format!("tach-backends-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let home = dir.join("forge");
        for b in ["1.99.1", "nightly-2026-11-13", "1.100.1", "1.100.0"] {
            std::fs::create_dir_all(home.join("backend").join(b)).unwrap();
        }
        std::fs::write(home.join("backend").join("README.txt"), "not a backend").unwrap();
        std::fs::write(
            home.join("manifest.json"),
            "{\"rustc_toolchain\": \"1.101.0\", \"rustc_toolchains\": [\"1.101.0\", \"1.100.1\", \"nightly-2026-12-01\"]}",
        )
        .unwrap();
        let strings = |v: &[&str]| -> Vec<String> { v.iter().map(|s| s.to_string()).collect() };
        assert_eq!(
            forge_backends(Some(&home)),
            strings(&["1.100.1", "1.100.0", "1.99.1", "nightly-2026-11-13"])
        );
        // The manifest's build toolchains follow the backends, once, including nightly.
        assert_eq!(
            forge_toolchains(Some(&home)),
            strings(&[
                "1.100.1",
                "1.100.0",
                "1.99.1",
                "nightly-2026-11-13",
                "1.101.0",
                "nightly-2026-12-01",
            ])
        );
        assert!(toolchain_has_forge_backend(
            "1.100.1-x86_64-unknown-linux-gnu",
            Some(&home)
        ));
        assert!(!toolchain_has_forge_backend("1.99.0", Some(&home)));
        assert!(!toolchain_has_forge_backend("1.101.0", Some(&home)));
        assert_eq!(forge_backends(None), Vec::<String>::new());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_bun_semver() {
        assert_eq!(parse_semver_major_minor("1.4.5"), Some((1, 4)));
        assert_eq!(parse_semver_major_minor("1.5.0"), Some((1, 5)));
        assert_eq!(parse_semver_major_minor("v2.0.1"), Some((2, 0)));
    }
}
