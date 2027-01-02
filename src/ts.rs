use std::env;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::Instant;

use crate::cache::{clear_skip, find_nearest_root, is_skipped, real_path, record_skip};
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
    } else if env::var("TACH_NO_FALLBACK").as_deref() != Ok("1")
        && is_skipped("ftl-ts", &root, &ver)
    {
        eprintln!(
            "[tach] skipping ftl-ts (cached unsupported for {ver}; pass --retry-ftl to re-test) -> fallback checker"
        );
        return run_ts_fallback_check(paths, &clean_args, args);
    }

    let solution = find_solution(&cwd, &clean_args);
    if solution.as_ref().is_some_and(|s| s.linked) {
        return run_ts_fallback_check(paths, &clean_args, args);
    }
    let runs = check_runs(solution.as_ref(), &clean_args);

    // Watch mode never ends, so its output cannot be collected first.
    if clean_args.iter().any(|a| a == "-w" || a == "--watch") {
        return watch(ftl_ts, "ftl-ts --watch", &runs);
    }

    let t0 = Instant::now();
    let mut worst = 0;
    for run in &runs {
        let out = match Command::new(ftl_ts).args(run).output() {
            Ok(out) => out,
            Err(e) => {
                eprintln!("[tach] failed to launch ftl-ts ({e}) -> falling back");
                return run_ts_fallback_check(paths, &clean_args, args);
            }
        };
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
            let about_project =
                clean_args.iter().all(|a| a == "--noEmit") && !is_ftl_usage_error(&text);
            eprintln!(
                "[tach] ftl-ts could not check this (exit {code}, {:.2}s) -> falling back",
                t0.elapsed().as_secs_f64()
            );
            let result = run_ts_fallback_check(paths, &clean_args, args);
            // Killed or crashed once, or a project that is itself broken:
            // nothing to remember.
            if about_project && out.status.code().is_some() && result == ExitCode::SUCCESS {
                record_skip("ftl-ts", &root, &ver);
                eprintln!("[tach] ftl-ts is skipped for this project until it updates");
            }
            return result;
        }
        let _ = io::stdout().write_all(&out.stdout);
        let _ = io::stderr().write_all(&out.stderr);
        worst = worst.max(code);
    }
    if worst == 0 {
        eprintln!("[tach] ftl-ts check ok in {:.2}s", t0.elapsed().as_secs_f64());
    }
    exit_from_code(Some(worst))
}

/// Watching several projects at once would need several processes.
fn watch(bin: &Path, label: &str, runs: &[Vec<String>]) -> ExitCode {
    let [run] = runs else {
        eprintln!(
            "[tach] this tsconfig lists {} projects; watch one with `-p <tsconfig>`",
            runs.len()
        );
        return ExitCode::from(2);
    };
    exec_passthrough(bin, run, label)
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

    let cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let build_args = match find_solution(&cwd, &clean_args) {
        Some(solution) => solution.build_args(),
        None => clean_args,
    };
    if use_ftl
        && let Some(ftl_ts) = &paths.ftl_ts
    {
        return exec_passthrough(ftl_ts, &build_args, "ftl-ts emit");
    }

    let Some((bin, label)) = official_compiler(paths, &cwd) else {
        eprintln!("[tach] neither `tsgo` nor `tsc` found for TypeScript emit");
        return ExitCode::FAILURE;
    };
    exec_passthrough(&bin, &build_args, label)
}

/// The official compiler to use: one named by `TACH_TSGO`/`TACH_TSC`, then the
/// project's own (its version decides what is emitted), then a global one.
fn official_compiler(paths: &ToolPaths, cwd: &Path) -> Option<(PathBuf, &'static str)> {
    let tsgo = |p: PathBuf| (p, "tsgo");
    let tsc = |p: PathBuf| (p, "tsc");
    if paths.tsgo_forced {
        return paths.tsgo.clone().map(tsgo);
    }
    if paths.tsc_forced {
        return paths.tsc.clone().map(tsc);
    }
    local_compiler(cwd)
        .or_else(|| paths.tsgo.clone().map(tsgo))
        .or_else(|| paths.tsc.clone().map(tsc))
}

fn local_compiler(cwd: &Path) -> Option<(PathBuf, &'static str)> {
    find_local_node_bin(cwd, "tsgo")
        .map(|p| (p, "tsgo"))
        .or_else(|| find_local_node_bin(cwd, "tsc").map(|p| (p, "tsc")))
}

/// A "solution" tsconfig (`"files": []` plus `references`, as Vite writes)
/// contains no code itself: compilers pass it without looking at the projects
/// it lists.
#[derive(Debug)]
struct Solution {
    config: PathBuf,
    /// The configs with code, through nested solutions.
    projects: Vec<PathBuf>,
    /// Some of them reference others. Checking those needs the declarations
    /// of what they reference, which only a real `--build` produces.
    linked: bool,
    /// The caller's arguments without `-p`.
    rest: Vec<String>,
}

impl Solution {
    fn build_args(&self) -> Vec<String> {
        let mut args = vec![
            "--build".to_string(),
            self.config.to_string_lossy().into_owned(),
        ];
        args.extend_from_slice(&self.rest);
        args
    }
}

fn find_solution(cwd: &Path, args: &[String]) -> Option<Solution> {
    if args.iter().any(|a| matches!(a.as_str(), "-b" | "--build")) {
        return None;
    }
    let mut rest = Vec::new();
    let mut project = None;
    let mut iter = args.iter();
    while let Some(a) = iter.next() {
        if a == "-p" || a == "--project" {
            project = iter.next().cloned();
        } else if is_ts_source(a) {
            return None;
        } else {
            rest.push(a.clone());
        }
    }
    let config = match &project {
        Some(p) => config_file(&cwd.join(p)),
        None => find_nearest_root(cwd, "tsconfig.json")?.join("tsconfig.json"),
    };
    if !is_solution(&fs::read_to_string(&config).ok()?) {
        return None;
    }

    let mut seen = vec![config.clone()];
    let mut solution = Solution {
        config,
        projects: Vec::new(),
        linked: false,
        rest,
    };
    let mut next = 0;
    while let Some(config) = seen.get(next).cloned() {
        next += 1;
        let text = fs::read_to_string(&config).unwrap_or_default();
        let references = references(&text);
        if !is_solution(&text) {
            solution.linked |= !references.is_empty();
            solution.projects.push(config.clone());
        }
        for r in references {
            let path = real_path(&config_file(&config.with_file_name("").join(r)));
            if !seen.contains(&path) {
                seen.push(path);
            }
        }
    }
    Some(solution)
}

/// A project path may name the config or the directory that holds it.
fn config_file(path: &Path) -> PathBuf {
    if path.is_dir() {
        path.join("tsconfig.json")
    } else {
        path.to_path_buf()
    }
}

/// The argument lists of a check that writes nothing: one compiler run, or one
/// for every project of a solution.
fn check_runs(solution: Option<&Solution>, args: &[String]) -> Vec<Vec<String>> {
    let no_emit = |mut args: Vec<String>| {
        // Last, because `--build` must come first.
        if !args.iter().any(|a| a == "--noEmit") {
            args.push("--noEmit".to_string());
        }
        args
    };
    match solution {
        None => vec![no_emit(args.to_vec())],
        Some(s) => s
            .projects
            .iter()
            .map(|p| {
                let mut run = vec!["-p".to_string(), p.to_string_lossy().into_owned()];
                run.extend_from_slice(&s.rest);
                no_emit(run)
            })
            .collect(),
    }
}

fn is_ts_source(arg: &str) -> bool {
    !arg.starts_with('-') && [".ts", ".tsx", ".mts", ".cts"].iter().any(|e| arg.ends_with(e))
}

fn is_solution(tsconfig: &str) -> bool {
    let json = strip_json_comments(tsconfig);
    // Whether the list is there, and then whether it has entries.
    let filled = |key: &str| {
        find_top_level_container(&json, key, b'[')
            .map(|a| !a.trim_matches(['[', ']']).trim().is_empty())
    };
    let (files, include) = (filled("files"), filled("include"));
    files != Some(true)
        && include != Some(true)
        && (files == Some(false) || include == Some(false))
        && !references(tsconfig).is_empty()
}

/// The `path` of each entry in `references`.
fn references(tsconfig: &str) -> Vec<String> {
    let json = strip_json_comments(tsconfig);
    let Some(list) = find_top_level_container(&json, "references", b'[') else {
        return Vec::new();
    };
    list.split('{')
        .skip(1)
        .filter_map(|entry| extract_top_level_string(&format!("{{{entry}"), "path"))
        .collect()
}

fn strip_json_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut in_string = false;
    while let Some(c) = chars.next() {
        if in_string {
            out.push(c);
            if c == '\\' {
                out.extend(chars.next());
            } else if c == '"' {
                in_string = false;
            }
        } else if c == '/' && chars.peek() == Some(&'/') {
            for n in chars.by_ref() {
                if n == '\n' {
                    out.push(n);
                    break;
                }
            }
        } else if c == '/' && chars.peek() == Some(&'*') {
            chars.next();
            let mut previous = ' ';
            for n in chars.by_ref() {
                if previous == '*' && n == '/' {
                    break;
                }
                previous = n;
            }
        } else {
            in_string = c == '"';
            out.push(c);
        }
    }
    out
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
    let cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    official_compiler(paths, &cwd).is_some()
        || paths.bun.as_deref().is_some_and(bun_supports_check)
}

fn run_ts_fallback_check(paths: &ToolPaths, clean_args: &[String], raw_args: &[String]) -> ExitCode {
    let want = |flag: &str| raw_args.iter().any(|a| a == flag);
    let cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let solution = find_solution(&cwd, clean_args);

    let named = |bin: &str, global: &Option<PathBuf>, forced: bool| {
        if forced {
            global.clone()
        } else {
            find_local_node_bin(&cwd, bin).or_else(|| global.clone())
        }
    };
    let official = if want("--tsgo") {
        named("tsgo", &paths.tsgo, paths.tsgo_forced).map(|p| (p, "tsgo"))
    } else if want("--tsc") {
        named("tsc", &paths.tsc, paths.tsc_forced).map(|p| (p, "tsc"))
    } else {
        None
    };
    // A compiler asked for by name but not installed is replaced, not an error.
    let named_found = official.is_some();
    let official = official.or_else(|| official_compiler(paths, &cwd));

    // `bun check` has no --build, so it cannot follow a solution's references.
    let bun = paths
        .bun
        .as_ref()
        .filter(|_| !named_found && solution.is_none());
    let global_tsc_only = official.as_ref().is_some_and(|(p, label)| {
        *label == "tsc" && !paths.tsc_forced && paths.tsc.as_ref() == Some(p)
    });
    if (official.is_none() || global_tsc_only || want("--bun"))
        && let Some(bun) = bun
        && bun_supports_check(bun)
    {
        let mut bargs = vec!["check".to_string()];
        bargs.extend_from_slice(clean_args);
        return exec_passthrough(bun, &bargs, "bun check");
    }
    if let Some((bin, label)) = official {
        if let Some(s) = solution.as_ref().filter(|s| s.linked) {
            eprintln!(
                "[tach] these projects reference each other, so checking them means building them -> {label} --build"
            );
            return exec_passthrough(&bin, &s.build_args(), &format!("{label} --build"));
        }
        let runs = check_runs(solution.as_ref(), clean_args);
        if clean_args.iter().any(|a| a == "-w" || a == "--watch") {
            return watch(&bin, label, &runs);
        }
        let mut result = ExitCode::SUCCESS;
        for run in &runs {
            let code = exec_passthrough(&bin, run, &format!("{label} --noEmit"));
            if code != ExitCode::SUCCESS {
                result = code;
            }
        }
        return result;
    }

    eprintln!(
        "[tach] no fallback TypeScript checker found (install `tsgo`, Bun 1.5+, or `typescript`)"
    );
    ExitCode::FAILURE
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
    fn recognises_solution_configs() {
        let vite = "{\n  // note: \"x\"\n  \"files\": [],\n  /* a */ \"references\": [{ \"path\": \"./tsconfig.app.json\" },]\n}";
        assert!(is_solution(vite));
        assert!(!is_solution(r#"{"files":["a.ts"],"references":[{"path":"b"}]}"#));
        assert!(!is_solution(r#"{"references":[{"path":"b"}]}"#));
        assert!(!is_solution(r#"{"files":[]}"#));
        assert!(is_solution(r#"{"include":[],"references":[{"path":"b"}]}"#));
        assert_eq!(
            references(r#"{"references":[{"path":"./a"},{"prepend":true,"path":"b"}]}"#),
            ["./a", "b"]
        );
        assert_eq!(
            strip_json_comments(r#"{"a":"http://x/*y*/"}"#),
            r#"{"a":"http://x/*y*/"}"#
        );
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
