//! `osti spend`: owned by loop lane 6 (#67). Prints what the project's
//! sessions cost in the last `--hours` hours, from its run record, as
//! `ostinato_record::read_spend` sums it.
//!
//! Prints the figure in US dollars at API prices and exits 0. Warns on
//! standard error of each line it skipped that may have held a cost. An
//! attempt in the window that osti could not price, a line it could not
//! read that may hold a cost in the window, or a record that cannot be
//! read, prints no figure and exits 1, so a caller stops rather than spend
//! blind.

use std::process::ExitCode;

use ostinato_record::{Spend, now_utc, read_spend, record_path, records_dir, utc_seconds};

use super::CmdResult;
use crate::SpendArgs;

/// Runs `osti spend`.
pub fn run(args: &SpendArgs) -> CmdResult {
    let path = record_path(&records_dir()?, &args.project)?;
    let now = utc_seconds(&now_utc()?).ok_or("the clock gave a time osti cannot read")?;
    let read = read_spend(&path, now, args.hours)?;
    for (number, why) in &read.unread {
        eprintln!(
            "osti: warning: skipped line {number} of {}, so the spend may be missing it: {why}",
            path.display()
        );
    }
    match read.spend {
        Spend::Usd(usd) => {
            println!("{usd}");
            Ok(ExitCode::SUCCESS)
        }
        Spend::Unpriced { item, at } => Err(format!(
            "the attempt at {item} that ended at {at} could not be priced, so osti cannot say what the window cost"
        )
        .into()),
        Spend::Unread { what } => Err(format!(
            "{what}, and it may hold a cost in the window, so osti cannot say what the window cost"
        )
        .into()),
        _ => Err("osti spend does not know this kind of spend".into()),
    }
}
