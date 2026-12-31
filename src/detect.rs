use std::env;
use std::path::Path;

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

/// Strip `--lang <val>` or `--lang=<val>` from `args`, returning `(override, remaining_args)`.
pub fn extract_lang_flag(args: &[String]) -> (Option<Lang>, Vec<String>) {
    let mut forced = None;
    let mut out = Vec::with_capacity(args.len());
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if a == "--lang" {
            if let Some(next) = args.get(i + 1) {
                forced = Lang::parse(next);
                i += 2;
                continue;
            }
        } else if let Some(val) = a.strip_prefix("--lang=") {
            forced = Lang::parse(val);
            i += 1;
            continue;
        }
        out.push(a.clone());
        i += 1;
    }
    if forced.is_none()
        && let Ok(env_lang) = env::var("TACH_LANG")
    {
        forced = Lang::parse(&env_lang);
    }
    (forced, out)
}

/// Detect project language from explicit file arguments or nearest project marker.
pub fn detect_lang(cwd: &Path, args: &[String], forced: Option<Lang>) -> Lang {
    if let Some(lang) = forced {
        return lang;
    }

    // 1. Explicit source file arguments take precedence
    for a in args {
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
        let has_cpp = cur.join("CMakeLists.txt").is_file() || cur.join("Makefile").is_file();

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

pub fn has_cpp_source_args(args: &[String]) -> bool {
    args.iter().any(|a| {
        !a.starts_with('-')
            && (a.ends_with(".c")
                || a.ends_with(".cc")
                || a.ends_with(".cpp")
                || a.ends_with(".cxx"))
    })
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
        let (l, rest) = extract_lang_flag(&s(&["--lang", "ts", "--noEmit"]));
        assert_eq!(l, Some(Lang::TypeScript));
        assert_eq!(rest, s(&["--noEmit"]));

        let (l2, rest2) = extract_lang_flag(&s(&["--lang=cpp", "main.cpp"]));
        assert_eq!(l2, Some(Lang::Cpp));
        assert_eq!(rest2, s(&["main.cpp"]));
    }

    #[test]
    fn detects_from_file_args() {
        let p = Path::new(".");
        assert_eq!(detect_lang(p, &s(&["hello.cpp"]), None), Lang::Cpp);
        assert_eq!(detect_lang(p, &s(&["src/app.ts"]), None), Lang::TypeScript);
        assert_eq!(detect_lang(p, &s(&["main.rs"]), None), Lang::Rust);
    }
}
