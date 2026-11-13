//! `osti price --session ID`: owned by lane B (pricing). Prints the session's
//! price as JSON.

use super::CmdResult;
use crate::PriceArgs;
use ostinato_price::SessionQuery;
use std::process::ExitCode;

/// Runs `osti price`.
pub fn run(args: &PriceArgs) -> CmdResult {
    let mut query = SessionQuery::new(args.session.clone());
    query.cwd.clone_from(&args.cwd);
    query.projects_dir.clone_from(&args.projects_dir);
    let cost = ostinato_price::price_session(&query)?;
    println!("{}", serde_json::to_string_pretty(&cost)?);
    Ok(ExitCode::SUCCESS)
}
