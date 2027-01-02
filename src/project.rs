//! What a Cargo project asks of its compiler, read without running cargo.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::cache::{find_workspace_root, real_path};
use crate::linker::{build_target, cargo_config_files, flags_source, is_host_target};

/// Why Blaze's answer could differ from `cargo check` here. Blaze checks types
/// and borrows for the host with its own settings: it runs no rustc lints and
/// reads no rustflags, so a clean result would hide errors cargo reports.
pub fn blaze_mismatch(base: &Path) -> Option<String> {
    if env::var("RUSTFLAGS").is_ok_and(|v| !v.trim().is_empty()) {
        return Some("RUSTFLAGS is set".into());
    }
    if let Some(source) = flags_source(base) {
        return Some(format!("custom compiler settings ({source})"));
    }
    if let Some(t) = build_target(&[], base).filter(|t| !is_host_target(t)) {
        return Some(format!("the build target is {t}"));
    }

    let denies_warnings = env::var("CARGO_BUILD_WARNINGS").is_ok_and(|v| v == "deny")
        || cargo_config_files(base)
            .iter()
            .filter_map(|p| fs::read_to_string(p).ok())
            .any(|t| toml_value(&t, "build", "warnings").as_deref() == Some("deny"));
    if denies_warnings {
        return Some("cargo is configured to deny warnings".into());
    }

    let root = find_workspace_root(base);
    let files = workspace_files(&root, true);
    let found = scan(&files);
    let shown = |p: &Path| p.strip_prefix(&root).unwrap_or(p).display().to_string();
    if let Some(p) = &found.denies_lints {
        return Some(format!("{} denies lints", shown(p)));
    }
    let wanted = min_rust_version(&root);
    if found.feature_gate.is_none() && wanted.is_none() {
        return None;
    }
    let version = rustc_version_in(base)?;
    if let Some(p) = &found.feature_gate
        && !version.contains("nightly")
        && !version.contains("dev")
    {
        return Some(format!("{} uses #![feature] and rustc is {version}", shown(p)));
    }
    wanted
        .filter(|w| *w > parse_version(&version))
        .map(|_| format!("the project needs a newer rustc than {version}"))
}

#[derive(Default)]
struct Findings {
    denies_lints: Option<PathBuf>,
    feature_gate: Option<PathBuf>,
}

/// Read the files on all cores: this runs before every check.
fn scan(files: &[PathBuf]) -> Findings {
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get());
    let chunk = files.len().div_ceil(workers).max(64);
    std::thread::scope(|scope| {
        let handles: Vec<_> = files
            .chunks(chunk)
            .map(|part| scope.spawn(|| scan_part(part)))
            .collect();
        handles
            .into_iter()
            .filter_map(|h| h.join().ok())
            .fold(Findings::default(), |all, f| Findings {
                denies_lints: all.denies_lints.or(f.denies_lints),
                feature_gate: all.feature_gate.or(f.feature_gate),
            })
    })
}

fn scan_part(files: &[PathBuf]) -> Findings {
    let mut found = Findings::default();
    for path in files {
        let Ok(text) = fs::read_to_string(path) else {
            continue;
        };
        let manifest = path.extension().is_some_and(|e| e == "toml");
        if (manifest && manifest_denies_lints(&text)) || (!manifest && source_denies_lints(&text)) {
            found.denies_lints = Some(path.clone());
            break;
        }
        if !manifest && found.feature_gate.is_none() && uses_feature_gate(&text) {
            found.feature_gate = Some(path.clone());
        }
    }
    found
}

/// The highest `rust-version` any manifest of the workspace states.
pub fn min_rust_version(root: &Path) -> Option<Vec<u64>> {
    workspace_files(root, false)
        .iter()
        .filter_map(|p| fs::read_to_string(p).ok())
        .flat_map(|t| {
            ["package", "workspace.package"].map(|table| toml_value(&t, table, "rust-version"))
        })
        .flatten()
        .map(|v| parse_version(&v))
        .max()
}

/// `[1, 100, 1]` from `1.100.1`; missing parts are zero.
pub fn parse_version(s: &str) -> Vec<u64> {
    let mut parts: Vec<u64> = s
        .split(['-', '+'])
        .next()
        .unwrap_or("")
        .split('.')
        .map(|p| p.trim().parse().unwrap_or(0))
        .collect();
    parts.resize(3, 0);
    parts
}

fn rustc_version_in(dir: &Path) -> Option<String> {
    let out = Command::new("rustc")
        .arg("--version")
        .current_dir(dir)
        .output()
        .ok()?;
    String::from_utf8_lossy(&out.stdout)
        .split_whitespace()
        .nth(1)
        .map(str::to_string)
}

/// Whether the project itself chooses how much debug info dev builds carry.
pub fn sets_dev_debug(cwd: &Path) -> bool {
    let manifests = cwd.ancestors().map(|d| d.join("Cargo.toml"));
    manifests
        .chain(crate::linker::cargo_config_files(cwd))
        .filter_map(|p| fs::read_to_string(p).ok())
        .any(|t| toml_value(&t, "profile.dev", "debug").is_some())
}

/// The raw value (unquoted) of `key` in `[section]`, also written as the
/// dotted `section.key` or `key` of a parent table.
pub fn toml_value(contents: &str, section: &str, key: &str) -> Option<String> {
    let wanted = format!("{section}.{key}");
    let mut table = String::new();
    for raw in contents.lines() {
        let line = strip_toml_comment(raw).trim();
        if line.starts_with('[') {
            table = line.trim_matches(['[', ']']).replace([' ', '"', '\''], "");
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let k = k.trim();
        let full = if table.is_empty() {
            k.to_string()
        } else {
            format!("{table}.{k}")
        };
        let v = v.trim();
        if full == wanted {
            // `rust-version = { workspace = true }` names no value itself.
            if v.starts_with('{') {
                continue;
            }
            let v = v.trim_matches(['"', '\'']).trim();
            return (!v.is_empty()).then(|| v.to_string());
        }
        // `dev = { debug = 1 }` under `[profile]`
        if full == section
            && let Some(inner) = v.strip_prefix('{')
        {
            let found = inner.trim_end_matches('}').split(',').find_map(|pair| {
                let (k, v) = pair.split_once('=')?;
                (k.trim() == key).then(|| v.trim().trim_matches(['"', '\'']).to_string())
            });
            if found.is_some() {
                return found;
            }
        }
    }
    None
}

fn strip_toml_comment(line: &str) -> &str {
    let mut quote = None;
    for (i, c) in line.char_indices() {
        match (quote, c) {
            (None, '#') => return &line[..i],
            (None, '"' | '\'') => quote = Some(c),
            (Some(q), c) if q == c => quote = None,
            _ => {}
        }
    }
    line
}

/// `deny`/`forbid` levels inside a `[lints...]` or `[workspace.lints...]` table.
fn manifest_denies_lints(text: &str) -> bool {
    let mut in_lints = false;
    text.lines().any(|raw| {
        let line = strip_toml_comment(raw).trim();
        if line.starts_with('[') {
            let table = line.trim_matches(['[', ']']).trim();
            in_lints = ["lints", "workspace.lints"]
                .iter()
                .any(|t| table == *t || table.strip_prefix(t).is_some_and(|r| r.starts_with('.')));
        }
        (in_lints || line.starts_with("lints.") || line.starts_with("workspace.lints."))
            && (line.contains("deny") || line.contains("forbid"))
    })
}

fn source_denies_lints(text: &str) -> bool {
    // Also a line of a multi-line `#![cfg_attr(..., deny(...))]`.
    text.lines().map(str::trim_start).any(|l| {
        ((l.starts_with("#[") || l.starts_with("#!["))
            && (l.contains("deny(") || l.contains("forbid(")))
            || l.starts_with("deny(")
            || l.starts_with("forbid(")
    })
}

fn uses_feature_gate(text: &str) -> bool {
    text.lines()
        .any(|l| l.trim_start().starts_with("#![feature("))
}

/// The manifests (and sources) of a workspace and of the local packages its
/// manifests name by `path`, which may lie outside it.
fn workspace_files(root: &Path, sources: bool) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut roots = vec![real_path(root)];
    let mut next = 0;
    while next < roots.len() {
        let first_new = files.len();
        walk(&roots[next].clone(), &mut |p| {
            if p.file_name().is_some_and(|n| n == "Cargo.toml")
                || (sources && p.extension().is_some_and(|e| e == "rs"))
            {
                files.push(p);
            }
        });
        for manifest in files[first_new..].iter().filter(|p| p.ends_with("Cargo.toml")) {
            let text = fs::read_to_string(manifest).unwrap_or_default();
            for dep in path_dependencies(&text) {
                let dir = real_path(&manifest.with_file_name("").join(dep));
                if dir.join("Cargo.toml").is_file() && !roots.iter().any(|r| dir.starts_with(r)) {
                    roots.push(dir);
                }
            }
        }
        next += 1;
    }
    files
}

/// Values of `path = "..."` in a manifest that lead out of its directory.
fn path_dependencies(manifest: &str) -> Vec<&str> {
    manifest
        .lines()
        .map(strip_toml_comment)
        .flat_map(|l| l.split([',', '{']))
        .filter_map(|pair| {
            let (key, val) = pair.split_once('=')?;
            let key = key.trim();
            (key == "path" || key.ends_with(".path"))
                .then(|| val.trim().trim_end_matches('}').trim().trim_matches(['"', '\'']))
        })
        .filter(|p| p.starts_with("..") || Path::new(p).is_absolute())
        .collect()
}

/// Files of a workspace that `cargo check` may read: not build output, hidden
/// or vendored directories, nor a package's own tests, benches and examples.
fn walk(dir: &Path, visit: &mut impl FnMut(PathBuf)) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let is_package = dir.join("Cargo.toml").is_file();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        // `file_type` does not follow symlinks, so a cycle cannot trap us.
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_file() {
            visit(entry.path());
        } else if kind.is_dir() {
            let skip = name.starts_with('.')
                || name == "node_modules"
                || (is_package
                    && matches!(
                        name.as_str(),
                        "target" | "vendor" | "tests" | "benches" | "examples"
                    ));
            if !skip {
                walk(&entry.path(), visit);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_values_from_tables_and_dotted_keys() {
        for t in [
            "[profile.dev]\ndebug = 1 # note",
            "profile.dev.debug = 1",
            "[profile]\ndev = { opt-level = 1, debug = 1 }",
            "[profile]\ndev.debug = 1",
        ] {
            assert_eq!(toml_value(t, "profile.dev", "debug").as_deref(), Some("1"), "{t}");
        }
        assert_eq!(toml_value("[profile.release]\ndebug = 1", "profile.dev", "debug"), None);
        assert_eq!(toml_value("[profile.dev]\n# debug = 1", "profile.dev", "debug"), None);
        assert_eq!(
            toml_value("[package]\nrust-version = \"1.85\"", "package", "rust-version").as_deref(),
            Some("1.85")
        );
    }

    #[test]
    fn notices_denied_lints_and_feature_gates() {
        assert!(manifest_denies_lints("[lints.rust]\nunsafe_code = \"forbid\""));
        assert!(manifest_denies_lints(
            "[workspace.lints.clippy]\nall = { level = \"deny\", priority = -1 }"
        ));
        assert!(!manifest_denies_lints("[lints.rust]\nunused = \"warn\" # not deny"));
        assert!(!manifest_denies_lints("[dependencies]\ncargo-deny = \"1\""));
        assert!(source_denies_lints("#![forbid(unsafe_code)]"));
        assert!(source_denies_lints("#![cfg_attr(\n    not(test),\n    deny(warnings)\n)]"));
        assert!(!source_denies_lints("// #![deny(warnings)]\nfn deny() {}"));
        assert!(uses_feature_gate("#![feature(let_chains)]"));
    }

    #[test]
    fn follows_path_dependencies_and_reads_every_module() {
        let dir = env::temp_dir().join(format!("tach-project-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let write = |rel: &str, text: &str| {
            let p = dir.join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, text).unwrap();
        };
        write(
            "app/Cargo.toml",
            "[package]\nrust-version = { workspace = true }\n[workspace.package]\nrust-version = \"1.90\"\n[dependencies]\ndep = { path = \"../dep\", version = \"1\" }\n",
        );
        write("app/src/target/mod.rs", "");
        write("app/target/debug/gen.rs", "");
        write("dep/Cargo.toml", "[package]\n[dependencies.app]\npath = \"../app\"\n");
        write("dep/src/lib.rs", "#![deny(warnings)]");
        let names: Vec<String> = workspace_files(&dir.join("app"), true)
            .iter()
            .map(|p| p.strip_prefix(real_path(&dir)).unwrap().to_string_lossy().replace('\\', "/"))
            .collect();
        for wanted in ["app/src/target/mod.rs", "dep/Cargo.toml", "dep/src/lib.rs"] {
            assert!(names.iter().any(|n| n == wanted), "{wanted}: {names:?}");
        }
        assert!(!names.iter().any(|n| n.contains("gen.rs")));
        assert!(scan(&workspace_files(&dir.join("app"), true)).denies_lints.is_some());
        assert_eq!(min_rust_version(&dir.join("app")), Some(vec![1, 90, 0]));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn compares_versions() {
        assert!(parse_version("1.101") > parse_version("1.100.1"));
        assert_eq!(parse_version("1.85"), parse_version("1.85.0"));
        assert_eq!(parse_version("1.102.0-nightly"), [1, 102, 0]);
    }
}
