//! Whether an issue's text may brief a builder that runs as the agent: docs/loop.md, "Ready".

/// Who wrote or edited the text, and when, as GitHub's UTC time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Act {
    pub by: Option<String>,
    pub at: String,
}

/// One time a label was added, each part as GitHub gave it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Labelled {
    pub label: Option<String>,
    pub by: Option<String>,
    pub at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssueFacts {
    pub open: bool,
    pub written: Act,
    pub edited_at: Option<String>,
    pub edits: Vec<Act>,
    pub renamed: Vec<Act>,
    pub labels: Vec<String>,
    pub labelled: Vec<Labelled>,
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum Untrusted {
    #[error("it is closed")]
    Closed,
    #[error("it does not carry the {0} label")]
    NotLabelled(String),
    #[error("GitHub shows no one adding the {0} label")]
    NoLabelEvent(String),
    #[error("the {label} label was last added by {by}, and only the owner's label counts")]
    LabelledBy { label: String, by: String },
    #[error("its text was written or edited by {0}, who is neither the owner nor the agent")]
    WrittenBy(String),
    #[error("its text was edited after the {0} label was added; the owner must add it again")]
    EditedAfterLabel(String),
    #[error("its title was renamed by {0}, who is neither the owner nor the agent")]
    RenamedBy(String),
    #[error("its title was renamed after the {0} label was added; the owner must add it again")]
    RenamedAfterLabel(String),
    #[error("GitHub gave {0:?}, which is not a time in its usual form")]
    BadTime(String),
}

/// # Errors
///
/// The first rule the issue fails, as [`Untrusted`].
pub fn check(facts: &IssueFacts, owner: &str, agent: &str, ready: &str) -> Result<(), Untrusted> {
    failures(facts, owner, agent, ready)
        .into_iter()
        .next()
        .map_or(Ok(()), Err)
}

/// Every rule the issue fails, in the order [`check`] meets them; a time
/// GitHub gave in an unusual form ends the list.
#[must_use]
pub fn failures(facts: &IssueFacts, owner: &str, agent: &str, ready: &str) -> Vec<Untrusted> {
    let mut found = Vec::new();
    if let Err(bad) = collect(facts, (owner, agent, ready), &mut found) {
        found.push(bad);
    }
    found
}

fn collect(
    facts: &IssueFacts,
    (owner, agent, ready): (&str, &str, &str),
    found: &mut Vec<Untrusted>,
) -> Result<(), Untrusted> {
    let same = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
    let mut add = |why: Untrusted| {
        if !found.contains(&why) {
            found.push(why);
        }
    };
    if !facts.open {
        add(Untrusted::Closed);
    }
    if !facts.labels.iter().any(|name| same(name, ready)) {
        add(Untrusted::NotLabelled(ready.to_owned()));
    }
    let mut label: Option<(&str, Option<&str>)> = None;
    for event in &facts.labelled {
        if !event.label.as_deref().is_some_and(|name| same(name, ready)) {
            continue;
        }
        let at = time(event.at.as_deref().unwrap_or_default())?;
        if label.is_none_or(|(last, _)| at >= last) {
            label = Some((at, event.by.as_deref()));
        }
    }
    let unnamed = || "an account GitHub no longer names".to_owned();
    let label_at = match label {
        None => {
            add(Untrusted::NoLabelEvent(ready.to_owned()));
            None
        }
        Some((at, by)) => {
            if !by.is_some_and(|by| same(by, owner)) {
                add(Untrusted::LabelledBy {
                    label: ready.to_owned(),
                    by: by.map_or_else(unnamed, str::to_owned),
                });
            }
            Some(at)
        }
    };
    let trusted = |by: Option<&str>| match by {
        Some(by) if same(by, owner) || same(by, agent) => Ok(()),
        other => Err(other.map_or_else(unnamed, str::to_owned)),
    };
    let mut latest = time(&facts.written.at)?;
    for text in std::iter::once(&facts.written).chain(&facts.edits) {
        if let Err(by) = trusted(text.by.as_deref()) {
            add(Untrusted::WrittenBy(by));
        }
        latest = latest.max(time(&text.at)?);
    }
    for rename in &facts.renamed {
        if let Err(by) = trusted(rename.by.as_deref()) {
            add(Untrusted::RenamedBy(by));
        }
    }
    if let Some(at) = &facts.edited_at {
        latest = latest.max(time(at)?);
    }
    let Some(label_at) = label_at else {
        return Ok(());
    };
    if latest >= label_at {
        add(Untrusted::EditedAfterLabel(ready.to_owned()));
    }
    for rename in &facts.renamed {
        if time(&rename.at)? >= label_at {
            add(Untrusted::RenamedAfterLabel(ready.to_owned()));
        }
    }
    Ok(())
}

// GitHub's YYYY-MM-DDTHH:MM:SSZ sorts as text in the order it sorts in time.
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

    fn labelled(name: &str, by: &str, at: &str) -> Labelled {
        let a = act(by, at);
        Labelled {
            label: Some(name.to_owned()),
            by: a.by,
            at: Some(a.at),
        }
    }

    fn facts(author: &str, edits: &[Act], labels: &[(&str, &str)]) -> IssueFacts {
        IssueFacts {
            open: true,
            written: act(author, "09:00"),
            edited_at: edits.iter().map(|e| e.at.clone()).max(),
            edits: edits.to_vec(),
            renamed: Vec::new(),
            labels: vec!["bug".to_owned(), "Ready".to_owned()],
            labelled: labels
                .iter()
                .map(|(by, at)| labelled("ready", by, at))
                .collect(),
        }
    }

    fn checked(f: &IssueFacts) -> Result<(), Untrusted> {
        check(f, "owner", "agent", "ready")
    }

    #[test]
    fn trusts_text_the_owner_or_agent_wrote_before_the_owner_labelled_it() {
        let owner_label = [("owner", "12:00")];
        let mut unrelated = facts("owner", &[], &owner_label);
        unrelated.labelled.push(Labelled {
            label: Some("bug".to_owned()),
            by: None,
            at: Some("not a time".to_owned()),
        });
        unrelated.labelled.push(Labelled {
            label: None,
            by: None,
            at: None,
        });
        for f in [
            facts("owner", &[], &owner_label),
            facts("agent", &[], &owner_label),
            facts("agent", &[act("Owner", "10:00")], &owner_label),
            facts(
                "owner",
                &[act("agent", "10:00"), act("owner", "11:00")],
                &owner_label,
            ),
            facts(
                "owner",
                &[act("owner", "13:00")],
                &[("owner", "12:00"), ("owner", "14:00")],
            ),
            unrelated,
        ] {
            assert_eq!(checked(&f), Ok(()), "{f:?}");
        }
    }

    #[test]
    fn refuses_each_untrusted_issue_with_its_reason() {
        let owner_label = [("owner", "12:00")];
        let mut unlabelled = facts("owner", &[], &owner_label);
        unlabelled.labels.retain(|name| name != "Ready");
        let mut bad_time = facts("owner", &[], &owner_label);
        bad_time.written.at = "27 Nov 2026".to_owned();
        let mut closed = facts("owner", &[], &owner_label);
        closed.open = false;
        let mut bad_label_time = facts("owner", &[], &owner_label);
        bad_label_time.labelled[0].at = Some("soon".to_owned());
        let mut no_label_time = facts("owner", &[], &owner_label);
        no_label_time.labelled[0].at = None;
        let mut late_edit = facts("owner", &[], &owner_label);
        late_edit.edited_at = Some("2026-11-27T13:00:00Z".to_owned());
        let label = || "ready".to_owned();
        let unnamed = || Untrusted::WrittenBy("an account GitHub no longer names".into());
        let cases = [
            (closed, Untrusted::Closed),
            (
                facts("outsider", &[], &owner_label),
                Untrusted::WrittenBy("outsider".into()),
            ),
            (
                facts("outsider", &[act("owner", "10:00")], &owner_label),
                Untrusted::WrittenBy("outsider".into()),
            ),
            (
                facts(
                    "owner",
                    &[act("outsider", "10:00"), act("owner", "11:00")],
                    &owner_label,
                ),
                Untrusted::WrittenBy("outsider".into()),
            ),
            (facts("", &[], &owner_label), unnamed()),
            (facts("owner", &[act("", "10:00")], &owner_label), unnamed()),
            (
                facts("owner", &[act("owner", "13:00")], &owner_label),
                Untrusted::EditedAfterLabel(label()),
            ),
            (
                facts("owner", &[act("owner", "12:00")], &owner_label),
                Untrusted::EditedAfterLabel(label()),
            ),
            (late_edit, Untrusted::EditedAfterLabel(label())),
            (unlabelled, Untrusted::NotLabelled(label())),
            (facts("owner", &[], &[]), Untrusted::NoLabelEvent(label())),
            (
                facts("owner", &[], &[("agent", "12:00")]),
                Untrusted::LabelledBy {
                    label: label(),
                    by: "agent".into(),
                },
            ),
            (
                facts(
                    "owner",
                    &[act("owner", "13:00")],
                    &[("owner", "12:00"), ("agent", "14:00")],
                ),
                Untrusted::LabelledBy {
                    label: label(),
                    by: "agent".into(),
                },
            ),
            (bad_time, Untrusted::BadTime("27 Nov 2026".into())),
            (bad_label_time, Untrusted::BadTime("soon".into())),
            (no_label_time, Untrusted::BadTime(String::new())),
        ];
        for (f, why) in cases {
            assert_eq!(checked(&f), Err(why), "{f:?}");
        }
    }

    #[test]
    fn lists_every_rule_an_issue_fails_once() {
        let mut f = facts(
            "outsider",
            &[act("outsider", "13:00"), act("ghost", "14:00")],
            &[("owner", "12:00")],
        );
        f.open = false;
        f.labels.clear();
        f.renamed.push(act("outsider", "15:00"));
        let label = || "ready".to_owned();
        assert_eq!(
            failures(&f, "owner", "agent", "ready"),
            [
                Untrusted::Closed,
                Untrusted::NotLabelled(label()),
                Untrusted::WrittenBy("outsider".into()),
                Untrusted::WrittenBy("ghost".into()),
                Untrusted::RenamedBy("outsider".into()),
                Untrusted::EditedAfterLabel(label()),
                Untrusted::RenamedAfterLabel(label()),
            ]
        );
        let mut stranger = facts("owner", &[], &[("stranger", "12:00")]);
        stranger.written.at = "today".into();
        assert_eq!(
            failures(&stranger, "owner", "agent", "ready"),
            [
                Untrusted::LabelledBy {
                    label: label(),
                    by: "stranger".into()
                },
                Untrusted::BadTime("today".into()),
            ]
        );
    }

    fn renamed(by: &str, at: &str) -> IssueFacts {
        let mut f = facts("owner", &[], &[("owner", "12:00")]);
        f.renamed.push(act(by, at));
        f
    }

    #[test]
    fn a_title_renamed_by_a_stranger_is_refused() {
        assert_eq!(
            checked(&renamed("outsider", "10:00")),
            Err(Untrusted::RenamedBy("outsider".into()))
        );
        assert_eq!(
            checked(&renamed("", "10:00")),
            Err(Untrusted::RenamedBy(
                "an account GitHub no longer names".into()
            ))
        );
        assert_eq!(
            Untrusted::RenamedBy("outsider".into()).to_string(),
            "its title was renamed by outsider, who is neither the owner nor the agent"
        );
    }

    #[test]
    fn a_rename_after_the_label_is_refused() {
        for (by, at) in [("owner", "13:00"), ("owner", "12:00"), ("agent", "13:00")] {
            assert_eq!(
                checked(&renamed(by, at)),
                Err(Untrusted::RenamedAfterLabel("ready".into())),
                "{by} at {at}"
            );
        }
        assert_eq!(
            Untrusted::RenamedAfterLabel("ready".into()).to_string(),
            "its title was renamed after the ready label was added; the owner must add it again"
        );
    }

    #[test]
    fn a_rename_by_the_owner_or_agent_before_the_label_is_trusted() {
        for by in ["owner", "Agent"] {
            assert_eq!(checked(&renamed(by, "11:00")), Ok(()), "{by}");
        }
    }
}
