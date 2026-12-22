//! Markdown-to-WhatsApp text formatter using `pulldown-cmark`.
//!
//! Adapts standard agent Markdown cleanly to WhatsApp's text conventions:
//! - Strong (`**bold**`) -> `*bold*`
//! - Emphasis (`*italic*`) -> `_italic_`
//! - Strikethrough (`~~strike~~`) -> `~strike~`
//! - Inline code -> `` `code` ``, fenced code blocks -> ```` ```\n...\n``` ````
//! - Headings -> bold paragraph lines
//! - Links -> `label (url)` (or bare `url` when label matches URL)
//! - Raw HTML is stripped so raw tags never reach WhatsApp clients.

use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};

/// Convert Markdown `input` into WhatsApp-compatible plain/formatted text.
pub fn format_markdown_for_whatsapp(input: &str) -> String {
    let mut opts = Options::empty();
    opts.insert(Options::ENABLE_STRIKETHROUGH);
    let parser = Parser::new_ext(input, opts);

    let mut out = String::with_capacity(input.len());
    let mut list_stack: Vec<Option<u64>> = Vec::new();
    let mut link_dest: Option<String> = None;
    let mut link_label = String::new();
    let mut in_blockquote = false;

    for event in parser {
        match event {
            Event::Start(tag) => match tag {
                Tag::Paragraph => {
                    ensure_block_break(&mut out);
                    if in_blockquote {
                        out.push_str("> ");
                    }
                }
                Tag::Heading { .. } => {
                    ensure_block_break(&mut out);
                    out.push('*');
                }
                Tag::BlockQuote(_) => {
                    ensure_block_break(&mut out);
                    in_blockquote = true;
                }
                Tag::CodeBlock(_) => {
                    ensure_block_break(&mut out);
                    out.push_str("```\n");
                }
                Tag::List(start) => {
                    if !out.is_empty() && !out.ends_with('\n') {
                        out.push('\n');
                    }
                    list_stack.push(start);
                }
                Tag::Item => {
                    if !out.is_empty() && !out.ends_with('\n') {
                        out.push('\n');
                    }
                    let indent = "  ".repeat(list_stack.len().saturating_sub(1));
                    out.push_str(&indent);
                    match list_stack.last_mut() {
                        Some(Some(num)) => {
                            out.push_str(&format!("{num}. "));
                            *num = num.saturating_add(1);
                        }
                        _ => out.push_str("- "),
                    }
                }
                Tag::Strong => push_target(&mut out, &mut link_label, link_dest.is_some(), "*"),
                Tag::Emphasis => push_target(&mut out, &mut link_label, link_dest.is_some(), "_"),
                Tag::Strikethrough => {
                    push_target(&mut out, &mut link_label, link_dest.is_some(), "~")
                }
                Tag::Link { dest_url, .. } => {
                    link_dest = Some(dest_url.into_string());
                    link_label.clear();
                }
                _ => {}
            },
            Event::End(tag_end) => match tag_end {
                TagEnd::Paragraph => {
                    if !out.ends_with('\n') {
                        out.push('\n');
                    }
                }
                TagEnd::Heading(_) => {
                    out.push_str("*\n");
                }
                TagEnd::BlockQuote(_) => {
                    in_blockquote = false;
                    if !out.ends_with('\n') {
                        out.push('\n');
                    }
                }
                TagEnd::CodeBlock => {
                    if !out.ends_with('\n') {
                        out.push('\n');
                    }
                    out.push_str("```\n");
                }
                TagEnd::List(_) => {
                    list_stack.pop();
                    if list_stack.is_empty() && !out.ends_with("\n\n") && !out.is_empty() {
                        out.push('\n');
                    }
                }
                TagEnd::Item => {
                    if !out.ends_with('\n') {
                        out.push('\n');
                    }
                }
                TagEnd::Strong => push_target(&mut out, &mut link_label, link_dest.is_some(), "*"),
                TagEnd::Emphasis => {
                    push_target(&mut out, &mut link_label, link_dest.is_some(), "_")
                }
                TagEnd::Strikethrough => {
                    push_target(&mut out, &mut link_label, link_dest.is_some(), "~")
                }
                TagEnd::Link => {
                    if let Some(url) = link_dest.take() {
                        let label = link_label.trim();
                        if label.is_empty() || label == url {
                            out.push_str(&url);
                        } else {
                            out.push_str(label);
                            out.push_str(" (");
                            out.push_str(&url);
                            out.push(')');
                        }
                        link_label.clear();
                    }
                }
                _ => {}
            },
            Event::Text(text) => {
                if link_dest.is_some() {
                    link_label.push_str(&text);
                } else {
                    out.push_str(&text);
                }
            }
            Event::Code(code) => {
                let target = if link_dest.is_some() {
                    &mut link_label
                } else {
                    &mut out
                };
                target.push('`');
                target.push_str(&code);
                target.push('`');
            }
            Event::SoftBreak => {
                if link_dest.is_some() {
                    link_label.push(' ');
                } else {
                    out.push('\n');
                }
            }
            Event::HardBreak => {
                if link_dest.is_some() {
                    link_label.push(' ');
                } else {
                    out.push('\n');
                }
            }
            Event::Rule => {
                ensure_block_break(&mut out);
                out.push_str("---\n");
            }
            Event::Html(_) | Event::InlineHtml(_) => {
                // Strip raw HTML cleanly so markup never leaks into WhatsApp text.
            }
            _ => {}
        }
    }

    out.trim().to_owned()
}

fn ensure_block_break(out: &mut String) {
    if out.is_empty() {
        return;
    }
    if out.ends_with("\n\n") {
        return;
    }
    if out.ends_with('\n') {
        out.push('\n');
    } else {
        out.push_str("\n\n");
    }
}

fn push_target(out: &mut String, link_label: &mut String, in_link: bool, token: &str) {
    if in_link {
        link_label.push_str(token);
    } else {
        out.push_str(token);
    }
}
