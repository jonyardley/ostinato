//! `gh api` calls an Ostinato session may send. Reads (GET) with no header go
//! anywhere; a header may override the method, so a call with one counts
//! as a write. Writes go only to a short list of endpoints that cannot merge, mark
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
    if !call.writes() && !call.header {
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
    if !call.writes() && !call.header {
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
    if args.iter().any(|w| w.text.contains("{}")) {
        return Some(format!(
            "this gh api write to {to} holds a {{}} that find, xargs or \
             parallel fills in, so the guard cannot tell whether it adds the \
             project's ready label. Write it out."
        ));
    }
    for (field, computed) in call.fields.iter().zip(&call.computed) {
        let (key, value) = field.split_once('=').unwrap_or((field, ""));
        let names_labels = key.starts_with("labels");
        // gh fills {owner}, {repo} and {branch} in a field's value, and
        // find or xargs fill {} anywhere in it, a labels key included.
        if *computed == Some(true)
            || key.contains('{')
            || (names_labels
                && (computed.is_some() || value.starts_with('@') || value.contains('{')))
        {
            return Some(format!(
                "a field of this gh api write to {to} is built from a \
                 variable, a substitution, a file, a gh placeholder such as \
                 {{branch}} or a glob pattern (an unquoted [ ] is one), so the \
                 guard cannot tell whether it adds the project's ready label. \
                 Write it out, in quotes."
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

/// Decides one `gh api` call whatever the marker names: a call that could
/// take a label off an issue, or hide whether it does, is refused
/// (docs/guards.md, "Label removals").
pub fn removes_label(args: &[Word]) -> Option<String> {
    let call = ApiCall::read(args);
    let path = normalise(&call.endpoint);
    let segments: Vec<&str> = path.iter().map(String::as_str).collect();
    let (one, set) = match segments.as_slice() {
        ["repos", _, _, "issues", _, "labels", _] => (true, false),
        ["repos", _, _, "issues", _, "labels"] => (false, true),
        ["repos", _, _, "issues", number] if *number != "comments" => (false, false),
        _ => return None,
    };
    if !call.writes() && !call.header {
        return None;
    }
    let to = path.join("/");
    let method = call.method.as_deref().unwrap_or("POST");
    let unseen = call.method.as_deref() == Some("?")
        || call.input
        || call.header
        || args.iter().any(|w| w.text.contains("{}"))
        || args
            .iter()
            .any(|w| w.dynamic && w.text.starts_with('-') && !w.text.contains('='))
        || call
            .fields
            .iter()
            .zip(&call.computed)
            .any(|(field, computed)| {
                let key = field.split('=').next().unwrap_or_default();
                *computed == Some(true)
                    || key.contains('{')
                    || ((one || set || key.starts_with("labels")) && computed.is_some())
            });
    if unseen {
        return Some(format!(
            "this gh api call to {to} has a method, header, body, field or \
             flag the guard cannot read, so it cannot tell whether it takes a \
             label off the issue. Write the method and fields out, with no \
             --input or -H."
        ));
    }
    let removes = one
        || (set && method != "POST")
        || (!set && call.fields.iter().any(|field| field.starts_with("labels")));
    removes.then(|| {
        format!(
            "this gh api {method} to {to} could take a label off the issue, \
             which could requeue a parked issue. An Ostinato session never \
             removes labels; leave that to the owner."
        )
    })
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
    /// Whether a header is set, which could override the method.
    header: bool,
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
            header: false,
            loose_dynamic: None,
        };
        let mut endpoint: Option<&Word> = None;
        let mut words = args
            .iter()
            .skip_while(|w| !w.text.eq_ignore_ascii_case("api"));
        words.next();
        while let Some(word) = words.next() {
            let text = word.text.as_str();
            // The option a word names and where its value starts in it,
            // when it holds one, as gh's flag reader (pflag) reads it.
            let (option, at) = if let Some(long) = text.strip_prefix("--") {
                match long.split_once('=') {
                    Some((name, _)) => (Opt::long(name), Some(name.len() + 3)),
                    None => (Opt::long(long), None),
                }
            } else if let Some(cluster) = text.strip_prefix('-').filter(|c| !c.is_empty()) {
                Opt::cluster(cluster)
            } else {
                (Opt::Positional, None)
            };
            if option == Opt::Positional {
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
                continue;
            }
            if option == Opt::Other {
                if word.dynamic && call.loose_dynamic.is_none() {
                    call.loose_dynamic = Some(text.to_owned());
                }
                continue;
            }
            // A computed part right after the flag is its value, as in
            // -f"$X"; otherwise the value is the next word.
            let value = match at {
                // -f="$X": pflag drops the = once the shell fills in text.
                Some(at) if word.dynamic && word.text.get(at..) == Some("=") => {
                    Some(Part::of(word, at + 1))
                }
                Some(at) => Some(Part::of(word, at)),
                None if word.dynamic => Some(Part::of(word, text.len())),
                None => words.next().map(|next| Part::of(next, 0)),
            };
            let Some(value) = value else {
                continue;
            };
            match option {
                Opt::Method => {
                    call.method = Some(if value.dynamic {
                        "?".to_owned()
                    } else {
                        value.text.to_ascii_uppercase()
                    });
                }
                Opt::Field => {
                    call.fields.push(value.text.to_ascii_lowercase());
                    call.computed
                        .push(value.dynamic.then_some(value.name_built));
                }
                Opt::Input => call.input = true,
                Opt::Header => call.header = true,
                Opt::Value | Opt::Positional | Opt::Other => {}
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

/// What a `gh api` option word is to the rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Opt {
    Method,
    Field,
    Input,
    Header,
    /// Another option that takes a value.
    Value,
    /// An option that takes none, or one gh does not know (it then fails).
    Other,
    /// Not an option: the endpoint or another argument.
    Positional,
}

/// `gh api`'s short options that take no value (`gh api --help`, gh 2.x).
const API_BOOLS: &str = "i";

impl Opt {
    fn long(name: &str) -> Self {
        match name {
            "method" => Self::Method,
            "field" | "raw-field" => Self::Field,
            "input" => Self::Input,
            "header" => Self::Header,
            "jq" | "template" | "cache" | "preview" | "hostname" => Self::Value,
            _ => Self::Other,
        }
    }

    /// The option a cluster of short flags, `-` removed, ends in, and
    /// where its value starts in the whole word, when it holds one.
    fn cluster(cluster: &str) -> (Self, Option<usize>) {
        for (at, c) in cluster.char_indices() {
            let option = match c {
                'X' => Self::Method,
                'f' | 'F' => Self::Field,
                'H' => Self::Header,
                'p' | 'q' | 't' => Self::Value,
                _ if API_BOOLS.contains(c) => continue,
                _ => return (Self::Other, None),
            };
            let after = at + c.len_utf8();
            let rest = cluster.get(after..).unwrap_or_default();
            let value = crate::label::inline(rest).map(|value| 1 + cluster.len() - value.len());
            return (option, value);
        }
        (Self::Other, None)
    }
}

/// An option's value: the text of a word from byte `at` on.
struct Part {
    text: String,
    dynamic: bool,
    /// Whether a computed part stands before the value's first `=`, or
    /// there is none, so the field's name is built too.
    name_built: bool,
}

impl Part {
    fn of(word: &Word, at: usize) -> Self {
        let text = word.text.get(at..).unwrap_or_default().to_owned();
        let name_built = word.dynamic
            && text
                .find('=')
                .is_none_or(|eq| word.dynamic_from.is_none_or(|from| from <= at + eq));
        Self {
            text,
            dynamic: word.dynamic,
            name_built,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_clusters_end_in_the_option_that_takes_a_value() {
        assert_eq!(Opt::cluster("iX"), (Opt::Method, None));
        assert_eq!(Opt::cluster("iXPUT"), (Opt::Method, Some(3)));
        assert_eq!(Opt::cluster("f=a=b"), (Opt::Field, Some(3)));
        assert_eq!(Opt::cluster("iF"), (Opt::Field, None));
        assert_eq!(Opt::cluster("i"), (Opt::Other, None));
        assert_eq!(Opt::cluster("z"), (Opt::Other, None));
    }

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
