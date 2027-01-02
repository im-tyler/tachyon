//! Offers to install a language's fast tools the first time they are missed.
//!
//! Nothing is downloaded without a "yes" typed at a terminal. Scripts and CI
//! get one line that says what to run.

use std::env;
use std::fs;
use std::io::{self, BufRead, IsTerminal, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use crate::cache::cache_path;
use crate::detect::{Lang, has_cpp_source_args};
use crate::tools::ToolPaths;
use crate::update;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Task {
    Check,
    Build,
    Test,
    Release,
}

#[derive(Debug, PartialEq, Eq)]
enum Offer {
    Ask,
    Hint,
    Silent,
}

/// The tools for this task, with the ones just installed if the user agreed.
pub fn discover_or_offer(lang: Lang, task: Task, args: &[String]) -> ToolPaths {
    let paths = ToolPaths::discover();
    let missing = missing_tools(&paths, lang, task, args);
    if missing.is_empty() || !update::has_prebuilt(lang) {
        return paths;
    }

    let scope = scope(lang);
    let state = cache_path(&format!("offer-{scope}.txt"));
    let remembered = state
        .as_ref()
        .and_then(|p| fs::read_to_string(p).ok())
        .unwrap_or_default();
    let remember = |answer: &str| {
        if let Some(p) = &state {
            let _ = p.parent().map(fs::create_dir_all);
            let _ = fs::write(p, answer);
        }
    };

    let tools = missing.join(", ");
    match decide(is_interactive(), opted_out(), remembered.trim()) {
        Offer::Silent => paths,
        Offer::Hint => {
            eprintln!("[tach] faster tools are available ({tools}): run `tach update {scope}`");
            remember("hinted");
            paths
        }
        Offer::Ask => match ask(lang, &tools) {
            Some(true) => {
                let installed = update::run_update(&[scope.to_string()]);
                if installed != ExitCode::SUCCESS {
                    eprintln!("[tach] continuing without the tools that failed to install");
                }
                eprintln!();
                ToolPaths::discover()
            }
            Some(false) => {
                eprintln!("[tach] not asking again; `tach update {scope}` installs them any time\n");
                remember("no");
                paths
            }
            None => paths,
        },
    }
}

/// Only what `tach update` can provide and this task would use.
fn missing_tools(
    paths: &ToolPaths,
    lang: Lang,
    task: Task,
    args: &[String],
) -> Vec<&'static str> {
    let wanted: Vec<(&'static str, &Option<PathBuf>)> = match lang {
        Lang::Rust => vec![
            ("Blaze", &paths.blaze),
            ("mbx", &paths.mbx),
            ("Forge", &paths.forge),
        ],
        Lang::TypeScript if task == Task::Check => vec![("ftl-ts", &paths.ftl_ts)],
        Lang::Cpp if task != Task::Test && has_cpp_source_args(args) => {
            vec![("ftlc", &paths.ftlc)]
        }
        _ => Vec::new(),
    };
    wanted
        .into_iter()
        .filter(|(_, path)| path.is_none())
        .map(|(name, _)| name)
        .collect()
}

fn scope(lang: Lang) -> &'static str {
    match lang {
        Lang::Rust => "rust",
        Lang::TypeScript => "ts",
        Lang::Cpp => "cpp",
    }
}

fn decide(interactive: bool, opted_out: bool, remembered: &str) -> Offer {
    match (opted_out, remembered, interactive) {
        (true, ..) | (_, "no", _) => Offer::Silent,
        (_, _, true) => Offer::Ask,
        (_, "hinted", false) => Offer::Silent,
        (_, _, false) => Offer::Hint,
    }
}

fn opted_out() -> bool {
    env::var("TACH_NO_PROMPT").as_deref() == Ok("1")
}

/// A person can answer: both ends are a terminal, and this is no CI job.
fn is_interactive() -> bool {
    let set = |key: &str| env::var_os(key).is_some_and(|v| !v.is_empty() && v != "false");
    io::stdin().is_terminal()
        && io::stderr().is_terminal()
        && !set("CI")
        && env::var("TERM").as_deref() != Ok("dumb")
}

/// `None` when there was no answer (end of input).
fn ask(lang: Lang, tools: &str) -> Option<bool> {
    let extra = if lang == Lang::Rust && env::var("TACH_NO_RUSTUP").as_deref() != Ok("1") {
        ", and a Rust toolchain for Forge if none fits (your default stays)"
    } else {
        ""
    };
    eprintln!("[tach] This project can use faster tools that are not installed: {tools}.");
    eprintln!("       They are downloaded from their GitHub releases and checksum-verified{extra}.");
    loop {
        eprint!("       Install them now? [Y/n] ");
        let _ = io::stderr().flush();
        let mut line = String::new();
        if io::stdin().lock().read_line(&mut line).unwrap_or(0) == 0 {
            eprintln!();
            return None;
        }
        if let Some(answer) = parse_answer(&line) {
            return Some(answer);
        }
    }
}

fn parse_answer(line: &str) -> Option<bool> {
    match line.trim().to_ascii_lowercase().as_str() {
        "" | "y" | "yes" => Some(true),
        "n" | "no" => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asks_only_a_person_who_has_not_said_no() {
        assert_eq!(decide(true, false, ""), Offer::Ask);
        assert_eq!(decide(true, false, "hinted"), Offer::Ask);
        assert_eq!(decide(true, false, "no"), Offer::Silent);
        assert_eq!(decide(false, false, ""), Offer::Hint);
        assert_eq!(decide(false, false, "hinted"), Offer::Silent);
        assert_eq!(decide(true, true, ""), Offer::Silent);
    }

    #[test]
    fn understands_answers() {
        for yes in ["\n", "y\n", "YES\r\n"] {
            assert_eq!(parse_answer(yes), Some(true));
        }
        assert_eq!(parse_answer("n\n"), Some(false));
        assert_eq!(parse_answer("what\n"), None);
    }
}
