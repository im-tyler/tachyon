mod cache;
mod cpp;
mod detect;
mod linker;
mod pins;
mod router;
mod sha256;
mod tools;
mod ts;
mod update;

use std::env;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::Instant;

use cache::{clear_skip, find_workspace_root, is_skipped, list_skips, record_skip};
use detect::{Lang, detect_lang, extract_lang_flag};
use linker::{apply_fast_linker, cargo_config_target_dir, detect_fast_linker};
use router::{
    has_cargo_only_check_flags, has_power_flag, is_blaze_unsupported_error, is_blaze_usage_error,
};
use tools::{
    ToolPaths, bun_supports_check, forge_backends, list_rustup_toolchains, pick_forge_toolchain,
    tool_version, toolchain_has_forge_backend,
};

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn main() -> ExitCode {
    let raw_args: Vec<String> = env::args().skip(1).collect();
    if raw_args.is_empty() {
        print_help();
        return ExitCode::SUCCESS;
    }

    let (forced_lang, args) = extract_lang_flag(&raw_args);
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
        "doctor" => run_doctor(),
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
  tach test [ARGS...]                  Run tests       (Rust: mbx or Forge --release | TS: bun/npm test)
  tach release [ARGS...]               Fast optimized  (Rust: Forge zero-LLVM | TS: tsgo/tsc | C/C++: mbx exec)
  tach ship [ARGS...]                  Verified ship   (Rust: cargo+LLVM | TS: tsgo/tsc | C/C++: clang/gcc)
  tach bench <SUBCMD> [ARGS...]        Run any subcommand and print wall time
  tach update [all|rust|ts|cpp] [--latest] [--no-toolchain]  Install pinned SHA-256-verified tools (and Forge's minimal rustup toolchain)
  tach doctor                          Inspect detected tools, linkers, skip-cache, and disk
  tach setup                           Print global install & mbx setup steps

GLOBAL FLAGS & ENV:
  --lang rust|ts|cpp (or TACH_LANG)    Override project language auto-detection
  TACH_LINKER=wild|mold|lld|default    Override fast linker injection (auto wild->mold->lld on Linux)
  TACH_NO_FALLBACK=1                   Disable automatic Blaze / ftl-ts / ftlc fallback
  TACH_NO_RUSTUP=1                     Skip automatic rustup toolchain install in `tach update`
  TACH_BLAZE, TACH_MBX, TACH_FORGE, TACH_FTL_TS, TACH_FTLC   Explicit binary paths"
    );
}

fn current_lang(args: &[String], forced: Option<Lang>) -> Lang {
    let cwd = env::current_dir().unwrap_or_else(|_| Path::new(".").to_path_buf());
    detect_lang(&cwd, args, forced)
}

fn dispatch_check(args: &[String], forced: Option<Lang>) -> ExitCode {
    let paths = ToolPaths::discover();
    match current_lang(args, forced) {
        Lang::Rust => run_rust_check(&paths, args),
        Lang::TypeScript => ts::run_ts_check(&paths, args),
        Lang::Cpp => cpp::run_cpp_check(&paths, args),
    }
}

fn dispatch_build(args: &[String], forced: Option<Lang>) -> ExitCode {
    let paths = ToolPaths::discover();
    match current_lang(args, forced) {
        Lang::Rust => run_rust_build(&paths, args),
        Lang::TypeScript => ts::run_ts_build(&paths, args, false),
        Lang::Cpp => cpp::run_cpp_build(&paths, args, false, false),
    }
}

fn dispatch_test(args: &[String], forced: Option<Lang>) -> ExitCode {
    let paths = ToolPaths::discover();
    match current_lang(args, forced) {
        Lang::Rust => run_rust_test(&paths, args),
        Lang::TypeScript => ts::run_ts_test(&paths, args),
        Lang::Cpp => cpp::run_cpp_build(&paths, args, false, false),
    }
}

fn dispatch_release(args: &[String], forced: Option<Lang>) -> ExitCode {
    let paths = ToolPaths::discover();
    match current_lang(args, forced) {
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
    let force_cargo = args.iter().any(|a| a == "--cargo");
    let retry_blaze = args.iter().any(|a| a == "--retry-blaze");
    let clean_args: Vec<String> = args
        .iter()
        .filter(|a| a.as_str() != "--cargo" && a.as_str() != "--retry-blaze")
        .cloned()
        .collect();

    if force_cargo || has_cargo_only_check_flags(&clean_args) {
        if !force_cargo {
            eprintln!("[tach] cargo-specific flags detected -> mbx check");
        }
        let mut cargs = vec!["check".to_string()];
        cargs.extend(clean_args);
        return run_mbx_or_cargo(paths, &cargs, false, false);
    }

    let Some(blaze) = &paths.blaze else {
        eprintln!("[tach] blaze not found -> mbx check");
        let mut cargs = vec!["check".to_string()];
        cargs.extend(clean_args);
        return run_mbx_or_cargo(paths, &cargs, false, false);
    };

    let cwd = env::current_dir().unwrap_or_else(|_| Path::new(".").to_path_buf());
    let ws_root = find_workspace_root(&cwd);
    let blaze_ver = tool_version(blaze);

    if retry_blaze {
        clear_skip("blaze", &ws_root);
    } else if is_skipped("blaze", &ws_root, &blaze_ver) {
        eprintln!(
            "[tach] skipping blaze (cached unsupported for {blaze_ver}; pass --retry-blaze to re-test) -> mbx check"
        );
        let mut cargs = vec!["check".to_string()];
        cargs.extend(clean_args);
        return run_mbx_or_cargo(paths, &cargs, false, false);
    }

    let t0 = Instant::now();
    let output = Command::new(blaze)
        .arg("check")
        .args(&clean_args)
        .output();

    match output {
        Ok(out) if out.status.success() => {
            let _ = io::stdout().write_all(&out.stdout);
            let _ = io::stderr().write_all(&out.stderr);
            eprintln!("[tach] blaze check ok in {:.2}s", t0.elapsed().as_secs_f64());
            ExitCode::SUCCESS
        }
        Ok(out) => {
            let combined = format!(
                "{}\n{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            let no_fallback = env::var("TACH_NO_FALLBACK").as_deref() == Ok("1");
            if !no_fallback && is_blaze_usage_error(&combined) {
                eprintln!(
                    "[tach] blaze does not accept these flags -> falling back to mbx check"
                );
                let mut cargs = vec!["check".to_string()];
                cargs.extend(clean_args);
                return run_mbx_or_cargo(paths, &cargs, false, false);
            }
            if !no_fallback && is_blaze_unsupported_error(&combined) {
                record_skip("blaze", &ws_root, &blaze_ver);
                eprintln!(
                    "[tach] blaze hit unsupported crate/build-script ({:.2}s, cached until blaze updates) -> falling back to mbx check",
                    t0.elapsed().as_secs_f64()
                );
                let mut cargs = vec!["check".to_string()];
                cargs.extend(clean_args);
                return run_mbx_or_cargo(paths, &cargs, false, false);
            }
            let _ = io::stdout().write_all(&out.stdout);
            let _ = io::stderr().write_all(&out.stderr);
            exit_code_from_status(out.status.code())
        }
        Err(e) => {
            eprintln!("[tach] failed to launch blaze ({e}) -> mbx check");
            let mut cargs = vec!["check".to_string()];
            cargs.extend(clean_args);
            run_mbx_or_cargo(paths, &cargs, false, false)
        }
    }
}

fn run_rust_build(paths: &ToolPaths, args: &[String]) -> ExitCode {
    let full_debug = args.iter().any(|a| a == "--full-debug");
    let is_release = args.iter().any(|a| a == "--release" || a == "-r");
    let mut cargs = vec!["build".to_string()];
    cargs.extend(
        args.iter()
            .filter(|a| a.as_str() != "--full-debug")
            .cloned(),
    );
    let fast_debug = !full_debug && !is_release;
    run_mbx_or_cargo(paths, &cargs, true, fast_debug)
}

fn run_rust_test(paths: &ToolPaths, args: &[String]) -> ExitCode {
    let is_release = args.iter().any(|a| a == "--release" || a == "-r");
    if is_release && paths.forge.is_some() {
        return run_forge(paths, "test", args);
    }
    let full_debug = args.iter().any(|a| a == "--full-debug");
    let mut cargs = vec!["test".to_string()];
    cargs.extend(
        args.iter()
            .filter(|a| a.as_str() != "--full-debug")
            .cloned(),
    );
    run_mbx_or_cargo(paths, &cargs, true, !full_debug && !is_release)
}

fn run_rust_release(paths: &ToolPaths, args: &[String]) -> ExitCode {
    if paths.forge.is_none() {
        eprintln!("[tach] forge not found -> mbx build --release");
        let mut cargs = vec!["build".to_string(), "--release".to_string()];
        cargs.extend_from_slice(args);
        return run_mbx_or_cargo(paths, &cargs, true, false);
    }
    let mut fargs = Vec::with_capacity(args.len() + 1);
    if !args.iter().any(|a| a == "--release" || a == "-r") {
        fargs.push("--release".to_string());
    }
    fargs.extend_from_slice(args);
    run_forge(paths, "build", &fargs)
}

fn run_rust_ship(paths: &ToolPaths, args: &[String]) -> ExitCode {
    let t0 = Instant::now();
    eprintln!("[tach] ship -> stock cargo build --release (LLVM)");
    let mut cmd = Command::new(&paths.cargo);
    cmd.args(["build", "--release"])
        .args(args)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    let _linker_guard = apply_fast_linker(&mut cmd);
    finish_status("cargo --release (LLVM)", cmd.status(), t0)
}

fn run_bench(args: &[String], forced: Option<Lang>) -> ExitCode {
    if args.is_empty() {
        eprintln!("usage: tach bench <check|build|test|release|ship> [ARGS...]");
        return ExitCode::from(2);
    }
    let lang = current_lang(&args[1..], forced);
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

fn run_forge(paths: &ToolPaths, subcmd: &str, args: &[String]) -> ExitCode {
    let forge = paths.forge.as_ref().expect("forge checked by caller");
    let t0 = Instant::now();
    let mut cmd = Command::new(forge);
    cmd.arg(subcmd);
    if !has_power_flag(args) {
        cmd.args(["--power", "max"]);
    }
    cmd.args(args);
    if let Some(fh) = &paths.forge_home {
        cmd.env("FORGE_HOME", fh);
    }
    // Said plainly which compiler does the work: without a rustc Forge
    // has a backend for, it prints one warning of its own and builds
    // everything with LLVM, and the speed the README promises is not
    // there.
    let chosen_tc = pick_forge_toolchain(paths.forge_home.as_deref());
    let note = match &chosen_tc {
        Some(tc) => {
            cmd.env("RUSTUP_TOOLCHAIN", tc);
            if toolchain_has_forge_backend(tc, paths.forge_home.as_deref()) {
                format!("(toolchain {tc}, zero LLVM)")
            } else {
                format!(
                    "(toolchain {tc}): LLVM compiles this build; {}",
                    forge_backend_hint(paths.forge_home.as_deref(), Some(tc))
                )
            }
        }
        None => format!(
            ": LLVM compiles this build; {}",
            forge_backend_hint(paths.forge_home.as_deref(), None)
        ),
    };
    eprintln!("[tach] forge {subcmd} {note}");
    let _linker_guard = apply_fast_linker(&mut cmd);
    cmd.stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    finish_status(&format!("forge {subcmd}"), cmd.status(), t0)
}

/// Why a Forge build runs on LLVM, and the one line that changes it.
fn forge_backend_hint(forge_home: Option<&Path>, chosen: Option<&str>) -> String {
    let backends = forge_backends(forge_home);
    match backends.first() {
        None => "no Forge backend is installed (run `tach update rust`)".to_string(),
        Some(newest) => {
            let env_forced = env::var("RUSTUP_TOOLCHAIN")
                .ok()
                .map(|s| !s.trim().is_empty())
                .unwrap_or(false);
            if env_forced && let Some(tc) = chosen {
                format!(
                    "RUSTUP_TOOLCHAIN={tc} overrides auto-selection (Forge backends: {}); unset it or run `rustup toolchain install {newest} --profile minimal`",
                    backends.join(", ")
                )
            } else {
                format!(
                    "no installed rustc has a Forge backend ({}); `rustup toolchain install {newest} --profile minimal` gives it",
                    backends.join(", ")
                )
            }
        }
    }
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
    if fast_debug && env::var_os("CARGO_PROFILE_DEV_DEBUG").is_none() {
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
    if args
        .iter()
        .any(|a| a == "--target-dir" || a.starts_with("--target-dir="))
    {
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

fn run_doctor() -> ExitCode {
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
        let note = match pick_forge_toolchain(Some(fh)) {
            Some(tc) if toolchain_has_forge_backend(&tc, Some(fh)) => {
                format!("auto toolchain: {tc}")
            }
            Some(tc) => format!(
                "toolchain {tc} has no Forge backend, so `tach release` compiles with LLVM; {}",
                forge_backend_hint(Some(fh), Some(&tc))
            ),
            None => format!(
                "no rustc with a Forge backend is installed, so `tach release` compiles with LLVM; {}",
                forge_backend_hint(Some(fh), None)
            ),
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
            .map(str::trim_start)?;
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
            linker::toml_build_target_dir(cfg).as_deref(),
            Some("/var/cache/cargo-target")
        );

        let other = r#"
[target.x86_64-unknown-linux-gnu]
linker = "clang"
"#;
        assert_eq!(linker::toml_build_target_dir(other), None);

        let commented = r#"
[build]
# target-dir = "/tmp/foo"
"#;
        assert_eq!(linker::toml_build_target_dir(commented), None);
    }

    #[test]
    fn parses_mbx_doctor_budget_and_cache_dir() {
        let sample = "\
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
