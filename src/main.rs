mod cache;
mod cpp;
mod detect;
mod linker;
mod outdated;
mod pins;
mod project;
mod router;
mod setup;
mod sha256;
mod tools;
mod ts;
mod update;

use std::env;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::Instant;

use cache::{clear_skip, find_nearest_root, find_workspace_root, is_skipped, list_skips, record_skip};
use detect::{Lang, detect_lang, extract_lang_flag};
use linker::{
    apply_fast_linker, build_target, cargo_config_target_dir, detect_fast_linker, is_host_target,
};
use project::{blaze_mismatch, min_rust_version, sets_dev_debug};
use setup::{Task, discover_or_offer};
use router::{
    CheckScope, check_scope, flag_value, has_power_flag, has_release_flag,
    is_blaze_unsupported_error, is_blaze_usage_error, release_flag, tool_args, without_flags,
    without_power_flag,
};
use tools::{
    ForgePlan, ToolPaths, bun_supports_check, list_rustup_toolchains, plan_forge, tool_version,
};

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn main() -> ExitCode {
    let raw_args: Vec<String> = env::args().skip(1).collect();
    if raw_args.is_empty() {
        print_help();
        return ExitCode::SUCCESS;
    }

    let (forced_lang, args) = match extract_lang_flag(&raw_args) {
        Ok(v) => v,
        Err(msg) => {
            eprintln!("[tach] {msg}");
            return ExitCode::from(2);
        }
    };
    if args.is_empty() {
        print_help();
        return ExitCode::SUCCESS;
    }

    let cmd = args[0].as_str();
    let rest = &args[1..];

    match cmd {
        "-h" | "--help" | "help" => {
            print_help();
            ExitCode::SUCCESS
        }
        "-V" | "--version" => {
            println!("tach {VERSION} (Tachyon multi-language build orchestrator)");
            ExitCode::SUCCESS
        }
        "doctor" => run_doctor(rest),
        "setup" => run_setup(),
        "update" => update::run_update(rest),
        "check" => dispatch_check(rest, forced_lang),
        "build" => dispatch_build(rest, forced_lang),
        "test" => dispatch_test(rest, forced_lang),
        "release" => dispatch_release(rest, forced_lang),
        "ship" => dispatch_ship(rest, forced_lang),
        "bench" => run_bench(rest, forced_lang),
        other => {
            let paths = ToolPaths::discover();
            let mut full_args = Vec::with_capacity(args.len());
            full_args.push(other.to_string());
            full_args.extend_from_slice(rest);
            run_mbx_or_cargo(&paths, &full_args, false, false)
        }
    }
}

fn print_help() {
    println!(
        "\
tach {VERSION} — Tachyon build orchestrator for Rust, TypeScript, and C/C++

USAGE:
  tach check [ARGS...]                 Fast type-check (Rust: Blaze->mbx | TS: ftl-ts->tsgo/bun/tsc | C/C++: ftlc->clang)
  tach build [ARGS...]                 Fast dev build  (Rust: mbx line-tables | TS: tsgo/tsc | C/C++: mbx exec / --ftl)
  tach test [ARGS...]                  Run tests       (Rust: mbx or Forge --release | TS: package.json script/vitest/jest/bun | C/C++: ctest/make test)
  tach release [ARGS...]               Fast optimized  (Rust: Forge zero-LLVM | TS: tsgo/tsc | C/C++: mbx exec)
  tach ship [ARGS...]                  Verified ship   (Rust: cargo+LLVM | TS: tsgo/tsc | C/C++: clang/gcc)
  tach bench <SUBCMD> [ARGS...]        Run any subcommand and print wall time
  tach update [all|rust|ts|cpp] [--latest] [--force] [--no-toolchain]  Install pinned SHA-256-verified tools (and Forge's minimal rustup toolchain)
  tach doctor [--online]               Inspect tools, outdated versions, linkers, skip-cache, and disk
  tach setup                           Print global install & mbx setup steps

GLOBAL FLAGS & ENV:
  --lang rust|ts|cpp (or TACH_LANG)    Override project language auto-detection
  TACH_LINKER=wild|mold|lld|default    Override fast linker injection (auto wild->mold->lld on Linux)
  TACH_NO_FALLBACK=1                   Disable automatic Blaze / ftl-ts / ftlc fallback
  TACH_NO_PROMPT=1                     Never offer to install missing tools
  TACH_NO_RUSTUP=1                     Skip automatic rustup toolchain install in `tach update`
  TACH_BLAZE, TACH_MBX, TACH_FORGE, TACH_FTL_TS, TACH_FTLC   Explicit binary paths"
    );
}

fn current_lang(args: &[String], forced: Option<Lang>) -> Lang {
    let cwd = env::current_dir().unwrap_or_else(|_| Path::new(".").to_path_buf());
    detect_lang(&cwd, args, forced)
}

fn dispatch_check(args: &[String], forced: Option<Lang>) -> ExitCode {
    let lang = current_lang(args, forced);
    let paths = discover_or_offer(lang, Task::Check, args);
    match lang {
        Lang::Rust => run_rust_check(&paths, args),
        Lang::TypeScript => ts::run_ts_check(&paths, args),
        Lang::Cpp => cpp::run_cpp_check(&paths, args),
    }
}

fn dispatch_build(args: &[String], forced: Option<Lang>) -> ExitCode {
    let lang = current_lang(args, forced);
    let paths = discover_or_offer(lang, Task::Build, args);
    match lang {
        Lang::Rust => run_rust_build(&paths, args),
        Lang::TypeScript => ts::run_ts_build(&paths, args, false),
        Lang::Cpp => cpp::run_cpp_build(&paths, args, false, false),
    }
}

fn dispatch_test(args: &[String], forced: Option<Lang>) -> ExitCode {
    let lang = current_lang(args, forced);
    let paths = discover_or_offer(lang, Task::Test, args);
    match lang {
        Lang::Rust => run_rust_test(&paths, args),
        Lang::TypeScript => ts::run_ts_test(&paths, args),
        Lang::Cpp => cpp::run_cpp_test(&paths, args),
    }
}

fn dispatch_release(args: &[String], forced: Option<Lang>) -> ExitCode {
    let lang = current_lang(args, forced);
    let paths = discover_or_offer(lang, Task::Release, args);
    match lang {
        Lang::Rust => run_rust_release(&paths, args),
        Lang::TypeScript => ts::run_ts_build(&paths, args, false),
        Lang::Cpp => cpp::run_cpp_build(&paths, args, true, false),
    }
}

fn dispatch_ship(args: &[String], forced: Option<Lang>) -> ExitCode {
    let paths = ToolPaths::discover();
    match current_lang(args, forced) {
        Lang::Rust => run_rust_ship(&paths, args),
        Lang::TypeScript => ts::run_ts_build(&paths, args, true),
        Lang::Cpp => cpp::run_cpp_build(&paths, args, true, true),
    }
}

fn run_rust_check(paths: &ToolPaths, args: &[String]) -> ExitCode {
    let has = |flag: &str| tool_args(args).iter().any(|a| a == flag);
    let (force_cargo, force_blaze, retry_blaze) =
        (has("--cargo"), has("--blaze"), has("--retry-blaze"));
    let clean_args = without_flags(args, &["--cargo", "--blaze", "--retry-blaze"]);
    let no_fallback = env::var("TACH_NO_FALLBACK").as_deref() == Ok("1");

    let scope = check_scope(&clean_args);
    let cwd = env::current_dir().unwrap_or_else(|_| Path::new(".").to_path_buf());
    let base = match scope {
        CheckScope::Dir(d) => cwd.join(d),
        CheckScope::File(f) => cwd
            .join(f)
            .parent()
            .and_then(|d| find_nearest_root(d, "Cargo.toml"))
            .unwrap_or(cwd),
        _ => cwd,
    };
    // What cargo is asked instead. It has no notion of checking one file.
    let single_file = matches!(scope, CheckScope::File(_));
    let cargo = |why: &str| {
        if !why.is_empty() {
            eprintln!("[tach] {why} -> mbx check");
        }
        let mut cargs = vec!["check".to_string()];
        match scope {
            CheckScope::CargoArgs => cargs.extend(without_flags(&clean_args, &["--fresh"])),
            CheckScope::Dir(_) | CheckScope::File(_) => {
                if single_file {
                    eprintln!("[tach] cargo cannot check a single file, so its whole package is checked");
                }
                cargs.push("--manifest-path".to_string());
                cargs.push(base.join("Cargo.toml").to_string_lossy().into_owned());
            }
            CheckScope::Workspace => {}
        }
        run_mbx_or_cargo(paths, &cargs, false, false)
    };

    if force_cargo {
        return cargo("");
    }
    if scope == CheckScope::CargoArgs {
        return cargo("cargo arguments given");
    }
    let Some(blaze) = &paths.blaze else {
        return cargo("blaze not found");
    };
    if !force_blaze && let Some(reason) = blaze_mismatch(&base) {
        return cargo(&format!(
            "blaze does not apply this project's compiler settings: {reason} (--blaze uses it anyway)"
        ));
    }

    let ws_root = find_workspace_root(&base);
    let blaze_ver = tool_version(blaze);
    if retry_blaze {
        clear_skip("blaze", &ws_root);
    } else if !no_fallback && !force_blaze && is_skipped("blaze", &ws_root, &blaze_ver) {
        return cargo(&format!(
            "skipping blaze (cached unsupported for {blaze_ver}; pass --retry-blaze to re-test)"
        ));
    }

    let t0 = Instant::now();
    let out = match Command::new(blaze).arg("check").args(&clean_args).output() {
        Ok(out) => out,
        Err(e) => return cargo(&format!("failed to launch blaze ({e})")),
    };
    if !out.status.success() && !no_fallback {
        let combined = format!(
            "{}\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        if is_blaze_usage_error(&combined) {
            return cargo("blaze does not accept these arguments");
        }
        if is_blaze_unsupported_error(&combined) {
            let code = cargo(&format!(
                "blaze could not check this in full ({:.2}s)",
                t0.elapsed().as_secs_f64()
            ));
            // Remember it only when cargo proves the project itself is fine: a
            // broken build script or a failed download says nothing lasting.
            if code == ExitCode::SUCCESS && !single_file && !combined.contains("not fetched:") {
                record_skip("blaze", &ws_root, &blaze_ver);
                eprintln!("[tach] blaze is skipped for this workspace until it updates");
            }
            return code;
        }
    }
    let _ = io::stdout().write_all(&out.stdout);
    let _ = io::stderr().write_all(&out.stderr);
    if out.status.success() {
        eprintln!(
            "[tach] blaze check ok in {:.2}s (types and borrows; rustc lints are not run)",
            t0.elapsed().as_secs_f64()
        );
    }
    exit_code_from_status(out.status.code())
}

fn run_rust_build(paths: &ToolPaths, args: &[String]) -> ExitCode {
    run_rust_dev(paths, "build", args)
}

fn run_rust_test(paths: &ToolPaths, args: &[String]) -> ExitCode {
    if has_release_flag(args)
        && let Some(code) = try_forge(paths, "test", &without_flags(args, &["--full-debug"]))
    {
        return code;
    }
    run_rust_dev(paths, "test", args)
}

fn run_rust_dev(paths: &ToolPaths, subcmd: &str, args: &[String]) -> ExitCode {
    let full_debug = tool_args(args).iter().any(|a| a == "--full-debug");
    let mut cargs = vec![subcmd.to_string()];
    cargs.extend(without_flags(
        &without_power_flag(args),
        &["--full-debug"],
    ));
    run_mbx_or_cargo(paths, &cargs, true, !full_debug && !has_release_flag(args))
}

fn run_rust_release(paths: &ToolPaths, args: &[String]) -> ExitCode {
    let mut full: Vec<String> = release_flag(args).iter().map(|s| s.to_string()).collect();
    full.extend_from_slice(args);
    if let Some(code) = try_forge(paths, "build", &full) {
        return code;
    }
    let mut full = without_power_flag(&full);
    full.insert(0, "build".to_string());
    run_mbx_or_cargo(paths, &full, true, false)
}

fn run_rust_ship(paths: &ToolPaths, args: &[String]) -> ExitCode {
    // Nothing of ours in a shipped binary: no fast linker either.
    let t0 = Instant::now();
    eprintln!("[tach] ship -> stock cargo build --release (LLVM)");
    let mut cmd = Command::new(&paths.cargo);
    cmd.arg("build")
        .args(release_flag(args))
        .args(args)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    finish_status("cargo --release (LLVM)", cmd.status(), t0)
}

fn run_bench(args: &[String], forced: Option<Lang>) -> ExitCode {
    if args.is_empty() {
        eprintln!("usage: tach bench <check|build|test|release|ship> [ARGS...]");
        return ExitCode::from(2);
    }
    let lang = current_lang(&args[1..], forced);
    // Any question about missing tools comes before the clock starts.
    let task = match args[0].as_str() {
        "check" => Some(Task::Check),
        "build" => Some(Task::Build),
        "test" => Some(Task::Test),
        "release" => Some(Task::Release),
        _ => None,
    };
    if let Some(task) = task {
        discover_or_offer(lang, task, &args[1..]);
    }
    let t0 = Instant::now();
    let code = match args[0].as_str() {
        "check" => dispatch_check(&args[1..], Some(lang)),
        "build" => dispatch_build(&args[1..], Some(lang)),
        "test" => dispatch_test(&args[1..], Some(lang)),
        "release" => dispatch_release(&args[1..], Some(lang)),
        "ship" => dispatch_ship(&args[1..], Some(lang)),
        other => {
            eprintln!("tach bench: unknown subcommand `{other}`");
            return ExitCode::from(2);
        }
    };
    eprintln!(
        "[tach bench] ({}) total wall time: {:.2}s",
        lang.label(),
        t0.elapsed().as_secs_f64()
    );
    code
}

/// Run a release build or test through Forge, or return `None` (after saying
/// why) when Forge has no backend for the compiler this build must use.
fn try_forge(paths: &ToolPaths, subcmd: &str, args: &[String]) -> Option<ExitCode> {
    let fallback = |reason: &str| {
        eprintln!("[tach] not using forge: {reason} -> release {subcmd} with LLVM");
        None
    };
    let Some(forge) = &paths.forge else {
        return fallback("forge not found");
    };
    let cwd = env::current_dir().unwrap_or_else(|_| Path::new(".").to_path_buf());
    let target = build_target(args, &cwd).filter(|t| !is_host_target(t));
    let min_rust = min_rust_version(&find_workspace_root(&cwd));
    let plan = plan_forge(paths.forge_home.as_deref(), target.as_deref(), min_rust);
    let toolchain = match plan {
        ForgePlan::Use(tc) => tc,
        ForgePlan::Skip(reason) => return fallback(&reason),
    };

    let t0 = Instant::now();
    let mut cmd = Command::new(forge);
    cmd.arg(subcmd);
    if !has_power_flag(tool_args(args)) {
        cmd.args(["--power", "max"]);
    }
    cmd.args(args);
    if let Some(fh) = &paths.forge_home {
        cmd.env("FORGE_HOME", fh);
    }
    match &toolchain {
        Some(tc) => {
            cmd.env("RUSTUP_TOOLCHAIN", tc);
            eprintln!("[tach] forge {subcmd} (toolchain {tc}, zero LLVM)");
        }
        None => eprintln!("[tach] forge {subcmd} (zero LLVM)"),
    }
    let _linker_guard = apply_fast_linker(&mut cmd);
    cmd.stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    Some(finish_status(&format!("forge {subcmd}"), cmd.status(), t0))
}

fn run_mbx_or_cargo(
    paths: &ToolPaths,
    args: &[String],
    print_timer: bool,
    fast_debug: bool,
) -> ExitCode {
    let t0 = Instant::now();
    let force_mbx = env::var("TACH_MBX_ALWAYS").as_deref() == Ok("1");
    let custom_target_dir = !force_mbx && has_custom_target_dir(args);
    let (bin, label): (&Path, &str) = match (&paths.mbx, custom_target_dir) {
        (Some(_), true) => {
            eprintln!("[tach] custom target-dir configured -> cargo (skipping mbx)");
            (paths.cargo.as_path(), "cargo")
        }
        (Some(mbx), false) => (mbx.as_path(), "mbx"),
        (None, _) => (paths.cargo.as_path(), "cargo"),
    };
    let mut cmd = Command::new(bin);
    cmd.args(args)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    let cwd = env::current_dir().unwrap_or_else(|_| Path::new(".").to_path_buf());
    if fast_debug && env::var_os("CARGO_PROFILE_DEV_DEBUG").is_none() && !sets_dev_debug(&cwd) {
        cmd.env("CARGO_PROFILE_DEV_DEBUG", "line-tables-only");
    }
    let _linker_guard = apply_fast_linker(&mut cmd);
    let status = cmd.status();
    if print_timer {
        finish_status(label, status, t0)
    } else {
        match status {
            Ok(s) => exit_code_from_status(s.code()),
            Err(e) => {
                eprintln!("[tach] failed to run {label}: {e}");
                ExitCode::FAILURE
            }
        }
    }
}

/// Returns true if the caller or workspace explicitly manages its own Cargo target
/// directory (`CARGO_TARGET_DIR`, `--target-dir`, or `.cargo/config(.toml)` `target-dir`),
/// so `tach` avoids letting `mbx` create a second competing target dir inside the checkout.
fn has_custom_target_dir(args: &[String]) -> bool {
    if env::var("CARGO_TARGET_DIR")
        .map(|v| !v.trim().is_empty())
        .unwrap_or(false)
    {
        return true;
    }
    if flag_value(args, "--target-dir").is_some() {
        return true;
    }
    let cwd = env::current_dir().unwrap_or_else(|_| Path::new(".").to_path_buf());
    cargo_config_target_dir(&cwd).is_some()
}

fn finish_status(
    label: &str,
    status: io::Result<std::process::ExitStatus>,
    t0: Instant,
) -> ExitCode {
    match status {
        Ok(s) => {
            let secs = t0.elapsed().as_secs_f64();
            if s.success() {
                eprintln!("[tach] {label} finished in {secs:.2}s");
            } else {
                eprintln!("[tach] {label} failed after {secs:.2}s");
            }
            exit_code_from_status(s.code())
        }
        Err(e) => {
            eprintln!("[tach] failed to launch {label}: {e}");
            ExitCode::FAILURE
        }
    }
}

fn exit_code_from_status(code: Option<i32>) -> ExitCode {
    match code {
        Some(0) => ExitCode::SUCCESS,
        Some(c) if (1..=255).contains(&c) => ExitCode::from(c as u8),
        _ => ExitCode::FAILURE,
    }
}

fn run_doctor(args: &[String]) -> ExitCode {
    let online = match args {
        [] => false,
        [flag] if flag == "--online" => true,
        _ => {
            eprintln!("usage: tach doctor [--online]");
            return ExitCode::from(2);
        }
    };
    let paths = ToolPaths::discover();
    let cwd = env::current_dir().unwrap_or_else(|_| Path::new(".").to_path_buf());
    let detected = detect_lang(&cwd, &[], None);
    println!(
        "Tachyon (`tach`) v{VERSION} doctor (detected cwd lang: {})\n",
        detected.label()
    );

    println!("Rust:");
    print_tool("blaze  ", paths.blaze.as_deref());
    print_tool("mbx    ", paths.mbx.as_deref());
    print_tool("forge  ", paths.forge.as_deref());
    if let Some(fh) = &paths.forge_home {
        let note = match plan_forge(Some(fh), None, min_rust_version(&find_workspace_root(&cwd))) {
            ForgePlan::Use(Some(tc)) => format!("toolchain here: {tc}"),
            ForgePlan::Use(None) => "matches the rustc on PATH".to_string(),
            ForgePlan::Skip(reason) => {
                format!("`tach release` uses LLVM here: {reason}")
            }
        };
        println!("           FORGE_HOME={} ({note})", fh.display());
    }
    print_tool("cargo  ", Some(&paths.cargo));
    if cfg!(target_os = "linux") {
        match detect_fast_linker() {
            Some(l) => println!("  [ok]   linker  -> {} ({})", l.name, l.path.display()),
            None => println!(
                "  [hint] linker  -> default GNU ld (run `tach update rust` for `wild` + `mold`)"
            ),
        }
    } else if cfg!(target_os = "macos") {
        match detect_fast_linker() {
            Some(l) => println!(
                "  [ok]   linker  -> {} ({}, via TACH_LINKER)",
                l.name,
                l.path.display()
            ),
            None => println!("  [ok]   linker  -> Apple ld-prime (fast native Mach-O linker)"),
        }
    }

    println!("\nTypeScript:");
    print_tool("ftl-ts ", paths.ftl_ts.as_deref());
    print_tool("tsgo   ", paths.tsgo.as_deref());
    match &paths.bun {
        Some(b) => {
            let check_note = if bun_supports_check(b) {
                "bun check ok"
            } else {
                "upgrade to 1.5+ for `bun check`"
            };
            println!(
                "  [ok]   bun     -> {} ({}, {})",
                b.display(),
                tool_version(b),
                check_note
            );
        }
        None => println!("  [miss] bun     -> not found"),
    }
    print_tool("tsc    ", paths.tsc.as_deref());

    println!("\nC / C++:");
    print_tool("ftlc   ", paths.ftlc.as_deref());
    print_tool("cc     ", paths.cc.as_deref());
    print_tool("c++    ", paths.cxx.as_deref());

    outdated::print_report(&paths, online);

    for tool in ["blaze", "ftl-ts"] {
        let skips = list_skips(tool);
        if !skips.is_empty() {
            println!("\n{tool} fallback cache (auto-clears on update):");
            for s in skips {
                println!("  - {s}");
            }
        }
    }

    let toolchains = list_rustup_toolchains();
    if !toolchains.is_empty() {
        println!("\nrustup toolchains:");
        for tc in toolchains {
            println!("  - {tc}");
        }
    }

    if let Ok(out) = Command::new("df").args(["-h", "."]).output() {
        let s = String::from_utf8_lossy(&out.stdout);
        if let Some(line) = s.lines().nth(1) {
            println!("\ndisk: {line}");
        }
    }

    if let Some(mbx) = &paths.mbx {
        print_mbx_disk_budget(mbx);
    }

    ExitCode::SUCCESS
}

fn print_mbx_disk_budget(mbx: &Path) {
    let Ok(out) = Command::new(mbx).arg("doctor").output() else {
        return;
    };
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let Some((budget_bytes, budget_label)) = parse_mbx_doctor_budget(&text) else {
        return;
    };
    let cache_dir = parse_mbx_doctor_cache_dir(&text);
    let probe_path = cache_dir
        .as_deref()
        .filter(|p| p.exists())
        .unwrap_or_else(|| Path::new("."));
    let avail_bytes = df_available_bytes(probe_path);

    match avail_bytes {
        Some(avail) => {
            let avail_label = format_gib(avail);
            println!("mbx cache budget: {budget_label} ({avail_label} free)");
            if budget_bytes > avail {
                println!(
                    "  [warn] mbx cache budget ({budget_label}) exceeds free disk space ({avail_label}); cap it with `mbx settings set gc.max_total_size <size>`"
                );
            }
        }
        None => println!("mbx cache budget: {budget_label}"),
    }
}

fn parse_mbx_doctor_budget(output: &str) -> Option<(u64, String)> {
    for line in output.lines() {
        let Some(idx) = line.find(" budget") else {
            continue;
        };
        let before = line[..idx].trim_end();
        let mut tokens = before.split_whitespace().rev();
        let unit = tokens.next()?;
        let num_str = tokens.next()?;
        let num: f64 = num_str.parse().ok()?;
        let mult: f64 = match unit.to_ascii_lowercase().as_str() {
            "b" => 1.0,
            "kib" | "k" => 1024.0,
            "kb" => 1_000.0,
            "mib" | "m" => 1024.0 * 1024.0,
            "mb" => 1_000_000.0,
            "gib" | "g" => 1024.0 * 1024.0 * 1024.0,
            "gb" => 1_000_000_000.0,
            "tib" | "t" => 1024.0 * 1024.0 * 1024.0 * 1024.0,
            "tb" => 1_000_000_000_000.0,
            _ => continue,
        };
        if num >= 0.0 {
            return Some(((num * mult).round() as u64, format!("{num_str} {unit}")));
        }
    }
    None
}

fn parse_mbx_doctor_cache_dir(output: &str) -> Option<PathBuf> {
    for line in output.lines() {
        let trimmed = line.trim();
        let rest = trimmed
            .strip_prefix("ok")
            .or_else(|| trimmed.strip_prefix("warn"))
            .map(str::trim_start)
            .unwrap_or("");
        let Some(after_cache) = rest.strip_prefix("cache") else {
            continue;
        };
        if !after_cache.starts_with(char::is_whitespace) {
            continue;
        }
        let body = after_cache.trim();
        let path_str = body.split(" is ").next().unwrap_or(body).trim();
        if !path_str.is_empty() {
            return Some(PathBuf::from(path_str));
        }
    }
    None
}

fn df_available_bytes(path: &Path) -> Option<u64> {
    let out = Command::new("df").arg("-Pk").arg(path).output().ok()?;
    if !out.status.success() {
        return None;
    }
    parse_df_pk_available_bytes(&String::from_utf8_lossy(&out.stdout))
}

fn parse_df_pk_available_bytes(stdout: &str) -> Option<u64> {
    let data = stdout.lines().nth(1)?;
    let avail_kib: u64 = data.split_whitespace().nth(3)?.parse().ok()?;
    avail_kib.checked_mul(1024)
}

fn format_gib(bytes: u64) -> String {
    let gib = bytes as f64 / (1024.0 * 1024.0 * 1024.0);
    format!("{gib:.1} GiB")
}

fn print_tool(label: &str, path: Option<&Path>) {
    match path {
        Some(p) => println!("  [ok]   {label} -> {} ({})", p.display(), tool_version(p)),
        None => println!("  [miss] {label} -> not found (optional)"),
    }
}

fn run_setup() -> ExitCode {
    let paths = ToolPaths::discover();
    println!("Tachyon setup guide:\n");
    println!("1. Install `tach` globally into ~/.cargo/bin:");
    println!("   cargo install --path \"{}\"", env!("CARGO_MANIFEST_DIR"));
    println!("\n2. Pull prebuilt tools (Rust + TypeScript + C/C++):");
    println!("   tach update          # or: tach update rust | ts | cpp");
    println!("\n3. Enable mbx globally so plain `cargo` + rust-analyzer share worktree caches:");
    match &paths.mbx {
        Some(mbx) => println!("   \"{}\" setup --yes", mbx.display()),
        None => println!("   mbx setup --yes"),
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_build_target_dir_in_cargo_config() {
        let cfg = r#"
[build]
# shared cache
target-dir = "/var/cache/cargo-target"

[net]
offline = false
"#;
        assert_eq!(
            project::toml_value(cfg, "build", "target-dir").as_deref(),
            Some("/var/cache/cargo-target")
        );

        let other = r#"
[target.x86_64-unknown-linux-gnu]
linker = "clang"
"#;
        assert_eq!(project::toml_value(other, "build", "target-dir"), None);

        let commented = r#"
[build]
# target-dir = "/tmp/foo"
"#;
        assert_eq!(project::toml_value(commented, "build", "target-dir"), None);
    }

    #[test]
    fn parses_mbx_doctor_budget_and_cache_dir() {
        let sample = "\
mbx 2.7.1
  ok  cache        /Users/tyler/Library/Application Support/mbx is writable
  ok  config       20.0 GiB budget, automatic gc enabled, managed targets enabled
";
        assert_eq!(
            parse_mbx_doctor_budget(sample),
            Some((20 * 1024 * 1024 * 1024, "20.0 GiB".to_string()))
        );
        assert_eq!(
            parse_mbx_doctor_cache_dir(sample),
            Some(PathBuf::from(
                "/Users/tyler/Library/Application Support/mbx"
            ))
        );
        assert_eq!(
            parse_mbx_doctor_budget("  ok  config       85 GiB budget, automatic gc enabled\n"),
            Some((85 * 1024 * 1024 * 1024, "85 GiB".to_string()))
        );
        assert_eq!(parse_mbx_doctor_budget("no budget here"), None);
    }

    #[test]
    fn parses_df_pk_available_bytes() {
        let df_out = "\
Filesystem   1024-blocks      Used Available Capacity Mounted on
/dev/disk3s1   482797652 450391596   6355496    99%   /System/Volumes/Data
";
        assert_eq!(parse_df_pk_available_bytes(df_out), Some(6_355_496 * 1024));
    }
}
