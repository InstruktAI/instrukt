//! Shell script analysis for hook sections, backed by the conforming
//! POSIX/bash parser `brush-parser`.
//!
//! Determines (1) whether a shell prefix before an existing instrukt section
//! unconditionally ends or replaces the shell along every execution path
//! (making the section unreachable), and (2) the earliest top-level statement
//! boundary where an installed section must be placed so it runs before any
//! unconditional termination or reachable `exec <command>` without ever landing
//! inside a branch, loop, `case` arm, function, subshell, heredoc, or string.

use brush_parser::ast::{
    self, AndOr, CaseItemPostAction, Command, CommandPrefixOrSuffixItem, CompoundCommand,
    CompoundList, CompoundListItem, IfClauseCommand, Pipeline, SeparatorOperator, SimpleCommand,
    SourceLocation as _,
};
use brush_parser::{Parser, ParserOptions, unquote_str};

/// What on an earlier line stops execution before later lines run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EarlyExit {
    /// A line running `exec <command>`, replacing the shell process.
    Exec,
    /// A line running `exit`, ending the hook.
    Exit,
}

/// The 1-based line number and kind of an early exit or `exec`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EarlyExitSite {
    pub line: usize,
    pub kind: EarlyExit,
}

/// Where an installed hook section must be placed in a parsed shell script.
///
/// Every offset is a safe top-level complete-command line boundary (never
/// inside a branch, loop, `case` arm, function, subshell, heredoc, or
/// multi-line string).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InstallPlacement {
    /// Append at the end of the file (no early exit, `exec`, or pipe-status
    /// reference).
    Append,
    /// Insert before the first top-level complete command containing an
    /// unconditional termination or reachable `exec <command>`.
    BeforeEarlyExit { offset: usize, site: EarlyExitSite },
    /// Insert before the hook's first top-level command because its AST
    /// references `PIPESTATUS` or `pipestatus`, so no command, function, or
    /// `EXIT` trap can have its pipeline statuses overwritten by instrukt's
    /// section.
    BeforePipeStatus {
        offset: usize,
        early_exit: Option<EarlyExitSite>,
    },
}

/// The shell script could not be parsed by `brush-parser`, so top-level
/// control flow cannot be determined safely.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct ShellParseError(pub String);

/// Parses `text` as a POSIX/bash shell script and determines where an
/// installed hook section must be placed.
pub(crate) fn install_placement(text: &str) -> Result<InstallPlacement, ShellParseError> {
    let program = parse_shell(text)?;
    let cmds = &program.complete_commands;
    let mut early_exit = None;
    for (idx, cmd) in cmds.iter().enumerate() {
        if let Some(site) = list_definitely_terminates(cmd).or_else(|| list_reachable_exec(cmd)) {
            early_exit = Some((idx, site));
            break;
        }
    }

    if !cmds.is_empty() && program_mentions_pipe_status(&program) {
        return Ok(InstallPlacement::BeforePipeStatus {
            offset: skip_blank_and_comment_lines(text, after_shebang_offset(text)),
            early_exit: early_exit.map(|(_, site)| site),
        });
    }

    if let Some((idx, site)) = early_exit {
        return Ok(InstallPlacement::BeforeEarlyExit {
            offset: complete_command_offset(text, cmds, idx, site.line),
            site,
        });
    }

    Ok(InstallPlacement::Append)
}

/// Whether `text` (a valid shell script) references `PIPESTATUS` or
/// `pipestatus` in its AST and has at least one top-level command preceding
/// `section_start`.
pub(crate) fn section_follows_commands_in_pipe_status_hook(
    text: &str,
    section_start: usize,
) -> bool {
    let Ok(prefix) = parse_shell(&text[..section_start]) else {
        return false;
    };
    if prefix.complete_commands.is_empty() {
        return false;
    }
    let Ok(whole) = parse_shell(text) else {
        return false;
    };
    program_mentions_pipe_status(&whole)
}

/// Parses `text` (typically the prefix before an existing instrukt section)
/// and returns the first top-level statement guaranteed to end or replace the
/// shell along every execution path.
pub(crate) fn first_shadowing_site(text: &str) -> Result<Option<EarlyExitSite>, ShellParseError> {
    let program = parse_shell(text)?;
    for cmd in &program.complete_commands {
        if let Some(site) = list_definitely_terminates(cmd) {
            return Ok(Some(site));
        }
    }
    Ok(None)
}

fn parse_shell(text: &str) -> Result<ast::Program, ShellParseError> {
    let mut parser = Parser::new(text.as_bytes(), &ParserOptions::default());
    parser
        .parse_program()
        .map_err(|err| ShellParseError(err.to_string()))
}

/// Byte offset right after a leading `#!` interpreter line, or 0 when the
/// file has no `#!` line. No section insertion may precede this offset.
fn after_shebang_offset(text: &str) -> usize {
    if text.starts_with("#!") {
        text.find('\n').map_or(text.len(), |nl| nl + 1)
    } else {
        0
    }
}

/// Computes a safe line-start byte offset for `cmds[target_idx]`, strictly at
/// or after any `#!` interpreter line.
fn complete_command_offset(
    text: &str,
    cmds: &[CompoundList],
    target_idx: usize,
    site_line: usize,
) -> usize {
    let min_offset = after_shebang_offset(text);
    if target_idx == 0 {
        return skip_blank_and_comment_lines(text, min_offset);
    }
    if let Some(span) = cmds[target_idx].0.first().and_then(|item| item.location()) {
        return line_start_offset(text, span.start.byte_offset).max(min_offset);
    }
    // `brush-parser` omits `SourceSpan` on bare redirections, so a later
    // barrier starting with one (e.g. `> done.log &&\n  exec true` or
    // `> done.log; exit 0`) has no start span on its first item. Find the last
    // line boundary up through `site_line` whose prefix parses to exactly
    // `target_idx` complete commands; this handles preceding heredocs, comments,
    // and multi-line continuations without splitting the barrier.
    let upper = offset_of_line(text, site_line);
    let mut best = min_offset;
    for off in line_start_offsets_in(text, min_offset, upper) {
        if parse_shell(&text[..off])
            .is_ok_and(|prefix| prefix.complete_commands.len() == target_idx)
        {
            best = off;
        }
    }
    best
}

/// Byte offset of the start of 1-based line `target_line` in `text`.
fn offset_of_line(text: &str, target_line: usize) -> usize {
    if target_line <= 1 {
        return 0;
    }
    let mut line = 1;
    for (idx, b) in text.bytes().enumerate() {
        if b == b'\n' {
            line += 1;
            if line == target_line {
                return idx + 1;
            }
        }
    }
    text.len()
}

/// Line-start byte offsets in `text` from `min_offset` through `upper`
/// (inclusive).
fn line_start_offsets_in(text: &str, min_offset: usize, upper: usize) -> Vec<usize> {
    let end = upper.min(text.len());
    let mut offsets = Vec::new();
    let mut pos = min_offset.min(end);
    loop {
        offsets.push(pos);
        if pos >= end {
            break;
        }
        match text[pos..end].find('\n') {
            Some(rel) => pos += rel + 1,
            None => break,
        }
    }
    offsets
}

fn skip_blank_and_comment_lines(text: &str, mut offset: usize) -> usize {
    while offset < text.len() {
        let rest = &text[offset..];
        let line_len = rest.find('\n').map_or(rest.len(), |nl| nl + 1);
        let trimmed = rest[..line_len].trim_start();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            offset += line_len;
        } else {
            break;
        }
    }
    offset
}

/// Byte offset of the start of the line containing `byte_offset`, walking back
/// past any preceding backslash-continued physical lines.
fn line_start_offset(text: &str, byte_offset: usize) -> usize {
    let clamped = byte_offset.min(text.len());
    let mut start = text[..clamped].rfind('\n').map_or(0, |pos| pos + 1);
    while start > 0 {
        let prev_end = start - 1; // points at '\n'
        let prev_start = text[..prev_end].rfind('\n').map_or(0, |pos| pos + 1);
        let prev_line = text[prev_start..prev_end].trim_end_matches('\r');
        if ends_with_unescaped_backslash(prev_line) {
            start = prev_start;
        } else {
            break;
        }
    }
    start
}

fn ends_with_unescaped_backslash(line: &str) -> bool {
    let trailing_backslashes = line.bytes().rev().take_while(|&b| b == b'\\').count();
    trailing_backslashes % 2 == 1
}

/// Whether the parsed program's AST (comments excluded by
/// `CompoundList::Display`) references `PIPESTATUS` or `pipestatus`.
fn program_mentions_pipe_status(program: &ast::Program) -> bool {
    program
        .complete_commands
        .iter()
        .any(|cmd| mentions_pipe_status(&cmd.to_string()))
}

fn mentions_pipe_status(text: &str) -> bool {
    contains_shell_identifier(text, "PIPESTATUS") || contains_shell_identifier(text, "pipestatus")
}

fn contains_shell_identifier(text: &str, ident: &str) -> bool {
    let bytes = text.as_bytes();
    let mut start = 0;
    while let Some(rel) = text[start..].find(ident) {
        let idx = start + rel;
        let end = idx + ident.len();
        let before_ok = idx == 0 || !is_ident_byte(bytes[idx - 1]);
        let after_ok = end == bytes.len() || !is_ident_byte(bytes[end]);
        if before_ok && after_ok {
            return true;
        }
        start = end;
    }
    false
}

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// Whether executing `list` is guaranteed to end or replace the current shell
/// process along every execution path.
fn list_definitely_terminates(list: &CompoundList) -> Option<EarlyExitSite> {
    list.0.iter().find_map(item_definitely_terminates)
}

fn item_definitely_terminates(item: &CompoundListItem) -> Option<EarlyExitSite> {
    if matches!(item.1, SeparatorOperator::Async) {
        return None;
    }
    and_or_definitely_terminates(&item.0)
}

fn and_or_definitely_terminates(and_or: &ast::AndOrList) -> Option<EarlyExitSite> {
    if let Some(site) = pipeline_definitely_terminates(&and_or.first) {
        return Some(site);
    }

    // Track whether execution can still fall through with a true or false exit
    // status after each `&&` / `||` branch.
    let mut may_continue_true = true;
    let mut may_continue_false = true;
    let mut first_site: Option<EarlyExitSite> = None;

    for branch in &and_or.additional {
        match branch {
            AndOr::And(pipeline) => {
                if may_continue_true {
                    if let Some(site) = pipeline_definitely_terminates(pipeline) {
                        first_site.get_or_insert(site);
                        may_continue_true = false;
                    } else {
                        may_continue_false = true;
                    }
                }
            }
            AndOr::Or(pipeline) => {
                if may_continue_false {
                    if let Some(site) = pipeline_definitely_terminates(pipeline) {
                        first_site.get_or_insert(site);
                        may_continue_false = false;
                    } else {
                        may_continue_true = true;
                    }
                }
            }
        }
    }

    if !may_continue_true && !may_continue_false {
        first_site
    } else {
        None
    }
}

fn pipeline_definitely_terminates(pipeline: &Pipeline) -> Option<EarlyExitSite> {
    // A multi-stage pipeline runs its stages in subshells.
    if pipeline.seq.len() != 1 {
        return None;
    }
    command_definitely_terminates(&pipeline.seq[0])
}

fn command_definitely_terminates(cmd: &Command) -> Option<EarlyExitSite> {
    match cmd {
        Command::Simple(simple) => simple_command_early_exit(simple),
        Command::Function(_) => None,
        Command::Compound(compound, _) => compound_definitely_terminates(compound),
    }
}

fn compound_definitely_terminates(compound: &CompoundCommand) -> Option<EarlyExitSite> {
    match compound {
        CompoundCommand::BraceGroup(group) => list_definitely_terminates(&group.list),
        CompoundCommand::IfClause(if_cmd) => if_definitely_terminates(if_cmd),
        CompoundCommand::CaseClause(case_cmd) => case_definitely_terminates(case_cmd),
        CompoundCommand::WhileClause(clause) | CompoundCommand::UntilClause(clause) => {
            list_definitely_terminates(&clause.0)
        }
        CompoundCommand::Subshell(_)
        | CompoundCommand::Coprocess(_)
        | CompoundCommand::ForClause(_)
        | CompoundCommand::ArithmeticForClause(_)
        | CompoundCommand::Arithmetic(_)
        | CompoundCommand::ExtendedTest(_) => None,
    }
}

fn if_definitely_terminates(if_cmd: &IfClauseCommand) -> Option<EarlyExitSite> {
    if let Some(site) = list_definitely_terminates(&if_cmd.condition) {
        return Some(site);
    }
    let then_site = list_definitely_terminates(&if_cmd.then)?;
    let elses = if_cmd.elses.as_ref()?;
    let mut has_unconditional_else = false;

    for clause in elses {
        if let Some(condition) = &clause.condition {
            // An `elif` branch terminates if either its condition or its body
            // definitely terminates.
            if list_definitely_terminates(condition).is_none()
                && list_definitely_terminates(&clause.body).is_none()
            {
                return None;
            }
        } else {
            has_unconditional_else = true;
            list_definitely_terminates(&clause.body)?;
        }
    }

    if has_unconditional_else {
        Some(then_site)
    } else {
        None
    }
}

fn case_definitely_terminates(case_cmd: &ast::CaseClauseCommand) -> Option<EarlyExitSite> {
    let catch_all_idx = case_cmd.cases.iter().position(|arm| {
        !matches!(arm.post_action, CaseItemPostAction::ContinueEvaluatingCases)
            && arm.patterns.iter().any(|pat| pat.value == "*")
    })?;

    // Every arm up to and including the catch-all `*` arm must terminate
    // (taking `;&` fallthrough into account).
    let relevant = &case_cmd.cases[..=catch_all_idx];
    let mut arm_terminates = vec![None; relevant.len()];
    for idx in (0..relevant.len()).rev() {
        let arm = &relevant[idx];
        let own = arm.cmd.as_ref().and_then(list_definitely_terminates);
        arm_terminates[idx] = match arm.post_action {
            CaseItemPostAction::ExitCase | CaseItemPostAction::ContinueEvaluatingCases => own,
            CaseItemPostAction::UnconditionallyExecuteNextCaseItem => {
                own.or_else(|| arm_terminates.get(idx + 1).copied().flatten())
            }
        };
    }

    if arm_terminates.iter().all(Option::is_some) {
        arm_terminates.first().copied().flatten()
    } else {
        None
    }
}

/// Whether `item` can execute `exec <command>` in the current shell process
/// (outside functions, subshells, coprocesses, and multi-stage pipelines).
fn item_reachable_exec(item: &CompoundListItem) -> Option<EarlyExitSite> {
    if matches!(item.1, SeparatorOperator::Async) {
        return None;
    }
    and_or_reachable_exec(&item.0)
}

fn list_reachable_exec(list: &CompoundList) -> Option<EarlyExitSite> {
    list.0.iter().find_map(item_reachable_exec)
}

fn and_or_reachable_exec(and_or: &ast::AndOrList) -> Option<EarlyExitSite> {
    pipeline_reachable_exec(&and_or.first).or_else(|| {
        and_or.additional.iter().find_map(|branch| match branch {
            AndOr::And(pipeline) | AndOr::Or(pipeline) => pipeline_reachable_exec(pipeline),
        })
    })
}

fn pipeline_reachable_exec(pipeline: &Pipeline) -> Option<EarlyExitSite> {
    if pipeline.seq.len() != 1 {
        return None;
    }
    command_reachable_exec(&pipeline.seq[0])
}

fn command_reachable_exec(cmd: &Command) -> Option<EarlyExitSite> {
    match cmd {
        Command::Simple(simple) => {
            simple_command_early_exit(simple).filter(|site| site.kind == EarlyExit::Exec)
        }
        Command::Function(_) => None,
        Command::Compound(compound, _) => compound_reachable_exec(compound),
    }
}

fn compound_reachable_exec(compound: &CompoundCommand) -> Option<EarlyExitSite> {
    match compound {
        CompoundCommand::BraceGroup(group) => list_reachable_exec(&group.list),
        CompoundCommand::IfClause(if_cmd) => list_reachable_exec(&if_cmd.condition)
            .or_else(|| list_reachable_exec(&if_cmd.then))
            .or_else(|| {
                if_cmd.elses.as_ref()?.iter().find_map(|clause| {
                    clause
                        .condition
                        .as_ref()
                        .and_then(list_reachable_exec)
                        .or_else(|| list_reachable_exec(&clause.body))
                })
            }),
        CompoundCommand::CaseClause(case_cmd) => case_cmd
            .cases
            .iter()
            .find_map(|arm| arm.cmd.as_ref().and_then(list_reachable_exec)),
        CompoundCommand::ForClause(clause) => list_reachable_exec(&clause.body.list),
        CompoundCommand::ArithmeticForClause(clause) => list_reachable_exec(&clause.body.list),
        CompoundCommand::WhileClause(clause) | CompoundCommand::UntilClause(clause) => {
            list_reachable_exec(&clause.0).or_else(|| list_reachable_exec(&clause.1.list))
        }
        CompoundCommand::Subshell(_)
        | CompoundCommand::Coprocess(_)
        | CompoundCommand::Arithmetic(_)
        | CompoundCommand::ExtendedTest(_) => None,
    }
}

fn simple_command_early_exit(simple: &SimpleCommand) -> Option<EarlyExitSite> {
    let word = simple.word_or_name.as_ref()?;
    let line = word
        .location()
        .or_else(|| simple.location())
        .map_or(1, |span| span.start.line);
    let name = unquote_str(&word.value);
    match name.as_str() {
        "exit" => Some(EarlyExitSite {
            line,
            kind: EarlyExit::Exit,
        }),
        "exec" if exec_suffix_runs_command(simple.suffix.as_ref()) => Some(EarlyExitSite {
            line,
            kind: EarlyExit::Exec,
        }),
        _ => None,
    }
}

/// Whether `exec`'s suffix invokes a command rather than only applying
/// redirections or options.
fn exec_suffix_runs_command(suffix: Option<&ast::CommandSuffix>) -> bool {
    let Some(suffix) = suffix else {
        return false;
    };
    let mut options = true;
    let mut skip_next_word = false;
    for item in &suffix.0 {
        match item {
            CommandPrefixOrSuffixItem::IoRedirect(_) => {}
            CommandPrefixOrSuffixItem::Word(word) => {
                if skip_next_word {
                    skip_next_word = false;
                    continue;
                }
                let text = unquote_str(&word.value);
                if options && text == "--" {
                    options = false;
                    continue;
                }
                if options && text.starts_with('-') && text.len() > 1 {
                    if text == "-a" {
                        skip_next_word = true;
                    }
                    continue;
                }
                return true;
            }
            CommandPrefixOrSuffixItem::AssignmentWord(_, _)
            | CommandPrefixOrSuffixItem::ProcessSubstitution(_, _) => {
                if skip_next_word {
                    skip_next_word = false;
                    continue;
                }
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    struct TestBarrier {
        offset: usize,
        site: EarlyExitSite,
    }

    fn first_install_barrier(script: &str) -> Result<Option<TestBarrier>, ShellParseError> {
        Ok(match install_placement(script)? {
            InstallPlacement::Append => None,
            InstallPlacement::BeforeEarlyExit { offset, site } => {
                Some(TestBarrier { offset, site })
            }
            InstallPlacement::BeforePipeStatus { offset, early_exit } => Some(TestBarrier {
                offset,
                site: early_exit.unwrap_or(EarlyExitSite {
                    line: 1,
                    kind: EarlyExit::Exit,
                }),
            }),
        })
    }

    fn install_site(script: &str) -> Option<EarlyExitSite> {
        first_install_barrier(script)
            .unwrap()
            .map(|barrier| barrier.site)
    }

    fn shadow_site(script: &str) -> Option<EarlyExitSite> {
        first_shadowing_site(script).unwrap()
    }

    // --- Unconditional top-level `exit` ---

    #[test]
    fn bare_top_level_exit_triggers_install_and_shadow() {
        let expected = Some(EarlyExitSite {
            line: 2,
            kind: EarlyExit::Exit,
        });
        assert_eq!(install_site("#!/bin/sh\nexit\n"), expected);
        assert_eq!(shadow_site("#!/bin/sh\nexit\n"), expected);
    }

    #[test]
    fn top_level_exit_with_status_triggers_install_and_shadow() {
        let expected = Some(EarlyExitSite {
            line: 2,
            kind: EarlyExit::Exit,
        });
        assert_eq!(install_site("#!/bin/sh\nexit 0\n"), expected);
        assert_eq!(shadow_site("#!/bin/sh\nexit 0\n"), expected);
    }

    #[test]
    fn exit_after_semicolon_triggers_install_and_shadow() {
        let expected = Some(EarlyExitSite {
            line: 2,
            kind: EarlyExit::Exit,
        });
        assert_eq!(install_site("#!/bin/sh\necho done; exit 0\n"), expected);
        assert_eq!(shadow_site("#!/bin/sh\necho done; exit 0\n"), expected);
    }

    #[test]
    fn assignment_prefixed_exit_triggers_install_and_shadow() {
        let expected = Some(EarlyExitSite {
            line: 2,
            kind: EarlyExit::Exit,
        });
        assert_eq!(install_site("#!/bin/sh\nFOO=1 exit 0\n"), expected);
        assert_eq!(shadow_site("#!/bin/sh\nFOO=1 exit 0\n"), expected);
    }

    #[test]
    fn redirection_prefixed_exit_triggers_install_and_shadow() {
        let script = "#!/bin/sh\n2>/dev/null exit 0\n";
        let barrier = first_install_barrier(script).unwrap().unwrap();
        assert_eq!(
            barrier.site,
            EarlyExitSite {
                line: 2,
                kind: EarlyExit::Exit
            }
        );
        assert_eq!(&script[barrier.offset..], "2>/dev/null exit 0\n");
        assert_eq!(shadow_site(script), Some(barrier.site));
    }

    #[test]
    fn exit_after_background_command_triggers_install_and_shadow() {
        let expected = Some(EarlyExitSite {
            line: 2,
            kind: EarlyExit::Exit,
        });
        assert_eq!(install_site("#!/bin/sh\nbg_cmd & exit 0\n"), expected);
        assert_eq!(shadow_site("#!/bin/sh\nbg_cmd & exit 0\n"), expected);
    }

    #[test]
    fn exit_leading_an_and_list_triggers_install_and_shadow() {
        let expected = Some(EarlyExitSite {
            line: 2,
            kind: EarlyExit::Exit,
        });
        assert_eq!(install_site("#!/bin/sh\nexit 0 && echo never\n"), expected);
        assert_eq!(shadow_site("#!/bin/sh\nexit 0 && echo never\n"), expected);
    }

    #[test]
    fn negated_exit_triggers_install_and_shadow() {
        let expected = Some(EarlyExitSite {
            line: 2,
            kind: EarlyExit::Exit,
        });
        assert_eq!(install_site("#!/bin/sh\n! exit 0\n"), expected);
        assert_eq!(shadow_site("#!/bin/sh\n! exit 0\n"), expected);
    }

    #[test]
    fn exhaustive_and_or_exit_triggers_install_and_shadow() {
        let script = "#!/bin/sh\n[ -x tool ] && exec tool || exit 1\n";
        let expected = Some(EarlyExitSite {
            line: 2,
            kind: EarlyExit::Exec,
        });
        assert_eq!(install_site(script), expected);
        assert_eq!(shadow_site(script), expected);
    }

    #[test]
    fn top_level_brace_group_ending_in_exit_triggers_install_and_shadow() {
        let script = "#!/bin/sh\n{\n  echo done\n  exit 0\n}\n";
        let barrier = first_install_barrier(script).unwrap().unwrap();
        assert_eq!(
            barrier.site,
            EarlyExitSite {
                line: 4,
                kind: EarlyExit::Exit
            }
        );
        assert!(script[barrier.offset..].starts_with("{\n"));
        assert_eq!(shadow_site(script), Some(barrier.site));
    }

    // --- Exhaustive compound statements (`pre-commit` style `if` and `case`) ---

    #[test]
    fn pre_commit_style_exhaustive_if_places_section_before_if_and_shadows_trailing_code() {
        let script = "#!/usr/bin/env bash\n\
            INSTALL_PYTHON=/opt/venv/bin/python\n\
            ARGS=(hook-impl --config=.pre-commit-config.yaml --hook-type=pre-commit)\n\
            if [ -x \"$INSTALL_PYTHON\" ]; then\n\
                exec \"$INSTALL_PYTHON\" -mpre_commit \"${ARGS[@]}\"\n\
            elif command -v pre-commit > /dev/null; then\n\
                exec pre-commit \"${ARGS[@]}\"\n\
            else\n\
                echo '`pre-commit` not found' 1>&2\n\
                exit 1\n\
            fi\n";
        let barrier = first_install_barrier(script).unwrap().unwrap();
        assert_eq!(
            barrier.site,
            EarlyExitSite {
                line: 5,
                kind: EarlyExit::Exec
            }
        );
        assert!(
            script[barrier.offset..].starts_with("if [ -x \"$INSTALL_PYTHON\" ]; then"),
            "must insert at top level before `if`, got: {:?}",
            &script[barrier.offset..]
        );
        assert_eq!(shadow_site(script), Some(barrier.site));
    }

    #[test]
    fn exhaustive_case_with_catch_all_places_section_before_case_and_shadows_trailing_code() {
        let script = "#!/bin/sh\ncase \"$1\" in\n  fast) exec fast-hook ;;\n  *) exit 1 ;;\nesac\n";
        let barrier = first_install_barrier(script).unwrap().unwrap();
        assert_eq!(
            barrier.site,
            EarlyExitSite {
                line: 3,
                kind: EarlyExit::Exec
            }
        );
        assert!(script[barrier.offset..].starts_with("case \"$1\" in"));
        assert_eq!(shadow_site(script), Some(barrier.site));
    }

    #[test]
    fn multiline_if_with_exec_places_section_before_if_without_false_shadowing() {
        let script = "#!/bin/sh\nif [ -x tool ]; then\n  exec tool \"$@\"\nfi\necho fallback\n";
        let barrier = first_install_barrier(script).unwrap().unwrap();
        assert_eq!(
            barrier.site,
            EarlyExitSite {
                line: 3,
                kind: EarlyExit::Exec
            }
        );
        assert!(script[barrier.offset..].starts_with("if [ -x tool ]; then"));
        assert_eq!(shadow_site(script), None);
    }

    // --- Conditional `exit` guards and non-terminating constructs ---

    #[test]
    fn single_line_if_exit_guard_does_not_trigger() {
        let script = "#!/bin/sh\nif [ -f foo ]; then exit 1; fi\n";
        assert_eq!(install_site(script), None);
        assert_eq!(shadow_site(script), None);
    }

    #[test]
    fn multiline_if_exit_guard_does_not_trigger() {
        let script = "#!/bin/sh\nif ! check; then\n  exit 1\nfi\n";
        assert_eq!(install_site(script), None);
        assert_eq!(shadow_site(script), None);
    }

    #[test]
    fn or_list_exit_guard_does_not_trigger() {
        let script = "#!/bin/sh\nmy_check || exit 1\n";
        assert_eq!(install_site(script), None);
        assert_eq!(shadow_site(script), None);
    }

    #[test]
    fn and_list_exit_guard_does_not_trigger() {
        let script = "#!/bin/sh\nmy_check && exit 0\n";
        assert_eq!(install_site(script), None);
        assert_eq!(shadow_site(script), None);
    }

    #[test]
    fn multiline_or_list_exit_guard_does_not_trigger() {
        let script = "#!/bin/sh\nmy_check ||\n  # abort on failure\n  exit 1\n";
        assert_eq!(install_site(script), None);
        assert_eq!(shadow_site(script), None);
    }

    #[test]
    fn backgrounded_exit_does_not_trigger() {
        let script = "#!/bin/sh\nexit 0 &\n";
        assert_eq!(install_site(script), None);
        assert_eq!(shadow_site(script), None);
    }

    #[test]
    fn piped_exit_does_not_trigger() {
        let script = "#!/bin/sh\nexit 0 | cat\n";
        assert_eq!(install_site(script), None);
        assert_eq!(shadow_site(script), None);
    }

    #[test]
    fn subshell_exit_does_not_trigger() {
        let script = "#!/bin/sh\n(\n  exit 0\n)\n";
        assert_eq!(install_site(script), None);
        assert_eq!(shadow_site(script), None);
    }

    #[test]
    fn command_substitution_exit_does_not_trigger() {
        let script = "#!/bin/sh\nx=$(exit 0)\n";
        assert_eq!(install_site(script), None);
        assert_eq!(shadow_site(script), None);
    }

    #[test]
    fn backtick_command_substitution_exit_does_not_trigger() {
        let script = "#!/bin/sh\nx=`exit 0`\n";
        assert_eq!(install_site(script), None);
        assert_eq!(shadow_site(script), None);
    }

    #[test]
    fn function_body_exit_does_not_trigger() {
        let script = "#!/bin/sh\nfoo() {\n  exit 0\n}\n";
        assert_eq!(install_site(script), None);
        assert_eq!(shadow_site(script), None);
    }

    #[test]
    fn bash_function_keyword_body_exit_does_not_trigger() {
        let script = "#!/bin/sh\nfunction foo {\n  exit 0\n}\n";
        assert_eq!(install_site(script), None);
        assert_eq!(shadow_site(script), None);
    }

    #[test]
    fn non_exhaustive_case_exit_does_not_trigger() {
        let script = "#!/bin/sh\ncase \"$1\" in\n  skip) exit 0 ;;\n  *) echo ok ;;\nesac\n";
        assert_eq!(install_site(script), None);
        assert_eq!(shadow_site(script), None);
    }

    #[test]
    fn loop_body_exit_does_not_trigger() {
        let script = "#!/bin/sh\nfor x in a b; do\n  exit 0\ndone\n";
        assert_eq!(install_site(script), None);
        assert_eq!(shadow_site(script), None);
    }

    #[test]
    fn while_loop_body_exit_does_not_trigger() {
        let script = "#!/bin/sh\nwhile read -r line; do\n  exit 0\ndone\n";
        assert_eq!(install_site(script), None);
        assert_eq!(shadow_site(script), None);
    }

    #[test]
    fn heredoc_body_exit_and_exec_do_not_trigger() {
        let script = "#!/bin/sh\ncat <<'EOF'\nexit 0\nexec other-tool\nEOF\n";
        assert_eq!(install_site(script), None);
        assert_eq!(shadow_site(script), None);
    }

    #[test]
    fn apostrophe_in_heredoc_inside_command_substitution_does_not_hide_following_exit() {
        let script = "msg=$(cat <<EOF\ndon't\nEOF\n)\nexit 0\n";
        let expected = Some(EarlyExitSite {
            line: 5,
            kind: EarlyExit::Exit,
        });
        assert_eq!(install_site(script), expected);
        assert_eq!(shadow_site(script), expected);
    }

    #[test]
    fn multiline_double_quoted_exit_does_not_trigger() {
        let script = "#!/bin/sh\necho \"hello\nexit 0\nworld\"\n";
        assert_eq!(install_site(script), None);
        assert_eq!(shadow_site(script), None);
    }

    #[test]
    fn multiline_single_quoted_exit_does_not_trigger() {
        let script = "#!/bin/sh\necho 'hello\nexit 0\nworld'\n";
        assert_eq!(install_site(script), None);
        assert_eq!(shadow_site(script), None);
    }

    #[test]
    fn line_continued_exit_argument_does_not_trigger() {
        let script = "#!/bin/sh\necho \\\nexit 0\n";
        assert_eq!(install_site(script), None);
        assert_eq!(shadow_site(script), None);
    }

    #[test]
    fn exit_as_command_argument_or_comment_or_variable_does_not_trigger() {
        let script = "#!/bin/sh\n# exit 0\nexit_code=0\necho exit 0\ntrap 'exit 0' EXIT\n";
        assert_eq!(install_site(script), None);
        assert_eq!(shadow_site(script), None);
    }

    #[test]
    fn unconditional_exit_after_conditional_block_and_heredoc_is_found_on_its_own_line() {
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
        let barrier = first_install_barrier(script).unwrap().unwrap();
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
        let barrier = first_install_barrier(script).unwrap().unwrap();
        assert_eq!(
            barrier.site,
            EarlyExitSite {
                line: 4,
                kind: EarlyExit::Exit
            }
        );
        assert!(script[barrier.offset..].starts_with("if [ -f a ]; then"));
        assert_eq!(shadow_site(script), Some(barrier.site));
    }

    // --- Individual `exec` behavioral paths (retaining all 14 original tests) ---

    #[test]
    fn a_plain_exec_of_a_command_counts() {
        let expected = Some(EarlyExitSite {
            line: 1,
            kind: EarlyExit::Exec,
        });
        assert_eq!(install_site("exec npx lint-staged"), expected);
        assert_eq!(shadow_site("exec npx lint-staged"), expected);
    }

    #[test]
    fn an_exec_whose_redirections_precede_a_command_counts() {
        let expected = Some(EarlyExitSite {
            line: 1,
            kind: EarlyExit::Exec,
        });
        assert_eq!(install_site("exec 2>&1 other-tool"), expected);
        assert_eq!(shadow_site("exec 2>&1 other-tool"), expected);
    }

    #[test]
    fn a_redirection_target_in_its_own_word_is_skipped_before_the_command() {
        let expected = Some(EarlyExitSite {
            line: 1,
            kind: EarlyExit::Exec,
        });
        assert_eq!(install_site("exec > log other-tool"), expected);
        assert_eq!(shadow_site("exec > log other-tool"), expected);
    }

    #[test]
    fn an_assignment_prefixed_exec_counts() {
        let expected = Some(EarlyExitSite {
            line: 1,
            kind: EarlyExit::Exec,
        });
        assert_eq!(install_site("FOO=bar exec sh -c 'x'"), expected);
        assert_eq!(shadow_site("FOO=bar exec sh -c 'x'"), expected);
    }

    #[test]
    fn a_quoted_assignment_value_stays_one_word() {
        let expected = Some(EarlyExitSite {
            line: 1,
            kind: EarlyExit::Exec,
        });
        assert_eq!(install_site("HOOK=\"a b\" exec \"$tool\""), expected);
        assert_eq!(shadow_site("HOOK=\"a b\" exec \"$tool\""), expected);
    }

    #[test]
    fn an_exec_after_a_command_separator_counts_for_install_only() {
        assert_eq!(
            install_site("[ -x tool ] && exec tool"),
            Some(EarlyExitSite {
                line: 1,
                kind: EarlyExit::Exec
            })
        );
        assert_eq!(shadow_site("[ -x tool ] && exec tool"), None);
    }

    #[test]
    fn an_exec_after_a_keyword_counts_for_install_only() {
        assert_eq!(
            install_site("if true; then exec tool; fi"),
            Some(EarlyExitSite {
                line: 1,
                kind: EarlyExit::Exec
            })
        );
        assert_eq!(shadow_site("if true; then exec tool; fi"), None);
    }

    #[test]
    fn an_exec_past_its_own_options_counts() {
        let expected = Some(EarlyExitSite {
            line: 1,
            kind: EarlyExit::Exec,
        });
        assert_eq!(install_site("exec -a name tool"), expected);
        assert_eq!(shadow_site("exec -a name tool"), expected);
    }

    #[test]
    fn a_redirection_only_exec_does_not_count() {
        assert_eq!(install_site("exec 1>&2"), None);
        assert_eq!(shadow_site("exec 1>&2"), None);
    }

    #[test]
    fn redirections_with_separate_targets_alone_do_not_count() {
        assert_eq!(install_site("exec > log 2>&1"), None);
        assert_eq!(shadow_site("exec > log 2>&1"), None);
    }

    #[test]
    fn a_bare_exec_does_not_count() {
        assert_eq!(install_site("exec"), None);
        assert_eq!(shadow_site("exec"), None);
    }

    #[test]
    fn an_exec_inside_quotes_does_not_count() {
        assert_eq!(install_site("echo 'exec tool'"), None);
        assert_eq!(shadow_site("echo 'exec tool'"), None);
    }

    #[test]
    fn an_exec_in_a_comment_does_not_count() {
        assert_eq!(install_site("echo done # exec tool"), None);
        assert_eq!(shadow_site("echo done # exec tool"), None);
    }

    #[test]
    fn a_word_beginning_with_exec_is_not_exec() {
        assert_eq!(install_site("executable=1"), None);
        assert_eq!(shadow_site("executable=1"), None);
    }

    #[test]
    fn exec_inside_subshell_or_function_does_not_count() {
        assert_eq!(install_site("(exec tool)"), None);
        assert_eq!(install_site("foo() { exec tool; }"), None);
    }

    #[test]
    fn earliest_early_exit_wins_when_both_exit_and_exec_appear() {
        assert_eq!(
            install_site("#!/bin/sh\nexit 0\nexec other-tool\n"),
            Some(EarlyExitSite {
                line: 2,
                kind: EarlyExit::Exit
            })
        );
        assert_eq!(
            install_site("#!/bin/sh\nexec other-tool\nexit 0\n"),
            Some(EarlyExitSite {
                line: 2,
                kind: EarlyExit::Exec
            })
        );
    }

    #[test]
    fn unparseable_shell_syntax_returns_parse_error_instead_of_none() {
        let broken = "#!/bin/sh\nif [ -f foo ]; then\n  echo unclosed\n";
        assert!(first_install_barrier(broken).is_err());
        assert!(first_shadowing_site(broken).is_err());
    }

    #[test]
    fn exit_reading_bash_pipestatus_backs_up_before_preceding_pipeline() {
        let script = "#!/usr/bin/env bash\ncheck 2>&1 | tee log\nexit \"${PIPESTATUS[0]}\"\n";
        let barrier = first_install_barrier(script).unwrap().unwrap();
        assert_eq!(barrier.offset, script.find("check 2>&1 | tee log").unwrap());
        assert_eq!(
            barrier.site,
            EarlyExitSite {
                line: 3,
                kind: EarlyExit::Exit
            }
        );
    }

    #[test]
    fn exhaustive_if_reading_bash_pipestatus_backs_up_before_preceding_pipeline() {
        let script = concat!(
            "#!/usr/bin/env bash\n",
            "check 2>&1 | tee log\n",
            "if [ \"${PIPESTATUS[0]}\" -ne 0 ]; then\n",
            "  exit 1\n",
            "else\n",
            "  exit 0\n",
            "fi\n",
        );
        let barrier = first_install_barrier(script).unwrap().unwrap();
        assert_eq!(barrier.offset, script.find("check 2>&1 | tee log").unwrap());
        assert_eq!(
            barrier.site,
            EarlyExitSite {
                line: 4,
                kind: EarlyExit::Exit
            }
        );
    }

    #[test]
    fn exit_reading_zsh_pipestatus_backs_up_before_preceding_pipeline() {
        let script = "#!/usr/bin/env zsh\ncheck 2>&1 | tee log\nexit $pipestatus[1]\n";
        let barrier = first_install_barrier(script).unwrap().unwrap();
        assert_eq!(barrier.offset, script.find("check 2>&1 | tee log").unwrap());
        assert_eq!(
            barrier.site,
            EarlyExitSite {
                line: 3,
                kind: EarlyExit::Exit
            }
        );
    }

    #[test]
    fn exit_reading_pipestatus_places_section_before_first_command() {
        let script = concat!(
            "#!/usr/bin/env bash\n",
            "if [ -f .git/block ]; then exit 1; fi\n",
            "check 2>&1 | tee log\n",
            "exit \"${PIPESTATUS[0]}\"\n",
        );
        let barrier = first_install_barrier(script).unwrap().unwrap();
        assert_eq!(barrier.offset, script.find("if [ -f .git/block ]").unwrap());
    }

    #[test]
    fn comment_mentioning_pipestatus_does_not_shift_plain_exit_barrier() {
        let script = concat!(
            "#!/usr/bin/env bash\n",
            "run_guard\n",
            "# PIPESTATUS is not read here\n",
            "exit 0\n",
        );
        let barrier = first_install_barrier(script).unwrap().unwrap();
        assert_eq!(barrier.offset, script.find("exit 0").unwrap());
    }

    #[test]
    fn same_line_assignment_and_exit_reading_pipestatus_places_before_first_command() {
        let script = concat!(
            "#!/usr/bin/env bash\n",
            "check 2>&1 | tee log\n",
            "rc=${PIPESTATUS[0]}; exit $rc\n",
        );
        let barrier = first_install_barrier(script).unwrap().unwrap();
        assert_eq!(barrier.offset, script.find("check 2>&1 | tee log").unwrap());
    }

    #[test]
    fn same_line_guard_and_exit_reading_pipestatus_places_before_first_command() {
        let script = concat!(
            "#!/usr/bin/env bash\n",
            "check 2>&1 | tee log\n",
            "[ \"${PIPESTATUS[0]}\" -eq 0 ] || exit 1; exit 0\n",
        );
        let barrier = first_install_barrier(script).unwrap().unwrap();
        assert_eq!(barrier.offset, script.find("check 2>&1 | tee log").unwrap());
    }

    #[test]
    fn multi_pipeline_pipestatus_hook_places_before_first_command() {
        let script = concat!(
            "#!/usr/bin/env bash\n",
            "check1 2>&1 | tee log1\n",
            "[ \"${PIPESTATUS[0]}\" -eq 0 ] || exit 1\n",
            "if check2 | tee log2 && [ \"${PIPESTATUS[0]}\" -eq 0 ]; then\n",
            "  exit 0\n",
            "else\n",
            "  exit 1\n",
            "fi\n",
        );
        let barrier = first_install_barrier(script).unwrap().unwrap();
        assert_eq!(
            barrier.offset,
            script.find("check1 2>&1 | tee log1").unwrap()
        );
    }

    #[test]
    fn function_definition_between_pipeline_and_pipestatus_exit_places_before_first_command() {
        let script = concat!(
            "#!/usr/bin/env bash\n",
            "check 2>&1 | tee log\n",
            "helper() { echo hi; }\n",
            "exit \"${PIPESTATUS[0]}\"\n",
        );
        let barrier = first_install_barrier(script).unwrap().unwrap();
        assert_eq!(barrier.offset, script.find("check 2>&1 | tee log").unwrap());
    }

    #[test]
    fn bare_assignment_between_pipeline_and_zsh_pipestatus_places_before_first_command() {
        let script = concat!(
            "#!/usr/bin/env zsh\n",
            "false | true\n",
            "x=ok\n",
            "exit \"$pipestatus[1]\"\n",
        );
        let barrier = first_install_barrier(script).unwrap().unwrap();
        assert_eq!(barrier.offset, script.find("false | true").unwrap());
    }

    #[test]
    fn negated_single_command_before_pipestatus_exit_places_before_first_command() {
        let script = "#!/usr/bin/env bash\n! false\nexit \"${PIPESTATUS[0]}\"\n";
        let barrier = first_install_barrier(script).unwrap().unwrap();
        assert_eq!(barrier.offset, script.find("! false").unwrap());
    }

    #[test]
    fn exit_trap_calling_function_reading_pipestatus_places_before_first_command() {
        let script = concat!(
            "#!/usr/bin/env bash\n",
            "finish() { rc=${PIPESTATUS[0]}; rm -f check.log; exit \"$rc\"; }\n",
            "trap finish EXIT\n",
            "check 2>&1 | tee check.log\n",
        );
        assert_eq!(
            install_placement(script).unwrap(),
            InstallPlacement::BeforePipeStatus {
                offset: script.find("finish()").unwrap(),
                early_exit: None,
            }
        );
    }

    #[test]
    fn exit_trap_calling_function_reading_pipestatus_with_bare_exit_places_before_first_command() {
        let script = concat!(
            "#!/usr/bin/env bash\n",
            "finish() { rc=${PIPESTATUS[0]}; rm -f check.log; exit \"$rc\"; }\n",
            "trap finish EXIT\n",
            "check 2>&1 | tee check.log\n",
            "exit\n",
        );
        assert_eq!(
            install_placement(script).unwrap(),
            InstallPlacement::BeforePipeStatus {
                offset: script.find("finish()").unwrap(),
                early_exit: Some(EarlyExitSite {
                    line: 5,
                    kind: EarlyExit::Exit
                }),
            }
        );
    }

    #[test]
    fn zsh_extended_test_between_pipeline_and_pipestatus_places_before_first_command() {
        let script = concat!(
            "#!/usr/bin/env zsh\n",
            "check 2>&1 | tee log\n",
            "[[ -n \"$NOPE\" ]] && print verbose\n",
            "exit $pipestatus[1]\n",
        );
        assert_eq!(
            install_placement(script).unwrap(),
            InstallPlacement::BeforePipeStatus {
                offset: script.find("check 2>&1 | tee log").unwrap(),
                early_exit: Some(EarlyExitSite {
                    line: 4,
                    kind: EarlyExit::Exit
                }),
            }
        );
    }

    #[test]
    fn zsh_arithmetic_between_pipeline_and_pipestatus_places_before_first_command() {
        let script = concat!(
            "#!/usr/bin/env zsh\n",
            "check 2>&1 | tee log\n",
            "(( n = 1 ))\n",
            "exit $pipestatus[1]\n",
        );
        assert_eq!(
            install_placement(script).unwrap(),
            InstallPlacement::BeforePipeStatus {
                offset: script.find("check 2>&1 | tee log").unwrap(),
                early_exit: Some(EarlyExitSite {
                    line: 4,
                    kind: EarlyExit::Exit
                }),
            }
        );
    }

    #[test]
    fn leading_bare_redirection_in_zsh_pipestatus_hook_stays_below_shebang() {
        let script = concat!(
            "#!/usr/bin/env zsh\n",
            "# header comment\n",
            "> check.log\n",
            "check 2>&1 | tee -a check.log\n",
            "if [ $pipestatus[1] -ne 0 ]; then exit 1; fi\n",
        );
        assert_eq!(
            install_placement(script).unwrap(),
            InstallPlacement::BeforePipeStatus {
                offset: script.find("> check.log").unwrap(),
                early_exit: None,
            }
        );
    }

    #[test]
    fn leading_bare_redirection_in_zsh_arithmetic_pipestatus_hook_stays_below_shebang() {
        let script = concat!(
            "#!/usr/bin/env zsh\n",
            "> check.log\n",
            "check 2>&1 | tee -a check.log\n",
            "(( pipestatus[1] == 0 )) || exit 1\n",
        );
        assert_eq!(
            install_placement(script).unwrap(),
            InstallPlacement::BeforePipeStatus {
                offset: script.find("> check.log").unwrap(),
                early_exit: None,
            }
        );
    }

    #[test]
    fn barrier_line_starting_with_bare_redirection_places_at_barrier_line_not_above_shebang() {
        let script = concat!(
            "#!/usr/bin/env bash\n",
            "echo before\n",
            "> check.log; exit 0\n",
        );
        assert_eq!(
            install_placement(script).unwrap(),
            InstallPlacement::BeforeEarlyExit {
                offset: script.find("> check.log; exit 0").unwrap(),
                site: EarlyExitSite {
                    line: 3,
                    kind: EarlyExit::Exit
                },
            }
        );
    }

    #[test]
    fn trailing_bare_redirection_on_first_line_stays_below_shebang() {
        let script = concat!(
            "#!/usr/bin/env bash\n",
            "rm -f old.log; > check.log\n",
            "check 2>&1 | tee -a check.log\n",
            "exit \"${PIPESTATUS[0]}\"\n",
        );
        assert_eq!(
            install_placement(script).unwrap(),
            InstallPlacement::BeforePipeStatus {
                offset: script.find("rm -f old.log").unwrap(),
                early_exit: Some(EarlyExitSite {
                    line: 4,
                    kind: EarlyExit::Exit
                }),
            }
        );
    }

    #[test]
    fn multiline_bare_redirection_or_list_at_start_of_pipestatus_hook_is_not_split() {
        let script = concat!(
            "#!/usr/bin/env bash\n",
            "> check.log ||\n",
            "  exit 1\n",
            "check 2>&1 | tee -a check.log\n",
            "exit \"${PIPESTATUS[0]}\"\n",
        );
        assert_eq!(
            install_placement(script).unwrap(),
            InstallPlacement::BeforePipeStatus {
                offset: script.find("> check.log ||").unwrap(),
                early_exit: Some(EarlyExitSite {
                    line: 5,
                    kind: EarlyExit::Exit
                }),
            }
        );
    }

    #[test]
    fn multiline_bare_redirection_and_exec_after_heredoc_is_not_split() {
        let script = concat!(
            "#!/bin/sh\n",
            "cat <<'EOF'\n",
            "inside heredoc\n",
            "EOF\n",
            "# comment before barrier\n",
            "> done.log &&\n",
            "  exec true\n",
        );
        assert_eq!(
            install_placement(script).unwrap(),
            InstallPlacement::BeforeEarlyExit {
                offset: script.find("> done.log &&").unwrap(),
                site: EarlyExitSite {
                    line: 7,
                    kind: EarlyExit::Exec
                },
            }
        );
    }
}
