//! The issues whose loop pull request merged: docs/loop.md, "Ready". A
//! loop pull request is one from `loop/N` in the same repository into
//! main, opened by the agent.

use serde_json::Value;

/// One read for the merged loop pull requests and the open issues.
pub const REAP_QUERY: &str = "query($owner: String!, $name: String!) { repository(owner: $owner, name: $name) { mergedLoop: pullRequests(states: MERGED, baseRefName: \"main\", first: 100, orderBy: {field: UPDATED_AT, direction: DESC}) { nodes { number url headRefName isCrossRepository author { login } } } openIssues: issues(states: OPEN, first: 100, orderBy: {field: UPDATED_AT, direction: DESC}) { nodes { number labels(first: 100) { nodes { name } } } } } }";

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
pub fn merged(json: &str, agent: &str) -> Result<Vec<Merged>, String> {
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
        open.push((issue, labels));
    }
    let mut found: Vec<Merged> = Vec::new();
    for node in nodes(&all, "/data/repository/mergedLoop/nodes")? {
        let Some((issue, pr, url)) = loop_pr(node, agent)? else {
            continue;
        };
        let Some((_, labels)) = open.iter().find(|(n, _)| *n == issue) else {
            continue;
        };
        if found.iter().all(|m| m.issue != issue) {
            found.push(Merged {
                issue,
                pr,
                url,
                labels: labels.clone(),
            });
        }
    }
    Ok(found)
}

/// The merged loop pull requests by `agent` in the issue query's `merged`
/// answer, as `#N`.
///
/// # Errors
///
/// Text saying what GitHub's answer lacks.
pub fn merged_for(json: &str, agent: &str, issue: u64) -> Result<Vec<String>, String> {
    let all: Value = serde_json::from_str(json).map_err(|err| err.to_string())?;
    let mut prs = Vec::new();
    for node in nodes(&all, "/data/repository/merged/nodes")? {
        if let Some((from, pr, _)) = loop_pr(node, agent)?
            && from == issue
        {
            prs.push(format!("#{pr}"));
        }
    }
    Ok(prs)
}

/// The issue, number and link of a merged pull request that is a loop
/// pull request by `agent`, or none.
fn loop_pr(node: &Value, agent: &str) -> Result<Option<(u64, u64, String)>, String> {
    let head = text(node, "/headRefName")?;
    let by = node.pointer("/author/login").and_then(Value::as_str);
    let crossed = node.pointer("/isCrossRepository").and_then(Value::as_bool) != Some(false);
    let issue = head
        .strip_prefix("loop/")
        .filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) && !n.starts_with('0'))
        .and_then(|n| n.parse().ok());
    match issue {
        Some(issue) if !crossed && by.is_some_and(|by| by.eq_ignore_ascii_case(agent)) => {
            Ok(Some((issue, number(node)?, text(node, "/url")?)))
        }
        _ => Ok(None),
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
        format!(
            r#"{{"number":{number},"url":"https://github.com/o/r/pull/{number}","headRefName":"{head}","isCrossRepository":{crossed},"author":{{"login":"{by}"}}}}"#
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
        ]
        .join(",");
        let json = format!(
            r#"{{"data":{{"repository":{{"mergedLoop":{{"nodes":[{prs}]}},"openIssues":{{"nodes":[
            {{"number":18,"labels":{{"nodes":[{{"name":"Ready"}},{{"name":"bug"}}]}}}},
            {{"number":19,"labels":{{"nodes":[]}}}},{{"number":3,"labels":{{"nodes":[]}}}},
            {{"number":6,"labels":{{"nodes":[]}}}}]}}}}}}}}"#
        );
        let found = merged(&json, "agent").unwrap();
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
        assert!(merged(r#"{"data":{"repository":{}}}"#, "agent").is_err());
    }

    #[test]
    fn the_issue_query_names_only_this_issues_merged_loop_pull_requests() {
        let json = format!(
            r#"{{"data":{{"repository":{{"merged":{{"nodes":[{},{}]}}}}}}}}"#,
            pr(12, "loop/7", "agent", false),
            pr(13, "loop/7", "owner", false)
        );
        assert_eq!(merged_for(&json, "agent", 7).unwrap(), ["#12"]);
        assert_eq!(merged_for(&json, "agent", 8).unwrap(), Vec::<String>::new());
    }
}
