//! The sandbox block `osti guard install` writes into a worktree's local
//! settings: Claude Code's own sandbox, which runs every Bash and Monitor
//! command under macOS Seatbelt, so an unattended session cannot read the
//! owner's GitHub login, SSH keys or Keychain (docs/guards.md, "The
//! sandbox"; issue #18).

use std::path::{Path, PathBuf};

use crate::json::{Json, entry};

/// The sandbox's switches, set to these values by every install, whatever
/// the file held. `allowUnsandboxedCommands: false` makes Claude Code
/// ignore a command's request to run outside the sandbox;
/// `enableWeakerNetworkIsolation` lets gh check GitHub's TLS certificate,
/// which it cannot do under the full network isolation on macOS.
pub const SWITCHES: [(&str, bool); 5] = [
    ("enabled", true),
    ("failIfUnavailable", true),
    ("autoAllowBashIfSandboxed", true),
    ("allowUnsandboxedCommands", false),
    ("enableWeakerNetworkIsolation", true),
];

/// The network switch, set to true by every install. Claude Code reads it
/// only from user settings, managed settings or `--settings`, so in the
/// local settings it does nothing until a loop passes the same value at
/// launch; it is written so the block says what the loop must enforce.
pub const STRICT_ALLOWLIST: &str = "strictAllowlist";

/// The owner's credentials a sandboxed command may not read, and whether
/// each is a folder. Each also gets `Read` deny rules, since the built-in
/// file tools run outside the sandbox. `~/.claude` as a whole cannot be
/// denied: the session's env file lives under it.
pub const CREDENTIALS: [(&str, bool); 15] = [
    ("~/.config/gh", true),
    ("~/.ssh", true),
    ("~/Library/Keychains", true),
    ("~/.aws", true),
    ("~/.gnupg", true),
    ("~/.docker", true),
    ("~/.kube", true),
    ("~/.config/gcloud", true),
    ("~/.netrc", false),
    ("~/.git-credentials", false),
    ("~/.config/git/credentials", false),
    ("~/.cargo/credentials.toml", false),
    ("~/.cargo/credentials", false),
    ("~/.claude.json", false),
    ("~/.claude/settings.json", false),
];

/// Folders outside the worktree that cargo writes to while it builds and
/// while `cargo deny` fetches its advisories.
pub const ALLOW_WRITE: [&str; 3] = ["~/.cargo/advisory-dbs", "~/.cargo/registry", "~/.cargo/git"];

/// The hosts a sandboxed command may reach: GitHub, for gh, git and the
/// advisory database, and the crates hosts, for cargo. Not rustup's: a
/// sandboxed command may not write `~/.rustup`, whose toolchains run
/// outside the sandbox too, so the pinned toolchain is installed
/// beforehand.
pub const ALLOWED_DOMAINS: [&str; 5] = [
    "github.com",
    "api.github.com",
    "crates.io",
    "index.crates.io",
    "static.crates.io",
];

/// The folder of every session's env file, which holds the agent's token
/// and is run before each shell command, so the file tools may not change
/// it (docs/guards.md, "Why the token is written down").
pub const SESSION_ENV: &str = "~/.claude/session-env";

/// The files in a linked worktree's admin folder (`<common git
/// dir>/worktrees/<name>`) that say where the repository is and what config
/// git reads there. A sandboxed command that rewrote one could point git
/// at a config holding `core.fsmonitor`, which the owner's next git
/// command in the worktree runs outside the sandbox. The rest of the
/// admin folder (HEAD, the index, logs) stays writable, or commits fail.
pub const ADMIN_FILES: [&str; 3] = ["commondir", "gitdir", "config.worktree"];

/// The admin folder of the linked git worktree at `worktree`, read from its
/// `.git` file (`gitdir: <path>`, relative to the worktree when not
/// absolute) and resolved to its real path, since the sandbox matches real
/// paths. `None` when `.git` is no file: a plain checkout, whose `.git`
/// folder must stay writable for commits, or no repository at all.
///
/// # Errors
///
/// A message when `.git` is a file that cannot be read, does not name a
/// folder, or names one that is not there: a silent skip would leave the
/// files open.
pub fn worktree_admin(worktree: &Path) -> Result<Option<PathBuf>, String> {
    let dot_git = worktree.join(".git");
    match std::fs::symlink_metadata(&dot_git) {
        Ok(meta) if meta.is_file() => {}
        _ => return Ok(None),
    }
    let text = std::fs::read_to_string(&dot_git)
        .map_err(|err| format!("could not read {}: {err}", dot_git.display()))?;
    let named = text
        .lines()
        .next()
        .and_then(|line| line.strip_prefix("gitdir:"))
        .map(str::trim)
        .filter(|path| !path.is_empty())
        .ok_or_else(|| {
            format!(
                "{} is a file that does not start with a gitdir: line, so the \
                 worktree's git files could not be protected",
                dot_git.display()
            )
        })?;
    let admin = worktree.join(named);
    let real = std::fs::canonicalize(&admin).map_err(|err| {
        format!(
            "{} names {}, which could not be found ({err}), so the worktree's \
             git files could not be protected",
            dot_git.display(),
            admin.display()
        )
    })?;
    if !real.is_dir() {
        return Err(format!(
            "{} names {}, which is not a folder, so the worktree's git files \
             could not be protected",
            dot_git.display(),
            real.display()
        ));
    }
    Ok(Some(real))
}

/// The sandbox paths a sandboxed command may not write: the files the
/// install protects, relative to the worktree (a leading `./` anchors a
/// sandbox path in the local settings at the session's working folder);
/// then, in a linked worktree whose admin folder is `admin`, its `.git`
/// file and the [`ADMIN_FILES`] there, by absolute path (a leading `/` is
/// the root of the disk in a sandbox path).
pub fn deny_write(admin: Option<&Path>) -> impl Iterator<Item = String> {
    let protected = crate::install::PROTECTED
        .iter()
        .map(|path| format!("./{path}"));
    let linked = admin.into_iter().flat_map(|admin| {
        std::iter::once("./.git".to_owned()).chain(
            ADMIN_FILES
                .iter()
                .map(move |file| admin.join(file).to_string_lossy().into_owned()),
        )
    });
    protected.chain(linked)
}

/// The `Edit` deny rules matching the linked worktree entries of
/// [`deny_write`], for the file tools, which run outside the sandbox: the
/// worktree's `.git` file (a leading `/` anchors a permission rule at the
/// session's working folder) and the [`ADMIN_FILES`] in `admin` by
/// absolute path (`//` in a permission rule). None outside a linked
/// worktree.
pub fn git_edit_rules(admin: Option<&Path>) -> impl Iterator<Item = String> {
    admin.into_iter().flat_map(|admin| {
        std::iter::once("Edit(/.git)".to_owned()).chain(
            ADMIN_FILES
                .iter()
                .map(move |file| format!("Edit(/{})", admin.join(file).to_string_lossy())),
        )
    })
}

/// The deny rules for the file tools, which run outside the sandbox: a
/// `Read` rule for each of [`CREDENTIALS`], and for a folder a second one
/// for what it holds, so Read, and Grep and Glob, which Claude Code checks
/// against `Read` rules, cannot read them; then an `Edit` rule keeping the
/// file tools off every session's env file.
pub fn file_tool_deny_rules() -> impl Iterator<Item = String> {
    CREDENTIALS
        .iter()
        .flat_map(|(path, folder)| {
            let mut rules = vec![format!("Read({path})")];
            if *folder {
                rules.push(format!("Read({path}/**)"));
            }
            rules
        })
        .chain(std::iter::once(format!("Edit({SESSION_ENV}/**)")))
}

/// Puts the sandbox block into `settings`: each of [`SWITCHES`] and the
/// strict allowlist set to its value, and each list entry added where the
/// list lacks it, keeping every entry a project added and the order of
/// every key. `admin` is the worktree's admin folder when it is a linked
/// git worktree ([`worktree_admin`]). The work is done on a copy, so a
/// block of an odd shape leaves `settings` as it was.
pub fn add_sandbox(settings: &mut Json, admin: Option<&Path>) -> Result<(), String> {
    let mut copy = settings.clone();
    fill(&mut copy, admin)?;
    *settings = copy;
    Ok(())
}

/// [`add_sandbox`]'s work, which may stop part way.
fn fill(settings: &mut Json, admin: Option<&Path>) -> Result<(), String> {
    let Json::Object(root) = settings else {
        return Err("does not hold a JSON object; left as it is".to_owned());
    };
    let sandbox = object(root, "sandbox", "sandbox")?;
    for (key, value) in SWITCHES {
        if let Some(have) = entry(sandbox, key, || Json::Bool(value)) {
            *have = Json::Bool(value);
        }
    }
    let filesystem = object(sandbox, "filesystem", "sandbox.filesystem")?;
    let paths = CREDENTIALS.iter().map(|(path, _)| (*path).to_owned());
    add_all(filesystem, "denyRead", "sandbox.filesystem", paths)?;
    let paths = ALLOW_WRITE.iter().map(|path| (*path).to_owned());
    add_all(filesystem, "allowWrite", "sandbox.filesystem", paths)?;
    add_all(
        filesystem,
        "denyWrite",
        "sandbox.filesystem",
        deny_write(admin),
    )?;
    let network = object(sandbox, "network", "sandbox.network")?;
    let hosts = ALLOWED_DOMAINS.iter().map(|host| (*host).to_owned());
    add_all(network, "allowedDomains", "sandbox.network", hosts)?;
    if let Some(have) = entry(network, STRICT_ALLOWLIST, || Json::Bool(true)) {
        *have = Json::Bool(true);
    }
    Ok(())
}

/// The object at `key`, made empty when there is none; `name` is its full
/// name, for the refusal when it is something else.
fn object<'a>(
    entries: &'a mut Vec<(String, Json)>,
    key: &str,
    name: &str,
) -> Result<&'a mut Vec<(String, Json)>, String> {
    match entry(entries, key, || Json::Object(Vec::new())) {
        Some(Json::Object(inner)) => Ok(inner),
        _ => Err(format!(
            "has a {name} that is not a JSON object; left as it is"
        )),
    }
}

/// Adds each of `wanted` that the list at `key` in the object named
/// `parent` does not hold to its end, making the list when there is none.
fn add_all(
    object: &mut Vec<(String, Json)>,
    key: &str,
    parent: &str,
    wanted: impl Iterator<Item = String>,
) -> Result<(), String> {
    let Some(Json::Array(list)) = entry(object, key, || Json::Array(Vec::new())) else {
        return Err(format!(
            "has a {parent}.{key} that is not a list; left as it is"
        ));
    };
    for item in wanted {
        if !list.iter().any(|have| have.as_str() == Some(item.as_str())) {
            list.push(Json::String(item));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn j(value: serde_json::Value) -> Json {
        serde_json::from_value(value).unwrap()
    }

    fn sandbox_of(settings: &Json) -> serde_json::Value {
        serde_json::to_value(settings).unwrap()["sandbox"].clone()
    }

    #[test]
    fn writes_every_setting_into_an_empty_file() {
        let mut settings = j(json!({}));
        add_sandbox(&mut settings, None).unwrap();
        assert_eq!(
            sandbox_of(&settings),
            json!({
                "enabled": true,
                "failIfUnavailable": true,
                "autoAllowBashIfSandboxed": true,
                "allowUnsandboxedCommands": false,
                "enableWeakerNetworkIsolation": true,
                "filesystem": {
                    "denyRead": [
                        "~/.config/gh", "~/.ssh", "~/Library/Keychains", "~/.aws",
                        "~/.gnupg", "~/.docker", "~/.kube", "~/.config/gcloud",
                        "~/.netrc", "~/.git-credentials", "~/.config/git/credentials",
                        "~/.cargo/credentials.toml", "~/.cargo/credentials",
                        "~/.claude.json", "~/.claude/settings.json"
                    ],
                    "allowWrite": ["~/.cargo/advisory-dbs", "~/.cargo/registry", "~/.cargo/git"],
                    "denyWrite": [
                        "./.claude/settings.local.json",
                        "./.claude/ostinato-session",
                        "./.claude/settings.json"
                    ]
                },
                "network": {
                    "allowedDomains": [
                        "github.com", "api.github.com", "crates.io", "index.crates.io",
                        "static.crates.io"
                    ],
                    "strictAllowlist": true
                }
            })
        );
        // No command may run outside the sandbox: the install writes no
        // excludedCommands.
        assert!(sandbox_of(&settings).get("excludedCommands").is_none());
    }

    #[test]
    fn switches_are_set_every_time_whatever_they_held() {
        let mut settings = j(json!({ "sandbox": {
            "enabled": false,
            "failIfUnavailable": "no",
            "autoAllowBashIfSandboxed": null,
            "allowUnsandboxedCommands": true,
            "enableWeakerNetworkIsolation": false,
            "network": { "strictAllowlist": false }
        } }));
        add_sandbox(&mut settings, None).unwrap();
        let sandbox = sandbox_of(&settings);
        for (key, value) in SWITCHES {
            assert_eq!(sandbox[key], value, "{key}");
        }
        assert_eq!(sandbox["network"]["strictAllowlist"], true);
    }

    #[test]
    fn keeps_a_projects_entries_and_adds_none_twice() {
        let mut settings = j(json!({ "sandbox": {
            "excludedCommands": ["docker *"],
            "filesystem": {
                "denyRead": ["~/secrets", "~/.ssh"],
                "allowWrite": ["~/Library/Developer/Xcode/DerivedData"],
                "allowRead": ["."]
            },
            "network": {
                "allowedDomains": ["dl.google.com", "github.com"],
                "allowMachLookup": ["com.apple.CoreSimulator.CoreSimulatorService"]
            }
        } }));
        add_sandbox(&mut settings, None).unwrap();
        let once = settings.clone();
        add_sandbox(&mut settings, None).unwrap();
        assert_eq!(settings, once);
        let sandbox = sandbox_of(&settings);
        // A project's own entries stay, first, in their order.
        assert_eq!(sandbox["excludedCommands"], json!(["docker *"]));
        assert_eq!(sandbox["filesystem"]["allowRead"], json!(["."]));
        assert_eq!(
            sandbox["network"]["allowMachLookup"],
            json!(["com.apple.CoreSimulator.CoreSimulatorService"])
        );
        let deny_read = sandbox["filesystem"]["denyRead"].as_array().unwrap();
        assert_eq!(deny_read[0], "~/secrets");
        assert_eq!(deny_read[1], "~/.ssh");
        assert_eq!(deny_read.len(), CREDENTIALS.len() + 1);
        assert_eq!(
            sandbox["filesystem"]["allowWrite"][0],
            "~/Library/Developer/Xcode/DerivedData"
        );
        assert_eq!(
            sandbox["filesystem"]["allowWrite"]
                .as_array()
                .unwrap()
                .len(),
            ALLOW_WRITE.len() + 1
        );
        let domains = sandbox["network"]["allowedDomains"].as_array().unwrap();
        assert_eq!(domains[0], "dl.google.com");
        assert_eq!(domains[1], "github.com");
        assert_eq!(domains.len(), ALLOWED_DOMAINS.len() + 1);
    }

    #[test]
    fn keeps_the_order_of_every_key() {
        let mut settings: Json = serde_json::from_str(
            r#"{"model":"opus","sandbox":{"network":{"allowedDomains":[]},"z":1,"enabled":false}}"#,
        )
        .unwrap();
        add_sandbox(&mut settings, None).unwrap();
        let text = serde_json::to_string(&settings).unwrap();
        assert!(
            text.starts_with(r#"{"model":"opus","sandbox":{"network":{"allowedDomains":["#),
            "{text}"
        );
        assert!(text.contains(r#""z":1,"enabled":true,"#), "{text}");
    }

    #[test]
    fn leaves_a_block_of_an_odd_shape_alone() {
        for bad in [
            json!([]),
            json!({ "sandbox": true }),
            json!({ "sandbox": [] }),
            json!({ "sandbox": { "enabled": false, "filesystem": [] } }),
            json!({ "sandbox": { "network": "github.com" } }),
            json!({ "sandbox": { "filesystem": { "denyRead": "~/.ssh" } } }),
            json!({ "sandbox": { "filesystem": { "allowWrite": {} } } }),
            json!({ "sandbox": { "filesystem": { "denyWrite": null } } }),
            json!({ "sandbox": { "enabled": false, "network": { "allowedDomains": "github.com" } } }),
        ] {
            let mut settings = j(bad.clone());
            assert!(add_sandbox(&mut settings, None).is_err(), "{bad}");
            assert_eq!(settings, j(bad));
        }
    }

    #[test]
    fn read_rules_cover_each_credential_and_a_folders_contents() {
        let rules: Vec<String> = file_tool_deny_rules().collect();
        assert!(rules.contains(&"Read(~/.ssh)".to_owned()));
        assert!(rules.contains(&"Read(~/.ssh/**)".to_owned()));
        assert!(rules.contains(&"Read(~/.config/gh/**)".to_owned()));
        assert!(rules.contains(&"Read(~/Library/Keychains/**)".to_owned()));
        assert!(rules.contains(&"Read(~/.netrc)".to_owned()));
        assert!(!rules.contains(&"Read(~/.netrc/**)".to_owned()));
        assert!(rules.contains(&"Read(~/.cargo/credentials.toml)".to_owned()));
        let folders = CREDENTIALS.iter().filter(|(_, folder)| *folder).count();
        assert_eq!(rules.len(), CREDENTIALS.len() + folders + 1);
        // The file tools may not change any session's env file, which
        // holds the token and runs before each command.
        assert_eq!(rules.last().unwrap(), "Edit(~/.claude/session-env/**)");
        // Grep and Glob rules are accepted but never match, so none is
        // written.
        assert!(
            rules[..rules.len() - 1]
                .iter()
                .all(|rule| rule.starts_with("Read(~/"))
        );
    }

    /// A fresh scratch folder for one test, by its real path.
    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("osti-sandbox-{}-{name}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(&dir).unwrap();
        dir.canonicalize().unwrap()
    }

    fn deny_write_of(settings: &Json) -> Vec<String> {
        sandbox_of(settings)["filesystem"]["denyWrite"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn a_linked_worktree_denies_its_git_file_and_the_admin_files_only() {
        let dir = scratch("linked");
        let admin = dir.join("main/.git/worktrees/wt");
        std::fs::create_dir_all(&admin).unwrap();
        let worktree = dir.join("wt");
        std::fs::create_dir_all(&worktree).unwrap();
        // Relative, as `git worktree add --relative-paths` writes it.
        std::fs::write(worktree.join(".git"), "gitdir: ../main/.git/worktrees/wt\n").unwrap();
        let found = worktree_admin(&worktree).unwrap().unwrap();
        assert_eq!(found, admin);
        let mut settings = j(json!({}));
        add_sandbox(&mut settings, Some(&found)).unwrap();
        add_sandbox(&mut settings, Some(&found)).unwrap();
        let admin_text = admin.to_string_lossy();
        assert_eq!(
            deny_write_of(&settings),
            [
                "./.claude/settings.local.json".to_owned(),
                "./.claude/ostinato-session".to_owned(),
                "./.claude/settings.json".to_owned(),
                "./.git".to_owned(),
                format!("{admin_text}/commondir"),
                format!("{admin_text}/gitdir"),
                format!("{admin_text}/config.worktree"),
            ]
        );
        // Never the admin folder itself, which holds HEAD and the index
        // that a commit writes.
        assert!(!deny_write_of(&settings).contains(&admin_text.into_owned()));
        // An absolute gitdir line is read the same.
        std::fs::write(
            worktree.join(".git"),
            format!("gitdir: {}\n", admin.display()),
        )
        .unwrap();
        assert_eq!(worktree_admin(&worktree).unwrap(), Some(admin));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_plain_checkout_or_no_repository_keeps_git_writable() {
        let dir = scratch("plain");
        assert_eq!(worktree_admin(&dir).unwrap(), None);
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        assert_eq!(worktree_admin(&dir).unwrap(), None);
        let mut settings = j(json!({}));
        add_sandbox(&mut settings, None).unwrap();
        // A `.git` folder must stay writable, or commits fail.
        assert!(!deny_write_of(&settings).iter().any(|p| p.contains(".git")));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_git_file_that_names_nothing_usable_fails() {
        let dir = scratch("bad-git-file");
        for text in [
            "not a gitdir line\n",
            "gitdir:\n",
            "gitdir: ./missing\n",
            "gitdir: ./a-file\n",
        ] {
            std::fs::write(dir.join("a-file"), "").unwrap();
            std::fs::write(dir.join(".git"), text).unwrap();
            let err = worktree_admin(&dir).unwrap_err();
            assert!(err.contains("could not be protected"), "{text}: {err}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn rustups_host_is_not_allowed() {
        // A sandboxed command may not write ~/.rustup, so the host that
        // serves toolchains would only invite a failing download.
        assert!(!ALLOWED_DOMAINS.contains(&"static.rust-lang.org"));
        assert!(!ALLOW_WRITE.iter().any(|path| path.contains("rustup")));
    }
}
