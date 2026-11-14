//! `osti guard install`: writes the guard hook into a worktree's
//! `.claude/settings.local.json`, which a background session started in that
//! worktree reads (docs/guards.md, step 1).

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use crate::GuardError;
use crate::identity::{Agent, HOOK_TAIL, HOOK_TIMEOUT_SECS, shell_quote};
use crate::json::{Json, entry};

/// What every guard hook command ends with, so a reinstall can find the
/// old one, wherever osti lived then, and replace it.
const SUFFIX: &str = " guard || exit 2";

/// The hook command for the osti at `osti`. `|| exit 2` refuses the tool
/// call when osti cannot run at all: a shell that cannot find it exits 127,
/// which Claude Code would take as allowing the command.
pub fn hook_command(osti: &Path) -> String {
    format!("{}{SUFFIX}", shell_quote(&osti.to_string_lossy()))
}

/// Writes the hooks into `worktree`'s local settings, keeping everything
/// else in the file, and returns the file.
pub fn install(worktree: &Path, osti: &Path, agent: &Agent) -> Result<PathBuf, GuardError> {
    let settings_err = |path: &Path, why: String| GuardError::Settings {
        path: path.to_path_buf(),
        why,
    };
    let meta = fs::metadata(worktree).map_err(|err| settings_err(worktree, err.to_string()))?;
    if !meta.is_dir() {
        return Err(settings_err(worktree, "is not a folder".to_owned()));
    }
    let dir = worktree.join(".claude");
    let file = dir.join("settings.local.json");
    // A settings file that is a symbolic link is written through to its
    // target, so the link stays a link.
    let target = match fs::symlink_metadata(&file) {
        Ok(meta) if meta.file_type().is_symlink() => fs::canonicalize(&file).map_err(|err| {
            settings_err(
                &file,
                format!("is a symbolic link whose target cannot be read ({err}); left as it is"),
            )
        })?,
        _ => file.clone(),
    };
    let mut settings = match fs::read_to_string(&target) {
        Ok(text) => serde_json::from_str::<Json>(&text).map_err(|err| {
            settings_err(&file, format!("is not valid JSON ({err}); left as it is"))
        })?,
        Err(err) if err.kind() == ErrorKind::NotFound => Json::Object(Vec::new()),
        Err(err) => return Err(settings_err(&file, err.to_string())),
    };
    // Both hooks and the deny rules are put in place before anything is
    // written, so a file of
    // an odd shape is left as it is.
    let start = match agent {
        Agent::Account(identity) => Some(identity.hook_command(osti)),
        Agent::None => None,
    };
    add_hook(&mut settings, &hook_command(osti)).map_err(|why| settings_err(&file, why))?;
    add_deny_rules(&mut settings).map_err(|why| settings_err(&file, why))?;
    set_identity_hook(&mut settings, start.as_deref()).map_err(|why| settings_err(&file, why))?;

    let folder = target.parent().unwrap_or(&dir);
    fs::create_dir_all(folder).map_err(|err| settings_err(folder, err.to_string()))?;
    let mut text = serde_json::to_string_pretty(&settings)
        .map_err(|err| settings_err(&file, err.to_string()))?;
    text.push('\n');
    // Written beside the file, then renamed over it, so a session never
    // reads half a file. The new file keeps the old one's permissions.
    let partial = folder.join(".settings.local.json.osti-partial");
    fs::write(&partial, text).map_err(|err| settings_err(&partial, err.to_string()))?;
    if let Ok(meta) = fs::metadata(&target) {
        fs::set_permissions(&partial, meta.permissions())
            .map_err(|err| settings_err(&partial, err.to_string()))?;
    }
    fs::rename(&partial, &target).map_err(|err| settings_err(&target, err.to_string()))?;
    Ok(file)
}

/// The tools the guard's hook matches: the two that run a shell command.
pub const MATCHER: &str = "Bash|Monitor";

/// The deny rules the install writes, so a session's own file tools cannot
/// change the settings that hold the hook, or the marker. Claude Code
/// checks every built-in tool that edits a file, the Write tool included,
/// against `Edit` rules; a `Write(path)` rule is accepted but never
/// matches. A leading `/` anchors a rule in the local settings at the
/// session's working folder, the worktree. Nothing wider: a session may
/// still edit the rest of `.claude`, such as `.claude/commands`.
pub const DENY_RULES: &[&str] = &[
    "Edit(/.claude/settings.local.json)",
    "Edit(/.claude/ostinato-session)",
];

/// Puts the guard's `PreToolUse` hook on Bash and Monitor into `settings`, replacing an
/// older guard hook and leaving every other hook, and the order of every
/// key, alone.
fn add_hook(settings: &mut Json, command: &str) -> Result<(), String> {
    let Json::Object(root) = settings else {
        return Err("does not hold a JSON object; left as it is".to_owned());
    };
    let Some(Json::Object(hooks)) = entry(root, "hooks", || Json::Object(Vec::new())) else {
        return Err("has a hooks that is not a JSON object; left as it is".to_owned());
    };
    let Some(Json::Array(pre)) = entry(hooks, "PreToolUse", || Json::Array(Vec::new())) else {
        return Err("has a hooks.PreToolUse that is not a list; left as it is".to_owned());
    };

    // Drop old guard hooks, and any entry left with none.
    for item in pre.iter_mut() {
        if let Some(Json::Array(list)) = item.get_mut("hooks") {
            list.retain(|hook| !is_guard_hook(hook));
        }
    }
    pre.retain(|item| !matches!(item.get("hooks"), Some(Json::Array(list)) if list.is_empty()));
    let text = |value: &str| Json::String(value.to_owned());
    pre.push(Json::Object(vec![
        ("matcher".to_owned(), text(MATCHER)),
        (
            "hooks".to_owned(),
            Json::Array(vec![Json::Object(vec![
                ("type".to_owned(), text("command")),
                ("command".to_owned(), text(command)),
            ])]),
        ),
    ]));
    Ok(())
}

/// Adds each of [`DENY_RULES`] that `settings` does not already hold to
/// the end of `permissions.deny`, leaving every other rule, and the order
/// of every key, alone.
fn add_deny_rules(settings: &mut Json) -> Result<(), String> {
    let Json::Object(root) = settings else {
        return Err("does not hold a JSON object; left as it is".to_owned());
    };
    let Some(Json::Object(permissions)) = entry(root, "permissions", || Json::Object(Vec::new()))
    else {
        return Err("has a permissions that is not a JSON object; left as it is".to_owned());
    };
    let Some(Json::Array(deny)) = entry(permissions, "deny", || Json::Array(Vec::new())) else {
        return Err("has a permissions.deny that is not a list; left as it is".to_owned());
    };
    for rule in DENY_RULES {
        if !deny.iter().any(|have| have.as_str() == Some(rule)) {
            deny.push(Json::String((*rule).to_owned()));
        }
    }
    Ok(())
}

fn is_guard_hook(hook: &Json) -> bool {
    hook.get("command")
        .and_then(Json::as_str)
        .is_some_and(|c| c.ends_with(SUFFIX))
}

/// Puts the identity's `SessionStart` hook, `command`, into `settings`,
/// replacing one from an earlier install; with `None`, only removes such a
/// hook. An entry left with no hooks by that removal goes too; one that had
/// none to begin with stays. Every other hook, and the order of every key,
/// is left alone. A settings file with no `SessionStart` list gains one
/// only when there is a hook to add. The hook carries a `timeout` longer
/// than osti's own wait for the Keychain.
fn set_identity_hook(settings: &mut Json, command: Option<&str>) -> Result<(), String> {
    let Json::Object(root) = settings else {
        return Err("does not hold a JSON object; left as it is".to_owned());
    };
    let Some(Json::Object(hooks)) = entry(root, "hooks", || Json::Object(Vec::new())) else {
        return Err("has a hooks that is not a JSON object; left as it is".to_owned());
    };
    if command.is_none() && !hooks.iter().any(|(key, _)| key == "SessionStart") {
        return Ok(());
    }
    let Some(Json::Array(start)) = entry(hooks, "SessionStart", || Json::Array(Vec::new())) else {
        return Err("has a hooks.SessionStart that is not a list; left as it is".to_owned());
    };
    start.retain_mut(|item| match item.get_mut("hooks") {
        Some(Json::Array(list)) => {
            let before = list.len();
            list.retain(|hook| !is_identity_hook(hook));
            list.len() == before || !list.is_empty()
        }
        _ => true,
    });
    if let Some(command) = command {
        let text = |value: &str| Json::String(value.to_owned());
        start.push(Json::Object(vec![(
            "hooks".to_owned(),
            Json::Array(vec![Json::Object(vec![
                ("type".to_owned(), text("command")),
                ("command".to_owned(), text(command)),
                ("timeout".to_owned(), Json::Number(HOOK_TIMEOUT_SECS.into())),
            ])]),
        )]));
    }
    Ok(())
}

fn is_identity_hook(hook: &Json) -> bool {
    hook.get("command")
        .and_then(Json::as_str)
        .is_some_and(|c| c.ends_with(HOOK_TAIL))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A settings value from `json!`, whose keys `serde_json` sorts, so
    /// two built the same way compare equal.
    fn j(value: serde_json::Value) -> Json {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn quotes_the_path_for_sh() {
        assert_eq!(
            hook_command(Path::new("/a b/it's/osti")),
            r"'/a b/it'\''s/osti' guard || exit 2"
        );
    }

    #[test]
    fn adds_once_and_keeps_other_hooks() {
        let mut settings = j(json!({
            "model": "opus",
            "hooks": {
                "PreToolUse": [
                    { "matcher": "Bash", "hooks": [{ "type": "command", "command": "other" }] },
                    { "matcher": "Bash", "hooks": [{ "type": "command", "command": "'/old/osti' guard || exit 2" }] }
                ],
                "Stop": [{ "hooks": [{ "type": "command", "command": "bye" }] }]
            }
        }));
        add_hook(&mut settings, "'/new/osti' guard || exit 2").unwrap();
        add_hook(&mut settings, "'/new/osti' guard || exit 2").unwrap();
        // Compared as serde_json values, which do not mind key order.
        assert_eq!(
            serde_json::to_value(&settings).unwrap(),
            json!({
                "model": "opus",
                "hooks": {
                    "PreToolUse": [
                        { "matcher": "Bash", "hooks": [{ "type": "command", "command": "other" }] },
                        { "matcher": "Bash|Monitor", "hooks": [{ "type": "command", "command": "'/new/osti' guard || exit 2" }] }
                    ],
                    "Stop": [{ "hooks": [{ "type": "command", "command": "bye" }] }]
                }
            })
        );
    }

    #[test]
    fn deny_rules_are_added_once_and_keep_the_others() {
        let mut settings = j(json!({
            "permissions": {
                "allow": ["Bash(ls)"],
                "deny": ["Read(./.env)", "Edit(/.claude/ostinato-session)"]
            }
        }));
        add_deny_rules(&mut settings).unwrap();
        add_deny_rules(&mut settings).unwrap();
        assert_eq!(
            serde_json::to_value(&settings).unwrap(),
            json!({
                "permissions": {
                    "allow": ["Bash(ls)"],
                    "deny": [
                        "Read(./.env)",
                        "Edit(/.claude/ostinato-session)",
                        "Edit(/.claude/settings.local.json)"
                    ]
                }
            })
        );
        let mut bare = j(json!({}));
        add_deny_rules(&mut bare).unwrap();
        assert_eq!(
            serde_json::to_value(&bare).unwrap(),
            json!({ "permissions": { "deny": DENY_RULES } })
        );
        // Only the two files, nothing wider: the rest of .claude, such as
        // .claude/commands, stays editable.
        assert_eq!(
            DENY_RULES,
            [
                "Edit(/.claude/settings.local.json)",
                "Edit(/.claude/ostinato-session)"
            ]
        );
        for bad in [
            json!([]),
            json!({ "permissions": [] }),
            json!({ "permissions": { "deny": {} } }),
            json!({ "permissions": { "deny": "Edit(x)" } }),
        ] {
            let mut settings = j(bad.clone());
            assert!(add_deny_rules(&mut settings).is_err(), "{bad}");
            assert_eq!(settings, j(bad));
        }
    }

    #[test]
    fn leaves_odd_shapes_alone() {
        for bad in [
            json!([]),
            json!({ "hooks": [] }),
            json!({ "hooks": { "PreToolUse": {} } }),
        ] {
            let mut settings = j(bad.clone());
            assert!(
                add_hook(&mut settings, "x guard || exit 2").is_err(),
                "{bad}"
            );
            assert_eq!(settings, j(bad));
        }
    }

    #[test]
    fn identity_hook_replaces_its_own_and_leaves_odd_shapes_alone() {
        let tail = |cmd: &str| format!("{cmd}{HOOK_TAIL}");
        let mut settings = j(json!({
            "hooks": { "SessionStart": [
                { "hooks": [{ "type": "command", "command": "other" }] },
                { "matcher": "resume", "hooks": [] },
                { "hooks": [{ "type": "command", "command": tail("old") }] }
            ] }
        }));
        set_identity_hook(&mut settings, Some(&tail("new"))).unwrap();
        set_identity_hook(&mut settings, Some(&tail("new"))).unwrap();
        // The entry the user wrote with no hooks stays; the one the old
        // identity hook left empty goes.
        assert_eq!(
            serde_json::to_value(&settings).unwrap(),
            json!({ "hooks": { "SessionStart": [
                { "hooks": [{ "type": "command", "command": "other" }] },
                { "matcher": "resume", "hooks": [] },
                { "hooks": [{ "type": "command", "command": tail("new"), "timeout": HOOK_TIMEOUT_SECS }] }
            ] } })
        );
        // Removing it leaves the user's entries alone.
        set_identity_hook(&mut settings, None).unwrap();
        assert_eq!(
            serde_json::to_value(&settings).unwrap(),
            json!({ "hooks": { "SessionStart": [
                { "hooks": [{ "type": "command", "command": "other" }] },
                { "matcher": "resume", "hooks": [] }
            ] } })
        );
        const { assert!(HOOK_TIMEOUT_SECS > crate::identity::CHECK_WAIT.as_secs()) };
        // With no agent account, a file with no SessionStart gains none.
        let mut bare = j(json!({ "hooks": {} }));
        set_identity_hook(&mut bare, None).unwrap();
        assert_eq!(bare, j(json!({ "hooks": {} })));

        let bad = json!({ "hooks": { "SessionStart": {} } });
        let mut settings = j(bad.clone());
        assert!(set_identity_hook(&mut settings, Some(&tail("x"))).is_err());
        assert!(set_identity_hook(&mut settings, None).is_err());
        assert_eq!(settings, j(bad));
    }
}
