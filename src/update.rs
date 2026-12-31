use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use crate::tools::find_tools_root_or_default;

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

pub fn run_update() -> ExitCode {
    let Some(triple) = target_triple() else {
        eprintln!(
            "[tach update] unsupported platform {}-{}",
            std::env::consts::OS,
            std::env::consts::ARCH
        );
        return ExitCode::FAILURE;
    };

    let tools_root = find_tools_root_or_default();
    if let Err(e) = fs::create_dir_all(&tools_root) {
        eprintln!("[tach update] cannot create {}: {e}", tools_root.display());
        return ExitCode::FAILURE;
    }

    println!(
        "Updating Tachyon tools in {} ({triple})...\n",
        tools_root.display()
    );

    let mut ok = true;
    ok &= update_github_tarball(
        "mbx",
        "jdx/mr-boxington",
        &format!("mbx-{triple}.tar.gz"),
        &tools_root.join("mbx"),
    );
    ok &= update_github_tarball(
        "forge",
        "0xtlt/forge",
        &format!("forge-{{TAG}}-{triple}.tar.gz"),
        &tools_root.join("forge"),
    );
    ok &= update_github_tarball(
        "blaze",
        "indexable-inc/blaze",
        &format!("blaze-{{TAG}}-{triple}.tar.gz"),
        &tools_root.join("blaze"),
    );

    // On Linux, also pull fast linkers: `wild` (preferred for Rust) + `mold` (fallback)
    if let Some(mold_arch) = mold_linux_arch() {
        ok &= update_github_tarball(
            "wild",
            "wild-linker/wild",
            &format!("wild-linker-{{TAG}}-{triple}.tar.gz"),
            &tools_root.join("wild"),
        );
        ok &= update_github_tarball(
            "mold",
            "rui314/mold",
            &format!("mold-{{VERSION}}-{mold_arch}.tar.gz"),
            &tools_root.join("mold"),
        );
    }

    if ok {
        println!("\nAll tools updated. Run `tach doctor` to verify versions.");
        ExitCode::SUCCESS
    } else {
        eprintln!("\nOne or more updates failed (check network / curl).");
        ExitCode::FAILURE
    }
}

fn fetch_latest_tag(repo: &str) -> Option<String> {
    let url = format!("https://api.github.com/repos/{repo}/releases/latest");
    let out = Command::new("curl")
        .args(["-fsSL", "-A", "tachyon-build/0.2", &url])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let body = String::from_utf8_lossy(&out.stdout);
    extract_tag_name(&body)
}

fn extract_tag_name(json: &str) -> Option<String> {
    let marker = "\"tag_name\"";
    let idx = json.find(marker)?;
    let rest = &json[idx + marker.len()..];
    let colon = rest.find(':')?;
    let after = rest[colon + 1..].trim_start();
    let after = after.strip_prefix('"')?;
    let end = after.find('"')?;
    Some(after[..end].to_string())
}

fn expand_asset_pattern(pattern: &str, tag: &str) -> String {
    let version = tag.strip_prefix('v').unwrap_or(tag);
    pattern
        .replace("{TAG}", tag)
        .replace("{VERSION}", version)
}

fn update_github_tarball(name: &str, repo: &str, asset_pattern: &str, dest: &Path) -> bool {
    let Some(tag) = fetch_latest_tag(repo) else {
        eprintln!("  [fail] {name}: could not fetch latest release tag from {repo}");
        return false;
    };
    let asset = expand_asset_pattern(asset_pattern, &tag);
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

    let _ = fs::remove_dir_all(dest);
    if let Err(e) = fs::rename(&tmp_dir, dest) {
        eprintln!("  [fail] {name}: rename failed: {e}");
        let _ = fs::remove_dir_all(&tmp_dir);
        return false;
    }

    println!("  [ok]   {name} updated to {tag}");
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_github_tag_name() {
        let sample = r#"{"url":"https://api.github.com","tag_name": "v2.7.1","draft":false}"#;
        assert_eq!(extract_tag_name(sample).as_deref(), Some("v2.7.1"));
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
