//! Whether an issue's text may go in front of a builder that runs as the
//! agent: docs/loop.md, "Ready". Pure, so `osti loop` and the pick (lane
//! 3b) decide the same way from facts GitHub gave.

/// Who did something on GitHub and when, as GitHub's UTC time
/// (`2026-11-27T12:43:41Z`). `by` is `None` for an account GitHub no longer
/// names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Act {
    pub by: Option<String>,
    pub at: String,
}

/// What GitHub says about an issue's text and its labels.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssueFacts {
    pub written: Act,
    pub edited: Option<Act>,
    pub labels: Vec<String>,
    /// Each time a label was added: the label's name and who added it.
    pub labelled: Vec<(String, Act)>,
}

/// Why the issue's text is not trusted, in plain words.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum Untrusted {
    #[error("it does not carry the {0} label")]
    NotLabelled(String),
    #[error("GitHub shows no one adding the {0} label")]
    NoLabelEvent(String),
    #[error("the {label} label was last added by {by}, and only the owner's label counts")]
    LabelledBy { label: String, by: String },
    #[error("its text was last written by {0}, who is neither the owner nor the agent")]
    WrittenBy(String),
    #[error("its text was edited after the {0} label was added; the owner must add it again")]
    EditedAfterLabel(String),
    #[error("GitHub gave {0:?}, which is not a time in its usual form")]
    BadTime(String),
}

/// Trusted only if the issue carries `ready`, the owner added it last, and
/// the text was last written, before that, by the owner or the agent.
///
/// # Errors
///
/// The first rule the issue fails, as [`Untrusted`].
pub fn check(facts: &IssueFacts, owner: &str, agent: &str, ready: &str) -> Result<(), Untrusted> {
    let same = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
    if !facts.labels.iter().any(|name| same(name, ready)) {
        return Err(Untrusted::NotLabelled(ready.to_owned()));
    }
    let mut label: Option<&Act> = None;
    for (name, act) in &facts.labelled {
        let at = time(&act.at)?;
        if same(name, ready) && label.is_none_or(|last| at >= last.at.as_str()) {
            label = Some(act);
        }
    }
    let label = label.ok_or_else(|| Untrusted::NoLabelEvent(ready.to_owned()))?;
    let unnamed = || "an account GitHub no longer names".to_owned();
    match label.by.as_deref() {
        Some(by) if same(by, owner) => {}
        other => {
            return Err(Untrusted::LabelledBy {
                label: ready.to_owned(),
                by: other.map_or_else(unnamed, str::to_owned),
            });
        }
    }
    let text = facts.edited.as_ref().unwrap_or(&facts.written);
    match text.by.as_deref() {
        Some(by) if same(by, owner) || same(by, agent) => {}
        other => {
            return Err(Untrusted::WrittenBy(
                other.map_or_else(unnamed, str::to_owned),
            ));
        }
    }
    if time(&text.at)? >= time(&label.at)? {
        return Err(Untrusted::EditedAfterLabel(ready.to_owned()));
    }
    Ok(())
}

/// `at` if it is GitHub's `YYYY-MM-DDTHH:MM:SSZ`, whose order as text is
/// its order in time.
fn time(at: &str) -> Result<&str, Untrusted> {
    let shape = b"dddd-dd-ddTdd:dd:ddZ";
    let fits = at.len() == shape.len()
        && at.bytes().zip(shape).all(|(b, &s)| match s {
            b'd' => b.is_ascii_digit(),
            _ => b == s,
        });
    if fits {
        Ok(at)
    } else {
        Err(Untrusted::BadTime(at.to_owned()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn act(by: &str, at: &str) -> Act {
        Act {
            by: (!by.is_empty()).then(|| by.to_owned()),
            at: format!("2026-11-27T{at}:00Z"),
        }
    }

    fn facts(author: &str, edited: Option<Act>, labelled: &[(&str, &str)]) -> IssueFacts {
        IssueFacts {
            written: act(author, "09:00"),
            edited,
            labels: vec!["bug".to_owned(), "Ready".to_owned()],
            labelled: labelled
                .iter()
                .map(|(by, at)| ("ready".to_owned(), act(by, at)))
                .collect(),
        }
    }

    fn checked(f: &IssueFacts) -> Result<(), Untrusted> {
        check(f, "owner", "agent", "ready")
    }

    #[test]
    fn trusts_text_the_owner_or_agent_wrote_before_the_owner_labelled_it() {
        let owner_label = [("owner", "12:00")];
        for f in [
            facts("owner", None, &owner_label),
            facts("agent", None, &owner_label),
            facts("agent", Some(act("Owner", "10:00")), &owner_label),
            facts("outsider", Some(act("owner", "10:00")), &owner_label),
            facts("outsider", Some(act("agent", "10:00")), &owner_label),
            facts(
                "owner",
                Some(act("owner", "13:00")),
                &[("owner", "12:00"), ("owner", "14:00")],
            ),
        ] {
            assert_eq!(checked(&f), Ok(()), "{f:?}");
        }
    }

    #[test]
    fn refuses_each_untrusted_issue_with_its_reason() {
        let owner_label = [("owner", "12:00")];
        let mut unlabelled = facts("owner", None, &owner_label);
        unlabelled.labels.retain(|name| name != "Ready");
        let mut bad_time = facts("owner", None, &owner_label);
        bad_time.written.at = "27 Nov 2026".to_owned();
        let label = || "ready".to_owned();
        let cases = [
            (
                facts("outsider", None, &owner_label),
                Untrusted::WrittenBy("outsider".into()),
            ),
            (
                facts("owner", Some(act("outsider", "10:00")), &owner_label),
                Untrusted::WrittenBy("outsider".into()),
            ),
            (
                facts("owner", Some(act("", "10:00")), &owner_label),
                Untrusted::WrittenBy("an account GitHub no longer names".into()),
            ),
            (
                facts("owner", Some(act("owner", "13:00")), &owner_label),
                Untrusted::EditedAfterLabel(label()),
            ),
            (
                facts("owner", Some(act("owner", "12:00")), &owner_label),
                Untrusted::EditedAfterLabel(label()),
            ),
            (unlabelled, Untrusted::NotLabelled(label())),
            (facts("owner", None, &[]), Untrusted::NoLabelEvent(label())),
            (
                facts("owner", None, &[("agent", "12:00")]),
                Untrusted::LabelledBy {
                    label: label(),
                    by: "agent".into(),
                },
            ),
            (
                facts(
                    "owner",
                    Some(act("owner", "13:00")),
                    &[("owner", "12:00"), ("agent", "14:00")],
                ),
                Untrusted::LabelledBy {
                    label: label(),
                    by: "agent".into(),
                },
            ),
            (bad_time, Untrusted::BadTime("27 Nov 2026".into())),
        ];
        for (f, why) in cases {
            assert_eq!(checked(&f), Err(why), "{f:?}");
        }
    }
}
