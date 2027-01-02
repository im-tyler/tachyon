use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::project::parse_version;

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
    /// `TACH_TSGO`/`TACH_TSC`, which outrank the project's own copies.
    pub tsgo_forced: bool,
    pub tsc_forced: bool,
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
            tsgo_forced: env_names_tool("TACH_TSGO"),
            tsc_forced: env_names_tool("TACH_TSC"),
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
        if let Some(found) = resolve_executable(&cand) {
            return Some(found);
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
    if let Ok(p) = env::var("TACH_FORGE")
        && let Some(path) = resolve_executable(Path::new(&p))
    {
        let home = env::var("FORGE_HOME")
            .ok()
            .map(PathBuf::from)
            .or_else(|| path.parent().and_then(|p| p.parent()).map(Path::to_path_buf));
        return (Some(path), home);
    }

    if let Some(p) = home_join(".forge/bin/forge")
        && let Some(p) = resolve_executable(&p)
    {
        return (Some(p), home_join(".forge"));
    }

    if let Some(r) = tools_root {
        let p = r.join("forge/bin/forge");
        if let Some(p) = resolve_executable(&p) {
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

/// Which compiler a release build should use, and whether Forge can be it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ForgePlan {
    /// Run Forge with this `RUSTUP_TOOLCHAIN` (`None`: no rustup, and the
    /// `rustc` on `PATH` already matches a backend).
    Use(Option<String>),
    /// Forge has no backend for the compiler this build must use. Forge would
    /// silently swap in another rustc (it ignores `RUSTUP_TOOLCHAIN` and
    /// `rust-toolchain.toml` when it has no backend for them), so the build
    /// goes to mbx/cargo instead.
    Skip(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveToolchain {
    pub name: String,
    /// Chosen by the project or the caller (`rust-toolchain.toml`, a directory
    /// override, `RUSTUP_TOOLCHAIN`), not just the user's default.
    pub pinned: bool,
}

/// `target` is the explicit `--target` triple of the build, if any.
///
/// `min_rust` is the newest `rust-version` the workspace asks for.
pub fn plan_forge(
    forge_home: Option<&Path>,
    target: Option<&str>,
    min_rust: Option<Vec<u64>>,
) -> ForgePlan {
    let backends = forge_backends(forge_home);
    if backends.is_empty() {
        return ForgePlan::Skip("no Forge backend is installed (run `tach update rust`)".into());
    }
    if !has_rustup() {
        let version = rustc_version(None);
        return match version {
            Some(v) if backends.contains(&v) => ForgePlan::Use(None),
            _ => ForgePlan::Skip(format!(
                "Forge has no backend for this rustc (it has {})",
                backends.join(", ")
            )),
        };
    }
    let Some(active) = active_toolchain() else {
        // e.g. a pinned toolchain that is not installed yet: cargo's rustup
        // proxy installs it or explains why it cannot.
        return ForgePlan::Skip("rustup could not resolve this project's toolchain".into());
    };
    let version = rustc_version(Some(&active.name));
    choose_forge_toolchain(
        &active,
        version.as_deref(),
        &backends,
        &list_rustup_toolchains(),
        |tc| {
            min_rust.as_ref().is_none_or(|m| parse_version(tc) >= *m)
                && target.is_none_or(|t| toolchain_has_target(tc, t))
        },
    )
}

fn choose_forge_toolchain(
    active: &ActiveToolchain,
    active_version: Option<&str>,
    backends: &[String],
    installed: &[String],
    usable: impl Fn(&str) -> bool,
) -> ForgePlan {
    let name = active.name.as_str();
    if backends
        .iter()
        .any(|b| names_toolchain(name, b) || active_version == Some(b.as_str()))
    {
        return ForgePlan::Use(Some(name.to_string()));
    }
    let list = backends.join(", ");
    if active.pinned {
        return ForgePlan::Skip(format!(
            "this project uses {name}, which Forge has no backend for (it has {list})"
        ));
    }
    // A nightly/beta/custom default may be what the code needs: only a stable
    // default is exchanged for another stable.
    if !(name.starts_with("stable") || name.starts_with(|c: char| c.is_ascii_digit())) {
        return ForgePlan::Skip(format!(
            "your default toolchain {name} has no Forge backend (it has {list})"
        ));
    }
    let stable = backends.iter().filter(|b| !b.starts_with("nightly"));
    let mut unusable = false;
    for backend in stable {
        if installed.iter().any(|i| names_toolchain(i, backend)) {
            if usable(backend) {
                return ForgePlan::Use(Some(backend.clone()));
            }
            unusable = true;
        }
    }
    if unusable {
        return ForgePlan::Skip(
            "the installed Forge toolchain lacks this build's target or is older than the project's rust-version".to_string(),
        );
    }
    ForgePlan::Skip(format!(
        "no installed rustc has a Forge backend ({list}); `rustup toolchain install {} --profile minimal` gives it",
        backends[0]
    ))
}

/// Whether rustup toolchain `name` (`1.100.1-x86_64-unknown-linux-gnu`) is `version`.
pub fn names_toolchain(name: &str, version: &str) -> bool {
    name.strip_prefix(version)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('-'))
}

fn active_toolchain() -> Option<ActiveToolchain> {
    let out = Command::new("rustup")
        .args(["show", "active-toolchain"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    parse_active_toolchain(&String::from_utf8_lossy(&out.stdout))
}

fn parse_active_toolchain(output: &str) -> Option<ActiveToolchain> {
    let line = output.lines().find(|l| !l.trim().is_empty())?.trim();
    let (name, reason) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
    Some(ActiveToolchain {
        name: name.to_string(),
        pinned: reason.contains("overrid"),
    })
}

/// `1.100.1` from `rustc 1.100.1 (20ddd0171 2026-11-25)`.
fn rustc_version(toolchain: Option<&str>) -> Option<String> {
    let mut cmd = Command::new("rustc");
    cmd.arg("--version");
    if let Some(tc) = toolchain {
        cmd.env("RUSTUP_TOOLCHAIN", tc);
    }
    let out = cmd.output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    text.split_whitespace().nth(1).map(str::to_string)
}

fn toolchain_has_target(toolchain: &str, target: &str) -> bool {
    Command::new("rustup")
        .args(["target", "list", "--installed", "--toolchain", toolchain])
        .output()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .any(|l| l.trim() == target)
        })
        .unwrap_or(false)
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

fn env_names_tool(env_key: &str) -> bool {
    env::var(env_key).is_ok_and(|p| resolve_executable(Path::new(&p)).is_some())
}

fn discover_tool(env_key: &str, candidates: &[Option<PathBuf>]) -> Option<PathBuf> {
    if let Ok(p) = env::var(env_key) {
        let path = PathBuf::from(p);
        if let Some(found) = resolve_executable(&path) {
            return Some(found);
        }
    }
    for cand in candidates.iter().flatten() {
        if let Some(found) = resolve_executable(cand) {
            return Some(found);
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
    if let Some(found) = resolve_executable(&direct) {
        return Some(found);
    }
    let entries = fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let p = entry.path().join(binary);
        if let Some(found) = resolve_executable(&p) {
            return Some(found);
        }
    }
    None
}

fn home_join(rel: &str) -> Option<PathBuf> {
    env::var_os("HOME")
        .or_else(|| env::var_os("USERPROFILE"))
        .map(|h| PathBuf::from(h).join(rel))
}

pub fn find_in_path(binary: &str) -> Option<PathBuf> {
    let path_var = env::var_os("PATH")?;
    for dir in env::split_paths(&path_var) {
        let cand = dir.join(binary);
        if let Some(found) = resolve_executable(&cand) {
            return Some(found);
        }
    }
    None
}

/// Suffixes an executable may carry. Windows names them `bun.exe`, or
/// `tsc.cmd` beside an extensionless shell script that it cannot run.
const EXE_EXTENSIONS: &[&str] = if cfg!(windows) {
    &[".exe", ".cmd", ".bat", ""]
} else {
    &[""]
};

/// The file that runs when `path` is meant as a command, if there is one.
fn resolve_executable(path: &Path) -> Option<PathBuf> {
    resolve_with_extensions(path, EXE_EXTENSIONS)
}

fn resolve_with_extensions(path: &Path, extensions: &[&str]) -> Option<PathBuf> {
    extensions.iter().find_map(|ext| {
        let mut name = path.as_os_str().to_os_string();
        name.push(ext);
        let cand = PathBuf::from(name);
        is_executable(&cand).then_some(cand)
    })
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
        let strings = |v: &[&str]| -> Vec<String> { v.iter().map(|s| s.to_string()).collect() };
        assert_eq!(
            forge_backends(Some(&home)),
            strings(&["1.100.1", "1.100.0", "1.99.1", "nightly-2026-11-13"])
        );
        assert_eq!(forge_backends(None), Vec::<String>::new());
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn active(name: &str, pinned: bool) -> ActiveToolchain {
        ActiveToolchain {
            name: name.into(),
            pinned,
        }
    }

    #[test]
    fn parses_rustup_active_toolchain() {
        assert_eq!(
            parse_active_toolchain("1.98.0-aarch64-apple-darwin (default)\n"),
            Some(active("1.98.0-aarch64-apple-darwin", false))
        );
        for reason in [
            "(overridden by '/p/rust-toolchain.toml')",
            "(directory override for '/p')",
            "(environment override by RUSTUP_TOOLCHAIN)",
            "(overridden by environment variable RUSTUP_TOOLCHAIN)",
        ] {
            assert_eq!(
                parse_active_toolchain(&format!("1.98.0-x86_64-unknown-linux-gnu {reason}")),
                Some(active("1.98.0-x86_64-unknown-linux-gnu", true))
            );
        }
        assert_eq!(parse_active_toolchain(""), None);
    }

    #[test]
    fn forge_never_replaces_a_pinned_or_nightly_toolchain() {
        let v = |items: &[&str]| -> Vec<String> { items.iter().map(|s| s.to_string()).collect() };
        let backends = v(&["1.100.1", "1.99.1", "nightly-2026-11-13"]);
        let installed = v(&["1.98.0-x", "1.100.1-x"]);
        let pick = |a: ActiveToolchain, version: &str, usable: bool| {
            choose_forge_toolchain(&a, Some(version), &backends, &installed, |_| usable)
        };
        let is_skip = |p: ForgePlan| matches!(p, ForgePlan::Skip(_));

        assert!(is_skip(pick(active("1.98.0-x", true), "1.98.0", true)));
        assert!(is_skip(pick(active("nightly-x", false), "1.102.0-nightly", true)));
        // A stable default may be exchanged, unless the target is missing there.
        assert_eq!(
            pick(active("1.98.0-x", false), "1.98.0", true),
            ForgePlan::Use(Some("1.100.1".into()))
        );
        assert!(is_skip(pick(active("1.98.0-x", false), "1.98.0", false)));
        // The active toolchain is kept when it has a backend, also as `stable`.
        assert_eq!(
            pick(active("stable-x", true), "1.99.1", true),
            ForgePlan::Use(Some("stable-x".into()))
        );
        // Nothing suitable installed.
        assert!(is_skip(choose_forge_toolchain(
            &active("1.98.0-x", false),
            Some("1.98.0"),
            &backends,
            &v(&["1.98.0-x"]),
            |_| true
        )));
        assert!(!names_toolchain("1.100.10-x", "1.100.1"));
    }

    #[test]
    fn finds_windows_style_executables() {
        let dir = std::env::temp_dir().join(format!("tach-exe-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for f in ["bun.exe", "tsc.cmd", "tsc"] {
            let p = dir.join(f);
            std::fs::write(&p, "").unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
        }
        let exts = [".exe", ".cmd", ".bat", ""];
        let find = |n: &str| resolve_with_extensions(&dir.join(n), &exts);
        assert_eq!(find("bun"), Some(dir.join("bun.exe")));
        assert_eq!(find("bun.exe"), Some(dir.join("bun.exe")));
        assert_eq!(find("tsc"), Some(dir.join("tsc.cmd")));
        assert_eq!(find("none"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_bun_semver() {
        assert_eq!(parse_semver_major_minor("1.4.5"), Some((1, 4)));
        assert_eq!(parse_semver_major_minor("1.5.0"), Some((1, 5)));
        assert_eq!(parse_semver_major_minor("v2.0.1"), Some((2, 0)));
    }
}
