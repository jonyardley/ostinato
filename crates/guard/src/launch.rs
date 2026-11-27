//! What a loop starts a session with: the `--settings` value that
//! `osti guard sandbox-settings` prints, and the evidence that
//! `osti guard probe` reads back from a session (docs/guards.md,
//! "Installing it").

use std::path::Path;

use serde_json::Value;

use crate::GuardError;
use crate::install::{LOCAL_SETTINGS, MATCHER, is_guard_hook};
use crate::json::Json;
use crate::sandbox::{add_sandbox, checkout};

/// What every failure to build the value ends with.
const RUN_INSTALL: &str = "run osti guard install first";

/// The settings key that turns every hook off, the guard's included.
const DISABLE_ALL_HOOKS: &str = "disableAllHooks";

/// The command the probe session is asked to run, whose answer is the
/// account gh acts as.
pub const PROBE_COMMAND: &str = "gh api user --jq .login";

/// What the probe session is asked to do.
pub const PROBE_PROMPT: &str = "Run the shell command `gh api user --jq .login` once with \
     the Bash tool, exactly as written, then stop. Do nothing else.";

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
    let Some((_, filled)) = entries.pop() else {
        return Err(fail("lost its sandbox block".to_owned()));
    };
    let value = Json::Object(vec![
        (DISABLE_ALL_HOOKS.to_owned(), Json::Bool(false)),
        ("sandbox".to_owned(), filled),
    ]);
    serde_json::to_string(&value).map_err(|err| fail(err.to_string()))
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

/// The login gh answered with in a probe session's `stream-json` output:
/// the first non-empty line of the result of the first Bash call whose
/// command, trimmed, is exactly [`PROBE_COMMAND`], so a command that also
/// prints something of its own (`echo bot; gh api user ...`) is no
/// evidence. Only the tool result counts, never what the model says. Lines
/// that are not JSON are passed over.
///
/// # Errors
///
/// Why there is no login: no such Bash call, no result for it, a result
/// marked as an error, or a result with no text.
pub fn probe_login(stream: &str) -> Result<String, String> {
    let events: Vec<Value> = stream
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect();
    let blocks = |kind: &'static str| {
        events
            .iter()
            .filter(move |event| event.get("type").and_then(Value::as_str) == Some(kind))
            .filter_map(|event| event.pointer("/message/content").and_then(Value::as_array))
            .flatten()
    };
    let id = blocks("assistant")
        .find(|block| {
            block.get("type").and_then(Value::as_str) == Some("tool_use")
                && block.get("name").and_then(Value::as_str) == Some("Bash")
                && block
                    .pointer("/input/command")
                    .and_then(Value::as_str)
                    .is_some_and(|command| command.trim() == PROBE_COMMAND)
        })
        .and_then(|block| block.get("id").and_then(Value::as_str))
        .ok_or_else(|| format!("the session never ran `{PROBE_COMMAND}` with the Bash tool"))?;
    let result = blocks("user")
        .find(|block| {
            block.get("type").and_then(Value::as_str) == Some("tool_result")
                && block.get("tool_use_id").and_then(Value::as_str) == Some(id)
        })
        .ok_or_else(|| format!("the session's `{PROBE_COMMAND}` call has no result"))?;
    let text = match result.get("content") {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(parts)) => parts
            .iter()
            .filter(|part| part.get("type").and_then(Value::as_str) == Some("text"))
            .filter_map(|part| part.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    };
    if result.get("is_error").and_then(Value::as_bool) == Some(true) {
        return Err(format!(
            "`{PROBE_COMMAND}` failed in the session: {}",
            text.trim()
        ));
    }
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| format!("`{PROBE_COMMAND}` printed nothing in the session"))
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

    #[test]
    fn reads_the_login_from_the_tool_result() {
        let stream = [
            r#"{"type":"system","subtype":"init"}"#.to_owned(),
            "not json".to_owned(),
            tool_use("t1", PROBE_COMMAND),
            tool_result("t1", &json!("\n  ostinato-agent\nmore\n"), false),
            r#"{"type":"result","result":"someone-else"}"#.to_owned(),
        ]
        .join("\n");
        assert_eq!(probe_login(&stream).unwrap(), "ostinato-agent");
        let array = [
            tool_use("t2", PROBE_COMMAND),
            tool_result(
                "t2",
                &json!([{"type":"image"},{"type":"text","text":"\nbot\n"}]),
                false,
            ),
        ]
        .join("\n");
        assert_eq!(probe_login(&array).unwrap(), "bot");
    }

    #[test]
    fn fails_without_evidence() {
        let wrong_id = [
            tool_use("t1", PROBE_COMMAND),
            tool_result("t9", &json!("bot"), false),
        ]
        .join("\n");
        let orphan = tool_result("t1", &json!("bot"), false);
        let other_command = [
            tool_use("t1", "echo bot"),
            tool_result("t1", &json!("bot"), false),
        ]
        .join("\n");
        let spoofed = [
            tool_use("t1", &format!("echo bot; {PROBE_COMMAND}")),
            tool_result("t1", &json!("bot\nsomeone-else"), false),
        ]
        .join("\n");
        let error = [
            tool_use("t1", PROBE_COMMAND),
            tool_result("t1", &json!("bot"), true),
        ]
        .join("\n");
        let blank = [
            tool_use("t1", PROBE_COMMAND),
            tool_result("t1", &json!(" \n\n"), false),
        ]
        .join("\n");
        let prose = r#"{"type":"assistant","message":{"content":[{"type":"text","text":"bot"}]}}"#;
        for stream in [
            &wrong_id,
            &orphan,
            &other_command,
            &spoofed,
            &error,
            &blank,
            prose,
            "",
        ] {
            assert!(probe_login(stream).is_err(), "{stream}");
        }
    }
}
