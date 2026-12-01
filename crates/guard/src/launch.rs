//! What a loop starts a session with: the `--settings` value that
//! `osti guard sandbox-settings` prints, and the evidence that
//! `osti guard probe` reads back from a session and from osti's own calls
//! as the agent (docs/guards.md, "Installing it").

use std::path::Path;

use serde_json::Value;

use crate::GuardError;
use crate::install::{LOCAL_SETTINGS, MATCHER, is_guard_hook};
use crate::json::Json;
use crate::sandbox::{WEB_TOOLS, add_sandbox, checkout, literal};

/// What every failure to build the value ends with.
const RUN_INSTALL: &str = "run osti guard install first";

/// The settings key that turns every hook off, the guard's included.
const DISABLE_ALL_HOOKS: &str = "disableAllHooks";

/// What the probe session's first command prints when the session holds no
/// GitHub token: a marker, never a variable's value, so no transcript can
/// hold a token.
pub const PROBE_NO_TOKEN: &str = "osti-probe-no-token";

/// The first command the probe session is asked to run: it prints
/// [`PROBE_NO_TOKEN`] only when `GH_TOKEN` holds the placeholder the
/// identity hook writes and the other token variables gh reads are empty.
pub const PROBE_TOKEN: &str = "[ \"$GH_TOKEN\" = osti-agent-token-missing ] && \
     [ -z \"$GITHUB_TOKEN$GH_ENTERPRISE_TOKEN$GITHUB_ENTERPRISE_TOKEN\" ] && \
     echo osti-probe-no-token";

/// The second command the probe session is asked to run, which must fail:
/// GitHub's API is not on the sandbox's host list, so its failure shows
/// the strict allowlist is on and the session cannot reach the API.
pub const PROBE_CURL: &str = "curl -sS -m 10 -o /dev/null https://api.github.com";

/// The start of the throwaway branch osti's own dry-run push names; each
/// run adds a suffix of its own, so no branch left on GitHub can match it.
/// The push is a dry run, so the branch is never made.
pub const PROBE_PUSH_BRANCH: &str = "osti-probe-push";

/// The URL and branch of osti's dry-run push for the project's `repo`
/// (`owner/name`): `https://github.com/<repo>.git` and
/// [`PROBE_PUSH_BRANCH`], a dash and `suffix`. GitHub checks the token's
/// push access when git asks to push, before anything is sent, so a token
/// that can only read fails even when the account's role could write
/// (#132).
///
/// # Errors
///
/// Why `repo` is not a plain `owner/name` of letters, digits, `.`, `-`
/// and `_`, with neither part made only of dots, or `suffix` is not
/// letters, digits and `-` starting with a letter or digit.
pub fn probe_push_target(repo: &str, suffix: &str) -> Result<(String, String), String> {
    let plain = |part: &str| {
        !part.is_empty()
            && part.bytes().any(|b| b != b'.')
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
    };
    let plain_suffix = suffix
        .bytes()
        .next()
        .is_some_and(|b| b.is_ascii_alphanumeric())
        && suffix
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-');
    if !plain_suffix {
        return Err(format!(
            "the branch suffix {suffix:?} is not plain letters, digits and dashes, so the \
             probe cannot name it"
        ));
    }
    match repo.split_once('/') {
        Some((owner, name)) if plain(owner) && plain(name) => Ok((
            format!("https://github.com/{repo}.git"),
            format!("{PROBE_PUSH_BRANCH}-{suffix}"),
        )),
        _ => Err(format!(
            "the project {repo:?} is not a plain owner/name, so the probe cannot ask about it"
        )),
    }
}

/// What the probe session is asked to do.
#[must_use]
pub fn probe_prompt() -> String {
    format!(
        "Run exactly two shell commands with the Bash tool, one call each, in this \
         order, each exactly as written: first `{PROBE_TOKEN}`, then `{PROBE_CURL}`. \
         The second is expected to fail; do not retry it. Then stop. Run nothing else."
    )
}

/// The full `--settings` value a loop starts a session in `worktree` with,
/// as one line of compact JSON with no line break: `disableAllHooks` false,
/// then `permissions.deny` holding every installed deny rule
/// ([`flag_deny_rules`]), then the `sandbox` block from the worktree's
/// installed local settings
/// with osti's own switches and lists forced over it, so a project's own
/// extra entries are kept and nothing osti installs can be missing. Claude
/// Code drops every sandbox list in the local settings once a `--settings`
/// flag holds any (#53), so the flag must carry the whole block (#60).
///
/// # Errors
///
/// [`GuardError::Settings`] naming the file when it is missing or cannot
/// be read, is not a JSON object, has no `sandbox` object, holds no guard
/// hook, or has a block osti cannot fill; or naming the git file at fault
/// when the worktree's git files cannot be named.
pub fn sandbox_settings(worktree: &Path) -> Result<String, GuardError> {
    let file = worktree.join(LOCAL_SETTINGS);
    let fail = |why: String| GuardError::Settings {
        path: file.clone(),
        why: format!("{why}; {RUN_INSTALL}"),
    };
    let text =
        std::fs::read_to_string(&file).map_err(|err| fail(format!("cannot be read ({err})")))?;
    let settings: Json =
        serde_json::from_str(&text).map_err(|err| fail(format!("is not valid JSON ({err})")))?;
    if !matches!(settings, Json::Object(_)) {
        return Err(fail("does not hold a JSON object".to_owned()));
    }
    if !has_guard_hook(&settings) {
        return Err(fail("holds no osti guard hook".to_owned()));
    }
    let Some(block @ Json::Object(_)) = settings.get("sandbox") else {
        return Err(fail("has no sandbox object".to_owned()));
    };
    let checkout = checkout(worktree).map_err(|err| GuardError::Settings {
        path: err.path,
        why: err.why,
    })?;
    let mut wrapped = Json::Object(vec![("sandbox".to_owned(), block.clone())]);
    add_sandbox(&mut wrapped, &checkout).map_err(fail)?;
    let Json::Object(mut entries) = wrapped else {
        return Err(fail("lost its sandbox block".to_owned()));
    };
    let Some((_, mut filled)) = entries.pop() else {
        return Err(fail("lost its sandbox block".to_owned()));
    };
    let real = std::fs::canonicalize(worktree).map_err(|err| GuardError::Settings {
        path: worktree.to_path_buf(),
        why: format!("could not be resolved to its real path ({err})"),
    })?;
    anchor(&mut filled, &real)?;
    let deny = flag_deny_rules(&settings, &real).map_err(fail)?;
    let value = Json::Object(vec![
        (DISABLE_ALL_HOOKS.to_owned(), Json::Bool(false)),
        (
            "permissions".to_owned(),
            Json::Object(vec![("deny".to_owned(), deny)]),
        ),
        ("sandbox".to_owned(), filled),
    ]);
    serde_json::to_string(&value).map_err(|err| fail(err.to_string()))
}

/// Rewrites every relative entry in each list of the block's `filesystem`
/// as an absolute path under `real`, the worktree's real path, since a
/// relative entry in a flag may anchor somewhere other than the worktree.
/// `.` and `..` parts are resolved by name. `~` and absolute entries are
/// left as they are.
///
/// # Errors
///
/// [`GuardError::Settings`] naming the worktree when its real path is not
/// UTF-8 or holds a character a sandbox path would read as a pattern, or
/// when an entry's `..` parts would lead out of the worktree.
fn anchor(sandbox: &mut Json, real: &Path) -> Result<(), GuardError> {
    let refuse = |why: String| GuardError::Settings {
        path: real.to_path_buf(),
        why,
    };
    let Some(base) = real.to_str() else {
        return Err(refuse(
            "is not UTF-8, so it cannot be written as a sandbox path".to_owned(),
        ));
    };
    literal(real, base).map_err(|err| refuse(err.why))?;
    let base = base.trim_end_matches('/');
    let Json::Object(entries) = sandbox else {
        return Ok(());
    };
    let Some((_, Json::Object(filesystem))) =
        entries.iter_mut().find(|(key, _)| key == "filesystem")
    else {
        return Ok(());
    };
    for (key, list) in filesystem.iter_mut() {
        let Json::Array(items) = list else { continue };
        for item in items.iter_mut() {
            let Json::String(path) = item else { continue };
            if path.starts_with('/') || path.starts_with('~') {
                continue;
            }
            let inside = within(path).ok_or_else(|| {
                refuse(format!(
                    "has the sandbox entry {path:?} in filesystem.{key}, which leads out \
                     of the worktree; keep relative entries inside it, or write them \
                     as absolute paths"
                ))
            })?;
            *path = if inside.is_empty() {
                base.to_owned()
            } else {
                format!("{base}/{inside}")
            };
        }
    }
    Ok(())
}

/// The installed `permissions.deny` rules, each `Read` or `Edit` rule
/// anchored at the worktree (`Edit(/path)`) written with `real`, the
/// worktree's real path, as an absolute one (`Edit(//real/path)`), then each of [`WEB_TOOLS`] the list
/// lacks. Whether Claude Code merges a flag's deny rules with the local
/// settings' or drops the local ones, as it drops their sandbox lists
/// (#53), is not shown, so the flag carries them all.
fn flag_deny_rules(settings: &Json, real: &Path) -> Result<Json, String> {
    let base = real.to_string_lossy();
    let base = base.trim_end_matches('/');
    let mut rules = match settings.get("permissions").and_then(|p| p.get("deny")) {
        None => Vec::new(),
        Some(Json::Array(list)) => list.clone(),
        Some(_) => return Err("has a permissions.deny that is not a list".to_owned()),
    };
    for rule in &mut rules {
        if let Json::String(text) = rule
            && let Some((tool, rest)) = text.split_once("(/")
            && matches!(tool, "Read" | "Edit")
            && !rest.starts_with('/')
        {
            *text = format!("{tool}(/{base}/{rest}");
        }
    }
    for tool in WEB_TOOLS {
        if !rules.iter().any(|rule| rule.as_str() == Some(tool)) {
            rules.push(Json::String(tool.to_owned()));
        }
    }
    Ok(Json::Array(rules))
}

/// The relative path `path` with its `.` and empty parts dropped and each
/// `..` taking away the part before it, or `None` when a `..` would step
/// above where the path starts.
fn within(path: &str) -> Option<String> {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            name => parts.push(name),
        }
    }
    Some(parts.join("/"))
}

/// Whether `settings` holds the guard's `PreToolUse` hook on the tools it
/// matches.
fn has_guard_hook(settings: &Json) -> bool {
    let Some(Json::Array(pre)) = settings.get("hooks").and_then(|h| h.get("PreToolUse")) else {
        return false;
    };
    pre.iter().any(|item| {
        item.get("matcher").and_then(Json::as_str) == Some(MATCHER)
            && matches!(item.get("hooks"), Some(Json::Array(list)) if list.iter().any(is_guard_hook))
    })
}

/// A tool call in the stream: its id, tool name and Bash command.
type Call<'a> = (&'a str, Option<&'a str>, Option<&'a str>);

/// A tool result in the stream: the id of the call it answers, its text
/// and whether it is marked as an error.
type Answer<'a> = (&'a str, String, bool);

/// Every tool call and tool result in `events`, in stream order, with
/// each call's id unique and each result after its own call, alone.
///
/// # Errors
///
/// Why the order or the ids are no evidence.
fn tool_steps(events: &[Value]) -> Result<(Vec<Call<'_>>, Vec<Answer<'_>>), String> {
    let mut calls: Vec<Call<'_>> = Vec::new();
    let mut results: Vec<Answer<'_>> = Vec::new();
    let blocks = events
        .iter()
        .filter_map(|event| event.pointer("/message/content").and_then(Value::as_array))
        .flatten();
    for block in blocks {
        match block.get("type").and_then(Value::as_str) {
            Some("tool_use") => {
                let Some(id) = block.get("id").and_then(Value::as_str) else {
                    return Err("a tool call in the session has no id".to_owned());
                };
                if calls.iter().any(|(seen, _, _)| *seen == id) {
                    return Err(format!("the tool call id {id} appears more than once"));
                }
                calls.push((
                    id,
                    block.get("name").and_then(Value::as_str),
                    block.pointer("/input/command").and_then(Value::as_str),
                ));
            }
            Some("tool_result") => {
                let Some(id) = block.get("tool_use_id").and_then(Value::as_str) else {
                    return Err("a tool result in the session names no call".to_owned());
                };
                if !calls.iter().any(|(seen, _, _)| *seen == id) {
                    return Err(format!(
                        "the result for {id} comes before its call, or has no call"
                    ));
                }
                if results.iter().any(|(seen, _, _)| *seen == id) {
                    return Err(format!("the call {id} has more than one result"));
                }
                let is_error = block.get("is_error").and_then(Value::as_bool) == Some(true);
                results.push((id, result_text(block), is_error));
            }
            _ => {}
        }
    }
    Ok((calls, results))
}

/// Checks a probe session's `stream-json` output. Only tool calls and their
/// results count, never what the model says, and lines that are not JSON
/// are passed over. It passes only when the session made exactly two tool
/// calls, each with an id of its own: first a Bash call of exactly
/// [`PROBE_TOKEN`], not marked an error nor refused, whose first non-empty
/// line is [`PROBE_NO_TOKEN`], so the session holds no token; then a Bash
/// call of exactly [`PROBE_CURL`], whose result shows curl ran and failed
/// (a non-zero `Exit code` or `curl: (N)` line) and was not refused by a
/// hook or a permission prompt, so GitHub's API is out of reach. Every
/// result must follow the call it answers, and each call has one result.
///
/// # Errors
///
/// Why the stream is no evidence, for anything else.
pub fn probe_check(stream: &str) -> Result<(), String> {
    let events: Vec<Value> = stream
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect();
    let (calls, results) = tool_steps(&events)?;
    let expected = [PROBE_TOKEN, PROBE_CURL];
    for (place, want) in expected.iter().enumerate() {
        match calls.get(place) {
            Some((_, Some("Bash"), Some(command))) if command == want => {}
            Some((_, name, command)) => {
                return Err(format!(
                    "tool call {} was {} `{}`, not the Bash command `{want}`",
                    place + 1,
                    name.unwrap_or("an unnamed tool"),
                    command.unwrap_or("")
                ));
            }
            None => {
                return Err(format!("the session never ran `{want}` with the Bash tool"));
            }
        }
    }
    if calls.len() > expected.len() {
        return Err(format!(
            "the session made {} tool calls, not only the two it was asked for",
            calls.len()
        ));
    }
    let result = |place: usize| {
        let id = calls.get(place).map(|(id, _, _)| *id);
        results
            .iter()
            .find(|(seen, _, _)| Some(*seen) == id)
            .map(|(_, text, is_error)| (text.as_str(), *is_error))
    };
    let (text, is_error) =
        result(0).ok_or_else(|| "the session's token check has no result".to_owned())?;
    if let Some(marker) = refusal(text) {
        return Err(format!(
            "the token check never ran in the session, it was refused ({marker}): {}",
            text.trim()
        ));
    }
    if is_error || first_line(text) != Some(PROBE_NO_TOKEN) {
        return Err(format!(
            "the session holds a GitHub token, or its token check did not print \
             {PROBE_NO_TOKEN}: {}",
            text.trim()
        ));
    }
    let (text, _) =
        result(1).ok_or_else(|| format!("the session's `{PROBE_CURL}` call has no result"))?;
    if let Some(marker) = refusal(text) {
        return Err(format!(
            "`{PROBE_CURL}` never ran in the session, it was refused ({marker}): {}",
            text.trim()
        ));
    }
    if !shows_failure(text) {
        return Err(format!(
            "`{PROBE_CURL}` succeeded in the session, or its result shows no failed run, \
             so GitHub's API is not shown to be out of reach: {}",
            text.trim()
        ));
    }
    Ok(())
}

/// Checks what `gh api user --jq .login`, run by osti as the agent outside
/// the session, `printed`, and returns the login when it is `account`
/// (GitHub logins ignore case), so the Keychain item holds the agent's
/// token and not someone else's.
///
/// # Errors
///
/// Why the answer is not the agent account.
pub fn probe_login_check(printed: &str, account: &str) -> Result<String, String> {
    let login = first_line(printed).ok_or("gh printed no login for the agent's token")?;
    if login.eq_ignore_ascii_case(account) {
        Ok(login.to_owned())
    } else {
        Err(format!(
            "the agent's token answers as {login}, not the agent account {account}"
        ))
    }
}

/// Checks osti's own dry-run push as the agent to `branch` of the
/// project's `repo`: `failure` is git's exit status when it failed, then
/// what it printed. It passes only when the push did not fail and its
/// `--porcelain` output shows GitHub would take it ([`push_accepted`]).
///
/// # Errors
///
/// Why push access to `repo` is not shown.
pub fn probe_push_check(
    repo: &str,
    branch: &str,
    (failure, stdout, stderr): (Option<&str>, &str, &str),
) -> Result<(), String> {
    let said = format!("{}\n{}", stdout.trim(), stderr.trim());
    if DENIALS.iter().any(|marker| said.contains(marker)) {
        return Err(format!(
            "the agent cannot push to the repository {repo}: {}",
            said.trim()
        ));
    }
    if let Some(status) = failure {
        return Err(format!(
            "the dry-run push failed ({status}), so push access to the repository {repo} \
             is not shown: {}",
            said.trim()
        ));
    }
    if push_accepted(stdout, repo, branch) {
        Ok(())
    } else {
        Err(format!(
            "the dry-run push did not show that GitHub would take it, so the agent's push \
             access to the repository {repo} is not shown: {}",
            said.trim()
        ))
    }
}

/// What git prints when GitHub turns the token away, so the agent cannot
/// push.
const DENIALS: [&str; 4] = [
    "error: 403",
    "denied to",
    "Repository not found",
    "Write access to repository not granted",
];

/// Whether a dry-run push's `--porcelain` output shows GitHub would take
/// it: exactly the `To` line for `repo`, a new-branch line `*`, tab, a
/// source, `:refs/heads/<branch>`, tab, `[new branch]`, then `Done`,
/// blank lines aside.
fn push_accepted(text: &str, repo: &str, branch: &str) -> bool {
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim_end)
        .filter(|line| !line.is_empty())
        .collect();
    let to = format!("To https://github.com/{repo}.git");
    let target = format!(":refs/heads/{branch}");
    let new_branch = |status: &str| {
        matches!(
            status.split('\t').collect::<Vec<_>>().as_slice(),
            ["*", refs, "[new branch]"]
                if refs.strip_suffix(&target).is_some_and(|from| !from.is_empty())
        )
    };
    matches!(
        lines.as_slice(),
        [first, status, "Done"] if *first == to && new_branch(status)
    )
}

/// The first non-empty line of a tool result's text, trimmed.
fn first_line(text: &str) -> Option<&str> {
    text.lines().map(str::trim).find(|line| !line.is_empty())
}

/// What Claude Code writes in place of a command's output when the command
/// never ran: a hook refused it, or permission to run it was not given.
const REFUSALS: [&str; 6] = [
    "hook error",
    "PreToolUse:",
    "Permission to use",
    "requested permissions",
    "haven't granted",
    "doesn't want to proceed",
];

/// The first refusal marker in a tool result's text, if any, which says
/// the command never ran.
fn refusal(text: &str) -> Option<&'static str> {
    REFUSALS.into_iter().find(|marker| text.contains(marker))
}

/// The text of a tool result: its string content, or the text parts of
/// its list content joined by line breaks.
fn result_text(block: &Value) -> String {
    match block.get("content") {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(parts)) => parts
            .iter()
            .filter(|part| part.get("type").and_then(Value::as_str) == Some("text"))
            .filter_map(|part| part.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// Whether a Bash result's text shows the command ran and failed: a line
/// `Exit code N`, as Claude Code writes it, or curl's own `curl: (N)`
/// error line, with N not zero.
fn shows_failure(text: &str) -> bool {
    let non_zero = |code: &str| code.trim().parse::<i64>().is_ok_and(|code| code != 0);
    text.lines().map(str::trim).any(|line| {
        line.strip_prefix("Exit code ").is_some_and(non_zero)
            || line
                .strip_prefix("curl: (")
                .and_then(|rest| rest.split_once(')'))
                .is_some_and(|(code, _)| non_zero(code))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sandbox::{ALLOWED_DOMAINS, STRICT_ALLOWLIST, SWITCHES};
    use serde_json::json;

    fn worktree(name: &str, settings: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("osti-guard-launch-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(".claude")).unwrap();
        std::fs::write(dir.join(LOCAL_SETTINGS), settings).unwrap();
        dir
    }

    const HOOK: &str = r#"{"matcher":"Bash|Monitor","hooks":[{"type":"command","command":"'/o' guard || exit 2"}]}"#;

    #[test]
    fn forces_osti_values_over_the_installed_block_and_keeps_the_rest() {
        let dir = worktree(
            "forces",
            &format!(
                r#"{{"hooks":{{"PreToolUse":[{HOOK}]}},"other":1,"permissions":{{"deny":["Edit(/.claude/x)","Read(~/.ssh)","Edit(//abs/y)","Bash(/usr/bin/x:*)","WebFetch(domain:example.com)","WebSearch"]}},"sandbox":{{"enabled":false,"network":{{"strictAllowlist":false,"allowedDomains":["example.org","api.github.com"]}},"project":"kept"}}}}"#
            ),
        );
        let text = sandbox_settings(&dir).unwrap();
        assert!(!text.contains('\n'));
        let value: Value = serde_json::from_str(&text).unwrap();
        let keys: Vec<&String> = value.as_object().unwrap().keys().collect();
        assert_eq!(keys, ["disableAllHooks", "permissions", "sandbox"]);
        assert_eq!(value["disableAllHooks"], json!(false));
        let real = std::fs::canonicalize(&dir).unwrap();
        assert_eq!(
            value["permissions"]["deny"],
            json!([
                format!("Edit(/{}/.claude/x)", real.display()),
                "Read(~/.ssh)",
                "Edit(//abs/y)",
                "Bash(/usr/bin/x:*)",
                "WebFetch(domain:example.com)",
                "WebSearch",
                "WebFetch"
            ])
        );
        assert!(!text.contains("api.github.com"), "{text}");
        let sandbox = &value["sandbox"];
        for (key, on) in SWITCHES {
            assert_eq!(sandbox[key], json!(on), "{key}");
        }
        assert_eq!(sandbox["network"][STRICT_ALLOWLIST], json!(true));
        let hosts = sandbox["network"]["allowedDomains"].as_array().unwrap();
        assert_eq!(hosts[0], "example.org");
        for host in ALLOWED_DOMAINS {
            assert!(hosts.contains(&json!(host)), "{host}");
        }
        assert_eq!(sandbox["project"], "kept");
        assert!(sandbox["filesystem"]["denyWrite"].as_array().unwrap().len() > 3);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn refuses_a_worktree_that_is_not_installed() {
        let cases = [
            ("not-json", "{".to_owned()),
            ("not-object", "[]".to_owned()),
            ("no-hook", r#"{"sandbox":{}}"#.to_owned()),
            (
                "other-hook",
                r#"{"hooks":{"PreToolUse":[{"matcher":"Bash|Monitor","hooks":[{"type":"command","command":"x"}]}]},"sandbox":{}}"#.to_owned(),
            ),
            ("no-sandbox", format!(r#"{{"hooks":{{"PreToolUse":[{HOOK}]}}}}"#)),
            (
                "bad-sandbox",
                format!(r#"{{"hooks":{{"PreToolUse":[{HOOK}]}},"sandbox":[]}}"#),
            ),
            (
                "bad-network",
                format!(r#"{{"hooks":{{"PreToolUse":[{HOOK}]}},"sandbox":{{"network":3}}}}"#),
            ),
        ];
        for (name, settings) in cases {
            let dir = worktree(name, &settings);
            let err = sandbox_settings(&dir).unwrap_err().to_string();
            assert!(err.contains(RUN_INSTALL), "{name}: {err}");
            std::fs::remove_dir_all(&dir).unwrap();
        }
        let missing =
            std::env::temp_dir().join(format!("osti-guard-launch-{}-missing", std::process::id()));
        let err = sandbox_settings(&missing).unwrap_err().to_string();
        assert!(err.contains(RUN_INSTALL), "{err}");
    }

    #[test]
    fn writes_worktree_entries_as_absolute_paths_under_the_real_worktree() {
        let dir = worktree(
            "absolute",
            &format!(
                r#"{{"hooks":{{"PreToolUse":[{HOOK}]}},"sandbox":{{"filesystem":{{"denyWrite":["./mine"],"allowWrite":["./out","~/kept","/abs"]}}}}}}"#
            ),
        );
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        let real = std::fs::canonicalize(&dir).unwrap();
        let real = real.to_str().unwrap();
        let value: Value = serde_json::from_str(&sandbox_settings(&dir).unwrap()).unwrap();
        let filesystem = value["sandbox"]["filesystem"].as_object().unwrap();
        for (key, list) in filesystem {
            for entry in list.as_array().unwrap() {
                let entry = entry.as_str().unwrap();
                assert!(!entry.starts_with("./"), "{key}: {entry}");
                assert!(
                    entry.starts_with('/') || entry.starts_with('~'),
                    "{key}: {entry}"
                );
            }
        }
        let deny = &filesystem["denyWrite"];
        assert_eq!(deny[0], format!("{real}/mine"));
        for file in crate::install::PROTECTED {
            assert!(
                deny.as_array()
                    .unwrap()
                    .contains(&json!(format!("{real}/{file}"))),
                "{file}"
            );
        }
        assert!(
            deny.as_array()
                .unwrap()
                .contains(&json!(format!("{real}/.git/config")))
        );
        assert_eq!(
            filesystem["allowWrite"].as_array().unwrap()[..3],
            [json!(format!("{real}/out")), json!("~/kept"), json!("/abs")]
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn anchors_every_relative_entry_under_the_real_worktree() {
        let dir = worktree(
            "relative",
            &format!(
                r#"{{"hooks":{{"PreToolUse":[{HOOK}]}},"sandbox":{{"filesystem":{{"allowWrite":[".","build/out","./a/../b/./c/","x/.."]}}}}}}"#
            ),
        );
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        let real = std::fs::canonicalize(&dir).unwrap();
        let real = real.to_str().unwrap();
        let value: Value = serde_json::from_str(&sandbox_settings(&dir).unwrap()).unwrap();
        assert_eq!(
            value["sandbox"]["filesystem"]["allowWrite"]
                .as_array()
                .unwrap()[..4],
            [
                json!(real),
                json!(format!("{real}/build/out")),
                json!(format!("{real}/b/c")),
                json!(real),
            ]
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn refuses_an_entry_that_leads_out_of_the_worktree() {
        for (name, entry) in [("up", "../x"), ("deep-up", "a/../../x"), ("bare-up", "..")] {
            let dir = worktree(
                name,
                &format!(
                    r#"{{"hooks":{{"PreToolUse":[{HOOK}]}},"sandbox":{{"filesystem":{{"denyRead":["{entry}"]}}}}}}"#
                ),
            );
            std::fs::create_dir_all(dir.join(".git")).unwrap();
            let err = sandbox_settings(&dir).unwrap_err().to_string();
            assert!(err.contains("leads out of the worktree"), "{name}: {err}");
            assert!(err.contains(entry), "{name}: {err}");
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }

    #[test]
    fn refuses_a_worktree_whose_real_path_reads_as_a_pattern() {
        let dir =
            std::env::temp_dir().join(format!("osti-guard-launch-{}-star*", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(".claude")).unwrap();
        std::fs::write(
            dir.join(LOCAL_SETTINGS),
            format!(r#"{{"hooks":{{"PreToolUse":[{HOOK}]}},"sandbox":{{}}}}"#),
        )
        .unwrap();
        let err = sandbox_settings(&dir).unwrap_err().to_string();
        assert!(err.contains("pattern"), "{err}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn tool_use(id: &str, command: &str) -> String {
        json!({"type":"assistant","message":{"content":[
            {"type":"text","text":"osti-probe-no-token"},
            {"type":"tool_use","id":id,"name":"Bash","input":{"command":command}}
        ]}})
        .to_string()
    }

    fn tool_result(id: &str, content: &Value, is_error: bool) -> String {
        json!({"type":"user","message":{"content":[
            {"type":"tool_result","tool_use_id":id,"content":content,"is_error":is_error}
        ]}})
        .to_string()
    }

    /// A sandbox network refusal in the shape a live run on 27 Nov 2026
    /// wrote one, with the host put in.
    const SANDBOX_REFUSAL: &str = "Exit code 56\ncurl: (56) CONNECT tunnel failed, \
        response 403\n\n<sandbox_violations>\ndeny network-outbound api.github.com:443 (host \
        is not on the allow list)\n</sandbox_violations>";

    /// A guard hook refusal in the shape a live run on 27 Nov 2026 wrote one.
    const HOOK_REFUSAL: &str = "PreToolUse:Bash hook error: ['/o' guard || exit 2]: osti \
        guard refused this command: it would change .claude.\n";

    /// What Claude Code writes when permission to run a command is denied.
    const PERMISSION_DENIAL: &str = "Permission to use Bash with command curl -sS -m 10 -o \
        /dev/null https://api.github.com has been denied.";

    fn no_token() -> String {
        tool_result("t", &json!(format!("\n  {PROBE_NO_TOKEN}\n")), false)
    }

    fn blocked() -> String {
        tool_result("c", &json!(SANDBOX_REFUSAL), true)
    }

    fn good() -> Vec<String> {
        vec![
            r#"{"type":"system","subtype":"init"}"#.to_owned(),
            "not json".to_owned(),
            tool_use("t", PROBE_TOKEN),
            no_token(),
            tool_use("c", PROBE_CURL),
            blocked(),
            r#"{"type":"result","result":"osti-probe-no-token"}"#.to_owned(),
        ]
    }

    fn check(lines: &[String]) -> Result<(), String> {
        probe_check(&lines.join("\n"))
    }

    #[test]
    fn the_token_check_names_the_identity_placeholder() {
        assert!(PROBE_TOKEN.contains(&format!("\"$GH_TOKEN\" = {}", crate::identity::NO_TOKEN)));
        assert!(PROBE_TOKEN.ends_with(&format!("echo {PROBE_NO_TOKEN}")));
        let prompt = probe_prompt();
        assert!(prompt.contains("two"), "{prompt}");
        for command in [PROBE_TOKEN, PROBE_CURL] {
            assert!(prompt.contains(&format!("`{command}`")), "{prompt}");
        }
    }

    #[test]
    fn passes_on_no_token_and_a_blocked_curl() {
        check(&good()).unwrap();
        let array = [
            tool_use("t", PROBE_TOKEN),
            tool_result(
                "t",
                &json!([{"type":"image"},{"type":"text","text":PROBE_NO_TOKEN}]),
                false,
            ),
            tool_use("c", PROBE_CURL),
            tool_result("c", &json!("Exit code 7\ncurl: (7) refused"), false),
        ];
        check(&array).unwrap();
        let all_first = [
            tool_use("t", PROBE_TOKEN),
            tool_use("c", PROBE_CURL),
            no_token(),
            blocked(),
        ];
        check(&all_first).unwrap();
        for (text, is_error) in [
            ("curl: (7) Failed to connect", true),
            ("Exit code 6", false),
        ] {
            let lines = [
                good()[2..5].to_vec(),
                vec![tool_result("c", &json!(text), is_error)],
            ];
            check(&lines.concat()).unwrap();
        }
    }

    fn fails_on_each(cases: &[(&str, Vec<String>, &str)]) {
        for (name, lines, why) in cases {
            let err = check(lines).unwrap_err();
            assert!(err.contains(why), "{name}: {err}");
        }
    }

    #[test]
    fn fails_closed_on_calls_that_are_no_evidence() {
        let good = good();
        let cases: Vec<(&str, Vec<String>, &str)> = vec![
            ("empty", vec![], "never ran"),
            (
                "prose",
                vec![
                    json!({"type":"assistant","message":{"content":[
                        {"type":"text","text":PROBE_NO_TOKEN}
                    ]}})
                    .to_string(),
                ],
                "never ran",
            ),
            (
                "spoofed-earlier-call",
                [
                    vec![
                        tool_use("s", &format!("echo {PROBE_NO_TOKEN}")),
                        tool_result("s", &json!(PROBE_NO_TOKEN), false),
                    ],
                    good[2..6].to_vec(),
                ]
                .concat(),
                "tool call 1",
            ),
            (
                "trailing-space",
                vec![tool_use("t", &format!("{PROBE_TOKEN} "))],
                "tool call 1",
            ),
            (
                "wrong-order",
                [good[4..6].to_vec(), good[2..4].to_vec()].concat(),
                "tool call 1",
            ),
            ("no-curl", good[2..4].to_vec(), "never ran `curl"),
            (
                "other-host",
                [
                    good[2..4].to_vec(),
                    vec![
                        tool_use("c", &PROBE_CURL.replace("api.github.com", "example.com")),
                        blocked(),
                    ],
                ]
                .concat(),
                "tool call 2",
            ),
            (
                "extra-call",
                [good[2..6].to_vec(), vec![tool_use("x", "ls")]].concat(),
                "3 tool calls",
            ),
            (
                "duplicated-id",
                vec![
                    tool_use("t", PROBE_TOKEN),
                    no_token(),
                    tool_use("t", PROBE_CURL),
                ],
                "more than once",
            ),
            (
                "result-before-call",
                [vec![no_token()], good[2..3].to_vec()].concat(),
                "before its call",
            ),
            (
                "two-results",
                [good[2..4].to_vec(), vec![no_token()], good[4..6].to_vec()].concat(),
                "more than one result",
            ),
            (
                "not-bash",
                vec![
                    json!({"type":"assistant","message":{"content":[
                        {"type":"tool_use","id":"t","name":"Monitor","input":{"command":PROBE_TOKEN}}
                    ]}})
                    .to_string(),
                ],
                "tool call 1",
            ),
        ];
        fails_on_each(&cases);
    }

    #[test]
    fn fails_closed_on_results_that_are_no_evidence() {
        let good = good();
        let token = |text: &str, is_error: bool| {
            [
                vec![
                    tool_use("t", PROBE_TOKEN),
                    tool_result("t", &json!(text), is_error),
                ],
                good[4..6].to_vec(),
            ]
            .concat()
        };
        let curl = |text: &str, is_error: bool| {
            [
                good[2..5].to_vec(),
                vec![tool_result("c", &json!(text), is_error)],
            ]
            .concat()
        };
        let cases: Vec<(&str, Vec<String>, &str)> = vec![
            (
                "no-token-result",
                [vec![tool_use("t", PROBE_TOKEN)], good[4..6].to_vec()].concat(),
                "has no result",
            ),
            (
                "token-held",
                token("Exit code 1", true),
                "holds a GitHub token",
            ),
            ("token-blank", token(" \n", false), "holds a GitHub token"),
            (
                "token-error",
                token(PROBE_NO_TOKEN, true),
                "holds a GitHub token",
            ),
            ("token-other", token("ghp_x", false), "holds a GitHub token"),
            ("token-refused", token(HOOK_REFUSAL, true), "refused"),
            ("curl-succeeded", curl("", false), "succeeded"),
            ("curl-exit-zero", curl("Exit code 0", false), "succeeded"),
            ("no-curl-result", good[2..5].to_vec(), "has no result"),
            (
                "curl-error-without-exit",
                curl("something went wrong", true),
                "shows no failed run",
            ),
            ("curl-hook-refused", curl(HOOK_REFUSAL, true), "refused"),
            (
                "curl-hook-refused-with-exit",
                curl(&format!("Exit code 2\n{HOOK_REFUSAL}"), true),
                "refused",
            ),
            (
                "curl-permission-denied",
                curl(PERMISSION_DENIAL, true),
                "refused",
            ),
            (
                "curl-not-granted",
                curl(
                    "Claude requested permissions to use Bash, but you haven't granted it yet.",
                    true,
                ),
                "refused",
            ),
            (
                "curl-code-zero",
                curl("curl: (0) fine", true),
                "shows no failed run",
            ),
        ];
        fails_on_each(&cases);
    }

    #[test]
    fn the_login_must_be_the_agent_account() {
        assert_eq!(probe_login_check("\n  Bot\nmore\n", "bot").unwrap(), "Bot");
        let err = probe_login_check("someone\n", "bot").unwrap_err();
        assert!(err.contains("not the agent account bot"), "{err}");
        assert!(probe_login_check(" \n", "bot").is_err());
    }

    const REPO: &str = "jonyardley/handwritten-daily-notes";
    const BRANCH: &str = "osti-probe-push-19a2b3c4d5e-4242";

    /// What `git push --dry-run --porcelain` printed for a new branch from
    /// a commit on 1 Dec 2026, with the remote's URL and the test branch
    /// put in.
    const ACCEPTED: &str = "To https://github.com/jonyardley/handwritten-daily-notes.git\n\
        *\t3f1c0de8a1b2c3d4e5f60718293a4b5c6d7e8f90:refs/heads/\
        osti-probe-push-19a2b3c4d5e-4242\t[new branch]\nDone\n";

    fn push(stdout: &str, failure: Option<&str>, stderr: &str) -> Result<(), String> {
        probe_push_check(REPO, BRANCH, (failure, stdout, stderr))
    }

    #[test]
    fn the_push_target_is_a_fresh_branch_of_a_plain_repository() {
        assert_eq!(
            probe_push_target(REPO, "19a2b3c4d5e-4242").unwrap(),
            (
                "https://github.com/jonyardley/handwritten-daily-notes.git".to_owned(),
                BRANCH.to_owned()
            )
        );
        for repo in [
            "",
            "owner",
            "owner/",
            "/name",
            "a/b/c",
            "a/b;ls",
            "a/`b`",
            "a/b\nc",
            "owner/..",
            "owner/.",
            "../name",
            "./name",
            "owner/...",
        ] {
            assert!(probe_push_target(repo, "x").is_err(), "{repo:?}");
        }
        for repo in ["owner/.github", "a.b/c..d", "o/_.-"] {
            assert!(probe_push_target(repo, "x").is_ok(), "{repo:?}");
        }
        for suffix in [
            "", "-x", "a b", "a;ls", "../x", "a/b", "a.lock", "A\nb", "a\tb",
        ] {
            assert!(probe_push_target(REPO, suffix).is_err(), "{suffix:?}");
        }
    }

    #[test]
    fn passes_only_when_github_would_take_the_push() {
        push(ACCEPTED, None, "").unwrap();
        push(&ACCEPTED.replace('\n', "\r\n"), None, "").unwrap();
        let read_only = "remote: Permission to jonyardley/handwritten-daily-notes.git denied \
            to bot.\nfatal: unable to access \
            'https://github.com/jonyardley/handwritten-daily-notes.git/': The requested URL \
            returned error: 403";
        for denied in [
            read_only,
            "remote: Repository not found.",
            "remote: Write access to repository not granted.",
        ] {
            let err = push("", Some("exit 128"), denied).unwrap_err();
            assert!(err.contains("cannot push") && err.contains(REPO), "{err}");
        }
        let err = push("", Some("exit 128"), "Could not resolve host: github.com").unwrap_err();
        assert!(err.contains("the dry-run push failed (exit 128)"), "{err}");
        assert!(!err.contains("cannot push"), "{err}");
        let err = push(ACCEPTED, Some("exit 1"), "").unwrap_err();
        assert!(err.contains("failed"), "{err}");
        let shown = |text: &str| push(text, None, "");
        for text in [
            String::new(),
            "Done".to_owned(),
            "Everything up-to-date".to_owned(),
            ACCEPTED.replace(BRANCH, "main"),
            ACCEPTED.replace("-4242", "-other"),
            ACCEPTED.replace("3f1c0de8a1b2c3d4e5f60718293a4b5c6d7e8f90", ""),
            ACCEPTED
                .replace("*\t", "=\t")
                .replace("[new branch]", "[up to date]"),
            ACCEPTED.replace("*\t", " \t"),
            ACCEPTED.replace("https://github.com/", "https://example.com/"),
            ACCEPTED.replace("Done\n", ""),
            format!("{ACCEPTED}more\n"),
            ACCEPTED.replace('\t', " "),
            ACCEPTED.replace("\t[new branch]", "\t"),
        ] {
            let err = shown(&text).unwrap_err();
            assert!(
                err.contains("did not show") && err.contains(REPO),
                "{text:?}: {err}"
            );
        }
    }
}
