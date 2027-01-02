use std::env;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::Instant;

use crate::cache::{clear_skip, find_nearest_root, is_skipped, record_skip};
use crate::tools::{
    ToolPaths, bun_supports_check, find_in_path, find_local_node_bin, tool_version,
};
use crate::update::{extract_top_level_string, find_top_level_container};

pub fn run_ts_check(paths: &ToolPaths, args: &[String]) -> ExitCode {
    let force_fallback = args.iter().any(|a| a == "--tsc" || a == "--tsgo" || a == "--bun");
    let retry_ftl = args.iter().any(|a| a == "--retry-ftl");
    let clean_args: Vec<String> = args
        .iter()
        .filter(|a| !matches!(a.as_str(), "--tsc" | "--tsgo" | "--bun" | "--retry-ftl"))
        .cloned()
        .collect();

    if force_fallback {
        return run_ts_fallback_check(paths, &clean_args, args);
    }

    let Some(ftl_ts) = &paths.ftl_ts else {
        eprintln!("[tach] ftl-ts not installed (run `tach update ts`) -> using fallback checker");
        return run_ts_fallback_check(paths, &clean_args, args);
    };

    let cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let root = find_nearest_root(&cwd, "tsconfig.json").unwrap_or_else(|| cwd.clone());
    let ver = tool_version(ftl_ts);

    if retry_ftl {
        clear_skip("ftl-ts", &root);
    } else if is_skipped("ftl-ts", &root, &ver) {
        eprintln!(
            "[tach] skipping ftl-ts (cached unsupported for {ver}; pass --retry-ftl to re-test) -> fallback checker"
        );
        return run_ts_fallback_check(paths, &clean_args, args);
    }

    let t0 = Instant::now();
    let mut cmd = Command::new(ftl_ts);
    if !clean_args.iter().any(|a| a == "--noEmit") {
        cmd.arg("--noEmit");
    }
    cmd.args(&clean_args);

    // Watch mode never ends, so its output cannot be collected first.
    if clean_args.iter().any(|a| a == "-w" || a == "--watch") {
        let mut wargs = clean_args.clone();
        if !wargs.iter().any(|a| a == "--noEmit") {
            wargs.push("--noEmit".to_string());
        }
        return exec_passthrough(ftl_ts, &wargs, "ftl-ts --watch");
    }

    match cmd.output() {
        Ok(out) if out.status.success() => {
            let _ = io::stdout().write_all(&out.stdout);
            let _ = io::stderr().write_all(&out.stderr);
            eprintln!("[tach] ftl-ts check ok in {:.2}s", t0.elapsed().as_secs_f64());
            ExitCode::SUCCESS
        }
        Ok(out) => {
            let code = out.status.code().unwrap_or(1);
            // Per ftl-ts docs: exit 2 = real TypeScript errors; exit 1 or 70 = unsupported / internal error
            let no_fallback = env::var("TACH_NO_FALLBACK").as_deref() == Ok("1");
            if !no_fallback && (code == 1 || code == 70) && has_fallback_checker(paths) {
                let text = format!(
                    "{}\n{}",
                    String::from_utf8_lossy(&out.stdout),
                    String::from_utf8_lossy(&out.stderr)
                );
                // Only a plain check says something about the project itself: a
                // flag or config ftl-ts rejects must not switch it off for good.
                let about_project = clean_args.iter().all(|a| a == "--noEmit")
                    && !is_ftl_usage_error(&text);
                if about_project {
                    record_skip("ftl-ts", &root, &ver);
                }
                eprintln!(
                    "[tach] ftl-ts could not check this (exit {code}, {:.2}s{}) -> falling back",
                    t0.elapsed().as_secs_f64(),
                    if about_project {
                        ", cached until ftl-ts updates"
                    } else {
                        ""
                    }
                );
                return run_ts_fallback_check(paths, &clean_args, args);
            }
            let _ = io::stdout().write_all(&out.stdout);
            let _ = io::stderr().write_all(&out.stderr);
            exit_from_code(Some(code))
        }
        Err(e) => {
            eprintln!("[tach] failed to launch ftl-ts ({e}) -> falling back");
            run_ts_fallback_check(paths, &clean_args, args)
        }
    }
}

/// Command-line and tsconfig mistakes (TS5xxx, TS6xxx, TS18xxx) or a missing
/// tsconfig, as opposed to a feature ftl-ts lacks.
fn is_ftl_usage_error(output: &str) -> bool {
    output.lines().any(|line| {
        line.contains("there is no tsconfig.json")
            || line.split("error TS").nth(1).is_some_and(|rest| {
                let code: String = rest.chars().take_while(char::is_ascii_digit).collect();
                (code.len() == 4 && code.starts_with(['5', '6']))
                    || (code.len() == 5 && code.starts_with("18"))
            })
    })
}

pub fn run_ts_build(paths: &ToolPaths, args: &[String], ship: bool) -> ExitCode {
    let use_ftl = !ship && args.iter().any(|a| a == "--ftl");
    let clean_args: Vec<String> = args
        .iter()
        .filter(|a| a.as_str() != "--ftl")
        .cloned()
        .collect();

    if use_ftl
        && let Some(ftl_ts) = &paths.ftl_ts
    {
        return exec_passthrough(ftl_ts, &clean_args, "ftl-ts emit");
    }

    // Prefer official TypeScript 7 (`tsgo`), then `tsc`
    if let Some(tsgo) = resolve_tsgo(paths) {
        return exec_passthrough(&tsgo, &clean_args, "tsgo");
    }
    if let Some(tsc) = resolve_tsc(paths) {
        return exec_passthrough(&tsc, &clean_args, "tsc");
    }
    eprintln!("[tach] neither `tsgo` nor `tsc` found for TypeScript emit");
    ExitCode::FAILURE
}

/// How a TypeScript project runs its tests.
#[derive(Debug, PartialEq, Eq)]
enum TestRunner {
    /// The `test` script of `package.json`, through this package manager.
    Script(&'static str),
    Vitest,
    Jest,
    Bun,
}

/// The project's own `test` script comes first, then a runner it has
/// installed; `bun test` is only the default when it names neither.
pub fn run_ts_test(paths: &ToolPaths, args: &[String]) -> ExitCode {
    let cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let (bin, label, mut full): (PathBuf, String, Vec<String>) = match pick_test_runner(&cwd) {
        TestRunner::Script(pm) => {
            let bin = if pm == "bun" {
                paths.bun.clone()
            } else {
                find_in_path(pm)
            };
            let Some(bin) = bin else {
                eprintln!("[tach] this project's tests run with `{pm}`, which is not installed");
                return ExitCode::FAILURE;
            };
            let mut full = vec!["run".to_string(), "test".to_string()];
            if pm == "npm" && !args.is_empty() {
                full.push("--".to_string());
            }
            (bin, format!("{pm} run test"), full)
        }
        runner @ (TestRunner::Vitest | TestRunner::Jest) => {
            let (name, full) = if runner == TestRunner::Vitest {
                ("vitest", vec!["run".to_string()])
            } else {
                ("jest", Vec::new())
            };
            let bin = find_local_node_bin(&cwd, name).unwrap_or_else(|| PathBuf::from(name));
            (bin, name.to_string(), full)
        }
        TestRunner::Bun => {
            let Some(bun) = paths.bun.clone() else {
                eprintln!("[tach] no `test` script in package.json and Bun is not installed");
                return ExitCode::FAILURE;
            };
            (bun, "bun test".to_string(), vec!["test".to_string()])
        }
    };
    full.extend_from_slice(args);
    exec_passthrough(&bin, &full, &label)
}

fn pick_test_runner(cwd: &Path) -> TestRunner {
    if let Some(root) = find_nearest_root(cwd, "package.json") {
        let json = fs::read_to_string(root.join("package.json")).unwrap_or_default();
        if has_test_script(&json) {
            return TestRunner::Script(package_manager(&root));
        }
    }
    if find_local_node_bin(cwd, "vitest").is_some() {
        TestRunner::Vitest
    } else if find_local_node_bin(cwd, "jest").is_some() {
        TestRunner::Jest
    } else {
        TestRunner::Bun
    }
}

/// A `test` script other than the failing placeholder `npm init` writes.
fn has_test_script(package_json: &str) -> bool {
    find_top_level_container(package_json, "scripts", b'{')
        .and_then(|scripts| extract_top_level_string(scripts, "test"))
        .is_some_and(|s| !s.trim().is_empty() && !s.contains("no test specified"))
}

/// By the nearest lockfile, which in a monorepo sits above the package.
fn package_manager(root: &Path) -> &'static str {
    const LOCKFILES: &[(&str, &str)] = &[
        ("bun.lock", "bun"),
        ("bun.lockb", "bun"),
        ("pnpm-lock.yaml", "pnpm"),
        ("yarn.lock", "yarn"),
        ("package-lock.json", "npm"),
    ];
    root.ancestors()
        .find_map(|dir| {
            LOCKFILES
                .iter()
                .find(|(file, _)| dir.join(file).is_file())
                .map(|(_, pm)| *pm)
        })
        .unwrap_or("npm")
}

fn has_fallback_checker(paths: &ToolPaths) -> bool {
    resolve_tsgo(paths).is_some()
        || resolve_tsc(paths).is_some()
        || paths.bun.as_deref().is_some_and(bun_supports_check)
}

fn run_ts_fallback_check(paths: &ToolPaths, clean_args: &[String], raw_args: &[String]) -> ExitCode {
    let want_tsgo = raw_args.iter().any(|a| a == "--tsgo");
    let want_bun = raw_args.iter().any(|a| a == "--bun");
    let want_tsc = raw_args.iter().any(|a| a == "--tsc");

    let mut no_emit_args = Vec::with_capacity(clean_args.len() + 1);
    if !clean_args.iter().any(|a| a == "--noEmit") {
        no_emit_args.push("--noEmit".to_string());
    }
    no_emit_args.extend_from_slice(clean_args);

    if (want_tsgo || (!want_bun && !want_tsc))
        && let Some(tsgo) = resolve_tsgo(paths)
    {
        return exec_passthrough(&tsgo, &no_emit_args, "tsgo --noEmit");
    }

    if (want_bun || (!want_tsgo && !want_tsc))
        && let Some(bun) = &paths.bun
        && bun_supports_check(bun)
    {
        let mut bargs = vec!["check".to_string()];
        bargs.extend_from_slice(clean_args);
        return exec_passthrough(bun, &bargs, "bun check");
    }

    if let Some(tsc) = resolve_tsc(paths) {
        return exec_passthrough(&tsc, &no_emit_args, "tsc --noEmit");
    }

    eprintln!(
        "[tach] no fallback TypeScript checker found (install `tsgo`, Bun 1.5+, or `typescript`)"
    );
    ExitCode::FAILURE
}

fn resolve_tsgo(paths: &ToolPaths) -> Option<PathBuf> {
    let cwd = env::current_dir().ok()?;
    find_local_node_bin(&cwd, "tsgo").or_else(|| paths.tsgo.clone())
}

fn resolve_tsc(paths: &ToolPaths) -> Option<PathBuf> {
    let cwd = env::current_dir().ok()?;
    find_local_node_bin(&cwd, "tsc").or_else(|| paths.tsc.clone())
}

fn exec_passthrough(bin: &Path, args: &[String], label: &str) -> ExitCode {
    let t0 = Instant::now();
    let status = Command::new(bin)
        .args(args)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status();
    match status {
        Ok(s) => {
            let secs = t0.elapsed().as_secs_f64();
            if s.success() {
                eprintln!("[tach] {label} finished in {secs:.2}s");
            } else {
                eprintln!("[tach] {label} failed after {secs:.2}s");
            }
            exit_from_code(s.code())
        }
        Err(e) => {
            eprintln!("[tach] failed to run {label}: {e}");
            ExitCode::FAILURE
        }
    }
}

fn exit_from_code(code: Option<i32>) -> ExitCode {
    match code {
        Some(0) => ExitCode::SUCCESS,
        Some(c) if (1..=255).contains(&c) => ExitCode::from(c as u8),
        _ => ExitCode::FAILURE,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_usage_errors_from_missing_features() {
        for usage in [
            "error TS5023: Unknown compiler option '--notaflag'.",
            "tsconfig.json(2,3): error TS6046: Argument for '--target' option must be: 'es6'.",
            "error TS18003: No inputs were found in config file.",
            "ftl-ts: error: there is no tsconfig.json here or in a folder above",
        ] {
            assert!(is_ftl_usage_error(usage), "{usage}");
        }
        assert!(!is_ftl_usage_error("ftl-ts: error: this syntax is not supported"));
        assert!(!is_ftl_usage_error("a.ts(1,7): error TS2322: Type 'string'"));
    }

    #[test]
    fn runs_the_projects_own_tests() {
        let dir = env::temp_dir().join(format!("tach-ts-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let pkg = dir.join("packages/app");
        fs::create_dir_all(&pkg).unwrap();
        let write = |p: &Path, s: &str| fs::write(p, s).unwrap();

        write(
            &pkg.join("package.json"),
            r#"{"name":"test","scripts":{"build":"tsc","test":"vitest run"}}"#,
        );
        assert_eq!(pick_test_runner(&pkg), TestRunner::Script("npm"));
        write(&dir.join("pnpm-lock.yaml"), "");
        assert_eq!(pick_test_runner(&pkg), TestRunner::Script("pnpm"));

        write(
            &pkg.join("package.json"),
            r#"{"scripts":{"test":"echo \"Error: no test specified\" && exit 1"}}"#,
        );
        assert_eq!(pick_test_runner(&pkg), TestRunner::Bun);
        let _ = fs::remove_dir_all(&dir);
    }
}
