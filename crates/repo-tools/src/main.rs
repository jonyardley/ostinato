//! `ostinato-repo-tools`: the repo's own safety checks, one subcommand
//! each. See the library's documentation for what each does.

use std::process::ExitCode;

use ostinato_repo_tools::{lints, pr_body, ready};

const USAGE: &str =
    "usage: ostinato-repo-tools <pr-body [PR] | ready-hook [--version N] | check-lints>";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["pr-body"] => pr_body::main(None),
        ["pr-body", pr] => pr_body::main(Some(pr)),
        ["ready-hook"] => ready::main(),
        ["ready-hook", "--version", expected] => ready::main_expecting(expected),
        ["check-lints"] => lints::main(),
        // The hook's settings name `ready-hook`; anything else refuses there
        // too, with exit 2, so a typo in the settings cannot fail open.
        [first, ..] if first.starts_with("ready") => {
            eprintln!("{}{USAGE}", ready::PREFIX);
            ready::REFUSE
        }
        _ => {
            eprintln!("{USAGE}");
            1
        }
    };
    ExitCode::from(code)
}
