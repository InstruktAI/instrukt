//! Shell script analysis for hook sections, backed by the conforming
//! POSIX/bash parser `brush-parser`.
//!
//! Determines (1) whether a shell prefix before an existing instrukt section
//! unconditionally ends or replaces the shell along every execution path
//! (making the section unreachable), and (2) the earliest top-level statement
//! boundary where an installed section must be placed so it runs before any
//! unconditional termination or reachable `exec <command>` without ever landing
//! inside a branch, loop, `case` arm, function, subshell, heredoc, or string.

use std::collections::HashSet;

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

/// The shell script could not be parsed by `brush-parser`, so top-level
/// control flow cannot be determined safely.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct ShellParseError(pub String);

/// Parses `text` as a POSIX/bash shell script and returns the latest safe
/// top-level complete-command boundary before the first barrier that an
/// installed hook section must precede: either a complete command containing an
/// unconditional termination (`exit`, `exec <command>`, exhaustive
/// `if`/`elif`/`else`, exhaustive `case` with catch-all `*`, or terminating
/// brace group) or a reachable `exec <command>` (outside functions, subshells,
/// and multi-stage pipelines), or EOF when an `EXIT` trap reads pipeline
/// statuses. Walks backward over complete commands while incoming `PIPESTATUS`
/// or `pipestatus` remains live across the candidate boundary.
pub(crate) fn first_install_barrier(text: &str) -> Result<Option<Barrier>, ShellParseError> {
    let program = parse_shell(text)?;
    let cmds = &program.complete_commands;
    let n = cmds.len();
    let fns_reading = collect_pipe_status_functions(&program);
    let exit_trap_site = find_pipe_status_exit_trap(&program);
    let has_exit_trap = exit_trap_site.is_some();

    let mut barrier_idx = n;
    let mut barrier_site = None;
    for (idx, cmd) in cmds.iter().enumerate() {
        if let Some(site) = list_definitely_terminates(cmd).or_else(|| list_reachable_exec(cmd)) {
            barrier_idx = idx;
            barrier_site = Some(site);
            break;
        }
    }

    let suffix_effect = compute_suffix_effects(cmds, &fns_reading, has_exit_trap);
    let mut k = barrier_idx;
    while k > 0 && suffix_effect[k] == PipeStatusEffect::ReadsIncoming {
        k -= 1;
    }

    if let Some(site) = barrier_site {
        return Ok(Some(Barrier {
            offset: complete_command_offset(text, &cmds[k]),
            site,
        }));
    }
    if k < n
        && let Some(site) = exit_trap_site
    {
        return Ok(Some(Barrier {
            offset: complete_command_offset(text, &cmds[k]),
            site,
        }));
    }

    Ok(None)
}

/// Whether an existing section spanning `section_start..section_end` in a valid
/// shell script `text` sits at an unsafe pipe-status boundary: at least one
/// top-level command precedes the section, and the script after the section
/// reads incoming `PIPESTATUS` or `pipestatus` before overwriting it.
pub(crate) fn section_splits_pipe_status(
    text: &str,
    section_start: usize,
    section_end: usize,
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
    let Ok(suffix) = parse_shell(&text[section_end..]) else {
        return false;
    };
    let fns_reading = collect_pipe_status_functions(&whole);
    let has_exit_trap = find_pipe_status_exit_trap(&whole).is_some();
    let effects = compute_suffix_effects(&suffix.complete_commands, &fns_reading, has_exit_trap);
    effects[0] == PipeStatusEffect::ReadsIncoming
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

fn complete_command_offset(text: &str, cmd: &CompoundList) -> usize {
    cmd.location()
        .map_or(0, |span| line_start_offset(text, span.start.byte_offset))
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

/// Abstract transfer effect of a shell AST node on incoming pipeline-status
/// arrays (`PIPESTATUS` in bash, `pipestatus` in zsh).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PipeStatusEffect {
    /// Execution may read incoming `PIPESTATUS` / `pipestatus` before every
    /// path overwrites it.
    ReadsIncoming,
    /// Execution is guaranteed to overwrite `PIPESTATUS` / `pipestatus` on
    /// every path before reading it.
    OverwritesFirst,
    /// Execution neither reads incoming `PIPESTATUS` / `pipestatus` nor is
    /// guaranteed to overwrite it across shells (for example function
    /// definitions or bare variable assignments in zsh).
    Transparent,
}

fn seq_pipe_status(a: PipeStatusEffect, b: PipeStatusEffect) -> PipeStatusEffect {
    match a {
        PipeStatusEffect::ReadsIncoming => PipeStatusEffect::ReadsIncoming,
        PipeStatusEffect::OverwritesFirst => PipeStatusEffect::OverwritesFirst,
        PipeStatusEffect::Transparent => b,
    }
}

fn join_pipe_status(a: PipeStatusEffect, b: PipeStatusEffect) -> PipeStatusEffect {
    match (a, b) {
        (PipeStatusEffect::ReadsIncoming, _) | (_, PipeStatusEffect::ReadsIncoming) => {
            PipeStatusEffect::ReadsIncoming
        }
        (PipeStatusEffect::OverwritesFirst, PipeStatusEffect::OverwritesFirst) => {
            PipeStatusEffect::OverwritesFirst
        }
        _ => PipeStatusEffect::Transparent,
    }
}

fn compute_suffix_effects(
    cmds: &[CompoundList],
    fns_reading: &HashSet<String>,
    has_exit_trap: bool,
) -> Vec<PipeStatusEffect> {
    let n = cmds.len();
    let mut suffix = vec![PipeStatusEffect::Transparent; n + 1];
    if has_exit_trap {
        suffix[n] = PipeStatusEffect::ReadsIncoming;
    }
    for i in (0..n).rev() {
        let eff = list_pipe_status_effect(&cmds[i], fns_reading, has_exit_trap);
        suffix[i] = seq_pipe_status(eff, suffix[i + 1]);
    }
    suffix
}

fn collect_pipe_status_functions(program: &ast::Program) -> HashSet<String> {
    let mut defs: Vec<(String, &CompoundCommand)> = Vec::new();
    for cmd in &program.complete_commands {
        collect_function_defs_in_list(cmd, &mut defs);
    }
    let mut reading = HashSet::new();
    loop {
        let mut changed = false;
        for (name, body) in &defs {
            if !reading.contains(name)
                && compound_pipe_status_effect(body, &reading, false)
                    == PipeStatusEffect::ReadsIncoming
            {
                reading.insert(name.clone());
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    reading
}

fn collect_function_defs_in_list<'a>(
    list: &'a CompoundList,
    out: &mut Vec<(String, &'a CompoundCommand)>,
) {
    for item in &list.0 {
        collect_function_defs_in_pipeline(&item.0.first, out);
        for branch in &item.0.additional {
            match branch {
                AndOr::And(pipeline) | AndOr::Or(pipeline) => {
                    collect_function_defs_in_pipeline(pipeline, out);
                }
            }
        }
    }
}

fn collect_function_defs_in_pipeline<'a>(
    pipeline: &'a Pipeline,
    out: &mut Vec<(String, &'a CompoundCommand)>,
) {
    for cmd in &pipeline.seq {
        match cmd {
            Command::Function(func) => {
                out.push((unquote_str(&func.fname.value), &func.body.0));
                collect_function_defs_in_compound(&func.body.0, out);
            }
            Command::Compound(compound, _) => collect_function_defs_in_compound(compound, out),
            Command::Simple(_) => {}
        }
    }
}

fn collect_function_defs_in_compound<'a>(
    compound: &'a CompoundCommand,
    out: &mut Vec<(String, &'a CompoundCommand)>,
) {
    match compound {
        CompoundCommand::BraceGroup(group) => collect_function_defs_in_list(&group.list, out),
        CompoundCommand::Subshell(sub) => collect_function_defs_in_list(&sub.list, out),
        CompoundCommand::IfClause(if_cmd) => {
            collect_function_defs_in_list(&if_cmd.condition, out);
            collect_function_defs_in_list(&if_cmd.then, out);
            if let Some(elses) = &if_cmd.elses {
                for clause in elses {
                    if let Some(cond) = &clause.condition {
                        collect_function_defs_in_list(cond, out);
                    }
                    collect_function_defs_in_list(&clause.body, out);
                }
            }
        }
        CompoundCommand::CaseClause(case_cmd) => {
            for arm in &case_cmd.cases {
                if let Some(body) = &arm.cmd {
                    collect_function_defs_in_list(body, out);
                }
            }
        }
        CompoundCommand::ForClause(clause) => collect_function_defs_in_list(&clause.body.list, out),
        CompoundCommand::ArithmeticForClause(clause) => {
            collect_function_defs_in_list(&clause.body.list, out);
        }
        CompoundCommand::WhileClause(clause) | CompoundCommand::UntilClause(clause) => {
            collect_function_defs_in_list(&clause.0, out);
            collect_function_defs_in_list(&clause.1.list, out);
        }
        CompoundCommand::Coprocess(_)
        | CompoundCommand::Arithmetic(_)
        | CompoundCommand::ExtendedTest(_) => {}
    }
}

/// Finds a `trap` command installing an `EXIT` (or `0`) trap whose action text
/// references `PIPESTATUS` or `pipestatus`.
fn find_pipe_status_exit_trap(program: &ast::Program) -> Option<EarlyExitSite> {
    program
        .complete_commands
        .iter()
        .find_map(find_pipe_status_exit_trap_in_list)
}

fn find_pipe_status_exit_trap_in_list(list: &CompoundList) -> Option<EarlyExitSite> {
    for item in &list.0 {
        if let Some(site) = find_pipe_status_exit_trap_in_pipeline(&item.0.first) {
            return Some(site);
        }
        for branch in &item.0.additional {
            let pipeline = match branch {
                AndOr::And(p) | AndOr::Or(p) => p,
            };
            if let Some(site) = find_pipe_status_exit_trap_in_pipeline(pipeline) {
                return Some(site);
            }
        }
    }
    None
}

fn find_pipe_status_exit_trap_in_pipeline(pipeline: &Pipeline) -> Option<EarlyExitSite> {
    if pipeline.seq.len() != 1 {
        return None;
    }
    match &pipeline.seq[0] {
        Command::Simple(simple) => simple_pipe_status_exit_trap(simple),
        Command::Function(_) => None,
        Command::Compound(compound, _) => match compound {
            CompoundCommand::BraceGroup(group) => find_pipe_status_exit_trap_in_list(&group.list),
            CompoundCommand::IfClause(if_cmd) => {
                find_pipe_status_exit_trap_in_list(&if_cmd.condition)
                    .or_else(|| find_pipe_status_exit_trap_in_list(&if_cmd.then))
                    .or_else(|| {
                        if_cmd.elses.as_ref()?.iter().find_map(|clause| {
                            clause
                                .condition
                                .as_ref()
                                .and_then(find_pipe_status_exit_trap_in_list)
                                .or_else(|| find_pipe_status_exit_trap_in_list(&clause.body))
                        })
                    })
            }
            CompoundCommand::CaseClause(case_cmd) => case_cmd.cases.iter().find_map(|arm| {
                arm.cmd
                    .as_ref()
                    .and_then(find_pipe_status_exit_trap_in_list)
            }),
            CompoundCommand::ForClause(clause) => {
                find_pipe_status_exit_trap_in_list(&clause.body.list)
            }
            CompoundCommand::ArithmeticForClause(clause) => {
                find_pipe_status_exit_trap_in_list(&clause.body.list)
            }
            CompoundCommand::WhileClause(clause) | CompoundCommand::UntilClause(clause) => {
                find_pipe_status_exit_trap_in_list(&clause.0)
                    .or_else(|| find_pipe_status_exit_trap_in_list(&clause.1.list))
            }
            CompoundCommand::Subshell(_)
            | CompoundCommand::Coprocess(_)
            | CompoundCommand::Arithmetic(_)
            | CompoundCommand::ExtendedTest(_) => None,
        },
    }
}

fn simple_pipe_status_exit_trap(simple: &SimpleCommand) -> Option<EarlyExitSite> {
    let word = simple.word_or_name.as_ref()?;
    if unquote_str(&word.value) != "trap" {
        return None;
    }
    let suffix = simple.suffix.as_ref()?;
    let words: Vec<String> = suffix
        .0
        .iter()
        .filter_map(|item| match item {
            CommandPrefixOrSuffixItem::Word(w) => Some(unquote_str(&w.value)),
            _ => None,
        })
        .collect();
    let mut non_option = words.iter().skip_while(|w| w.starts_with('-') && *w != "-");
    if non_option.clone().next().is_some_and(|w| w == "--") {
        non_option.next();
    }
    let action = non_option.next()?;
    if !mentions_pipe_status(action) {
        return None;
    }
    let targets_exit = non_option.any(|sig| sig.eq_ignore_ascii_case("EXIT") || sig == "0");
    if targets_exit {
        let line = word
            .location()
            .or_else(|| simple.location())
            .map_or(1, |span| span.start.line);
        Some(EarlyExitSite {
            line,
            kind: EarlyExit::Exit,
        })
    } else {
        None
    }
}

fn list_pipe_status_effect(
    list: &CompoundList,
    fns_reading: &HashSet<String>,
    has_exit_trap: bool,
) -> PipeStatusEffect {
    let mut acc = PipeStatusEffect::Transparent;
    for item in &list.0 {
        let eff = item_pipe_status_effect(item, fns_reading, has_exit_trap);
        acc = seq_pipe_status(acc, eff);
        if acc != PipeStatusEffect::Transparent {
            break;
        }
    }
    acc
}

fn item_pipe_status_effect(
    item: &CompoundListItem,
    fns_reading: &HashSet<String>,
    has_exit_trap: bool,
) -> PipeStatusEffect {
    let eff = and_or_pipe_status_effect(&item.0, fns_reading, has_exit_trap);
    if matches!(item.1, SeparatorOperator::Async) {
        match eff {
            PipeStatusEffect::ReadsIncoming => PipeStatusEffect::ReadsIncoming,
            PipeStatusEffect::OverwritesFirst | PipeStatusEffect::Transparent => {
                PipeStatusEffect::Transparent
            }
        }
    } else {
        eff
    }
}

fn and_or_pipe_status_effect(
    and_or: &ast::AndOrList,
    fns_reading: &HashSet<String>,
    has_exit_trap: bool,
) -> PipeStatusEffect {
    let first = pipeline_pipe_status_effect(&and_or.first, fns_reading, has_exit_trap);
    if first != PipeStatusEffect::Transparent {
        return first;
    }
    let mut acc = PipeStatusEffect::Transparent;
    for branch in &and_or.additional {
        let pipeline = match branch {
            AndOr::And(p) | AndOr::Or(p) => p,
        };
        let eff = pipeline_pipe_status_effect(pipeline, fns_reading, has_exit_trap);
        acc = join_pipe_status(acc, eff);
        if acc == PipeStatusEffect::ReadsIncoming {
            break;
        }
    }
    acc
}

fn pipeline_pipe_status_effect(
    pipeline: &Pipeline,
    fns_reading: &HashSet<String>,
    has_exit_trap: bool,
) -> PipeStatusEffect {
    if pipeline.seq.len() == 1 {
        return command_pipe_status_effect(&pipeline.seq[0], fns_reading, has_exit_trap);
    }
    for cmd in &pipeline.seq {
        if command_pipe_status_effect(cmd, fns_reading, has_exit_trap)
            == PipeStatusEffect::ReadsIncoming
        {
            return PipeStatusEffect::ReadsIncoming;
        }
    }
    PipeStatusEffect::OverwritesFirst
}

fn command_pipe_status_effect(
    cmd: &Command,
    fns_reading: &HashSet<String>,
    has_exit_trap: bool,
) -> PipeStatusEffect {
    match cmd {
        Command::Simple(simple) => simple_pipe_status_effect(simple, fns_reading, has_exit_trap),
        Command::Function(_) => PipeStatusEffect::Transparent,
        Command::Compound(compound, redirects) => {
            if let Some(redirs) = redirects
                && mentions_pipe_status(&redirs.to_string())
            {
                return PipeStatusEffect::ReadsIncoming;
            }
            compound_pipe_status_effect(compound, fns_reading, has_exit_trap)
        }
    }
}

fn simple_pipe_status_effect(
    simple: &SimpleCommand,
    fns_reading: &HashSet<String>,
    has_exit_trap: bool,
) -> PipeStatusEffect {
    let name = simple
        .word_or_name
        .as_ref()
        .map(|word| unquote_str(&word.value));
    if name.as_deref() == Some("trap") {
        return PipeStatusEffect::OverwritesFirst;
    }
    if mentions_pipe_status(&simple.to_string()) {
        return PipeStatusEffect::ReadsIncoming;
    }
    match name {
        // Bare variable assignments (e.g. `x=ok`) preserve `pipestatus` in zsh.
        None => PipeStatusEffect::Transparent,
        Some(cmd_name) => {
            if (has_exit_trap && cmd_name == "exit") || fns_reading.contains(&cmd_name) {
                PipeStatusEffect::ReadsIncoming
            } else {
                PipeStatusEffect::OverwritesFirst
            }
        }
    }
}

fn compound_pipe_status_effect(
    compound: &CompoundCommand,
    fns_reading: &HashSet<String>,
    has_exit_trap: bool,
) -> PipeStatusEffect {
    match compound {
        CompoundCommand::BraceGroup(group) => {
            list_pipe_status_effect(&group.list, fns_reading, has_exit_trap)
        }
        CompoundCommand::Subshell(sub) => {
            if list_pipe_status_effect(&sub.list, fns_reading, has_exit_trap)
                == PipeStatusEffect::ReadsIncoming
            {
                PipeStatusEffect::ReadsIncoming
            } else {
                PipeStatusEffect::OverwritesFirst
            }
        }
        CompoundCommand::IfClause(if_cmd) => {
            let cond = list_pipe_status_effect(&if_cmd.condition, fns_reading, has_exit_trap);
            if cond != PipeStatusEffect::Transparent {
                return cond;
            }
            let mut acc = list_pipe_status_effect(&if_cmd.then, fns_reading, has_exit_trap);
            let mut has_else = false;
            if let Some(elses) = &if_cmd.elses {
                for clause in elses {
                    if let Some(c) = &clause.condition {
                        let elif_cond = list_pipe_status_effect(c, fns_reading, has_exit_trap);
                        let elif_body =
                            list_pipe_status_effect(&clause.body, fns_reading, has_exit_trap);
                        acc = join_pipe_status(acc, seq_pipe_status(elif_cond, elif_body));
                    } else {
                        has_else = true;
                        let else_body =
                            list_pipe_status_effect(&clause.body, fns_reading, has_exit_trap);
                        acc = join_pipe_status(acc, else_body);
                    }
                }
            }
            if !has_else {
                acc = join_pipe_status(acc, PipeStatusEffect::Transparent);
            }
            acc
        }
        CompoundCommand::CaseClause(case_cmd) => {
            if mentions_pipe_status(&case_cmd.value.value) {
                return PipeStatusEffect::ReadsIncoming;
            }
            let mut acc = None;
            let mut has_catch_all = false;
            for arm in &case_cmd.cases {
                if arm.patterns.iter().any(|pat| pat.value == "*") {
                    has_catch_all = true;
                }
                let eff = arm
                    .cmd
                    .as_ref()
                    .map_or(PipeStatusEffect::Transparent, |cmd| {
                        list_pipe_status_effect(cmd, fns_reading, has_exit_trap)
                    });
                acc = Some(acc.map_or(eff, |prev| join_pipe_status(prev, eff)));
            }
            let combined = acc.unwrap_or(PipeStatusEffect::Transparent);
            if has_catch_all {
                combined
            } else {
                join_pipe_status(combined, PipeStatusEffect::Transparent)
            }
        }
        CompoundCommand::WhileClause(clause) | CompoundCommand::UntilClause(clause) => {
            let cond = list_pipe_status_effect(&clause.0, fns_reading, has_exit_trap);
            if cond != PipeStatusEffect::Transparent {
                return cond;
            }
            join_pipe_status(
                PipeStatusEffect::Transparent,
                list_pipe_status_effect(&clause.1.list, fns_reading, has_exit_trap),
            )
        }
        CompoundCommand::ForClause(clause) => {
            if clause
                .values
                .as_ref()
                .is_some_and(|vals| vals.iter().any(|w| mentions_pipe_status(&w.value)))
            {
                return PipeStatusEffect::ReadsIncoming;
            }
            join_pipe_status(
                PipeStatusEffect::Transparent,
                list_pipe_status_effect(&clause.body.list, fns_reading, has_exit_trap),
            )
        }
        CompoundCommand::ArithmeticForClause(clause) => {
            if clause
                .initializer
                .as_ref()
                .is_some_and(|e| mentions_pipe_status(&e.value))
                || clause
                    .condition
                    .as_ref()
                    .is_some_and(|e| mentions_pipe_status(&e.value))
            {
                return PipeStatusEffect::ReadsIncoming;
            }
            PipeStatusEffect::OverwritesFirst
        }
        CompoundCommand::Arithmetic(arith) => {
            if mentions_pipe_status(&arith.expr.value) {
                PipeStatusEffect::ReadsIncoming
            } else {
                PipeStatusEffect::OverwritesFirst
            }
        }
        CompoundCommand::ExtendedTest(test) => {
            if mentions_pipe_status(&test.to_string()) {
                PipeStatusEffect::ReadsIncoming
            } else {
                PipeStatusEffect::OverwritesFirst
            }
        }
        CompoundCommand::Coprocess(coproc) => {
            if mentions_pipe_status(&coproc.to_string()) {
                PipeStatusEffect::ReadsIncoming
            } else {
                PipeStatusEffect::Transparent
            }
        }
    }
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
    fn exit_reading_pipestatus_preserves_earlier_conditional_guard_before_pipeline() {
        let script = concat!(
            "#!/usr/bin/env bash\n",
            "if [ -f .git/block ]; then exit 1; fi\n",
            "check 2>&1 | tee log\n",
            "exit \"${PIPESTATUS[0]}\"\n",
        );
        let barrier = first_install_barrier(script).unwrap().unwrap();
        assert_eq!(barrier.offset, script.find("check 2>&1 | tee log").unwrap());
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
    fn same_line_assignment_and_exit_reading_pipestatus_backs_up_before_pipeline() {
        let script = concat!(
            "#!/usr/bin/env bash\n",
            "check 2>&1 | tee log\n",
            "rc=${PIPESTATUS[0]}; exit $rc\n",
        );
        let barrier = first_install_barrier(script).unwrap().unwrap();
        assert_eq!(barrier.offset, script.find("check 2>&1 | tee log").unwrap());
    }

    #[test]
    fn same_line_guard_and_exit_reading_pipestatus_backs_up_before_pipeline() {
        let script = concat!(
            "#!/usr/bin/env bash\n",
            "check 2>&1 | tee log\n",
            "[ \"${PIPESTATUS[0]}\" -eq 0 ] || exit 1; exit 0\n",
        );
        let barrier = first_install_barrier(script).unwrap().unwrap();
        assert_eq!(barrier.offset, script.find("check 2>&1 | tee log").unwrap());
    }

    #[test]
    fn independent_if_with_own_pipeline_does_not_back_up_into_earlier_guard() {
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
        assert_eq!(barrier.offset, script.find("if check2 | tee log2").unwrap());
    }

    #[test]
    fn function_definition_between_pipeline_and_pipestatus_exit_backs_up_before_pipeline() {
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
    fn bare_assignment_between_pipeline_and_zsh_pipestatus_backs_up_before_pipeline() {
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
    fn negated_single_command_before_pipestatus_exit_backs_up_before_command() {
        let script = "#!/usr/bin/env bash\n! false\nexit \"${PIPESTATUS[0]}\"\n";
        let barrier = first_install_barrier(script).unwrap().unwrap();
        assert_eq!(barrier.offset, script.find("! false").unwrap());
    }

    #[test]
    fn function_call_reading_pipestatus_backs_up_before_preceding_pipeline() {
        let script = concat!(
            "#!/usr/bin/env bash\n",
            "finish() { [ \"${PIPESTATUS[0]}\" -eq 0 ] || exit 1; }\n",
            "check 2>&1 | tee log\n",
            "finish; exit 0\n",
        );
        let barrier = first_install_barrier(script).unwrap().unwrap();
        assert_eq!(barrier.offset, script.find("check 2>&1 | tee log").unwrap());
    }

    #[test]
    fn exit_trap_reading_pipestatus_backs_up_before_final_pipeline() {
        let script = concat!(
            "#!/usr/bin/env bash\n",
            "trap 'exit \"${PIPESTATUS[0]}\"' EXIT\n",
            "false | true\n",
        );
        let barrier = first_install_barrier(script).unwrap().unwrap();
        assert_eq!(barrier.offset, script.find("false | true").unwrap());
        assert_eq!(
            barrier.site,
            EarlyExitSite {
                line: 2,
                kind: EarlyExit::Exit
            }
        );
    }
}
