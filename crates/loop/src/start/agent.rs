//! The environment `osti guard install` reads the agent's identity from
//! (docs/guards.md, "Telling the install"). The names are the guard's, in
//! crates/guard/src/identity.rs.

use ostinato_project::Settings;

/// The variables, and their values, that tell `osti guard install` who the
/// project's sessions act as: the Keychain item from `[agent_token]`, and
/// `agent` as the commit name, with GitHub's no-reply address for it as the
/// commit email, since project.toml holds no email.
#[must_use]
pub fn agent_env(settings: &Settings) -> Vec<(&'static str, String)> {
    vec![
        (
            "OSTINATO_AGENT_KEYCHAIN_SERVICE",
            settings.agent_token.keychain_service.clone(),
        ),
        (
            "OSTINATO_AGENT_KEYCHAIN_ACCOUNT",
            settings.agent_token.keychain_account.clone(),
        ),
        ("OSTINATO_AGENT_NAME", settings.agent.clone()),
        (
            "OSTINATO_AGENT_EMAIL",
            format!("{}@users.noreply.github.com", settings.agent),
        ),
    ]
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
    fn names_the_keychain_item_and_the_commit_identity() {
        assert_eq!(
            agent_env(&settings()),
            vec![
                (
                    "OSTINATO_AGENT_KEYCHAIN_SERVICE",
                    "ostinato-hdn-loop".to_owned()
                ),
                ("OSTINATO_AGENT_KEYCHAIN_ACCOUNT", "agent-key".to_owned()),
                ("OSTINATO_AGENT_NAME", "ostinato-agent".to_owned()),
                (
                    "OSTINATO_AGENT_EMAIL",
                    "ostinato-agent@users.noreply.github.com".to_owned()
                ),
            ]
        );
    }
}
