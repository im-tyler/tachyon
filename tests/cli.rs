//! Runs the real `tach` binary in throwaway projects.

use std::process::Command;

#[test]
fn rejects_an_unknown_language() {
    let out = Command::new(env!("CARGO_BIN_EXE_tach"))
        .args(["--lang", "pyton", "check"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("pyton"));
}

#[cfg(unix)]
mod unix {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;
    use std::process::{Command, Output};

    /// A project directory plus a directory of fake tools put first on `PATH`.
    struct Sandbox {
        root: PathBuf,
    }

    impl Sandbox {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir()
                .join(format!("tach-cli-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            for d in ["bin", "project", "tools", "cargo-home"] {
                fs::create_dir_all(root.join(d)).unwrap();
            }
            let sandbox = Self {
                root: root.canonicalize().unwrap(),
            };
            // Says what it was asked to do, and with which flags.
            sandbox.tool("mbx", r#"echo "mbx $* RUSTFLAGS=[$RUSTFLAGS] DEBUG=[$CARGO_PROFILE_DEV_DEBUG]""#);
            sandbox
        }

        fn tool(&self, name: &str, script: &str) {
            let p = self.root.join("bin").join(name);
            fs::write(&p, format!("#!/bin/sh\n{script}\n")).unwrap();
            fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
        }

        fn file(&self, rel: &str, contents: &str) {
            let p = self.root.join("project").join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, contents).unwrap();
        }

        fn cargo_project(&self, main: &str) {
            self.file(
                "Cargo.toml",
                "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
            );
            self.file("src/main.rs", main);
        }

        fn tach(&self, args: &[&str]) -> Command {
            let bin = self.root.join("bin");
            let path = std::env::join_paths(
                std::iter::once(bin.clone())
                    .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
            )
            .unwrap();
            let mut cmd = Command::new(env!("CARGO_BIN_EXE_tach"));
            cmd.args(args)
                .current_dir(self.root.join("project"))
                .env("PATH", path)
                .env("TACH_MBX", bin.join("mbx"))
                .env("TACH_TOOLS_DIR", self.root.join("tools"))
                .env("XDG_CACHE_HOME", self.root.join("cache"))
                .env("CARGO_HOME", self.root.join("cargo-home"));
            for (key, _) in std::env::vars_os() {
                let key = key.to_string_lossy().into_owned();
                let inherited = key.starts_with("CARGO_TARGET_") || key.starts_with("CARGO_BUILD_");
                if inherited {
                    cmd.env_remove(key);
                }
            }
            for key in [
                "RUSTUP_TOOLCHAIN",
                "RUSTFLAGS",
                "CARGO_ENCODED_RUSTFLAGS",
                "TACH_LINKER",
                "CARGO_PROFILE_DEV_DEBUG",
                "TACH_LANG",
                "TACH_NO_FALLBACK",
            ] {
                cmd.env_remove(key);
            }
            cmd
        }
    }

    impl Drop for Sandbox {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    fn text(out: &Output) -> String {
        format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        )
    }

    #[test]
    fn ship_keeps_rustflags_from_cargo_config() {
        let s = Sandbox::new("rustflags");
        s.tool("mold", "exit 1");
        s.cargo_project(
            "#[cfg(not(project_flag))]\ncompile_error!(\"project rustflags were dropped\");\nfn main() {}\n",
        );
        s.file(
            ".cargo/config.toml",
            "[build]\nrustflags = [\"--cfg\", \"project_flag\"]\n",
        );
        let out = s.tach(&["ship"]).env("TACH_LINKER", "mold").output().unwrap();
        assert!(out.status.success(), "{}", text(&out));
    }

    #[test]
    fn fast_linker_is_used_only_where_it_replaces_nothing() {
        let s = Sandbox::new("linker");
        s.tool("mold", "exit 1");
        s.cargo_project("fn main() {}\n");
        let build = |args: &[&str]| {
            text(&s.tach(args).env("TACH_LINKER", "mold").output().unwrap())
        };
        assert!(build(&["build"]).contains("-fuse-ld=mold"));
        let cross = build(&["build", "--target", "wasm32-unknown-unknown"]);
        assert!(cross.contains("RUSTFLAGS=[]"), "{cross}");

        // The user's own cargo config counts as well.
        fs::write(
            s.root.join("cargo-home/config.toml"),
            "[target.'cfg(all())']\nrustflags = [\"-Ctarget-cpu=native\"]\n",
        )
        .unwrap();
        let configured = build(&["build"]);
        assert!(configured.contains("RUSTFLAGS=[]"), "{configured}");
    }

    #[test]
    fn make_tests_really_run() {
        let s = Sandbox::new("make");
        s.tool("mbx", r#"shift 2; exec "$@""#);
        s.file("Makefile", "all:\n\t@echo built\n");
        let none = s.tach(&["test"]).output().unwrap();
        assert!(!none.status.success(), "no test target must not pass");

        s.file("Makefile", "all:\n\t@echo built\ntest:\n\t@echo RAN; exit 1\n");
        let failing = s.tach(&["test"]).output().unwrap();
        assert!(!failing.status.success());
        assert!(text(&failing).contains("RAN"));

        s.file("Makefile", "all:\n\t@echo built\ncheck:\n\t@echo RAN\n");
        let passing = s.tach(&["test"]).output().unwrap();
        assert!(passing.status.success(), "{}", text(&passing));
        assert!(text(&passing).contains("RAN"));

        // A directory named like the target makes `make` skip it silently.
        s.file("check/keep", "");
        let shadowed = s.tach(&["test"]).output().unwrap();
        assert!(!shadowed.status.success(), "{}", text(&shadowed));
        // ... unless a prerequisite is always rebuilt, and then it does run.
        s.file("Makefile", "check: all\n\t@echo RAN\n.PHONY: all\nall:\n");
        let rebuilt = s.tach(&["test"]).output().unwrap();
        assert!(rebuilt.status.success() && text(&rebuilt).contains("RAN"));
        s.file("old", "");
        s.file("check/newer", "");
        s.file("Makefile", "check: old\n\t@echo RAN\nold:\n");
        let current = s.tach(&["test"]).output().unwrap();
        assert_eq!(current.status.success(), text(&current).contains("RAN"));
        s.file("Makefile", ".PHONY: check\ncheck:\n\t@echo RAN\n");
        let phony = s.tach(&["test"]).output().unwrap();
        assert!(phony.status.success() && text(&phony).contains("RAN"));
    }

    #[test]
    fn ctest_suites_really_run() {
        let s = Sandbox::new("ctest");
        s.file("CMakeLists.txt", "");
        s.file("build/keep", "");
        let ctest = |listed: &str, code: u8| {
            s.tool(
                "ctest",
                &format!("case \"$*\" in *-N*) echo 'Total Tests: {listed}'; exit 0;; esac\necho RAN; exit {code}"),
            );
            s.tach(&["test"]).output().unwrap()
        };
        assert!(!ctest("0", 0).status.success(), "no tests must not pass");
        let failing = ctest("2", 8);
        assert_eq!(failing.status.code(), Some(8));
        assert!(text(&failing).contains("RAN"));
        assert!(ctest("2", 0).status.success());
    }

    #[test]
    fn release_respects_the_projects_toolchain() {
        let s = Sandbox::new("toolchain");
        s.cargo_project("fn main() {}\n");
        let home = s.root.join("forge");
        fs::create_dir_all(home.join("backend/1.100.1")).unwrap();
        s.tool("forge", r#"echo "forge ran with $RUSTUP_TOOLCHAIN: $*""#);
        let run = |active: &str, args: &[&str]| {
            s.tool(
                "rustup",
                &format!(
                    "case \"$1 $2\" in\n'show active-toolchain') echo \"{active}\";;\n'toolchain list') echo 1.98.0-x; echo 1.100.1-x;;\nesac"
                ),
            );
            s.tool("rustc", "echo \"rustc ${RUSTUP_TOOLCHAIN%%-*} (abc 2026-01-01)\"");
            let out = s
                .tach(args)
                .env("TACH_FORGE", s.root.join("bin/forge"))
                .env("FORGE_HOME", &home)
                .output()
                .unwrap();
            text(&out)
        };
        let pinned = "1.98.0-x (overridden by '/p/rust-toolchain.toml')";
        for args in [&["release"][..], &["test", "--release"][..]] {
            let out = run(pinned, args);
            assert!(out.contains("mbx ") && !out.contains("forge ran"), "{out}");
        }
        let out = run("1.98.0-x (default)", &["release"]);
        assert!(out.contains("forge ran with 1.100.1:"), "{out}");

        // Nor is it swapped for one that cannot build the project.
        s.file(".cargo/config.toml", "[build]\ntarget = \"wasm32-unknown-unknown\"\n");
        let out = run("1.98.0-x (default)", &["release", "--power", "eco"]);
        assert!(out.contains("mbx build --release RUST"), "{out}");
        s.file(".cargo/config.toml", "");
        s.file(
            "Cargo.toml",
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nrust-version = \"1.101\"\n",
        );
        let out = run("1.101.0-x (default)", &["release"]);
        assert!(!out.contains("forge ran"), "{out}");
        s.cargo_project("fn main() {}\n");

        let out = run("1.100.1-x (overridden by '/p')", &["release", "--release"]);
        assert!(out.contains("forge ran with 1.100.1-x:"), "{out}");
        assert_eq!(out.matches("--release").count(), 1, "{out}");
    }

    #[test]
    fn a_rejected_flag_does_not_switch_off_ftl_ts() {
        let s = Sandbox::new("ftl");
        s.file("tsconfig.json", "{}");
        s.tool(
            "ftl-ts",
            "case \"$*\" in\n*--version*) echo 1.0;;\n*--notaflag*) echo \"error TS5023: Unknown compiler option\"; exit 1;;\n*) if [ -e broken ]; then echo unsupported; exit 1; fi; echo FTL RAN;;\nesac",
        );
        s.tool("tsgo", "echo TSGO RAN");
        let check = |args: &[&str]| {
            let mut cmd = s.tach(args);
            cmd.env("TACH_FTL_TS", s.root.join("bin/ftl-ts"));
            text(&cmd.output().unwrap())
        };
        assert!(check(&["check", "--notaflag"]).contains("TSGO RAN"));
        assert!(check(&["check"]).contains("FTL RAN"));
        // A project ftl-ts cannot handle is still remembered.
        s.file("broken", "");
        assert!(check(&["check"]).contains("TSGO RAN"));
        assert!(check(&["check"]).contains("skipping ftl-ts"));
    }

    #[test]
    fn typescript_tests_use_the_projects_script() {
        let s = Sandbox::new("ts-test");
        s.file("tsconfig.json", "{}");
        s.file("package.json", r#"{"scripts":{"test":"vitest run"}}"#);
        s.tool("npm", r#"echo "npm $*"; exit 3"#);
        s.tool("bun", r#"echo "bun $*""#);
        let out = s.tach(&["test", "-t", "x"]).output().unwrap();
        assert!(text(&out).contains("npm run test -- -t x"), "{}", text(&out));
        assert_eq!(out.status.code(), Some(3));
    }

    #[test]
    fn ship_uses_no_injected_linker() {
        let s = Sandbox::new("ship");
        s.tool("mold", "exit 1");
        s.cargo_project("fn main() {}\n");
        let out = s.tach(&["ship"]).env("TACH_LINKER", "mold").output().unwrap();
        assert!(out.status.success(), "{}", text(&out));
    }

    #[test]
    fn check_uses_blaze_only_where_it_agrees_with_cargo() {
        let s = Sandbox::new("blaze");
        s.tool("blaze", "echo \"BLAZE RAN $*\"");
        let run = |args: &[&str], rustflags: &str| {
            let mut cmd = s.tach(args);
            cmd.env("TACH_BLAZE", s.root.join("bin/blaze"));
            if !rustflags.is_empty() {
                cmd.env("RUSTFLAGS", rustflags);
            }
            text(&cmd.output().unwrap())
        };
        let plain = || s.cargo_project("fn main() {}\n");
        plain();
        assert!(run(&["check"], "").contains("BLAZE RAN check"));

        for flag in ["-q", "--all", "--keep-going", "-v", "-pdemo", "--locked"] {
            let out = run(&["check", flag], "");
            assert!(out.contains(&format!("mbx check {flag} ")), "{out}");
        }
        assert!(run(&["check", "--fresh", "-q"], "").contains("mbx check -q "));
        let file = run(&["check", "src/main.rs"], "-Dwarnings");
        assert!(file.contains("mbx check --manifest-path "), "{file}");
        assert!(run(&["check"], "-Dwarnings").contains("mbx check"));

        s.file("src/main.rs", "#![deny(warnings)]\nfn main() {}\n");
        assert!(run(&["check"], "").contains("mbx check"));
        assert!(run(&["check", "--blaze"], "").contains("BLAZE RAN"));
        plain();

        s.file(".cargo/config.toml", "[build]\nrustflags = [\"-Dwarnings\"]\n");
        assert!(run(&["check"], "").contains("mbx check"));
        s.file(".cargo/config.toml", "[build]\nwarnings = \"deny\"\n");
        assert!(run(&["check"], "").contains("mbx check"));
        s.file(".cargo/config.toml", "[build]\ntarget = \"wasm32-unknown-unknown\"\n");
        assert!(run(&["check"], "").contains("mbx check"));
        s.file(".cargo/config.toml", "");

        for extra in [
            "[lints.rust]\nunsafe_code = \"forbid\"\n",
            "rust-version = \"99.0\"\n",
        ] {
            s.file(
                "Cargo.toml",
                &format!("[package]\nname = \"demo\"\nversion = \"0.1.0\"\n{extra}"),
            );
            let out = run(&["check"], "");
            assert!(out.contains("mbx check"), "{extra}: {out}");
        }
    }

    #[test]
    fn blaze_is_skipped_only_when_cargo_passes() {
        let s = Sandbox::new("blaze-skip");
        s.cargo_project("fn main() {}\n");
        s.tool("blaze", "echo 'not checked: demo'; exit 1");
        let check = |mbx: &str| {
            s.tool("mbx", mbx);
            let mut cmd = s.tach(&["check"]);
            cmd.env("TACH_BLAZE", s.root.join("bin/blaze"));
            text(&cmd.output().unwrap())
        };
        check("exit 101");
        let again = check("exit 0");
        assert!(!again.contains("skipping blaze"), "{again}");
        assert!(check("exit 0").contains("skipping blaze"));
    }

    #[test]
    fn project_debug_setting_wins() {
        let s = Sandbox::new("debug");
        s.cargo_project("fn main() {}\n");
        let build = || text(&s.tach(&["build"]).output().unwrap());
        assert!(build().contains("DEBUG=[line-tables-only]"));
        s.file(
            "Cargo.toml",
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n[profile.dev]\ndebug = 2\n",
        );
        assert!(build().contains("DEBUG=[]"));
    }

    #[test]
    fn make_tests_run_once() {
        let s = Sandbox::new("once");
        s.tool("mbx", r#"shift 2; exec "$@""#);
        s.file("Makefile", ".PHONY: test\ntest:\n\t+@echo x >> ran\n");
        fs::create_dir_all(s.root.join("project/sub")).unwrap();
        let mut cmd = s.tach(&["test"]);
        cmd.current_dir(s.root.join("project/sub"));
        let out = cmd.output().unwrap();
        assert!(out.status.success(), "{}", text(&out));
        let ran = fs::read_to_string(s.root.join("project/ran")).unwrap();
        assert_eq!(ran.lines().count(), 1);
    }

    #[test]
    fn cpp_commands_do_not_pass_without_doing_their_job() {
        let s = Sandbox::new("cpp");
        s.tool("ftlc", "case \" $* \" in *' -c '*) exit 0;; esac\necho no main; exit 1");
        let run = |args: &[&str]| {
            s.tach(args)
                .env("TACH_FTLC", s.root.join("bin/ftlc"))
                .output()
                .unwrap()
        };
        s.file("CMakeLists.txt", "");
        s.file("build/CMakeCache.txt", "CMAKE_BUILD_TYPE:STRING=Debug\n");
        assert!(run(&["build"]).status.success());
        assert!(!run(&["build", "--ftl"]).status.success());
        assert!(!run(&["release"]).status.success());
        assert!(!run(&["ship"]).status.success());
        // A file without `main` is still a correct file.
        s.file("util.c", "int f(void) { return 1; }\n");
        let out = run(&["check", "util.c"]);
        assert!(out.status.success(), "{}", text(&out));
    }

    #[test]
    fn solution_tsconfigs_check_their_projects() {
        let s = Sandbox::new("solution");
        s.file(
            "tsconfig.json",
            "{\n  // vite\n  \"files\": [],\n  \"references\": [{ \"path\": \"./tsconfig.app.json\" }, { \"path\": \"./node\" }]\n}\n",
        );
        s.file("tsconfig.app.json", "{}");
        s.file("node/tsconfig.json", "{}");
        // Finds errors in the first project only.
        s.tool(
            "ftl-ts",
            "echo \"ftl $*\"; case \"$*\" in *app.json*) exit 2;; esac",
        );
        s.tool("tsgo", "echo \"tsgo $*\"");
        let check = || {
            s.tach(&["check"])
                .env("TACH_FTL_TS", s.root.join("bin/ftl-ts"))
                .output()
                .unwrap()
        };
        let out = check();
        let shown = text(&out);
        assert_eq!(out.status.code(), Some(2), "{shown}");
        assert!(shown.contains("tsconfig.app.json --noEmit"), "{shown}");
        assert!(shown.contains("tsconfig.json --noEmit"), "{shown}");

        // Projects that reference each other can only be built in order.
        s.file("node/tsconfig.json", r#"{"references":[{"path":"../tsconfig.app.json"}]}"#);
        let out = check();
        let shown = text(&out);
        assert!(out.status.success(), "{shown}");
        assert!(shown.contains("tsgo --build ") && !shown.contains("--noEmit"), "{shown}");
    }

    #[test]
    fn the_projects_own_compiler_emits() {
        let s = Sandbox::new("emit");
        s.file("tsconfig.json", "{}");
        s.tool("tsgo", "echo GLOBAL");
        s.file("node_modules/.bin/tsc", "#!/bin/sh\necho LOCAL\n");
        let local = s.root.join("project/node_modules/.bin/tsc");
        fs::set_permissions(&local, fs::Permissions::from_mode(0o755)).unwrap();
        let out = text(&s.tach(&["ship"]).output().unwrap());
        assert!(out.contains("LOCAL"), "{out}");
        let forced = s
            .tach(&["ship"])
            .env("TACH_TSGO", s.root.join("bin/tsgo"))
            .output()
            .unwrap();
        assert!(text(&forced).contains("GLOBAL"));
    }

    /// Without a terminal nothing may be asked or downloaded.
    #[test]
    fn scripts_get_one_hint_and_no_download() {
        let s = Sandbox::new("offer");
        s.tool("curl", "echo DOWNLOADED; exit 1");
        s.tool("tsgo", "echo TSGO RAN");
        s.file("tsconfig.json", "{}");
        let check = |opt_out: bool| {
            let mut cmd = s.tach(&["check"]);
            cmd.env("HOME", &s.root).env_remove("TACH_FTL_TS");
            if opt_out {
                cmd.env("TACH_NO_PROMPT", "1");
            }
            text(&cmd.output().unwrap())
        };
        let hint = "faster tools are available (ftl-ts): run `tach update ts`";
        assert!(!check(true).contains(hint));
        let first = check(false);
        assert!(first.contains(hint) && first.contains("TSGO RAN"), "{first}");
        assert!(!first.contains("DOWNLOADED"));
        assert!(!check(false).contains(hint), "the hint comes once");
    }

    #[test]
    fn doctor_reports_outdated_tools() {
        let s = Sandbox::new("doctor");
        s.tool("mbx", "echo mbx 1.0.0");
        s.tool(
            "curl",
            "for url; do :; done\ncase $url in *tachyon*) echo '{\"tag_name\":\"v99.0.0\"}';; *) exit 22;; esac",
        );
        let doctor = |args: &[&str]| s.tach(args).env("HOME", &s.root).output().unwrap();
        let offline = text(&doctor(&["doctor"]));
        assert!(offline.contains("[old]  mbx 1.0.0 -> "), "{offline}");
        assert!(offline.contains("your own copy") && !offline.contains("99.0.0"), "{offline}");
        let online = text(&doctor(&["doctor", "--online"]));
        assert!(online.contains("tach 99.0.0 is out"), "{online}");
        assert!(online.contains("[fail] mbx: could not reach"), "{online}");
        assert_eq!(doctor(&["doctor", "--nope"]).status.code(), Some(2));
    }
}
