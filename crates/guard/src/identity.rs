//! The agent's GitHub identity: `osti guard install` adds a `SessionStart`
//! hook that runs `osti guard`, which appends lines to the session's
//! `CLAUDE_ENV_FILE` so that every shell command in the session acts on
//! GitHub as the agent account (docs/guards.md, "The agent's identity").
//!
//! The token never sits in a file. The settings file holds only where to
//! find it in the macOS Keychain, and the env file holds a lookup that each
//! shell command runs afresh. Claude Code cannot stop a session from a
//! `SessionStart` hook, so every failure writes lines that refuse every
//! later command instead, rather than leaving the session to act as the
//! owner.

use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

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
/// The Keychain program, by full path; `/usr/bin/security` when unset. The
/// tests name a stand-in here, so no test reads the real Keychain.
pub const SECURITY_VAR: &str = "OSTINATO_GUARD_SECURITY";

/// The Keychain program on macOS.
const SECURITY: &str = "/usr/bin/security";

/// What `GH_TOKEN` holds until the real lookup has worked: not a token, so
/// gh fails on it rather than falling back to the owner's own login.
const NO_TOKEN: &str = "osti-agent-token-missing";

/// The comment every identity hook command ends with, so a reinstall can
/// find the old one, wherever osti lived then, and replace it.
pub const HOOK_TAIL: &str = " # osti guard agent identity";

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
                 as you",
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
    /// The account the session acts as.
    #[must_use]
    pub fn account(&self) -> &str {
        &self.account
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

    /// The lookup a shell runs for the token, by the Keychain program's
    /// full path.
    fn lookup(&self) -> String {
        format!(
            "{} find-generic-password -s {} -a {} -w",
            shell_quote(&self.security.to_string_lossy()),
            shell_quote(&self.service),
            shell_quote(&self.account),
        )
    }

    /// The lines that make every later shell command act as the agent. The
    /// placeholder token and the credential helper come first, so a file
    /// cut short leaves gh and git failing, never acting as the owner; the
    /// lookup comes last and refuses the command when it fails.
    #[must_use]
    pub fn env_lines(&self) -> Vec<String> {
        let refuse = shell_quote(&format!(
            "osti guard: could not read the agent's GitHub token from the \
             Keychain (service {}, account {}), so this command is refused.",
            self.service, self.account
        ));
        vec![
            "# osti guard: the agent's GitHub identity (docs/guards.md)".to_owned(),
            format!("export GH_TOKEN={NO_TOKEN}"),
            "export GIT_CONFIG_COUNT=2".to_owned(),
            "export GIT_CONFIG_KEY_0=credential.helper".to_owned(),
            "export GIT_CONFIG_VALUE_0=".to_owned(),
            "export GIT_CONFIG_KEY_1=credential.helper".to_owned(),
            format!(
                "export GIT_CONFIG_VALUE_1={}",
                shell_quote("!gh auth git-credential")
            ),
            format!("export GIT_AUTHOR_NAME={}", shell_quote(&self.name)),
            format!("export GIT_COMMITTER_NAME={}", shell_quote(&self.name)),
            format!("export GIT_AUTHOR_EMAIL={}", shell_quote(&self.email)),
            format!("export GIT_COMMITTER_EMAIL={}", shell_quote(&self.email)),
            format!(
                "GH_TOKEN=\"$({})\" && [ -n \"$GH_TOKEN\" ] || {{ echo {refuse} >&2; exit 2; }}",
                self.lookup()
            ),
            "export GH_TOKEN".to_owned(),
        ]
    }

    /// Runs the lookup once, to check it works before the session starts.
    /// The token is read and dropped, never shown.
    fn check_lookup(&self) -> Result<(), String> {
        let out = Command::new(&self.security)
            .args([
                "find-generic-password",
                "-s",
                &self.service,
                "-a",
                &self.account,
                "-w",
            ])
            .stdin(Stdio::null())
            .output()
            .map_err(|err| format!("could not run {}: {err}", self.security.display()))?;
        let where_ = format!("service {}, account {}", self.service, self.account);
        if !out.status.success() {
            // security's own message, such as "The specified item could not
            // be found", goes on standard error and holds no token.
            let said = String::from_utf8_lossy(&out.stderr);
            return Err(format!(
                "the Keychain lookup ({where_}) failed: {}",
                said.trim()
            ));
        }
        let token = out.stdout.trim_ascii();
        if token.is_empty() || token.contains(&b'\n') {
            return Err(format!(
                "the Keychain lookup ({where_}) did not give one line of token"
            ));
        }
        Ok(())
    }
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
/// sets with `get`, checks the Keychain lookup works, and appends the
/// identity lines to the file `CLAUDE_ENV_FILE` names. On any failure after
/// the env file is known, the refusing lines go there instead.
///
/// # Errors
///
/// [`GuardError::Identity`] for any failure, which osti shows as Claude
/// Code's start-up notice.
pub fn session_start(get: impl Fn(&str) -> Option<OsString>) -> Result<(), GuardError> {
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
    let identity = match Agent::from_env(&get) {
        Ok(Agent::Account(identity)) => Ok(identity),
        Ok(Agent::None) => Err(format!("{AGENT_VAR}=none is set on the start-up hook")),
        Err(err) => Err(err.to_string()),
    };
    let result = identity.and_then(|identity| identity.check_lookup().map(|()| identity));
    let (lines, outcome) = match result {
        Ok(identity) => (identity.env_lines(), Ok(())),
        Err(why) => (refusing_lines(&why), Err(why)),
    };
    append(&env_file, &lines).map_err(|err| {
        GuardError::Identity(format!(
            "could not write {}: {err}; the session may act as you",
            env_file.display()
        ))
    })?;
    outcome.map_err(|why| {
        GuardError::Identity(format!("{why}; every command in this session is refused"))
    })
}

/// Appends `lines` to `file` in one write.
fn append(file: &Path, lines: &[String]) -> std::io::Result<()> {
    let mut text = lines.join("\n");
    text.push('\n');
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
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
    fn identity_lines_put_the_placeholder_first_and_the_lookup_last() {
        let Agent::Account(identity) = Agent::from_env(env(FULL)).unwrap() else {
            panic!("no identity");
        };
        let lines = identity.env_lines();
        let at = |needle: &str| lines.iter().position(|l| l.contains(needle)).unwrap();
        assert!(at(NO_TOKEN) < at("credential.helper"));
        assert!(at("credential.helper") < at("find-generic-password"));
        assert_eq!(lines.last().unwrap(), "export GH_TOKEN");
        assert!(lines.iter().any(|l| l == "export GIT_CONFIG_VALUE_0="));
        assert!(
            lines
                .iter()
                .any(|l| l == "export GIT_CONFIG_VALUE_1='!gh auth git-credential'")
        );
    }
}
