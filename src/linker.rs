use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::cache::find_workspace_root;
use crate::project::toml_value;
use crate::router::{flag_value, tool_args};
use crate::tools::find_tools_root_opt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FastLinker {
    pub name: &'static str,
    pub path: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkerInjection {
    pub rustflags_addition: String,
    pub extra_path_dir: Option<PathBuf>,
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

/// Returns true if `RUSTFLAGS` already configures a custom linker.
pub fn has_custom_linker_flags(existing: Option<&str>) -> bool {
    let cur = existing.unwrap_or("").trim();
    cur.contains("-fuse-ld=")
        || cur.contains("linker=")
        || cur.contains("--ld-path=")
        || cur.contains("-C link-arg=-B")
        || cur.contains("-Clink-arg=-B")
}

/// Build the `RUSTFLAGS` fragment for a detected fast linker.
///
/// GCC < 16 rejects `-fuse-ld=wild`, so Wild is invoked via:
/// - `-C linker=clang -C link-arg=--ld-path=<wild>` when `clang` is available, or
/// - `-C link-arg=-B<shim_dir>` (a directory containing `ld -> <wild>`) for GCC.
pub fn build_linker_injection(
    linker: &FastLinker,
    has_clang: bool,
    wild_shim_dir: Option<&Path>,
) -> Option<LinkerInjection> {
    if linker.name == "wild" {
        if has_clang {
            let path_str = linker.path.to_string_lossy();
            let (ld_arg, extra_dir) = if path_str.contains(char::is_whitespace) {
                (
                    "--ld-path=wild".to_string(),
                    linker.path.parent().map(Path::to_path_buf),
                )
            } else {
                (format!("--ld-path={path_str}"), None)
            };
            return Some(LinkerInjection {
                rustflags_addition: format!("-C linker=clang -C link-arg={ld_arg}"),
                extra_path_dir: extra_dir,
            });
        }

        let shim = wild_shim_dir?;
        let shim_str = shim.to_string_lossy();
        if shim_str.contains(char::is_whitespace) {
            return None;
        }
        return Some(LinkerInjection {
            rustflags_addition: format!("-C link-arg=-B{shim_str}"),
            extra_path_dir: None,
        });
    }

    Some(LinkerInjection {
        rustflags_addition: format!("-C link-arg=-fuse-ld={}", linker.name),
        extra_path_dir: linker.path.parent().map(Path::to_path_buf),
    })
}

/// Merge a linker `RUSTFLAGS` addition without clobbering user linker settings.
pub fn merge_linker_rustflags(existing: Option<&str>, addition: &str) -> Option<String> {
    if has_custom_linker_flags(existing) {
        return None;
    }
    let cur = existing.unwrap_or("").trim();
    if cur.is_empty() {
        Some(addition.to_string())
    } else {
        Some(format!("{cur} {addition}"))
    }
}

/// Records the linker marker in a target directory once the command finishes,
/// so a fresh target dir that did not exist before the first run still gets
/// marked (and does not trigger a false rebuild warning on the second run).
pub struct LinkerTargetMarker {
    target: PathBuf,
    linker: &'static str,
    written: bool,
}

impl Drop for LinkerTargetMarker {
    fn drop(&mut self) {
        if !self.written && self.target.is_dir() {
            let _ = fs::write(
                self.target.join(".tach-linker"),
                format!("{}\n", self.linker),
            );
        }
    }
}

#[must_use]
pub fn apply_fast_linker(cmd: &mut Command) -> Option<LinkerTargetMarker> {
    let linker = detect_fast_linker()?;
    let existing = env::var("RUSTFLAGS").ok();
    if has_custom_linker_flags(existing.as_deref()) {
        return None;
    }

    if let Some(source) = project_linker_settings(cmd) {
        eprintln!("[tach] fast linker off: it would override {source}");
        return None;
    }

    let has_clang = find_on_path("clang").is_some();
    let wild_shim = if linker.name == "wild" && !has_clang {
        ensure_wild_ld_shim(&linker.path)
    } else {
        None
    };

    let inj = build_linker_injection(&linker, has_clang, wild_shim.as_deref())?;

    let merged = merge_linker_rustflags(existing.as_deref(), &inj.rustflags_addition)?;
    let guard = note_shared_target(cmd, linker.name);
    cmd.env("RUSTFLAGS", merged);
    if let Some(dir) = inj.extra_path_dir {
        prepend_to_path(cmd, &dir);
    }
    guard
}

/// The linker is injected through `RUSTFLAGS`, which makes cargo ignore every
/// `rustflags` setting of `.cargo/config.toml` and its environment forms, and
/// applies to cross targets too. Returns what would be lost, if anything: the
/// project's own settings always win over a faster link.
fn project_linker_settings(cmd: &Command) -> Option<String> {
    let args: Vec<String> = cmd
        .get_args()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    if tool_args(&args)
        .iter()
        .any(|a| a == "--config" || a.starts_with("--config="))
    {
        return Some("settings passed with --config".to_string());
    }
    let cwd = env::current_dir().ok()?;
    flags_source(&cwd).or_else(|| {
        build_target(&args, &cwd)
            .filter(|t| !is_host_target(t))
            .map(|t| format!("the linker of target {t}"))
    })
}

/// Where rustflags or a linker are set for builds in `dir`, apart from the
/// plain `RUSTFLAGS` variable.
pub fn flags_source(dir: &Path) -> Option<String> {
    for (key, val) in env::vars_os() {
        let key = key.to_string_lossy();
        if !val.is_empty() && is_cargo_flags_env(&key) {
            return Some(key.into_owned());
        }
    }
    cargo_config_files(dir)
        .into_iter()
        .find(|p| fs::read_to_string(p).is_ok_and(|c| config_sets_linker_or_flags(&c)))
        .map(|p| format!("the rustflags/linker settings in {}", p.display()))
}

/// The target triple a build is for when one is chosen: `--target`, then
/// `CARGO_BUILD_TARGET`, then `build.target` of the cargo config.
pub fn build_target(args: &[String], dir: &Path) -> Option<String> {
    flag_value(args, "--target")
        .map(str::to_string)
        .or_else(|| env::var("CARGO_BUILD_TARGET").ok().filter(|t| !t.is_empty()))
        .or_else(|| {
            cargo_config_files(dir)
                .iter()
                .filter_map(|p| fs::read_to_string(p).ok())
                .find_map(|c| toml_value(&c, "build", "target"))
        })
}

fn is_cargo_flags_env(key: &str) -> bool {
    matches!(key, "CARGO_ENCODED_RUSTFLAGS" | "CARGO_BUILD_RUSTFLAGS")
        || (key.starts_with("CARGO_TARGET_")
            && (key.ends_with("_RUSTFLAGS") || key.ends_with("_LINKER")))
}

pub fn is_host_target(target: &str) -> bool {
    let suffix = if cfg!(target_os = "macos") {
        "apple-darwin"
    } else if cfg!(windows) {
        "pc-windows-msvc"
    } else {
        "unknown-linux-gnu"
    };
    target == format!("{}-{suffix}", env::consts::ARCH)
}

/// Whether a cargo config names `rustflags` or a `linker` as a key, or pulls
/// in another file that might. Deliberately broad: a false match only costs
/// link time, a missed one changes what is built.
fn config_sets_linker_or_flags(contents: &str) -> bool {
    contents.lines().any(|raw| {
        let line = raw.split('#').next().unwrap_or("");
        line.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
            .any(|word| matches!(word, "rustflags" | "linker" | "include"))
    })
}

/// The config files cargo reads for a build started in `start`, nearest first,
/// the one in `CARGO_HOME` last.
pub fn cargo_config_files(start: &Path) -> Vec<PathBuf> {
    let start = start.canonicalize().unwrap_or_else(|_| start.to_path_buf());
    let mut dirs: Vec<PathBuf> = start.ancestors().map(|d| d.join(".cargo")).collect();
    let home = env::var_os("CARGO_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| env::home_dir().map(|h| h.join(".cargo")));
    if let Some(home) = home
        && !dirs.contains(&home)
    {
        dirs.push(home);
    }
    dirs.iter()
        .flat_map(|d| [d.join("config"), d.join("config.toml")])
        .filter(|p| p.is_file())
        .collect()
}

/// The fast linker rides on `RUSTFLAGS`, which cargo folds into every
/// unit's fingerprint: a target directory with artifacts built without it
/// is rebuilt whole, once, and again whole when the caller goes back to
/// plain cargo. Say so the first time a directory sees a linker through
/// `tach` (a marker beside the artifacts remembers), since nothing else
/// announces a rebuild that is nobody's mistake.
fn note_shared_target(cmd: &Command, linker: &'static str) -> Option<LinkerTargetMarker> {
    let target = target_dir(cmd)?;
    Some(note_target_dir(&target, linker))
}

fn note_target_dir(target: &Path, linker: &'static str) -> LinkerTargetMarker {
    let has_artifacts = ["debug", "release"].iter().any(|d| target.join(d).is_dir());
    let marker = target.join(".tach-linker");
    let previous = fs::read_to_string(&marker).ok();
    let matches = previous.as_deref().map(str::trim) == Some(linker);
    if !matches && has_artifacts {
        eprintln!(
            "[tach] note: the {linker} linker rides on RUSTFLAGS, so {} is rebuilt whole once (and again if you go back to plain cargo on it); TACH_LINKER=default keeps cargo's linker",
            target.display()
        );
    }
    let written = if matches {
        true
    } else if target.is_dir() {
        fs::write(&marker, format!("{linker}\n")).is_ok()
    } else {
        false
    };
    LinkerTargetMarker {
        target: target.to_path_buf(),
        linker,
        written,
    }
}

/// The target directory a cargo command will build into: `--target-dir`
/// on the command line, else `CARGO_TARGET_DIR`, else `.cargo/config(.toml)`
/// `build.target-dir`, else `<workspace>/target` when running cargo/forge
/// directly (not `mbx`, which manages its own cache target dir).
fn target_dir(cmd: &Command) -> Option<PathBuf> {
    let args: Vec<String> = cmd
        .get_args()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    if let Some(p) = flag_value(&args, "--target-dir")
        && !p.trim().is_empty()
    {
        return Some(PathBuf::from(p.trim()));
    }
    if let Ok(p) = env::var("CARGO_TARGET_DIR")
        && !p.trim().is_empty()
    {
        return Some(PathBuf::from(p.trim()));
    }
    let cwd = env::current_dir().ok()?;
    if let Some(p) = cargo_config_target_dir(&cwd) {
        return Some(p);
    }
    let prog = Path::new(cmd.get_program())
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    if prog == "mbx" {
        return None;
    }
    let ws = find_workspace_root(&cwd);
    if ws.join("Cargo.toml").is_file() {
        return Some(ws.join("target"));
    }
    None
}

/// `[build] target-dir` of the nearest cargo config that sets it.
pub fn cargo_config_target_dir(start: &Path) -> Option<PathBuf> {
    cargo_config_files(start).into_iter().find_map(|p| {
        let raw = toml_value(&fs::read_to_string(&p).ok()?, "build", "target-dir")?;
        // Relative to the directory that holds `.cargo`.
        Some(p.parent()?.parent()?.join(raw))
    })
}

/// Apply fast linker flags directly to a `clang`/`gcc` invocation (`tach build` on C/C++).
/// `args` are the caller's own: nothing is added when they do not link, or
/// already choose a linker or target.
pub fn apply_fast_linker_cc(cmd: &mut Command, compiler: &Path, args: &[String]) {
    if !wants_fast_linker(args) {
        return;
    }
    let Some(linker) = detect_fast_linker() else {
        return;
    };

    let comp_name = compiler
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let is_clang = comp_name.contains("clang");

    if linker.name == "wild" {
        if is_clang {
            cmd.arg(format!("--ld-path={}", linker.path.display()));
        } else if let Some(shim) = ensure_wild_ld_shim(&linker.path) {
            cmd.arg(format!("-B{}", shim.display()));
        }
        return;
    }

    cmd.arg(format!("-fuse-ld={}", linker.name));
    if let Some(dir) = linker.path.parent() {
        prepend_to_path(cmd, dir);
    }
}

fn wants_fast_linker(args: &[String]) -> bool {
    !args.iter().any(|a| {
        matches!(
            a.as_str(),
            "-c" | "-S" | "-E" | "-M" | "-MM" | "-fsyntax-only" | "-r" | "-target"
        ) || ["-fuse-ld", "--ld-path", "-B", "--target"]
            .iter()
            .any(|p| a.starts_with(p))
    })
}

fn prepend_to_path(cmd: &mut Command, dir: &Path) {
    let mut paths = vec![dir.to_path_buf()];
    if let Some(cur_path) = env::var_os("PATH") {
        paths.extend(env::split_paths(&cur_path));
    }
    if let Ok(joined) = env::join_paths(paths) {
        cmd.env("PATH", joined);
    }
}

/// Create (or refresh) a directory containing `ld -> <wild_path>` so GCC can
/// invoke Wild via `-B<dir>` without needing GCC 16+'s `-fuse-ld=wild`.
#[cfg(unix)]
fn ensure_wild_ld_shim(wild_path: &Path) -> Option<PathBuf> {
    use std::os::unix::fs::symlink;

    let base = env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .unwrap_or_else(env::temp_dir);

    let mut shim_dir = base.join("tach").join("wild-ld");
    if shim_dir.to_string_lossy().contains(char::is_whitespace) {
        shim_dir = env::temp_dir().join("tach-wild-ld");
    }

    fs::create_dir_all(&shim_dir).ok()?;
    let target = wild_path
        .canonicalize()
        .unwrap_or_else(|_| wild_path.to_path_buf());
    let link = shim_dir.join("ld");

    if fs::read_link(&link).ok().as_deref() != Some(target.as_path()) {
        let _ = fs::remove_file(&link);
        symlink(&target, &link).ok()?;
    }

    Some(shim_dir)
}

#[cfg(not(unix))]
fn ensure_wild_ld_shim(_wild_path: &Path) -> Option<PathBuf> {
    None
}

pub fn find_linker_binary(name: &str, tools_root: Option<&Path>) -> Option<PathBuf> {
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
    fn finds_the_target_dir_on_the_command_line() {
        let dir = |args: &[&str]| target_dir(Command::new("mbx").args(args));
        assert_eq!(
            dir(&["test", "--locked", "--target-dir", "/tmp/t", "-p", "x"]),
            Some(PathBuf::from("/tmp/t"))
        );
        assert_eq!(
            dir(&["build", "--target-dir=/tmp/u"]),
            Some(PathBuf::from("/tmp/u"))
        );
        // Arguments after `--` belong to the test/binary, not cargo.
        assert_ne!(
            dir(&["test", "--", "--target-dir", "/tmp/not-cargo"]),
            Some(PathBuf::from("/tmp/not-cargo"))
        );
    }

    #[test]
    fn leaves_cc_commands_that_choose_their_own_linker() {
        let v = |items: &[&str]| -> Vec<String> { items.iter().map(|s| s.to_string()).collect() };
        assert!(wants_fast_linker(&v(&["a.c", "-o", "a"])));
        for args in [["-c", "a.c"], ["-fuse-ld=lld", "a.c"], ["--target=riscv64", "a.c"]] {
            assert!(!wants_fast_linker(&v(&args)), "{args:?}");
        }
    }

    #[test]
    fn recognises_project_rustflags_and_linkers() {
        for cfg in [
            "[build]\nrustflags = [\"--cfg\", \"tokio_unstable\"]",
            "[target.'cfg(unix)']\nrustflags = \"-C target-cpu=native\"",
            "[target.x86_64-unknown-linux-gnu]\nlinker = \"clang\"",
            "target.x86_64-unknown-linux-gnu.linker = \"clang\"",
            "include = [\"other.toml\"]",
        ] {
            assert!(config_sets_linker_or_flags(cfg), "{cfg}");
        }
        for cfg in [
            "# rustflags = []\n[net]\noffline = true",
            "[build]\nrustdocflags = []\ntarget-dir = \"t\"",
        ] {
            assert!(!config_sets_linker_or_flags(cfg), "{cfg}");
        }
        assert!(is_cargo_flags_env("CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER"));
        assert!(!is_cargo_flags_env("CARGO_TARGET_DIR"));
        assert!(!is_host_target("wasm32-unknown-unknown"));
    }

    #[test]
    fn fresh_target_dir_gets_marked_after_creation() {
        let dir = std::env::temp_dir().join(format!("tach-linker-mark-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let target = dir.join("target");

        // Run 1: target dir does not exist yet; guard does not mkdir it,
        // then writes the marker on drop once cargo creates it.
        {
            let _guard = note_target_dir(&target, "wild");
            assert!(!target.exists());
            fs::create_dir_all(target.join("debug")).unwrap();
        }
        assert_eq!(
            fs::read_to_string(target.join(".tach-linker")).unwrap().trim(),
            "wild"
        );

        // If cargo never creates the target dir (e.g., `cargo metadata`), drop leaves it absent.
        let unused = dir.join("unused");
        {
            let _guard = note_target_dir(&unused, "wild");
        }
        assert!(!unused.exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn builds_wild_flags_for_clang_and_gcc() {
        let wild = FastLinker {
            name: "wild",
            path: PathBuf::from("/opt/tools/wild/wild"),
        };

        let with_clang = build_linker_injection(&wild, true, None).unwrap();
        assert_eq!(
            with_clang.rustflags_addition,
            "-C linker=clang -C link-arg=--ld-path=/opt/tools/wild/wild"
        );
        assert_eq!(with_clang.extra_path_dir, None);

        let with_gcc =
            build_linker_injection(&wild, false, Some(Path::new("/tmp/tach-wild-ld"))).unwrap();
        assert_eq!(
            with_gcc.rustflags_addition,
            "-C link-arg=-B/tmp/tach-wild-ld"
        );
        assert_eq!(with_gcc.extra_path_dir, None);
    }

    #[test]
    fn builds_mold_flags_with_fuse_ld() {
        let mold = FastLinker {
            name: "mold",
            path: PathBuf::from("/opt/mold/bin/mold"),
        };
        let inj = build_linker_injection(&mold, false, None).unwrap();
        assert_eq!(inj.rustflags_addition, "-C link-arg=-fuse-ld=mold");
        assert_eq!(inj.extra_path_dir, Some(PathBuf::from("/opt/mold/bin")));
    }

    #[test]
    fn merges_rustflags_without_clobbering_custom_linker() {
        assert_eq!(
            merge_linker_rustflags(None, "-C link-arg=-fuse-ld=mold").as_deref(),
            Some("-C link-arg=-fuse-ld=mold")
        );
        assert_eq!(
            merge_linker_rustflags(Some("-C target-cpu=native"), "-C link-arg=-fuse-ld=mold")
                .as_deref(),
            Some("-C target-cpu=native -C link-arg=-fuse-ld=mold")
        );
        assert_eq!(
            merge_linker_rustflags(Some("-C link-arg=-fuse-ld=lld"), "-C link-arg=-fuse-ld=mold"),
            None
        );
        assert_eq!(
            merge_linker_rustflags(
                Some("-C linker=clang -C link-arg=--ld-path=wild"),
                "-C link-arg=-fuse-ld=mold"
            ),
            None
        );
        assert_eq!(
            merge_linker_rustflags(Some("-C link-arg=-B/tmp/ld"), "-C link-arg=-fuse-ld=mold"),
            None
        );
    }
}
