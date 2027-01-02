/// The arguments meant for the build tool: everything before `--`, after which
/// they belong to the test binary or program being run.
pub fn tool_args(args: &[String]) -> &[String] {
    let end = args.iter().position(|a| a == "--").unwrap_or(args.len());
    &args[..end]
}

pub fn has_release_flag(args: &[String]) -> bool {
    tool_args(args).iter().any(|a| a == "--release" || a == "-r")
}

/// `--release`, unless the arguments already choose a profile (cargo rejects
/// the flag twice and together with `--profile`).
pub fn release_flag(args: &[String]) -> &'static [&'static str] {
    let chosen = has_release_flag(args)
        || tool_args(args)
            .iter()
            .any(|a| a == "--profile" || a.starts_with("--profile="));
    if chosen { &[] } else { &["--release"] }
}

/// Value of `--flag value` or `--flag=value` before `--`.
pub fn flag_value<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    let args = tool_args(args);
    args.iter().enumerate().find_map(|(i, a)| {
        if a == flag {
            return args.get(i + 1).map(String::as_str);
        }
        a.strip_prefix(flag)?.strip_prefix('=')
    })
}

/// Remove a `tach`-only flag, leaving arguments after `--` alone.
pub fn without_flags(args: &[String], flags: &[&str]) -> Vec<String> {
    let own = tool_args(args).len();
    args.iter()
        .enumerate()
        .filter(|(i, a)| *i >= own || !flags.contains(&a.as_str()))
        .map(|(_, a)| a.clone())
        .collect()
}

/// The one argument shape Blaze and `tach check` share: `[--fresh] [DIR | FILE.rs]`.
/// Everything else is a cargo argument, so new or abbreviated cargo flags
/// never reach Blaze.
#[derive(Debug, PartialEq, Eq)]
pub enum CheckScope<'a> {
    Workspace,
    Dir(&'a str),
    File(&'a str),
    CargoArgs,
}

pub fn check_scope(args: &[String]) -> CheckScope<'_> {
    let mut scope = CheckScope::Workspace;
    for a in args {
        if a == "--fresh" {
            continue;
        }
        if a.starts_with('-') || scope != CheckScope::Workspace {
            return CheckScope::CargoArgs;
        }
        scope = if a.ends_with(".rs") {
            CheckScope::File(a)
        } else {
            CheckScope::Dir(a)
        };
    }
    scope
}

/// Returns true if Blaze printed its CLI usage line (an argument Blaze does not
/// accept). Unlike workspace incompatibility, this is per-invocation and must
/// not poison the repository's skip cache.
pub fn is_blaze_usage_error(output: &str) -> bool {
    output
        .lines()
        .any(|line| {
            let line = line.trim_start();
            line.starts_with("blaze: usage:")
                || line.starts_with("error: unknown option")
                || line.starts_with("error: unknown short flag")
        })
}

/// Returns true if Blaze's stderr/stdout indicates an unsupported Blaze feature
/// (C build-script flag, unsupported Cargo env var, or errors occurring solely
/// inside external Cargo registry/git dependencies) rather than a genuine Rust
/// compile error in user code.
pub fn is_blaze_unsupported_error(output: &str) -> bool {
    if output.contains("not checked:")
        || output.contains("not fetched:")
        || output.contains("UnsupportedNativeFlag")
        || output.contains("blaze does not support this yet")
        || output.contains("build script, which was refused")
        || output.contains("is not checked in full:")
    {
        return true;
    }

    has_only_external_dep_diagnostics(output)
}

/// Returns true if `output` reports diagnostic locations (`--> <path>`) and every
/// single one points inside an external Cargo registry/git dependency rather than
/// local workspace source files.
fn has_only_external_dep_diagnostics(output: &str) -> bool {
    let mut saw_location = false;
    for line in output.lines() {
        let trimmed = line.trim_start();
        let Some(rest) = trimmed.strip_prefix("-->") else {
            continue;
        };
        let loc = rest.trim();
        if loc.is_empty() {
            continue;
        }
        saw_location = true;
        let is_external = loc.contains("/.cargo/registry/")
            || loc.contains("\\.cargo\\registry\\")
            || loc.contains("/cargo/registry/src/")
            || loc.contains("/.cargo/git/checkouts/")
            || loc.contains("\\.cargo\\git\\checkouts\\");
        if !is_external {
            return false;
        }
    }
    saw_location
}

/// Returns true if the user already passed a `--power` flag to Forge.
/// Drop Forge's `--power <level>`, which cargo does not know.
pub fn without_power_flag(args: &[String]) -> Vec<String> {
    let own = tool_args(args).len();
    let mut out = Vec::with_capacity(args.len());
    let mut skip_value = false;
    for (i, a) in args.iter().enumerate() {
        if skip_value {
            skip_value = false;
        } else if i < own && a == "--power" {
            skip_value = true;
        } else if i >= own || !a.starts_with("--power=") {
            out.push(a.clone());
        }
    }
    out
}

pub fn has_power_flag(args: &[String]) -> bool {
    args.iter()
        .any(|a| a == "--power" || a.starts_with("--power="))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_after_the_separator_are_not_ours() {
        let v = |items: &[&str]| -> Vec<String> { items.iter().map(|s| s.to_string()).collect() };
        assert!(has_release_flag(&v(&["-r"])));
        assert!(!has_release_flag(&v(&["--", "--release"])));
        assert_eq!(release_flag(&v(&["--", "--release"])), ["--release"]);
        assert!(release_flag(&v(&["--release"])).is_empty());
        assert!(release_flag(&v(&["--profile=dist"])).is_empty());
        assert_eq!(flag_value(&v(&["--target", "wasm"]), "--target"), Some("wasm"));
        assert_eq!(flag_value(&v(&["--target=wasm"]), "--target"), Some("wasm"));
        assert_eq!(flag_value(&v(&["--target-dir=x"]), "--target"), None);
        assert_eq!(
            without_flags(&v(&["--ftl", "a", "--", "--ftl"]), &["--ftl"]),
            v(&["a", "--", "--ftl"])
        );
    }

    fn s(items: &[&str]) -> Vec<String> {
        items.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn only_blazes_own_arguments_reach_blaze() {
        let v = |items: &[&str]| -> Vec<String> { items.iter().map(|s| s.to_string()).collect() };
        assert_eq!(check_scope(&v(&[])), CheckScope::Workspace);
        assert_eq!(check_scope(&v(&["--fresh"])), CheckScope::Workspace);
        assert_eq!(check_scope(&v(&["crates/a"])), CheckScope::Dir("crates/a"));
        assert_eq!(check_scope(&v(&["src/a.rs"])), CheckScope::File("src/a.rs"));
        for args in [["-q"], ["--all"], ["-pfoo"], ["--locked"], ["-F=x"], ["--"]] {
            assert_eq!(check_scope(&v(&args)), CheckScope::CargoArgs, "{args:?}");
        }
        assert_eq!(
            without_power_flag(&v(&["--power", "eco", "--power=max", "-v", "--", "--power"])),
            v(&["-v", "--", "--power"])
        );
    }

    #[test]
    fn blazes_usage_line_is_usage_error_not_cached_unsupported() {
        let usage = "\nblaze: usage: blaze check [--fresh] [DIR | FILE.rs]\n";
        assert!(is_blaze_usage_error(usage));
        assert!(!is_blaze_unsupported_error(usage));
    }

    #[test]
    fn distinguishes_blaze_unsupported_from_real_rust_error() {
        let unsupported =
            "not checked: this crate needs the output of its build script, which was refused: aws-lc-sys: UnsupportedNativeFlag";
        assert!(is_blaze_unsupported_error(unsupported));

        let real_err = "error[E0308]: mismatched types\n  --> src/lib.rs:10:5";
        assert!(!is_blaze_unsupported_error(real_err));

        let dep_only_err = "error[E0433]: failed to resolve\n  --> /home/tyler/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/wasmtime-48.0.9/src/lib.rs:42:5";
        assert!(is_blaze_unsupported_error(dep_only_err));

        let mixed_err = "error[E0308]: mismatched types\n  --> src/main.rs:12:5\n  --> /home/tyler/.cargo/registry/src/index.crates.io/foo-1.0.0/src/lib.rs:9:1";
        assert!(!is_blaze_unsupported_error(mixed_err));
    }

    #[test]
    fn detects_power_flag() {
        assert!(!has_power_flag(&s(&["--lib"])));
        assert!(has_power_flag(&s(&["--power", "eco"])));
        assert!(has_power_flag(&s(&["--power=auto"])));
    }
}
