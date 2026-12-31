//! POSIX-aware top-level shell scanning for hook scripts: finds early `exit`
//! and `exec <command>` lines without misinterpreting branches, loops, `case`
//! arms, functions, subshells, heredocs, multi-line quotes, or continuations.

use std::collections::VecDeque;

/// What on an earlier line stops execution before later lines run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EarlyExit {
    /// A line running `exec <command>`, replacing the shell process.
    Exec,
    /// A line running an unconditional top-level `exit`, ending the hook.
    Exit,
}

/// The 1-based line number and kind of an early exit or `exec`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EarlyExitSite {
    pub line: usize,
    pub kind: EarlyExit,
}

/// Where to insert a section so it runs before an early exit or `exec`.
///
/// `offset` is always a safe top-level line boundary (never inside a branch,
/// loop, `case` arm, function, subshell, heredoc, or multi-line string), and
/// `site` names the line that runs `exit` or `exec`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Barrier {
    pub(crate) offset: usize,
    pub(crate) site: EarlyExitSite,
}

/// The first line in `text` that an installed hook section must precede:
/// either an unconditional top-level `exit`, or a top-level line running
/// `exec <command>` (excluding redirection-only/bare `exec`, subshells,
/// functions, heredocs, and multi-line blocks).
pub(crate) fn first_install_barrier(text: &str) -> Option<Barrier> {
    scan(text, Mode::Install)
}

/// The first unconditional top-level `exit` or `exec <command>` in `text`.
/// Used on the prefix before an existing instrukt section to detect when the
/// section is unreachable dead code.
pub(crate) fn first_shadowing_site(text: &str) -> Option<EarlyExitSite> {
    scan(text, Mode::Shadow).map(|barrier| barrier.site)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Install,
    Shadow,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LexCtx {
    Single,
    Double,
    CmdSubst,
    Backtick,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Heredoc {
    delimiter: String,
    strip_tabs: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CasePhase {
    Header,
    Pattern,
    Body,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Block {
    If,
    Case(CasePhase),
    Loop,
    Brace,
    Subshell,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    Word { text: String, quoted: bool },
    HeredocOp { strip_tabs: bool },
    Semi,
    CaseEnd,
    Amp,
    AndAnd,
    Pipe,
    OrOr,
    LParen,
    RParen,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum CmdItem {
    Word { text: String, quoted: bool },
    HeredocRedir,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Term {
    Newline,
    Semi,
    Amp,
    AndAnd,
    OrOr,
    Pipe,
    CaseEnd,
    Paren,
}

#[derive(Default)]
struct WordBuf {
    current: String,
    in_word: bool,
    quoted: bool,
}

impl WordBuf {
    fn flush(&mut self, tokens: &mut Vec<Token>) {
        if self.in_word {
            tokens.push(Token::Word {
                text: std::mem::take(&mut self.current),
                quoted: self.quoted,
            });
            self.in_word = false;
            self.quoted = false;
        }
    }
}

struct Scanner {
    mode: Mode,
    lex_stack: Vec<LexCtx>,
    word_buf: WordBuf,
    active_heredoc: Option<Heredoc>,
    pending_heredocs: VecDeque<Heredoc>,
    blocks: Vec<Block>,
    /// Whether the current command is conditioned by a preceding `&&`, `||`, or `|`.
    conditioned: bool,
    /// Whether we are waiting for the delimiter word after `<<` / `<<-`.
    expect_heredoc_delim: Option<bool>,
    /// Words/redirections of the simple command currently being accumulated.
    cmd: Vec<CmdItem>,
    /// 1-based line number where the current simple command started.
    cmd_line: usize,
    /// Earliest safe top-level line boundary for the current statement/block.
    safe_insert_offset: usize,
    /// 1-based line number of `safe_insert_offset`.
    safe_insert_line: usize,
    /// Whether the previous physical line ended with an unescaped `\`.
    continued: bool,
    /// First matching barrier found.
    found: Option<Barrier>,
}

impl Scanner {
    fn new(mode: Mode) -> Self {
        Self {
            mode,
            lex_stack: Vec::new(),
            word_buf: WordBuf::default(),
            active_heredoc: None,
            pending_heredocs: VecDeque::new(),
            blocks: Vec::new(),
            conditioned: false,
            expect_heredoc_delim: None,
            cmd: Vec::new(),
            cmd_line: 1,
            safe_insert_offset: 0,
            safe_insert_line: 1,
            continued: false,
            found: None,
        }
    }

    fn is_safe_top_level(&self) -> bool {
        self.blocks.is_empty()
            && self.lex_stack.is_empty()
            && !self.word_buf.in_word
            && self.active_heredoc.is_none()
            && self.pending_heredocs.is_empty()
            && !self.conditioned
            && !self.continued
            && self.cmd.is_empty()
            && self.expect_heredoc_delim.is_none()
    }

    fn feed_line(&mut self, line_no: usize, line_offset: usize, raw_line: &str) {
        if self.found.is_some() {
            return;
        }

        // Consume heredoc body lines verbatim until the delimiter matches.
        if let Some(heredoc) = self.active_heredoc.as_ref() {
            let content = raw_line.trim_end_matches(['\n', '\r']);
            let candidate = if heredoc.strip_tabs {
                content.trim_start_matches('\t')
            } else {
                content
            };
            if candidate == heredoc.delimiter {
                self.active_heredoc = self.pending_heredocs.pop_front();
            }
            return;
        }

        if self.is_safe_top_level() {
            self.safe_insert_offset = line_offset;
            self.safe_insert_line = line_no;
        }

        let (tokens, line_continued) =
            tokenize_line(raw_line, &mut self.lex_stack, &mut self.word_buf);
        for token in tokens {
            self.handle_token(token, line_no);
            if self.found.is_some() {
                return;
            }
        }

        self.continued = line_continued;
        if !line_continued && self.lex_stack.is_empty() {
            // A non-continued newline finishes any command accumulated on this
            // line while preserving a trailing `&&`/`||`/`|` across newlines
            // and comment/blank lines when `self.cmd` is empty.
            if !self.cmd.is_empty() {
                self.finish_command(Term::Newline);
            }
            if !self.pending_heredocs.is_empty() && self.active_heredoc.is_none() {
                self.active_heredoc = self.pending_heredocs.pop_front();
            }
        }
    }

    fn finish_eof(&mut self) {
        if self.found.is_some() || self.active_heredoc.is_some() {
            return;
        }
        let mut tail = Vec::new();
        self.word_buf.flush(&mut tail);
        for token in tail {
            self.handle_token(token, self.cmd_line);
            if self.found.is_some() {
                return;
            }
        }
        if !self.cmd.is_empty() {
            self.finish_command(Term::Newline);
        }
    }

    fn handle_token(&mut self, token: Token, line_no: usize) {
        if let Some(strip_tabs) = self.expect_heredoc_delim.take()
            && let Token::Word { text, .. } = token
        {
            self.pending_heredocs.push_back(Heredoc {
                delimiter: text,
                strip_tabs,
            });
            return;
        }

        if let Token::HeredocOp { strip_tabs } = token {
            self.expect_heredoc_delim = Some(strip_tabs);
            if !matches!(self.blocks.last(), Some(Block::Case(CasePhase::Pattern))) {
                if self.cmd.is_empty() {
                    self.cmd_line = line_no;
                }
                self.cmd.push(CmdItem::HeredocRedir);
            }
            return;
        }

        // Case header (`case <word> in`) and pattern (`pat1|pat2)`) phases.
        if let Some(Block::Case(phase)) = self.blocks.last_mut() {
            match phase {
                CasePhase::Header => {
                    if let Token::Word {
                        text,
                        quoted: false,
                    } = &token
                        && text == "in"
                    {
                        *phase = CasePhase::Pattern;
                        self.cmd.clear();
                    }
                    return;
                }
                CasePhase::Pattern => {
                    match token {
                        Token::Word {
                            text,
                            quoted: false,
                        } if text == "esac" => {
                            self.blocks.pop();
                            self.cmd.clear();
                        }
                        Token::RParen => {
                            *phase = CasePhase::Body;
                            self.cmd.clear();
                        }
                        // Optional leading `(` in POSIX `(pat)` or pattern words / `|`.
                        _ => {}
                    }
                    return;
                }
                CasePhase::Body => {}
            }
        }

        match token {
            Token::Semi => self.finish_command(Term::Semi),
            Token::Amp => self.finish_command(Term::Amp),
            Token::AndAnd => self.finish_command(Term::AndAnd),
            Token::OrOr => self.finish_command(Term::OrOr),
            Token::Pipe => self.finish_command(Term::Pipe),
            Token::CaseEnd => {
                self.finish_command(Term::CaseEnd);
                if let Some(Block::Case(phase @ CasePhase::Body)) = self.blocks.last_mut() {
                    *phase = CasePhase::Pattern;
                }
            }
            Token::LParen => {
                self.finish_command(Term::Paren);
                self.blocks.push(Block::Subshell);
            }
            Token::RParen => {
                self.finish_command(Term::Paren);
                if matches!(self.blocks.last(), Some(Block::Subshell)) {
                    self.blocks.pop();
                }
            }
            Token::Word { text, quoted } => self.handle_word(text, quoted, line_no),
            Token::HeredocOp { .. } => {}
        }
    }

    fn handle_word(&mut self, text: String, quoted: bool, line_no: usize) {
        // Bash/zsh `function name {` places `{` after two words rather than in
        // command position.
        if !quoted && text == "{" && is_function_header(&self.cmd) {
            self.cmd.clear();
            self.blocks.push(Block::Brace);
            return;
        }

        if self.cmd.is_empty() && !quoted {
            match text.as_str() {
                "if" => {
                    self.blocks.push(Block::If);
                    return;
                }
                "then" | "elif" | "else" | "do" => {
                    // Keywords stay in command position without changing nesting.
                    self.conditioned = false;
                    return;
                }
                "fi" => {
                    if matches!(self.blocks.last(), Some(Block::If)) {
                        self.blocks.pop();
                    }
                    self.conditioned = false;
                    return;
                }
                "for" | "while" | "until" | "select" => {
                    self.blocks.push(Block::Loop);
                    return;
                }
                "done" => {
                    if matches!(self.blocks.last(), Some(Block::Loop)) {
                        self.blocks.pop();
                    }
                    self.conditioned = false;
                    return;
                }
                "case" => {
                    self.blocks.push(Block::Case(CasePhase::Header));
                    return;
                }
                "esac" => {
                    if matches!(self.blocks.last(), Some(Block::Case(_))) {
                        self.blocks.pop();
                    }
                    self.conditioned = false;
                    return;
                }
                "{" => {
                    self.blocks.push(Block::Brace);
                    return;
                }
                "}" => {
                    if matches!(self.blocks.last(), Some(Block::Brace)) {
                        self.blocks.pop();
                    }
                    self.conditioned = false;
                    return;
                }
                _ => {}
            }
        }

        if self.cmd.is_empty() {
            self.cmd_line = line_no;
        }
        self.cmd.push(CmdItem::Word { text, quoted });
    }

    fn finish_command(&mut self, term: Term) {
        let items = std::mem::take(&mut self.cmd);
        let cmd_line = self.cmd_line;
        let was_conditioned = self.conditioned;

        // Update whether the *next* command is conditioned by this separator.
        self.conditioned = match term {
            Term::AndAnd | Term::OrOr | Term::Pipe => true,
            Term::Newline | Term::Semi | Term::Amp | Term::CaseEnd | Term::Paren => false,
        };

        if items.is_empty() || self.found.is_some() {
            return;
        }

        // A command terminated by `&` (backgrounded) or `|` (piped) runs in a
        // subshell and does not unconditionally exit or replace the hook shell.
        let runs_in_parent_shell = !matches!(term, Term::Amp | Term::Pipe);
        if !runs_in_parent_shell {
            return;
        }

        let Some(kind) = classify_command(&items) else {
            return;
        };

        let is_unconditional_top_level = self.blocks.is_empty() && !was_conditioned;
        let is_single_line_top_level_exec = self.mode == Mode::Install
            && kind == EarlyExit::Exec
            && cmd_line == self.safe_insert_line
            && self.blocks.iter().all(|block| matches!(block, Block::If));

        if is_unconditional_top_level || is_single_line_top_level_exec {
            self.found = Some(Barrier {
                offset: self.safe_insert_offset,
                site: EarlyExitSite {
                    line: cmd_line,
                    kind,
                },
            });
        }
    }
}

fn scan(text: &str, mode: Mode) -> Option<Barrier> {
    let mut scanner = Scanner::new(mode);
    let mut offset = 0usize;
    for (idx, line) in text.split_inclusive('\n').enumerate() {
        scanner.feed_line(idx + 1, offset, line);
        if scanner.found.is_some() {
            return scanner.found;
        }
        offset += line.len();
    }
    scanner.finish_eof();
    scanner.found
}

/// Whether `cmd` is `function <name>` (bash/zsh function header before `{`).
fn is_function_header(cmd: &[CmdItem]) -> bool {
    matches!(
        cmd,
        [
            CmdItem::Word {
                text: kw,
                quoted: false
            },
            CmdItem::Word { .. }
        ] if kw == "function"
    )
}

/// Whether `items` executes `exit` or `exec <command>`, skipping leading
/// assignments, `!`, and redirections.
fn classify_command(items: &[CmdItem]) -> Option<EarlyExit> {
    let mut idx = 0usize;
    while idx < items.len() {
        match &items[idx] {
            CmdItem::HeredocRedir => {
                idx += 1;
            }
            CmdItem::Word { text, quoted } => {
                if !quoted && text == "!" {
                    idx += 1;
                    continue;
                }
                if is_assignment(text) {
                    idx += 1;
                    continue;
                }
                match redirection(text) {
                    Some(Target::Attached) => {
                        idx += 1;
                        continue;
                    }
                    Some(Target::Next) => {
                        idx += 2;
                        continue;
                    }
                    None => break,
                }
            }
        }
    }

    let CmdItem::Word { text, .. } = items.get(idx)? else {
        return None;
    };
    match text.as_str() {
        "exit" => Some(EarlyExit::Exit),
        "exec" if exec_runs_command(&items[idx + 1..]) => Some(EarlyExit::Exec),
        _ => None,
    }
}

/// Whether the items after `exec` name a command, past its options and
/// redirections. An `exec` holding only redirections (`exec 1>&2`,
/// `exec 0<"$file"`) keeps the shell, so later lines still run.
fn exec_runs_command(rest: &[CmdItem]) -> bool {
    let mut options = true;
    let mut idx = 0usize;
    while idx < rest.len() {
        match &rest[idx] {
            CmdItem::HeredocRedir => {
                idx += 1;
            }
            CmdItem::Word { text, .. } => {
                if options && text == "--" {
                    options = false;
                    idx += 1;
                    continue;
                }
                if options && text.starts_with('-') && text.len() > 1 {
                    idx += if text == "-a" { 2 } else { 1 };
                    continue;
                }
                match redirection(text) {
                    Some(Target::Next) => {
                        idx += 2;
                    }
                    Some(Target::Attached) => {
                        idx += 1;
                    }
                    None => return true,
                }
            }
        }
    }
    false
}

/// `NAME=value`, a variable assignment prefixing a command.
fn is_assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        name.chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

/// Where a redirection word's target is.
enum Target {
    /// In the word itself (`2>&1`, `0<"$f"`).
    Attached,
    /// In the next word (`> file`).
    Next,
}

/// The target of `word` when it is a redirection; `None` when it is not
/// one. A descriptor number or `{name}` may precede the operator.
fn redirection(word: &str) -> Option<Target> {
    let operator = match word.strip_prefix('{') {
        Some(rest) => rest.split_once('}').map_or(word, |(_, after)| after),
        None => word.trim_start_matches(|c: char| c.is_ascii_digit()),
    };
    [
        "<<<", "<<-", "<<", "&>>", "&>", ">>", "<&", ">&", "<>", ">|", "<", ">",
    ]
    .iter()
    .find_map(|op| operator.strip_prefix(op))
    .map(|target| {
        if target.is_empty() {
            Target::Next
        } else {
            Target::Attached
        }
    })
}

/// Tokenizes one physical line, updating cross-line quoting and word-buffer
/// state and returning `(tokens, line_continued)`.
fn tokenize_line(
    raw_line: &str,
    lex_stack: &mut Vec<LexCtx>,
    buf: &mut WordBuf,
) -> (Vec<Token>, bool) {
    let line = raw_line.trim_end_matches(['\n', '\r']);
    let mut tokens = Vec::new();
    let mut line_continued = false;
    let mut subst_word_start = true;

    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match lex_stack.last().copied() {
            Some(LexCtx::Single) => {
                buf.in_word = true;
                buf.quoted = true;
                if c == '\'' {
                    lex_stack.pop();
                } else {
                    buf.current.push(c);
                }
            }
            Some(LexCtx::Double) => {
                buf.in_word = true;
                buf.quoted = true;
                match c {
                    '"' => {
                        lex_stack.pop();
                    }
                    '\\' => match chars.next() {
                        Some(escaped) => buf.current.push(escaped),
                        None => line_continued = true,
                    },
                    '$' if chars.peek() == Some(&'(') => {
                        chars.next();
                        buf.current.push_str("$(");
                        lex_stack.push(LexCtx::CmdSubst);
                        subst_word_start = true;
                    }
                    '`' => {
                        buf.current.push('`');
                        lex_stack.push(LexCtx::Backtick);
                    }
                    other => buf.current.push(other),
                }
            }
            Some(LexCtx::Backtick) => {
                buf.in_word = true;
                buf.quoted = true;
                match c {
                    '`' => {
                        buf.current.push('`');
                        lex_stack.pop();
                    }
                    '\\' => match chars.next() {
                        Some(escaped) => buf.current.push(escaped),
                        None => line_continued = true,
                    },
                    other => buf.current.push(other),
                }
            }
            Some(LexCtx::CmdSubst) => {
                buf.in_word = true;
                match c {
                    '#' if subst_word_start => break,
                    ')' => {
                        buf.current.push(')');
                        lex_stack.pop();
                        subst_word_start = true;
                    }
                    '(' => {
                        buf.current.push('(');
                        lex_stack.push(LexCtx::CmdSubst);
                        subst_word_start = true;
                    }
                    '\'' => {
                        buf.current.push('\'');
                        lex_stack.push(LexCtx::Single);
                        subst_word_start = false;
                    }
                    '"' => {
                        buf.current.push('"');
                        lex_stack.push(LexCtx::Double);
                        subst_word_start = false;
                    }
                    '`' => {
                        buf.current.push('`');
                        lex_stack.push(LexCtx::Backtick);
                        subst_word_start = false;
                    }
                    '\\' => match chars.next() {
                        Some(escaped) => {
                            buf.current.push(escaped);
                            subst_word_start = false;
                        }
                        None => line_continued = true,
                    },
                    other => {
                        buf.current.push(other);
                        subst_word_start =
                            other.is_whitespace() || matches!(other, ';' | '&' | '|');
                    }
                }
            }
            None => match c {
                '\'' => {
                    buf.in_word = true;
                    buf.quoted = true;
                    lex_stack.push(LexCtx::Single);
                }
                '"' => {
                    buf.in_word = true;
                    buf.quoted = true;
                    lex_stack.push(LexCtx::Double);
                }
                '`' => {
                    buf.in_word = true;
                    buf.quoted = true;
                    buf.current.push('`');
                    lex_stack.push(LexCtx::Backtick);
                }
                '$' if chars.peek() == Some(&'(') => {
                    buf.in_word = true;
                    chars.next();
                    buf.current.push_str("$(");
                    lex_stack.push(LexCtx::CmdSubst);
                    subst_word_start = true;
                }
                '\\' => match chars.next() {
                    Some(escaped) => {
                        buf.in_word = true;
                        buf.quoted = true;
                        buf.current.push(escaped);
                    }
                    None => line_continued = true,
                },
                '#' if !buf.in_word => break,
                '<' if chars.peek() == Some(&'<')
                    && (!buf.in_word || buf.current.chars().all(|ch| ch.is_ascii_digit())) =>
                {
                    // Distinguish `<<<` (here-string) from `<<` / `<<-` (heredoc).
                    chars.next();
                    if chars.peek() == Some(&'<') {
                        chars.next();
                        buf.in_word = true;
                        buf.current.push_str("<<<");
                    } else {
                        let strip_tabs = if chars.peek() == Some(&'-') {
                            chars.next();
                            true
                        } else {
                            false
                        };
                        // Discard any leading fd digits (e.g. `0<<EOF`) and emit
                        // the heredoc operator; the delimiter word follows immediately
                        // or after whitespace.
                        buf.current.clear();
                        buf.in_word = false;
                        buf.quoted = false;
                        tokens.push(Token::HeredocOp { strip_tabs });
                    }
                }
                '&' if chars.peek() == Some(&'>') && !buf.in_word => {
                    buf.in_word = true;
                    buf.current.push('&');
                }
                '&' | '|' if buf.current.ends_with(['<', '>']) => {
                    buf.in_word = true;
                    buf.current.push(c);
                }
                ';' => {
                    buf.flush(&mut tokens);
                    if chars.peek() == Some(&';') {
                        chars.next();
                        if chars.peek() == Some(&'&') {
                            chars.next();
                        }
                        tokens.push(Token::CaseEnd);
                    } else if chars.peek() == Some(&'&') {
                        chars.next();
                        tokens.push(Token::CaseEnd);
                    } else {
                        tokens.push(Token::Semi);
                    }
                }
                '&' => {
                    buf.flush(&mut tokens);
                    if chars.peek() == Some(&'&') {
                        chars.next();
                        tokens.push(Token::AndAnd);
                    } else {
                        tokens.push(Token::Amp);
                    }
                }
                '|' => {
                    buf.flush(&mut tokens);
                    if chars.peek() == Some(&'|') {
                        chars.next();
                        tokens.push(Token::OrOr);
                    } else {
                        if chars.peek() == Some(&'&') {
                            chars.next();
                        }
                        tokens.push(Token::Pipe);
                    }
                }
                '(' => {
                    buf.flush(&mut tokens);
                    tokens.push(Token::LParen);
                }
                ')' => {
                    buf.flush(&mut tokens);
                    tokens.push(Token::RParen);
                }
                ch if ch.is_whitespace() => {
                    buf.flush(&mut tokens);
                }
                other => {
                    buf.in_word = true;
                    buf.current.push(other);
                }
            },
        }
    }

    // Flush the word at end of line unless we are inside an unclosed quote/subst
    // or a backslash line continuation keeps the word open across lines.
    if lex_stack.is_empty() && !line_continued {
        buf.flush(&mut tokens);
    }

    (tokens, line_continued)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn install_site(script: &str) -> Option<EarlyExitSite> {
        first_install_barrier(script).map(|barrier| barrier.site)
    }

    #[test]
    fn unconditional_top_level_exit_is_detected_for_both_install_and_shadow() {
        for script in [
            "#!/bin/sh\nexit\n",
            "#!/bin/sh\nexit 0\n",
            "#!/bin/sh\nexit $?\n",
            "#!/bin/sh\necho done; exit 0\n",
            "#!/bin/sh\nFOO=1 exit 0\n",
            "#!/bin/sh\n2>/dev/null exit 0\n",
            "#!/bin/sh\nbg_cmd & exit 0\n",
            "#!/bin/sh\nexit 0 && echo never\n",
            "#!/bin/sh\n! exit 0\n",
        ] {
            let expected = Some(EarlyExitSite {
                line: 2,
                kind: EarlyExit::Exit,
            });
            assert_eq!(install_site(script), expected, "install: {script:?}");
            assert_eq!(first_shadowing_site(script), expected, "shadow: {script:?}");
        }
    }

    #[test]
    fn conditional_exit_guards_and_nested_exits_are_not_treated_as_unconditional() {
        for script in [
            "#!/bin/sh\nif [ -f foo ]; then exit 1; fi\n",
            "#!/bin/sh\nif [ -f foo ]; then\n  exit 1\nfi\n",
            "#!/bin/sh\nif [ -f foo ]; then\n  echo ok\nelif [ -f bar ]; then\n  exit 1\nelse\n  exit 2\nfi\n",
            "#!/bin/sh\nmy_check || exit 1\n",
            "#!/bin/sh\nmy_check && exit 0\n",
            "#!/bin/sh\nmy_check |\n  exit 0\n",
            "#!/bin/sh\nmy_check ||\n  # abort on failure\n  exit 1\n",
            "#!/bin/sh\nexit 0 &\n",
            "#!/bin/sh\nexit 0 | cat\n",
            "#!/bin/sh\n(exit 0)\n",
            "#!/bin/sh\n(\n  exit 0\n)\n",
            "#!/bin/sh\nx=$(exit 0)\n",
            "#!/bin/sh\nx=`exit 0`\n",
            "#!/bin/sh\nfoo() {\n  exit 0\n}\n",
            "#!/bin/sh\nfunction foo {\n  exit 0\n}\n",
            "#!/bin/sh\ncase \"$1\" in\n  skip) exit 0 ;;\n  *) echo ok ;;\nesac\n",
            "#!/bin/sh\nfor x in a b; do\n  exit 0\ndone\n",
            "#!/bin/sh\nwhile read -r line; do\n  exit 0\ndone\n",
            "#!/bin/sh\ncat <<'EOF'\nexit 0\nexec other-tool\nEOF\n",
            "#!/bin/sh\ncat <<-EOF\n\texit 0\n\tEOF\n",
            "#!/bin/sh\necho \"hello\nexit 0\nworld\"\n",
            "#!/bin/sh\necho 'hello\nexit 0\nworld'\n",
            "#!/bin/sh\necho \\\nexit 0\n",
            "#!/bin/sh\necho exit 0\n",
            "#!/bin/sh\n# exit 0\n",
            "#!/bin/sh\nexit_code=0\n",
            "#!/bin/sh\ntrap 'exit 0' EXIT\n",
        ] {
            assert_eq!(install_site(script), None, "install: {script:?}");
            assert_eq!(first_shadowing_site(script), None, "shadow: {script:?}");
        }
    }

    #[test]
    fn unconditional_exit_after_conditional_block_or_heredoc_is_found_on_its_own_line() {
        let script = "#!/bin/sh\n\
            if ! check; then\n\
              exit 1\n\
            fi\n\
            cat <<-EOF\n\
            \texit 0\n\
            \tEOF\n\
            case \"$1\" in\n\
              a) exit 2 ;;\n\
            esac\n\
            exit 0\n";
        let barrier = first_install_barrier(script).unwrap();
        assert_eq!(
            barrier.site,
            EarlyExitSite {
                line: 11,
                kind: EarlyExit::Exit
            }
        );
        assert_eq!(&script[barrier.offset..], "exit 0\n");
    }

    #[test]
    fn exit_on_closing_line_of_compound_statement_inserts_before_enclosing_block() {
        let script = "#!/bin/sh\nif [ -f a ]; then\n  echo a\nfi; exit 0\n";
        let barrier = first_install_barrier(script).unwrap();
        assert_eq!(
            barrier.site,
            EarlyExitSite {
                line: 4,
                kind: EarlyExit::Exit
            }
        );
        // Insertion lands before line 2 (`if`), never inside the `if` body.
        assert!(script[barrier.offset..].starts_with("if [ -f a ]; then"));
        assert_eq!(
            first_shadowing_site(script),
            Some(EarlyExitSite {
                line: 4,
                kind: EarlyExit::Exit
            })
        );
    }

    #[test]
    fn exec_forms_match_install_and_shadow_distinctions() {
        // Unconditional exec counts for both install and shadow.
        for line in [
            "exec npx lint-staged",
            "exec 2>&1 other-tool",
            "exec > log other-tool",
            "FOO=bar exec sh -c 'x'",
            "HOOK=\"a b\" exec \"$tool\"",
            "exec -a name tool",
        ] {
            let expected = Some(EarlyExitSite {
                line: 1,
                kind: EarlyExit::Exec,
            });
            assert_eq!(install_site(line), expected, "install: {line}");
            assert_eq!(first_shadowing_site(line), expected, "shadow: {line}");
        }

        // Single-line conditional top-level exec triggers install placement,
        // without falsely flagging a section after it as unconditionally shadowed.
        for line in ["[ -x tool ] && exec tool", "if true; then exec tool; fi"] {
            assert_eq!(
                install_site(line),
                Some(EarlyExitSite {
                    line: 1,
                    kind: EarlyExit::Exec
                }),
                "install: {line}"
            );
            assert_eq!(first_shadowing_site(line), None, "shadow: {line}");
        }

        // Non-replacing or non-top-level exec forms never trigger.
        for script in [
            "exec 1>&2",
            "exec > log 2>&1",
            "exec &> /dev/null",
            "exec",
            "echo 'exec tool'",
            "echo done # exec tool",
            "executable=1",
            "(exec tool)",
            "foo() { exec tool; }",
            "if [ -x tool ]; then\n  exec tool\nfi\n",
            "for exec in a b; do echo \"$exec\"; done\n",
            "grep foo <<< \"exit 0\"\n",
        ] {
            assert_eq!(install_site(script), None, "install: {script:?}");
            assert_eq!(first_shadowing_site(script), None, "shadow: {script:?}");
        }
    }

    #[test]
    fn earliest_early_exit_wins_when_both_exit_and_exec_appear() {
        let exit_first = "#!/bin/sh\nexit 0\nexec other-tool\n";
        assert_eq!(
            install_site(exit_first),
            Some(EarlyExitSite {
                line: 2,
                kind: EarlyExit::Exit
            })
        );
        let exec_first = "#!/bin/sh\nexec other-tool\nexit 0\n";
        assert_eq!(
            install_site(exec_first),
            Some(EarlyExitSite {
                line: 2,
                kind: EarlyExit::Exec
            })
        );
    }

    #[test]
    fn nested_quotes_inside_command_substitution_do_not_corrupt_quote_state() {
        let script = "#!/bin/sh\nmsg=\"$(echo \"hello\")\"\nexit 0\n";
        assert_eq!(
            install_site(script),
            Some(EarlyExitSite {
                line: 3,
                kind: EarlyExit::Exit
            })
        );
    }

    #[test]
    fn multiline_quote_closing_on_exit_word_is_not_mistaken_for_exit_command() {
        let script = "#!/bin/sh\nmsg=\"hello\nexit\"\n";
        assert_eq!(install_site(script), None);
        assert_eq!(first_shadowing_site(script), None);
    }

    #[test]
    fn comment_inside_multiline_command_substitution_does_not_close_substitution() {
        let script = "#!/bin/sh\nx=$(\n  # comment with )\n  exit 0\n)\n";
        assert_eq!(install_site(script), None);
        assert_eq!(first_shadowing_site(script), None);
    }
}
