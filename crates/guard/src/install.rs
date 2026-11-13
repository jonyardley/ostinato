//! `osti guard install`: writes the guard hook into a worktree's
//! `.claude/settings.local.json`, which a background session started in that
//! worktree reads (docs/guards.md, step 1).

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use crate::GuardError;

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
        Ok(text) => serde_json::from_str::<Value>(&text).map_err(|err| {
            settings_err(&file, format!("is not valid JSON ({err}); left as it is"))
        })?,
        Err(err) if err.kind() == ErrorKind::NotFound => json!({}),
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
/// older guard hook and leaving every other hook alone.
fn add_hook(settings: &mut Value, command: &str) -> Result<(), String> {
    let root = settings
        .as_object_mut()
        .ok_or("does not hold a JSON object; left as it is")?;
    let hooks = object_at(root, "hooks")?;
    let pre = hooks
        .entry("PreToolUse")
        .or_insert_with(|| Value::Array(Vec::new()))
        .as_array_mut()
        .ok_or("has a hooks.PreToolUse that is not a list; left as it is")?;

    // Drop old guard hooks, and any entry left with none.
    for entry in pre.iter_mut() {
        if let Some(list) = entry.get_mut("hooks").and_then(Value::as_array_mut) {
            list.retain(|hook| !is_guard_hook(hook));
        }
    }
    pre.retain(|entry| {
        entry
            .get("hooks")
            .and_then(Value::as_array)
            .is_none_or(|list| !list.is_empty())
    });
    pre.push(json!({
        "matcher": "Bash",
        "hooks": [{ "type": "command", "command": command }],
    }));
    Ok(())
}

fn object_at<'a>(
    map: &'a mut Map<String, Value>,
    key: &str,
) -> Result<&'a mut Map<String, Value>, String> {
    map.entry(key)
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or_else(|| format!("has a {key} that is not a JSON object; left as it is"))
}

fn is_guard_hook(hook: &Value) -> bool {
    hook.get("command")
        .and_then(Value::as_str)
        .is_some_and(|c| c.ends_with(SUFFIX))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_the_path_for_sh() {
        assert_eq!(
            hook_command(Path::new("/a b/it's/osti")),
            r"'/a b/it'\''s/osti' guard || exit 2"
        );
    }

    #[test]
    fn adds_once_and_keeps_other_hooks() {
        let mut settings = json!({
            "model": "opus",
            "hooks": {
                "PreToolUse": [
                    { "matcher": "Bash", "hooks": [{ "type": "command", "command": "other" }] },
                    { "matcher": "Bash", "hooks": [{ "type": "command", "command": "'/old/osti' guard || exit 2" }] }
                ],
                "Stop": [{ "hooks": [{ "type": "command", "command": "bye" }] }]
            }
        });
        add_hook(&mut settings, "'/new/osti' guard || exit 2").unwrap();
        add_hook(&mut settings, "'/new/osti' guard || exit 2").unwrap();
        assert_eq!(
            settings,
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
            let mut settings = bad.clone();
            assert!(
                add_hook(&mut settings, "x guard || exit 2").is_err(),
                "{bad}"
            );
            assert_eq!(settings, bad);
        }
    }
}
