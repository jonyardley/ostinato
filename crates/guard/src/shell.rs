//! A small shell reader: enough of sh, bash and zsh to find every simple
//! command a Bash tool call runs, at every depth, and to notice what it
//! cannot follow. The guard reads every command with it, and so does the
//! repository's own `gh pr ready` hook in crates/repo-tools, so the two
//! read commands the same way.
//!
//! It knows quotes, escapes, comments, redirections, heredocs, `$(...)`,
//! backticks, subshells and `case`, and splits at `;`, `&&`, `||`, `|`, `&`
//! and newlines. It does not run or expand anything: a word whose value
//! the shell would compute is marked dynamic instead.

/// One shell word after quote removal.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Word {
    /// The text, quotes and escapes removed, expansions left out.
    pub text: String,
    /// Whether the shell computes part of the value: a variable, a
    /// substitution, a pattern, a brace list, ANSI-C quoting or zsh's =cmd.
    pub dynamic: bool,
    /// Whether a computed part or a pattern stood outside double quotes,
    /// so the shell may split or glob it into several words: `$X`,
    /// `$(cmd)`, `${=X}`, `*`, but not `"$X"`.
    pub split: bool,
    /// The characters that stood outside quotes, where a brace list
    /// expands.
    unquoted: String,
    /// Whether an unquoted `[` stood in the word: a pattern, unless the word
    /// is the test command `[` or `[[` itself.
    bracket: bool,
    /// What stood in the word besides plain characters and single quotes.
    quoting: Quoting,
    /// Where the word stands in the command, as character offsets, when
    /// the reader read it from the command itself (not from inside
    /// backticks, which it reads from a copy).
    pub(crate) span: Option<(usize, usize)>,
    /// How much of `text` stood before the first part the shell computes,
    /// in bytes, when part of it is: `"$P"COUNT=` has none, `COUNT="$P"`
    /// all of `COUNT=`. Zero when where cannot be told, as for a brace
    /// list or a pattern.
    pub(crate) dynamic_from: Option<usize>,
}

/// What stood in a word besides plain characters and single quotes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Quoting {
    /// Nothing: the word is text the shell cannot read as anything else.
    #[default]
    Literal,
    /// A double quote, a `$`, a backslash or a backtick.
    Active,
    /// ANSI-C or locale quoting (`$'...'`, `$"..."`), whose text the
    /// reader leaves out.
    Ansi,
}

impl Word {
    /// Whether anything but plain characters and single quotes stood in
    /// the word: a double quote, a `$`, a backslash or a backtick.
    pub(crate) fn active(&self) -> bool {
        self.quoting != Quoting::Literal
    }

    /// Whether ANSI-C or locale quoting (`$'...'`, `$"..."`) stood in the
    /// word, whose text the reader leaves out.
    pub(crate) fn ansi(&self) -> bool {
        self.quoting == Quoting::Ansi
    }

    /// Marks the word computed from here on, keeping where the first
    /// computed part stood.
    fn mark_dynamic(&mut self) {
        self.dynamic = true;
        self.dynamic_from.get_or_insert(self.text.len());
    }

    /// Whether the name a computed assignment word sets is built too: a
    /// computed part stands before its first `=`, or there is no `=`, as
    /// in `"$P"COUNT=` but not `COUNT="$P"`.
    pub(crate) fn name_built(&self) -> bool {
        self.dynamic
            && self
                .text
                .find('=')
                .is_none_or(|eq| self.dynamic_from.is_none_or(|from| from <= eq))
    }

    /// The last part of the word as a path, lowercased: `/usr/bin/gh` is
    /// `gh`.
    #[must_use]
    pub fn base(&self) -> String {
        let trimmed = self.text.trim_end_matches('/');
        trimmed
            .rsplit('/')
            .next()
            .unwrap_or(trimmed)
            .to_ascii_lowercase()
    }
}

/// One redirection of a simple command: the operator, such as `>` or `>>`,
/// and the word it names.
#[derive(Debug, Clone, Default)]
pub struct Redirect {
    pub op: String,
    pub target: Word,
}

impl Redirect {
    /// Whether the redirection writes to the file it names.
    #[must_use]
    pub fn writes(&self) -> bool {
        matches!(
            self.op.as_str(),
            ">" | ">>" | ">|" | "&>" | "&>>" | "<>" | ">&"
        )
    }
}

/// One simple command: its words, its redirections, the separator that
/// ended it, and whether it sits inside a substitution or subshell.
#[derive(Debug, Clone, Default)]
pub struct Simple {
    pub words: Vec<Word>,
    pub redirects: Vec<Redirect>,
    pub nested: bool,
    pub sep: String,
}

/// Every simple command found, at every depth, and what in the command
/// hides what runs.
#[derive(Debug, Default)]
pub struct Parsed {
    pub commands: Vec<Simple>,
    pub indirect: Vec<&'static str>,
    /// Text in the command the shell never expands, as character offsets:
    /// the body of a quoted heredoc, and a backslash with the `$` it
    /// escapes. Only text read from the command itself is kept.
    pub(crate) literal: Vec<(usize, usize)>,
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

/// How deep substitutions, subshells and backticks may nest before the
/// reader gives up. Far beyond anything written by hand, and far short of
/// the depth that would run the reader out of stack.
pub const MAX_DEPTH: usize = 200;

/// Every simple command in `command`, at every depth.
///
/// # Errors
///
/// [`Syntax`] on shell the reader cannot follow, such as an unclosed quote,
/// or nesting deeper than [`MAX_DEPTH`].
pub fn parse(command: &str) -> Result<Parsed, Syntax> {
    let src: Vec<char> = command.chars().collect();
    let mut parsed = Parsed::default();
    Reader::new(&src, false, 0).run(&mut parsed, None)?;
    Ok(parsed)
}

/// Reserved words that may open a command before its own words, and
/// `function`, which may come before a function's name.
const OPENERS: &[&str] = &[
    "!", "{", "then", "else", "elif", "do", "if", "while", "until", "time", "for", "function",
];

/// Reserved words that may come before `case` in the same command.
const BEFORE_CASE: &[&str] = &[
    "!", "{", "then", "else", "elif", "do", "if", "while", "until", "time",
];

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
    /// How many substitutions, subshells or backticks this reader sits in.
    depth: usize,
    heredocs: Vec<Heredoc>,
    /// How many `case ... in` this reader is inside.
    cases: usize,
    /// Whether a `case` pattern, ended by `)`, comes next.
    want_pattern: bool,
    /// Whether `src` is the command itself, so offsets in it are offsets
    /// in the command; false inside backticks.
    spanned: bool,
}

/// Where a word stops when it is the target of a redirection.
const TARGET_STOP: &[char] = &[' ', '\t', '\n', ';', '&', '|', '<', '>', '(', ')'];

/// Redirection operators, longest first so the first match is the right one.
const REDIRECTS: &[&str] = &[
    "&>>", "&>", "<<<", "<<-", "<<", "<>", "<&", ">&", ">>", ">|", "<(", ">(", "<", ">",
];

impl<'a> Reader<'a> {
    fn new(src: &'a [char], nested: bool, depth: usize) -> Self {
        Self {
            src,
            i: 0,
            nested,
            depth,
            heredocs: Vec::new(),
            cases: 0,
            want_pattern: false,
            spanned: true,
        }
    }

    /// A reader for a nested command list, one level deeper.
    fn deeper(&self, src: &'a [char]) -> Result<Self, Syntax> {
        let depth = self.depth + 1;
        if depth > MAX_DEPTH {
            return Err(Syntax::new(format!(
                "substitutions or subshells nested more than {MAX_DEPTH} deep"
            )));
        }
        let mut inner = Self::new(src, true, depth);
        inner.spanned = self.spanned;
        Ok(inner)
    }

    fn peek(&self, ahead: usize) -> Option<char> {
        self.src.get(self.i + ahead).copied()
    }

    /// How many of zsh's `=`, `^`, `~` and `+` flags follow the `$` at the
    /// reader's place.
    fn zsh_flags(&self) -> usize {
        self.src.get(self.i + 1..).map_or(0, |rest| {
            rest.iter()
                .take_while(|c| matches!(c, '=' | '^' | '~' | '+'))
                .count()
        })
    }

    /// Reads a `$` followed by a run of zsh flags and a name, as in `$^=x`.
    fn zsh_flagged(&mut self, word: &mut Word, quoted: bool) -> Result<(), Syntax> {
        let flags = self.zsh_flags();
        let pattern = (1..=flags).any(|at| self.peek(at) == Some('~'));
        if pattern && !quoted {
            return Err(Syntax::new(
                "zsh's $~x, which runs the variable's value as a pattern whose \
                 glob qualifiers can run code. Write the pattern out instead",
            ));
        }
        word.mark_dynamic();
        self.i += 1 + flags;
        while self.peek(0).is_some_and(is_name_char) {
            self.i += 1;
        }
        Ok(())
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
            if self.want_pattern && word.is_none() && !matches!(c, ' ' | '\t' | '\n') {
                if self.esac_ahead() {
                    self.want_pattern = false;
                } else {
                    self.case_pattern(parsed)?;
                    continue;
                }
            }
            match c {
                ' ' | '\t' => {
                    self.finish_word(parsed, &mut cmd, &mut word);
                    self.i += 1;
                }
                '\n' => {
                    self.finish_word(parsed, &mut cmd, &mut word);
                    end_cmd(parsed, &mut cmd, "\n", self.nested);
                    self.i += 1;
                    self.read_heredocs(parsed)?;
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
                    self.finish_word(parsed, &mut cmd, &mut word);
                    self.redirect(parsed, &mut cmd)?;
                }
                '(' => {
                    // `((...))` at the start of a command is arithmetic.
                    if word.is_none()
                        && self.peek(1) == Some('(')
                        && cmd.words.iter().all(|w| OPENERS.contains(&w.text.as_str()))
                        && let Some(end) = self.arith_end(self.i + 2)?
                    {
                        self.i += 2;
                        self.arith(parsed, end)?;
                        continue;
                    }
                    if self.glob_paren(&cmd, word.as_ref()) {
                        return Err(Syntax::new(
                            "a ( straight after a word or among a command's \
                             arguments, which zsh reads as a pattern whose glob \
                             qualifiers, such as e:...: and +cmd, run code. \
                             Quote the parentheses, or use find or ls without \
                             qualifiers",
                        ));
                    }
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
                    let start = self.spanned.then_some((self.i, self.i));
                    let current = word.get_or_insert_with(|| Word {
                        span: start,
                        ..Word::default()
                    });
                    self.word_part(parsed, current)?;
                    if let Some(span) = current.span.as_mut() {
                        span.1 = self.i;
                    }
                }
            }
        }
        if let Some(stop) = stop {
            return Err(Syntax::new(format!("no closing {stop}")));
        }
        self.finish_word(parsed, &mut cmd, &mut word);
        end_cmd(parsed, &mut cmd, "", self.nested);
        Ok(())
    }

    /// Ends the word being read and keeps track of `case`: once a command
    /// reads `case <word> in`, a pattern ended by `)` comes next, and
    /// `esac` closes it.
    fn finish_word(&mut self, parsed: &mut Parsed, cmd: &mut Simple, word: &mut Option<Word>) {
        end_word(cmd, word);
        let start = cmd
            .words
            .iter()
            .position(|w| !BEFORE_CASE.contains(&w.text.as_str()))
            .unwrap_or(cmd.words.len());
        let Some(rest) = cmd.words.get(start..) else {
            return;
        };
        match rest {
            [first, _, last] if first.text == "case" && last.text == "in" && !last.dynamic => {
                end_cmd(parsed, cmd, "", self.nested);
                self.cases += 1;
                self.want_pattern = true;
            }
            [first] if first.text == "esac" && self.cases > 0 => {
                self.cases -= 1;
            }
            _ => {}
        }
    }

    /// Whether the next word is `esac`.
    fn esac_ahead(&self) -> bool {
        self.starts_with("esac")
            && self
                .peek(4)
                .is_none_or(|c| matches!(c, ' ' | '\t' | '\n' | ';' | '&' | '|' | ')'))
    }

    /// Where arithmetic whose body starts at `from`, just after its `((`,
    /// ends: the index past its closing `))`. `None` when the parentheses
    /// close another way, as in `((cmd) )`, which is two subshells.
    ///
    /// # Errors
    ///
    /// [`Syntax`] when a quote, a backslash or a backtick comes before that
    /// is decided. bash skips quotes and escapes when it looks for the
    /// closing `))`, and expands a `$(...)` held in single quotes there;
    /// zsh counts a quoted or escaped `)`, and runs `((echo ')'; cmd; echo
    /// '('))` and `((echo \(; cmd; echo \)))` as nested subshells. The two
    /// read such a line differently, so neither reading can be trusted.
    fn arith_end(&self, from: usize) -> Result<Option<usize>, Syntax> {
        let mut depth = 0_usize;
        let mut at = from;
        while let Some(&c) = self.src.get(at) {
            match c {
                '(' => depth += 1,
                ')' if depth > 0 => depth -= 1,
                ')' => return Ok((self.src.get(at + 1) == Some(&')')).then_some(at + 2)),
                '\'' | '"' | '\\' | '`' => {
                    return Err(Syntax::new(
                        "a quote, backslash or backtick inside `((...))` or \
                         `$((...))`, which bash reads as arithmetic and zsh can \
                         read as nested subshells, so what runs cannot be told. \
                         Take the quotes out of the arithmetic, or use [ ... ] \
                         for a test",
                    ));
                }
                _ => {}
            }
            at += 1;
        }
        Ok(None)
    }

    /// Reads arithmetic up to `end`. Its parentheses only group, but a
    /// substitution in it runs, so that is read like any other.
    fn arith(&mut self, parsed: &mut Parsed, end: usize) -> Result<(), Syntax> {
        let mut scratch = Word::default();
        while self.i + 2 < end {
            match self.peek(0) {
                Some('$') => self.dollar(parsed, &mut scratch, true)?,
                Some('`') => self.backtick(parsed, &mut scratch)?,
                _ => self.i += 1,
            }
        }
        self.i = end;
        Ok(())
    }

    /// Whether the parameter expansion whose body starts here runs its
    /// value: zsh's `${~x}` (a pattern, so glob qualifiers run), zsh flags
    /// `e` or `%` (`${(e)x}` substitutes again, `${(%)x}` expands as a
    /// prompt), or bash's `${x@P}` (a prompt, whose `$(...)` runs).
    fn runs_value(&self) -> bool {
        let body: String = self
            .src
            .get(self.i..)
            .unwrap_or_default()
            .iter()
            .take_while(|c| **c != '}')
            .collect();
        if body.starts_with(['~', '^', '=']) && body.contains('~') {
            return true;
        }
        if let Some(flags) = body.strip_prefix('(') {
            let flags = flags.split(')').next().unwrap_or_default();
            if flags.contains(['e', '%', '~']) {
                return true;
            }
        }
        body.contains("@P")
    }

    /// Whether the `(` about to be read opens a zsh pattern rather than a
    /// subshell: it follows a word with no space, or stands among a
    /// command's arguments. In zsh, `ls *(e:'cmd':)`, `ls x(+f)` and `ls
    /// (a|b)(e{'cmd'})` run code through glob qualifiers; in bash the same
    /// shapes are errors or extended patterns. A function definition
    /// (`name()`, `name ()`), an array (`name=(...)`) and grouping inside
    /// `[[ ]]`, where zsh does not glob, are not patterns.
    fn glob_paren(&self, cmd: &Simple, word: Option<&Word>) -> bool {
        if cmd.words.first().is_some_and(|w| w.text == "[[") {
            return false;
        }
        let empty = {
            let mut at = self.i + 1;
            while matches!(self.src.get(at), Some(' ' | '\t')) {
                at += 1;
            }
            self.src.get(at) == Some(&')')
        };
        let args: Vec<&Word> = cmd
            .words
            .iter()
            .filter(|w| !OPENERS.contains(&w.text.as_str()))
            .collect();
        match word {
            Some(current) => {
                let array = current
                    .text
                    .strip_suffix('=')
                    .map(|name| name.strip_suffix('+').unwrap_or(name))
                    .is_some_and(|name| {
                        !name.is_empty() && name.chars().all(is_name_char) && !current.dynamic
                    });
                !(array || (empty && args.is_empty()))
            }
            None => !(args.is_empty() || (empty && args.len() == 1)),
        }
    }

    /// Reads a `case` pattern up to its closing `)`. A pattern is not a
    /// command, but a substitution in it runs, so it is read like a word.
    fn case_pattern(&mut self, parsed: &mut Parsed) -> Result<(), Syntax> {
        if self.peek(0) == Some('(') {
            self.i += 1;
        }
        let mut open = 0_usize;
        let mut pattern = Word::default();
        loop {
            match self.peek(0) {
                None | Some('\n') => return Err(Syntax::new("a case pattern with no closing )")),
                Some(')') if open == 0 => {
                    self.i += 1;
                    self.want_pattern = false;
                    return Ok(());
                }
                Some(')') => {
                    open -= 1;
                    self.i += 1;
                }
                Some('(') => {
                    open += 1;
                    self.i += 1;
                }
                Some(' ' | '\t' | '|') => self.i += 1,
                Some(_) => self.word_part(parsed, &mut pattern)?,
            }
        }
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
        if op == ";;" && self.peek(0) == Some('&') {
            op.push('&');
            self.i += 1;
        }
        end_word(cmd, word);
        end_cmd(parsed, cmd, &op, self.nested);
        if self.cases > 0 && matches!(op.as_str(), ";;" | ";&" | ";;&") {
            self.want_pattern = true;
        }
    }

    /// Reads a nested command list up to `stop`; its commands count as
    /// nested ones.
    fn nest(&mut self, parsed: &mut Parsed, stop: char) -> Result<(), Syntax> {
        let mut inner = self.deeper(self.src)?;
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
        if matches!(c, '\\' | '"' | '$' | '`') && word.quoting == Quoting::Literal {
            word.quoting = Quoting::Active;
        }
        match c {
            '\\' => {
                let next = self.peek(1);
                self.escaped_dollar(parsed, next);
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
            '`' => {
                self.backtick(parsed, word)?;
            }
            _ => {
                if matches!(c, '*' | '?') || (c == '=' && word.text.is_empty()) {
                    // A pattern, or zsh's =cmd, which expands to a path.
                    word.mark_dynamic();
                }
                if c == '[' {
                    word.bracket = true;
                }
                word.text.push(c);
                word.unquoted.push(c);
                self.i += 1;
            }
        }
        Ok(())
    }

    /// Keeps a backslash at the reader's place, and the `$` after it, as
    /// text the shell never expands, when `next` is that `$`.
    fn escaped_dollar(&self, parsed: &mut Parsed, next: Option<char>) {
        if next == Some('$') && self.spanned {
            parsed.literal.push((self.i, self.i + 2));
        }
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
                    self.escaped_dollar(parsed, self.peek(1));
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
                word.mark_dynamic();
                if self.peek(2) == Some('(')
                    && let Some(end) = self.arith_end(self.i + 3)?
                {
                    self.i += 3;
                    return self.arith(parsed, end);
                }
                parsed.indirect.push("command substitution");
                self.i += 2;
                self.nest(parsed, ')')
            }
            Some('{') => {
                // A parameter expansion. A substitution inside it, as in
                // ${x:-$(cmd)}, is read like any other, so its commands are
                // checked too.
                word.mark_dynamic();
                self.i += 2;
                if self.runs_value() {
                    return Err(Syntax::new(
                        "a parameter expansion that runs the variable's value \
                         as code or a pattern (zsh's ${~x} or ${(e)x}, bash's \
                         ${x@P}). Write the command out instead",
                    ));
                }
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
                word.mark_dynamic();
                word.quoting = Quoting::Ansi;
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
            Some('"') if !quoted => {
                // bash's locale quoting, `$"..."`, translates its text, so
                // the shell may run something other than what is written.
                word.mark_dynamic();
                word.quoting = Quoting::Ansi;
                self.i += 2;
                self.double_quoted(parsed, word)
            }
            Some('~') if !quoted => Err(Syntax::new(
                "zsh's $~x, which runs the variable's value as a pattern whose \
                 glob qualifiers can run code. Write the pattern out instead",
            )),
            // zsh's $=x splits the value, $^x spreads it, $+x tests it, and
            // the flags combine, as in $^=x.
            Some('=' | '^' | '~' | '+')
                if self.peek(1 + self.zsh_flags()).is_some_and(is_name_char) =>
            {
                self.zsh_flagged(word, quoted)
            }
            Some(next) if is_name_char(next) || "@*#?$!-".contains(next) => {
                word.mark_dynamic();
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
        word.mark_dynamic();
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
        let mut reader = self.deeper(&chars)?;
        reader.spanned = false;
        reader.run(parsed, None)
    }

    /// Reads a redirection and its target, which is not a word of the
    /// command but is kept with it. Heredocs are queued to skip once the
    /// line ends.
    fn redirect(&mut self, parsed: &mut Parsed, cmd: &mut Simple) -> Result<(), Syntax> {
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
        if target.bracket {
            target.dynamic = true;
        }
        if (op == "<<" || op == "<<-") && (target.dynamic || target.text.is_empty()) {
            return Err(Syntax::new(
                "a heredoc whose end word is built from a variable",
            ));
        }
        if op == "<<" || op == "<<-" {
            let raw = self.text(start, self.i);
            if raw.contains("\\\n") {
                // The shell joins the lines into the end word, and whether
                // the body then expands depends on quoting this reader does
                // not follow, so every split end word is refused.
                return Err(Syntax::new(
                    "a heredoc end word split by a backslash at the end of a \
                     line, which the shell joins into the end word, so \
                     whether the heredoc body expands cannot be told. Write \
                     the end word on one line",
                ));
            }
            self.heredocs.push(Heredoc {
                delim: target.text,
                strip_tabs: op == "<<-",
                quoted: raw.contains(['\'', '"', '\\']),
            });
        } else if op != "<<<" {
            cmd.redirects.push(Redirect {
                op: op.to_owned(),
                target,
            });
        }
        Ok(())
    }

    /// Skips the bodies of the heredocs opened on the line just read. An
    /// unquoted heredoc expands its body, so a substitution in it counts.
    ///
    /// # Errors
    ///
    /// [`Syntax`] when a backslash-newline in an unquoted body decides
    /// where the body ends. bash and zsh join the two lines before they
    /// look for the end word, so `EO\` and `F` end a body at `EOF`, and
    /// `x\` and `EOF` do not; a reader that compares lines one at a time
    /// gets either wrong, so neither shape is trusted.
    fn read_heredocs(&mut self, parsed: &mut Parsed) -> Result<(), Syntax> {
        for doc in std::mem::take(&mut self.heredocs) {
            let mut body = String::new();
            let from = self.i;
            let mut to = self.i;
            while self.i < self.src.len() {
                let (line, segments) = self.heredoc_line(doc.quoted);
                let ends = |text: &str| {
                    let compared = if doc.strip_tabs {
                        text.trim_start_matches('\t')
                    } else {
                        text
                    };
                    compared == doc.delim
                };
                // Tabs are stripped from each physical line here, though
                // bash strips them only at the start of the joined line: a
                // deliberate over-refusal, against a shell that compares
                // physical lines.
                let physical_end = segments
                    .iter()
                    .any(|&(start, end)| ends(&self.text(start, end)));
                if !segments.is_empty() && (ends(&line) || physical_end) {
                    return Err(Syntax::new(
                        "a heredoc line that ends in a backslash next to its \
                         end word, which the shell joins into one line, so \
                         where the heredoc ends cannot be told. Quote the end \
                         word, or move the backslash",
                    ));
                }
                if ends(&line) {
                    break;
                }
                body.push_str(&line);
                body.push('\n');
                to = self.i;
            }
            if doc.quoted && self.spanned {
                parsed.literal.push((from, to));
            }
            if !doc.quoted && (body.contains("$(") || body.contains('`')) {
                parsed.indirect.push("a heredoc that runs a substitution");
            }
        }
        Ok(())
    }

    /// Reads one line of a heredoc body and steps past its newline. In an
    /// unquoted body a backslash-newline joins the next line on, as the
    /// shell does; the second value holds where each joined physical line
    /// starts and where its newline (or the end of the source) is.
    fn heredoc_line(&mut self, quoted: bool) -> (String, Vec<(usize, usize)>) {
        let mut line = String::new();
        let mut segments = Vec::new();
        let mut joined: Option<usize> = None;
        while let Some(c) = self.peek(0) {
            self.i += 1;
            match c {
                '\n' => {
                    if let Some(start) = joined.take() {
                        segments.push((start, self.i - 1));
                    }
                    break;
                }
                '\\' if !quoted => match self.peek(0) {
                    Some('\n') => {
                        if let Some(start) = joined.take() {
                            segments.push((start, self.i));
                        }
                        self.i += 1;
                        joined = Some(self.i);
                    }
                    Some(next) => {
                        line.push('\\');
                        line.push(next);
                        self.i += 1;
                    }
                    None => line.push('\\'),
                },
                _ => line.push(c),
            }
        }
        if let Some(start) = joined {
            segments.push((start, self.i));
        }
        (line, segments)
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
            done.dynamic_from = Some(0);
        }
        // `[` and `[[` are the test commands; a `[` anywhere else may be a
        // pattern.
        if done.bracket && !matches!(done.unquoted.as_str(), "[" | "[[") {
            done.dynamic = true;
            done.dynamic_from = Some(0);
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
    if !done.words.is_empty() || !done.redirects.is_empty() {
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
    fn a_run_of_zsh_flags_reads_as_computed() {
        for command in ["x $^=B", "x $=^B", "x \"$^=B\"", "x $+^=B"] {
            let parsed = parse(command).unwrap();
            let word = &parsed.commands[0].words[1];
            assert!(word.dynamic, "{command}");
            assert_eq!(word.text, "", "{command}");
        }
        assert!(parse("x $^~B").is_err());
        assert!(parse("x \"$^~B\"").unwrap().commands[0].words[1].dynamic);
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
    fn reads_case_patterns_as_patterns() {
        assert_eq!(
            words("case $x in a|b) echo ab;; (c) echo c ;& *) gh pr view;;& esac"),
            [
                vec!["case", "", "in"],
                vec!["echo", "ab"],
                vec!["echo", "c"],
                vec!["gh", "pr", "view"],
                vec!["esac"]
            ]
        );
        assert_eq!(
            words("case x in\n  a)\n    echo a\n    ;;\nesac\necho after"),
            [
                vec!["case", "x", "in"],
                vec!["echo", "a"],
                vec!["esac"],
                vec!["echo", "after"]
            ]
        );
        // A substitution in a pattern runs, so it is read.
        let parsed = parse("case x in $(gh pr merge 1)) echo;; esac").unwrap();
        assert!(parsed.commands.iter().any(|c| c.words[0].text == "gh"));
        // Outside a case, ) is still unmatched.
        assert!(parse("echo a) b").is_err());
        assert!(parse("case x in a) echo").is_ok());
    }

    #[test]
    fn keeps_redirection_targets() {
        let parsed = parse("echo x > out 2>&1 >> log < in <<< text; > bare").unwrap();
        let first: Vec<(&str, &str)> = parsed.commands[0]
            .redirects
            .iter()
            .map(|r| (r.op.as_str(), r.target.text.as_str()))
            .collect();
        assert_eq!(
            first,
            [(">", "out"), (">&", "1"), (">>", "log"), ("<", "in")]
        );
        assert!(parsed.commands[0].redirects[0].writes());
        assert!(!parsed.commands[0].redirects[3].writes());
        // A redirection with no command is still a command.
        assert_eq!(parsed.commands[1].redirects[0].target.text, "bare");
    }

    #[test]
    fn refuses_nesting_too_deep() {
        let at = |depth: usize, open: &str, close: &str| {
            format!("echo {}x{}", open.repeat(depth), close.repeat(depth))
        };
        assert!(parse(&at(MAX_DEPTH, "$(", ")")).is_ok());
        for (open, close) in [("$(", ")"), ("(", ")"), ("\"$(", ")\"")] {
            assert!(parse(&at(MAX_DEPTH + 1, open, close)).is_err(), "{open}");
            assert!(parse(&at(100_000, open, close)).is_err(), "{open}");
        }
        // Backticks count a level too.
        let ticks =
            |depth: usize| format!("echo `echo {}x{}`", "$(".repeat(depth), ")".repeat(depth));
        assert!(parse(&ticks(MAX_DEPTH - 1)).is_ok());
        assert!(parse(&ticks(MAX_DEPTH)).is_err());
    }

    #[test]
    fn base_is_the_last_path_part() {
        let word = Word {
            text: "/usr/bin/GH".to_owned(),
            ..Word::default()
        };
        assert_eq!(word.base(), "gh");
    }

    #[test]
    fn test_brackets_are_words_and_code_running_patterns_are_refused() {
        let parsed = parse("[ -f x ] && [[ -n y ]]").unwrap();
        assert!(
            parsed
                .commands
                .iter()
                .all(|c| c.words.iter().all(|w| !w.dynamic))
        );
        assert!(parse("ls x[1]").unwrap().commands[0].words[1].dynamic);
        assert!(parse("ls *(e:x:)").is_err());
        assert!(parse("ls a(e{x})").is_err());
        assert!(parse("print ${(e)x}").is_err());
        assert!(parse("print ${~x}").is_err());
        assert!(parse("print $~x").is_err());
        assert!(parse("f() { echo; }").is_ok());
        assert!(parse("xs=(a b)").is_ok());
        assert!(parse("[[ ( -f x ) ]]").is_ok());
    }

    #[test]
    fn a_quoted_parenthesis_does_not_close_arithmetic() {
        // zsh runs some of these as nested subshells, the quotes or escapes
        // inside them, while bash skips the quotes, reads arithmetic and
        // runs the substitution inside it. The two disagree, so a quote, a
        // backslash or a backtick inside `((` or `$((` cannot be read.
        for command in [
            "((echo ')'; gh pr ready 14; echo '('))",
            "echo $((echo ')'; gh pr ready 14; echo '('))",
            "((echo \")\"; gh pr ready 14; echo \"(\"))",
            "(( '))' + $(git send-pack ../r feature:main) + 0 )); echo \\'",
            "(( \"))\" + $(git send-pack ../r feature:main) + 0 )); echo \\\"",
            "echo $(( '))' + $(git send-pack ../r feature:main) + 0 )) \\'",
            "(( echo ')' '$(git send-pack ../r feature:main)' ))",
            "((echo \\(; git send-pack ../r feature:main; echo \\)))",
            "if ((echo \\(; git send-pack ../r feature:main; echo \\))); then :; fi",
            "echo $((echo \\(; git send-pack ../r feature:main; echo \\)))",
            "((true \\(); git send-pack ../r feature:main; (true \\)))",
            "(( `echo 1` + 1 ))",
            "echo $(( \"$n\" + 1 ))",
        ] {
            assert!(parse(command).is_err(), "{command}");
        }
        // Parentheses that close as subshells before any quote are read as
        // subshells, quotes and all.
        let parsed = parse("((cd x) ; echo ')')").unwrap();
        assert_eq!(parsed.indirect, ["a subshell", "a subshell"]);
        // Arithmetic with no quotes in it is still arithmetic.
        for command in [
            "for ((i=0; i<3; i++)); do echo $i; done",
            "echo $(( 2 * (3 + 4) ))",
            "(( n > (m + 1) )) && echo y",
        ] {
            let parsed = parse(command).unwrap();
            assert!(parsed.indirect.is_empty(), "{command}");
        }
    }

    #[test]
    fn words_know_where_they_stand_and_what_stood_in_them() {
        let command = "git commit -m 'a ((' \"b\" c\\d $'e' x=$\"f\" g*";
        let parsed = parse(command).unwrap();
        let words = &parsed.commands[0].words;
        let raw: Vec<String> = words
            .iter()
            .map(|w| {
                let (from, to) = w.span.unwrap();
                command.chars().skip(from).take(to - from).collect()
            })
            .collect();
        assert_eq!(
            raw,
            [
                "git", "commit", "-m", "'a (('", "\"b\"", "c\\d", "$'e'", "x=$\"f\"", "g*"
            ]
        );
        let active: Vec<bool> = words.iter().map(Word::active).collect();
        assert_eq!(
            active,
            [false, false, false, false, true, true, true, true, false]
        );
        let ansi: Vec<bool> = words.iter().map(Word::ansi).collect();
        assert_eq!(
            ansi,
            [false, false, false, false, false, false, true, true, false]
        );
        // Inside backticks the reader reads a copy, so no offsets.
        let parsed = parse("echo `git log x`").unwrap();
        assert!(
            parsed
                .commands
                .iter()
                .filter(|c| c.nested)
                .flat_map(|c| &c.words)
                .all(|w| w.span.is_none())
        );
        // Inside `$(...)` the offsets are the command's own.
        let command = "echo $(git log 'y')";
        let parsed = parse(command).unwrap();
        let (from, to) = parsed.commands[0].words[2].span.unwrap();
        assert_eq!(command.get(from..to), Some("'y'"));
    }

    #[test]
    fn locale_quoting_makes_a_word_dynamic() {
        let parsed = parse("$\"gh\" pr ready 14").unwrap();
        assert!(parsed.commands[0].words[0].dynamic);
        assert_eq!(parsed.commands[0].words[0].text, "gh");
        let parsed = parse("gh pr $\"ready\" 14").unwrap();
        assert!(parsed.commands[0].words[2].dynamic);
        // Inside double quotes, `$"` is a dollar sign and the closing
        // quote.
        let parsed = parse("echo \"cost $\"").unwrap();
        assert_eq!(parsed.commands[0].words[1].text, "cost $");
        assert!(!parsed.commands[0].words[1].dynamic);
    }

    fn heads(command: &str) -> Vec<String> {
        parse(command)
            .unwrap()
            .commands
            .iter()
            .map(|c| c.words[0].text.clone())
            .collect()
    }

    #[test]
    fn a_carriage_return_is_part_of_a_word() {
        // bash and zsh read `\r#` as one word, so the `#` opens no comment
        // and the command after `;` runs.
        assert_eq!(
            words("echo hi \r# ; gh pr merge 1"),
            [vec!["echo", "hi", "\r#"], vec!["gh", "pr", "merge", "1"]]
        );
        assert_eq!(words("gh\r pr"), [vec!["gh\r", "pr"]]);
        // A heredoc's end word takes the carriage return too, and only a
        // line that matches it with the carriage return ends the body.
        assert_eq!(
            heads("cat <<EOF\r\nEOF\nx\nEOF\r\ngh pr merge 1"),
            ["cat", "gh"]
        );
        assert_eq!(heads("cat >out\r# ; gh pr merge 1"), ["cat", "gh"]);
        // A case pattern ends at `)`, not at a carriage return.
        let parsed = parse("case x in a\r) gh pr merge 1;; esac").unwrap();
        assert!(
            parsed
                .commands
                .iter()
                .any(|c| c.words.first().is_some_and(|w| w.text == "gh"))
        );
    }

    fn refused_as_heredoc(command: &str) -> bool {
        parse(command).is_err_and(|e| e.to_string().contains("heredoc"))
    }

    #[test]
    fn an_unquoted_heredoc_joins_a_backslash_newline() {
        // `EO\` and `F` join into the end word, so bash runs the next line.
        assert!(refused_as_heredoc("cat <<EOF\nEO\\\nF\ngh pr merge 1\nEOF"));
        // `x\` and `EOF` join into `xEOF`, so the body goes on in bash.
        assert!(refused_as_heredoc(
            "cat <<EOF\nx\\\nEOF\n: <<'Q'\nEOF\ngh pr merge 1\nQ"
        ));
        // With tabs stripped, a joined line still counts.
        assert!(refused_as_heredoc(
            "cat <<-EOF\n\tEO\\\nF\ngh pr merge 1\n\tEOF"
        ));
        // bash strips tabs only at the start of the joined line, so it
        // reads this body on to the last `EOF`; refusing it is deliberate.
        assert!(refused_as_heredoc(
            "cat <<-EOF\n\tx\\\n\tEOF\necho more\nEOF"
        ));
        // A substitution split by a backslash-newline still runs.
        let parsed = parse("cat <<EOF\n$\\\n(gh pr merge 1)\nEOF").unwrap();
        assert_eq!(parsed.indirect, ["a heredoc that runs a substitution"]);
        // An ordinary continuation in a body is fine.
        assert_eq!(
            heads("cat <<EOF\nfoo \\\nbar\nEOF\necho done"),
            ["cat", "echo"]
        );
        // An escaped backslash does not continue the line.
        assert_eq!(heads("cat <<EOF\nx\\\\\nEOF\necho done"), ["cat", "echo"]);
        // A quoted heredoc never joins lines.
        assert_eq!(heads("cat <<'EOF'\nx\\\nEOF\necho done"), ["cat", "echo"]);
    }

    #[test]
    fn a_heredoc_end_word_split_by_a_backslash_newline_is_refused() {
        // The shell joins `EO\` newline `F` into the end word `EOF`.
        assert!(refused_as_heredoc("cat <<EO\\\nF\n$(gh pr merge 1)\nEOF"));
        // A double-quoted end word split the same way is refused too.
        assert!(refused_as_heredoc(
            "cat <<\"EO\\\nF\"\n$(gh pr merge 1)\nEOF"
        ));
    }
}
