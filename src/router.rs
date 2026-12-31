/// Returns true if the arguments contain Cargo-specific flags that Blaze's
/// `blaze check` CLI does not understand, so `tach check` should route directly
/// to `mbx check` (or `cargo check`).
pub fn has_cargo_only_check_flags(args: &[String]) -> bool {
    const CARGO_FLAGS: &[&str] = &[
        "-p",
        "--package",
        "--workspace",
        "--features",
        "--no-default-features",
        "--all-features",
        "--all-targets",
        "--lib",
        "--bin",
        "--bins",
        "--tests",
        "--benches",
        "--examples",
        "--release",
        "--profile",
        "--target",
        "--manifest-path",
        "--message-format",
    ];
    args.iter().any(|a| {
        CARGO_FLAGS.contains(&a.as_str())
            || a.starts_with("--package=")
            || a.starts_with("--features=")
            || a.starts_with("--bin=")
            || a.starts_with("--profile=")
            || a.starts_with("--target=")
            || a.starts_with("--manifest-path=")
            || a.starts_with("--message-format=")
    })
}

/// Returns true if Blaze's stderr/stdout indicates an unsupported Blaze feature
/// (C build-script flag, unsupported Cargo env var, etc.) rather than a genuine
/// Rust compile error in user code.
pub fn is_blaze_unsupported_error(output: &str) -> bool {
    output.contains("not checked:")
        || output.contains("not fetched:")
        || output.contains("UnsupportedNativeFlag")
        || output.contains("blaze does not support this yet")
        || output.contains("build script, which was refused")
        || output.contains("is not checked in full:")
}

/// Returns true if the user already passed a `--power` flag to Forge.
pub fn has_power_flag(args: &[String]) -> bool {
    args.iter()
        .any(|a| a == "--power" || a.starts_with("--power="))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(items: &[&str]) -> Vec<String> {
        items.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn detects_cargo_only_flags() {
        assert!(!has_cargo_only_check_flags(&s(&[])));
        assert!(!has_cargo_only_check_flags(&s(&["--fresh"])));
        assert!(has_cargo_only_check_flags(&s(&["-p", "neutron"])));
        assert!(has_cargo_only_check_flags(&s(&["--no-default-features"])));
        assert!(has_cargo_only_check_flags(&s(&["--features=server"])));
        assert!(has_cargo_only_check_flags(&s(&["--workspace"])));
    }

    #[test]
    fn distinguishes_blaze_unsupported_from_real_rust_error() {
        let unsupported =
            "not checked: this crate needs the output of its build script, which was refused: aws-lc-sys: UnsupportedNativeFlag";
        assert!(is_blaze_unsupported_error(unsupported));

        let real_err = "error[E0308]: mismatched types\n  --> src/lib.rs:10:5";
        assert!(!is_blaze_unsupported_error(real_err));
    }

    #[test]
    fn detects_power_flag() {
        assert!(!has_power_flag(&s(&["--lib"])));
        assert!(has_power_flag(&s(&["--power", "eco"])));
        assert!(has_power_flag(&s(&["--power=auto"])));
    }
}
