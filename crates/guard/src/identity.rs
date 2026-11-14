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
use std::time::{Duration, Instant};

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

/// How long the start-up check waits for the Keychain, which may be
/// asking someone to allow the lookup, before it counts as failed.
pub const CHECK_WAIT: Duration = Duration::from_secs(20);

/// The `timeout`, in seconds, on the `SessionStart` hook the install
/// writes: longer than [`CHECK_WAIT`], so osti gives up on the Keychain and
/// writes the refusing lines before Claude Code would stop the hook.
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

    /// The line that looks the token up for each command, and refuses the
    /// command when the lookup fails. It comes only at the end of a whole
    /// identity block, so a file holding it already has one.
    fn lookup_line(&self) -> String {
        let refuse = shell_quote(&format!(
            "osti guard: could not read the agent's GitHub token from the \
             Keychain (service {}, account {}), so this command is refused.",
            self.service, self.account
        ));
        format!(
            "GH_TOKEN=\"$({})\" && [ -n \"$GH_TOKEN\" ] || {{ echo {refuse} >&2; exit 2; }}",
            self.lookup()
        )
    }

    /// The lines that make every later shell command act as the agent:
    /// [`safe_lines`], written before the start-up check, then
    /// [`Self::rest_lines`], written once it passes. The placeholder token
    /// and the cleared credential helper come first, so a file cut short
    /// leaves gh and git failing, never acting as the owner; the lookup
    /// comes last and refuses the command when it fails.
    #[must_use]
    pub fn env_lines(&self) -> Vec<String> {
        let mut lines = safe_lines();
        lines.extend(self.rest_lines());
        lines
    }

    /// The lines written once the start-up check passes: gh's credential
    /// helper in the slot after the cleared one, the commit names, and the
    /// lookup. Every one stays valid sh and zsh.
    fn rest_lines(&self) -> Vec<String> {
        vec![
            format!("osti_guard_gh=$(({SLOT} + 3))"),
            format!(
                "export \"GIT_CONFIG_KEY_$osti_guard_gh=credential.helper\" \
                 \"GIT_CONFIG_VALUE_$osti_guard_gh=\"{}",
                shell_quote("!gh auth git-credential")
            ),
            format!("export GIT_CONFIG_COUNT=$(({SLOT} + 4))"),
            format!("export GIT_AUTHOR_NAME={}", shell_quote(&self.name)),
            format!("export GIT_COMMITTER_NAME={}", shell_quote(&self.name)),
            format!("export GIT_AUTHOR_EMAIL={}", shell_quote(&self.email)),
            format!("export GIT_COMMITTER_EMAIL={}", shell_quote(&self.email)),
            self.lookup_line(),
            "export GH_TOKEN".to_owned(),
        ]
    }

    /// Runs the lookup once, to check it works before the session starts,
    /// waiting at most `wait`: a Keychain prompt nobody answers counts as a
    /// failure. The token is read and dropped, never shown.
    fn check_lookup(&self, wait: Duration) -> Result<(), String> {
        let where_ = format!("service {}, account {}", self.service, self.account);
        let mut child = Command::new(&self.security)
            .args([
                "find-generic-password",
                "-s",
                &self.service,
                "-a",
                &self.account,
                "-w",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|err| format!("could not run {}: {err}", self.security.display()))?;
        let deadline = Instant::now() + wait;
        loop {
            match child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                outcome => {
                    // Stopped and reaped; its pipes are never read, since
                    // anything it started may still hold them open.
                    child.kill().ok();
                    child.wait().ok();
                    return Err(match outcome {
                        Err(err) => format!("the Keychain lookup ({where_}) failed: {err}"),
                        Ok(_) => format!(
                            "the Keychain lookup ({where_}) gave no answer within \
                             {} seconds; it may be waiting for someone to allow it",
                            wait.as_secs()
                        ),
                    });
                }
            }
        }
        let out = child
            .wait_with_output()
            .map_err(|err| format!("the Keychain lookup ({where_}) failed: {err}"))?;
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

/// The lines written before the start-up check, safe on their own: the
/// placeholder token; an empty credential helper, which clears every
/// helper before it (macOS's own `osxkeychain` among them); git's SSH
/// turned off, so the owner's SSH key is never used; and GitHub's SSH
/// addresses rewritten to HTTPS, so a remote given that way still works,
/// as the agent. The helper
/// goes in the slot after any the launcher passed in `GIT_CONFIG_COUNT`,
/// which is checked to be a plain number before any arithmetic (a leading
/// zero, which sh reads as octal and git does not, counts as none), and
/// the slot is
/// kept in a shell variable, so reading the file twice in one shell, or a
/// second copy of these lines, reuses it. Every line is valid sh and zsh.
fn safe_lines() -> Vec<String> {
    vec![
        "# osti guard: the agent's GitHub identity (docs/guards.md)".to_owned(),
        format!("export GH_TOKEN={NO_TOKEN}"),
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
        format!("export GIT_CONFIG_COUNT=$(({SLOT} + 3))"),
    ]
}

/// What git says when a session tries SSH, which would sign in with the
/// owner's SSH key rather than the agent's token.
const NO_SSH: &str = "osti guard: git over SSH is off in this Ostinato session, since it \
                      would sign in with the owner key. Use an HTTPS remote.";

/// The line putting a rewrite of the GitHub address `from` to HTTPS in the
/// slot `offset` after the launcher's, so a remote or a URL given that way
/// reaches GitHub through gh's helper, as the agent.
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
/// sets with `get`, and appends to the file `CLAUDE_ENV_FILE` names the
/// safe lines, then, once the Keychain lookup has answered within
/// [`CHECK_WAIT`], the rest of the identity lines. On any failure after
/// the env file is known, the refusing lines go there instead. A repeat
/// start (resume, clear, compaction) whose env file already holds a whole
/// identity block writes nothing.
///
/// # Errors
///
/// [`GuardError::Identity`] for any failure, which osti shows as Claude
/// Code's start-up notice.
pub fn session_start(get: impl Fn(&str) -> Option<OsString>) -> Result<(), GuardError> {
    session_start_within(get, CHECK_WAIT)
}

/// [`session_start`], waiting at most `wait` for the Keychain.
fn session_start_within(
    get: impl Fn(&str) -> Option<OsString>,
    wait: Duration,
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
    if holds_line(&env_file, &identity.lookup_line()) {
        return Ok(());
    }
    // Written before the check, so a hook stopped while the Keychain waits
    // still leaves gh and git failing rather than acting as the owner.
    write(&safe_lines())?;
    match identity.check_lookup(wait) {
        Ok(()) => write(&identity.rest_lines()),
        Err(why) => refuse(why),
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
    fn identity_lines_put_the_placeholder_first_and_the_lookup_last() {
        let Agent::Account(identity) = Agent::from_env(env(FULL)).unwrap() else {
            panic!("no identity");
        };
        let lines = identity.env_lines();
        let at = |needle: &str| lines.iter().position(|l| l.contains(needle)).unwrap();
        assert!(at(NO_TOKEN) < at("credential.helper"));
        assert!(at("credential.helper") < at("find-generic-password"));
        assert_eq!(lines.last().unwrap(), "export GH_TOKEN");
        // The empty helper, in the slot after the launcher's, then gh's in
        // the slot after that.
        assert!(lines.iter().any(|l| l
            == "export \"GIT_CONFIG_KEY_$osti_guard_slot=credential.helper\" \
                \"GIT_CONFIG_VALUE_$osti_guard_slot=\""));
        assert!(lines.iter().any(|l| l
            == "export \"GIT_CONFIG_KEY_$osti_guard_gh=credential.helper\" \
                \"GIT_CONFIG_VALUE_$osti_guard_gh=\"'!gh auth git-credential'"));
        assert!(at("GIT_CONFIG_VALUE_$osti_guard_slot=") < at("GIT_CONFIG_VALUE_$osti_guard_gh="));
        // The safe lines hold no lookup and no gh helper.
        let safe = safe_lines();
        assert!(safe.iter().any(|l| l.contains(NO_TOKEN)));
        assert!(
            !safe
                .iter()
                .any(|l| l.contains("find-generic-password") || l.contains("!gh"))
        );
        // GitHub SSH addresses go over HTTPS, and git's SSH is off, from
        // the safe lines on, so a start that fails never leaves the
        // owner's SSH key in reach.
        let safe_at = |needle: &str| safe.iter().position(|l| l.contains(needle));
        assert!(
            safe_at("insteadOf\" \"GIT_CONFIG_VALUE_$((osti_guard_slot + 1))=git@github.com:")
                .is_some()
        );
        assert!(safe_at("=ssh://git@github.com/").is_some());
        assert!(safe_at("export GIT_SSH_COMMAND=").is_some());
        assert!(
            safe.iter()
                .any(|l| l == "export GIT_CONFIG_COUNT=$((osti_guard_slot + 3))")
        );
        assert!(
            lines
                .iter()
                .any(|l| l == "osti_guard_gh=$((osti_guard_slot + 3))")
        );
        assert!(
            lines
                .iter()
                .any(|l| l == "export GIT_CONFIG_COUNT=$((osti_guard_slot + 4))")
        );
    }

    #[test]
    fn a_keychain_that_never_answers_counts_as_failed_in_time() {
        let dir = scratch("hang");
        let security = stand_in(&dir, "exec sleep 30");
        let pairs = [
            (SERVICE_VAR, "svc"),
            (ACCOUNT_VAR, "bot"),
            (EMAIL_VAR, "b@x"),
            (SECURITY_VAR, security.to_str().unwrap()),
        ];
        let Agent::Account(identity) = Agent::from_env(env(&pairs)).unwrap() else {
            panic!("no identity");
        };
        let started = Instant::now();
        let err = identity
            .check_lookup(Duration::from_millis(300))
            .unwrap_err();
        assert!(started.elapsed() < Duration::from_secs(10), "{err}");
        assert!(err.contains("no answer"), "{err}");

        // The whole start writes the safe lines, then the refusing ones.
        let env_file = dir.join("env.sh");
        let mut with_file = pairs.to_vec();
        let file = env_file.to_str().unwrap().to_owned();
        with_file.push(("CLAUDE_ENV_FILE", &file));
        let err = session_start_within(env(&with_file), Duration::from_millis(300))
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("no answer") && err.contains("refused"),
            "{err}"
        );
        let text = std::fs::read_to_string(&env_file).unwrap();
        let safe = text.find("GIT_CONFIG_VALUE_$osti_guard_slot=").unwrap();
        let refused = text.find("no agent GitHub identity").unwrap();
        assert!(safe < refused, "{text}");
        assert!(!text.contains("find-generic-password"), "{text}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_repeat_start_adds_no_second_block() {
        let dir = scratch("repeat");
        let security = stand_in(&dir, "echo stand-in-token");
        let env_file = dir.join("env.sh");
        let pairs = [
            (SERVICE_VAR, "svc"),
            (ACCOUNT_VAR, "bot"),
            (EMAIL_VAR, "b@x"),
            (SECURITY_VAR, security.to_str().unwrap()),
            ("CLAUDE_ENV_FILE", env_file.to_str().unwrap()),
        ];
        session_start_within(env(&pairs), Duration::from_secs(10)).unwrap();
        let first = std::fs::read_to_string(&env_file).unwrap();
        assert_eq!(first.matches("find-generic-password").count(), 1);
        session_start_within(env(&pairs), Duration::from_secs(10)).unwrap();
        assert_eq!(std::fs::read_to_string(&env_file).unwrap(), first);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
