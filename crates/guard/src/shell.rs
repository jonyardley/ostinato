//! A small shell reader: enough of sh, bash and zsh to find every simple
//! command a Bash tool call runs, at every depth, and to notice what it
//! cannot follow. A port of the reader in `scripts/hooks/guard_ready.py`, so
//! the two hooks read a command the same way.
//!
//! It knows quotes, escapes, comments, redirections, heredocs, `$(...)`,
//! backticks and subshells, and splits at `;`, `&&`, `||`, `|`, `&` and
//! newlines. It does not run or expand anything: a word whose value the
//! shell would compute is marked dynamic instead.

/// One shell word after quote removal.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Word {
    /// The text, quotes and escapes removed, expansions left out.
    pub text: String,
    /// Whether the shell computes part of the value: a variable, a
    /// substitution, a pattern, a brace list, ANSI-C quoting or zsh's =cmd.
    pub dynamic: bool,
    /// The characters that stood outside quotes, where a brace list
    /// expands.
    unquoted: String,
}

impl Word {
    /// The last part of the word as a path, lowercased: `/usr/bin/gh` is
    /// `gh`.
    pub fn base(&self) -> String {
        let trimmed = self.text.trim_end_matches('/');
        trimmed
            .rsplit('/')
            .next()
            .unwrap_or(trimmed)
            .to_ascii_lowercase()
    }
}

/// One simple command: its words, the separator that ended it, and whether
/// it sits inside a substitution or subshell.
#[derive(Debug, Clone, Default)]
pub struct Simple {
    pub words: Vec<Word>,
    pub nested: bool,
    pub sep: String,
}

/// Every simple command found, at every depth, and what in the command
/// hides what runs.
#[derive(Debug, Default)]
pub struct Parsed {
    pub commands: Vec<Simple>,
    pub indirect: Vec<&'static str>,
}

/// The command is not shell the reader can follow.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct Syntax(String);

impl Syntax {
    fn new(what: impl Into<String>) -> Self {
        Self(what.into())
    }
}

/// Every simple command in `command`, at every depth.
///
/// # Errors
///
/// [`Syntax`] on shell the reader cannot follow, such as an unclosed quote.
pub fn parse(command: &str) -> Result<Parsed, Syntax> {
    let src: Vec<char> = command.chars().collect();
    let mut parsed = Parsed::default();
    Reader::new(&src, false).run(&mut parsed, None)?;
    Ok(parsed)
}

/// A heredoc waiting for its body: the delimiter, whether tabs are
/// stripped, and whether the delimiter was quoted (so the body is literal).
struct Heredoc {
    delim: String,
    strip_tabs: bool,
    quoted: bool,
}

struct Reader<'a> {
    src: &'a [char],
    i: usize,
    nested: bool,
    heredocs: Vec<Heredoc>,
}

/// Where a word stops when it is the target of a redirection.
const TARGET_STOP: &[char] = &[' ', '\t', '\r', '\n', ';', '&', '|', '<', '>', '(', ')'];

/// Redirection operators, longest first so the first match is the right one.
const REDIRECTS: &[&str] = &[
    "&>>", "&>", "<<<", "<<-", "<<", "<>", "<&", ">&", ">>", ">|", "<(", ">(", "<", ">",
];

impl<'a> Reader<'a> {
    fn new(src: &'a [char], nested: bool) -> Self {
        Self {
            src,
            i: 0,
            nested,
            heredocs: Vec::new(),
        }
    }

    fn peek(&self, ahead: usize) -> Option<char> {
        self.src.get(self.i + ahead).copied()
    }

    fn starts_with(&self, text: &str) -> bool {
        text.chars()
            .enumerate()
            .all(|(n, c)| self.peek(n) == Some(c))
    }

    fn text(&self, from: usize, to: usize) -> String {
        self.src.get(from..to).unwrap_or_default().iter().collect()
    }

    fn new_cmd(&self) -> Simple {
        Simple {
            nested: self.nested,
            ..Simple::default()
        }
    }

    /// Reads commands until the end, or until an unmatched `stop`.
    fn run(&mut self, parsed: &mut Parsed, stop: Option<char>) -> Result<(), Syntax> {
        let mut cmd = self.new_cmd();
        let mut word: Option<Word> = None;
        while let Some(c) = self.peek(0) {
            match c {
                ' ' | '\t' | '\r' => {
                    end_word(&mut cmd, &mut word);
                    self.i += 1;
                }
                '\n' => {
                    end_word(&mut cmd, &mut word);
                    end_cmd(parsed, &mut cmd, "\n", self.nested);
                    self.i += 1;
                    self.read_heredocs(parsed);
                }
                '\\' if self.peek(1) == Some('\n') && word.is_none() => {
                    // A line continuation between words.
                    self.i += 2;
                }
                '#' if word.is_none() => {
                    while self.peek(0).is_some_and(|ch| ch != '\n') {
                        self.i += 1;
                    }
                }
                ';' | '|' => self.operator(parsed, &mut cmd, &mut word),
                '&' if self.peek(1) != Some('>') => self.operator(parsed, &mut cmd, &mut word),
                '<' | '>' | '&' => {
                    if c != '&'
                        && word.as_ref().is_some_and(|w| {
                            !w.dynamic
                                && !w.text.is_empty()
                                && w.text.chars().all(|d| d.is_ascii_digit())
                        })
                    {
                        // A file descriptor number, as in 2>.
                        word = None;
                    }
                    end_word(&mut cmd, &mut word);
                    self.redirect(parsed)?;
                }
                '(' => {
                    end_word(&mut cmd, &mut word);
                    parsed.indirect.push("a subshell");
                    self.i += 1;
                    self.nest(parsed, ')')?;
                }
                ')' => {
                    if stop == Some(')') {
                        end_word(&mut cmd, &mut word);
                        end_cmd(parsed, &mut cmd, ")", self.nested);
                        self.i += 1;
                        return Ok(());
                    }
                    return Err(Syntax::new("an unmatched )"));
                }
                _ => {
                    let current = word.get_or_insert_with(Word::default);
                    self.word_part(parsed, current)?;
                }
            }
        }
        if let Some(stop) = stop {
            return Err(Syntax::new(format!("no closing {stop}")));
        }
        end_word(&mut cmd, &mut word);
        end_cmd(parsed, &mut cmd, "", self.nested);
        Ok(())
    }

    /// Reads a separator such as `;`, `&&` or `|` and ends the command.
    fn operator(&mut self, parsed: &mut Parsed, cmd: &mut Simple, word: &mut Option<Word>) {
        let mut op = String::new();
        if let Some(c) = self.peek(0) {
            op.push(c);
        }
        self.i += 1;
        if let Some(next) = self.peek(0).filter(|n| matches!(n, '&' | '|' | ';')) {
            op.push(next);
            self.i += 1;
        }
        end_word(cmd, word);
        end_cmd(parsed, cmd, &op, self.nested);
    }

    /// Reads a nested command list up to `stop`; its commands count as
    /// nested ones.
    fn nest(&mut self, parsed: &mut Parsed, stop: char) -> Result<(), Syntax> {
        let mut inner = Reader::new(self.src, true);
        inner.i = self.i;
        inner.run(parsed, Some(stop))?;
        self.i = inner.i;
        Ok(())
    }

    /// Reads one piece of a word: a quoted run, an expansion or one plain
    /// character.
    fn word_part(&mut self, parsed: &mut Parsed, word: &mut Word) -> Result<(), Syntax> {
        let Some(c) = self.peek(0) else {
            return Ok(());
        };
        match c {
            '\\' => {
                let next = self.peek(1);
                self.i += 2;
                if let Some(next) = next.filter(|n| *n != '\n') {
                    word.text.push(next);
                }
            }
            '\'' => {
                let start = self.i + 1;
                let end = (start..self.src.len())
                    .find(|&at| self.src.get(at) == Some(&'\''))
                    .ok_or_else(|| Syntax::new("an unclosed single quote"))?;
                word.text.push_str(&self.text(start, end));
                self.i = end + 1;
            }
            '"' => {
                self.i += 1;
                self.double_quoted(parsed, word)?;
            }
            '$' => self.dollar(parsed, word, false)?,
            '`' => self.backtick(parsed, word)?,
            _ => {
                if matches!(c, '*' | '?' | '[') || (c == '=' && word.text.is_empty()) {
                    // A pattern, or zsh's =cmd, which expands to a path.
                    word.dynamic = true;
                }
                word.text.push(c);
                word.unquoted.push(c);
                self.i += 1;
            }
        }
        Ok(())
    }

    fn double_quoted(&mut self, parsed: &mut Parsed, word: &mut Word) -> Result<(), Syntax> {
        loop {
            let Some(c) = self.peek(0) else {
                return Err(Syntax::new("an unclosed double quote"));
            };
            match c {
                '"' => {
                    self.i += 1;
                    return Ok(());
                }
                '\\' => {
                    match self.peek(1) {
                        Some(next @ ('$' | '`' | '"' | '\\')) => word.text.push(next),
                        Some('\n') | None => {}
                        Some(next) => {
                            word.text.push('\\');
                            word.text.push(next);
                        }
                    }
                    self.i += 2;
                }
                '$' => self.dollar(parsed, word, true)?,
                '`' => self.backtick(parsed, word)?,
                _ => {
                    word.text.push(c);
                    self.i += 1;
                }
            }
        }
    }

    fn dollar(&mut self, parsed: &mut Parsed, word: &mut Word, quoted: bool) -> Result<(), Syntax> {
        match self.peek(1) {
            Some('(') => {
                word.dynamic = true;
                parsed.indirect.push("command substitution");
                self.i += 2;
                self.nest(parsed, ')')
            }
            Some('{') => {
                // A parameter expansion. A substitution inside it, as in
                // ${x:-$(cmd)}, is read like any other, so its commands are
                // checked too.
                word.dynamic = true;
                self.i += 2;
                let mut depth = 1_usize;
                while let Some(ch) = self.peek(0) {
                    if ch == '$' && self.peek(1) == Some('(') {
                        parsed.indirect.push("command substitution");
                        self.i += 2;
                        self.nest(parsed, ')')?;
                        continue;
                    }
                    if ch == '`' {
                        let mut inner = Word::default();
                        self.backtick(parsed, &mut inner)?;
                        continue;
                    }
                    self.i += 1;
                    if ch == '{' {
                        depth += 1;
                    } else if ch == '}' {
                        depth -= 1;
                        if depth == 0 {
                            return Ok(());
                        }
                    }
                }
                Err(Syntax::new("an unclosed ${"))
            }
            Some('\'') if !quoted => {
                // ANSI-C quoting can spell anything.
                word.dynamic = true;
                self.i += 2;
                loop {
                    let Some(ch) = self.peek(0) else {
                        return Err(Syntax::new("an unclosed $' quote"));
                    };
                    self.i += if ch == '\\' { 2 } else { 1 };
                    if ch == '\'' {
                        return Ok(());
                    }
                }
            }
            Some(next) if is_name_char(next) || "@*#?$!-".contains(next) => {
                word.dynamic = true;
                self.i += 2;
                if is_name_char(next) && !next.is_ascii_digit() {
                    while self.peek(0).is_some_and(is_name_char) {
                        self.i += 1;
                    }
                }
                Ok(())
            }
            _ => {
                word.text.push('$');
                self.i += 1;
                Ok(())
            }
        }
    }

    fn backtick(&mut self, parsed: &mut Parsed, word: &mut Word) -> Result<(), Syntax> {
        word.dynamic = true;
        parsed.indirect.push("backticks");
        self.i += 1;
        let mut inner = String::new();
        loop {
            let Some(c) = self.peek(0) else {
                return Err(Syntax::new("an unclosed backtick"));
            };
            if c == '\\'
                && let Some(next @ ('`' | '\\' | '$')) = self.peek(1)
            {
                inner.push(next);
                self.i += 2;
                continue;
            }
            self.i += 1;
            if c == '`' {
                break;
            }
            inner.push(c);
        }
        let chars: Vec<char> = inner.chars().collect();
        Reader::new(&chars, true).run(parsed, None)
    }

    /// Reads a redirection and its target, which is not a word of the
    /// command. Heredocs are queued to skip once the line ends.
    fn redirect(&mut self, parsed: &mut Parsed) -> Result<(), Syntax> {
        let Some(op) = REDIRECTS.iter().copied().find(|op| self.starts_with(op)) else {
            return Err(Syntax::new("a stray &"));
        };
        self.i += op.chars().count();
        if op == "<(" || op == ">(" {
            parsed.indirect.push("process substitution");
            return self.nest(parsed, ')');
        }
        while self.peek(0).is_some_and(|c| c == ' ' || c == '\t') {
            self.i += 1;
        }
        let start = self.i;
        let mut target = Word::default();
        while self.peek(0).is_some_and(|c| !TARGET_STOP.contains(&c)) {
            self.word_part(parsed, &mut target)?;
        }
        if self.i == start {
            return Err(Syntax::new(format!("{op} with no target")));
        }
        if (op == "<<" || op == "<<-") && (target.dynamic || target.text.is_empty()) {
            return Err(Syntax::new(
                "a heredoc whose end word is built from a variable",
            ));
        }
        if op == "<<" || op == "<<-" {
            let raw = self.text(start, self.i);
            self.heredocs.push(Heredoc {
                delim: target.text,
                strip_tabs: op == "<<-",
                quoted: raw.contains(['\'', '"', '\\']),
            });
        }
        Ok(())
    }

    /// Skips the bodies of the heredocs opened on the line just read. An
    /// unquoted heredoc expands its body, so a substitution in it counts.
    fn read_heredocs(&mut self, parsed: &mut Parsed) {
        for doc in std::mem::take(&mut self.heredocs) {
            let mut body = String::new();
            while self.i < self.src.len() {
                let end = (self.i..self.src.len())
                    .find(|&at| self.src.get(at) == Some(&'\n'))
                    .unwrap_or(self.src.len());
                let line = self.text(self.i, end);
                self.i = (end + 1).min(self.src.len());
                let compared = if doc.strip_tabs {
                    line.trim_start_matches('\t')
                } else {
                    line.as_str()
                };
                if compared == doc.delim {
                    break;
                }
                body.push_str(&line);
                body.push('\n');
            }
            if !doc.quoted && (body.contains("$(") || body.contains('`')) {
                parsed.indirect.push("a heredoc that runs a substitution");
            }
        }
    }
}

fn is_name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// Whether the word holds a brace list such as `{a,b}` or `{1..3}`, which
/// the shell expands into several words.
fn has_brace_list(text: &str) -> bool {
    let mut open: Option<usize> = None;
    let chars: Vec<char> = text.chars().collect();
    for (at, c) in chars.iter().enumerate() {
        match c {
            '{' => open = Some(at),
            '}' => {
                if let Some(from) = open.take() {
                    let inner: String =
                        chars.get(from + 1..at).unwrap_or_default().iter().collect();
                    if inner.contains(',') || inner.contains("..") {
                        return true;
                    }
                }
            }
            _ => {}
        }
    }
    false
}

fn end_word(cmd: &mut Simple, word: &mut Option<Word>) {
    if let Some(mut done) = word.take() {
        if has_brace_list(&done.unquoted) {
            done.dynamic = true;
        }
        cmd.words.push(done);
    }
}

fn end_cmd(parsed: &mut Parsed, cmd: &mut Simple, sep: &str, nested: bool) {
    let mut done = std::mem::replace(
        cmd,
        Simple {
            nested,
            ..Simple::default()
        },
    );
    sep.clone_into(&mut done.sep);
    if !done.words.is_empty() {
        parsed.commands.push(done);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(command: &str) -> Vec<Vec<String>> {
        parse(command)
            .unwrap()
            .commands
            .iter()
            .map(|c| c.words.iter().map(|w| w.text.clone()).collect())
            .collect()
    }

    #[test]
    fn splits_at_separators_outside_quotes() {
        assert_eq!(
            words("a 'b;c' && d \"e|f\" | g; h & i"),
            [
                vec!["a", "b;c"],
                vec!["d", "e|f"],
                vec!["g"],
                vec!["h"],
                vec!["i"]
            ]
        );
    }

    #[test]
    fn removes_quotes_and_escapes() {
        assert_eq!(words(r#"g"i"t p\ush 'x y'"#), [vec!["git", "push", "x y"]]);
    }

    #[test]
    fn drops_redirections_and_comments() {
        assert_eq!(
            words("git push 2>&1 >/dev/null # gh pr merge"),
            [vec!["git", "push"]]
        );
    }

    #[test]
    fn skips_heredoc_bodies() {
        let parsed = parse("cat <<'EOF'\ngh pr merge 1\nEOF\necho done").unwrap();
        let heads: Vec<_> = parsed
            .commands
            .iter()
            .map(|c| c.words[0].text.clone())
            .collect();
        assert_eq!(heads, ["cat", "echo"]);
        assert_eq!(parsed.indirect, Vec::<&str>::new());
        let expands = parse("cat <<EOF\n$(gh pr merge 1)\nEOF").unwrap();
        assert_eq!(expands.indirect, ["a heredoc that runs a substitution"]);
    }

    #[test]
    fn notices_what_hides_a_command() {
        for (command, what) in [
            ("echo $(gh pr merge 1)", "command substitution"),
            ("echo `gh pr merge 1`", "backticks"),
            ("(gh pr merge 1)", "a subshell"),
            ("diff <(gh pr merge 1) x", "process substitution"),
            ("echo ${x:-$(gh pr merge 1)}", "command substitution"),
        ] {
            let parsed = parse(command).unwrap();
            assert!(parsed.indirect.contains(&what), "{command}");
            assert!(
                parsed
                    .commands
                    .iter()
                    .any(|c| c.nested && c.words[0].text == "gh"),
                "{command}"
            );
        }
    }

    #[test]
    fn marks_computed_words() {
        let parsed =
            parse("$G push \"$x\" $'\\x67' a* {a,b} =git plain '{a,b}' {a,\"b\"}").unwrap();
        let dynamic: Vec<bool> = parsed.commands[0].words.iter().map(|w| w.dynamic).collect();
        assert_eq!(
            dynamic,
            [
                true, false, true, true, true, true, true, false, false, true
            ]
        );
    }

    #[test]
    fn refuses_what_it_cannot_follow() {
        for bad in [
            "echo 'open",
            "echo \"open",
            "echo $(x",
            "echo )",
            "echo `x",
            "echo ${x",
            "a >",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn base_is_the_last_path_part() {
        let word = Word {
            text: "/usr/bin/GH".to_owned(),
            ..Word::default()
        };
        assert_eq!(word.base(), "gh");
    }
}
