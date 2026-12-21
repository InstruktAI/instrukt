//! Server-side GitHub-Flavored Markdown parser producing a closed, safe JSON
//! AST for the website chat widget (`project/instrukt/spec/feature/company/embedded-chat`).
//!
//! Security boundaries enforced before any byte reaches the browser:
//! - Raw inline and block HTML (`Event::Html` / `Event::InlineHtml`) are never
//!   emitted as HTML; they become literal [`InlineNode::Text`] rendered via
//!   `textContent` in the browser.
//! - Links allow only `https:`, `mailto:`, and `tel:` schemes (never
//!   `javascript:`, `data:`, `http:`, `vbscript:`, `file:`, or control chars).
//!   Disallowed links unwrap to plain text.
//! - Images allow auto-loading ONLY for `https:` URLs whose canonical origin
//!   matches the company's declared `allowed_origins` or the connector's own
//!   origin. Unlisted third-party `https:` image URLs degrade to clickable
//!   [`InlineNode::Link`] nodes (never zero-click auto-fetched `<img>`). Unsafe
//!   image schemes degrade to plain alt text.

use std::collections::BTreeSet;

use pulldown_cmark::{Alignment, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use serde::{Deserialize, Serialize};
use url::{Host, Url};

/// Maximum AST nesting depth so pathological input cannot exhaust stack frames.
const MAX_NESTING_DEPTH: usize = 32;

/// Maximum length of a fenced code block language label.
const MAX_LANG_LEN: usize = 32;

/// Policy governing safe URL and image-origin rendering for one connector.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RenderPolicy {
    allowed_image_origins: BTreeSet<String>,
}

impl RenderPolicy {
    /// Builds a render policy from the company's declared `allowed_origins`
    /// plus the optional public connector origin derived from global ingress.
    pub fn new(
        allowed_origins: impl IntoIterator<Item = String>,
        connector_origin: Option<&str>,
    ) -> Self {
        let mut origins = BTreeSet::new();
        for origin in allowed_origins {
            if let Some(canonical) = canonical_https_origin(&origin) {
                origins.insert(canonical);
            }
        }
        if let Some(origin) = connector_origin.and_then(canonical_https_origin) {
            origins.insert(origin);
        }
        Self {
            allowed_image_origins: origins,
        }
    }

    /// Whether `url` is an `https:` URL whose canonical origin is permitted for
    /// automatic inline image fetching.
    pub fn allows_inline_image(&self, parsed: &Url) -> bool {
        if parsed.scheme() != "https" {
            return false;
        }
        canonical_https_origin_from_url(parsed)
            .is_some_and(|origin| self.allowed_image_origins.contains(&origin))
    }

    /// Allowed canonical origins permitted for inline image auto-loading.
    pub fn allowed_image_origins(&self) -> &BTreeSet<String> {
        &self.allowed_image_origins
    }
}

/// Extracts canonical lowercase `https://<host>` (including `:port` only if
/// non-default) from a URL string.
pub fn canonical_https_origin(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return None;
    }
    let parsed = Url::parse(trimmed).ok()?;
    canonical_https_origin_from_url(&parsed)
}

fn canonical_https_origin_from_url(parsed: &Url) -> Option<String> {
    if parsed.scheme() != "https" {
        return None;
    }
    let host = match parsed.host()? {
        Host::Domain(domain) => domain.to_ascii_lowercase(),
        Host::Ipv4(_) | Host::Ipv6(_) => return None,
    };
    match parsed.port() {
        None | Some(443) => Some(format!("https://{host}")),
        Some(port) => Some(format!("https://{host}:{port}")),
    }
}

/// Validates a link destination against the `https:`, `mailto:`, `tel:` allowlist.
pub fn sanitize_link_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return None;
    }
    let parsed = Url::parse(trimmed).ok()?;
    match parsed.scheme() {
        "https" => {
            if parsed.host_str().is_none()
                || !parsed.username().is_empty()
                || parsed.password().is_some()
            {
                return None;
            }
            Some(parsed.to_string())
        }
        "mailto" => {
            if parsed.path().trim().is_empty() {
                return None;
            }
            Some(parsed.to_string())
        }
        "tel" => {
            let digits = parsed.path().trim();
            if digits.is_empty()
                || !digits
                    .chars()
                    .all(|c| c.is_ascii_digit() || matches!(c, '+' | '-' | ' ' | '(' | ')' | '.'))
            {
                return None;
            }
            Some(parsed.to_string())
        }
        _ => None,
    }
}

/// Table column alignment in the rendered AST.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TableAlign {
    None,
    Left,
    Center,
    Right,
}

impl From<Alignment> for TableAlign {
    fn from(value: Alignment) -> Self {
        match value {
            Alignment::None => Self::None,
            Alignment::Left => Self::Left,
            Alignment::Center => Self::Center,
            Alignment::Right => Self::Right,
        }
    }
}

/// One list item inside a [`BlockNode::List`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListItemNode {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checked: Option<bool>,
    pub children: Vec<BlockNode>,
}

/// Closed set of block-level nodes sent to the widget DOM builder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BlockNode {
    Paragraph {
        children: Vec<InlineNode>,
    },
    Heading {
        level: u8,
        children: Vec<InlineNode>,
    },
    CodeBlock {
        #[serde(skip_serializing_if = "Option::is_none")]
        lang: Option<String>,
        text: String,
    },
    BlockQuote {
        children: Vec<BlockNode>,
    },
    List {
        ordered: bool,
        start: u64,
        items: Vec<ListItemNode>,
    },
    Table {
        alignments: Vec<TableAlign>,
        header: Vec<Vec<InlineNode>>,
        rows: Vec<Vec<Vec<InlineNode>>>,
    },
    Rule,
}

/// Closed set of inline nodes sent to the widget DOM builder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum InlineNode {
    Text {
        text: String,
    },
    Code {
        text: String,
    },
    Strong {
        children: Vec<InlineNode>,
    },
    Emphasis {
        children: Vec<InlineNode>,
    },
    Strikethrough {
        children: Vec<InlineNode>,
    },
    Link {
        href: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        children: Vec<InlineNode>,
    },
    Image {
        src: String,
        alt: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        title: Option<String>,
    },
    SoftBreak,
    HardBreak,
}

/// Parses GitHub-Flavored Markdown `input` into a safe, closed AST governed by `policy`.
pub fn render_markdown(input: &str, policy: &RenderPolicy) -> Vec<BlockNode> {
    let options =
        Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let parser = Parser::new_ext(input, options);
    let mut builder = AstBuilder::new(policy);
    for event in parser {
        builder.push_event(event);
    }
    builder.finish()
}

enum BlockContainer {
    Root(Vec<BlockNode>),
    BlockQuote(Vec<BlockNode>),
    List {
        ordered: bool,
        start: u64,
        items: Vec<ListItemNode>,
    },
    ListItem {
        checked: Option<bool>,
        children: Vec<BlockNode>,
        pending_inlines: Vec<InlineNode>,
    },
    Paragraph(Vec<InlineNode>),
    Heading {
        level: u8,
        children: Vec<InlineNode>,
    },
    CodeBlock {
        lang: Option<String>,
        text: String,
    },
    Table {
        alignments: Vec<TableAlign>,
        header: Vec<Vec<InlineNode>>,
        rows: Vec<Vec<Vec<InlineNode>>>,
        in_head: bool,
        current_row: Vec<Vec<InlineNode>>,
        current_cell: Option<Vec<InlineNode>>,
    },
}

enum InlineContainer {
    Strong(Vec<InlineNode>),
    Emphasis(Vec<InlineNode>),
    Strikethrough(Vec<InlineNode>),
    Link {
        href: Option<String>,
        title: Option<String>,
        children: Vec<InlineNode>,
    },
    Image {
        dest: String,
        title: Option<String>,
        alt_parts: Vec<String>,
    },
}

struct AstBuilder<'a> {
    policy: &'a RenderPolicy,
    blocks: Vec<BlockContainer>,
    inlines: Vec<InlineContainer>,
}

impl<'a> AstBuilder<'a> {
    fn new(policy: &'a RenderPolicy) -> Self {
        Self {
            policy,
            blocks: vec![BlockContainer::Root(Vec::new())],
            inlines: Vec::new(),
        }
    }

    fn depth(&self) -> usize {
        self.blocks.len() + self.inlines.len()
    }

    fn push_event(&mut self, event: Event<'_>) {
        match event {
            Event::Start(tag) => self.start_tag(tag),
            Event::End(tag) => self.end_tag(tag),
            Event::Text(text) => self.push_text(text.as_ref()),
            Event::Code(code) => self.push_inline(InlineNode::Code {
                text: code.into_string(),
            }),
            // Neutralize all raw HTML (block and inline) to literal text.
            Event::Html(html) | Event::InlineHtml(html) => self.push_text(html.as_ref()),
            Event::SoftBreak => self.push_inline(InlineNode::SoftBreak),
            Event::HardBreak => self.push_inline(InlineNode::HardBreak),
            Event::Rule => self.push_block(BlockNode::Rule),
            Event::TaskListMarker(checked) => {
                if let Some(BlockContainer::ListItem { checked: slot, .. }) = self.blocks.last_mut()
                {
                    *slot = Some(checked);
                }
            }
            Event::FootnoteReference(name) => self.push_text(name.as_ref()),
            Event::InlineMath(math) | Event::DisplayMath(math) => self.push_text(math.as_ref()),
        }
    }

    fn start_tag(&mut self, tag: Tag<'_>) {
        if self.depth() >= MAX_NESTING_DEPTH {
            return;
        }
        match tag {
            Tag::Paragraph => self.blocks.push(BlockContainer::Paragraph(Vec::new())),
            Tag::Heading { level, .. } => self.blocks.push(BlockContainer::Heading {
                level: heading_level(level),
                children: Vec::new(),
            }),
            Tag::BlockQuote(_) => self.blocks.push(BlockContainer::BlockQuote(Vec::new())),
            Tag::CodeBlock(kind) => {
                let lang = match kind {
                    CodeBlockKind::Fenced(info) => sanitize_lang(info.as_ref()),
                    CodeBlockKind::Indented => None,
                };
                self.blocks.push(BlockContainer::CodeBlock {
                    lang,
                    text: String::new(),
                });
            }
            Tag::List(start) => self.blocks.push(BlockContainer::List {
                ordered: start.is_some(),
                start: start.unwrap_or(1),
                items: Vec::new(),
            }),
            Tag::Item => self.blocks.push(BlockContainer::ListItem {
                checked: None,
                children: Vec::new(),
                pending_inlines: Vec::new(),
            }),
            Tag::Table(alignments) => self.blocks.push(BlockContainer::Table {
                alignments: alignments.into_iter().map(TableAlign::from).collect(),
                header: Vec::new(),
                rows: Vec::new(),
                in_head: false,
                current_row: Vec::new(),
                current_cell: None,
            }),
            Tag::TableHead => {
                if let Some(BlockContainer::Table {
                    in_head,
                    current_row,
                    ..
                }) = self.blocks.last_mut()
                {
                    *in_head = true;
                    current_row.clear();
                }
            }
            Tag::TableRow => {
                if let Some(BlockContainer::Table { current_row, .. }) = self.blocks.last_mut() {
                    current_row.clear();
                }
            }
            Tag::TableCell => {
                if let Some(BlockContainer::Table { current_cell, .. }) = self.blocks.last_mut() {
                    *current_cell = Some(Vec::new());
                }
            }
            Tag::Emphasis => self.inlines.push(InlineContainer::Emphasis(Vec::new())),
            Tag::Strong => self.inlines.push(InlineContainer::Strong(Vec::new())),
            Tag::Strikethrough => self
                .inlines
                .push(InlineContainer::Strikethrough(Vec::new())),
            Tag::Link {
                dest_url, title, ..
            } => self.inlines.push(InlineContainer::Link {
                href: sanitize_link_url(dest_url.as_ref()),
                title: non_empty_title(title.as_ref()),
                children: Vec::new(),
            }),
            Tag::Image {
                dest_url, title, ..
            } => self.inlines.push(InlineContainer::Image {
                dest: dest_url.into_string(),
                title: non_empty_title(title.as_ref()),
                alt_parts: Vec::new(),
            }),
            Tag::HtmlBlock
            | Tag::FootnoteDefinition(_)
            | Tag::MetadataBlock(_)
            | Tag::DefinitionList
            | Tag::DefinitionListTitle
            | Tag::DefinitionListDefinition
            | Tag::Superscript
            | Tag::Subscript => {}
        }
    }

    fn end_tag(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph => {
                if matches!(self.blocks.last(), Some(BlockContainer::Paragraph(_)))
                    && let Some(BlockContainer::Paragraph(children)) = self.blocks.pop()
                {
                    self.push_block(BlockNode::Paragraph { children });
                }
            }
            TagEnd::Heading(_) => {
                if matches!(self.blocks.last(), Some(BlockContainer::Heading { .. }))
                    && let Some(BlockContainer::Heading { level, children }) = self.blocks.pop()
                {
                    self.push_block(BlockNode::Heading { level, children });
                }
            }
            TagEnd::BlockQuote(_) => {
                if matches!(self.blocks.last(), Some(BlockContainer::BlockQuote(_)))
                    && let Some(BlockContainer::BlockQuote(children)) = self.blocks.pop()
                {
                    self.push_block(BlockNode::BlockQuote { children });
                }
            }
            TagEnd::CodeBlock => {
                if matches!(self.blocks.last(), Some(BlockContainer::CodeBlock { .. }))
                    && let Some(BlockContainer::CodeBlock { lang, text }) = self.blocks.pop()
                {
                    self.push_block(BlockNode::CodeBlock { lang, text });
                }
            }
            TagEnd::List(_) => {
                if matches!(self.blocks.last(), Some(BlockContainer::List { .. }))
                    && let Some(BlockContainer::List {
                        ordered,
                        start,
                        items,
                    }) = self.blocks.pop()
                {
                    self.push_block(BlockNode::List {
                        ordered,
                        start,
                        items,
                    });
                }
            }
            TagEnd::Item => {
                if matches!(self.blocks.last(), Some(BlockContainer::ListItem { .. }))
                    && let Some(BlockContainer::ListItem {
                        checked,
                        mut children,
                        pending_inlines,
                    }) = self.blocks.pop()
                {
                    if !pending_inlines.is_empty() {
                        children.push(BlockNode::Paragraph {
                            children: pending_inlines,
                        });
                    }
                    if let Some(BlockContainer::List { items, .. }) = self.blocks.last_mut() {
                        items.push(ListItemNode { checked, children });
                    }
                }
            }
            TagEnd::TableCell => {
                if let Some(BlockContainer::Table {
                    current_row,
                    current_cell,
                    ..
                }) = self.blocks.last_mut()
                    && let Some(cell) = current_cell.take()
                {
                    current_row.push(cell);
                }
            }
            TagEnd::TableHead => {
                if let Some(BlockContainer::Table {
                    header,
                    in_head,
                    current_row,
                    ..
                }) = self.blocks.last_mut()
                {
                    *header = std::mem::take(current_row);
                    *in_head = false;
                }
            }
            TagEnd::TableRow => {
                if let Some(BlockContainer::Table {
                    rows,
                    in_head,
                    current_row,
                    ..
                }) = self.blocks.last_mut()
                    && !*in_head
                {
                    rows.push(std::mem::take(current_row));
                }
            }
            TagEnd::Table => {
                if matches!(self.blocks.last(), Some(BlockContainer::Table { .. }))
                    && let Some(BlockContainer::Table {
                        alignments,
                        header,
                        rows,
                        ..
                    }) = self.blocks.pop()
                {
                    self.push_block(BlockNode::Table {
                        alignments,
                        header,
                        rows,
                    });
                }
            }
            TagEnd::Emphasis => {
                if matches!(self.inlines.last(), Some(InlineContainer::Emphasis(_)))
                    && let Some(InlineContainer::Emphasis(children)) = self.inlines.pop()
                {
                    self.push_inline(InlineNode::Emphasis { children });
                }
            }
            TagEnd::Strong => {
                if matches!(self.inlines.last(), Some(InlineContainer::Strong(_)))
                    && let Some(InlineContainer::Strong(children)) = self.inlines.pop()
                {
                    self.push_inline(InlineNode::Strong { children });
                }
            }
            TagEnd::Strikethrough => {
                if matches!(self.inlines.last(), Some(InlineContainer::Strikethrough(_)))
                    && let Some(InlineContainer::Strikethrough(children)) = self.inlines.pop()
                {
                    self.push_inline(InlineNode::Strikethrough { children });
                }
            }
            TagEnd::Link => {
                if matches!(self.inlines.last(), Some(InlineContainer::Link { .. }))
                    && let Some(InlineContainer::Link {
                        href,
                        title,
                        children,
                    }) = self.inlines.pop()
                {
                    match href {
                        Some(href) => self.push_inline(InlineNode::Link {
                            href,
                            title,
                            children,
                        }),
                        None => {
                            for child in children {
                                self.push_inline(child);
                            }
                        }
                    }
                }
            }
            TagEnd::Image => {
                if matches!(self.inlines.last(), Some(InlineContainer::Image { .. }))
                    && let Some(InlineContainer::Image {
                        dest,
                        title,
                        alt_parts,
                    }) = self.inlines.pop()
                {
                    let alt = alt_parts.concat();
                    let node = self.resolve_image(&dest, alt, title);
                    if let Some(node) = node {
                        self.push_inline(node);
                    }
                }
            }
            TagEnd::HtmlBlock
            | TagEnd::FootnoteDefinition
            | TagEnd::MetadataBlock(_)
            | TagEnd::DefinitionList
            | TagEnd::DefinitionListTitle
            | TagEnd::DefinitionListDefinition
            | TagEnd::Superscript
            | TagEnd::Subscript => {}
        }
    }

    fn resolve_image(&self, dest: &str, alt: String, title: Option<String>) -> Option<InlineNode> {
        let trimmed = dest.trim();
        if !trimmed.is_empty()
            && !trimmed.chars().any(char::is_control)
            && let Ok(parsed) = Url::parse(trimmed)
            && parsed.scheme() == "https"
            && parsed.host_str().is_some()
            && parsed.username().is_empty()
            && parsed.password().is_none()
        {
            if self.policy.allows_inline_image(&parsed) {
                return Some(InlineNode::Image {
                    src: parsed.to_string(),
                    alt,
                    title,
                });
            }
            // Unlisted third-party HTTPS image: degrade to a clickable link
            // so the browser never auto-fetches from an unlisted host.
            let label = if alt.trim().is_empty() {
                parsed.to_string()
            } else {
                alt
            };
            return Some(InlineNode::Link {
                href: parsed.to_string(),
                title,
                children: vec![InlineNode::Text { text: label }],
            });
        }
        // Unsafe scheme (javascript:, data:, http:, etc.) or malformed URL:
        // emit plain alt text only.
        if alt.is_empty() {
            None
        } else {
            Some(InlineNode::Text { text: alt })
        }
    }

    fn push_text(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        if let Some(InlineContainer::Image { alt_parts, .. }) = self.inlines.last_mut() {
            alt_parts.push(text.to_owned());
            return;
        }
        if self.inlines.is_empty()
            && let Some(BlockContainer::CodeBlock { text: buf, .. }) = self.blocks.last_mut()
        {
            buf.push_str(text);
            return;
        }
        self.push_inline(InlineNode::Text {
            text: text.to_owned(),
        });
    }

    fn push_inline(&mut self, node: InlineNode) {
        if let Some(container) = self.inlines.last_mut() {
            match container {
                InlineContainer::Strong(children)
                | InlineContainer::Emphasis(children)
                | InlineContainer::Strikethrough(children)
                | InlineContainer::Link { children, .. } => {
                    append_inline(children, node);
                }
                InlineContainer::Image { alt_parts, .. } => {
                    collect_plain_text(&node, alt_parts);
                }
            }
            return;
        }
        match self.blocks.last_mut() {
            Some(BlockContainer::Paragraph(children))
            | Some(BlockContainer::Heading { children, .. }) => append_inline(children, node),
            Some(BlockContainer::Table {
                current_cell: Some(cell),
                ..
            }) => append_inline(cell, node),
            Some(BlockContainer::ListItem {
                pending_inlines, ..
            }) => append_inline(pending_inlines, node),
            Some(BlockContainer::Root(blocks)) | Some(BlockContainer::BlockQuote(blocks)) => {
                if let Some(BlockNode::Paragraph { children }) = blocks.last_mut() {
                    append_inline(children, node);
                } else {
                    blocks.push(BlockNode::Paragraph {
                        children: vec![node],
                    });
                }
            }
            _ => {}
        }
    }

    fn push_block(&mut self, block: BlockNode) {
        match self.blocks.last_mut() {
            Some(BlockContainer::Root(blocks)) | Some(BlockContainer::BlockQuote(blocks)) => {
                blocks.push(block);
            }
            Some(BlockContainer::ListItem {
                children,
                pending_inlines,
                ..
            }) => {
                if !pending_inlines.is_empty() {
                    children.push(BlockNode::Paragraph {
                        children: std::mem::take(pending_inlines),
                    });
                }
                children.push(block);
            }
            _ => {}
        }
    }

    fn finish(mut self) -> Vec<BlockNode> {
        while self.blocks.len() > 1 {
            if let Some(container) = self.blocks.pop() {
                match container {
                    BlockContainer::Paragraph(children) => {
                        self.push_block(BlockNode::Paragraph { children });
                    }
                    BlockContainer::Heading { level, children } => {
                        self.push_block(BlockNode::Heading { level, children });
                    }
                    BlockContainer::BlockQuote(children) => {
                        self.push_block(BlockNode::BlockQuote { children });
                    }
                    BlockContainer::CodeBlock { lang, text } => {
                        self.push_block(BlockNode::CodeBlock { lang, text });
                    }
                    BlockContainer::List {
                        ordered,
                        start,
                        items,
                    } => {
                        self.push_block(BlockNode::List {
                            ordered,
                            start,
                            items,
                        });
                    }
                    BlockContainer::Table {
                        alignments,
                        header,
                        rows,
                        ..
                    } => {
                        self.push_block(BlockNode::Table {
                            alignments,
                            header,
                            rows,
                        });
                    }
                    BlockContainer::ListItem {
                        checked,
                        mut children,
                        pending_inlines,
                    } => {
                        if !pending_inlines.is_empty() {
                            children.push(BlockNode::Paragraph {
                                children: pending_inlines,
                            });
                        }
                        if let Some(BlockContainer::List { items, .. }) = self.blocks.last_mut() {
                            items.push(ListItemNode { checked, children });
                        }
                    }
                    BlockContainer::Root(_) => {}
                }
            }
        }
        match self.blocks.pop() {
            Some(BlockContainer::Root(blocks)) => blocks,
            _ => Vec::new(),
        }
    }
}

fn append_inline(target: &mut Vec<InlineNode>, node: InlineNode) {
    if let InlineNode::Text { text } = &node
        && let Some(InlineNode::Text { text: prev }) = target.last_mut()
    {
        prev.push_str(text);
        return;
    }
    target.push(node);
}

fn collect_plain_text(node: &InlineNode, out: &mut Vec<String>) {
    match node {
        InlineNode::Text { text } | InlineNode::Code { text } => out.push(text.clone()),
        InlineNode::Strong { children }
        | InlineNode::Emphasis { children }
        | InlineNode::Strikethrough { children }
        | InlineNode::Link { children, .. } => {
            for child in children {
                collect_plain_text(child, out);
            }
        }
        InlineNode::Image { alt, .. } => out.push(alt.clone()),
        InlineNode::SoftBreak | InlineNode::HardBreak => out.push(" ".to_owned()),
    }
}

fn heading_level(level: HeadingLevel) -> u8 {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

fn sanitize_lang(info: &str) -> Option<String> {
    let token = info.split_whitespace().next()?.trim();
    if token.is_empty() || token.len() > MAX_LANG_LEN {
        return None;
    }
    if token
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'+' | b'#' | b'.'))
    {
        Some(token.to_ascii_lowercase())
    } else {
        None
    }
}

fn non_empty_title(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn test_policy() -> RenderPolicy {
        RenderPolicy::new(
            ["https://example.com".to_owned()],
            Some("https://in-acme.instrukt.ai"),
        )
    }

    fn collect_links_and_images(
        blocks: &[BlockNode],
        links: &mut Vec<String>,
        images: &mut Vec<String>,
    ) {
        fn walk_inline(node: &InlineNode, links: &mut Vec<String>, images: &mut Vec<String>) {
            match node {
                InlineNode::Link { href, children, .. } => {
                    links.push(href.clone());
                    for child in children {
                        walk_inline(child, links, images);
                    }
                }
                InlineNode::Image { src, .. } => images.push(src.clone()),
                InlineNode::Strong { children }
                | InlineNode::Emphasis { children }
                | InlineNode::Strikethrough { children } => {
                    for child in children {
                        walk_inline(child, links, images);
                    }
                }
                InlineNode::Text { .. }
                | InlineNode::Code { .. }
                | InlineNode::SoftBreak
                | InlineNode::HardBreak => {}
            }
        }
        for block in blocks {
            match block {
                BlockNode::Paragraph { children } | BlockNode::Heading { children, .. } => {
                    for child in children {
                        walk_inline(child, links, images);
                    }
                }
                BlockNode::BlockQuote { children } => {
                    collect_links_and_images(children, links, images);
                }
                BlockNode::List { items, .. } => {
                    for item in items {
                        collect_links_and_images(&item.children, links, images);
                    }
                }
                BlockNode::Table { header, rows, .. } => {
                    for cell in header {
                        for child in cell {
                            walk_inline(child, links, images);
                        }
                    }
                    for row in rows {
                        for cell in row {
                            for child in cell {
                                walk_inline(child, links, images);
                            }
                        }
                    }
                }
                BlockNode::CodeBlock { .. } | BlockNode::Rule => {}
            }
        }
    }

    #[test]
    fn renders_gfm_blocks_tables_and_code() {
        let md = "# Title\n\n**Bold** and *italic* and ~~old~~\n\n| Col A | Col B |\n| --- | ---: |\n| 1 | 2 |\n\n```rust\nfn main() {}\n```\n";
        let ast = render_markdown(md, &test_policy());
        assert!(matches!(ast[0], BlockNode::Heading { level: 1, .. }));
        assert!(matches!(ast[1], BlockNode::Paragraph { .. }));
        assert!(matches!(ast[2], BlockNode::Table { .. }));
        assert!(matches!(
            &ast[3],
            BlockNode::CodeBlock {
                lang: Some(lang),
                text
            } if lang == "rust" && text.contains("fn main()")
        ));
    }

    #[test]
    fn neutralizes_raw_html_and_unsafe_schemes() {
        let md = concat!(
            "<script>alert(1)</script>\n\n",
            "<img src=x onerror=alert(2)>\n\n",
            "[click](javascript:alert(3)) ",
            "[data](data:text/html,<script>alert(4)</script>) ",
            "[http](http://example.com/a) ",
            "[ok](https://docs.example.org/guide.pdf) ",
            "[mail](mailto:help@example.com) ",
            "[tel](tel:+31201234567)\n\n",
            "![xss](javascript:alert(5)) ",
            "![data](data:image/png;base64,AAAA)"
        );
        let ast = render_markdown(md, &test_policy());
        let mut links = Vec::new();
        let mut images = Vec::new();
        collect_links_and_images(&ast, &mut links, &mut images);

        assert_eq!(
            links,
            vec![
                "https://docs.example.org/guide.pdf",
                "mailto:help@example.com",
                "tel:+31201234567"
            ]
        );
        assert!(
            images.is_empty(),
            "unsafe images must never emit Image nodes"
        );
        let serialized = serde_json::to_string(&ast).unwrap();
        assert!(serialized.contains("<script>alert(1)</script>"));
    }

    #[test]
    fn enforces_image_origin_allowlist_and_degrades_third_party_images_to_links() {
        let md = concat!(
            "![Own](https://example.com/logo.png) ",
            "![Conn](https://in-acme.instrukt.ai/assets/badge.png) ",
            "![Tracker](https://evil.example.net/pixel.gif?leak=secret)"
        );
        let ast = render_markdown(md, &test_policy());
        let mut links = Vec::new();
        let mut images = Vec::new();
        collect_links_and_images(&ast, &mut links, &mut images);

        assert_eq!(
            images,
            vec![
                "https://example.com/logo.png",
                "https://in-acme.instrukt.ai/assets/badge.png"
            ]
        );
        assert_eq!(
            links,
            vec!["https://evil.example.net/pixel.gif?leak=secret"]
        );
    }

    proptest! {
        #[test]
        fn arbitrary_markdown_never_emits_disallowed_link_or_image_origin(input in ".*") {
            let policy = test_policy();
            let ast = render_markdown(&input, &policy);
            let mut links = Vec::new();
            let mut images = Vec::new();
            collect_links_and_images(&ast, &mut links, &mut images);
            for href in links {
                let parsed = Url::parse(&href).expect("emitted link must parse as URL");
                prop_assert!(matches!(parsed.scheme(), "https" | "mailto" | "tel"));
            }
            for src in images {
                let parsed = Url::parse(&src).expect("emitted image must parse as URL");
                prop_assert!(policy.allows_inline_image(&parsed));
            }
        }
    }
}
