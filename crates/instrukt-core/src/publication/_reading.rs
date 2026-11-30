//! The one authored generic reading guidance
//! (`project/instrukt/spec/feature/publication/domain-plugin`, Authored
//! common reading guidance): the `Navigation` and `Notation` sections of
//! `docs/_assets/publication/knowledge-reading.md`, embedded from the
//! rendering release. Outputs supply their own rows, locations and labels;
//! the instructional text is only this asset's.

/// The asset as the release embeds it.
const ASSET: &str = include_str!(env!("INSTRUKT_KNOWLEDGE_READING"));

/// The asset's path in the release source, for findings.
pub(crate) const ASSET_PATH: &str = "docs/_assets/publication/knowledge-reading.md";

/// The authored reading guidance, by section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Reading {
    /// How to read an output: emitted once at its opening.
    pub navigation: String,
    /// How to read compressed units: emitted once before the first unit.
    pub notation: String,
}

/// The embedded guidance, or the reason a section cannot be read from it.
pub(crate) fn reading() -> Result<Reading, String> {
    Ok(Reading {
        navigation: section(ASSET, "Navigation")?,
        notation: section(ASSET, "Notation")?,
    })
}

/// The body of the H2 section `title` of `text`, without its heading: its
/// paragraphs, each authored line wrap joined into one line, separated by
/// one blank line. An absent or empty section is the reason.
fn section(text: &str, title: &str) -> Result<String, String> {
    let heading = format!("## {title}");
    let mut lines = text.lines();
    if !lines.by_ref().any(|line| line.trim_end() == heading) {
        return Err(format!("{ASSET_PATH}: holds no `{heading}` section"));
    }
    let body: Vec<&str> = lines
        .take_while(|line| !line.starts_with("## ") && !line.starts_with("# "))
        .collect();
    let paragraphs: Vec<String> = body
        .split(|line| line.trim().is_empty())
        .filter(|paragraph| !paragraph.is_empty())
        .map(|paragraph| {
            paragraph
                .iter()
                .map(|line| line.trim())
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect();
    if paragraphs.is_empty() {
        return Err(format!("{ASSET_PATH}: its `{heading}` section is empty"));
    }
    Ok(paragraphs.join("\n\n"))
}

/// The authored notation explanation, emitted once before an output's first
/// compressed unit.
pub(crate) fn notation() -> Result<String, String> {
    section(ASSET, "Notation")
}

/// [`notation`] for the outputs whose failure is a rendering error: the
/// legend an entrypoint, a global file or a domain read carries once before
/// its first unit.
pub(crate) fn legend() -> Result<String, super::PublicationError> {
    notation().map_err(|reason| super::PublicationError::Rendering {
        file: ASSET_PATH.to_owned(),
        reason,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_section_is_its_paragraphs_up_to_the_next_heading() {
        let text = "# Title\n\n## One\n\nfirst\nline\n\nnext\n\n## Two\n\nsecond\n";
        assert_eq!(section(text, "One").unwrap(), "first line\n\nnext");
        assert_eq!(section(text, "Two").unwrap(), "second");
    }

    #[test]
    fn an_absent_or_empty_section_is_a_reason() {
        assert!(section("## One\n\n## Two\n", "One").is_err());
        assert!(section("## One\n\nbody\n", "Three").is_err());
    }
}
