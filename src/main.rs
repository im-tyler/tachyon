mod cache;
mod linker;
mod router;
mod tools;
mod update;

use std::env;
use std::io::{self, Write};
use std::path::Path;
use std::process::{Command, ExitCode, Stdio};
use std::time::Instant;

use cache::{clear_blaze_skip, find_workspace_root, is_blaze_skipped, list_blaze_skips, record_blaze_skip};
use linker::{apply_fast_linker, detect_fast_linker};
use router::{has_cargo_only_check_flags, has_power_flag, is_blaze_unsupported_error};
use tools::{ToolPaths, list_rustup_toolchains, pick_forge_toolchain, tool_version};

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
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
            println!("tach {VERSION} (Tachyon Rust build orchestrator)");
            ExitCode::SUCCESS
        }
        "doctor" => run_doctor(),
        "setup" => run_setup(),
        "update" => update::run_update(),
        "check" => run_check(rest),
        "build" => run_build(rest),
        "test" => run_test(rest),
        "release" => run_release(rest),
        "ship" => run_ship(rest),
        "bench" => run_bench(rest),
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
tach {VERSION} — Tachyon Rust build orchestrator (Blaze + mbx + Forge + Cargo/LLVM)

USAGE:
  tach check [--cargo] [--retry-blaze] [ARGS...]   Sub-second check via Blaze (cached fallback -> mbx)
  tach build [--full-debug] [ARGS...]              Debug build via mbx (line-tables-only by default)
  tach test [--release] [ARGS...]                  Tests via mbx (or Forge with --release)
  tach release [--llvm] [ARGS...]                  2x faster optimized build via Forge (zero LLVM)
  tach ship [ARGS...]                              Verified shipping release via stock cargo + LLVM
  tach bench <SUBCMD> [ARGS...]                    Run any tach subcommand and print wall time
  tach update                                      Download latest Blaze, mbx, and Forge releases
  tach doctor                                      Inspect tools, linkers, skip-cache, and disk
  tach setup                                       Print global install & mbx setup steps

ENV OVERRIDES:
  TACH_BLAZE, TACH_MBX, TACH_FORGE   Explicit binary paths
  TACH_LINKER=wild|mold|lld|default  Force or disable fast linker injection (auto wild->mold->lld on Linux)
  TACH_NO_FALLBACK=1                 Disable automatic Blaze -> mbx fallback on `tach check`"
    );
}

fn run_check(args: &[String]) -> ExitCode {
    let paths = ToolPaths::discover();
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
        return run_mbx_or_cargo(&paths, &cargs, false, false);
    }

    let Some(blaze) = &paths.blaze else {
        eprintln!("[tach] blaze not found -> mbx check");
        let mut cargs = vec!["check".to_string()];
        cargs.extend(clean_args);
        return run_mbx_or_cargo(&paths, &cargs, false, false);
    };

    let cwd = env::current_dir().unwrap_or_else(|_| Path::new(".").to_path_buf());
    let ws_root = find_workspace_root(&cwd);
    let blaze_ver = tool_version(blaze);

    if retry_blaze {
        clear_blaze_skip(&ws_root);
    } else if is_blaze_skipped(&ws_root, &blaze_ver) {
        eprintln!(
            "[tach] skipping blaze (cached unsupported for {blaze_ver}; pass --retry-blaze to re-test) -> mbx check"
        );
        let mut cargs = vec!["check".to_string()];
        cargs.extend(clean_args);
        return run_mbx_or_cargo(&paths, &cargs, false, false);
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
            if !no_fallback && is_blaze_unsupported_error(&combined) {
                record_blaze_skip(&ws_root, &blaze_ver);
                eprintln!(
                    "[tach] blaze hit unsupported crate/build-script ({:.2}s, cached until blaze updates) -> falling back to mbx check",
                    t0.elapsed().as_secs_f64()
                );
                let mut cargs = vec!["check".to_string()];
                cargs.extend(clean_args);
                return run_mbx_or_cargo(&paths, &cargs, false, false);
            }
            let _ = io::stdout().write_all(&out.stdout);
            let _ = io::stderr().write_all(&out.stderr);
            exit_code_from_status(out.status.code())
        }
        Err(e) => {
            eprintln!("[tach] failed to launch blaze ({e}) -> mbx check");
            let mut cargs = vec!["check".to_string()];
            cargs.extend(clean_args);
            run_mbx_or_cargo(&paths, &cargs, false, false)
        }
    }
}

fn run_build(args: &[String]) -> ExitCode {
    let paths = ToolPaths::discover();
    let full_debug = args.iter().any(|a| a == "--full-debug");
    let is_release = args.iter().any(|a| a == "--release" || a == "-r");
    let mut cargs = vec!["build".to_string()];
    cargs.extend(
        args.iter()
            .filter(|a| a.as_str() != "--full-debug")
            .cloned(),
    );
    let fast_debug = !full_debug && !is_release;
    run_mbx_or_cargo(&paths, &cargs, true, fast_debug)
}

fn run_test(args: &[String]) -> ExitCode {
    let paths = ToolPaths::discover();
    let is_release = args.iter().any(|a| a == "--release" || a == "-r");
    if is_release && paths.forge.is_some() {
        return run_forge(&paths, "test", args);
    }
    let full_debug = args.iter().any(|a| a == "--full-debug");
    let mut cargs = vec!["test".to_string()];
    cargs.extend(
        args.iter()
            .filter(|a| a.as_str() != "--full-debug")
            .cloned(),
    );
    run_mbx_or_cargo(&paths, &cargs, true, !full_debug && !is_release)
}

fn run_release(args: &[String]) -> ExitCode {
    let paths = ToolPaths::discover();
    if paths.forge.is_none() {
        eprintln!("[tach] forge not found -> mbx build --release");
        let mut cargs = vec!["build".to_string(), "--release".to_string()];
        cargs.extend_from_slice(args);
        return run_mbx_or_cargo(&paths, &cargs, true, false);
    }
    let mut fargs = Vec::with_capacity(args.len() + 1);
    if !args.iter().any(|a| a == "--release" || a == "-r") {
        fargs.push("--release".to_string());
    }
    fargs.extend_from_slice(args);
    run_forge(&paths, "build", &fargs)
}

fn run_ship(args: &[String]) -> ExitCode {
    let paths = ToolPaths::discover();
    let t0 = Instant::now();
    eprintln!("[tach] ship -> stock cargo build --release (LLVM)");
    let mut cmd = Command::new(&paths.cargo);
    cmd.args(["build", "--release"])
        .args(args)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    apply_fast_linker(&mut cmd);
    finish_status("cargo --release (LLVM)", cmd.status(), t0)
}

fn run_bench(args: &[String]) -> ExitCode {
    if args.is_empty() {
        eprintln!("usage: tach bench <check|build|test|release|ship> [ARGS...]");
        return ExitCode::from(2);
    }
    let t0 = Instant::now();
    let code = match args[0].as_str() {
        "check" => run_check(&args[1..]),
        "build" => run_build(&args[1..]),
        "test" => run_test(&args[1..]),
        "release" => run_release(&args[1..]),
        "ship" => run_ship(&args[1..]),
        other => {
            eprintln!("tach bench: unknown subcommand `{other}`");
            return ExitCode::from(2);
        }
    };
    eprintln!(
        "[tach bench] total wall time: {:.2}s",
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
    let chosen_tc = pick_forge_toolchain(paths.forge_home.as_deref());
    if let Some(tc) = &chosen_tc {
        cmd.env("RUSTUP_TOOLCHAIN", tc);
        eprintln!("[tach] forge {subcmd} (toolchain {tc}, zero LLVM)");
    } else {
        eprintln!("[tach] forge {subcmd}");
    }
    apply_fast_linker(&mut cmd);
    cmd.stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    finish_status(&format!("forge {subcmd}"), cmd.status(), t0)
}

fn run_mbx_or_cargo(
    paths: &ToolPaths,
    args: &[String],
    print_timer: bool,
    fast_debug: bool,
) -> ExitCode {
    let t0 = Instant::now();
    let (bin, label): (&Path, &str) = match &paths.mbx {
        Some(mbx) => (mbx.as_path(), "mbx"),
        None => (paths.cargo.as_path(), "cargo"),
    };
    let mut cmd = Command::new(bin);
    cmd.args(args)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    if fast_debug && env::var_os("CARGO_PROFILE_DEV_DEBUG").is_none() {
        cmd.env("CARGO_PROFILE_DEV_DEBUG", "line-tables-only");
    }
    apply_fast_linker(&mut cmd);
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
    println!("Tachyon (`tach`) v{VERSION} doctor\n");

    print_tool("blaze  ", paths.blaze.as_deref());
    print_tool("mbx    ", paths.mbx.as_deref());
    print_tool("forge  ", paths.forge.as_deref());
    if let Some(fh) = &paths.forge_home {
        let tc = pick_forge_toolchain(Some(fh)).unwrap_or_else(|| "none matched".to_string());
        println!(
            "           FORGE_HOME={} (auto toolchain: {})",
            fh.display(),
            tc
        );
    }
    print_tool("cargo  ", Some(&paths.cargo));

    if cfg!(target_os = "linux") {
        match detect_fast_linker() {
            Some(l) => println!("  [ok]   linker  -> {} ({})", l.name, l.path.display()),
            None => println!("  [hint] linker  -> default GNU ld (run `tach update` to pull `wild` + `mold`)"),
        }
    } else if cfg!(target_os = "macos") {
        match detect_fast_linker() {
            Some(l) => println!("  [ok]   linker  -> {} ({}, via TACH_LINKER)", l.name, l.path.display()),
            None => println!("  [ok]   linker  -> Apple ld-prime (fast native Mach-O linker)"),
        }
    }

    let skips = list_blaze_skips();
    if !skips.is_empty() {
        println!("\nblaze fallback cache (auto-clears when blaze updates):");
        for s in skips {
            println!("  - {s}");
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

    ExitCode::SUCCESS
}

fn print_tool(label: &str, path: Option<&Path>) {
    match path {
        Some(p) => println!("  [ok]   {label} -> {} ({})", p.display(), tool_version(p)),
        None => println!("  [miss] {label} -> not found"),
    }
}

fn run_setup() -> ExitCode {
    let paths = ToolPaths::discover();
    println!("Tachyon setup guide:\n");
    println!("1. Install `tach` globally into ~/.cargo/bin:");
    println!("   cargo install --path \"{}\"", env!("CARGO_MANIFEST_DIR"));
    println!("\n2. Enable mbx globally so plain `cargo` also shares worktree caches:");
    match &paths.mbx {
        Some(mbx) => println!("   \"{}\" setup", mbx.display()),
        None => println!("   brew install jdx/tap/mbx && mbx setup"),
    }
    println!("\n3. On Linux, install `wild` or `mold` — `tach` detects and injects them automatically.");
    ExitCode::SUCCESS
}
