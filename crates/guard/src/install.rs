//! `osti guard install`: writes the guard hook, the agent's identity hook
//! and Claude Code's sandbox into a worktree's `.claude/settings.local.json`,
//! which a background session started in that worktree reads
//! (docs/guards.md, step 1).

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use crate::identity::{Agent, HOOK_TAIL, HOOK_TIMEOUT_SECS, shell_quote};
use crate::json::{Json, entry};
use crate::sandbox::{
    Checkout, WEB_TOOLS, add_sandbox, checkout, file_tool_deny_rules, git_edit_rules,
};
use crate::{GuardError, MARKER};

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
    let file = worktree.join(LOCAL_SETTINGS);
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
    // Both hooks, the deny rules, the hooks switch and the sandbox are put
    // in place before anything is written, so a file of an odd shape is
    // left as it is.
    let start = match agent {
        Agent::Account(identity) => Some(identity.hook_command(osti)),
        Agent::None => None,
    };
    // The error names the file at fault, once.
    let checkout = checkout(worktree).map_err(|err| settings_err(&err.path, err.why))?;
    add_hook(&mut settings, &hook_command(osti)).map_err(|why| settings_err(&file, why))?;
    add_permissions(&mut settings, &checkout).map_err(|why| settings_err(&file, why))?;
    keep_hooks_on(&mut settings).map_err(|why| settings_err(&file, why))?;
    set_identity_hook(&mut settings, start.as_deref()).map_err(|why| settings_err(&file, why))?;
    add_sandbox(&mut settings, &checkout).map_err(|why| settings_err(&file, why))?;

    // The exclude goes first, so a session never starts in a worktree
    // whose settings are in place but whose outbox or marker would show to
    // git.
    let git_dir = match &checkout {
        Checkout::NoRepository => None,
        Checkout::Plain(_) => Some(worktree.join(".git")),
        Checkout::Linked { common, .. } => Some(common.clone()),
    };
    if let Some(git_dir) = git_dir {
        exclude_from_git(&git_dir.join("info/exclude"))
            .map_err(|(path, why)| settings_err(&path, why))?;
    }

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

/// The line the install adds to the repository's git exclude, so a
/// session's outbox (`ostinato_record::OUTBOX`, docs/record-format.md)
/// never shows as a file to commit. crates/cli/tests/guard.rs checks the
/// outbox sits in this folder, so the two cannot drift apart.
pub const OUTBOX_EXCLUDE: &str = ".ostinato/";

/// The lines the install adds to the repository's git exclude: the outbox
/// folder, and the session marker, so `git add -A` in a repository that
/// does not ignore it cannot commit the marker.
const EXCLUDED: [&str; 2] = [OUTBOX_EXCLUDE, MARKER];

/// Adds each of [`EXCLUDED`] to the exclude file at `exclude` unless a line
/// already says it, keeping what the file held. A file that is a symbolic
/// link or not a plain file is left alone and fails the install.
fn exclude_from_git(exclude: &Path) -> Result<(), (PathBuf, String)> {
    let fail = |why: String| (exclude.to_path_buf(), why);
    let mut text = match fs::symlink_metadata(exclude) {
        Ok(meta) if !meta.is_file() => {
            return Err(fail(
                "is a symbolic link or not a plain file; left as it is".to_owned(),
            ));
        }
        Ok(_) => fs::read_to_string(exclude).map_err(|err| fail(err.to_string()))?,
        Err(err) if err.kind() == ErrorKind::NotFound => String::new(),
        Err(err) => return Err(fail(err.to_string())),
    };
    let missing: Vec<&str> = EXCLUDED
        .into_iter()
        .filter(|wanted| !text.lines().any(|line| line.trim() == *wanted))
        .collect();
    if missing.is_empty() {
        return Ok(());
    }
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    for line in missing {
        text.push_str(line);
        text.push('\n');
    }
    let Some(info) = exclude.parent() else {
        return Err(fail("has no folder".to_owned()));
    };
    fs::create_dir_all(info).map_err(|err| (info.to_path_buf(), err.to_string()))?;
    // Written beside the file, then renamed over it, as the settings are,
    // so git never reads half a file.
    let partial = info.join(".exclude.osti-partial");
    fs::write(&partial, text).map_err(|err| (partial.clone(), err.to_string()))?;
    fs::rename(&partial, exclude).map_err(|err| fail(err.to_string()))
}

/// The tools the guard's hook matches: the two that run a shell command.
pub const MATCHER: &str = "Bash|Monitor";

/// The worktree's local settings file, relative to the worktree: the file
/// the install writes.
pub const LOCAL_SETTINGS: &str = ".claude/settings.local.json";

/// The worktree's shared project settings file, relative to the worktree.
/// It can turn every hook off, so it is protected too.
pub const PROJECT_SETTINGS: &str = ".claude/settings.json";

/// The files the install's deny rules protect, relative to the worktree:
/// the settings that hold the hook, the marker, and the project settings
/// that could turn the hook off. Nothing wider: a session may still edit
/// the rest of `.claude`, such as `.claude/commands`.
pub const PROTECTED: [&str; 3] = [LOCAL_SETTINGS, MARKER, PROJECT_SETTINGS];

/// The deny rules the install writes: one `Edit` rule per [`PROTECTED`]
/// file, so a session's own file tools cannot change them, then the
/// sandbox's `Read` rules, so the file tools, which run outside the
/// sandbox, cannot read the owner's credentials either; then one for each
/// of [`WEB_TOOLS`], which reach any host whatever the sandbox's host
/// list says. Claude Code checks
/// every built-in tool that edits a file, the Write tool included, against
/// `Edit` rules; a `Write(path)` rule is accepted but never matches. A
/// leading `/` anchors a rule in the local settings at the session's
/// working folder, the worktree.
pub fn deny_rules() -> impl Iterator<Item = String> {
    edit_deny_rules()
        .chain(file_tool_deny_rules())
        .chain(WEB_TOOLS.iter().map(|tool| (*tool).to_owned()))
}

/// The `Edit` rules of [`deny_rules`], one per [`PROTECTED`] file.
pub fn edit_deny_rules() -> impl Iterator<Item = String> {
    PROTECTED.iter().map(|path| format!("Edit(/{path})"))
}

/// The settings key that turns every hook off, the guard's included.
const DISABLE_ALL_HOOKS: &str = "disableAllHooks";

/// Puts the guard's `PreToolUse` hook on Bash and Monitor into `settings`,
/// replacing an older guard hook and leaving every other hook, and the
/// order of every key, alone.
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

/// The permissions key that makes the Write, Edit and `NotebookEdit` tools
/// refuse paths outside the session's working folders, whatever the
/// permission mode. A `true` in any settings file applies, so no other file
/// can lift it.
pub const BLOCK_WRITES_OUTSIDE: &str = "blockWritesOutsideWorkingDirectories";

/// Adds each of [`deny_rules`], then each of the [`git_edit_rules`] for
/// `checkout`, whatever kind of checkout it is, that `settings` does not
/// already hold to the end of `permissions.deny`, and sets
/// [`BLOCK_WRITES_OUTSIDE`] to true, leaving every other rule, and the
/// order of every key, alone.
fn add_permissions(settings: &mut Json, checkout: &Checkout) -> Result<(), String> {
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
    for rule in deny_rules().chain(git_edit_rules(checkout)) {
        if !deny.iter().any(|have| have.as_str() == Some(rule.as_str())) {
            deny.push(Json::String(rule));
        }
    }
    if let Some(value) = entry(permissions, BLOCK_WRITES_OUTSIDE, || Json::Bool(true)) {
        *value = Json::Bool(true);
    }
    Ok(())
}

/// Sets `disableAllHooks` to false in `settings`, replacing any value it
/// held and leaving the order of every key alone. Claude Code takes the
/// local settings' value over the project settings', so a `true` in
/// `.claude/settings.json` does not turn the guard off.
fn keep_hooks_on(settings: &mut Json) -> Result<(), String> {
    let Json::Object(root) = settings else {
        return Err("does not hold a JSON object; left as it is".to_owned());
    };
    if let Some(value) = entry(root, DISABLE_ALL_HOOKS, || Json::Bool(false)) {
        *value = Json::Bool(false);
    }
    Ok(())
}

pub(crate) fn is_guard_hook(hook: &Json) -> bool {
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
    use crate::sandbox::Existing;
    use serde_json::json;

    /// A settings value from `json!`, whose keys `serde_json` sorts, so
    /// two built the same way compare equal.
    fn j(value: serde_json::Value) -> Json {
        serde_json::from_value(value).unwrap()
    }

    /// The `Edit` rules for a plain checkout's git files, and a folder's
    /// with no repository yet.
    const PLAIN_GIT_RULES: [&str; 15] = [
        "Edit(/.git/config)",
        "Edit(/.git/config.worktree)",
        "Edit(/.git/hooks/**)",
        "Edit(/.git/commondir)",
        "Edit(/.git/worktrees/*/commondir)",
        "Edit(/.git/worktrees/*/gitdir)",
        "Edit(/.git/worktrees/*/config.worktree)",
        "Edit(/.git/modules/*/config)",
        "Edit(/.git/modules/*/config.worktree)",
        "Edit(/.git/modules/*/hooks/**)",
        "Edit(/.git/modules/*/commondir)",
        "Edit(/.git/worktrees/*/modules/*/config)",
        "Edit(/.git/worktrees/*/modules/*/config.worktree)",
        "Edit(/.git/worktrees/*/modules/*/hooks/**)",
        "Edit(/.git/worktrees/*/modules/*/commondir)",
    ];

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
        add_permissions(&mut settings, &Checkout::NoRepository).unwrap();
        add_permissions(&mut settings, &Checkout::NoRepository).unwrap();
        let mut want = vec![
            "Read(./.env)".to_owned(),
            "Edit(/.claude/ostinato-session)".to_owned(),
            "Edit(/.claude/settings.local.json)".to_owned(),
            "Edit(/.claude/settings.json)".to_owned(),
        ];
        want.extend(file_tool_deny_rules());
        want.extend(["WebFetch".to_owned(), "WebSearch".to_owned()]);
        want.extend(PLAIN_GIT_RULES.map(str::to_owned));
        assert_eq!(
            serde_json::to_value(&settings).unwrap(),
            json!({ "permissions": {
                "allow": ["Bash(ls)"],
                "deny": want,
                "blockWritesOutsideWorkingDirectories": true
            } })
        );
        let mut bare = j(json!({}));
        add_permissions(&mut bare, &Checkout::NoRepository).unwrap();
        let mut want: Vec<String> = deny_rules().collect();
        want.extend(PLAIN_GIT_RULES.map(str::to_owned));
        assert_eq!(
            serde_json::to_value(&bare).unwrap(),
            json!({ "permissions": {
                "deny": want,
                "blockWritesOutsideWorkingDirectories": true
            } })
        );
        // Only the three files, nothing wider: the rest of .claude, such as
        // .claude/commands, stays editable. The rules are built from the
        // marker the guard reads and the file the install writes.
        assert_eq!(
            edit_deny_rules().collect::<Vec<_>>(),
            [
                "Edit(/.claude/settings.local.json)",
                "Edit(/.claude/ostinato-session)",
                "Edit(/.claude/settings.json)"
            ]
        );
        assert_eq!(
            deny_rules().collect::<Vec<_>>(),
            edit_deny_rules()
                .chain(file_tool_deny_rules())
                .chain(["WebFetch".to_owned(), "WebSearch".to_owned()])
                .collect::<Vec<_>>()
        );
        assert_eq!(MARKER, ".claude/ostinato-session");
        assert_eq!(PROTECTED, [LOCAL_SETTINGS, MARKER, ".claude/settings.json"]);
        for bad in [
            json!([]),
            json!({ "permissions": [] }),
            json!({ "permissions": { "deny": {} } }),
            json!({ "permissions": { "deny": "Edit(x)" } }),
        ] {
            let mut settings = j(bad.clone());
            assert!(
                add_permissions(&mut settings, &Checkout::NoRepository).is_err(),
                "{bad}"
            );
            assert_eq!(settings, j(bad));
        }
    }

    #[test]
    fn writes_outside_the_worktree_are_blocked_whatever_the_file_held() {
        for have in ["false", "null", r#""no""#, "true"] {
            let mut settings: Json = serde_json::from_str(&format!(
                r#"{{"permissions":{{"blockWritesOutsideWorkingDirectories":{have},"deny":[]}}}}"#
            ))
            .unwrap();
            add_permissions(&mut settings, &Checkout::NoRepository).unwrap();
            let value = serde_json::to_value(&settings).unwrap();
            assert_eq!(
                value["permissions"][BLOCK_WRITES_OUTSIDE],
                json!(true),
                "{have}"
            );
            // Set where it stands, before the deny list.
            let text = serde_json::to_string(&settings).unwrap();
            assert!(
                text.starts_with(
                    r#"{"permissions":{"blockWritesOutsideWorkingDirectories":true,"deny":["#
                ),
                "{text}"
            );
        }
    }

    #[test]
    fn a_linked_worktree_also_denies_the_file_tools_its_git_files() {
        let checkout = Checkout::Linked {
            admin: PathBuf::from("/repo/.git/worktrees/wt"),
            common: PathBuf::from("/repo/.git"),
            existing: Existing {
                admin_folders: vec!["other".to_owned()],
                modules: vec!["modules/s".to_owned()],
            },
            own_modules: vec!["modules/o".to_owned()],
        };
        let mut settings = j(json!({}));
        add_permissions(&mut settings, &checkout).unwrap();
        add_permissions(&mut settings, &checkout).unwrap();
        let mut want: Vec<String> = deny_rules().collect();
        // A single leading slash anchors a permission rule at the working
        // folder, so absolute paths take two.
        want.extend(
            [
                "Edit(/.git)",
                "Edit(//repo/.git/worktrees/wt/commondir)",
                "Edit(//repo/.git/worktrees/wt/gitdir)",
                "Edit(//repo/.git/worktrees/wt/config.worktree)",
                "Edit(//repo/.git/worktrees/wt/modules/*/config)",
                "Edit(//repo/.git/worktrees/wt/modules/*/config.worktree)",
                "Edit(//repo/.git/worktrees/wt/modules/*/hooks/**)",
                "Edit(//repo/.git/worktrees/wt/modules/*/commondir)",
                "Edit(//repo/.git/worktrees/wt/modules/o/config)",
                "Edit(//repo/.git/worktrees/wt/modules/o/config.worktree)",
                "Edit(//repo/.git/worktrees/wt/modules/o/hooks/**)",
                "Edit(//repo/.git/worktrees/wt/modules/o/commondir)",
                "Edit(//repo/.git/config)",
                "Edit(//repo/.git/config.worktree)",
                "Edit(//repo/.git/hooks/**)",
                "Edit(//repo/.git/commondir)",
                "Edit(//repo/.git/worktrees/*/commondir)",
                "Edit(//repo/.git/worktrees/*/gitdir)",
                "Edit(//repo/.git/worktrees/*/config.worktree)",
                "Edit(//repo/.git/worktrees/other/commondir)",
                "Edit(//repo/.git/worktrees/other/gitdir)",
                "Edit(//repo/.git/worktrees/other/config.worktree)",
                "Edit(//repo/.git/modules/*/config)",
                "Edit(//repo/.git/modules/*/config.worktree)",
                "Edit(//repo/.git/modules/*/hooks/**)",
                "Edit(//repo/.git/modules/*/commondir)",
                "Edit(//repo/.git/worktrees/*/modules/*/config)",
                "Edit(//repo/.git/worktrees/*/modules/*/config.worktree)",
                "Edit(//repo/.git/worktrees/*/modules/*/hooks/**)",
                "Edit(//repo/.git/worktrees/*/modules/*/commondir)",
                "Edit(//repo/.git/modules/s/config)",
                "Edit(//repo/.git/modules/s/config.worktree)",
                "Edit(//repo/.git/modules/s/hooks/**)",
                "Edit(//repo/.git/modules/s/commondir)",
            ]
            .map(str::to_owned),
        );
        assert_eq!(
            serde_json::to_value(&settings).unwrap()["permissions"]["deny"],
            json!(want)
        );
        // A plain checkout with no linked worktrees, and a folder with no
        // repository yet: the same files, relative to the worktree.
        let plain = Checkout::Plain(Existing::default());
        for checkout in [plain, Checkout::NoRepository] {
            let mut settings = j(json!({}));
            add_permissions(&mut settings, &checkout).unwrap();
            let mut want: Vec<String> = deny_rules().collect();
            want.extend(PLAIN_GIT_RULES.map(str::to_owned));
            assert_eq!(
                serde_json::to_value(&settings).unwrap()["permissions"]["deny"],
                json!(want),
                "{checkout:?}"
            );
        }
    }

    #[test]
    fn a_fault_in_the_checkout_fails_the_install_with_its_own_path() {
        // The text itself is checked in sandbox.rs and end to end in the
        // CLI tests; here only that the install passes it through as it is.
        let dir = crate::sandbox::tests::scratch("install-commondir");
        let admin = dir.join("admin");
        std::fs::create_dir_all(&admin).unwrap();
        std::fs::write(dir.join(".git"), "gitdir: ./admin\n").unwrap();
        std::fs::write(admin.join("commondir"), "../nowhere\n").unwrap();
        let want = checkout(&dir).unwrap_err();
        assert_eq!(want.path, admin.join("commondir"));
        let err = install(&dir, Path::new("/osti"), &Agent::None).unwrap_err();
        assert!(
            matches!(&err, GuardError::Settings { path, why } if *path == want.path && *why == want.why),
            "{err}"
        );
        assert!(!dir.join(LOCAL_SETTINGS).exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn hooks_stay_on_in_place_and_odd_shapes_are_left_alone() {
        // A true is turned false where it stands, keeping every other key
        // and their order.
        let mut settings: Json =
            serde_json::from_str(r#"{"model":"opus","disableAllHooks":true,"z":1}"#).unwrap();
        keep_hooks_on(&mut settings).unwrap();
        keep_hooks_on(&mut settings).unwrap();
        assert_eq!(
            serde_json::to_string(&settings).unwrap(),
            r#"{"model":"opus","disableAllHooks":false,"z":1}"#
        );
        // Any other value is replaced too, and a file without the key gains
        // it at the end.
        for have in [r#""yes""#, "null", "{}"] {
            let mut settings: Json =
                serde_json::from_str(&format!(r#"{{"disableAllHooks":{have}}}"#)).unwrap();
            keep_hooks_on(&mut settings).unwrap();
            assert_eq!(
                serde_json::to_string(&settings).unwrap(),
                r#"{"disableAllHooks":false}"#,
                "{have}"
            );
        }
        let mut bare: Json = serde_json::from_str(r#"{"model":"opus"}"#).unwrap();
        keep_hooks_on(&mut bare).unwrap();
        assert_eq!(
            serde_json::to_string(&bare).unwrap(),
            r#"{"model":"opus","disableAllHooks":false}"#
        );
        let bad = json!([]);
        let mut settings = j(bad.clone());
        assert!(keep_hooks_on(&mut settings).is_err());
        assert_eq!(settings, j(bad));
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
