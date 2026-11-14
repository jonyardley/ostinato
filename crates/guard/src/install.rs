//! `osti guard install`: writes the guard hook into a worktree's
//! `.claude/settings.local.json`, which a background session started in that
//! worktree reads (docs/guards.md, step 1).

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use crate::GuardError;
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

/// Quotes `text` for sh as one word.
fn shell_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// Writes the hook into `worktree`'s local settings, keeping everything
/// else in the file, and returns the file.
pub fn install(worktree: &Path, osti: &Path) -> Result<PathBuf, GuardError> {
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
    add_hook(&mut settings, &hook_command(osti)).map_err(|why| settings_err(&file, why))?;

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

/// Puts the guard's `PreToolUse` hook on Bash into `settings`, replacing an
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
        ("matcher".to_owned(), text("Bash")),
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

fn is_guard_hook(hook: &Json) -> bool {
    hook.get("command")
        .and_then(Json::as_str)
        .is_some_and(|c| c.ends_with(SUFFIX))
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
                        { "matcher": "Bash", "hooks": [{ "type": "command", "command": "'/new/osti' guard || exit 2" }] }
                    ],
                    "Stop": [{ "hooks": [{ "type": "command", "command": "bye" }] }]
                }
            })
        );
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
}
