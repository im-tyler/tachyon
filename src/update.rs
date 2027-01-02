use std::collections::HashMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use crate::pins::{ToolPin, lookup_pin};
use crate::sha256::{is_valid_sha256_hex, verify_file};
use crate::tools::{
    find_tools_root_or_default, forge_backends, has_rustup, list_rustup_toolchains, names_toolchain,
};

#[derive(Debug, Clone, PartialEq, Eq)]
struct UpdateArgs {
    scope: String,
    latest: bool,
    no_toolchain: bool,
    force: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ForgeToolchainAction {
    NoBackends,
    AlreadyInstalled(String),
    Install(String),
}

#[derive(Debug, Clone)]
struct ReleaseInfo {
    tag: String,
    asset_digests: HashMap<String, String>,
}

fn target_triple() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => Some("aarch64-apple-darwin"),
        ("linux", "x86_64") => Some("x86_64-unknown-linux-gnu"),
        ("linux", "aarch64") => Some("aarch64-unknown-linux-gnu"),
        _ => None,
    }
}

fn mold_linux_arch() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => Some("x86_64-linux"),
        ("linux", "aarch64") => Some("aarch64-linux"),
        _ => None,
    }
}

fn ftl_platform_suffix() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => Some("a64-macos"),
        ("linux", "x86_64") => Some("x64-linux"),
        ("linux", "aarch64") => Some("a64-linux"),
        ("windows", "x86_64") => Some("x64-windows"),
        _ => None,
    }
}

fn parse_update_args(args: &[String]) -> Result<UpdateArgs, String> {
    let mut scope: Option<String> = None;
    let mut latest = false;
    let mut no_toolchain = false;
    let mut force = false;

    for arg in args {
        match arg.as_str() {
            "--latest" => latest = true,
            "--no-toolchain" => no_toolchain = true,
            "--force" => force = true,
            a if a.starts_with('-') => {
                return Err(format!("unknown flag `{a}`"));
            }
            s => {
                if scope.is_some() {
                    return Err(format!("unexpected extra argument `{s}`"));
                }
                scope = Some(s.to_string());
            }
        }
    }

    let scope = scope.unwrap_or_else(|| "all".to_string());
    if !matches!(
        scope.as_str(),
        "all" | "rust" | "rs" | "ts" | "typescript" | "cpp" | "c" | "c++"
    ) {
        return Err(format!("unknown scope `{scope}`"));
    }

    Ok(UpdateArgs {
        scope,
        latest,
        no_toolchain,
        force,
    })
}

pub fn run_update(args: &[String]) -> ExitCode {
    let parsed = match parse_update_args(args) {
        Ok(p) => p,
        Err(msg) => {
            eprintln!("[tach update] {msg}");
            eprintln!("usage: tach update [all|rust|ts|cpp] [--latest] [--force] [--no-toolchain]");
            return ExitCode::from(2);
        }
    };

    let do_rust = matches!(parsed.scope.as_str(), "all" | "rust" | "rs");
    let do_ts = matches!(parsed.scope.as_str(), "all" | "ts" | "typescript");
    let do_cpp = matches!(parsed.scope.as_str(), "all" | "cpp" | "c" | "c++");

    let tools_root = find_tools_root_or_default();
    if let Err(e) = fs::create_dir_all(&tools_root) {
        eprintln!("[tach update] cannot create {}: {e}", tools_root.display());
        return ExitCode::FAILURE;
    }

    let mode_label = if parsed.latest {
        "latest (GitHub asset sha256 verified)"
    } else {
        "pinned (hardcoded sha256 verified)"
    };
    println!(
        "Updating Tachyon tools ({}, {mode_label}) in {}...\n",
        parsed.scope,
        tools_root.display()
    );

    let mut release_cache: HashMap<&'static str, ReleaseInfo> = HashMap::new();
    let mut ok = true;
    let mut unsupported = Vec::new();

    if do_rust {
        if let Some(triple) = target_triple() {
            ok &= update_tarball(
                "mbx",
                "jdx/mr-boxington",
                &format!("mbx-{triple}.tar.gz"),
                &tools_root.join("mbx"),
                &parsed,
                &mut release_cache,
            );
            let forge_dir = tools_root.join("forge");
            let forge_ok = update_tarball(
                "forge",
                "0xtlt/forge",
                &format!("forge-{{TAG}}-{triple}.tar.gz"),
                &forge_dir,
                &parsed,
                &mut release_cache,
            );
            ok &= forge_ok;
            if forge_ok {
                ok &= ensure_forge_toolchain(&forge_dir, parsed.no_toolchain);
            }
            ok &= update_tarball(
                "blaze",
                "indexable-inc/blaze",
                &format!("blaze-{{TAG}}-{triple}.tar.gz"),
                &tools_root.join("blaze"),
                &parsed,
                &mut release_cache,
            );
            if let Some(mold_arch) = mold_linux_arch() {
                ok &= update_tarball(
                    "wild",
                    "wild-linker/wild",
                    &format!("wild-linker-{{TAG}}-{triple}.tar.gz"),
                    &tools_root.join("wild"),
                    &parsed,
                    &mut release_cache,
                );
                ok &= update_tarball(
                    "mold",
                    "rui314/mold",
                    &format!("mold-{{VERSION}}-{mold_arch}.tar.gz"),
                    &tools_root.join("mold"),
                    &parsed,
                    &mut release_cache,
                );
            }
        } else {
            unsupported.push("rust");
            eprintln!(
                "  [skip] rust tools: no prebuilt bundle for {}-{}",
                std::env::consts::OS,
                std::env::consts::ARCH
            );
        }
    }

    if do_ts || do_cpp {
        if let Some(suffix) = ftl_platform_suffix() {
            let ftl_dir = tools_root.join("ftlc");
            if do_ts {
                ok &= update_single_binary(
                    "ftl-ts",
                    "rysana-os/ftlc",
                    &format!("ftl-ts-{suffix}"),
                    &ftl_dir.join(format!("ftl-ts{}", env::consts::EXE_SUFFIX)),
                    &parsed,
                    &mut release_cache,
                );
            }
            if do_cpp {
                ok &= update_single_binary(
                    "ftlc",
                    "rysana-os/ftlc",
                    &format!("ftlc-{suffix}"),
                    &ftl_dir.join(format!("ftlc{}", env::consts::EXE_SUFFIX)),
                    &parsed,
                    &mut release_cache,
                );
            }
        } else {
            unsupported.push("ts/cpp");
            eprintln!(
                "  [skip] ftlc/ftl-ts: unsupported platform {}-{}",
                std::env::consts::OS,
                std::env::consts::ARCH
            );
        }
    }

    // `all` may skip what a platform lacks, but not everything it was asked for.
    let asked = usize::from(do_rust) + usize::from(do_ts || do_cpp);
    if unsupported.len() == asked {
        eprintln!(
            "\nNothing was installed: there are no prebuilt tools for this platform. `tach` uses the standard toolchain instead."
        );
        return ExitCode::FAILURE;
    }
    if ok {
        println!("\nDone. Run `tach doctor` to verify versions.");
        ExitCode::SUCCESS
    } else {
        eprintln!("\nOne or more updates failed (check network, curl, or sha256 verification).");
        ExitCode::FAILURE
    }
}

fn plan_forge_toolchain(backends: &[String], installed: &[String]) -> ForgeToolchainAction {
    let Some(newest) = backends.first() else {
        return ForgeToolchainAction::NoBackends;
    };
    if let Some(existing) = backends.iter().find(|backend| {
        installed
            .iter()
            .any(|i| names_toolchain(i, backend))
    }) {
        return ForgeToolchainAction::AlreadyInstalled(existing.clone());
    }
    ForgeToolchainAction::Install(newest.clone())
}

fn ensure_forge_toolchain(forge_home: &Path, no_toolchain: bool) -> bool {
    if no_toolchain || env::var("TACH_NO_RUSTUP").as_deref() == Ok("1") {
        println!("  [skip] forge toolchain: skipped (--no-toolchain / TACH_NO_RUSTUP=1)");
        return true;
    }

    let backends = forge_backends(Some(forge_home));
    if backends.is_empty() {
        return true;
    }

    if !has_rustup() {
        println!(
            "  [skip] forge toolchain: rustup not found (install rustc {} for Forge zero-LLVM)",
            backends[0]
        );
        return true;
    }

    let installed = list_rustup_toolchains();
    match plan_forge_toolchain(&backends, &installed) {
        ForgeToolchainAction::NoBackends => true,
        ForgeToolchainAction::AlreadyInstalled(tc) => {
            println!("  [ok]   forge toolchain {tc} (already installed)");
            true
        }
        ForgeToolchainAction::Install(tc) => {
            println!(
                "  [pull] rustup toolchain {tc} --profile minimal (for Forge zero-LLVM; --no-toolchain to skip)"
            );
            let status = Command::new("rustup")
                .args([
                    "toolchain",
                    "install",
                    &tc,
                    "--profile",
                    "minimal",
                    "--no-self-update",
                ])
                .status();
            if matches!(status, Ok(s) if s.success()) {
                println!("  [ok]   forge toolchain {tc} (rustup minimal profile)");
                true
            } else {
                eprintln!(
                    "  [fail] forge toolchain {tc}: rustup install failed (run `rustup toolchain install {tc} --profile minimal` manually)"
                );
                false
            }
        }
    }
}

fn resolve_target(
    name: &str,
    repo: &'static str,
    asset_pattern: &str,
    latest: bool,
    cache: &mut HashMap<&'static str, ReleaseInfo>,
) -> Result<(String, String, String), String> {
    if !latest {
        let pin: &ToolPin = lookup_pin(name, std::env::consts::OS, std::env::consts::ARCH)
            .ok_or_else(|| {
                format!(
                    "no pinned release for {name} on {}-{} (pass --latest to pull upstream release)",
                    std::env::consts::OS,
                    std::env::consts::ARCH
                )
            })?;
        return Ok((
            pin.tag.to_string(),
            pin.asset.to_string(),
            pin.sha256.to_string(),
        ));
    }

    let info = if let Some(cached) = cache.get(repo) {
        cached
    } else {
        let fetched = fetch_latest_release(repo)
            .ok_or_else(|| format!("could not fetch latest release metadata from {repo}"))?;
        cache.insert(repo, fetched);
        cache.get(repo).unwrap()
    };

    let asset = expand_asset_pattern(asset_pattern, &info.tag);
    let sha256 = info.asset_digests.get(&asset).cloned().ok_or_else(|| {
        format!(
            "upstream release {repo}@{} did not publish a sha256 digest for {asset} (refusing unverified download)",
            info.tag
        )
    })?;
    Ok((info.tag.clone(), asset, sha256))
}

/// Written into an unpacked tool's directory: the digest of its archive.
const STAMP: &str = ".tach-sha256";

/// Whether `dest` was installed from the archive with this digest.
fn is_current(dest: &Path, stamp: &Path, sha256: &str) -> bool {
    dest.exists()
        && fs::read_to_string(stamp).is_ok_and(|s| s.split_whitespace().next() == Some(sha256))
}

/// The record of an install: the digest, then the release it came from.
fn stamp_text(sha256: &str, tag: &str) -> String {
    format!("{sha256} {tag}\n")
}

fn binary_stamp(dest: &Path) -> PathBuf {
    PathBuf::from(format!("{}.sha256", dest.display()))
}

/// The release a single-file tool was installed from. Records written before
/// 0.3.3 hold only the digest, which names the pinned release if it matches.
pub fn installed_tag(binary: &Path) -> Option<String> {
    let text = fs::read_to_string(binary_stamp(binary)).ok()?;
    let mut words = text.split_whitespace();
    let sha256 = words.next()?;
    words.next().map(str::to_string).or_else(|| {
        crate::pins::PINS
            .iter()
            .find(|p| p.sha256 == sha256)
            .map(|p| p.tag.to_string())
    })
}

/// Whether `tach update` has anything for this language on this platform.
pub fn has_prebuilt(lang: crate::detect::Lang) -> bool {
    match lang {
        crate::detect::Lang::Rust => target_triple().is_some(),
        _ => ftl_platform_suffix().is_some(),
    }
}

pub fn fetch_latest_tag(repo: &str) -> Option<String> {
    fetch_latest_release(repo).map(|r| r.tag)
}

/// Put `new` in the place of `dest`, which stays as it was if that fails.
fn replace_dir(new: &Path, dest: &Path) -> std::io::Result<()> {
    let old = PathBuf::from(format!("{}.old", dest.display()));
    let _ = fs::remove_dir_all(&old);
    let had_old = dest.exists();
    if had_old {
        fs::rename(dest, &old)?;
    }
    if let Err(e) = fs::rename(new, dest) {
        if had_old {
            let _ = fs::rename(&old, dest);
        }
        return Err(e);
    }
    let _ = fs::remove_dir_all(&old);
    Ok(())
}

fn update_single_binary(
    name: &str,
    repo: &'static str,
    asset_pattern: &str,
    dest: &Path,
    opts: &UpdateArgs,
    cache: &mut HashMap<&'static str, ReleaseInfo>,
) -> bool {
    let (tag, asset, expected_sha256) =
        match resolve_target(name, repo, asset_pattern, opts.latest, cache) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("  [fail] {name}: {e}");
                return false;
            }
        };

    let stamp = binary_stamp(dest);
    if !opts.force && is_current(dest, &stamp, &expected_sha256) {
        println!("  [ok]   {name} {tag} (already installed)");
        return true;
    }

    let url = format!("https://github.com/{repo}/releases/download/{tag}/{asset}");
    println!("  [pull] {name} {tag} <- {asset}");
    if let Some(parent) = dest.parent()
        && let Err(e) = fs::create_dir_all(parent)
    {
        eprintln!("  [fail] {name}: mkdir failed: {e}");
        return false;
    }

    let tmp = PathBuf::from(format!("{}.tmp", dest.display()));
    let _ = fs::remove_file(&tmp);
    let dl = Command::new("curl")
        .args(["-fsSL", "-o"])
        .arg(&tmp)
        .arg(&url)
        .status();
    if !matches!(dl, Ok(s) if s.success()) {
        eprintln!("  [fail] {name}: download failed ({url})");
        let _ = fs::remove_file(&tmp);
        return false;
    }

    if let Err(e) = verify_file(&tmp, &expected_sha256) {
        eprintln!("  [fail] {name}: {e}");
        let _ = fs::remove_file(&tmp);
        return false;
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = fs::metadata(&tmp) {
            let mut perm = meta.permissions();
            perm.set_mode(0o755);
            let _ = fs::set_permissions(&tmp, perm);
        }
    }
    if let Err(e) = fs::rename(&tmp, dest) {
        eprintln!("  [fail] {name}: rename failed: {e}");
        let _ = fs::remove_file(&tmp);
        return false;
    }

    let _ = fs::write(&stamp, stamp_text(&expected_sha256, &tag));
    println!("  [ok]   {name} {tag} (sha256 verified)");
    true
}

fn update_tarball(
    name: &str,
    repo: &'static str,
    asset_pattern: &str,
    dest: &Path,
    opts: &UpdateArgs,
    cache: &mut HashMap<&'static str, ReleaseInfo>,
) -> bool {
    let (tag, asset, expected_sha256) =
        match resolve_target(name, repo, asset_pattern, opts.latest, cache) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("  [fail] {name}: {e}");
                return false;
            }
        };

    if !opts.force && is_current(dest, &dest.join(STAMP), &expected_sha256) {
        println!("  [ok]   {name} {tag} (already installed)");
        return true;
    }

    let url = format!("https://github.com/{repo}/releases/download/{tag}/{asset}");
    println!("  [pull] {name} {tag} <- {asset}");

    let tmp_dir = PathBuf::from(format!("{}.tmp", dest.display()));
    let _ = fs::remove_dir_all(&tmp_dir);
    if let Err(e) = fs::create_dir_all(&tmp_dir) {
        eprintln!("  [fail] {name}: mkdir failed: {e}");
        return false;
    }

    let archive = tmp_dir.join("archive.tar.gz");
    let dl = Command::new("curl")
        .args(["-fsSL", "-o"])
        .arg(&archive)
        .arg(&url)
        .status();
    if !matches!(dl, Ok(s) if s.success()) {
        eprintln!("  [fail] {name}: download failed ({url})");
        let _ = fs::remove_dir_all(&tmp_dir);
        return false;
    }

    if let Err(e) = verify_file(&archive, &expected_sha256) {
        eprintln!("  [fail] {name}: {e}");
        let _ = fs::remove_dir_all(&tmp_dir);
        return false;
    }

    let extract = Command::new("tar")
        .arg("-xzf")
        .arg(&archive)
        .arg("-C")
        .arg(&tmp_dir)
        .status();
    let _ = fs::remove_file(&archive);
    if !matches!(extract, Ok(s) if s.success()) {
        eprintln!("  [fail] {name}: extract failed");
        let _ = fs::remove_dir_all(&tmp_dir);
        return false;
    }

    let _ = fs::write(tmp_dir.join(STAMP), stamp_text(&expected_sha256, &tag));
    if let Err(e) = replace_dir(&tmp_dir, dest) {
        eprintln!("  [fail] {name}: could not replace {}: {e}", dest.display());
        let _ = fs::remove_dir_all(&tmp_dir);
        return false;
    }

    println!("  [ok]   {name} {tag} (sha256 verified)");
    true
}

fn fetch_latest_release(repo: &str) -> Option<ReleaseInfo> {
    let url = format!("https://api.github.com/repos/{repo}/releases/latest");
    let out = Command::new("curl")
        .args(["-fsSL", "--max-time", "20", "-A", "tachyon-build/0.3", &url])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let body = String::from_utf8_lossy(&out.stdout);
    parse_release_json(&body)
}

fn parse_release_json(json: &str) -> Option<ReleaseInfo> {
    let tag = extract_top_level_string(json, "tag_name")?;
    let asset_digests = extract_asset_digests(json);
    Some(ReleaseInfo { tag, asset_digests })
}

fn expand_asset_pattern(pattern: &str, tag: &str) -> String {
    let version = tag.strip_prefix('v').unwrap_or(tag);
    pattern
        .replace("{TAG}", tag)
        .replace("{VERSION}", version)
}

/// Extract a direct string property from a JSON object at brace depth 1.
pub fn extract_top_level_string(json: &str, target_key: &str) -> Option<String> {
    let bytes = json.as_bytes();
    let mut i = 0;
    let mut obj_depth: i32 = 0;
    let mut arr_depth: i32 = 0;

    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                let (s, next) = read_json_string(json, i)?;
                i = next;
                if obj_depth == 1 && arr_depth == 0 {
                    let after_ws = skip_ws(bytes, i);
                    if after_ws < bytes.len() && bytes[after_ws] == b':' {
                        let val_start = skip_ws(bytes, after_ws + 1);
                        if s == target_key && val_start < bytes.len() && bytes[val_start] == b'"' {
                            let (val, _) = read_json_string(json, val_start)?;
                            return Some(val);
                        }
                        i = after_ws + 1;
                    }
                }
            }
            b'{' => {
                obj_depth += 1;
                i += 1;
            }
            b'}' => {
                obj_depth -= 1;
                i += 1;
            }
            b'[' => {
                arr_depth += 1;
                i += 1;
            }
            b']' => {
                arr_depth -= 1;
                i += 1;
            }
            _ => i += 1,
        }
    }
    None
}

/// Extract `asset_name -> sha256_hex` from the top-level `"assets": [ ... ]` array.
fn extract_asset_digests(json: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let Some(assets_slice) = find_top_level_container(json, "assets", b'[') else {
        return map;
    };

    let bytes = assets_slice.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                if let Some((_, next)) = read_json_string(assets_slice, i) {
                    i = next;
                } else {
                    break;
                }
            }
            b'{' => {
                let start = i;
                let Some(end) = find_matching_delim(assets_slice, start, b'{', b'}') else {
                    break;
                };
                let obj = &assets_slice[start..=end];
                if let (Some(name), Some(digest)) = (
                    extract_top_level_string(obj, "name"),
                    extract_top_level_string(obj, "digest"),
                ) && let Some(hex) = digest.strip_prefix("sha256:")
                {
                    let lower = hex.to_ascii_lowercase();
                    if is_valid_sha256_hex(&lower) {
                        map.insert(name, lower);
                    }
                }
                i = end + 1;
            }
            _ => i += 1,
        }
    }

    map
}

/// The array (`open` = `[`) or object (`{`) stored under a key of a JSON object,
/// delimiters included.
pub fn find_top_level_container<'a>(json: &'a str, target_key: &str, open: u8) -> Option<&'a str> {
    let bytes = json.as_bytes();
    let mut i = 0;
    let mut obj_depth: i32 = 0;
    let mut arr_depth: i32 = 0;

    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                let (s, next) = read_json_string(json, i)?;
                i = next;
                if obj_depth == 1 && arr_depth == 0 {
                    let after_ws = skip_ws(bytes, i);
                    if after_ws < bytes.len() && bytes[after_ws] == b':' {
                        let val_start = skip_ws(bytes, after_ws + 1);
                        if s == target_key && val_start < bytes.len() && bytes[val_start] == open {
                            let close = if open == b'[' { b']' } else { b'}' };
                            let end = find_matching_delim(json, val_start, open, close)?;
                            return Some(&json[val_start..=end]);
                        }
                        i = after_ws + 1;
                    }
                }
            }
            b'{' => {
                obj_depth += 1;
                i += 1;
            }
            b'}' => {
                obj_depth -= 1;
                i += 1;
            }
            b'[' => {
                arr_depth += 1;
                i += 1;
            }
            b']' => {
                arr_depth -= 1;
                i += 1;
            }
            _ => i += 1,
        }
    }
    None
}

fn find_matching_delim(s: &str, start: usize, open: u8, close: u8) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut depth = 0usize;
    let mut i = start;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                let (_, next) = read_json_string(s, i)?;
                i = next;
            }
            b if b == open => {
                depth += 1;
                i += 1;
            }
            b if b == close => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
    None
}

fn skip_ws(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    i
}

fn read_json_string(s: &str, quote_start: usize) -> Option<(String, usize)> {
    let bytes = s.as_bytes();
    if bytes.get(quote_start) != Some(&b'"') {
        return None;
    }
    let mut out = String::new();
    let mut i = quote_start + 1;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => {
                i += 1;
                let esc = *bytes.get(i)?;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    other => out.push(other as char),
                }
                i += 1;
            }
            b'"' => return Some((out, i + 1)),
            _ => {
                let ch = s[i..].chars().next()?;
                out.push(ch);
                i += ch.len_utf8();
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(items: &[&str]) -> Vec<String> {
        items.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn parses_update_args() {
        assert_eq!(
            parse_update_args(&s(&[])).unwrap(),
            UpdateArgs {
                scope: "all".into(),
                latest: false,
                no_toolchain: false,
                force: false,
            }
        );
        assert_eq!(
            parse_update_args(&s(&["rust", "--latest"])).unwrap(),
            UpdateArgs {
                scope: "rust".into(),
                latest: true,
                no_toolchain: false,
                force: false,
            }
        );
        assert_eq!(
            parse_update_args(&s(&["--latest", "--no-toolchain", "ts"])).unwrap(),
            UpdateArgs {
                scope: "ts".into(),
                latest: true,
                no_toolchain: true,
                force: false,
            }
        );
        assert!(parse_update_args(&s(&["--bogus"])).is_err());
        assert!(parse_update_args(&s(&["python"])).is_err());
    }

    #[test]
    fn plans_forge_toolchain_install_only_when_no_backend_matches() {
        let backends = s(&["1.100.1", "1.99.1", "nightly-2026-11-13"]);

        assert_eq!(
            plan_forge_toolchain(&[], &s(&["1.98.0-aarch64-apple-darwin"])),
            ForgeToolchainAction::NoBackends
        );
        assert_eq!(
            plan_forge_toolchain(
                &backends,
                &s(&["1.98.0-aarch64-apple-darwin", "1.101.0-aarch64-apple-darwin"])
            ),
            ForgeToolchainAction::Install("1.100.1".into())
        );
        assert_eq!(
            plan_forge_toolchain(
                &backends,
                &s(&["1.99.1-x86_64-unknown-linux-gnu", "1.101.0-x86_64-unknown-linux-gnu"])
            ),
            ForgeToolchainAction::AlreadyInstalled("1.99.1".into())
        );
        assert_eq!(
            plan_forge_toolchain(&backends, &s(&["1.100.1"])),
            ForgeToolchainAction::AlreadyInstalled("1.100.1".into())
        );
    }

    #[test]
    fn parses_github_release_tag_and_asset_digests() {
        let sample = r#"{
            "url": "https://api.github.com",
            "author": {"name": "wrong-name", "tag_name": "wrong-tag"},
            "tag_name": "v2.7.1",
            "assets": [
                {
                    "uploader": {"name": "bot"},
                    "digest": "sha256:417a77cbc04ad9f10eb24821d1a8f0dce092b093880c4b792d82a4248575b460",
                    "name": "mbx-aarch64-apple-darwin.tar.gz"
                },
                {
                    "name": "SHA256SUMS",
                    "digest": null
                }
            ]
        }"#;
        let info = parse_release_json(sample).unwrap();
        assert_eq!(info.tag, "v2.7.1");
        assert_eq!(
            info.asset_digests
                .get("mbx-aarch64-apple-darwin.tar.gz")
                .map(String::as_str),
            Some("417a77cbc04ad9f10eb24821d1a8f0dce092b093880c4b792d82a4248575b460")
        );
        assert!(!info.asset_digests.contains_key("SHA256SUMS"));
    }

    #[test]
    fn replaces_a_tool_and_knows_it_is_current() {
        let dir = std::env::temp_dir().join(format!("tach-replace-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let (new, dest) = (dir.join("new"), dir.join("dest"));
        fs::create_dir_all(&new).unwrap();
        fs::create_dir_all(&dest).unwrap();
        fs::write(dest.join("old-file"), "").unwrap();
        assert!(!is_current(&dest, &dest.join(STAMP), "abc"));

        fs::write(new.join(STAMP), stamp_text("abc", "v1")).unwrap();
        replace_dir(&new, &dest).unwrap();
        assert!(!dest.join("old-file").exists());
        assert!(is_current(&dest, &dest.join(STAMP), "abc"));
        assert!(!is_current(&dest, &dest.join(STAMP), "def"));

        // A failed swap leaves the working install in place.
        assert!(replace_dir(&dir.join("missing"), &dest).is_err());
        assert!(is_current(&dest, &dest.join(STAMP), "abc"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn remembers_which_release_was_installed() {
        let dir = std::env::temp_dir().join(format!("tach-tag-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let bin = dir.join("ftl-ts");
        assert_eq!(installed_tag(&bin), None);
        fs::write(binary_stamp(&bin), stamp_text("abc", "0.5.8")).unwrap();
        assert_eq!(installed_tag(&bin).as_deref(), Some("0.5.8"));
        let pin = crate::pins::PINS[0];
        fs::write(binary_stamp(&bin), pin.sha256).unwrap();
        assert_eq!(installed_tag(&bin).as_deref(), Some(pin.tag));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn expands_tag_and_version_patterns() {
        assert_eq!(
            expand_asset_pattern("mold-{VERSION}-x86_64-linux.tar.gz", "v3.1.0"),
            "mold-3.1.0-x86_64-linux.tar.gz"
        );
        assert_eq!(
            expand_asset_pattern("wild-linker-{TAG}-x86_64-unknown-linux-gnu.tar.gz", "0.11.0"),
            "wild-linker-0.11.0-x86_64-unknown-linux-gnu.tar.gz"
        );
    }
}
