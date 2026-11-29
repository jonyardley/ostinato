//! `gh api` calls an Ostinato session may send. Reads (GET) go anywhere.
//! Writes go only to a short list of endpoints that cannot merge, mark
//! ready or move a branch: issues and their comments and labels, pull
//! request comments, and a pull request's title or body. GraphQL may read
//! but not mutate.

use crate::shell::Word;

/// GraphQL mutations named in a refusal, so the reason says which one.
const MUTATIONS: &[&str] = &[
    "mergepullrequest",
    "mergebranch",
    "markpullrequestreadyforreview",
    "enablepullrequestautomerge",
    "enqueuepullrequest",
    "updateref",
    "updaterefs",
    "createref",
    "deleteref",
    "createcommitonbranch",
];

/// The fields a write to `pulls/<n>` may set.
const PULL_FIELDS: &[&str] = &["title", "body"];

/// Decides one `gh api` call; `args` are gh's words, `api` among them.
pub fn check(args: &[Word]) -> Option<String> {
    let call = ApiCall::read(args);
    if let Some(word) = &call.loose_dynamic {
        return Some(format!(
            "the gh api word {word} is built from a variable or a \
             substitution, so the guard cannot tell which endpoint it calls \
             or how. Write the path and method out."
        ));
    }
    let path = normalise(&call.endpoint);
    if path.last().is_some_and(|last| last == "graphql") {
        return graphql(&call, args);
    }
    if !call.writes() {
        return None;
    }
    let segments: Vec<&str> = path.iter().map(String::as_str).collect();
    if allowed(&segments, &call) {
        return None;
    }
    Some(match segments.as_slice() {
        [.., "pulls", _, "merge"] | [.., "merges" | "merge-upstream"] => {
            "an Ostinato session never merges, and gh api would merge here.".to_owned()
        }
        ["repos", _, _, "pulls", _] => "an Ostinato session leaves its pull request's draft \
             state alone, and this gh api call could change it: a pull request write may set \
             only title or body, with -f or -F."
            .to_owned(),
        _ => format!(
            "an Ostinato session sends gh api writes only to issues, their \
             comments and labels, pull request comments, and a pull \
             request's title or body; this one goes to {}. Use gh pr or gh \
             issue, or leave it to the owner.",
            if path.is_empty() {
                "no endpoint".to_owned()
            } else {
                path.join("/")
            }
        ),
    })
}

/// The endpoints under `repos/<owner>/<repo>/` a session may write to, `*`
/// standing for any one segment.
const ALLOWED_WRITES: &[&str] = &[
    "issues",
    "issues/*",
    "issues/*/comments",
    "issues/*/labels",
    "issues/*/labels/*",
    "issues/*/reactions",
    "issues/comments/*",
    "issues/comments/*/reactions",
    "pulls/*/comments",
    "pulls/comments/*",
    "pulls/*/comments/*/replies",
];

/// Whether a write to `path` is on the allow list.
fn allowed(path: &[&str], call: &ApiCall) -> bool {
    if call.method.as_deref() == Some("?") {
        return false;
    }
    let ["repos", _, _, rest @ ..] = path else {
        return false;
    };
    let fits = |template: &&str| {
        let parts: Vec<&str> = template.split('/').collect();
        parts.len() == rest.len()
            && parts
                .iter()
                .zip(rest.iter())
                .all(|(want, got)| *want == "*" || want == got)
    };
    if ALLOWED_WRITES.iter().any(fits) {
        return true;
    }
    // A pull request's own title or body, and nothing else.
    matches!(rest, ["pulls", number] if *number != "comments")
        && !call.input
        && call.fields.iter().all(|field| {
            let key = field.split(['=', '[']).next().unwrap_or_default();
            PULL_FIELDS.contains(&key)
        })
}

fn graphql(call: &ApiCall, args: &[Word]) -> Option<String> {
    if call.input || call.fields.iter().any(|f| f.contains("=@")) {
        return Some(
            "gh api graphql reads its query from a file or standard input, so \
             the guard cannot see whether it merges or marks ready. Pass the \
             query inline."
                .to_owned(),
        );
    }
    if args.iter().any(|w| w.dynamic) {
        return Some(
            "a gh api graphql query is built from a variable or a \
             substitution, so the guard cannot see what it does."
                .to_owned(),
        );
    }
    let joined = args
        .iter()
        .map(|w| w.text.to_ascii_lowercase())
        .collect::<Vec<_>>()
        .join(" ");
    if let Some(found) = MUTATIONS.iter().find(|m| joined.contains(*m)) {
        return Some(format!(
            "an Ostinato session never merges, marks a pull request ready or \
             moves a branch, and this GraphQL call runs {found}."
        ));
    }
    if joined.contains("mutation") {
        return Some(
            "an Ostinato session sends no GraphQL mutations; it may only read \
             through GraphQL. Use gh pr or gh issue to comment or edit."
                .to_owned(),
        );
    }
    None
}

/// An endpoint as GitHub reads it: the host dropped, percent escapes
/// decoded, lower case, the query cut off, and empty, `.` and `..`
/// segments resolved.
fn normalise(endpoint: &str) -> Vec<String> {
    let mut text = endpoint.to_owned();
    // Decoded until it stops changing, so %256D counts as m too.
    for _ in 0..4 {
        let decoded = percent_decode(&text);
        if decoded == text {
            break;
        }
        text = decoded;
    }
    let mut text = text.to_ascii_lowercase();
    for scheme in ["https://", "http://"] {
        if let Some(rest) = text.strip_prefix(scheme) {
            text = rest.split_once('/').map_or("", |(_, path)| path).to_owned();
        }
    }
    let text = text.split(['?', '#']).next().unwrap_or_default();
    let mut path: Vec<String> = Vec::new();
    for segment in text.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                path.pop();
            }
            _ => path.push(segment.to_owned()),
        }
    }
    // GitHub Enterprise serves the same paths under api/v3.
    if path.first().is_some_and(|s| s == "api") && path.get(1).is_some_and(|s| s == "v3") {
        path.drain(..2);
    }
    path
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while let Some(&byte) = bytes.get(at) {
        if byte == b'%'
            && let Some(hex) = bytes.get(at + 1..at + 3)
            && let Ok(hex) = std::str::from_utf8(hex)
            && let Ok(value) = u8::from_str_radix(hex, 16)
        {
            out.push(value);
            at += 3;
        } else {
            out.push(byte);
            at += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Decides one `gh api` call for a session whose marker names `labels`:
/// a write that sets an issue's labels, or a pull request's through its
/// issue, may not name one, nor hide which it names (docs/guards.md, "The
/// ready label").
pub fn adds_label(args: &[Word], labels: &[String]) -> Option<String> {
    let call = ApiCall::read(args);
    if !call.writes() {
        return None;
    }
    let path = normalise(&call.endpoint);
    let segments: Vec<&str> = path.iter().map(String::as_str).collect();
    let issue_write = match segments.as_slice() {
        ["repos", _, _, "issues"] | ["repos", _, _, "issues", _, "labels"] => true,
        ["repos", _, _, "issues", number] => *number != "comments",
        _ => false,
    };
    if !issue_write {
        return None;
    }
    let to = path.join("/");
    if let Some(flag) = args
        .iter()
        .find(|w| w.dynamic && w.text.starts_with('-') && !w.text.contains('='))
    {
        return Some(format!(
            "the gh api flag {} in this write to {to} is built from a \
             variable or a substitution, so the guard cannot tell whether it \
             adds the project's ready label. Write it out.",
            flag.text
        ));
    }
    if call.input {
        return Some(format!(
            "this gh api write to {to} reads its body from a file or standard \
             input, so the guard cannot tell whether it adds the project's \
             ready label. Pass the fields with -f."
        ));
    }
    for (field, computed) in call.fields.iter().zip(&call.computed) {
        let (key, value) = field.split_once('=').unwrap_or((field, ""));
        let names_labels = key.starts_with("labels");
        if *computed == Some(true)
            || (names_labels && (computed.is_some() || value.starts_with('@')))
        {
            return Some(format!(
                "a field of this gh api write to {to} is built from a \
                 variable, a substitution or a file, so the guard cannot tell \
                 whether it adds the project's ready label. Write it out."
            ));
        }
        if names_labels && labels.iter().any(|label| crate::label::same(label, value)) {
            return Some(format!(
                "this gh api write to {to} would add the project's ready \
                 label, which queues work for the loop, and that is the \
                 owner's call. Leave the label to the owner."
            ));
        }
    }
    None
}

/// The parts of a `gh api` call the rules look at.
struct ApiCall {
    endpoint: String,
    /// The method in upper case; `?` when it is built from a variable.
    method: Option<String>,
    fields: Vec<String>,
    /// For each field, whether a computed part stands in it: `None` for
    /// none, `Some(true)` when its name is built too.
    computed: Vec<Option<bool>>,
    input: bool,
    /// A word built from a variable that is not the value of a field or
    /// another option: the endpoint, or a word that could split into
    /// options.
    loose_dynamic: Option<String>,
}

impl ApiCall {
    fn read(args: &[Word]) -> Self {
        let mut call = Self {
            endpoint: String::new(),
            method: None,
            fields: Vec::new(),
            computed: Vec::new(),
            input: false,
            loose_dynamic: None,
        };
        let mut endpoint: Option<&Word> = None;
        let mut words = args
            .iter()
            .skip_while(|w| !w.text.eq_ignore_ascii_case("api"));
        words.next();
        let method = |value: &Word| {
            if value.dynamic {
                "?".to_owned()
            } else {
                value.text.to_ascii_uppercase()
            }
        };
        while let Some(word) = words.next() {
            let text = word.text.as_str();
            match text {
                "-X" | "--method" => call.method = words.next().map(method),
                "-f" | "-F" | "--field" | "--raw-field" => {
                    if let Some(value) = words.next() {
                        call.fields.push(value.text.to_ascii_lowercase());
                        call.computed
                            .push(value.dynamic.then(|| value.name_built()));
                    }
                }
                "--input" => {
                    words.next();
                    call.input = true;
                }
                "-H" | "--header" | "-q" | "--jq" | "-t" | "--template" | "--cache" | "-p"
                | "--preview" | "--hostname" => {
                    words.next();
                }
                _ if text.starts_with("--method=")
                    || (text.starts_with("-X") && text.len() > 2) =>
                {
                    let value = text
                        .trim_start_matches("--method=")
                        .trim_start_matches("-X");
                    call.method = Some(if word.dynamic {
                        "?".to_owned()
                    } else {
                        value.to_ascii_uppercase()
                    });
                }
                _ if text.starts_with("--input=") => call.input = true,
                _ if ["--field=", "--raw-field="]
                    .iter()
                    .any(|p| text.starts_with(p)) =>
                {
                    let value = text.split_once('=').map_or("", |(_, v)| v);
                    call.fields.push(value.to_ascii_lowercase());
                    call.computed.push(word.dynamic.then(|| word.name_built()));
                }
                _ if (text.starts_with("-f") || text.starts_with("-F")) && text.len() > 2 => {
                    call.fields
                        .push(text.get(2..).unwrap_or_default().to_ascii_lowercase());
                    call.computed.push(word.dynamic.then(|| word.name_built()));
                }
                _ if text.starts_with('-') => {
                    if word.dynamic && call.loose_dynamic.is_none() {
                        call.loose_dynamic = Some(text.to_owned());
                    }
                }
                _ => {
                    if word.dynamic && call.loose_dynamic.is_none() {
                        call.loose_dynamic = Some(if text.is_empty() {
                            "(a computed word)".to_owned()
                        } else {
                            text.to_owned()
                        });
                    }
                    if endpoint.is_none() {
                        endpoint = Some(word);
                    }
                }
            }
        }
        if let Some(word) = endpoint {
            word.text.clone_into(&mut call.endpoint);
        }
        call
    }

    /// Whether gh sends anything but a GET: a method other than GET, or,
    /// with no method, a field or an input body.
    fn writes(&self) -> bool {
        match &self.method {
            Some(method) => method != "GET",
            None => !self.fields.is_empty() || self.input,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoints_are_read_as_github_reads_them() {
        for (endpoint, path) in [
            ("repos/o/r/pulls/1/merge", "repos/o/r/pulls/1/merge"),
            ("/repos/o/r/pulls/1/merge/", "repos/o/r/pulls/1/merge"),
            ("repos/o/r/pulls/1//merge", "repos/o/r/pulls/1/merge"),
            ("repos/o/r/pulls/1/./merge", "repos/o/r/pulls/1/merge"),
            ("repos/o/r/pulls//1/merge", "repos/o/r/pulls/1/merge"),
            ("repos/o/r/pulls/1/x/../merge", "repos/o/r/pulls/1/merge"),
            ("repos/o/r/pulls/1/%6Derge", "repos/o/r/pulls/1/merge"),
            ("repos/o/r/pulls/1/%256Derge", "repos/o/r/pulls/1/merge"),
            ("repos/o/r/pulls/1/MERGE?x=1", "repos/o/r/pulls/1/merge"),
            (
                "https://api.github.com/repos/o/r/pulls/1/merge",
                "repos/o/r/pulls/1/merge",
            ),
            (
                "https://ghe.example/api/v3/repos/o/r/pulls/1/merge",
                "repos/o/r/pulls/1/merge",
            ),
            ("graphql?x=1", "graphql"),
        ] {
            assert_eq!(normalise(endpoint).join("/"), path, "{endpoint}");
        }
    }
}
