use std::env;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::Instant;

use crate::detect::{has_cpp_source_args, has_makefile, is_cpp_file_arg, is_cpp_source};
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
            let t0 = Instant::now();
            let output = ftlc_check_each(ftlc, &clean_args);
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

/// Compile each source on its own, without linking: a file needs no `main`
/// to be correct. Stops at the first failure; the
/// output is that of every file compiled.
fn ftlc_check_each(ftlc: &Path, args: &[String]) -> io::Result<std::process::Output> {
    let (sources, flags) = split_sources(args);
    let tmp = env::temp_dir().join(format!("tach-ftlc-check-{}.o", std::process::id()));
    let mut all: Option<std::process::Output> = None;
    for src in sources {
        let out = Command::new(ftlc)
            .args(&flags)
            .arg("-c")
            .arg(&src)
            .arg("-o")
            .arg(&tmp)
            .output();
        let _ = std::fs::remove_file(&tmp);
        let mut out = out?;
        if let Some(before) = all.take() {
            out.stdout.splice(0..0, before.stdout);
            out.stderr.splice(0..0, before.stderr);
        }
        if !out.status.success() {
            return Ok(out);
        }
        all = Some(out);
    }
    all.ok_or_else(|| io::Error::other("no source files"))
}

/// Source files, and the flags that matter to compiling them (`-c`, `-o` and
/// its value are replaced by the check's own).
fn split_sources(args: &[String]) -> (Vec<String>, Vec<String>) {
    let (mut sources, mut flags) = (Vec::new(), Vec::new());
    let mut iter = args.iter();
    while let Some(a) = iter.next() {
        if a == "-o" {
            iter.next();
        } else if is_cpp_source(a) {
            sources.push(a.clone());
        } else if a != "-c" && !(a.starts_with("-o") && a.len() > 2) {
            flags.push(a.clone());
        }
    }
    (sources, flags)
}

/// C/C++ build / release / ship:
/// - `ship == true`: ALWAYS uses system `clang`/`gcc` (never FTLC).
/// - Direct `.c`/`.cpp` files: uses `ftlc` (unless `ship`) with fallback to `clang`/`gcc`.
/// - CMake/Make projects: runs through `mbx exec` (caches C/C++ objects across worktrees).
pub fn run_cpp_build(paths: &ToolPaths, args: &[String], release: bool, ship: bool) -> ExitCode {
    let want_ftl = !ship && args.iter().any(|a| a == "--ftl");
    let clean_args: Vec<String> = args
        .iter()
        .filter(|a| a.as_str() != "--ftl")
        .cloned()
        .collect();

    if want_ftl && !has_cpp_source_args(&clean_args) {
        eprintln!("[tach] --ftl needs source files (`tach build --ftl main.c`); FTLC does not build CMake/Make projects");
        return ExitCode::from(2);
    }

    if has_cpp_source_args(&clean_args) {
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
                        return run_sys_compile(paths, &clean_args, release, ship);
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
        return run_sys_compile(paths, &clean_args, release, ship);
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

    match find_project() {
        Some((root, Project::CMake)) => {
            let built = run_cpp_project_build(paths, &[], false);
            if built != ExitCode::SUCCESS {
                return built;
            }
            let ctest = |list: bool| {
                let mut cmd = Command::new("ctest");
                cmd.current_dir(root.join("build")).args(["-C", "Debug"]);
                cmd.arg(if list { "-N" } else { "--output-on-failure" }).args(args);
                cmd
            };
            // CTest itself passes when a filter matches nothing.
            if let Ok(out) = ctest(true).output()
                && !ctest_will_run(&String::from_utf8_lossy(&out.stdout))
            {
                eprintln!("[tach] CTest has no enabled tests to run here, so nothing was tested");
                return ExitCode::FAILURE;
            }
            let t0 = Instant::now();
            finish("ctest", ctest(false).status(), t0)
        }
        Some((root, Project::Make)) => {
            let target = match make_test_target(&root) {
                Ok(t) => t,
                Err(why) => {
                    eprintln!("[tach] {why}, so no tests were run");
                    return ExitCode::FAILURE;
                }
            };
            let mut cmd = vec!["make".to_string(), target.to_string()];
            cmd.extend_from_slice(args);
            run_make_test(paths, &cmd, &root)
        }
        None => {
            eprintln!("[tach] no CMakeLists.txt or Makefile here, so there are no tests to run");
            ExitCode::from(2)
        }
    }
}

/// Run `make <target>`, and fail when make says it had nothing to do.
fn run_make_test(paths: &ToolPaths, cmd: &[String], dir: &Path) -> ExitCode {
    // Only a target that exists as a file can be "up to date"; keep the
    // terminal attached (colours, progress) for every other one.
    if !dir.join(&cmd[1]).exists() {
        return run_project_command(paths, cmd, dir);
    }
    let t0 = Instant::now();
    let child = Command::new(&cmd[0])
        .args(&cmd[1..])
        .current_dir(dir)
        .env("LC_MESSAGES", "C")
        .stdout(Stdio::piped())
        .spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(e) => return finish("make", Err(e), t0),
    };
    let mut idle = false;
    if let Some(out) = child.stdout.take() {
        for line in io::BufReader::new(out).split(b'\n').map_while(Result::ok) {
            idle |= says_up_to_date(&String::from_utf8_lossy(&line), &cmd[1]);
            let _ = io::stdout().write_all(&line);
            let _ = io::stdout().write_all(b"\n");
        }
    }
    let code = finish("make", child.wait(), t0);
    if idle && code == ExitCode::SUCCESS {
        eprintln!(
            "[tach] make ran no tests: `{0}` is also a file or directory here (add `.PHONY: {0}`)",
            cmd[1]
        );
        return ExitCode::FAILURE;
    }
    code
}

/// "make: `test' is up to date." (quotes differ between versions)
fn says_up_to_date(line: &str, target: &str) -> bool {
    let quoted = ["`", "'"].iter().any(|q| line.contains(&format!("{q}{target}'")));
    line.contains("make") && quoted && (line.contains("is up to date") || line.contains("Nothing to be done"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Project {
    CMake,
    Make,
}

fn find_project() -> Option<(PathBuf, Project)> {
    project_above(&env::current_dir().ok()?)
}

/// The project `cwd` is in. CMake projects have a `CMakeLists.txt` in most of
/// their directories: theirs is the nearest with a configured `build`, else the
/// topmost of the unbroken chain.
fn project_above(cwd: &Path) -> Option<(PathBuf, Project)> {
    let is_cmake = |d: &Path| d.join("CMakeLists.txt").is_file();
    let start = cwd.ancestors().find(|d| is_cmake(d) || has_makefile(d))?;
    if !is_cmake(start) {
        return Some((start.to_path_buf(), Project::Make));
    }
    let chain: Vec<&Path> = start.ancestors().take_while(|d| is_cmake(d)).collect();
    let root = start
        .ancestors()
        .find(|d| is_cmake(d) && d.join("build/CMakeCache.txt").is_file())
        .or(chain.last().copied())?;
    Some((root.to_path_buf(), Project::CMake))
}

/// From `ctest -N`: whether any listed test is enabled. Unknown output counts
/// as yes, so that the real run decides.
fn ctest_will_run(listing: &str) -> bool {
    if listing.lines().any(|l| l.trim() == "Total Tests: 0") {
        return false;
    }
    let mut tests = listing
        .lines()
        .map(str::trim)
        .filter(|l| l.starts_with("Test") && l.contains('#'))
        .peekable();
    tests.peek().is_none() || tests.any(|l| !l.ends_with("(Disabled)"))
}

/// The Makefile's test target, or why there is none that would do anything.
/// Asks make for its rule database: the goal does not exist, so nothing runs.
fn make_test_target(root: &Path) -> Result<&'static str, String> {
    let out = Command::new("make")
        .current_dir(root)
        .args(["-pRrq", "__tach_no_such_target__"])
        .env("LC_ALL", "C")
        .output()
        .map_err(|e| format!("cannot run make ({e})"))?;
    pick_test_target(&String::from_utf8_lossy(&out.stdout), |t| {
        root.join(t).exists()
    })
}

fn pick_test_target(
    database: &str,
    exists: impl Fn(&str) -> bool,
) -> Result<&'static str, String> {
    let lines: Vec<&str> = database.lines().collect();
    let phony: Vec<&str> = lines
        .iter()
        .filter_map(|l| l.strip_prefix(".PHONY:"))
        .flat_map(str::split_whitespace)
        .collect();
    for target in ["test", "check"] {
        let rule = lines.iter().enumerate().find_map(|(i, line)| {
            let needs = line.strip_prefix(target)?.strip_prefix(':')?;
            (i == 0 || !lines[i - 1].starts_with("# Not a target")).then_some((i, needs))
        });
        let Some((at, needs)) = rule else {
            continue;
        };
        let has_needs = !needs.trim_matches(':').trim().is_empty();
        // With prerequisites it depends on them: `run_make_test` sees to it.
        if exists(target) && !phony.contains(&target) && !has_needs {
            return Err(format!(
                "a file or directory named `{target}` makes `make {target}` do nothing (add `.PHONY: {target}`)"
            ));
        }
        // The comment is there whatever `.RECIPEPREFIX` is.
        let has_recipe = lines[at + 1..]
            .iter()
            .take_while(|l| !l.is_empty())
            .any(|l| l.starts_with('\t') || l.contains("to execute"));
        if !has_recipe && !has_needs {
            return Err(format!("the Makefile's `{target}` target is empty"));
        }
        return Ok(target);
    }
    Err("this Makefile has no `test` or `check` target".to_string())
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

fn run_sys_compile(paths: &ToolPaths, args: &[String], release: bool, ship: bool) -> ExitCode {
    let compiler = pick_sys_compiler(paths, is_cpp_file_arg(args));
    let t0 = Instant::now();
    let mut cmd = Command::new(&compiler);
    if release && !args.iter().any(|a| a.starts_with("-O")) {
        cmd.arg("-O2");
    }
    if !ship {
        apply_fast_linker_cc(&mut cmd, &compiler, args);
    }
    cmd.args(args)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    finish(&compiler.display().to_string(), cmd.status(), t0)
}

fn run_cpp_project_build(paths: &ToolPaths, args: &[String], release: bool) -> ExitCode {
    if args.first().is_some_and(|a| !a.starts_with('-')) {
        let cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        return run_project_command(paths, args, &cwd);
    }
    let Some((root, kind)) = find_project() else {
        eprintln!("[tach] pass C/C++ source files (e.g. `tach build main.cpp`) or run inside a CMake/Make project");
        return ExitCode::from(2);
    };
    let mut cmd: Vec<String> = match kind {
        Project::CMake => {
            if release && let Err(why) = release_build_type(&root) {
                eprintln!("[tach] {why}");
                return ExitCode::FAILURE;
            }
            let config = if release { "Release" } else { "Debug" };
            ["cmake", "--build", "build", "--config", config]
                .map(String::from)
                .to_vec()
        }
        Project::Make => {
            if release {
                eprintln!("[tach] the Makefile decides how this is optimized");
            }
            vec!["make".to_string(), make_jobs_flag()]
        }
    };
    cmd.extend_from_slice(args);
    run_project_command(paths, &cmd, &root)
}

/// `--config Release` means nothing to Makefile and Ninja generators, which
/// build what `build/` was configured for: do not pass a debug build off as a
/// release one.
fn release_build_type(root: &Path) -> Result<(), String> {
    let cache = std::fs::read_to_string(root.join("build/CMakeCache.txt")).unwrap_or_default();
    let value = |name: &str| {
        cache.lines().find_map(|l| {
            let (key, val) = l.split_once('=')?;
            (key.split(':').next() == Some(name)).then(|| val.trim())
        })
    };
    if value("CMAKE_CONFIGURATION_TYPES").is_some_and(|v| !v.is_empty()) {
        return Ok(());
    }
    match value("CMAKE_BUILD_TYPE") {
        Some(t) if t.eq_ignore_ascii_case("debug") => Err(
            "build/ is configured as Debug, so this would not be a release build; run `cmake -S . -B build -DCMAKE_BUILD_TYPE=Release` first".to_string(),
        ),
        Some("") => {
            eprintln!("[tach] warning: build/ has no CMAKE_BUILD_TYPE, so it may not be optimized");
            Ok(())
        }
        _ => Ok(()),
    }
}

/// One job per core: a bare `-j` starts every job at once.
fn make_jobs_flag() -> String {
    let jobs = std::thread::available_parallelism().map_or(1, |n| n.get());
    format!("-j{jobs}")
}

fn run_project_command(paths: &ToolPaths, build_cmd: &[String], dir: &Path) -> ExitCode {
    let t0 = Instant::now();
    if let Some(mbx) = &paths.mbx {
        eprintln!("[tach] mbx exec -- {} (C/C++ shared cache)", build_cmd.join(" "));
        let status = Command::new(mbx)
            .current_dir(dir)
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
        .current_dir(dir)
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
        let pick = |db: &str| pick_test_target(db, |_| false).ok();
        assert_eq!(pick("all:\n\ntest: all\n"), Some("test"));
        assert_eq!(pick("check:\n#  recipe:\n\t./run\n"), Some("check"));
        assert_eq!(pick("tests:\ntest-unit:\n"), None);
        assert_eq!(pick("test:\n#  File does not exist.\n\n\tother\n"), None);
        // A `test/` directory that is only mentioned is not a target.
        assert_eq!(pick("# Not a target:\ntest:\n"), None);
        // One that hides the target is fine only for a phony target.
        let db = "test:\n\t./run\n";
        assert!(pick_test_target(db, |_| true).is_err());
        assert!(pick_test_target("test: all\n\t./run\n", |_| true).is_ok());
        assert!(says_up_to_date("make: `test' is up to date.", "test"));
        assert!(says_up_to_date("make: 'test' is up to date.", "test"));
        assert!(!says_up_to_date("make: 'tests' is up to date.", "test"));
        assert!(pick_test_target(&format!(".PHONY: all test\n\n{db}"), |_| true).is_ok());
    }

    #[test]
    fn notices_when_ctest_has_nothing_to_run() {
        assert!(!ctest_will_run("Test project /b\n\nTotal Tests: 0\n"));
        assert!(!ctest_will_run("  Test #1: a (Disabled)\n\nTotal Tests: 1\n"));
        assert!(ctest_will_run("  Test #1: a (Disabled)\n  Test #2: b\n\nTotal Tests: 2\n"));
        assert!(ctest_will_run("Total Tests: 10\n"));
    }

    #[test]
    fn finds_the_project_from_a_subdirectory() {
        let dir = env::temp_dir().join(format!("tach-cpp-root-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let sub = dir.join("src/lib");
        std::fs::create_dir_all(&sub).unwrap();
        for d in [dir.clone(), dir.join("src"), sub.clone()] {
            std::fs::write(d.join("CMakeLists.txt"), "").unwrap();
        }
        assert_eq!(project_above(&sub), Some((dir.clone(), Project::CMake)));

        // `add_subdirectory(src/lib)`: nothing in `src`, but a configured build.
        std::fs::remove_file(dir.join("src/CMakeLists.txt")).unwrap();
        std::fs::create_dir_all(dir.join("build")).unwrap();
        std::fs::write(dir.join("build/CMakeCache.txt"), "").unwrap();
        assert_eq!(project_above(&sub), Some((dir.clone(), Project::CMake)));

        let cache = |text: &str| {
            std::fs::create_dir_all(dir.join("build")).unwrap();
            std::fs::write(dir.join("build/CMakeCache.txt"), text).unwrap();
            release_build_type(&dir).is_ok()
        };
        assert!(!cache("CMAKE_BUILD_TYPE:STRING=Debug\n"));
        assert!(cache("CMAKE_BUILD_TYPE:STRING=Release\n"));
        assert!(cache(
            "CMAKE_BUILD_TYPE:STRING=Debug\nCMAKE_CONFIGURATION_TYPES:STRING=Debug;Release\n"
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn separates_sources_from_flags() {
        let v = |s: &str| -> Vec<String> { s.split_whitespace().map(String::from).collect() };
        assert_eq!(
            split_sources(&v("-c a.c -Iinc b.cpp -o out -O2")),
            (v("a.c b.cpp"), v("-Iinc -O2"))
        );
    }
}
