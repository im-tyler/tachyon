use std::env;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::Instant;

use crate::cache::{clear_skip, find_marker_root, is_skipped, record_skip};
use crate::tools::{ToolPaths, bun_supports_check, find_local_node_bin, tool_version};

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
    let root = find_marker_root(&cwd, "tsconfig.json");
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
            if !no_fallback && (code == 1 || code == 70) {
                record_skip("ftl-ts", &root, &ver);
                eprintln!(
                    "[tach] ftl-ts hit unsupported feature/error (exit {code}, {:.2}s, cached until ftl-ts updates) -> falling back",
                    t0.elapsed().as_secs_f64()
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

pub fn run_ts_test(paths: &ToolPaths, args: &[String]) -> ExitCode {
    if let Some(bun) = &paths.bun {
        let mut bargs = vec!["test".to_string()];
        bargs.extend_from_slice(args);
        return exec_passthrough(bun, &bargs, "bun test");
    }
    let mut nargs = vec!["test".to_string()];
    if !args.is_empty() {
        nargs.push("--".to_string());
        nargs.extend_from_slice(args);
    }
    exec_passthrough(Path::new("npm"), &nargs, "npm test")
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
