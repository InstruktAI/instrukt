//! instrukt's section of one hook file, as text: where it is, whether it is
//! current, and the edits that install or remove it. Pure; the files are
//! read and written by `_hooks`.

use super::_hook::Hook;
use super::_shell::{
    EarlyExitSite, InstallPlacement, first_shadowing_site, install_placement,
    section_follows_commands_in_pipe_status_hook,
};

/// The line opening instrukt's section in a hook file.
pub const SECTION_START: &str = "# >>> instrukt >>>";
/// The line closing instrukt's section in a hook file.
pub const SECTION_END: &str = "# <<< instrukt <<<";

/// The interpreter line of a hook file instrukt creates.
const INTERPRETER_LINE: &str = "#!/bin/sh\n";

/// Interpreters that run instrukt's section as written.
const SHELLS: [&str; 7] = ["sh", "bash", "dash", "zsh", "ksh", "ash", "mksh"];

/// The call a section makes, and the line a hook manager is given to keep
/// instrukt's behaviour: the hook run, never `exec`ing a command, never
/// failing the hook.
pub fn hook_run_line(hook: Hook) -> String {
    format!("{} || true", hook_run_call(hook))
}

fn hook_run_call(hook: Hook) -> String {
    format!("instrukt hooks run {} \"$@\"", hook.name())
}

/// The whole section for `hook`, markers included, ending in a newline.
///
/// Every section captures the incoming exit status (`instrukt_rc=$?`) and
/// restores it at the end with `(exit "$instrukt_rc") && true`. Because the
/// subshell is the left operand of an AND-OR list, POSIX shells preserve the
/// exact exit code (`0..255`) in `$?` without triggering `set -e`, so a hook
/// that ends with `exit $?`, bare `exit`, a status check on `$?`, or an
/// implicit final-command exit keeps the preceding command's result.
///
/// Git passes pre-push its ref list on stdin, which every section of the
/// hook may need. When stdin is already a terminal (`[ -t 0 ]`, for example
/// after `exec < /dev/tty`), the pre-push section skips copying stdin and
/// feeds `/dev/null` to the hook run so it neither hangs waiting for terminal
/// input nor consumes input meant for later prompts. Otherwise it creates a
/// temporary file, probes that the file is readable (`[ -r ... ]`, catching
/// restrictive masks such as `umask 0400`) and writable with POSIX clobber
/// (`printf 'x\n' | cat >|...`, catching full disks, `ulimit -f 0`, and
/// `set -C` / `noclobber`) *before* reading a single byte from stdin, then
/// copies stdin into the file, feeds it to the hook run, restores the hook's
/// stdin with a redirection-only `exec`, and removes the file: the open
/// descriptor keeps the list readable for later sections and nothing stays
/// behind in the temporary directory. If creating or probing the temporary
/// file fails, stdin is never read so later sections still receive git's
/// full ref list; if copying fails partway after stdin has already been
/// read from the pipe (for example when a large ref list exceeds remaining
/// free space after the probe succeeded), the section skips `exec 0<` rather
/// than replacing stdin with a truncated copy, though bytes already drained
/// from the pipe cannot be returned to it. No step can end the hook or
/// change git's result, under `set -e`, `set -u`, `set -C`, or `pipefail`.
pub(crate) fn section(hook: Hook) -> String {
    let body = match hook {
        Hook::PrePush => [
            "if [ -t 0 ]; then".to_owned(),
            format!("  {} </dev/null || true", hook_run_call(hook)),
            "elif instrukt_refs=\"$(mktemp \"${TMPDIR:-/tmp}/instrukt-pre-push.XXXXXX\" 2>/dev/null)\"; then"
                .to_owned(),
            "  if [ -r \"$instrukt_refs\" ] && { printf 'x\\n' | cat >|\"$instrukt_refs\"; } 2>/dev/null && { cat >|\"$instrukt_refs\"; } 2>/dev/null; then"
                .to_owned(),
            format!("    {} <\"$instrukt_refs\" || true", hook_run_call(hook)),
            "    if [ -r \"$instrukt_refs\" ]; then exec 0<\"$instrukt_refs\"; fi".to_owned(),
            "  fi".to_owned(),
            "  rm -f \"$instrukt_refs\" 2>/dev/null || true".to_owned(),
            "fi".to_owned(),
        ]
        .join("\n"),
        _ => hook_run_line(hook),
    };
    format!(
        "{SECTION_START}\ninstrukt_rc=$?\n{body}\n(exit \"$instrukt_rc\") && true\n{SECTION_END}\n"
    )
}

/// A hook file instrukt creates: an interpreter line and the section.
pub(crate) fn new_file(hook: Hook) -> String {
    format!("{INTERPRETER_LINE}{}", section(hook))
}

/// The section markers of a file do not delimit exactly one section.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SectionError {
    #[error("line {line} opens an instrukt section that is never closed")]
    Unterminated { line: usize },
    #[error("line {line} opens a second instrukt section")]
    Duplicate { line: usize },
    #[error("line {line} closes an instrukt section that was never opened")]
    StrayEnd { line: usize },
}

/// Where a section stands in a file: the byte range from the start of its
/// opening marker line through the end of its closing marker line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Span {
    start: usize,
    end: usize,
}

/// Why an existing section in a valid shell hook file is misplaced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MisplacedReason {
    /// The section sits inside a nested shell block (such as an `if` branch)
    /// alongside other commands rather than at top level.
    NestedBlock,
    /// The section is the sole command inside a nested shell block (such as
    /// `if ...; then <section> fi`), so moving it out without editing
    /// surrounding shell syntax would leave an invalid empty block.
    SoleBlockContent,
    /// The hook references `PIPESTATUS` or `pipestatus`, and the section
    /// follows earlier commands whose pipeline statuses it could overwrite.
    PipeStatus,
}

/// Whether a file's section is the one instrukt would write now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SectionState {
    Current,
    Outdated,
    Shadowed(EarlyExitSite),
    Misplaced(MisplacedReason),
    Unparseable { reason: String },
    Absent,
}

/// What installing the section does to a file's text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Installed {
    /// The section is current and reachable; the file stays as it is.
    Unchanged,
    /// The section's content was replaced in place (or moved out of a nested
    /// block to top-level end).
    Replaced(String),
    /// An existing shadowed or misplaced section was relocated to a safe
    /// top-level position.
    Relocated {
        text: String,
        before: Option<EarlyExitSite>,
    },
    /// The section was appended after every existing line.
    Appended(String),
    /// The section was inserted before an `exec`, unconditional early exit, or
    /// the hook's commands when the hook reads pipeline statuses.
    BeforeEarlyExit {
        text: String,
        before: Option<EarlyExitSite>,
    },
    /// The section is the only command inside a nested shell block of a valid
    /// shell hook, so moving it out would leave invalid shell syntax; nothing
    /// was written.
    SoleBlockContent,
    /// The file is a shell hook whose syntax could not be parsed safely, so
    /// nothing was written.
    Unparseable { reason: String },
}

/// The state of `hook`'s section in `text`.
pub(crate) fn state(text: &str, hook: Hook) -> Result<SectionState, SectionError> {
    Ok(match locate(text)? {
        None => SectionState::Absent,
        Some(span) => {
            if foreign_interpreter(text).is_none() {
                if let Err(err) = install_placement(text) {
                    return Ok(SectionState::Unparseable {
                        reason: err.to_string(),
                    });
                }
                match first_shadowing_site(&text[..span.start]) {
                    Ok(Some(site)) => return Ok(SectionState::Shadowed(site)),
                    Ok(None) => {
                        if section_follows_commands_in_pipe_status_hook(text, span.start) {
                            return Ok(SectionState::Misplaced(MisplacedReason::PipeStatus));
                        }
                    }
                    Err(_) => {
                        // The whole file parsed cleanly above, so a prefix
                        // parse failure before the section means the section
                        // sits inside a nested shell block rather than that
                        // the hook file has broken syntax.
                        let stripped = remove_span(text, span);
                        let reason = if install_placement(&stripped).is_ok() {
                            MisplacedReason::NestedBlock
                        } else {
                            MisplacedReason::SoleBlockContent
                        };
                        return Ok(SectionState::Misplaced(reason));
                    }
                }
            }
            if span.holds(text, &section(hook)) {
                SectionState::Current
            } else {
                SectionState::Outdated
            }
        }
    })
}

impl Span {
    /// Whether the section ends the file without a final newline: the file
    /// had none before the section was appended, and the newline that ends
    /// its last line is the one just before the section.
    fn unterminated_at_end(self, text: &str) -> bool {
        self.end == text.len() && !text[self.start..self.end].ends_with('\n')
    }

    /// Whether the section is `wanted` (in its form without a final newline
    /// when it ends a file that has none).
    fn holds(self, text: &str, wanted: &str) -> bool {
        let found = &text[self.start..self.end];
        found == wanted
            || (self.unterminated_at_end(text) && wanted.strip_suffix('\n') == Some(found))
    }
}

/// Installs `hook`'s section into `text`, touching no byte outside it. A
/// file without a final newline keeps having none: the section is appended
/// after a newline ending the file's last line, without one of its own, so
/// removing it restores every byte.
pub(crate) fn install(text: &str, hook: Hook) -> Result<Installed, SectionError> {
    let wanted = section(hook);
    let is_shell = foreign_interpreter(text).is_none();
    if let Some(span) = locate(text)? {
        if is_shell {
            if let Err(err) = install_placement(text) {
                return Ok(Installed::Unparseable {
                    reason: err.to_string(),
                });
            }
            match first_shadowing_site(&text[..span.start]) {
                Ok(Some(_)) => {
                    let stripped = remove_span(text, span);
                    return Ok(relocate_stripped(&stripped, &wanted));
                }
                Err(_) => {
                    // The whole file parsed cleanly above, so a prefix parse
                    // failure before the section means the section sits inside
                    // a nested shell block. Relocate it cleanly to top level
                    // when stripping leaves valid shell; otherwise leave the
                    // file untouched rather than producing invalid syntax or
                    // claiming the hook file is unparseable.
                    let stripped = remove_span(text, span);
                    return Ok(match install_placement(&stripped) {
                        Ok(_) => relocate_stripped(&stripped, &wanted),
                        Err(_) => Installed::SoleBlockContent,
                    });
                }
                Ok(None) => {
                    if section_follows_commands_in_pipe_status_hook(text, span.start) {
                        let stripped = remove_span(text, span);
                        return Ok(relocate_stripped(&stripped, &wanted));
                    }
                }
            }
        }
        if span.holds(text, &wanted) {
            return Ok(Installed::Unchanged);
        }
        let replacement = if span.unterminated_at_end(text) {
            wanted.trim_end_matches('\n')
        } else {
            wanted.as_str()
        };
        let mut out = String::with_capacity(text.len() + wanted.len());
        out.push_str(&text[..span.start]);
        out.push_str(replacement);
        out.push_str(&text[span.end..]);
        return Ok(Installed::Replaced(out));
    }
    if is_shell {
        match install_placement(text) {
            Ok(InstallPlacement::BeforeEarlyExit { offset, site }) => {
                let out = insert_before(text, offset, &wanted);
                return Ok(Installed::BeforeEarlyExit {
                    text: out,
                    before: Some(site),
                });
            }
            Ok(InstallPlacement::BeforePipeStatus { offset, early_exit }) => {
                let out = insert_before(text, offset, &wanted);
                return Ok(Installed::BeforeEarlyExit {
                    text: out,
                    before: early_exit,
                });
            }
            Ok(InstallPlacement::Append) => {}
            Err(err) => {
                return Ok(Installed::Unparseable {
                    reason: err.to_string(),
                });
            }
        }
    }
    Ok(Installed::Appended(append_section(text, &wanted)))
}

fn relocate_stripped(stripped: &str, wanted: &str) -> Installed {
    match install_placement(stripped) {
        Ok(InstallPlacement::BeforeEarlyExit { offset, site }) => Installed::Relocated {
            text: insert_before(stripped, offset, wanted),
            before: Some(site),
        },
        Ok(InstallPlacement::BeforePipeStatus { offset, early_exit }) => Installed::Relocated {
            text: insert_before(stripped, offset, wanted),
            before: early_exit,
        },
        Ok(InstallPlacement::Append) => Installed::Replaced(append_section(stripped, wanted)),
        Err(err) => Installed::Unparseable {
            reason: err.to_string(),
        },
    }
}

fn append_section(text: &str, wanted: &str) -> String {
    let mut out = String::with_capacity(text.len() + wanted.len() + 1);
    out.push_str(text);
    if !text.is_empty() && !text.ends_with('\n') {
        out.push('\n');
        out.push_str(wanted.trim_end_matches('\n'));
    } else {
        out.push_str(wanted);
    }
    out
}

fn insert_before(text: &str, offset: usize, wanted: &str) -> String {
    let mut out = String::with_capacity(text.len() + wanted.len());
    out.push_str(&text[..offset]);
    out.push_str(wanted);
    out.push_str(&text[offset..]);
    out
}

fn remove_span(text: &str, span: Span) -> String {
    let mut start = span.start;
    if span.unterminated_at_end(text) && start > 0 && text[..start].ends_with('\n') {
        start -= 1;
    }
    let mut out = String::with_capacity(text.len());
    out.push_str(&text[..start]);
    out.push_str(&text[span.end..]);
    out
}

/// `text` without its section; `None` when it holds none. A section ending
/// a file without a final newline takes the newline before it along, so
/// the file ends as it did before the section was appended.
pub(crate) fn remove(text: &str) -> Result<Option<String>, SectionError> {
    Ok(locate(text)?.map(|span| remove_span(text, span)))
}

/// The interpreter a file names on its first line when it is not a shell
/// that runs the section; `None` for a shell or a file without one (git
/// runs such a file with the shell).
pub(crate) fn foreign_interpreter(text: &str) -> Option<String> {
    let first = text.lines().next()?;
    let rest = first.strip_prefix("#!")?;
    let mut words = rest.split_whitespace();
    let mut program = basename(words.next()?);
    if program == "env" {
        program = basename(words.find(|word| !word.starts_with('-') && !word.contains('='))?);
    }
    if SHELLS.contains(&program) {
        None
    } else {
        Some(program.to_owned())
    }
}

fn basename(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// Each line with its 1-based number and byte offset; lines keep their
/// newline.
fn lines(text: &str) -> impl Iterator<Item = (usize, usize, &str)> {
    text.split_inclusive('\n')
        .scan(0usize, |offset, line| {
            let start = *offset;
            *offset += line.len();
            Some((start, line))
        })
        .enumerate()
        .map(|(index, (start, line))| (index + 1, start, line))
}

fn is_marker(line: &str, marker: &str) -> bool {
    line.trim() == marker
}

fn locate(text: &str) -> Result<Option<Span>, SectionError> {
    let mut found: Option<Span> = None;
    let mut open: Option<(usize, usize)> = None;
    for (number, offset, line) in lines(text) {
        if is_marker(line, SECTION_START) {
            if open.is_some() {
                return Err(SectionError::Unterminated {
                    line: open.map_or(number, |(line, _)| line),
                });
            }
            if found.is_some() {
                return Err(SectionError::Duplicate { line: number });
            }
            open = Some((number, offset));
        } else if is_marker(line, SECTION_END) {
            match open.take() {
                Some((_, start)) => {
                    found = Some(Span {
                        start,
                        end: offset + line.len(),
                    });
                }
                None => return Err(SectionError::StrayEnd { line: number }),
            }
        }
    }
    match open {
        Some((line, _)) => Err(SectionError::Unterminated { line }),
        None => Ok(found),
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::super::_shell::EarlyExit;
    use super::*;

    const HOOK: Hook = Hook::PostCommit;

    fn installed_text(edit: Installed) -> String {
        match edit {
            Installed::Replaced(text)
            | Installed::Relocated { text, .. }
            | Installed::Appended(text)
            | Installed::BeforeEarlyExit { text, .. } => text,
            Installed::Unchanged | Installed::SoleBlockContent | Installed::Unparseable { .. } => {
                String::new()
            }
        }
    }

    #[test]
    fn an_appended_section_is_current_and_reinstalling_changes_nothing() {
        let own = "#!/bin/sh\nmake lint\n";
        let text = installed_text(install(own, HOOK).unwrap());
        assert_eq!(state(&text, HOOK).unwrap(), SectionState::Current);
        assert_eq!(install(&text, HOOK).unwrap(), Installed::Unchanged);
        assert_eq!(remove(&text).unwrap().as_deref(), Some(own));
    }

    #[test]
    fn a_section_goes_before_the_first_line_running_exec() {
        let own = "#!/bin/sh\n# exec is mentioned here\nexecutable=1\nexec npx lint-staged\n";
        let Installed::BeforeEarlyExit { text, before } = install(own, HOOK).unwrap() else {
            panic!("expected an insertion before exec");
        };
        assert_eq!(
            before,
            Some(EarlyExitSite {
                line: 4,
                kind: EarlyExit::Exec
            })
        );
        assert_eq!(remove(&text).unwrap().as_deref(), Some(own));
        let exec_at = text.find("exec npx").unwrap();
        let section_at = text.find(SECTION_START).unwrap();
        assert!(section_at < exec_at);
    }

    #[test]
    fn a_section_goes_before_an_unconditional_exit_and_after_conditional_guards() {
        let own = "#!/bin/sh\nif ! check; then\n  exit 1\nfi\ncheck_two || exit 1\nexit 0\n";
        let Installed::BeforeEarlyExit { text, before } = install(own, HOOK).unwrap() else {
            panic!("expected an insertion before exit");
        };
        assert_eq!(
            before,
            Some(EarlyExitSite {
                line: 6,
                kind: EarlyExit::Exit
            })
        );
        assert_eq!(state(&text, HOOK).unwrap(), SectionState::Current);
        assert_eq!(install(&text, HOOK).unwrap(), Installed::Unchanged);
        assert_eq!(remove(&text).unwrap().as_deref(), Some(own));
        let guard_at = text.find("check_two || exit 1").unwrap();
        let section_at = text.find(SECTION_START).unwrap();
        let exit_at = text.rfind("exit 0").unwrap();
        assert!(guard_at < section_at);
        assert!(section_at < exit_at);
    }

    #[test]
    fn an_existing_section_after_unconditional_exit_is_shadowed_and_relocated_on_install() {
        let shadowed = format!("#!/bin/sh\necho legacy\nexit 0\n{}", section(HOOK));
        assert_eq!(
            state(&shadowed, HOOK).unwrap(),
            SectionState::Shadowed(EarlyExitSite {
                line: 3,
                kind: EarlyExit::Exit
            })
        );
        let Installed::Relocated { text, before } = install(&shadowed, HOOK).unwrap() else {
            panic!("expected relocation of shadowed section");
        };
        assert_eq!(
            before,
            Some(EarlyExitSite {
                line: 3,
                kind: EarlyExit::Exit
            })
        );
        assert_eq!(state(&text, HOOK).unwrap(), SectionState::Current);
        assert_eq!(install(&text, HOOK).unwrap(), Installed::Unchanged);
        assert_eq!(
            remove(&text).unwrap().as_deref(),
            Some("#!/bin/sh\necho legacy\nexit 0\n")
        );
    }

    #[test]
    fn an_existing_section_after_unconditional_exec_is_shadowed_and_relocated_on_install() {
        let shadowed = format!("#!/bin/sh\nexec other-tool \"$@\"\n{}", section(HOOK));
        assert_eq!(
            state(&shadowed, HOOK).unwrap(),
            SectionState::Shadowed(EarlyExitSite {
                line: 2,
                kind: EarlyExit::Exec
            })
        );
        let Installed::Relocated { text, before } = install(&shadowed, HOOK).unwrap() else {
            panic!("expected relocation of shadowed section");
        };
        assert_eq!(
            before,
            Some(EarlyExitSite {
                line: 2,
                kind: EarlyExit::Exec
            })
        );
        assert_eq!(state(&text, HOOK).unwrap(), SectionState::Current);
        assert_eq!(install(&text, HOOK).unwrap(), Installed::Unchanged);
        assert_eq!(
            remove(&text).unwrap().as_deref(),
            Some("#!/bin/sh\nexec other-tool \"$@\"\n")
        );
    }

    #[test]
    fn relocating_shadowed_section_without_final_newline_preserves_exact_bytes() {
        let base = "#!/bin/sh\nexit 0";
        let shadowed = format!("{base}\n{}", section(HOOK).trim_end_matches('\n'));
        assert_eq!(
            state(&shadowed, HOOK).unwrap(),
            SectionState::Shadowed(EarlyExitSite {
                line: 2,
                kind: EarlyExit::Exit
            })
        );
        let Installed::Relocated { text, .. } = install(&shadowed, HOOK).unwrap() else {
            panic!("expected relocation");
        };
        assert_eq!(state(&text, HOOK).unwrap(), SectionState::Current);
        assert_eq!(remove(&text).unwrap().as_deref(), Some(base));
    }

    #[test]
    fn an_outdated_section_is_replaced_in_place() {
        let stale = format!("#!/bin/sh\na\n{SECTION_START}\nold call\n{SECTION_END}\nb\n");
        assert_eq!(state(&stale, HOOK).unwrap(), SectionState::Outdated);
        let text = installed_text(install(&stale, HOOK).unwrap());
        assert_eq!(state(&text, HOOK).unwrap(), SectionState::Current);
        assert_eq!(remove(&text).unwrap(), remove(&stale).unwrap());
    }

    #[test]
    fn an_opening_marker_never_closed_is_refused() {
        let unterminated = format!("{SECTION_START}\nx\n");
        assert_eq!(
            locate(&unterminated),
            Err(SectionError::Unterminated { line: 1 })
        );
    }

    #[test]
    fn a_closing_marker_never_opened_is_refused() {
        let stray = format!("x\n{SECTION_END}\n");
        assert_eq!(locate(&stray), Err(SectionError::StrayEnd { line: 2 }));
    }

    #[test]
    fn a_second_section_is_refused() {
        let twice = format!("{}{}", section(HOOK), section(HOOK));
        assert_eq!(locate(&twice), Err(SectionError::Duplicate { line: 6 }));
    }

    #[test]
    fn the_standard_sections_status_restoration_is_not_taken_for_an_early_exit() {
        assert_eq!(
            install_placement(&section(HOOK)),
            Ok(InstallPlacement::Append)
        );
        assert_eq!(first_shadowing_site(&section(HOOK)), Ok(None));
    }

    #[test]
    fn the_pre_push_sections_own_redirection_is_not_taken_for_an_exec() {
        assert_eq!(
            install_placement(&section(Hook::PrePush)),
            Ok(InstallPlacement::Append)
        );
        assert_eq!(first_shadowing_site(&section(Hook::PrePush)), Ok(None));
    }

    #[test]
    fn an_unparseable_shell_hook_is_not_written_and_status_is_not_current() {
        let broken = "#!/bin/sh\nif [ -f a ]; then\n  echo unclosed\n";
        assert!(matches!(
            install(broken, HOOK).unwrap(),
            Installed::Unparseable { .. }
        ));
        let with_section = format!("{broken}{}", section(HOOK));
        assert!(matches!(
            state(&with_section, HOOK).unwrap(),
            SectionState::Unparseable { .. }
        ));
    }

    #[test]
    fn a_syntax_error_after_the_section_is_reported_unparseable_and_not_written() {
        let broken_after = format!(
            "#!/bin/sh\n{}if [ -f a ]; then\n  echo unclosed\n",
            section(HOOK)
        );
        assert!(matches!(
            state(&broken_after, HOOK).unwrap(),
            SectionState::Unparseable { .. }
        ));
        assert!(matches!(
            install(&broken_after, HOOK).unwrap(),
            Installed::Unparseable { .. }
        ));
    }

    #[test]
    fn a_zsh_pipestatus_hook_places_and_relocates_section_before_pipeline() {
        let own = "#!/usr/bin/env zsh\ncheck 2>&1 | tee log\nexit $pipestatus[1]\n";
        let Installed::BeforeEarlyExit { text, before } = install(own, Hook::PreCommit).unwrap()
        else {
            panic!("expected insertion before pipeline preceding pipestatus exit");
        };
        assert_eq!(
            before,
            Some(EarlyExitSite {
                line: 3,
                kind: EarlyExit::Exit
            })
        );
        assert!(text.find(SECTION_START).unwrap() < text.find("check 2>&1 | tee log").unwrap());
        assert_eq!(
            state(&text, Hook::PreCommit).unwrap(),
            SectionState::Current
        );
        assert_eq!(
            install(&text, Hook::PreCommit).unwrap(),
            Installed::Unchanged
        );
        assert_eq!(remove(&text).unwrap().as_deref(), Some(own));

        let shadowed = format!("{own}{}", section(Hook::PreCommit));
        assert_eq!(
            state(&shadowed, Hook::PreCommit).unwrap(),
            SectionState::Shadowed(EarlyExitSite {
                line: 3,
                kind: EarlyExit::Exit
            })
        );
        let Installed::Relocated {
            text: relocated, ..
        } = install(&shadowed, Hook::PreCommit).unwrap()
        else {
            panic!("expected relocation before pipeline");
        };
        assert_eq!(relocated, text);
    }

    #[test]
    fn an_existing_section_splitting_pipeline_and_pipestatus_is_misplaced_and_relocated() {
        let own = "#!/usr/bin/env bash\ncheck 2>&1 | tee log\nexit \"${PIPESTATUS[0]}\"\n";
        let splitting = format!(
            "#!/usr/bin/env bash\ncheck 2>&1 | tee log\n{}exit \"${{PIPESTATUS[0]}}\"\n",
            section(Hook::PreCommit)
        );
        assert_eq!(
            state(&splitting, Hook::PreCommit).unwrap(),
            SectionState::Misplaced(MisplacedReason::PipeStatus)
        );
        let Installed::Relocated { text, .. } = install(&splitting, Hook::PreCommit).unwrap()
        else {
            panic!("expected section splitting pipeline and PIPESTATUS to relocate");
        };
        assert!(text.find(SECTION_START).unwrap() < text.find("check 2>&1 | tee log").unwrap());
        assert_eq!(
            state(&text, Hook::PreCommit).unwrap(),
            SectionState::Current
        );
        assert_eq!(
            install(&text, Hook::PreCommit).unwrap(),
            Installed::Unchanged
        );
        assert_eq!(remove(&text).unwrap().as_deref(), Some(own));
    }

    #[test]
    fn an_existing_section_splitting_pipestatus_without_early_exit_is_misplaced_and_relocated() {
        let own = concat!(
            "#!/usr/bin/env bash\n",
            "check 2>&1 | tee log\n",
            "[ \"${PIPESTATUS[0]}\" -eq 0 ] || exit 1\n",
        );
        let splitting = format!(
            "#!/usr/bin/env bash\ncheck 2>&1 | tee log\n{}[ \"${{PIPESTATUS[0]}}\" -eq 0 ] || exit 1\n",
            section(Hook::PreCommit)
        );
        assert_eq!(
            state(&splitting, Hook::PreCommit).unwrap(),
            SectionState::Misplaced(MisplacedReason::PipeStatus)
        );
        let Installed::Relocated { text, before } = install(&splitting, Hook::PreCommit).unwrap()
        else {
            panic!("expected splitting section without early exit to relocate");
        };
        assert_eq!(before, None);
        assert!(text.find(SECTION_START).unwrap() < text.find("check 2>&1 | tee log").unwrap());
        assert_eq!(
            state(&text, Hook::PreCommit).unwrap(),
            SectionState::Current
        );
        assert_eq!(
            install(&text, Hook::PreCommit).unwrap(),
            Installed::Unchanged
        );
        assert_eq!(remove(&text).unwrap().as_deref(), Some(own));
    }

    #[test]
    fn a_section_misplaced_inside_a_pre_commit_if_branch_is_relocated_before_if() {
        let pre_commit_hook = concat!(
            "#!/usr/bin/env bash\n",
            "if [ -x \"$INSTALL_PYTHON\" ]; then\n",
            "    exec \"$INSTALL_PYTHON\" -mpre_commit \"$@\"\n",
            "elif command -v pre-commit > /dev/null; then\n",
            "    exec pre-commit \"$@\"\n",
            "else\n",
            "    exit 1\n",
            "fi\n",
        );
        let misplaced = pre_commit_hook.replacen(
            "    exec \"$INSTALL_PYTHON\"",
            &format!("{}    exec \"$INSTALL_PYTHON\"", section(Hook::PreCommit)),
            1,
        );
        assert_ne!(misplaced, pre_commit_hook);
        assert_eq!(
            state(&misplaced, Hook::PreCommit).unwrap(),
            SectionState::Misplaced(MisplacedReason::NestedBlock)
        );
        let Installed::Relocated { text, before } = install(&misplaced, Hook::PreCommit).unwrap()
        else {
            panic!("expected misplaced section to be relocated before `if`");
        };
        assert_eq!(
            before,
            Some(EarlyExitSite {
                line: 3,
                kind: EarlyExit::Exec
            })
        );
        assert!(text.find(SECTION_START).unwrap() < text.find("if [ -x").unwrap());
        assert_eq!(
            state(&text, Hook::PreCommit).unwrap(),
            SectionState::Current
        );
        assert_eq!(remove(&text).unwrap().as_deref(), Some(pre_commit_hook));
    }

    #[test]
    fn a_section_that_is_the_sole_content_of_an_if_block_is_misplaced_not_unparseable() {
        let wrapped = format!(
            "#!/bin/sh\nif [ -z \"${{CI:-}}\" ]; then\n{}fi\n",
            section(Hook::PreCommit)
        );
        assert_eq!(
            state(&wrapped, Hook::PreCommit).unwrap(),
            SectionState::Misplaced(MisplacedReason::SoleBlockContent)
        );
        assert_eq!(
            install(&wrapped, Hook::PreCommit).unwrap(),
            Installed::SoleBlockContent
        );
    }

    #[test]
    fn a_section_that_is_the_sole_content_of_a_function_body_is_misplaced_not_unparseable() {
        let wrapped = format!(
            "#!/bin/sh\nrun_hook() {{\n{}}}\nrun_hook \"$@\"\n",
            section(Hook::PreCommit)
        );
        assert_eq!(
            state(&wrapped, Hook::PreCommit).unwrap(),
            SectionState::Misplaced(MisplacedReason::SoleBlockContent)
        );
        assert_eq!(
            install(&wrapped, Hook::PreCommit).unwrap(),
            Installed::SoleBlockContent
        );
    }

    #[test]
    fn a_pre_push_section_goes_before_a_command_exec_and_after_a_redirection() {
        let own = "#!/bin/sh\nexec 1>&2\nexec other-tool pre-push \"$@\"\n";
        let Installed::BeforeEarlyExit { text, before } = install(own, Hook::PrePush).unwrap()
        else {
            panic!("expected an insertion before the command exec");
        };
        assert_eq!(
            before,
            Some(EarlyExitSite {
                line: 3,
                kind: EarlyExit::Exec
            })
        );
        assert_eq!(state(&text, Hook::PrePush).unwrap(), SectionState::Current);
        assert_eq!(install(&text, Hook::PrePush).unwrap(), Installed::Unchanged);
        assert_eq!(remove(&text).unwrap().as_deref(), Some(own));
    }

    #[test]
    fn a_shell_named_through_env_runs_the_section() {
        assert_eq!(foreign_interpreter("#!/usr/bin/env bash\n"), None);
    }

    #[test]
    fn a_file_without_an_interpreter_line_runs_with_the_shell() {
        assert_eq!(foreign_interpreter("echo hook\n"), None);
    }

    #[test]
    fn a_foreign_interpreter_named_through_env_with_options_is_detected() {
        assert!(foreign_interpreter("#!/usr/bin/env -S python3 -u\n").is_some());
    }

    #[test]
    fn a_foreign_interpreter_named_directly_is_detected() {
        assert!(foreign_interpreter("#!/usr/bin/node\n").is_some());
    }

    proptest! {
        #[test]
        fn install_then_remove_restores_every_byte(
            own in prop::collection::vec(
                prop_oneof![
                    Just("# a comment".to_owned()),
                    Just("echo hook".to_owned()),
                    Just("FOO=bar".to_owned()),
                    Just("if [ -f x ]; then exit 1; fi".to_owned()),
                    Just("check || exit 1".to_owned()),
                    Just("exit 0".to_owned()),
                    Just("exec 1>&2".to_owned()),
                    Just("exec other-tool \"$@\"".to_owned()),
                ],
                0..8,
            ),
            final_newline in any::<bool>(),
        ) {
            let mut text: String = own.iter().map(|line| format!("{line}\n")).collect();
            if !final_newline {
                text.pop();
            }
            prop_assume!(locate(&text).is_ok_and(|span| span.is_none()));
            let installed = installed_text(install(&text, HOOK).unwrap());
            prop_assert_eq!(state(&installed, HOOK).unwrap(), SectionState::Current);
            prop_assert_eq!(remove(&installed).unwrap(), Some(text));
        }
    }
}
