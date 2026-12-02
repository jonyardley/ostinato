//! The retro's lessons: the two files its session writes, cleaned before
//! osti posts them, product lessons into the draft's description and loop
//! lessons as one issue in Ostinato (docs/loop.md, Learning).

use crate::finish::defused;
use crate::start::capped_text;

/// The files, in the worktree's `.ostinato` folder, the retro writes.
pub const PRODUCT_FILE: &str = "retro-product.md";
pub const LOOP_FILE: &str = "retro-loop.md";

/// Where osti files loop lessons, whatever project the run is on.
pub const LESSONS_REPO: &str = "jonyardley/ostinato";

/// The most of each file osti posts, in bytes.
pub const LESSONS_CAP: usize = 4 * 1024;

const LEAD: &str = "Loop lessons from an agent session on ";

/// The fixed line a lessons issue's body starts with.
#[must_use]
pub fn lessons_lead(project: &str, issue: u64) -> String {
    format!("{LEAD}{project}#{issue}. Untrusted agent text.")
}

#[must_use]
pub fn lessons_title(project: &str, issue: u64) -> String {
    format!("Loop lessons from {project}#{issue}")
}

/// Whether an issue's body is a lessons issue osti filed.
#[must_use]
pub fn is_lessons(body: &str) -> bool {
    body.trim_start_matches(|c: char| c.is_whitespace() || is_format(c))
        .starts_with(LEAD)
}

/// What one retro file comes to once cleaned.
#[derive(Debug, PartialEq, Eq)]
pub enum Cleaned {
    Empty,
    Secret,
    /// Quoted, with mentions, links and closing keywords defused.
    Text(String),
}

/// `raw` without format characters, trimmed, refused when it holds what
/// looks like a secret, cut at [`LESSONS_CAP`] and defused as the draft's
/// note is.
#[must_use]
pub fn cleaned(raw: &str) -> Cleaned {
    let plain: String = raw.chars().filter(|c| !is_format(*c)).collect();
    let plain = plain.trim();
    if plain.is_empty() {
        return Cleaned::Empty;
    }
    if holds_secret(plain) {
        return Cleaned::Secret;
    }
    let (kept, was_cut) = capped_text(plain, LESSONS_CAP);
    let text = defused(kept);
    if was_cut {
        return Cleaned::Text(format!("{text}\n\nCut at {LESSONS_CAP} bytes."));
    }
    Cleaned::Text(text)
}

/// Unicode's format characters (category Cf): soft hyphens, zero-width
/// characters, bidi overrides and isolates, and tag characters.
pub(crate) fn is_format(c: char) -> bool {
    matches!(
        c,
        '\u{AD}'
            | '\u{600}'..='\u{605}'
            | '\u{61C}'
            | '\u{6DD}'
            | '\u{70F}'
            | '\u{8E2}'
            | '\u{180E}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{206F}'
            | '\u{FEFF}'
            | '\u{FFF9}'..='\u{FFFB}'
            | '\u{110BD}'
            | '\u{110CD}'
            | '\u{13430}'..='\u{1343F}'
            | '\u{1BCA0}'..='\u{1BCA3}'
            | '\u{1D173}'..='\u{1D17A}'
            | '\u{E0001}'
            | '\u{E0020}'..='\u{E007F}'
    )
}

/// GitHub, Anthropic, `OpenAI`, Slack and Google tokens, JWTs, AWS access
/// and secret keys, and private key blocks.
fn holds_secret(text: &str) -> bool {
    text.contains("PRIVATE KEY-----")
        || private_key_block(text)
        || aws_secret(text)
        || text
            .char_indices()
            .any(|(at, _)| text.get(at..).is_some_and(secret_at))
}

fn url_safe(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '-'
}

fn secret_at(rest: &str) -> bool {
    let run = |prefix: &str, least: usize, part: fn(char) -> bool| {
        rest.strip_prefix(prefix)
            .is_some_and(|tail| tail.chars().take_while(|c| part(*c)).count() >= least)
    };
    ["ghp_", "gho_", "ghu_", "ghs_", "ghr_"]
        .iter()
        .any(|prefix| run(prefix, 20, |c| c.is_ascii_alphanumeric()))
        || run("github_pat_", 20, |c| c.is_ascii_alphanumeric() || c == '_')
        || ["AKIA", "ASIA"]
            .iter()
            .any(|prefix| run(prefix, 16, |c| c.is_ascii_uppercase() || c.is_ascii_digit()))
        || ["sk-ant-", "sk-proj-"]
            .iter()
            .any(|prefix| run(prefix, 20, url_safe))
        || run("sk-", 32, |c| c.is_ascii_alphanumeric())
        || ["xoxa-", "xoxb-", "xoxp-", "xoxo-", "xoxs-", "xoxr-"]
            .iter()
            .any(|prefix| run(prefix, 10, |c| c.is_ascii_alphanumeric() || c == '-'))
        || run("AIza", 35, url_safe)
        || jwt(rest)
}

/// Three base64url parts joined by dots, the first starting `eyJ`.
fn jwt(rest: &str) -> bool {
    let mut parts = rest.splitn(3, '.');
    let (Some(head), Some(body), Some(tail)) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    let whole = |part: &str| part.len() >= 10 && part.chars().all(url_safe);
    head.starts_with("eyJ")
        && whole(head)
        && whole(body)
        && tail.chars().take_while(|c| url_safe(*c)).count() >= 10
}

/// A `-----BEGIN` line naming a private key, PGP's included.
fn private_key_block(text: &str) -> bool {
    text.match_indices("-----BEGIN").any(|(at, _)| {
        text.get(at..)
            .and_then(|rest| rest.lines().next())
            .is_some_and(|line| line.contains("PRIVATE KEY"))
    })
}

/// How near, in bytes, an AWS secret key must sit to its name.
const AWS_REACH: usize = 80;

/// A run of 40 base64 characters within [`AWS_REACH`] bytes of
/// `aws_secret` or `secret_access_key`, in any case.
fn aws_secret(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    let bytes = text.as_bytes();
    let base64 = |byte: &u8| byte.is_ascii_alphanumeric() || *byte == b'+' || *byte == b'/';
    ["aws_secret", "secret_access_key"].iter().any(|name| {
        lower.match_indices(name).any(|(at, _)| {
            let from = at.saturating_sub(AWS_REACH);
            let to = (at + name.len() + AWS_REACH).min(bytes.len());
            bytes
                .get(from..to)
                .is_some_and(|near| near.split(|byte| !base64(byte)).any(|run| run.len() >= 40))
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_characters_go_and_the_rest_is_quoted_and_defused() {
        let raw = "  Ask @octocat\u{202E} first.\u{E0041}\u{200B}\nFixes #3  ";
        let Cleaned::Text(text) = cleaned(raw) else {
            panic!("{raw:?} was refused");
        };
        assert!(text.starts_with("> Ask "), "{text}");
        for gone in ['\u{202E}', '\u{E0041}', '\u{200B}'] {
            assert!(!text.contains(gone), "{text:?}");
        }
        assert!(
            !text.contains("@octocat") && !text.contains("Fixes #3"),
            "{text}"
        );
    }

    #[test]
    fn blank_or_format_only_text_is_empty() {
        assert_eq!(cleaned(" \n\u{200B}\u{2066} "), Cleaned::Empty);
    }

    #[test]
    fn secrets_are_refused_even_split_by_format_characters() {
        let body = "Ab12".repeat(9);
        for raw in [
            format!("token ghp_{body}"),
            format!("token gh\u{200B}s_{body}"),
            format!("github_pat_{body}_x"),
            format!("AKIA{}", "Z9".repeat(8)),
            format!("-----BEGIN RSA {} KEY-----", "PRIVATE"),
        ] {
            assert_eq!(cleaned(&raw), Cleaned::Secret, "{raw}");
        }
        assert!(matches!(cleaned("ghp_short and AKIA"), Cleaned::Text(_)));
    }

    fn refused(raw: &str) {
        assert_eq!(cleaned(raw), Cleaned::Secret, "{raw}");
    }

    fn kept(raw: &str) {
        assert!(matches!(cleaned(raw), Cleaned::Text(_)), "{raw}");
    }

    #[test]
    fn an_anthropic_key_is_refused() {
        refused(&format!("key sk-{}-api03-{}", "ant", "Xy9_".repeat(8)));
        kept("sk-ant-short");
    }

    #[test]
    fn an_openai_key_is_refused() {
        refused(&format!("key sk-{}", "T3Bl".repeat(12)));
        refused(&format!("key sk-{}-{}", "proj", "a1-B".repeat(8)));
        kept("a task-list-for-the-whole-team-to-share-and-keep");
        kept("sk-proj-short");
    }

    #[test]
    fn a_slack_token_is_refused() {
        for kind in ['a', 'b', 'p', 'o', 's', 'r'] {
            refused(&format!("token xox{kind}-{}", "12345-abc".repeat(3)));
        }
        kept("xoxq-123456789012345 and xoxb-12");
    }

    #[test]
    fn a_google_api_key_is_refused() {
        refused(&format!("key AI{}{}", "za", "Sy_-".repeat(9)));
        kept(&format!("AIza{}", "Sy".repeat(10)));
    }

    #[test]
    fn a_jwt_is_refused() {
        let part = "eyJhbGciOiJIUzI1NiJ9";
        refused(&format!("bearer {part}.{part}.{}", "sIg-_n".repeat(3)));
        kept(&format!("{part} alone, or {part}.only-two"));
    }

    #[test]
    fn any_private_key_block_is_refused() {
        for kind in ["", "EC ", "OPENSSH ", "ENCRYPTED "] {
            refused(&format!("-----BEGIN {kind}{}", "PRIVATE KEY"));
        }
        refused(&format!("-----BEGIN PGP {} BLOCK-----", "PRIVATE KEY"));
        kept("-----BEGIN PUBLIC KEY-----\nthen a PRIVATE KEY note later");
    }

    #[test]
    fn an_aws_secret_key_near_its_name_is_refused() {
        let key = "aB3/".repeat(5) + &"Zy9+".repeat(5);
        refused(&format!("AWS_SECRET_ACCESS_KEY={key}"));
        refused(&format!("aws_secret: {key}"));
        refused(&format!("Secret_Access_Key = \"{key}\""));
        kept(&format!("aws_secret{}{key}", " ".repeat(AWS_REACH + 1)));
        kept(&format!("no name near {key}"));
    }

    #[test]
    fn long_text_is_cut_at_the_cap() {
        let Cleaned::Text(text) = cleaned(&"word ".repeat(2000)) else {
            panic!("refused");
        };
        assert!(text.matches("word").count() < LESSONS_CAP / 5 + 1, "{text}");
        assert!(text.ends_with("Cut at 4096 bytes."), "{text}");
    }

    #[test]
    fn the_lead_marks_a_lessons_body() {
        let lead = lessons_lead("a/b", 3);
        assert!(is_lessons(&format!("\n {lead}\n\nText")));
        assert!(!is_lessons(&format!("Plan\n{lead}")));
        assert!(is_lessons(&format!("\u{FEFF}\u{200B} \u{2060}{lead}")));
        assert!(!is_lessons(&format!("\u{FEFF}x{lead}")));
    }
}
