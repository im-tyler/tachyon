use std::env;
use std::path::Path;

use crate::router::tool_args;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    Rust,
    TypeScript,
    Cpp,
}

impl Lang {
    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "rust" | "rs" => Some(Self::Rust),
            "ts" | "typescript" | "tsx" => Some(Self::TypeScript),
            "c" | "cpp" | "c++" | "cc" | "cxx" => Some(Self::Cpp),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Rust => "rust",
            Self::TypeScript => "ts",
            Self::Cpp => "c/c++",
        }
    }
}

/// Strip `--lang <val>` or `--lang=<val>` (before any `--`) from `args`, returning
/// `(override, remaining_args)`, or a message when the language is unknown.
pub fn extract_lang_flag(args: &[String]) -> Result<(Option<Lang>, Vec<String>), String> {
    let parse = |source: &str, val: &str| {
        Lang::parse(val)
            .map(Some)
            .ok_or_else(|| format!("unknown language `{val}` in {source} (use rust, ts, or cpp)"))
    };
    let mut forced = None;
    let mut out = Vec::with_capacity(args.len());
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if a == "--" {
            out.extend_from_slice(&args[i..]);
            break;
        }
        if a == "--lang" {
            let val = args.get(i + 1).ok_or("--lang needs a value (rust, ts, or cpp)")?;
            forced = parse("--lang", val)?;
            i += 2;
            continue;
        }
        if let Some(val) = a.strip_prefix("--lang=") {
            forced = parse("--lang", val)?;
            i += 1;
            continue;
        }
        out.push(a.clone());
        i += 1;
    }
    if forced.is_none()
        && let Ok(env_lang) = env::var("TACH_LANG")
        && !env_lang.trim().is_empty()
    {
        forced = parse("TACH_LANG", env_lang.trim())?;
    }
    Ok((forced, out))
}

/// Detect project language from explicit file arguments or nearest project marker.
pub fn detect_lang(cwd: &Path, args: &[String], forced: Option<Lang>) -> Lang {
    if let Some(lang) = forced {
        return lang;
    }

    // 1. Explicit source file arguments take precedence
    for a in tool_args(args) {
        if a.starts_with('-') {
            continue;
        }
        if a.ends_with(".c") || a.ends_with(".cc") || a.ends_with(".cpp") || a.ends_with(".cxx") {
            return Lang::Cpp;
        }
        if a.ends_with(".ts") || a.ends_with(".tsx") || a.ends_with("tsconfig.json") {
            return Lang::TypeScript;
        }
        if a.ends_with(".rs") || a.ends_with("Cargo.toml") {
            return Lang::Rust;
        }
    }

    // 2. Walk up from cwd for the nearest project marker
    let mut cur = cwd.canonicalize().unwrap_or_else(|_| cwd.to_path_buf());
    loop {
        let has_rust = cur.join("Cargo.toml").is_file();
        let has_ts = cur.join("tsconfig.json").is_file();
        let has_cpp = cur.join("CMakeLists.txt").is_file() || has_makefile(&cur);

        if has_rust {
            return Lang::Rust;
        }
        if has_ts {
            return Lang::TypeScript;
        }
        if has_cpp {
            return Lang::Cpp;
        }
        if !cur.pop() {
            break;
        }
    }

    Lang::Rust
}

pub fn has_makefile(dir: &Path) -> bool {
    ["GNUmakefile", "makefile", "Makefile"]
        .iter()
        .any(|f| dir.join(f).is_file())
}

pub fn is_cpp_source(arg: &str) -> bool {
    !arg.starts_with('-') && [".c", ".cc", ".cpp", ".cxx"].iter().any(|e| arg.ends_with(e))
}

pub fn has_cpp_source_args(args: &[String]) -> bool {
    args.iter().any(|a| is_cpp_source(a))
}

pub fn is_cpp_file_arg(args: &[String]) -> bool {
    args.iter().any(|a| {
        !a.starts_with('-') && (a.ends_with(".cc") || a.ends_with(".cpp") || a.ends_with(".cxx"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(items: &[&str]) -> Vec<String> {
        items.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn extracts_lang_flag() {
        let (l, rest) = extract_lang_flag(&s(&["--lang", "ts", "--noEmit"])).unwrap();
        assert_eq!(l, Some(Lang::TypeScript));
        assert_eq!(rest, s(&["--noEmit"]));

        let (l2, rest2) = extract_lang_flag(&s(&["--lang=cpp", "main.cpp"])).unwrap();
        assert_eq!(l2, Some(Lang::Cpp));
        assert_eq!(rest2, s(&["main.cpp"]));

        assert!(extract_lang_flag(&s(&["--lang", "pyton", "check"])).is_err());
        assert!(extract_lang_flag(&s(&["check", "--lang"])).is_err());
        let (l3, rest3) =
            extract_lang_flag(&s(&["--lang=ts", "test", "--", "--lang", "x"])).unwrap();
        assert_eq!(l3, Some(Lang::TypeScript));
        assert_eq!(rest3, s(&["test", "--", "--lang", "x"]));
    }

    #[test]
    fn detects_from_file_args() {
        let p = Path::new(".");
        assert_eq!(detect_lang(p, &s(&["hello.cpp"]), None), Lang::Cpp);
        assert_eq!(detect_lang(p, &s(&["src/app.ts"]), None), Lang::TypeScript);
        assert_eq!(detect_lang(p, &s(&["main.rs"]), None), Lang::Rust);
    }
}
