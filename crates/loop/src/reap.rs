//! The issues whose loop pull request merged: docs/loop.md, "Ready". A
//! loop pull request is one from `loop/N` in the same repository into
//! main, opened by the agent. One counts only if it merged after the
//! owner last reopened the issue, so the owner can reopen it for more work.

use serde_json::Value;

/// One read for the merged loop pull requests and the open issues.
pub const REAP_QUERY: &str = "query($owner: String!, $name: String!, $base: String!) { repository(owner: $owner, name: $name) { mergedLoop: pullRequests(states: MERGED, baseRefName: $base, first: 100, orderBy: {field: UPDATED_AT, direction: DESC}) { nodes { number url headRefName isCrossRepository mergedAt author { __typename login } } } openIssues: issues(states: OPEN, first: 100, orderBy: {field: UPDATED_AT, direction: DESC}) { nodes { number labels(first: 100) { nodes { name } } reopened: timelineItems(itemTypes: [REOPENED_EVENT], last: 100) { nodes { ... on ReopenedEvent { createdAt actor { login } } } } } } } }";

/// An open issue whose loop pull request merged, with its labels.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Merged {
    pub issue: u64,
    pub pr: u64,
    pub url: String,
    pub labels: Vec<String>,
}

impl Merged {
    /// What the agent says as it closes the issue.
    #[must_use]
    pub fn comment(&self) -> String {
        format!(
            "osti closed this issue because its loop pull request {} merged into main.",
            self.url
        )
    }

    /// The issue's own spelling of each of `names` it carries.
    #[must_use]
    pub fn carried<'a>(&'a self, names: &[&str]) -> Vec<&'a str> {
        self.labels
            .iter()
            .filter(|label| names.iter().any(|name| label.eq_ignore_ascii_case(name)))
            .map(String::as_str)
            .collect()
    }
}

/// The open issues with a merged loop pull request by `agent`, newest
/// pull request first, one entry per issue.
///
/// # Errors
///
/// Text saying what GitHub's answer lacks.
pub fn merged(json: &str, agent: &str, owner: &str) -> Result<Vec<Merged>, String> {
    let all: Value = serde_json::from_str(json).map_err(|err| err.to_string())?;
    let mut open = Vec::new();
    for node in nodes(&all, "/data/repository/openIssues/nodes")? {
        let issue = number(node)?;
        let labels = node
            .pointer("/labels/nodes")
            .and_then(Value::as_array)
            .ok_or("GitHub's answer has no labels for an open issue")?
            .iter()
            .map(|label| text(label, "/name"))
            .collect::<Result<Vec<_>, _>>()?;
        open.push((issue, labels, reopened(node, owner)?));
    }
    let mut found: Vec<Merged> = Vec::new();
    for node in nodes(&all, "/data/repository/mergedLoop/nodes")? {
        let Some(pr) = loop_pr(node, agent)? else {
            continue;
        };
        let Some((_, labels, reopened)) = open.iter().find(|(n, _, _)| *n == pr.issue) else {
            continue;
        };
        if pr.after(reopened.as_deref()) && found.iter().all(|m| m.issue != pr.issue) {
            found.push(Merged {
                issue: pr.issue,
                pr: pr.number,
                url: pr.url,
                labels: labels.clone(),
            });
        }
    }
    Ok(found)
}

/// The merged loop pull requests by `agent` in the issue query's `merged`
/// answer that merged after the owner last reopened the issue, as `#N`.
///
/// # Errors
///
/// Text saying what GitHub's answer lacks.
pub fn merged_for(json: &str, agent: &str, owner: &str, issue: u64) -> Result<Vec<String>, String> {
    let all: Value = serde_json::from_str(json).map_err(|err| err.to_string())?;
    let issue_node = all
        .pointer("/data/repository/issue")
        .ok_or("GitHub's answer has no issue")?;
    let reopened = reopened(issue_node, owner)?;
    let mut prs = Vec::new();
    for node in nodes(&all, "/data/repository/merged/nodes")? {
        if let Some(pr) = loop_pr(node, agent)?
            && pr.issue == issue
            && pr.after(reopened.as_deref())
        {
            prs.push(format!("#{}", pr.number));
        }
    }
    Ok(prs)
}

/// A merged loop pull request: its issue, number, link and when it merged.
struct LoopPr {
    issue: u64,
    number: u64,
    url: String,
    merged_at: String,
}

impl LoopPr {
    /// Whether it merged after `reopened`, the issue's last reopen.
    fn after(&self, reopened: Option<&str>) -> bool {
        reopened.is_none_or(|at| self.merged_at.as_str() > at)
    }
}

/// The merged pull request as a loop pull request by `agent`, or none.
fn loop_pr(node: &Value, agent: &str) -> Result<Option<LoopPr>, String> {
    let head = text(node, "/headRefName")?;
    let by = node.pointer("/author/login").and_then(Value::as_str);
    let user = node.pointer("/author/__typename").and_then(Value::as_str) == Some("User");
    let crossed = node.pointer("/isCrossRepository").and_then(Value::as_bool) != Some(false);
    let issue = head
        .strip_prefix("loop/")
        .filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) && !n.starts_with('0'))
        .and_then(|n| n.parse().ok());
    match issue {
        Some(issue) if user && !crossed && by.is_some_and(|by| by.eq_ignore_ascii_case(agent)) => {
            Ok(Some(LoopPr {
                issue,
                number: number(node)?,
                url: text(node, "/url")?,
                merged_at: stamp(node, "/mergedAt")?,
            }))
        }
        _ => Ok(None),
    }
}

/// When `owner` last reopened the issue `node`, if ever. A reopen by
/// anyone else leaves a merged loop pull request counting.
fn reopened(node: &Value, owner: &str) -> Result<Option<String>, String> {
    nodes(node, "/reopened/nodes")?
        .iter()
        .rev()
        .find(|event| {
            event
                .pointer("/actor/login")
                .and_then(Value::as_str)
                .is_some_and(|by| by.eq_ignore_ascii_case(owner))
        })
        .map(|event| stamp(event, "/createdAt"))
        .transpose()
}

/// A GitHub time at `path`, checked to be `YYYY-MM-DDTHH:MM:SSZ` so that
/// two compare as text.
fn stamp(node: &Value, path: &str) -> Result<String, String> {
    let at = text(node, path)?;
    let shape = b"dddd-dd-ddTdd:dd:ddZ";
    let fits = at.len() == shape.len()
        && at.bytes().zip(shape).all(|(b, &s)| match s {
            b'd' => b.is_ascii_digit(),
            _ => b == s,
        });
    if fits {
        Ok(at)
    } else {
        Err(format!("GitHub's answer has {at:?} at {path}, not a time"))
    }
}

fn nodes<'a>(all: &'a Value, path: &str) -> Result<&'a Vec<Value>, String> {
    all.pointer(path)
        .and_then(Value::as_array)
        .ok_or_else(|| format!("GitHub's answer has no {path}"))
}

fn number(node: &Value) -> Result<u64, String> {
    node.pointer("/number")
        .and_then(Value::as_u64)
        .ok_or_else(|| "GitHub's answer has a node with no number".to_owned())
}

fn text(node: &Value, path: &str) -> Result<String, String> {
    node.pointer(path)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| format!("GitHub's answer has no {path}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pr(number: u64, head: &str, by: &str, crossed: bool) -> String {
        merged_pr(number, head, by, "User", "2026-11-28T10:00:00Z", crossed)
    }

    fn merged_pr(number: u64, head: &str, by: &str, kind: &str, at: &str, crossed: bool) -> String {
        format!(
            r#"{{"number":{number},"url":"https://github.com/o/r/pull/{number}","headRefName":"{head}","isCrossRepository":{crossed},"mergedAt":"{at}","author":{{"__typename":"{kind}","login":"{by}"}}}}"#
        )
    }

    fn reopens(at: &[&str]) -> String {
        let nodes: Vec<String> = at
            .iter()
            .map(|at| {
                let (by, at) = at.split_once('@').unwrap_or(("Owner", at));
                format!(r#"{{"createdAt":"{at}","actor":{{"login":"{by}"}}}}"#)
            })
            .collect();
        format!(r#"{{"nodes":[{}]}}"#, nodes.join(","))
    }

    fn open(number: u64, labels: &str, reopened: &[&str]) -> String {
        format!(
            r#"{{"number":{number},"labels":{{"nodes":[{labels}]}},"reopened":{}}}"#,
            reopens(reopened)
        )
    }

    #[test]
    fn only_the_agents_same_repo_loop_branches_count_once_per_open_issue() {
        let prs = [
            pr(20, "loop/18", "Agent", false),
            pr(19, "loop/18", "agent", false),
            pr(21, "loop/19", "someone", false),
            pr(22, "loop/03", "agent", false),
            pr(23, "loop/5x", "agent", false),
            pr(24, "loop/6", "agent", true),
            pr(25, "loop/30", "agent", false),
            merged_pr(26, "loop/19", "agent", "Bot", "2026-11-28T10:00:00Z", false),
        ]
        .join(",");
        let issues = [
            open(18, r#"{"name":"Ready"},{"name":"bug"}"#, &[]),
            open(19, "", &[]),
            open(3, "", &[]),
            open(6, "", &[]),
        ]
        .join(",");
        let json = format!(
            r#"{{"data":{{"repository":{{"mergedLoop":{{"nodes":[{prs}]}},"openIssues":{{"nodes":[{issues}]}}}}}}}}"#
        );
        let found = merged(&json, "agent", "owner").unwrap();
        assert_eq!(
            found,
            [Merged {
                issue: 18,
                pr: 20,
                url: "https://github.com/o/r/pull/20".into(),
                labels: vec!["Ready".into(), "bug".into()],
            }]
        );
        assert_eq!(found[0].carried(&["ready", "in-flight"]), ["Ready"]);
        assert!(merged(r#"{"data":{"repository":{}}}"#, "agent", "owner").is_err());
    }

    #[test]
    fn a_reopen_after_the_merge_leaves_the_issue_open_and_one_before_does_not() {
        let prs = [
            pr(20, "loop/18", "agent", false),
            pr(21, "loop/19", "agent", false),
        ]
        .join(",");
        let issues = [
            open(18, "", &["2026-11-20T10:00:00Z", "2026-11-29T10:00:00Z"]),
            open(19, "", &["2026-11-27T10:00:00Z"]),
        ]
        .join(",");
        let json = format!(
            r#"{{"data":{{"repository":{{"mergedLoop":{{"nodes":[{prs}]}},"openIssues":{{"nodes":[{issues}]}}}}}}}}"#
        );
        let found: Vec<u64> = merged(&json, "agent", "owner")
            .unwrap()
            .iter()
            .map(|m| m.issue)
            .collect();
        assert_eq!(found, [19]);
        let bad = json.replace("2026-11-27T10:00:00Z", "yesterday");
        assert!(merged(&bad, "agent", "owner").is_err());
    }

    #[test]
    fn the_issue_query_names_only_this_issues_merged_loop_pull_requests() {
        let answer = |reopened: &[&str]| {
            format!(
                r#"{{"data":{{"repository":{{"merged":{{"nodes":[{},{},{}]}},"issue":{{"reopened":{}}}}}}}}}"#,
                pr(12, "loop/7", "agent", false),
                pr(13, "loop/7", "owner", false),
                merged_pr(14, "loop/7", "agent", "Bot", "2026-11-28T10:00:00Z", false),
                reopens(reopened)
            )
        };
        assert_eq!(
            merged_for(&answer(&[]), "agent", "owner", 7).unwrap(),
            ["#12"]
        );
        assert_eq!(
            merged_for(&answer(&[]), "agent", "owner", 8).unwrap(),
            Vec::<String>::new()
        );
        assert_eq!(
            merged_for(&answer(&["2026-11-27T10:00:00Z"]), "agent", "owner", 7).unwrap(),
            ["#12"]
        );
        assert_eq!(
            merged_for(&answer(&["2026-11-29T10:00:00Z"]), "agent", "owner", 7).unwrap(),
            Vec::<String>::new()
        );
    }

    #[test]
    fn only_the_owner_reopening_lifts_the_merged_rule() {
        let answer = |reopened: &[&str]| {
            format!(
                r#"{{"data":{{"repository":{{"merged":{{"nodes":[{}]}},"issue":{{"reopened":{}}}}}}}}}"#,
                pr(12, "loop/7", "agent", false),
                reopens(reopened)
            )
        };
        let late = ["agent@2026-11-29T10:00:00Z", "someone@2026-11-30T10:00:00Z"];
        assert_eq!(
            merged_for(&answer(&late), "agent", "owner", 7).unwrap(),
            ["#12"]
        );
        let owner_then_other = ["2026-11-29T10:00:00Z", "someone@2026-11-30T10:00:00Z"];
        assert_eq!(
            merged_for(&answer(&owner_then_other), "agent", "owner", 7).unwrap(),
            Vec::<String>::new()
        );
    }
}
