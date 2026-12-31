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

    let backend_dir = forge_home?.join("backend");
    let mut supported: Vec<String> = Vec::new();
    if let Ok(entries) = fs::read_dir(&backend_dir) {
        for entry in entries.flatten() {
            if entry.path().is_dir()
                && let Some(name) = entry.file_name().to_str()
            {
                supported.push(name.to_string());
            }
        }
    }

    if let Ok(manifest) = fs::read_to_string(forge_home?.join("manifest.json")) {
        for line in manifest.lines() {
            if let Some(tc) = extract_quoted_version(line)
                && !supported.contains(&tc)
            {
                supported.push(tc);
            }
        }
    }

    let installed = list_rustup_toolchains();
    let mut matches: Vec<String> = Vec::new();
    for inst in &installed {
        let base = inst.split('-').next().unwrap_or(inst);
        if supported.iter().any(|s| s == base || inst.starts_with(s)) {
            matches.push(base.to_string());
        }
    }

    for pref in ["1.101.0", "1.100.1", "1.99.1"] {
        if installed.iter().any(|i| i.starts_with(pref)) {
            return Some(pref.to_string());
        }
    }

    matches.sort();
    matches.pop()
}

fn extract_quoted_version(line: &str) -> Option<String> {
    if !line.contains("rustc") && !line.contains("toolchain") {
        return None;
    }
    for part in line.split('"') {
        let trimmed = part.trim();
        if trimmed.starts_with("1.") && trimmed.chars().all(|c| c.is_ascii_digit() || c == '.') {
            return Some(trimmed.to_string());
        }
    }
    None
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

pub fn find_tools_root_or_default() -> PathBuf {
    find_tools_root().unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(".tools"))
}

fn find_tools_root() -> Option<PathBuf> {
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
    let manifest_tools = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(".tools");
    if manifest_tools.is_dir() {
        return Some(manifest_tools);
    }
    None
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
    env::var_os("HOME").map(|h| PathBuf::from(h).join(rel))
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

    #[test]
    fn parses_bun_semver() {
        assert_eq!(parse_semver_major_minor("1.4.5"), Some((1, 4)));
        assert_eq!(parse_semver_major_minor("1.5.0"), Some((1, 5)));
        assert_eq!(parse_semver_major_minor("v2.0.1"), Some((2, 0)));
    }
}
