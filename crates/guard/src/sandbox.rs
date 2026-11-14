//! The sandbox block `osti guard install` writes into a worktree's local
//! settings: Claude Code's own sandbox, which runs every Bash and Monitor
//! command under macOS Seatbelt, so an unattended session cannot read the
//! owner's GitHub login, SSH keys or Keychain (docs/guards.md, "The
//! sandbox"; issue #18).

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
pub const CREDENTIALS: [(&str, bool); 10] = [
    ("~/.config/gh", true),
    ("~/.ssh", true),
    ("~/Library/Keychains", true),
    ("~/.aws", true),
    ("~/.gnupg", true),
    ("~/.docker", true),
    ("~/.netrc", false),
    ("~/.git-credentials", false),
    ("~/.claude.json", false),
    ("~/.claude/settings.json", false),
];

/// Folders outside the worktree that cargo writes to while it builds and
/// while `cargo deny` fetches its advisories.
pub const ALLOW_WRITE: [&str; 3] = ["~/.cargo/advisory-dbs", "~/.cargo/registry", "~/.cargo/git"];

/// The hosts a sandboxed command may reach: GitHub, for gh, git and the
/// advisory database, and the crates and Rust hosts, for cargo.
pub const ALLOWED_DOMAINS: [&str; 6] = [
    "github.com",
    "api.github.com",
    "crates.io",
    "index.crates.io",
    "static.crates.io",
    "static.rust-lang.org",
];

/// The sandbox paths of the files the install protects, relative to the
/// worktree: a leading `./` anchors a sandbox path in the local settings
/// at the session's working folder.
pub fn deny_write() -> impl Iterator<Item = String> {
    crate::install::PROTECTED
        .iter()
        .map(|path| format!("./{path}"))
}

/// The `Read` deny rules for [`CREDENTIALS`], so the built-in Read tool,
/// and Grep and Glob, which Claude Code checks against `Read` rules,
/// cannot read them either: a folder gets one rule for itself and one for
/// what it holds, a file one rule.
pub fn read_deny_rules() -> impl Iterator<Item = String> {
    CREDENTIALS.iter().flat_map(|(path, folder)| {
        let mut rules = vec![format!("Read({path})")];
        if *folder {
            rules.push(format!("Read({path}/**)"));
        }
        rules
    })
}

/// Puts the sandbox block into `settings`: each of [`SWITCHES`] and the
/// strict allowlist set to its value, and each list entry added where the
/// list lacks it, keeping every entry a project added and the order of
/// every key. The shape is checked first, so a block of an odd shape
/// leaves `settings` as it was.
pub fn add_sandbox(settings: &mut Json) -> Result<(), String> {
    check_shape(settings)?;
    let Json::Object(root) = settings else {
        return Err("does not hold a JSON object; left as it is".to_owned());
    };
    let Some(Json::Object(sandbox)) = entry(root, "sandbox", || Json::Object(Vec::new())) else {
        return Err("has a sandbox that is not a JSON object; left as it is".to_owned());
    };
    for (key, value) in SWITCHES {
        if let Some(have) = entry(sandbox, key, || Json::Bool(value)) {
            *have = Json::Bool(value);
        }
    }
    let Some(Json::Object(filesystem)) = entry(sandbox, "filesystem", || Json::Object(Vec::new()))
    else {
        return Err("has a sandbox.filesystem that is not a JSON object; left as it is".to_owned());
    };
    add_all(
        filesystem,
        "denyRead",
        CREDENTIALS.iter().map(|(path, _)| (*path).to_owned()),
    );
    add_all(
        filesystem,
        "allowWrite",
        ALLOW_WRITE.iter().map(|path| (*path).to_owned()),
    );
    add_all(filesystem, "denyWrite", deny_write());
    let Some(Json::Object(network)) = entry(sandbox, "network", || Json::Object(Vec::new())) else {
        return Err("has a sandbox.network that is not a JSON object; left as it is".to_owned());
    };
    add_all(
        network,
        "allowedDomains",
        ALLOWED_DOMAINS.iter().map(|host| (*host).to_owned()),
    );
    if let Some(have) = entry(network, STRICT_ALLOWLIST, || Json::Bool(true)) {
        *have = Json::Bool(true);
    }
    Ok(())
}

/// Adds each of `wanted` that the list at `key` does not hold to its end,
/// making the list when there is none. [`check_shape`] has already
/// refused a value at `key` that is not a list.
fn add_all(object: &mut Vec<(String, Json)>, key: &str, wanted: impl Iterator<Item = String>) {
    if let Some(Json::Array(list)) = entry(object, key, || Json::Array(Vec::new())) {
        for item in wanted {
            if !list.iter().any(|have| have.as_str() == Some(item.as_str())) {
                list.push(Json::String(item));
            }
        }
    }
}

/// Refuses a sandbox block whose parts are not what Claude Code reads:
/// `sandbox`, `sandbox.filesystem` and `sandbox.network` must be objects,
/// and the lists the install adds to must be lists. A part that is not
/// there is fine; the switches are replaced whatever they hold.
fn check_shape(settings: &Json) -> Result<(), String> {
    let Json::Object(_) = settings else {
        return Err("does not hold a JSON object; left as it is".to_owned());
    };
    let Some(sandbox) = settings.get("sandbox") else {
        return Ok(());
    };
    let Json::Object(_) = sandbox else {
        return Err("has a sandbox that is not a JSON object; left as it is".to_owned());
    };
    for (part, lists) in [
        ("filesystem", &["denyRead", "allowWrite", "denyWrite"][..]),
        ("network", &["allowedDomains"][..]),
    ] {
        let Some(value) = sandbox.get(part) else {
            continue;
        };
        let Json::Object(_) = value else {
            return Err(format!(
                "has a sandbox.{part} that is not a JSON object; left as it is"
            ));
        };
        for list in lists {
            if let Some(have) = value.get(list)
                && !matches!(have, Json::Array(_))
            {
                return Err(format!(
                    "has a sandbox.{part}.{list} that is not a list; left as it is"
                ));
            }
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
        add_sandbox(&mut settings).unwrap();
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
                        "~/.gnupg", "~/.docker", "~/.netrc", "~/.git-credentials",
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
                        "static.crates.io", "static.rust-lang.org"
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
        add_sandbox(&mut settings).unwrap();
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
        add_sandbox(&mut settings).unwrap();
        let once = settings.clone();
        add_sandbox(&mut settings).unwrap();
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
        add_sandbox(&mut settings).unwrap();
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
            assert!(add_sandbox(&mut settings).is_err(), "{bad}");
            assert_eq!(settings, j(bad));
        }
    }

    #[test]
    fn read_rules_cover_each_credential_and_a_folders_contents() {
        let rules: Vec<String> = read_deny_rules().collect();
        assert!(rules.contains(&"Read(~/.ssh)".to_owned()));
        assert!(rules.contains(&"Read(~/.ssh/**)".to_owned()));
        assert!(rules.contains(&"Read(~/.config/gh/**)".to_owned()));
        assert!(rules.contains(&"Read(~/Library/Keychains/**)".to_owned()));
        assert!(rules.contains(&"Read(~/.netrc)".to_owned()));
        assert!(!rules.contains(&"Read(~/.netrc/**)".to_owned()));
        let folders = CREDENTIALS.iter().filter(|(_, folder)| *folder).count();
        assert_eq!(rules.len(), CREDENTIALS.len() + folders);
        // Grep and Glob rules are accepted but never match, so none is
        // written.
        assert!(rules.iter().all(|rule| rule.starts_with("Read(~/")));
    }
}
