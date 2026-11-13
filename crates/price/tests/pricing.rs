//! Prices the hand written transcripts under fixtures/transcripts. Nothing
//! here reads the real ~/.claude/projects: every query names a fixtures
//! folder.

use ostinato_price::{ModelCost, PriceError, SessionCost, SessionQuery, price_session};
use std::error::Error;
use std::path::PathBuf;

type TestResult = Result<(), Box<dyn Error>>;

const ALPHA: &str = "11111111-1111-4111-8111-111111111111";
const BETA: &str = "22222222-2222-4222-8222-222222222222";
const GAMMA: &str = "33333333-3333-4333-8333-333333333333";
const DELTA: &str = "44444444-4444-4444-8444-444444444444";
const EPSILON: &str = "55555555-5555-4555-8555-555555555555";

fn fixtures(which: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/transcripts")
        .join(which)
}

fn price(which: &str, session: &str) -> Result<SessionCost, PriceError> {
    price_session(&SessionQuery::new(session).with_projects_dir(&fixtures(which)))
}

fn model<'a>(cost: &'a SessionCost, id: &str) -> Result<&'a ModelCost, Box<dyn Error>> {
    cost.models
        .iter()
        .find(|row| row.model == id)
        .ok_or_else(|| format!("no row for {id}").into())
}

fn near(actual: f64, expected: f64) -> bool {
    (actual - expected).abs() < 1e-9
}

#[test]
fn a_session_with_two_models_and_two_subagents() -> TestResult {
    let cost = price("agreed", ALPHA)?;
    assert_eq!(cost.session_id, ALPHA);
    let models: Vec<&str> = cost.models.iter().map(|row| row.model.as_str()).collect();
    assert_eq!(
        models,
        [
            "claude-haiku-4-5-20251001",
            "claude-opus-4-7",
            "claude-sonnet-4-6"
        ]
    );

    // The opus row sums the main transcript (a request spread over two lines
    // counts once) and one subagent.
    let opus = model(&cost, "claude-opus-4-7")?;
    assert_eq!(
        (
            opus.input_tokens,
            opus.output_tokens,
            opus.cache_read_tokens,
            opus.cache_write_5m_tokens,
            opus.cache_write_1h_tokens
        ),
        (1510, 3950, 81_000, 11_000, 15_000)
    );
    assert!(near(opus.cost_usd, 0.365_55));

    let sonnet = model(&cost, "claude-sonnet-4-6")?;
    assert_eq!(
        (
            sonnet.input_tokens,
            sonnet.cache_write_5m_tokens,
            sonnet.cache_write_1h_tokens
        ),
        (800, 4000, 0)
    );
    assert!(near(sonnet.cost_usd, 0.0255));

    // The dated model id has its own row, and its two cache tiers are priced
    // apart: 8000 five minute and 1500 one hour tokens.
    let haiku = model(&cost, "claude-haiku-4-5-20251001")?;
    assert_eq!(
        (haiku.cache_write_5m_tokens, haiku.cache_write_1h_tokens),
        (8000, 1500)
    );
    assert!(near(haiku.cost_usd, 0.026_84));

    assert!(near(cost.total_usd, 0.417_89));
    assert_eq!(cost.unknown_models, Vec::<String>::new());
    Ok(())
}

#[test]
fn a_malformed_line_is_counted_and_skipped() -> TestResult {
    let cost = price("agreed", ALPHA)?;
    assert_eq!(cost.malformed_lines, 1);
    let clean = price("agreed", BETA)?;
    assert_eq!(clean.malformed_lines, 0);
    Ok(())
}

#[test]
fn usage_with_a_negative_or_quoted_count_is_malformed() -> TestResult {
    let cost = price("current", EPSILON)?;
    assert_eq!(cost.malformed_lines, 2);
    assert_eq!(cost.models, Vec::<ModelCost>::new());
    Ok(())
}

#[test]
fn a_session_with_nothing_priced_totals_positive_zero() -> TestResult {
    let cost = price("current", EPSILON)?;
    assert!(near(cost.total_usd, 0.0));
    assert!(cost.total_usd.is_sign_positive(), "{}", cost.total_usd);
    Ok(())
}

#[test]
fn the_total_is_the_sum_of_the_rounded_rows() -> TestResult {
    for (which, session) in [
        ("agreed", ALPHA),
        ("agreed", BETA),
        ("current", GAMMA),
        ("current", DELTA),
    ] {
        let cost = price(which, session)?;
        let rows = cost.models.iter().map(|row| row.cost_usd).sum::<f64>();
        assert!(
            (cost.total_usd - rows).abs() < 1e-12,
            "{session}: total {} rows {rows}",
            cost.total_usd
        );
    }
    Ok(())
}

#[test]
fn a_synthetic_message_costs_nothing_and_has_no_row() -> TestResult {
    let cost = price("agreed", ALPHA)?;
    assert!(cost.models.iter().all(|row| row.model != "<synthetic>"));
    Ok(())
}

#[test]
fn missing_token_fields_count_as_zero() -> TestResult {
    let cost = price("agreed", BETA)?;
    let fable = model(&cost, "claude-fable-5-1")?;
    assert_eq!((fable.input_tokens, fable.output_tokens), (25, 2000));
    assert!(near(fable.cost_usd, 0.235));
    assert!(near(model(&cost, "claude-sonnet-4-6")?.cost_usd, 0.005_85));
    assert!(near(cost.total_usd, 0.240_85));
    Ok(())
}

#[test]
fn current_prices_and_the_long_prompt_tier() -> TestResult {
    let cost = price("current", GAMMA)?;
    assert!(near(model(&cost, "claude-opus-5-5")?.cost_usd, 0.06));
    // The subagent's sonnet request joins the main transcript's.
    assert!(near(model(&cost, "claude-sonnet-5-5")?.cost_usd, 0.0167));
    // One haiku request under 100,000 prompt tokens, one over: priced apart.
    assert!(near(model(&cost, "claude-haiku-5-5")?.cost_usd, 0.0228));
    assert!(near(model(&cost, "claude-fable-5-2")?.cost_usd, 0.009));
    assert!(near(cost.total_usd, 0.1085));
    Ok(())
}

#[test]
fn an_unknown_model_is_reported_with_its_tokens_and_no_cost() -> TestResult {
    let cost = price("current", GAMMA)?;
    assert_eq!(cost.unknown_models, ["claude-unreleased-9"]);
    let unknown = model(&cost, "claude-unreleased-9")?;
    assert_eq!((unknown.input_tokens, unknown.output_tokens), (700, 70));
    assert!(near(unknown.cost_usd, 0.0));
    Ok(())
}

#[test]
fn a_session_that_only_ran_subagents_is_priced() -> TestResult {
    let cost = price("current", DELTA)?;
    assert!(near(cost.total_usd, 0.0024));
    Ok(())
}

#[test]
fn the_working_directory_narrows_the_search_but_does_not_hide_the_session() -> TestResult {
    let dir = fixtures("agreed");
    let right = SessionQuery::new(ALPHA)
        .with_cwd("/work/fixtures/alpha")
        .with_projects_dir(&dir);
    let wrong = SessionQuery::new(ALPHA)
        .with_cwd("/work/fixtures/beta")
        .with_projects_dir(&dir);
    let unrelated = SessionQuery::new(ALPHA)
        .with_cwd("/somewhere/else")
        .with_projects_dir(&dir);
    let expected = price_session(&SessionQuery::new(ALPHA).with_projects_dir(&dir))?;
    assert_eq!(price_session(&right)?, expected);
    assert_eq!(price_session(&wrong)?, expected);
    assert_eq!(price_session(&unrelated)?, expected);
    Ok(())
}

#[test]
fn the_price_table_provenance_is_in_the_result() -> TestResult {
    let cost = price("agreed", BETA)?;
    assert!(cost.price_table_source.starts_with("https://"));
    assert_eq!(cost.price_table_read_on.len(), 10);
    Ok(())
}

#[test]
fn an_unknown_session_is_an_error_naming_where_it_looked() -> TestResult {
    let err = price("agreed", "99999999-9999-4999-8999-999999999999")
        .err()
        .ok_or("expected an error")?;
    assert!(matches!(err, PriceError::SessionNotFound { .. }));
    assert!(err.to_string().contains("transcripts/agreed"));
    Ok(())
}

#[test]
fn a_session_id_cannot_climb_out_of_the_projects_folder() -> TestResult {
    for bad in [
        "..",
        "../agreed",
        "-work-fixtures-alpha/../-work-fixtures-beta",
    ] {
        let err = price("agreed", bad).err().ok_or("expected an error")?;
        assert!(matches!(err, PriceError::InvalidSessionId(_)), "{bad}");
    }
    Ok(())
}
