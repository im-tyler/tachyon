//! Compares installed tools with the versions `tach` pins and, when asked to
//! go online, with the newest upstream releases.

use std::env;
use std::path::PathBuf;

use crate::linker::find_linker_binary;
use crate::pins::lookup_pin;
use crate::tools::{ToolPaths, find_tools_root_opt, tool_version};
use crate::update::{fetch_latest_tag, installed_tag};

const TACH_REPO: &str = "im-tyler/tachyon";

struct Installed {
    tool: &'static str,
    scope: &'static str,
    path: PathBuf,
    /// `None` when neither the tool nor our install record says.
    version: Option<String>,
    /// Installed by `tach update`, which can therefore replace it.
    ours: bool,
}

/// The "Updates" part of `tach doctor`.
pub fn print_report(paths: &ToolPaths, online: bool) {
    let tools = installed(paths);
    println!("\nUpdates:");
    let mut notes = Vec::new();
    for t in &tools {
        let Some(pin) = lookup_pin(t.tool, env::consts::OS, env::consts::ARCH) else {
            continue;
        };
        notes.extend(pin_note(t, pin.tag));
    }
    let behind = !notes.is_empty();
    for note in notes {
        println!("  [old]  {note}");
    }
    if !behind {
        println!("  [ok]   installed tools are at least the versions tach {} expects", env!("CARGO_PKG_VERSION"));
    }
    if online {
        print_upstream(&tools);
    } else {
        println!("  [hint] `tach doctor --online` also looks for newer releases");
    }
}

fn installed(paths: &ToolPaths) -> Vec<Installed> {
    let root = find_tools_root_opt();
    let linker = |name: &str| {
        cfg!(target_os = "linux")
            .then(|| find_linker_binary(name, root.as_deref()))
            .flatten()
    };
    [
        ("blaze", "rust", paths.blaze.clone()),
        ("mbx", "rust", paths.mbx.clone()),
        ("forge", "rust", paths.forge.clone()),
        ("wild", "rust", linker("wild")),
        ("mold", "rust", linker("mold")),
        ("ftl-ts", "ts", paths.ftl_ts.clone()),
        ("ftlc", "cpp", paths.ftlc.clone()),
    ]
    .into_iter()
    .filter_map(|(tool, scope, path)| {
        let path = path?;
        let ours = root.as_ref().is_some_and(|r| path.starts_with(r));
        // ftl-ts reports its own numbering, not that of its release.
        let version = if tool == "ftl-ts" {
            installed_tag(&path).filter(|_| ours)
        } else {
            find_version(&tool_version(&path))
        };
        Some(Installed {
            tool,
            scope,
            path,
            version,
            ours,
        })
    })
    .collect()
}

fn pin_note(t: &Installed, pinned: &str) -> Option<String> {
    let Some(version) = &t.version else {
        return t.ours.then(|| {
            format!(
                "{}: installed version unknown, {} expected -> `tach update {}`",
                t.tool,
                plain(pinned),
                t.scope
            )
        });
    };
    if !is_older(version, pinned) {
        return None;
    }
    let versions = format!("{} {} -> {}", t.tool, plain(version), plain(pinned));
    Some(if t.ours {
        format!("{versions}: run `tach update {}`", t.scope)
    } else {
        format!(
            "{versions}: your own copy at {} is used, so update that one",
            t.path.display()
        )
    })
}

fn print_upstream(tools: &[Installed]) {
    let mut wanted = vec![(
        "tach",
        TACH_REPO,
        Some(env!("CARGO_PKG_VERSION").to_string()),
        String::new(),
    )];
    for t in tools {
        if let Some(pin) = lookup_pin(t.tool, env::consts::OS, env::consts::ARCH) {
            let how = if t.ours {
                format!("`tach update {} --latest`", t.scope)
            } else {
                format!("update your own copy at {}", t.path.display())
            };
            wanted.push((t.tool, pin.repo, t.version.clone(), how));
        }
    }

    let mut repos: Vec<&str> = wanted.iter().map(|w| w.1).collect();
    repos.sort_unstable();
    repos.dedup();
    let latest: Vec<(&str, Option<String>)> = std::thread::scope(|scope| {
        let handles: Vec<_> = repos
            .iter()
            .map(|repo| (*repo, scope.spawn(|| fetch_latest_tag(repo))))
            .collect();
        handles
            .into_iter()
            .map(|(repo, h)| (repo, h.join().ok().flatten()))
            .collect()
    });

    let (mut newer, mut failed) = (false, false);
    for (tool, repo, version, how) in wanted {
        let tag = latest.iter().find(|(r, _)| *r == repo).and_then(|(_, t)| t.as_deref());
        let Some(tag) = tag else {
            failed = true;
            println!("  [fail] {tool}: could not reach github.com/{repo}/releases");
            continue;
        };
        let Some(version) = version.filter(|v| is_older(v, tag)) else {
            continue;
        };
        newer = true;
        let how = if tool == "tach" {
            format!("`cargo install --git https://github.com/{repo} --tag {tag} --locked`")
        } else {
            how
        };
        println!("  [new]  {tool} {} is out (you have {}): {how}", plain(tag), plain(&version));
    }
    if !newer && !failed {
        println!("  [ok]   nothing newer has been released");
    }
}

fn plain(version: &str) -> &str {
    version.strip_prefix('v').unwrap_or(version)
}

/// The first dotted number in a `--version` line: `mbx 2.7.1`, `forge v0.3.0 (...)`.
fn find_version(line: &str) -> Option<String> {
    line.split(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | ','))
        .map(plain)
        .find(|w| w.contains('.') && w.starts_with(|c: char| c.is_ascii_digit()))
        .map(str::to_string)
}

fn is_older(version: &str, than: &str) -> bool {
    let parse = |v: &str| -> Vec<u64> {
        let core = plain(v).split(['-', '+']).next().unwrap_or("").to_string();
        let mut parts: Vec<u64> = core.split('.').map(|p| p.parse().unwrap_or(0)).collect();
        while parts.last() == Some(&0) {
            parts.pop();
        }
        parts
    };
    parse(version) < parse(than)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(version: Option<&str>, ours: bool) -> Installed {
        Installed {
            tool: "mbx",
            scope: "rust",
            path: PathBuf::from("/opt/mbx"),
            version: version.map(str::to_string),
            ours,
        }
    }

    #[test]
    fn reads_versions() {
        for (line, want) in [
            ("mbx 2.7.1", "2.7.1"),
            ("forge v0.3.0 (8c138bdd0157, stable channel)", "0.3.0"),
            ("ftlc 0.5.10 (a64-macos, experimental)", "0.5.10"),
            ("mold 3.1.0 (compatible with GNU ld)", "3.1.0"),
            ("Wild version 0.11.0 (compatible with GNU linkers)", "0.11.0"),
        ] {
            assert_eq!(find_version(line).as_deref(), Some(want));
        }
        assert_eq!(find_version("unknown"), None);
    }

    #[test]
    fn compares_by_number() {
        assert!(is_older("0.5.9", "0.5.10"));
        assert!(is_older("0.20261202.0", "v0.20261222.2"));
        assert!(!is_older("v2.7.1", "2.7.1"));
        assert!(!is_older("0.11", "0.11.0"));
        assert!(!is_older("3.0.0", "2.9.9"));
    }

    #[test]
    fn says_who_can_update_a_tool() {
        assert_eq!(pin_note(&tool(Some("2.7.1"), true), "v2.7.1"), None);
        assert_eq!(pin_note(&tool(Some("2.8.0"), true), "v2.7.1"), None);
        let ours = pin_note(&tool(Some("2.6.0"), true), "v2.7.1").unwrap();
        assert!(ours.contains("2.6.0 -> 2.7.1") && ours.contains("tach update rust"));
        let own = pin_note(&tool(Some("2.6.0"), false), "v2.7.1").unwrap();
        assert!(own.contains("/opt/mbx") && !own.contains("tach update"));
        assert!(pin_note(&tool(None, true), "v2.7.1").is_some());
        assert_eq!(pin_note(&tool(None, false), "v2.7.1"), None);
    }
}
