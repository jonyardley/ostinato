//! Pricing an attempt's sessions in process when it ends, so its
//! `attempt_ended` line carries `session_costs` for the spend limit.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use ostinato_price::{PriceError, SessionCost, SessionQuery, price_session};

/// Each session priced in full, and why each other one could not be. A
/// session that fails is tried `tries` times, `wait` apart, while its
/// transcript may still be flushing; one never priced is left out, so the
/// attempt counts as unpriced rather than free.
#[must_use]
pub fn price_sessions(
    sessions: &[String],
    cwd: &Path,
    projects: &Path,
    tries: u32,
    wait: Duration,
) -> (BTreeMap<String, f64>, Vec<String>) {
    let mut priced = BTreeMap::new();
    let mut unpriced = Vec::new();
    for session in sessions {
        let query = SessionQuery::new(session.clone())
            .with_cwd(cwd)
            .with_projects_dir(projects);
        let mut said = in_full(session, price_session(&query));
        for _ in 1..tries.max(1) {
            if said.is_ok() {
                break;
            }
            std::thread::sleep(wait);
            said = in_full(session, price_session(&query));
        }
        match said {
            Ok(usd) => {
                priced.insert(session.clone(), usd);
            }
            Err(why) => unpriced.push(why),
        }
    }
    (priced, unpriced)
}

fn in_full(session: &str, priced: Result<SessionCost, PriceError>) -> Result<f64, String> {
    let cost = priced.map_err(|err| format!("the session {session} could not be priced: {err}"))?;
    if !cost.unknown_models.is_empty() {
        return Err(format!(
            "the session {session} used models with no price: {:?}",
            cost.unknown_models
        ));
    }
    if cost.unreadable_files > 0 {
        return Err(format!(
            "{} of the session {session}'s subagent transcripts could not be read",
            cost.unreadable_files
        ));
    }
    let total = ostinato_record::round_usd(cost.total_usd);
    if total.is_finite() && !total.is_sign_negative() {
        Ok(total)
    } else {
        Err(format!(
            "the session {session}'s total, {total}, is not a cost"
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prices_a_session_in_full_and_leaves_out_one_it_cannot_find() {
        let projects =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/transcripts/agreed");
        let found = "11111111-1111-4111-8111-111111111111".to_owned();
        let missing = "0a1b2c3d".to_owned();
        let (priced, unpriced) = price_sessions(
            &[found.clone(), missing],
            Path::new("/work/elsewhere"),
            &projects,
            2,
            Duration::ZERO,
        );
        assert_eq!(priced.keys().collect::<Vec<_>>(), [&found], "{unpriced:?}");
        assert!(priced[&found] > 0.0);
        assert_eq!(unpriced.len(), 1);
        assert!(
            unpriced[0].contains("0a1b2c3d could not be priced"),
            "{unpriced:?}"
        );
    }
}
