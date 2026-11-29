//! The environment `osti guard install` reads the agent's identity from
//! (docs/guards.md, "Telling the install"). The names are the guard's, in
//! crates/guard/src/identity.rs.

use ostinato_project::Settings;

/// What `osti guard install` runs with: the variables to set, and those to
/// remove from the inherited shell first.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct AgentEnv {
    /// The variables, and their values, to set.
    pub set: Vec<(&'static str, String)>,
    /// The variables to remove.
    pub remove: Vec<&'static str>,
}

/// The environment that tells `osti guard install` who the project's
/// sessions act as: the Keychain item from `[agent_token]`, and `agent` as
/// the commit name with `email`, which the caller supplies, as the commit
/// email. It removes `OSTINATO_AGENT`, which the install refuses alongside
/// the others when it is `none`, `OSTINATO_GUARD_SECURITY`, which would
/// swap the Keychain program, and the owner's GitHub tokens, host and
/// repository, which gh would otherwise act on as the owner.
#[must_use]
pub fn agent_env(settings: &Settings, email: &str) -> AgentEnv {
    AgentEnv {
        set: vec![
            (
                "OSTINATO_AGENT_KEYCHAIN_SERVICE",
                settings.agent_token.keychain_service.clone(),
            ),
            (
                "OSTINATO_AGENT_KEYCHAIN_ACCOUNT",
                settings.agent_token.keychain_account.clone(),
            ),
            ("OSTINATO_AGENT_NAME", settings.agent.clone()),
            ("OSTINATO_AGENT_EMAIL", email.to_owned()),
        ],
        remove: vec![
            "OSTINATO_AGENT",
            "OSTINATO_GUARD_SECURITY",
            "GH_TOKEN",
            "GITHUB_TOKEN",
            "GH_ENTERPRISE_TOKEN",
            "GITHUB_ENTERPRISE_TOKEN",
            "GH_HOST",
            "GH_REPO",
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> Settings {
        serde_json::from_value(serde_json::json!({
            "osti": "0.1",
            "project": "jonyardley/handwritten-daily-notes",
            "owner": "jonyardley",
            "agent": "ostinato-agent",
            "labels": {"ready": "ready", "needs_owner": "needs-owner", "in_flight": "in-flight"},
            "plan": {"sections": ["Done looks like"], "screen_paths": []},
            "commands": {"checks": "just pre-review"},
            "agent_token": {"keychain_service": "ostinato-hdn-loop", "keychain_account": "agent-key"},
        }))
        .unwrap()
    }

    #[test]
    fn names_the_keychain_item_and_the_commit_identity_with_the_given_email() {
        let env = agent_env(
            &settings(),
            "123456+ostinato-agent@users.noreply.github.com",
        );
        assert_eq!(
            env.set,
            vec![
                (
                    "OSTINATO_AGENT_KEYCHAIN_SERVICE",
                    "ostinato-hdn-loop".to_owned()
                ),
                ("OSTINATO_AGENT_KEYCHAIN_ACCOUNT", "agent-key".to_owned()),
                ("OSTINATO_AGENT_NAME", "ostinato-agent".to_owned()),
                (
                    "OSTINATO_AGENT_EMAIL",
                    "123456+ostinato-agent@users.noreply.github.com".to_owned()
                ),
            ]
        );
    }

    #[test]
    fn removes_the_agent_switch_the_keychain_program_and_the_owners_gh_from_the_shell() {
        let env = agent_env(&settings(), "a@example.com");
        assert_eq!(
            env.remove,
            vec![
                "OSTINATO_AGENT",
                "OSTINATO_GUARD_SECURITY",
                "GH_TOKEN",
                "GITHUB_TOKEN",
                "GH_ENTERPRISE_TOKEN",
                "GITHUB_ENTERPRISE_TOKEN",
                "GH_HOST",
                "GH_REPO",
            ]
        );
        for (name, _) in &env.set {
            assert!(!env.remove.contains(name), "{name} is both set and removed");
        }
    }
}
