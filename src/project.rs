//! What a Cargo project asks of its compiler, read without running cargo.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::cache::find_workspace_root;
use crate::linker::{build_target, flags_source, is_host_target};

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

    let root = find_workspace_root(base);
    let mut needs_nightly = None;
    let mut files = Vec::new();
    collect_sources(&root, &mut files);
    for path in files {
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        let shown = || path.strip_prefix(&root).unwrap_or(&path).display().to_string();
        if path.extension().is_some_and(|e| e == "toml") {
            if manifest_denies_lints(&text) {
                return Some(format!("{} denies lints", shown()));
            }
        } else {
            if source_denies_lints(&text) {
                return Some(format!("{} denies lints", shown()));
            }
            if needs_nightly.is_none() && uses_feature_gate(&text) {
                needs_nightly = Some(shown());
            }
        }
    }

    let wanted = min_rust_version(&root);
    if needs_nightly.is_none() && wanted.is_none() {
        return None;
    }
    let version = rustc_version_in(base)?;
    if let Some(file) = needs_nightly
        && !version.contains("nightly")
        && !version.contains("dev")
    {
        return Some(format!("{file} uses #![feature] and rustc is {version}"));
    }
    wanted
        .filter(|w| *w > parse_version(&version))
        .map(|_| format!("the project needs a newer rustc than {version}"))
}

/// The highest `rust-version` any manifest of the workspace states.
pub fn min_rust_version(root: &Path) -> Option<Vec<u64>> {
    let mut files = Vec::new();
    collect_manifests(root, &mut files);
    files
        .iter()
        .filter_map(|p| fs::read_to_string(p).ok())
        .filter_map(|t| {
            toml_value(&t, "package", "rust-version")
                .or_else(|| toml_value(&t, "workspace.package", "rust-version"))
        })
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

fn collect_manifests(root: &Path, out: &mut Vec<PathBuf>) {
    walk(root, &mut |p| {
        if p.file_name().is_some_and(|n| n == "Cargo.toml") {
            out.push(p);
        }
    });
}

fn collect_sources(root: &Path, out: &mut Vec<PathBuf>) {
    walk(root, &mut |p| {
        if p.extension().is_some_and(|e| e == "rs") || p.file_name().is_some_and(|n| n == "Cargo.toml")
        {
            out.push(p);
        }
    });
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
                || matches!(name.as_str(), "target" | "node_modules" | "vendor")
                || (is_package && matches!(name.as_str(), "tests" | "benches" | "examples"));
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
    fn compares_versions() {
        assert!(parse_version("1.101") > parse_version("1.100.1"));
        assert_eq!(parse_version("1.85"), parse_version("1.85.0"));
        assert_eq!(parse_version("1.102.0-nightly"), [1, 102, 0]);
    }
}
