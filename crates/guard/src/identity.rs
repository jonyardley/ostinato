//! The agent's GitHub identity: `osti guard install` adds a `SessionStart`
//! hook that runs `osti guard`, which appends lines to the session's
//! `CLAUDE_ENV_FILE` so that every shell command in the session commits as
//! the agent and holds no GitHub token at all, neither the agent's nor the
//! owner's (docs/guards.md, "The agent's identity"). osti itself pushes,
//! opens the draft and comments as the agent, outside the session (#101).
//!
//! The settings name the Keychain item holding the agent's token, which
//! `osti guard probe` reads outside the session; the hook never reads it.
//! Claude Code cannot stop a session from a `SessionStart` hook, so every
//! failure writes lines that refuse every later command instead, rather
//! than leaving the session to act as the owner.

use std::ffi::OsString;
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use crate::GuardError;

/// Set to `none` at install time to say on purpose that the project has no
/// agent account, so the install adds no identity hook.
pub const AGENT_VAR: &str = "OSTINATO_AGENT";
/// The Keychain service holding the agent's token.
pub const SERVICE_VAR: &str = "OSTINATO_AGENT_KEYCHAIN_SERVICE";
/// The Keychain account holding the agent's token.
pub const ACCOUNT_VAR: &str = "OSTINATO_AGENT_KEYCHAIN_ACCOUNT";
/// The name commits are authored and committed under; the account when
/// unset.
pub const NAME_VAR: &str = "OSTINATO_AGENT_NAME";
/// The email commits are authored and committed under.
pub const EMAIL_VAR: &str = "OSTINATO_AGENT_EMAIL";
/// The Keychain program `osti guard probe` reads the token with, by full
/// path; `/usr/bin/security` when unset. The tests name a stand-in here, so
/// no test reads the real Keychain.
pub const SECURITY_VAR: &str = "OSTINATO_GUARD_SECURITY";

/// The Keychain program on macOS.
const SECURITY: &str = "/usr/bin/security";

/// What `GH_TOKEN` holds in a session: not a token, so gh fails on it
/// rather than falling back to the owner's own login.
pub const NO_TOKEN: &str = "osti-agent-token-missing";

/// The comment every identity hook command ends with, so a reinstall can
/// find the old one, wherever osti lived then, and replace it.
pub const HOOK_TAIL: &str = " # osti guard agent identity";

/// The folder, beside the env file, that `GH_CONFIG_DIR` names: empty, so
/// gh reads no login of the owner's and no config of its own. gh reads its
/// config folder even with `GH_TOKEN` set, and the sandbox refuses the
/// owner's `~/.config/gh`.
pub const GH_CONFIG: &str = "osti-gh-config";

/// The `timeout`, in seconds, on the `SessionStart` hook the install
/// writes.
pub const HOOK_TIMEOUT_SECS: u64 = 30;

/// The shell variable, never exported, holding the first `GIT_CONFIG_*`
/// slot the identity lines use: the count the launcher passed in, so the
/// launcher's own slots survive.
const SLOT: &str = "osti_guard_slot";

/// Where the agent's token lives and who its commits are from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    service: String,
    account: String,
    name: String,
    email: String,
    security: PathBuf,
}

/// What the install was told about the agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Agent {
    /// Sessions act as this agent account.
    Account(Identity),
    /// The project has no agent account, said on purpose with
    /// `OSTINATO_AGENT=none`.
    None,
}

impl Agent {
    /// Reads the agent settings with `get`, which returns a variable's
    /// value (the process's environment, outside the tests).
    ///
    /// # Errors
    ///
    /// [`GuardError::Identity`] when no settings are given and
    /// `OSTINATO_AGENT` is not `none`, when some are missing, when `none` is
    /// given alongside them, or when a value is not usable.
    pub fn from_env(get: impl Fn(&str) -> Option<OsString>) -> Result<Self, GuardError> {
        let text = |var: &str| -> Result<Option<String>, GuardError> {
            match get(var).filter(|v| !v.is_empty()) {
                None => Ok(None),
                Some(value) => value
                    .into_string()
                    .map(Some)
                    .map_err(|_| GuardError::Identity(format!("{var} is not valid UTF-8 text"))),
            }
        };
        let agent = text(AGENT_VAR)?;
        let service = text(SERVICE_VAR)?;
        let account = text(ACCOUNT_VAR)?;
        let name = text(NAME_VAR)?;
        let email = text(EMAIL_VAR)?;
        let given: Vec<&str> = [
            (SERVICE_VAR, &service),
            (ACCOUNT_VAR, &account),
            (NAME_VAR, &name),
            (EMAIL_VAR, &email),
        ]
        .iter()
        .filter(|(_, value)| value.is_some())
        .map(|(var, _)| *var)
        .collect();
        match agent.as_deref() {
            Some("none") if given.is_empty() => return Ok(Self::None),
            Some("none") => {
                return Err(GuardError::Identity(format!(
                    "{AGENT_VAR}=none says the project has no agent account, but \
                     {} is set too. Unset one or the other.",
                    given.join(", ")
                )));
            }
            Some(other) => {
                return Err(GuardError::Identity(format!(
                    "{AGENT_VAR} may only be none, not {other:?}"
                )));
            }
            None => {}
        }
        let (Some(service), Some(account), Some(email)) = (service, account, email) else {
            let missing: Vec<&str> = [SERVICE_VAR, ACCOUNT_VAR, EMAIL_VAR]
                .into_iter()
                .filter(|var| !given.contains(var))
                .collect();
            return Err(GuardError::Identity(format!(
                "no agent GitHub identity given: set {} (and {NAME_VAR} if the \
                 commit name is not the account), or set {AGENT_VAR}=none if \
                 this project has no agent account and its sessions may act \
                 as you (docs/loop.md in the Ostinato repository, First run)",
                missing.join(", ")
            )));
        };
        let name = name.unwrap_or_else(|| account.clone());
        let security = text(SECURITY_VAR)?.map_or_else(|| PathBuf::from(SECURITY), PathBuf::from);
        for (var, value) in [
            (SERVICE_VAR, &service),
            (ACCOUNT_VAR, &account),
            (NAME_VAR, &name),
            (EMAIL_VAR, &email),
        ] {
            if value.chars().any(char::is_control) {
                return Err(GuardError::Identity(format!(
                    "{var} holds a line break or another control character"
                )));
            }
        }
        if !email.contains('@') {
            return Err(GuardError::Identity(format!(
                "{EMAIL_VAR} {email:?} is not an email address"
            )));
        }
        if !security.is_absolute() || security.to_string_lossy().chars().any(char::is_control) {
            return Err(GuardError::Identity(format!(
                "{SECURITY_VAR} must be a full path, not {}",
                security.display()
            )));
        }
        Ok(Self::Account(Identity {
            service,
            account,
            name,
            email,
            security,
        }))
    }
}

impl Identity {
    /// The agent's account.
    #[must_use]
    pub fn account(&self) -> &str {
        &self.account
    }

    /// The Keychain service and account holding the agent's token.
    #[must_use]
    pub fn keychain(&self) -> (&str, &str) {
        (&self.service, &self.account)
    }

    /// The Keychain program, by full path.
    #[must_use]
    pub fn security(&self) -> &Path {
        &self.security
    }

    /// The `SessionStart` hook command for the osti at `osti`: every
    /// setting set in front of `osti guard`, `OSTINATO_AGENT` pinned empty,
    /// so nothing the launcher left in the environment changes them; and,
    /// when osti fails or cannot run, a fallback that writes the refusing
    /// lines itself.
    #[must_use]
    pub fn hook_command(&self, osti: &Path) -> String {
        let fallback: Vec<String> = refusing_lines("osti failed or could not run at session start")
            .iter()
            .map(|line| shell_quote(line))
            .collect();
        format!(
            "{AGENT_VAR}= {SERVICE_VAR}={} {ACCOUNT_VAR}={} {NAME_VAR}={} {EMAIL_VAR}={} \
             {SECURITY_VAR}={} {} guard || {{ printf '%s\\n' {} >> \"$CLAUDE_ENV_FILE\"; \
             exit 2; }}{HOOK_TAIL}",
            shell_quote(&self.service),
            shell_quote(&self.account),
            shell_quote(&self.name),
            shell_quote(&self.email),
            shell_quote(&self.security.to_string_lossy()),
            shell_quote(&osti.to_string_lossy()),
            fallback.join(" "),
        )
    }

    /// The line that ends a whole identity block, naming where the agent's
    /// token lives, so a repeat start can tell the block is there. It holds
    /// no token, and differs from the line that ended a block holding one, so
    /// a resumed session whose file holds such a block gets this one after
    /// it.
    fn done_line(&self) -> String {
        format!(
            "# osti guard: the agent's identity is in place, with no token (service {}, account {})",
            self.service, self.account
        )
    }

    /// The lines after the safe ones: the commit names and the line that
    /// ends the block. None holds a token.
    fn rest_lines(&self) -> Vec<String> {
        vec![
            format!("export GIT_AUTHOR_NAME={}", shell_quote(&self.name)),
            format!("export GIT_COMMITTER_NAME={}", shell_quote(&self.name)),
            format!("export GIT_AUTHOR_EMAIL={}", shell_quote(&self.email)),
            format!("export GIT_COMMITTER_EMAIL={}", shell_quote(&self.email)),
            self.done_line(),
        ]
    }
}

/// The lines that keep every GitHub token out of the session: the
/// placeholder token; the other token variables gh reads
/// ([`INHERITED_TOKENS`]) unset; gh's config folder pointed at the empty
/// `gh_config`, so gh never reads the owner's login; an empty credential
/// helper, which clears every
/// helper before it (macOS's own `osxkeychain` among them); git's SSH
/// turned off, so the owner's SSH key is never used; and GitHub's SSH
/// addresses rewritten to HTTPS, so a remote given that way still fetches
/// what anyone may read. The helper
/// goes in the slot after any the launcher passed in `GIT_CONFIG_COUNT`,
/// which is checked to be a plain number before any arithmetic (a leading
/// zero, which sh reads as octal and git does not, counts as none), and
/// the slot is
/// kept in a shell variable, so reading the file twice in one shell, or a
/// second copy of these lines, reuses it. Every line is valid sh and zsh.
fn safe_lines(gh_config: &Path, inherited: &[OsString]) -> Vec<String> {
    let mut unset: Vec<&str> = INHERITED_TOKENS.to_vec();
    for name in inherited.iter().filter_map(|name| name.to_str()) {
        if is_token_name(name) && is_shell_name(name) && !unset.contains(&name) {
            unset.push(name);
        }
    }
    vec![
        "# osti guard: the agent's GitHub identity (docs/guards.md)".to_owned(),
        format!("export GH_TOKEN={NO_TOKEN}"),
        format!("unset {}", unset.join(" ")),
        format!(
            "export GH_CONFIG_DIR={}",
            shell_quote(&gh_config.to_string_lossy())
        ),
        format!("{SLOT}=${{{SLOT}:-${{GIT_CONFIG_COUNT:-0}}}}"),
        format!("case ${SLOT} in ''|0?*|*[!0-9]*) {SLOT}=0 ;; esac"),
        format!(
            "export \"GIT_CONFIG_KEY_${SLOT}=credential.helper\" \"GIT_CONFIG_VALUE_${SLOT}=\""
        ),
        format!("export GIT_CONFIG_COUNT=$(({SLOT} + 1))"),
        format!(
            "export GIT_SSH_COMMAND={}",
            shell_quote(&format!("echo {} >&2; false", shell_quote(NO_SSH)))
        ),
        insteadof_line(1, "git@github.com:"),
        insteadof_line(2, "ssh://git@github.com/"),
        format!("unset \"GIT_CONFIG_KEY_$(({SLOT} + 3))\" \"GIT_CONFIG_VALUE_$(({SLOT} + 3))\""),
        format!("export GIT_CONFIG_COUNT=$(({SLOT} + 3))"),
    ]
}

/// The variables a session must not inherit besides [`INHERITED_TOKENS`]:
/// any whose name holds `TOKEN` or `GITHUB`, or has `PAT` as one of its
/// `_` separated words (so `PATH` is kept), in any case. `GH_TOKEN`, which
/// the identity lines set to the placeholder, and the tokens Claude Code
/// itself signs in with are kept.
#[must_use]
pub fn is_token_name(name: &str) -> bool {
    const KEEP: [&str; 3] = [
        "GH_TOKEN",
        "CLAUDE_CODE_OAUTH_TOKEN",
        "ANTHROPIC_AUTH_TOKEN",
    ];
    let upper = name.to_ascii_uppercase();
    !KEEP.contains(&name)
        && (upper.contains("TOKEN")
            || upper.contains("GITHUB")
            || upper.split('_').any(|word| word == "PAT"))
}

/// Whether `name` is a name sh can unset.
fn is_shell_name(name: &str) -> bool {
    name.bytes().next().is_some_and(|b| !b.is_ascii_digit())
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// The env files under `session_env`, each session's folder of them,
/// that export a `GH_TOKEN` other than [`NO_TOKEN`]: ones an older osti
/// wrote, holding the agent's real token, which a session could read. A
/// folder that is not there holds none; links are not followed.
#[must_use]
pub fn tokens_in_session_envs(session_env: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut folders = vec![session_env.to_path_buf()];
    while let Some(folder) = folders.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        for path in entries.flatten().map(|entry| entry.path()) {
            match std::fs::symlink_metadata(&path) {
                Ok(meta) if meta.is_dir() => folders.push(path),
                Ok(meta) if meta.is_file() && exports_a_token(&path) => found.push(path),
                _ => {}
            }
        }
    }
    found.sort();
    found
}

/// Whether the file at `path` exports a `GH_TOKEN` other than [`NO_TOKEN`].
fn exports_a_token(path: &Path) -> bool {
    std::fs::read(path).is_ok_and(|bytes| {
        String::from_utf8_lossy(&bytes).lines().any(|line| {
            line.trim_start()
                .strip_prefix("export GH_TOKEN=")
                .is_some_and(|value| value.trim().trim_matches(['\'', '"']) != NO_TOKEN)
        })
    })
}

/// Token variables gh reads besides `GH_TOKEN` that the launcher may have
/// left in the environment: `GITHUB_TOKEN`, which gh uses for github.com
/// when `GH_TOKEN` is unset, and the two it uses for an enterprise host.
/// The safe lines unset them, so no command reaches a token of the
/// owner's that way.
const INHERITED_TOKENS: [&str; 3] = [
    "GITHUB_TOKEN",
    "GH_ENTERPRISE_TOKEN",
    "GITHUB_ENTERPRISE_TOKEN",
];

/// What git says when a session tries SSH, which would sign in with the
/// owner's SSH key.
const NO_SSH: &str = "osti guard: git over SSH is off in this Ostinato session, since it \
                      would sign in with the owner key. Use an HTTPS remote.";

/// The line putting a rewrite of the GitHub address `from` to HTTPS in the
/// slot `offset` after the launcher's, so a remote or a URL given that way
/// reaches GitHub over HTTPS, with no credential.
fn insteadof_line(offset: u8, from: &str) -> String {
    format!(
        "export \"GIT_CONFIG_KEY_$(({SLOT} + {offset}))=url.https://github.com/.insteadOf\" \
         \"GIT_CONFIG_VALUE_$(({SLOT} + {offset}))={from}\""
    )
}

/// The lines that refuse every later shell command, saying `why`, for a
/// session that could not be given the agent's identity.
fn refusing_lines(why: &str) -> Vec<String> {
    vec![
        "# osti guard: no agent GitHub identity, so every command is refused".to_owned(),
        format!("export GH_TOKEN={NO_TOKEN}"),
        format!(
            "echo {} >&2; exit 2",
            shell_quote(&format!(
                "osti guard: this session has no agent GitHub identity ({why}), \
                 so every command is refused. Fix the cause, then start a new \
                 session."
            ))
        ),
    ]
}

/// Quotes `text` for sh as one word.
pub fn shell_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// Answers a `SessionStart` event: reads the settings the hook command
/// sets with `get`, makes the empty gh config folder beside the file
/// `CLAUDE_ENV_FILE` names, and appends to that file the safe lines, then
/// the commit names. `inherited` names the variables the session was
/// started with, of which every [`is_token_name`] one is unset. It never
/// reads the Keychain, so no token is written.
/// On any failure after the env file is known, the refusing lines go there
/// instead. A repeat start (resume, clear, compaction) whose env file
/// already holds a whole identity block writes nothing.
///
/// # Errors
///
/// [`GuardError::Identity`] for any failure, which osti shows as Claude
/// Code's start-up notice.
pub fn session_start(
    get: impl Fn(&str) -> Option<OsString>,
    inherited: &[OsString],
) -> Result<(), GuardError> {
    let env_file = get("CLAUDE_ENV_FILE")
        .filter(|f| !f.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| {
            GuardError::Identity(
                "Claude Code gave this start-up hook no CLAUDE_ENV_FILE, so the \
                 session could not be given the agent's GitHub identity and may \
                 act as you"
                    .to_owned(),
            )
        })?;
    let write = |lines: &[String]| {
        append(&env_file, lines).map_err(|err| {
            GuardError::Identity(format!(
                "could not write {}: {err}; the session may act as you",
                env_file.display()
            ))
        })
    };
    let refuse = |why: String| {
        write(&refusing_lines(&why))?;
        Err(GuardError::Identity(format!(
            "{why}; every command in this session is refused"
        )))
    };
    let identity = match Agent::from_env(&get) {
        Ok(Agent::Account(identity)) => identity,
        Ok(Agent::None) => return refuse(format!("{AGENT_VAR}=none is set on the start-up hook")),
        Err(err) => return refuse(err.to_string()),
    };
    if holds_line(&env_file, &identity.done_line()) {
        return Ok(());
    }
    let gh_config = match gh_config_folder(&env_file) {
        Ok(folder) => folder,
        Err(why) => return refuse(why),
    };
    let mut lines = safe_lines(&gh_config, inherited);
    lines.extend(identity.rest_lines());
    write(&lines)
}

/// Makes the empty folder `GH_CONFIG_DIR` names, beside `env_file`,
/// readable by its owner alone, and returns its full path. One already
/// there is used as it is, if it is a folder and not a link.
fn gh_config_folder(env_file: &Path) -> Result<PathBuf, String> {
    let full = std::path::absolute(env_file)
        .map_err(|err| format!("could not find {}: {err}", env_file.display()))?;
    let folder = full.parent().unwrap_or(&full).join(GH_CONFIG);
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&folder)
        .map_err(|err| format!("could not make {}: {err}", folder.display()))?;
    match std::fs::symlink_metadata(&folder) {
        Ok(meta) if meta.is_dir() => Ok(folder),
        Ok(_) => Err(format!(
            "{} is a link or not a folder, so gh's config folder could not be set",
            folder.display()
        )),
        Err(err) => Err(format!("could not check {}: {err}", folder.display())),
    }
}

/// Whether `file` holds `line` as a whole line. A file that cannot be read
/// holds nothing.
fn holds_line(file: &Path, line: &str) -> bool {
    std::fs::read(file).is_ok_and(|bytes| {
        bytes
            .split(|b| *b == b'\n')
            .any(|have| have == line.as_bytes())
    })
}

/// Appends `lines` to `file` in one write. A file made here is readable by
/// its owner alone.
fn append(file: &Path, lines: &[String]) -> std::io::Result<()> {
    let mut text = lines.join("\n");
    text.push('\n');
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(file)?
        .write_all(text.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> + use<> {
        let map: HashMap<String, OsString> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), OsString::from(v)))
            .collect();
        move |key| map.get(key).cloned()
    }

    const FULL: &[(&str, &str)] = &[
        (SERVICE_VAR, "svc"),
        (ACCOUNT_VAR, "bot"),
        (EMAIL_VAR, "1+bot@users.noreply.github.com"),
    ];

    /// A fresh scratch folder for one test.
    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("osti-identity-{}-{name}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A stand-in Keychain program in `dir` running `body`.
    fn stand_in(dir: &Path, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join("security");
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[test]
    fn reads_the_settings_and_names_the_account_by_default() {
        let Agent::Account(identity) = Agent::from_env(env(FULL)).unwrap() else {
            panic!("no identity");
        };
        assert_eq!(identity.account(), "bot");
        assert_eq!(identity.name, "bot");
        assert_eq!(identity.security, PathBuf::from(SECURITY));
    }

    #[test]
    fn none_on_purpose_and_nothing_else() {
        assert_eq!(
            Agent::from_env(env(&[(AGENT_VAR, "none")])).unwrap(),
            Agent::None
        );
        let mut both = FULL.to_vec();
        both.push((AGENT_VAR, "none"));
        assert!(Agent::from_env(env(&both)).is_err());
        assert!(Agent::from_env(env(&[(AGENT_VAR, "yes")])).is_err());
    }

    #[test]
    fn refuses_missing_or_odd_settings() {
        let err = Agent::from_env(env(&[])).unwrap_err().to_string();
        assert!(
            err.contains(SERVICE_VAR) && err.contains(AGENT_VAR),
            "{err}"
        );
        let err = Agent::from_env(env(&[(SERVICE_VAR, "svc")]))
            .unwrap_err()
            .to_string();
        assert!(
            err.contains(ACCOUNT_VAR) && !err.contains(&format!("set {SERVICE_VAR}")),
            "{err}"
        );
        for (var, value) in [
            (EMAIL_VAR, "no-at-sign"),
            (NAME_VAR, "two\nlines"),
            (SERVICE_VAR, "a\u{7}b"),
            (SECURITY_VAR, "security"),
        ] {
            let mut pairs = FULL.to_vec();
            pairs.retain(|(k, _)| *k != var);
            pairs.push((var, value));
            assert!(Agent::from_env(env(&pairs)).is_err(), "{var}={value:?}");
        }
    }

    #[test]
    fn the_hook_quotes_every_setting_and_ends_with_its_tail() {
        let pairs = [
            (SERVICE_VAR, "it's"),
            (ACCOUNT_VAR, "bot"),
            (NAME_VAR, "A Bot"),
            (EMAIL_VAR, "b@x"),
        ];
        let Agent::Account(identity) = Agent::from_env(env(&pairs)).unwrap() else {
            panic!("no identity");
        };
        let command = identity.hook_command(Path::new("/a b/osti"));
        assert!(command.starts_with(&format!(
            "{AGENT_VAR}= {SERVICE_VAR}='it'\\''s' {ACCOUNT_VAR}='bot'"
        )));
        assert!(command.contains(" '/a b/osti' guard || { printf"));
        assert!(command.ends_with(HOOK_TAIL));
    }

    #[test]
    fn identity_lines_hold_no_token_and_no_credential_helper() {
        let Agent::Account(identity) = Agent::from_env(env(FULL)).unwrap() else {
            panic!("no identity");
        };
        let mut lines = safe_lines(Path::new("/s/osti-gh-config"), &[]);
        lines.extend(identity.rest_lines());
        let at = |needle: &str| lines.iter().position(|l| l.contains(needle));
        let tokens: Vec<&String> = lines.iter().filter(|l| l.contains("GH_TOKEN=")).collect();
        assert_eq!(tokens, [&format!("export GH_TOKEN={NO_TOKEN}")]);
        assert!(
            !lines
                .iter()
                .any(|l| l.contains("!gh") || l.contains("git-credential"))
        );
        let helpers: Vec<&String> = lines
            .iter()
            .filter(|l| l.contains("credential.helper"))
            .collect();
        assert_eq!(
            helpers,
            [
                "export \"GIT_CONFIG_KEY_$osti_guard_slot=credential.helper\" \
              \"GIT_CONFIG_VALUE_$osti_guard_slot=\""
            ]
        );
        assert!(at("GH_CONFIG_DIR") < at("credential.helper"));
        assert!(at("credential.helper") < at("GIT_COMMITTER_EMAIL"));
        assert_eq!(lines.last().unwrap(), &identity.done_line());
        assert!(
            lines
                .iter()
                .any(|l| l == "export GH_CONFIG_DIR='/s/osti-gh-config'")
        );
        assert!(at("find-generic-password").is_none());
        assert!(
            at("insteadOf\" \"GIT_CONFIG_VALUE_$((osti_guard_slot + 1))=git@github.com:").is_some()
        );
        assert!(at("=ssh://git@github.com/").is_some());
        assert!(at("export GIT_SSH_COMMAND=").is_some());
        assert_eq!(
            lines
                .iter()
                .rfind(|l| l.starts_with("export GIT_CONFIG_COUNT=")),
            Some(&"export GIT_CONFIG_COUNT=$((osti_guard_slot + 3))".to_owned())
        );
    }

    #[test]
    fn the_safe_lines_clear_token_variables_the_launcher_left() {
        let lines = safe_lines(Path::new("/s/osti-gh-config"), &[]).join("\n");
        let script = format!(
            "{lines}\nfor v in GITHUB_TOKEN GH_ENTERPRISE_TOKEN GITHUB_ENTERPRISE_TOKEN; do \
             eval \"[ -z \\\"\\${{$v+set}}\\\" ] || echo still:$v\"; done\necho \"gh:$GH_TOKEN\""
        );
        for shell in ["sh", "zsh"] {
            let Ok(out) = std::process::Command::new(shell)
                .arg("-c")
                .arg(&script)
                .env("GITHUB_TOKEN", "owner-a")
                .env("GH_ENTERPRISE_TOKEN", "owner-b")
                .env("GITHUB_ENTERPRISE_TOKEN", "owner-c")
                .output()
            else {
                // zsh is not on every CI machine; sh always is.
                assert_ne!(shell, "sh");
                continue;
            };
            assert!(out.status.success(), "{shell}");
            let said = String::from_utf8_lossy(&out.stdout);
            assert_eq!(said.trim(), format!("gh:{NO_TOKEN}"), "{shell}: {said}");
        }
    }

    #[test]
    fn a_start_never_asks_the_keychain_and_writes_no_token() {
        let dir = scratch("no-keychain");
        let asked = dir.join("asked");
        let security = stand_in(
            &dir,
            &format!("touch '{}'; echo stand-in-token", asked.display()),
        );
        let env_file = dir.join("env.sh");
        let pairs = [
            (SERVICE_VAR, "svc"),
            (ACCOUNT_VAR, "bot"),
            (EMAIL_VAR, "b@x"),
            (SECURITY_VAR, security.to_str().unwrap()),
            ("CLAUDE_ENV_FILE", env_file.to_str().unwrap()),
        ];
        session_start(env(&pairs), &[]).unwrap();
        let text = std::fs::read_to_string(&env_file).unwrap();
        assert!(!asked.exists(), "the start ran the Keychain program");
        assert!(!text.contains("stand-in-token"), "{text}");
        assert_eq!(text.matches("GH_TOKEN=").count(), 1, "{text}");
        assert!(
            text.contains(&format!("export GH_TOKEN={NO_TOKEN}")),
            "{text}"
        );
        assert!(text.contains("export GIT_COMMITTER_EMAIL='b@x'"), "{text}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_repeat_start_adds_no_second_block() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch("repeat");
        let env_file = dir.join("env.sh");
        let pairs = [
            (SERVICE_VAR, "svc"),
            (ACCOUNT_VAR, "bot"),
            (EMAIL_VAR, "b@x"),
            ("CLAUDE_ENV_FILE", env_file.to_str().unwrap()),
        ];
        session_start(env(&pairs), &[]).unwrap();
        let first = std::fs::read_to_string(&env_file).unwrap();
        let folder = dir.join(GH_CONFIG);
        let meta = std::fs::symlink_metadata(&folder).unwrap();
        assert!(meta.is_dir());
        assert_eq!(meta.permissions().mode() & 0o777, 0o700);
        assert!(first.contains(&format!(
            "export GH_CONFIG_DIR={}",
            shell_quote(&folder.to_string_lossy())
        )));
        session_start(env(&pairs), &[]).unwrap();
        assert_eq!(std::fs::read_to_string(&env_file).unwrap(), first);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_folder_env_file_fails_the_start() {
        let dir = scratch("not-a-file");
        let env_dir = dir.join("env-dir");
        std::fs::create_dir_all(&env_dir).unwrap();
        let pairs = [
            (SERVICE_VAR, "svc"),
            (ACCOUNT_VAR, "bot"),
            (EMAIL_VAR, "b@x"),
            ("CLAUDE_ENV_FILE", env_dir.to_str().unwrap()),
        ];
        assert!(session_start(env(&pairs), &[]).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_gh_config_path_that_is_not_a_folder_refuses() {
        let dir = scratch("gh-config-file");
        let env_file = dir.join("env.sh");
        std::fs::write(dir.join(GH_CONFIG), "").unwrap();
        let pairs = [
            (SERVICE_VAR, "svc"),
            (ACCOUNT_VAR, "bot"),
            (EMAIL_VAR, "b@x"),
            ("CLAUDE_ENV_FILE", env_file.to_str().unwrap()),
        ];
        let err = session_start(env(&pairs), &[]).unwrap_err().to_string();
        assert!(err.contains("refused"), "{err}");
        let text = std::fs::read_to_string(&env_file).unwrap();
        assert!(text.contains("no agent GitHub identity"), "{text}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// An env file as an osti before #101 wrote it: the safe lines, then
    /// gh's credential helper in the slot after them and the real token.
    const OLD_BLOCK: &str = "osti_guard_slot=${osti_guard_slot:-${GIT_CONFIG_COUNT:-0}}
export \"GIT_CONFIG_KEY_$osti_guard_slot=credential.helper\" \"GIT_CONFIG_VALUE_$osti_guard_slot=\"
osti_guard_gh=$((osti_guard_slot + 3))
export \"GIT_CONFIG_KEY_$osti_guard_gh=credential.helper\" \"GIT_CONFIG_VALUE_$osti_guard_gh=\"'!gh auth git-credential'
export GIT_CONFIG_COUNT=$((osti_guard_slot + 4))
export GH_TOKEN='old-real-value'
# osti guard: the agent's identity is in place (service svc, account bot)
";

    #[test]
    fn a_resumed_session_with_an_old_block_gets_the_new_one_after_it() {
        let dir = scratch("old-block");
        let env_file = dir.join("env.sh");
        std::fs::write(&env_file, OLD_BLOCK).unwrap();
        let pairs = [
            (SERVICE_VAR, "svc"),
            (ACCOUNT_VAR, "bot"),
            (EMAIL_VAR, "b@x"),
            ("CLAUDE_ENV_FILE", env_file.to_str().unwrap()),
        ];
        session_start(env(&pairs), &[]).unwrap();
        let text = std::fs::read_to_string(&env_file).unwrap();
        assert!(text.starts_with(OLD_BLOCK), "{text}");
        assert_eq!(tokens_in_session_envs(&dir), vec![env_file.clone()]);
        let script = format!(
            ". '{}'\necho \"gh:$GH_TOKEN\"\necho \"count:$GIT_CONFIG_COUNT\"\n\
             echo \"helper:${{GIT_CONFIG_VALUE_3-unset}}\"",
            env_file.display()
        );
        let out = std::process::Command::new("sh")
            .arg("-c")
            .arg(&script)
            .env_remove("GIT_CONFIG_COUNT")
            .output()
            .unwrap();
        assert!(out.status.success());
        let said = String::from_utf8_lossy(&out.stdout);
        assert_eq!(
            said.lines().collect::<Vec<_>>(),
            [format!("gh:{NO_TOKEN}").as_str(), "count:3", "helper:unset"],
            "{said}"
        );
        session_start(env(&pairs), &[]).unwrap();
        assert_eq!(std::fs::read_to_string(&env_file).unwrap(), text);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn finds_only_env_files_that_export_a_real_token() {
        let dir = scratch("session-envs");
        assert_eq!(
            tokens_in_session_envs(&dir.join("absent")),
            Vec::<PathBuf>::new()
        );
        std::fs::create_dir_all(dir.join("a")).unwrap();
        std::fs::create_dir_all(dir.join("b")).unwrap();
        std::fs::write(dir.join("a/hook-1.sh"), OLD_BLOCK).unwrap();
        std::fs::write(
            dir.join("b/hook-1.sh"),
            format!("export GH_TOKEN={NO_TOKEN}\nexport GH_TOKEN='{NO_TOKEN}'\n"),
        )
        .unwrap();
        std::fs::write(dir.join("b/hook-2.sh"), "export GH_TOKENS=x\n").unwrap();
        assert_eq!(tokens_in_session_envs(&dir), vec![dir.join("a/hook-1.sh")]);
        std::fs::remove_file(dir.join("a/hook-1.sh")).unwrap();
        assert_eq!(tokens_in_session_envs(&dir), Vec::<PathBuf>::new());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn token_names_are_found_in_any_case_and_path_is_kept() {
        for name in [
            "HOMEBREW_GITHUB_API_TOKEN",
            "GITHUB_PAT",
            "github_pat",
            "GH_PAT",
            "NPM_TOKEN",
            "GITHUB_ACTOR",
        ] {
            assert!(is_token_name(name), "{name}");
        }
        for name in [
            "GH_TOKEN",
            "CLAUDE_CODE_OAUTH_TOKEN",
            "PATH",
            "MANPATH",
            "PATCH_LEVEL",
            "HOME",
        ] {
            assert!(!is_token_name(name), "{name}");
        }
        let inherited: Vec<OsString> =
            ["HOMEBREW_GITHUB_API_TOKEN", "GITHUB_PAT", "PATH", "A.TOKEN"]
                .iter()
                .map(OsString::from)
                .collect();
        let lines = safe_lines(Path::new("/s/osti-gh-config"), &inherited).join("\n");
        let script =
            format!("{lines}\necho \"[$HOMEBREW_GITHUB_API_TOKEN$GITHUB_PAT]\"\necho \"$PATH\"");
        let out = std::process::Command::new("sh")
            .arg("-c")
            .arg(&script)
            .env("HOMEBREW_GITHUB_API_TOKEN", "owner-a")
            .env("GITHUB_PAT", "owner-b")
            .output()
            .unwrap();
        assert!(out.status.success());
        let said = String::from_utf8_lossy(&out.stdout);
        let mut said = said.lines();
        assert_eq!(said.next(), Some("[]"));
        assert!(said.next().is_some_and(|path| !path.is_empty()));
    }
}
