//! Shell command-line grammar (lot 13a). Pure: `core` only, no allocation, no `unsafe`; tested on the host.
//!
//! ```text
//! line     = pipeline { ( ";" | "&&" | "||" ) pipeline } [ ";" ]
//! pipeline = stage { "|" stage }
//! stage    = { word | redirection }          (at least one word or redirection)
//! redirection = ( "<" | ">" | ">>" ) word
//! ```
//! `;`, `&&` and `||` are run strictly left to right: the next pipeline runs after `;` always, after `&&` if the last status
//! was 0, after `||` if it was not. Because a skipped pipeline leaves the status alone, this is exactly the usual left
//! associativity (`a || b && c` is `(a || b) && c`) with `;` the weakest. `|` binds tighter than all of them.
//!
//! Words keep their raw bytes (quotes included) as a range of the line: expansion happens at run time, after the previous
//! pipelines have set `$?` and the variables (`expand`). Quoting: `'...'` is literal; `"..."` expands `$` and honours
//! `\\ \" \$`; outside quotes a backslash escapes the next byte; `#` at the start of a word begins a comment.
//! Not supported in v1, and rejected rather than ignored: `&` (background), unterminated quotes, empty commands, a trailing
//! `|`, `&&` or `||`. There is no word splitting and no globbing: one word is always one argument, even when it expands to
//! nothing or to text containing spaces.
#![allow(dead_code)]

pub const MAX_ARGS: usize = 12;
pub const MAX_REDIRS: usize = 4;
pub const MAX_STAGES: usize = 6;
pub const MAX_LINE: usize = 1024;

pub const VAR_COUNT: usize = 16;
pub const NAME_MAX: usize = 16;
pub const VALUE_MAX: usize = 96;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Word {
    pub start: u16,
    pub end: u16,
}

impl Word {
    pub fn raw<'a>(&self, line: &'a [u8]) -> &'a [u8] {
        &line[self.start as usize..self.end as usize]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RedirKind {
    /// `< file`
    In,
    /// `> file` (truncates)
    Out,
    /// `>> file` (appends)
    Append,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Redir {
    pub kind: RedirKind,
    pub target: Word,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stage {
    pub args: [Word; MAX_ARGS],
    pub argc: usize,
    pub redirs: [Redir; MAX_REDIRS],
    pub redirc: usize,
}

impl Stage {
    const EMPTY: Stage = Stage {
        args: [Word { start: 0, end: 0 }; MAX_ARGS],
        argc: 0,
        redirs: [Redir { kind: RedirKind::In, target: Word { start: 0, end: 0 } }; MAX_REDIRS],
        redirc: 0,
    };

    pub fn args(&self) -> &[Word] {
        &self.args[..self.argc]
    }

    pub fn redirs(&self) -> &[Redir] {
        &self.redirs[..self.redirc]
    }
}

/// What follows a pipeline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Connector {
    /// End of the line.
    End,
    Seq,
    And,
    Or,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pipeline {
    pub stages: [Stage; MAX_STAGES],
    pub count: usize,
    /// The connector after this pipeline.
    pub next: Connector,
}

impl Pipeline {
    pub fn stages(&self) -> &[Stage] {
        &self.stages[..self.count]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParseError {
    /// An operator where a command was expected, an operator with nothing after it, a redirection without a target, `&`.
    Syntax,
    UnterminatedQuote,
    /// More words, redirections or pipeline stages than the fixed limits, or a line longer than `MAX_LINE`.
    TooMany,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Token {
    Word(Word),
    Pipe,
    And,
    Or,
    Semi,
    In,
    Out,
    Append,
    End,
}

fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\r' | b'\n')
}

/// The next token at or after `at`, and the position after it.
fn token(line: &[u8], mut at: usize) -> Result<(Token, usize), ParseError> {
    while at < line.len() && is_space(line[at]) {
        at += 1;
    }
    if at >= line.len() {
        return Ok((Token::End, at));
    }
    let byte = line[at];
    let next = line.get(at + 1).copied();
    match byte {
        b'#' => return Ok((Token::End, line.len())),
        b'|' if next == Some(b'|') => return Ok((Token::Or, at + 2)),
        b'|' => return Ok((Token::Pipe, at + 1)),
        b'&' if next == Some(b'&') => return Ok((Token::And, at + 2)),
        b'&' => return Err(ParseError::Syntax),
        b';' => return Ok((Token::Semi, at + 1)),
        b'<' => return Ok((Token::In, at + 1)),
        b'>' if next == Some(b'>') => return Ok((Token::Append, at + 2)),
        b'>' => return Ok((Token::Out, at + 1)),
        _ => {}
    }
    let start = at;
    while at < line.len() {
        match line[at] {
            b if is_space(b) => break,
            b'|' | b'&' | b';' | b'<' | b'>' => break,
            b'\\' => {
                if at + 1 >= line.len() {
                    return Err(ParseError::Syntax);
                }
                at += 2;
            }
            b'\'' => match line[at + 1..].iter().position(|&b| b == b'\'') {
                Some(close) => at += close + 2,
                None => return Err(ParseError::UnterminatedQuote),
            },
            b'"' => {
                let mut i = at + 1;
                loop {
                    match line.get(i) {
                        None => return Err(ParseError::UnterminatedQuote),
                        Some(b'\\') => i += 2,
                        Some(b'"') => break,
                        Some(_) => i += 1,
                    }
                }
                at = i + 1;
            }
            _ => at += 1,
        }
    }
    if at > line.len() {
        return Err(ParseError::UnterminatedQuote);
    }
    Ok((Token::Word(Word { start: start as u16, end: at as u16 }), at))
}

/// Parses the pipeline that starts at `from`. Returns it and the position after its connector; `None` instead of a pipeline
/// when only blanks, a comment or the final `;` are left. Call again with the returned position until `None`.
pub fn next_pipeline(line: &[u8], from: usize) -> Result<Option<(Pipeline, usize)>, ParseError> {
    if line.len() > MAX_LINE {
        return Err(ParseError::TooMany);
    }
    let mut pipeline = Pipeline { stages: [Stage::EMPTY; MAX_STAGES], count: 0, next: Connector::End };
    let mut at = from;
    let mut stage = Stage::EMPTY;
    let mut started = false; // the current stage has a word or a redirection
    let mut pending_redirect: Option<RedirKind> = None;
    loop {
        let (tok, after) = token(line, at)?;
        match tok {
            Token::Word(word) => {
                if let Some(kind) = pending_redirect.take() {
                    if stage.redirc == MAX_REDIRS {
                        return Err(ParseError::TooMany);
                    }
                    stage.redirs[stage.redirc] = Redir { kind, target: word };
                    stage.redirc += 1;
                } else {
                    if stage.argc == MAX_ARGS {
                        return Err(ParseError::TooMany);
                    }
                    stage.args[stage.argc] = word;
                    stage.argc += 1;
                }
                started = true;
            }
            Token::In | Token::Out | Token::Append => {
                if pending_redirect.is_some() {
                    return Err(ParseError::Syntax);
                }
                pending_redirect = Some(match tok {
                    Token::In => RedirKind::In,
                    Token::Out => RedirKind::Out,
                    _ => RedirKind::Append,
                });
                started = true;
            }
            Token::End | Token::Semi | Token::And | Token::Or | Token::Pipe => {
                if pending_redirect.is_some() {
                    return Err(ParseError::Syntax);
                }
                if !started {
                    // nothing before the operator: only the end of the line may be empty (a closing `;` is consumed by `finish`)
                    if pipeline.count == 0 && matches!(tok, Token::End) {
                        return Ok(None);
                    }
                    return Err(ParseError::Syntax);
                }
                if pipeline.count == MAX_STAGES {
                    return Err(ParseError::TooMany);
                }
                pipeline.stages[pipeline.count] = stage;
                pipeline.count += 1;
                stage = Stage::EMPTY;
                started = false;
                match tok {
                    Token::Pipe => {}
                    Token::End => return Ok(Some((pipeline, after))),
                    Token::Semi => {
                        pipeline.next = Connector::Seq;
                        return finish(line, pipeline, after);
                    }
                    Token::And => {
                        pipeline.next = Connector::And;
                        return finish(line, pipeline, after);
                    }
                    _ => {
                        pipeline.next = Connector::Or;
                        return finish(line, pipeline, after);
                    }
                }
            }
        }
        at = after;
    }
}

/// After `;`, `&&` or `||`: `&&` and `||` need a pipeline behind them; `;` may end the line.
fn finish(line: &[u8], mut pipeline: Pipeline, after: usize) -> Result<Option<(Pipeline, usize)>, ParseError> {
    if token(line, after)?.0 == Token::End {
        if pipeline.next == Connector::Seq {
            pipeline.next = Connector::End;
        } else {
            return Err(ParseError::Syntax);
        }
    }
    Ok(Some((pipeline, after)))
}

/// Checks the whole line before anything runs, so a syntax error late in the line does not leave the early part executed.
/// "Syntax" includes a malformed `${...}`: it is wrong whatever the variables hold. What depends on the values (a word that
/// expands to too much) can only be found when the pipeline runs.
pub fn validate(line: &[u8]) -> Result<(), ParseError> {
    let mut at = 0;
    let vars = Vars::new();
    let mut scratch = [0u8; MAX_LINE];
    while let Some((pipeline, next)) = next_pipeline(line, at)? {
        for stage in pipeline.stages() {
            for word in stage.args().iter().chain(stage.redirs().iter().map(|r| &r.target)) {
                if expand(word.raw(line), &vars, 0, &mut scratch) == Err(ExpandError::BadSubstitution) {
                    return Err(ParseError::Syntax);
                }
            }
        }
        at = next;
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------------------- variables

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExpandError {
    /// The expanded word does not fit the output buffer.
    TooLong,
    /// `${` without `}` or with a bad name.
    BadSubstitution,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SetError {
    BadName,
    NameTooLong,
    ValueTooLong,
    TableFull,
}

pub struct Vars {
    names: [[u8; NAME_MAX]; VAR_COUNT],
    name_len: [u8; VAR_COUNT],
    values: [[u8; VALUE_MAX]; VAR_COUNT],
    value_len: [u8; VAR_COUNT],
}

pub fn is_name(name: &[u8]) -> bool {
    !name.is_empty() && !name[0].is_ascii_digit() && name.iter().all(|&b| b.is_ascii_alphanumeric() || b == b'_')
}

impl Vars {
    pub const fn new() -> Vars {
        Vars { names: [[0; NAME_MAX]; VAR_COUNT], name_len: [0; VAR_COUNT], values: [[0; VALUE_MAX]; VAR_COUNT], value_len: [0; VAR_COUNT] }
    }

    fn find(&self, name: &[u8]) -> Option<usize> {
        (0..VAR_COUNT).find(|&i| self.name_len[i] != 0 && &self.names[i][..self.name_len[i] as usize] == name)
    }

    pub fn get(&self, name: &[u8]) -> &[u8] {
        match self.find(name) {
            Some(i) => &self.values[i][..self.value_len[i] as usize],
            None => b"",
        }
    }

    pub fn set(&mut self, name: &[u8], value: &[u8]) -> Result<(), SetError> {
        if !is_name(name) {
            return Err(SetError::BadName);
        }
        if name.len() > NAME_MAX {
            return Err(SetError::NameTooLong);
        }
        if value.len() > VALUE_MAX {
            return Err(SetError::ValueTooLong);
        }
        let slot = match self.find(name) {
            Some(i) => i,
            None => (0..VAR_COUNT).find(|&i| self.name_len[i] == 0).ok_or(SetError::TableFull)?,
        };
        self.names[slot][..name.len()].copy_from_slice(name);
        self.name_len[slot] = name.len() as u8;
        self.values[slot][..value.len()].copy_from_slice(value);
        self.value_len[slot] = value.len() as u8;
        Ok(())
    }
}

/// `NAME=value` as a single word: the name and the raw (still quoted) value. The `=` must be unquoted.
pub fn split_assignment(raw: &[u8]) -> Option<(&[u8], &[u8])> {
    let equals = raw.iter().position(|&b| b == b'=')?;
    is_name(&raw[..equals]).then(|| (&raw[..equals], &raw[equals + 1..]))
}

struct Out<'a> {
    buffer: &'a mut [u8],
    len: usize,
}

impl Out<'_> {
    fn push(&mut self, bytes: &[u8]) -> Result<(), ExpandError> {
        if self.len + bytes.len() > self.buffer.len() {
            return Err(ExpandError::TooLong);
        }
        self.buffer[self.len..self.len + bytes.len()].copy_from_slice(bytes);
        self.len += bytes.len();
        Ok(())
    }
}

fn push_status(out: &mut Out, status: i64) -> Result<(), ExpandError> {
    let mut digits = [0u8; 20];
    let mut at = digits.len();
    let mut value = status.unsigned_abs();
    loop {
        at -= 1;
        digits[at] = b'0' + (value % 10) as u8;
        value /= 10;
        if value == 0 {
            break;
        }
    }
    if status < 0 {
        out.push(b"-")?;
    }
    out.push(&digits[at..])
}

/// A `$` at `raw[at]`: appends its expansion and returns the position after it. A `$` not followed by a name, `?` or `{`
/// stays a literal `$`.
fn dollar(raw: &[u8], at: usize, vars: &Vars, status: i64, out: &mut Out) -> Result<usize, ExpandError> {
    match raw.get(at + 1) {
        Some(b'?') => {
            push_status(out, status)?;
            Ok(at + 2)
        }
        Some(b'{') => {
            let close = raw[at + 2..].iter().position(|&b| b == b'}').ok_or(ExpandError::BadSubstitution)?;
            let name = &raw[at + 2..at + 2 + close];
            if !is_name(name) {
                return Err(ExpandError::BadSubstitution);
            }
            out.push(vars.get(name))?;
            Ok(at + 3 + close)
        }
        Some(&b) if b.is_ascii_alphabetic() || b == b'_' => {
            let len = raw[at + 1..].iter().take_while(|&&b| b.is_ascii_alphanumeric() || b == b'_').count();
            out.push(vars.get(&raw[at + 1..at + 1 + len]))?;
            Ok(at + 1 + len)
        }
        _ => {
            out.push(b"$")?;
            Ok(at + 1)
        }
    }
}

/// Expands a raw word into `buffer`: removes the quotes, substitutes `$name`, `${name}` and `$?` (not inside single quotes).
/// An unset variable is the empty string. Returns the length written; too long is an error, never a truncation.
pub fn expand(raw: &[u8], vars: &Vars, status: i64, buffer: &mut [u8]) -> Result<usize, ExpandError> {
    let mut out = Out { buffer, len: 0 };
    let mut at = 0;
    while at < raw.len() {
        match raw[at] {
            b'\\' => {
                if let Some(&escaped) = raw.get(at + 1) {
                    out.push(&[escaped])?;
                }
                at += 2;
            }
            b'\'' => {
                let close = raw[at + 1..].iter().position(|&b| b == b'\'').unwrap_or(raw.len() - at - 1);
                out.push(&raw[at + 1..at + 1 + close])?;
                at += close + 2;
            }
            b'"' => {
                at += 1;
                while at < raw.len() && raw[at] != b'"' {
                    match raw[at] {
                        b'\\' if matches!(raw.get(at + 1), Some(b'\\' | b'"' | b'$')) => {
                            out.push(&[raw[at + 1]])?;
                            at += 2;
                        }
                        b'$' => at = dollar(raw, at, vars, status, &mut out)?,
                        b => {
                            out.push(&[b])?;
                            at += 1;
                        }
                    }
                }
                at += 1;
            }
            b'$' => at = dollar(raw, at, vars, status, &mut out)?,
            b => {
                out.push(&[b])?;
                at += 1;
            }
        }
    }
    Ok(out.len)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pipelines(line: &str) -> Result<std::vec::Vec<Pipeline>, ParseError> {
        let mut found = std::vec::Vec::new();
        let mut at = 0;
        while let Some((pipeline, next)) = next_pipeline(line.as_bytes(), at)? {
            found.push(pipeline);
            at = next;
        }
        Ok(found)
    }

    fn words(line: &str, stage: &Stage) -> std::vec::Vec<std::string::String> {
        stage.args().iter().map(|w| std::string::String::from_utf8_lossy(w.raw(line.as_bytes())).into_owned()).collect()
    }

    fn expanded(raw: &str, vars: &Vars, status: i64) -> Result<std::string::String, ExpandError> {
        let mut buffer = [0u8; 64];
        let len = expand(raw.as_bytes(), vars, status, &mut buffer)?;
        Ok(std::string::String::from_utf8_lossy(&buffer[..len]).into_owned())
    }

    #[test]
    fn simple_command() {
        let line = "echo a  b";
        let p = pipelines(line).unwrap();
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].count, 1);
        assert_eq!(words(line, &p[0].stages[0]), ["echo", "a", "b"]);
        assert_eq!(p[0].next, Connector::End);
    }

    #[test]
    fn blank_and_comment_lines_are_empty() {
        for line in ["", "   ", "# nothing", "  # nothing ; at && all"] {
            assert_eq!(pipelines(line).unwrap().len(), 0, "{line:?}");
        }
    }

    #[test]
    fn comment_ends_the_line_but_only_at_a_word_start() {
        let line = "echo a#b # gone";
        let p = pipelines(line).unwrap();
        assert_eq!(words(line, &p[0].stages[0]), ["echo", "a#b"]);
    }

    #[test]
    fn pipe_binds_tighter_than_connectors() {
        let line = "a | b | c && d | e ; f";
        let p = pipelines(line).unwrap();
        assert_eq!(p.iter().map(|x| x.count).collect::<std::vec::Vec<_>>(), [3, 2, 1]);
        assert_eq!(p.iter().map(|x| x.next).collect::<std::vec::Vec<_>>(), [Connector::And, Connector::Seq, Connector::End]);
    }

    #[test]
    fn connectors_are_reported_in_order() {
        let p = pipelines("a ; b && c || d").unwrap();
        assert_eq!(p.iter().map(|x| x.next).collect::<std::vec::Vec<_>>(), [Connector::Seq, Connector::And, Connector::Or, Connector::End]);
    }

    #[test]
    fn trailing_semicolon_is_allowed_but_not_other_connectors() {
        assert_eq!(pipelines("a;").unwrap().len(), 1);
        assert_eq!(pipelines("a ; b ;").unwrap().len(), 2);
        assert_eq!(pipelines("a ;").unwrap()[0].next, Connector::End);
        for line in ["a &&", "a ||", "a |", "a && ;", "a ; &&"] {
            assert_eq!(pipelines(line), Err(ParseError::Syntax), "{line:?}");
        }
    }

    #[test]
    fn empty_commands_are_rejected() {
        for line in [";", "; a", "&& a", "| a", "a | | b", "a ;; b", "a && && b", "a || ; b", "|"] {
            assert_eq!(pipelines(line), Err(ParseError::Syntax), "{line:?}");
        }
    }

    #[test]
    fn background_is_rejected() {
        for line in ["a &", "a & b", "&"] {
            assert_eq!(pipelines(line), Err(ParseError::Syntax), "{line:?}");
        }
    }

    #[test]
    fn redirections() {
        let line = "cat < in > out >> log arg";
        let p = pipelines(line).unwrap();
        let stage = &p[0].stages[0];
        assert_eq!(words(line, stage), ["cat", "arg"]);
        let kinds: std::vec::Vec<_> = stage.redirs().iter().map(|r| (r.kind, std::string::String::from_utf8_lossy(r.target.raw(line.as_bytes())).into_owned())).collect();
        assert_eq!(kinds, [(RedirKind::In, "in".into()), (RedirKind::Out, "out".into()), (RedirKind::Append, "log".into())]);
    }

    #[test]
    fn redirection_needs_a_target_that_is_a_word() {
        for line in ["cat >", "cat > | b", "cat > > f", "cat < ; b", "cat >> && b", "cat <"] {
            assert_eq!(pipelines(line), Err(ParseError::Syntax), "{line:?}");
        }
    }

    #[test]
    fn redirection_alone_is_a_command() {
        let line = "> f";
        let p = pipelines(line).unwrap();
        assert_eq!(p[0].stages[0].argc, 0);
        assert_eq!(p[0].stages[0].redirc, 1);
    }

    #[test]
    fn operators_need_no_spaces() {
        let line = "a>f|b;c&&d||e";
        let p = pipelines(line).unwrap();
        assert_eq!(p.len(), 4);
        assert_eq!(p[0].count, 2);
        assert_eq!(p[0].stages[0].redirc, 1);
    }

    #[test]
    fn quotes_hide_operators_and_spaces() {
        let line = "echo 'a ; b' \"c | d\" e\\ f";
        let p = pipelines(line).unwrap();
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].stages[0].argc, 4);
        assert_eq!(words(line, &p[0].stages[0])[3], "e\\ f");
    }

    #[test]
    fn unterminated_quotes_and_dangling_backslash() {
        for line in ["echo 'abc", "echo \"abc", "echo \"abc\\\"", "echo a\\"] {
            assert!(matches!(pipelines(line), Err(ParseError::UnterminatedQuote | ParseError::Syntax)), "{line:?}");
        }
        assert_eq!(pipelines("echo 'abc"), Err(ParseError::UnterminatedQuote));
        assert_eq!(pipelines("echo \"abc"), Err(ParseError::UnterminatedQuote));
    }

    #[test]
    fn empty_quoted_word_is_an_argument() {
        let line = "echo '' \"\"";
        let p = pipelines(line).unwrap();
        assert_eq!(p[0].stages[0].argc, 3);
    }

    #[test]
    fn limits_are_errors_not_truncations() {
        let many_args = "x ".repeat(MAX_ARGS + 1);
        assert_eq!(pipelines(&many_args), Err(ParseError::TooMany));
        assert_eq!(pipelines(&"x ".repeat(MAX_ARGS)).unwrap().len(), 1);
        let many_stages = vec!["x"; MAX_STAGES + 1].join(" | ");
        assert_eq!(pipelines(&many_stages), Err(ParseError::TooMany));
        assert_eq!(pipelines(&vec!["x"; MAX_STAGES].join(" | ")).unwrap()[0].count, MAX_STAGES);
        let many_redirs = "x > a > b > c > d > e";
        assert_eq!(pipelines(many_redirs), Err(ParseError::TooMany));
        assert_eq!(pipelines("x > a > b > c > d").unwrap().len(), 1);
        assert_eq!(pipelines(&"a".repeat(MAX_LINE + 1)), Err(ParseError::TooMany));
    }

    #[test]
    fn validate_rejects_a_malformed_substitution_before_anything_runs() {
        assert_eq!(validate(b"echo A ; echo ${"), Err(ParseError::Syntax));
        assert_eq!(validate(b"echo A ; echo ${}"), Err(ParseError::Syntax));
        assert_eq!(validate(b"echo A ; echo x > ${1a}"), Err(ParseError::Syntax));
        assert_eq!(validate(b"echo '${' \"$x\" ${name}"), Ok(()));
        assert_eq!(validate(b"echo \"${"), Err(ParseError::UnterminatedQuote));
    }

    #[test]
    fn validate_sees_the_whole_line() {
        assert_eq!(validate(b"echo ok ; echo ok && |"), Err(ParseError::Syntax));
        assert_eq!(validate(b"echo ok ; echo ok"), Ok(()));
        assert_eq!(validate(b""), Ok(()));
    }

    #[test]
    fn word_ranges_never_leave_the_line() {
        let line = "echo \"a b\" 'c' d>e";
        for p in pipelines(line).unwrap() {
            for stage in p.stages() {
                for w in stage.args().iter().chain(stage.redirs().iter().map(|r| &r.target)) {
                    assert!(w.start < w.end && w.end as usize <= line.len());
                }
            }
        }
    }

    // ---- expansion

    #[test]
    fn expansion_of_status_and_variables() {
        let mut vars = Vars::new();
        vars.set(b"x", b"hello").unwrap();
        assert_eq!(expanded("$?", &vars, 0).unwrap(), "0");
        assert_eq!(expanded("$?", &vars, 127).unwrap(), "127");
        assert_eq!(expanded("$?", &vars, -9).unwrap(), "-9");
        assert_eq!(expanded("$x", &vars, 0).unwrap(), "hello");
        assert_eq!(expanded("a${x}b", &vars, 0).unwrap(), "ahellob");
        assert_eq!(expanded("$x$x", &vars, 0).unwrap(), "hellohello");
        assert_eq!(expanded("$xy", &vars, 0).unwrap(), "");
        assert_eq!(expanded("$unset", &vars, 0).unwrap(), "");
    }

    #[test]
    fn single_quotes_do_not_expand_double_quotes_do() {
        let mut vars = Vars::new();
        vars.set(b"x", b"v").unwrap();
        assert_eq!(expanded("'$x $?'", &vars, 3).unwrap(), "$x $?");
        assert_eq!(expanded("\"$x $?\"", &vars, 3).unwrap(), "v 3");
        assert_eq!(expanded("\"a\\$x\"", &vars, 3).unwrap(), "a$x");
        assert_eq!(expanded("\"a\\\"b\"", &vars, 0).unwrap(), "a\"b");
        assert_eq!(expanded("\\$x", &vars, 0).unwrap(), "$x");
        assert_eq!(expanded("a\\ b", &vars, 0).unwrap(), "a b");
        assert_eq!(expanded("'a'\"b\"c", &vars, 0).unwrap(), "abc");
    }

    #[test]
    fn lone_dollar_is_literal() {
        let vars = Vars::new();
        assert_eq!(expanded("$", &vars, 0).unwrap(), "$");
        assert_eq!(expanded("a$ b", &vars, 0).unwrap(), "a$ b");
        assert_eq!(expanded("$1", &vars, 0).unwrap(), "$1");
    }

    #[test]
    fn bad_substitution_and_overflow() {
        let vars = Vars::new();
        assert_eq!(expanded("${x", &vars, 0), Err(ExpandError::BadSubstitution));
        assert_eq!(expanded("${}", &vars, 0), Err(ExpandError::BadSubstitution));
        assert_eq!(expanded("${1a}", &vars, 0), Err(ExpandError::BadSubstitution));
        let mut small = [0u8; 4];
        assert_eq!(expand(b"abcd", &vars, 0, &mut small), Ok(4));
        assert_eq!(expand(b"abcde", &vars, 0, &mut small), Err(ExpandError::TooLong));
        assert_eq!(expand(b"$?$?$?", &vars, 12345, &mut small), Err(ExpandError::TooLong));
    }

    #[test]
    fn variable_table() {
        let mut vars = Vars::new();
        assert_eq!(vars.set(b"1a", b"x"), Err(SetError::BadName));
        assert_eq!(vars.set(b"", b"x"), Err(SetError::BadName));
        assert_eq!(vars.set(b"a-b", b"x"), Err(SetError::BadName));
        assert_eq!(vars.set(&[b'a'; NAME_MAX + 1], b"x"), Err(SetError::NameTooLong));
        assert_eq!(vars.set(b"a", &[b'v'; VALUE_MAX + 1]), Err(SetError::ValueTooLong));
        assert_eq!(vars.set(b"a", &[b'v'; VALUE_MAX]), Ok(()));
        assert_eq!(vars.get(b"a").len(), VALUE_MAX);
        // overwriting reuses the slot: the table does not fill up by reassigning
        for i in 0..100 {
            assert_eq!(vars.set(b"a", std::format!("{i}").as_bytes()), Ok(()));
        }
        assert_eq!(vars.get(b"a"), b"99");
        for i in 1..VAR_COUNT {
            assert_eq!(vars.set(std::format!("v{i}").as_bytes(), b"x"), Ok(()));
        }
        assert_eq!(vars.set(b"extra", b"x"), Err(SetError::TableFull));
        assert_eq!(vars.set(b"v1", b"y"), Ok(()));
        assert_eq!(vars.get(b"v1"), b"y");
        assert_eq!(vars.get(b"extra"), b"");
    }

    #[test]
    fn a_name_prefix_is_not_the_name() {
        let mut vars = Vars::new();
        vars.set(b"ab", b"long").unwrap();
        vars.set(b"a", b"short").unwrap();
        assert_eq!(vars.get(b"a"), b"short");
        assert_eq!(vars.get(b"ab"), b"long");
        assert_eq!(vars.get(b"abc"), b"");
    }

    #[test]
    fn assignment_words() {
        assert_eq!(split_assignment(b"x=1"), Some((&b"x"[..], &b"1"[..])));
        assert_eq!(split_assignment(b"x="), Some((&b"x"[..], &b""[..])));
        assert_eq!(split_assignment(b"x='a b'"), Some((&b"x"[..], &b"'a b'"[..])));
        assert_eq!(split_assignment(b"a=b=c"), Some((&b"a"[..], &b"b=c"[..])));
        assert_eq!(split_assignment(b"=1"), None);
        assert_eq!(split_assignment(b"1x=1"), None);
        assert_eq!(split_assignment(b"x"), None);
        assert_eq!(split_assignment(b"'x'=1"), None);
        assert_eq!(split_assignment(b"a-b=1"), None);
    }
}
