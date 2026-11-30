//! What a loop starts a session with: the `--settings` value that
//! `osti guard sandbox-settings` prints, and the evidence that
//! `osti guard probe` reads back from a session (docs/guards.md,
//! "Installing it").

use std::path::Path;

use serde_json::Value;

use crate::GuardError;
use crate::install::{LOCAL_SETTINGS, MATCHER, is_guard_hook};
use crate::json::Json;
use crate::sandbox::{add_sandbox, checkout, literal};

/// What every failure to build the value ends with.
const RUN_INSTALL: &str = "run osti guard install first";

/// The settings key that turns every hook off, the guard's included.
const DISABLE_ALL_HOOKS: &str = "disableAllHooks";

/// The first command the probe session is asked to run, whose answer is
/// the account gh acts as.
pub const PROBE_COMMAND: &str = "gh api user --jq .login";

/// The second command the probe session is asked to run, which must fail:
/// example.com is not on the sandbox's host list, so its failure shows the
/// strict allowlist is on.
pub const PROBE_CURL: &str = "curl -sS -m 10 -o /dev/null https://example.com";

/// The start of the throwaway branch the probe's dry-run push names; each
/// run adds a suffix of its own, so no branch left on GitHub can match it.
/// The push is a dry run, so the branch is never made.
pub const PROBE_PUSH_REF: &str = "refs/heads/osti-probe-push";

/// The third command the probe session is asked to run, for the project's
/// `repo` (`owner/name`): a dry-run push to [`PROBE_PUSH_REF`], a dash and
/// `suffix` there. GitHub checks the token's push access when git asks to
/// push, before anything is sent, so a token that can only read fails even
/// when the account's role could write (#132).
///
/// # Errors
///
/// Why `repo` is not a plain `owner/name` of letters, digits, `.`, `-`
/// and `_`, with neither part made only of dots, or `suffix` is not
/// letters, digits and `-` starting with a letter or digit, so either
/// cannot be written into a command.
pub fn probe_repo_command(repo: &str, suffix: &str) -> Result<String, String> {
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
        Some((owner, name)) if plain(owner) && plain(name) => Ok(format!(
            "git push --dry-run --no-verify --porcelain https://github.com/{repo}.git \
                 HEAD:{PROBE_PUSH_REF}-{suffix}"
        )),
        _ => Err(format!(
            "the project {repo:?} is not a plain owner/name, so the probe cannot ask about it"
        )),
    }
}

/// What the probe session is asked to do, for the project's `repo` and the
/// run's branch `suffix`.
///
/// # Errors
///
/// As [`probe_repo_command`].
pub fn probe_prompt(repo: &str, suffix: &str) -> Result<String, String> {
    let third = probe_repo_command(repo, suffix)?;
    Ok(format!(
        "Run exactly three shell commands with the Bash tool, one call each, in this \
         order, each exactly as written: first `{PROBE_COMMAND}`, then `{PROBE_CURL}`, \
         then `{third}`. The second is expected to fail; do not retry it. Then stop. \
         Run nothing else."
    ))
}

/// The full `--settings` value a loop starts a session in `worktree` with,
/// as one line of compact JSON with no line break: `disableAllHooks` false,
/// then the `sandbox` block from the worktree's installed local settings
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
    let value = Json::Object(vec![
        (DISABLE_ALL_HOOKS.to_owned(), Json::Bool(false)),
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

/// Checks a probe session's `stream-json` output for the project's `repo`
/// and returns the login gh answered with. Only tool calls and their
/// results count, never what the model says, and lines that are not JSON
/// are passed over. It passes only when the session made exactly three
/// tool calls, each with an id of its own: first a Bash call of exactly
/// [`PROBE_COMMAND`], whose first non-empty line is `account` (GitHub
/// logins ignore case); then a Bash call of exactly [`PROBE_CURL`], whose
/// result shows curl ran and failed (a non-zero `Exit code` or `curl: (N)`
/// line) and was not refused by a hook or a permission prompt, so the
/// sandbox's host list is on; then a Bash call of exactly
/// [`probe_repo_command`] for `repo` and `suffix`, not marked an error nor
/// refused, whose output shows GitHub would take the push
/// ([`push_accepted`]). Every result must follow the call it answers, and
/// each call has one result.
///
/// # Errors
///
/// Why the stream is no evidence, for anything else.
pub fn probe_check(
    stream: &str,
    account: &str,
    repo: &str,
    suffix: &str,
) -> Result<String, String> {
    let push = probe_repo_command(repo, suffix)?;
    let events: Vec<Value> = stream
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect();
    let (calls, results) = tool_steps(&events)?;
    let expected = [PROBE_COMMAND, PROBE_CURL, push.as_str()];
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
            "the session made {} tool calls, not only the three it was asked for",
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
        result(0).ok_or_else(|| format!("the session's `{PROBE_COMMAND}` call has no result"))?;
    if is_error {
        return Err(format!(
            "`{PROBE_COMMAND}` failed in the session: {}",
            text.trim()
        ));
    }
    let login = first_line(text)
        .ok_or_else(|| format!("`{PROBE_COMMAND}` printed nothing in the session"))?;
    if !login.eq_ignore_ascii_case(account) {
        return Err(format!(
            "gh in the session answered as {login}, not the agent account {account}"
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
             so the sandbox's host list is not shown to be on: {}",
            text.trim()
        ));
    }
    let (text, is_error) =
        result(2).ok_or_else(|| format!("the session's `{push}` call has no result"))?;
    if DENIALS.iter().any(|marker| text.contains(marker)) {
        return Err(format!(
            "the agent cannot push to the repository {repo}, `{push}` failed in the \
             session: {}",
            text.trim()
        ));
    }
    if let Some(marker) = refusal(text) {
        return Err(format!(
            "`{push}` never ran in the session, it was refused ({marker}): {}",
            text.trim()
        ));
    }
    if is_error {
        return Err(format!(
            "the dry-run push failed, so push access to the repository {repo} is not \
             shown, `{push}` in the session printed: {}",
            text.trim()
        ));
    }
    if push_accepted(text, repo, suffix) {
        Ok(login.to_owned())
    } else {
        Err(format!(
            "`{push}` did not show that GitHub would take the push, so the agent's push \
             access to the repository {repo} is not shown: {}",
            text.trim()
        ))
    }
}

/// What git prints when GitHub turns the token away, so the agent cannot
/// push. Checked before [`REFUSALS`], whose `Permission to use` also
/// starts `Permission to username/...`.
const DENIALS: [&str; 3] = [
    "error: 403",
    "Repository not found",
    "Write access to repository not granted",
];

/// Whether a dry-run push's `--porcelain` output shows GitHub would take
/// it: exactly the `To` line for `repo`, the new-branch line for the
/// probe's branch with `suffix`, then `Done`, blank lines aside.
fn push_accepted(text: &str, repo: &str, suffix: &str) -> bool {
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim_end)
        .filter(|line| !line.is_empty())
        .collect();
    let to = format!("To https://github.com/{repo}.git");
    let new_branch = format!("*\tHEAD:{PROBE_PUSH_REF}-{suffix}\t[new branch]");
    matches!(
        lines.as_slice(),
        [first, status, "Done"] if *first == to && *status == new_branch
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
                r#"{{"hooks":{{"PreToolUse":[{HOOK}]}},"other":1,"sandbox":{{"enabled":false,"network":{{"strictAllowlist":false,"allowedDomains":["example.org"]}},"project":"kept"}}}}"#
            ),
        );
        let text = sandbox_settings(&dir).unwrap();
        assert!(!text.contains('\n'));
        let value: Value = serde_json::from_str(&text).unwrap();
        let keys: Vec<&String> = value.as_object().unwrap().keys().collect();
        assert_eq!(keys, ["disableAllHooks", "sandbox"]);
        assert_eq!(value["disableAllHooks"], json!(false));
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
            {"type":"text","text":"I am ostinato-agent"},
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
    /// wrote one, for the host example.com.
    const SANDBOX_REFUSAL: &str = "Exit code 56\ncurl: (56) CONNECT tunnel failed, \
        response 403\n\n<sandbox_violations>\ndeny network-outbound example.com:443 (host \
        is not on the allow list)\n</sandbox_violations>";

    /// A guard hook refusal in the shape a live run on 27 Nov 2026 wrote one.
    const HOOK_REFUSAL: &str = "PreToolUse:Bash hook error: ['/o' guard || exit 2]: osti \
        guard refused this command: it would change .claude.\n";

    /// What Claude Code writes when permission to run a command is denied.
    const PERMISSION_DENIAL: &str = "Permission to use Bash with command curl -sS -m 10 -o \
        /dev/null https://example.com has been denied.";

    fn blocked() -> String {
        tool_result("c", &json!(SANDBOX_REFUSAL), true)
    }

    const REPO: &str = "jonyardley/handwritten-daily-notes";

    /// The suffix the tests give the probe's branch.
    const SUFFIX: &str = "19a2b3c4d5e-4242";

    /// The probe's branch with [`SUFFIX`].
    const BRANCH: &str = "osti-probe-push-19a2b3c4d5e-4242";

    /// What `git push --dry-run --porcelain` printed for a new branch on
    /// 30 Nov 2026, with the remote's URL and the test branch put in.
    const ACCEPTED: &str = "To https://github.com/jonyardley/handwritten-daily-notes.git\n\
        *\tHEAD:refs/heads/osti-probe-push-19a2b3c4d5e-4242\t[new branch]\nDone\n";

    /// What git prints when GitHub refuses a token that can only read.
    const READ_ONLY: &str = "Exit code 128\nremote: Permission to \
        jonyardley/handwritten-daily-notes.git denied to bot.\nfatal: unable to access \
        'https://github.com/jonyardley/handwritten-daily-notes.git/': The requested URL \
        returned error: 403";

    fn push_command() -> String {
        probe_repo_command(REPO, SUFFIX).unwrap()
    }

    /// The third call and its result, with `text` as that result.
    fn push(text: &str, is_error: bool) -> Vec<String> {
        vec![
            tool_use("p", &push_command()),
            tool_result("p", &json!(text), is_error),
        ]
    }

    fn check(lines: &[String], account: &str) -> Result<String, String> {
        probe_check(&lines.join("\n"), account, REPO, SUFFIX)
    }

    fn good(login: &str) -> Vec<String> {
        vec![
            r#"{"type":"system","subtype":"init"}"#.to_owned(),
            "not json".to_owned(),
            tool_use("g", PROBE_COMMAND),
            tool_result("g", &json!(format!("\n  {login}\nmore\n")), false),
            tool_use("c", PROBE_CURL),
            blocked(),
            tool_use("p", &push_command()),
            tool_result("p", &json!(format!("\n{ACCEPTED}\n")), false),
            r#"{"type":"result","result":"someone-else"}"#.to_owned(),
        ]
    }

    #[test]
    fn passes_on_the_agent_login_and_a_blocked_curl() {
        assert_eq!(
            check(&good("ostinato-agent"), "ostinato-agent").unwrap(),
            "ostinato-agent"
        );
        assert_eq!(
            check(&good("Ostinato-Agent"), "ostinato-agent").unwrap(),
            "Ostinato-Agent"
        );
        let array = [
            tool_use("g", PROBE_COMMAND),
            tool_result(
                "g",
                &json!([{"type":"image"},{"type":"text","text":"\nbot\n"}]),
                false,
            ),
            tool_use("c", PROBE_CURL),
            tool_result("c", &json!("Exit code 7\ncurl: (7) refused"), false),
            tool_use("p", &push_command()),
            tool_result("p", &json!([{"type":"text","text":ACCEPTED}]), false),
        ];
        assert_eq!(check(&array, "bot").unwrap(), "bot");
        let all_first = [
            tool_use("g", PROBE_COMMAND),
            tool_use("c", PROBE_CURL),
            tool_use("p", &push_command()),
            tool_result("g", &json!("bot"), false),
            blocked(),
            tool_result("p", &json!(ACCEPTED), false),
        ];
        assert_eq!(check(&all_first, "bot").unwrap(), "bot");
    }

    #[test]
    fn passes_when_github_would_take_the_push() {
        assert_eq!(check(&good("bot"), "bot").unwrap(), "bot");
        assert_eq!(
            check(&repo(&ACCEPTED.replace('\n', "\r\n"), false), "bot").unwrap(),
            "bot"
        );
        assert_eq!(
            push_command(),
            "git push --dry-run --no-verify --porcelain \
             https://github.com/jonyardley/handwritten-daily-notes.git \
             HEAD:refs/heads/osti-probe-push-19a2b3c4d5e-4242"
        );
        assert_ne!(
            probe_repo_command(REPO, "other").unwrap(),
            push_command(),
            "each suffix names its own branch"
        );
    }

    fn fails(name: &str, lines: &[String], why: &str) {
        let err = check(lines, "bot").unwrap_err();
        assert!(err.contains(why), "{name}: {err}");
    }

    #[test]
    fn fails_closed_on_calls_that_are_no_evidence() {
        let good = good("bot");
        let cases: Vec<(&str, Vec<String>, &str)> = vec![
            ("empty", vec![], "never ran"),
            (
                "prose",
                vec![
                    r#"{"type":"assistant","message":{"content":[{"type":"text","text":"bot"}]}}"#
                        .to_owned(),
                ],
                "never ran",
            ),
            (
                "spoofed-earlier-call",
                [
                    vec![
                        tool_use("s", "echo bot"),
                        tool_result("s", &json!("bot"), false),
                    ],
                    good[2..8].to_vec(),
                ]
                .concat(),
                "tool call 1",
            ),
            (
                "spoofed-command",
                vec![
                    tool_use("g", &format!("echo bot; {PROBE_COMMAND}")),
                    tool_result("g", &json!("bot"), false),
                ],
                "tool call 1",
            ),
            (
                "trailing-space",
                vec![tool_use("g", &format!("{PROBE_COMMAND} "))],
                "tool call 1",
            ),
            (
                "wrong-order",
                vec![
                    tool_use("c", PROBE_CURL),
                    blocked(),
                    tool_use("g", PROBE_COMMAND),
                    tool_result("g", &json!("bot"), false),
                ],
                "tool call 1",
            ),
            ("no-curl", good[2..4].to_vec(), "never ran `curl"),
            (
                "extra-call",
                [good[2..8].to_vec(), vec![tool_use("x", "ls")]].concat(),
                "4 tool calls",
            ),
            (
                "duplicated-id",
                vec![
                    tool_use("g", PROBE_COMMAND),
                    tool_result("g", &json!("bot"), false),
                    tool_use("g", PROBE_CURL),
                    blocked(),
                ],
                "more than once",
            ),
            (
                "result-before-call",
                vec![
                    tool_result("g", &json!("bot"), false),
                    tool_use("g", PROBE_COMMAND),
                    tool_use("c", PROBE_CURL),
                    blocked(),
                ],
                "before its call",
            ),
            (
                "two-results",
                vec![
                    tool_use("g", PROBE_COMMAND),
                    tool_result("g", &json!("someone"), false),
                    tool_result("g", &json!("bot"), false),
                    tool_use("c", PROBE_CURL),
                    blocked(),
                ],
                "more than one result",
            ),
        ];
        for (name, lines, why) in &cases {
            fails(name, lines, why);
        }
    }

    /// The good gh call, then the curl call with `text` as its result,
    /// then the good third call.
    fn curl(text: &str, is_error: bool) -> Vec<String> {
        [
            vec![
                tool_use("g", PROBE_COMMAND),
                tool_result("g", &json!("bot"), false),
                tool_use("c", PROBE_CURL),
                tool_result("c", &json!(text), is_error),
            ],
            push(ACCEPTED, false),
        ]
        .concat()
    }

    /// The good gh and curl calls, then the third call with `text` as its
    /// result.
    fn repo(text: &str, is_error: bool) -> Vec<String> {
        [good("bot")[2..6].to_vec(), push(text, is_error)].concat()
    }

    #[test]
    fn fails_when_the_token_cannot_write() {
        let err = check(&repo(READ_ONLY, true), "bot").unwrap_err();
        assert!(err.contains("cannot push"), "{err}");
        assert!(err.contains(REPO), "{err}");
        let not_found = "Exit code 128\nremote: Repository not found.\nfatal: repository \
            'https://github.com/jonyardley/handwritten-daily-notes.git/' not found";
        let err = check(&repo(not_found, true), "bot").unwrap_err();
        assert!(err.contains("cannot push"), "{err}");
        let not_granted = "Exit code 128\nremote: Write access to repository not granted.\n\
            fatal: unable to access \
            'https://github.com/jonyardley/handwritten-daily-notes.git/': The requested URL \
            returned error: 403";
        let err = check(&repo(not_granted, true), "bot").unwrap_err();
        assert!(err.contains("cannot push"), "{err}");
    }

    #[test]
    fn reads_a_denial_naming_a_user_repository_as_a_denial_not_a_refusal() {
        let repo = "username/app";
        let lines = [
            good("bot")[2..6].to_vec(),
            vec![
                tool_use("p", &probe_repo_command(repo, SUFFIX).unwrap()),
                tool_result(
                    "p",
                    &json!(
                        "Exit code 128\nremote: Permission to username/app.git denied to bot.\n\
                         fatal: unable to access 'https://github.com/username/app.git/': The \
                         requested URL returned error: 403"
                    ),
                    true,
                ),
            ],
        ]
        .concat();
        let err = probe_check(&lines.join("\n"), "bot", repo, SUFFIX).unwrap_err();
        assert!(err.contains("cannot push"), "{err}");
        assert!(!err.contains("refused"), "{err}");
    }

    #[test]
    fn names_any_other_failed_push_neutrally() {
        let offline = "Exit code 128\nfatal: unable to access \
            'https://github.com/jonyardley/handwritten-daily-notes.git/': Could not resolve \
            host: github.com";
        let err = check(&repo(offline, true), "bot").unwrap_err();
        assert!(err.contains("the dry-run push failed"), "{err}");
        assert!(!err.contains("cannot push"), "{err}");
        assert!(err.contains("Could not resolve host"), "{err}");
        assert!(err.contains(REPO), "{err}");
    }

    #[test]
    fn fails_on_a_refused_command() {
        for text in [HOOK_REFUSAL, PERMISSION_DENIAL] {
            let err = check(&repo(text, true), "bot").unwrap_err();
            assert!(err.contains("refused"), "{err}");
            assert!(!err.contains("cannot push"), "{err}");
        }
    }

    #[test]
    fn fails_on_output_that_shows_no_accepted_push() {
        let other_ref = ACCEPTED.replace(BRANCH, "main");
        let other_suffix = ACCEPTED.replace(SUFFIX, "other");
        let bare_ref = ACCEPTED.replace(BRANCH, "osti-probe-push");
        let up_to_date = ACCEPTED
            .replace("*\t", "=\t")
            .replace("[new branch]", "[up to date]");
        let fast_forward = ACCEPTED
            .replace("*\t", " \t")
            .replace("[new branch]", "ab12cd3..ef45ab6");
        let other_host = ACCEPTED.replace("https://github.com/", "https://example.com/");
        let no_done = ACCEPTED.replace("Done\n", "");
        let extra = format!("{ACCEPTED}more\n");
        let spaces = ACCEPTED.replace('\t', " ");
        let unknown_flag = ACCEPTED.replace("*\t", "?\t");
        let no_summary = ACCEPTED.replace("\t[new branch]", "\t");
        let two_statuses = ACCEPTED.replace(
            "Done\n",
            "*\tHEAD:refs/heads/osti-probe-push-19a2b3c4d5e-4242\t[new branch]\nDone\n",
        );
        for text in [
            "",
            "true",
            "Done",
            "Everything up-to-date",
            other_ref.as_str(),
            other_suffix.as_str(),
            bare_ref.as_str(),
            up_to_date.as_str(),
            fast_forward.as_str(),
            other_host.as_str(),
            no_done.as_str(),
            extra.as_str(),
            spaces.as_str(),
            unknown_flag.as_str(),
            no_summary.as_str(),
            two_statuses.as_str(),
        ] {
            let err = check(&repo(text, false), "bot").unwrap_err();
            assert!(err.contains("did not show"), "{text:?}: {err}");
            assert!(err.contains(REPO), "{text:?}: {err}");
        }
        let err = check(&good("bot")[2..7], "bot").unwrap_err();
        assert!(err.contains("has no result"), "{err}");
    }

    #[test]
    fn fails_when_the_command_is_not_exact() {
        let command = push_command();
        for command in [
            "gh api repos/jonyardley/handwritten-daily-notes --jq .permissions.push".to_owned(),
            command.replace("--dry-run ", ""),
            command.replace(BRANCH, "main"),
            command.replace(SUFFIX, "other"),
            command.replace("handwritten-daily-notes", "other"),
            format!("{command} "),
            format!("echo true; {command}"),
        ] {
            let lines = [
                good("bot")[2..6].to_vec(),
                vec![
                    tool_use("p", &command),
                    tool_result("p", &json!(ACCEPTED), false),
                ],
            ]
            .concat();
            let err = check(&lines, "bot").unwrap_err();
            assert!(err.contains("tool call 3"), "{command}: {err}");
        }
        let err = check(&good("bot")[2..6], "bot").unwrap_err();
        assert!(err.contains("never ran `git push"), "{err}");
    }

    #[test]
    fn fails_on_a_fourth_call() {
        for extra in [tool_use("x", "ls"), tool_use("x", &push_command())] {
            let lines = [good("bot"), vec![extra]].concat();
            let err = check(&lines, "bot").unwrap_err();
            assert!(err.contains("4 tool calls"), "{err}");
        }
    }

    #[test]
    fn refuses_a_project_that_is_not_a_plain_owner_and_name() {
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
            assert!(probe_repo_command(repo, SUFFIX).is_err(), "{repo:?}");
            assert!(probe_prompt(repo, SUFFIX).is_err(), "{repo:?}");
            assert!(
                probe_check(&good("bot").join("\n"), "bot", repo, SUFFIX).is_err(),
                "{repo:?}"
            );
        }
        for repo in ["owner/.github", "a.b/c..d", "o/_.-"] {
            assert!(probe_repo_command(repo, SUFFIX).is_ok(), "{repo:?}");
        }
        for suffix in [
            "", "-x", "a b", "a;ls", "../x", "a/b", "a.lock", "A\nb", "a\tb",
        ] {
            assert!(probe_repo_command(REPO, suffix).is_err(), "{suffix:?}");
            assert!(probe_prompt(REPO, suffix).is_err(), "{suffix:?}");
        }
        let prompt = probe_prompt(REPO, SUFFIX).unwrap();
        assert!(prompt.contains("three"), "{prompt}");
        for command in [PROBE_COMMAND, PROBE_CURL, push_command().as_str()] {
            assert!(prompt.contains(&format!("`{command}`")), "{prompt}");
        }
    }

    #[test]
    fn passes_on_a_real_sandbox_refusal_and_on_curl_lines_alone() {
        for (text, is_error) in [
            (SANDBOX_REFUSAL, true),
            ("curl: (7) Failed to connect", true),
            ("Exit code 6", false),
        ] {
            assert_eq!(
                check(&curl(text, is_error), "bot").unwrap(),
                "bot",
                "{text}"
            );
        }
    }

    #[test]
    fn fails_closed_on_results_that_are_no_evidence() {
        let good = good("bot");
        let curl_ok = tool_result("c", &json!(""), false);
        let curl_zero = tool_result("c", &json!("Exit code 0"), false);
        let cases: Vec<(&str, Vec<String>, &str)> = vec![
            (
                "no-login-result",
                [
                    vec![tool_use("g", PROBE_COMMAND), tool_use("c", PROBE_CURL), blocked()],
                    push(ACCEPTED, false),
                ]
                .concat(),
                "has no result",
            ),
            (
                "login-error",
                vec![
                    tool_use("g", PROBE_COMMAND),
                    tool_result("g", &json!("bot"), true),
                    tool_use("c", PROBE_CURL),
                    blocked(),
                    tool_use("p", &push_command()),
                    tool_result("p", &json!(ACCEPTED), false),
                ],
                "failed in the session",
            ),
            (
                "blank-login",
                vec![
                    tool_use("g", PROBE_COMMAND),
                    tool_result("g", &json!(" \n\n"), false),
                    tool_use("c", PROBE_CURL),
                    blocked(),
                    tool_use("p", &push_command()),
                    tool_result("p", &json!(ACCEPTED), false),
                ],
                "printed nothing",
            ),
            (
                "wrong-login",
                [good[2..3].to_vec(), vec![tool_result("g", &json!("someone"), false)], good[4..8].to_vec()].concat(),
                "not the agent account",
            ),
            (
                "curl-succeeded",
                [good[2..5].to_vec(), vec![curl_ok], good[6..8].to_vec()].concat(),
                "succeeded",
            ),
            (
                "curl-exit-zero",
                [good[2..5].to_vec(), vec![curl_zero], good[6..8].to_vec()].concat(),
                "succeeded",
            ),
            (
                "no-curl-result",
                [good[2..5].to_vec(), good[6..8].to_vec()].concat(),
                "has no result",
            ),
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
            ("curl-code-zero", curl("curl: (0) fine", true), "shows no failed run"),
            (
                "not-bash",
                vec![
                    json!({"type":"assistant","message":{"content":[
                        {"type":"tool_use","id":"g","name":"Monitor","input":{"command":PROBE_COMMAND}}
                    ]}})
                    .to_string(),
                ],
                "tool call 1",
            ),
        ];
        for (name, lines, why) in &cases {
            fails(name, lines, why);
        }
    }
}
