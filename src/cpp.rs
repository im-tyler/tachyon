use std::env;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::{Command, ExitCode, Stdio};
use std::time::Instant;

use crate::detect::{has_cpp_source_args, is_cpp_file_arg};
use crate::linker::apply_fast_linker_cc;
use crate::tools::ToolPaths;

/// Fast C/C++ check:
/// - Direct `.c`/`.cpp` files: tries `ftlc` (if installed, compiling to a temp file),
///   auto-falling back to `clang`/`gcc -fsyntax-only` on unsupported FTLC features.
/// - CMake/Make projects: delegates to `mbx exec` cached build.
pub fn run_cpp_check(paths: &ToolPaths, args: &[String]) -> ExitCode {
    let force_sys = args.iter().any(|a| a == "--clang" || a == "--gcc" || a == "--sys");
    let clean_args: Vec<String> = args
        .iter()
        .filter(|a| !matches!(a.as_str(), "--clang" | "--gcc" | "--sys"))
        .cloned()
        .collect();

    if has_cpp_source_args(&clean_args) {
        if !force_sys
            && let Some(ftlc) = &paths.ftlc
        {
            let tmp_out = env::temp_dir().join(format!("tach-ftlc-check-{}", std::process::id()));
            let t0 = Instant::now();
            let output = Command::new(ftlc)
                .args(&clean_args)
                .arg("-o")
                .arg(&tmp_out)
                .output();
            let _ = std::fs::remove_file(&tmp_out);
            match output {
                Ok(out) if out.status.success() => {
                    let _ = io::stdout().write_all(&out.stdout);
                    let _ = io::stderr().write_all(&out.stderr);
                    eprintln!("[tach] ftlc check ok in {:.2}s", t0.elapsed().as_secs_f64());
                    return ExitCode::SUCCESS;
                }
                Ok(out) => {
                    let combined = format!(
                        "{}\n{}",
                        String::from_utf8_lossy(&out.stdout),
                        String::from_utf8_lossy(&out.stderr)
                    );
                    let no_fallback = env::var("TACH_NO_FALLBACK").as_deref() == Ok("1");
                    if !no_fallback && combined.contains("FTLC does not support") {
                        eprintln!(
                            "[tach] ftlc hit unsupported feature ({:.2}s) -> falling back to system compiler",
                            t0.elapsed().as_secs_f64()
                        );
                        return run_sys_syntax_check(paths, &clean_args);
                    }
                    let _ = io::stdout().write_all(&out.stdout);
                    let _ = io::stderr().write_all(&out.stderr);
                    return exit_from_code(out.status.code());
                }
                Err(e) => {
                    eprintln!("[tach] failed to launch ftlc ({e}) -> falling back to system compiler");
                }
            }
        }
        return run_sys_syntax_check(paths, &clean_args);
    }

    run_cpp_project_build(paths, &clean_args, false)
}

/// C/C++ build / release / ship:
/// - `ship == true`: ALWAYS uses system `clang`/`gcc` (never FTLC).
/// - Direct `.c`/`.cpp` files (or `--ftl`): uses `ftlc` (unless `ship`) with fallback to `clang`/`gcc`.
/// - CMake/Make projects: runs through `mbx exec` (caches C/C++ objects across worktrees).
pub fn run_cpp_build(paths: &ToolPaths, args: &[String], release: bool, ship: bool) -> ExitCode {
    let want_ftl = !ship && args.iter().any(|a| a == "--ftl");
    let clean_args: Vec<String> = args
        .iter()
        .filter(|a| a.as_str() != "--ftl")
        .cloned()
        .collect();

    if has_cpp_source_args(&clean_args) || want_ftl {
        if !ship
            && let Some(ftlc) = &paths.ftlc
        {
            let t0 = Instant::now();
            let output = Command::new(ftlc).args(&clean_args).output();
            match output {
                Ok(out) if out.status.success() => {
                    let _ = io::stdout().write_all(&out.stdout);
                    let _ = io::stderr().write_all(&out.stderr);
                    eprintln!("[tach] ftlc build ok in {:.2}s", t0.elapsed().as_secs_f64());
                    return ExitCode::SUCCESS;
                }
                Ok(out) => {
                    let combined = format!(
                        "{}\n{}",
                        String::from_utf8_lossy(&out.stdout),
                        String::from_utf8_lossy(&out.stderr)
                    );
                    let no_fallback = env::var("TACH_NO_FALLBACK").as_deref() == Ok("1");
                    if !no_fallback && combined.contains("FTLC does not support") {
                        eprintln!(
                            "[tach] ftlc hit unsupported feature ({:.2}s) -> falling back to system compiler",
                            t0.elapsed().as_secs_f64()
                        );
                        return run_sys_compile(paths, &clean_args, release);
                    }
                    let _ = io::stdout().write_all(&out.stdout);
                    let _ = io::stderr().write_all(&out.stderr);
                    return exit_from_code(out.status.code());
                }
                Err(e) => {
                    eprintln!("[tach] failed to launch ftlc ({e}) -> falling back to system compiler");
                }
            }
        }
        return run_sys_compile(paths, &clean_args, release);
    }

    run_cpp_project_build(paths, &clean_args, release)
}

/// Run a C/C++ project's tests: `ctest` after a CMake build, or the Makefile's
/// `test`/`check` target. Having nothing to run is an error, not a pass.
pub fn run_cpp_test(paths: &ToolPaths, args: &[String]) -> ExitCode {
    if has_cpp_source_args(args) {
        eprintln!("[tach] `tach test` needs a CMake/Make project; use `tach build` for single files");
        return ExitCode::from(2);
    }
    // `tach test ./run-tests.sh` runs that command.
    if args.first().is_some_and(|a| !a.starts_with('-') && !a.contains('=')) {
        return run_cpp_project_build(paths, args, false);
    }

    let cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    if cwd.join("CMakeLists.txt").is_file() {
        let built = run_cpp_project_build(paths, &[], false);
        if built != ExitCode::SUCCESS {
            return built;
        }
        let build = cwd.join("build");
        let listed = Command::new("ctest")
            .current_dir(&build)
            .args(["-N", "-C", "Debug"])
            .output();
        if let Ok(out) = &listed
            && ctest_lists_nothing(&String::from_utf8_lossy(&out.stdout))
        {
            eprintln!("[tach] no tests are registered with CTest (add_test/enable_testing)");
            return ExitCode::FAILURE;
        }
        let t0 = Instant::now();
        let status = Command::new("ctest")
            .current_dir(&build)
            .args(["--output-on-failure", "-C", "Debug"])
            .args(args)
            .status();
        return finish("ctest", status, t0);
    }

    if cwd.join("Makefile").is_file() {
        let Some(target) = make_test_target() else {
            eprintln!("[tach] this Makefile has no `test` or `check` target, so no tests were run");
            return ExitCode::FAILURE;
        };
        // Exit 0 from `-q`: make would do nothing, typically because a file or
        // directory of that name exists and the target is not `.PHONY`.
        let idle = Command::new("make").args(["-q", target]).args(args).output();
        if idle.is_ok_and(|o| o.status.success()) {
            eprintln!(
                "[tach] `make {target}` has nothing to run, so no tests were run (if `{target}` is also a file or directory, add `.PHONY: {target}`)"
            );
            return ExitCode::FAILURE;
        }
        let mut cmd = vec!["make".to_string(), target.to_string()];
        cmd.extend_from_slice(args);
        return run_project_command(paths, &cmd);
    }

    eprintln!("[tach] no CMakeLists.txt or Makefile here, so there are no tests to run");
    ExitCode::from(2)
}

fn ctest_lists_nothing(output: &str) -> bool {
    output.lines().any(|l| l.trim() == "Total Tests: 0")
}

/// Ask make for its rule database (the goal does not exist, so nothing runs).
fn make_test_target() -> Option<&'static str> {
    let out = Command::new("make")
        .args(["-pRrq", "__tach_no_such_target__"])
        .env("LC_ALL", "C")
        .output()
        .ok()?;
    find_test_target(&String::from_utf8_lossy(&out.stdout))
}

fn find_test_target(database: &str) -> Option<&'static str> {
    ["test", "check"].into_iter().find(|target| {
        let mut previous = "";
        database.lines().any(|line| {
            let real = line
                .strip_prefix(target)
                .is_some_and(|rest| rest.starts_with(':'))
                && !previous.starts_with("# Not a target");
            previous = line;
            real
        })
    })
}

fn run_sys_syntax_check(paths: &ToolPaths, args: &[String]) -> ExitCode {
    let compiler = pick_sys_compiler(paths, is_cpp_file_arg(args));
    let t0 = Instant::now();
    let status = Command::new(&compiler)
        .arg("-fsyntax-only")
        .args(args)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status();
    finish(&format!("{} -fsyntax-only", compiler.display()), status, t0)
}

fn run_sys_compile(paths: &ToolPaths, args: &[String], release: bool) -> ExitCode {
    let compiler = pick_sys_compiler(paths, is_cpp_file_arg(args));
    let t0 = Instant::now();
    let mut cmd = Command::new(&compiler);
    if release && !args.iter().any(|a| a.starts_with("-O")) {
        cmd.arg("-O2");
    }
    apply_fast_linker_cc(&mut cmd, &compiler);
    cmd.args(args)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    finish(&compiler.display().to_string(), cmd.status(), t0)
}

fn run_cpp_project_build(paths: &ToolPaths, args: &[String], release: bool) -> ExitCode {
    let cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let build_cmd: Vec<String> = if !args.is_empty() && !args[0].starts_with('-') {
        args.to_vec()
    } else if cwd.join("CMakeLists.txt").is_file() {
        let mut v = vec!["cmake".to_string(), "--build".to_string(), "build".to_string()];
        if release {
            v.extend(["--config".to_string(), "Release".to_string()]);
        }
        v.extend_from_slice(args);
        v
    } else if cwd.join("Makefile").is_file() {
        let mut v = vec!["make".to_string(), make_jobs_flag()];
        v.extend_from_slice(args);
        v
    } else {
        eprintln!("[tach] pass C/C++ source files (e.g. `tach build main.cpp`) or run inside a CMake/Make project");
        return ExitCode::from(2);
    };

    run_project_command(paths, &build_cmd)
}

/// One job per core: a bare `-j` starts every job at once.
fn make_jobs_flag() -> String {
    let jobs = std::thread::available_parallelism().map_or(1, |n| n.get());
    format!("-j{jobs}")
}

fn run_project_command(paths: &ToolPaths, build_cmd: &[String]) -> ExitCode {
    let t0 = Instant::now();
    if let Some(mbx) = &paths.mbx {
        eprintln!("[tach] mbx exec -- {} (C/C++ shared cache)", build_cmd.join(" "));
        let status = Command::new(mbx)
            .arg("exec")
            .arg("--")
            .args(build_cmd)
            .stdin(Stdio::inherit())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit())
            .status();
        return finish("mbx exec", status, t0);
    }

    let status = Command::new(&build_cmd[0])
        .args(&build_cmd[1..])
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status();
    finish(&build_cmd[0], status, t0)
}

fn pick_sys_compiler(paths: &ToolPaths, cpp: bool) -> PathBuf {
    if cpp {
        paths
            .cxx
            .clone()
            .unwrap_or_else(|| PathBuf::from("c++"))
    } else {
        paths.cc.clone().unwrap_or_else(|| PathBuf::from("cc"))
    }
}

fn finish(label: &str, status: io::Result<std::process::ExitStatus>, t0: Instant) -> ExitCode {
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
    fn finds_make_test_targets() {
        assert_eq!(find_test_target("all:\n\ntest: all\n"), Some("test"));
        assert_eq!(find_test_target("check:\n"), Some("check"));
        assert_eq!(find_test_target("tests:\ntest-unit:\n"), None);
        // A `test/` directory that is only mentioned is not a target.
        assert_eq!(find_test_target("# Not a target:\ntest:\n"), None);
    }

    #[test]
    fn notices_an_empty_ctest_suite() {
        assert!(ctest_lists_nothing("Test project /b\n\nTotal Tests: 0\n"));
        assert!(!ctest_lists_nothing("  Test #1: a\n\nTotal Tests: 10\n"));
    }
}
