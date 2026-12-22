//! Markdown to Telegram Bot API HTML rendering.
//!
//! Telegram's `HTML` parse mode accepts a small fixed subset of tags (`<b>`,
//! `<i>`, `<s>`, `<code>`, `<pre>`, `<a href="...">`, `<blockquote>`). This
//! renderer parses Markdown with `pulldown-cmark`, escapes all literal text and
//! raw HTML, restricts link schemes to `http`/`https`/`mailto`, and emits only
//! balanced supported tags.

use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
use url::Url;

/// Render Markdown into balanced, escaped Telegram Bot API HTML.
pub(crate) fn render_telegram_html(markdown: &str) -> String {
    let options = Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let parser = Parser::new_ext(markdown, options);

    let mut out = String::with_capacity(markdown.len() + 32);
    let mut list_stack: Vec<Option<u64>> = Vec::new();
    let mut link_stack: Vec<bool> = Vec::new();
    let mut in_code_block = false;
    let mut code_block_has_lang = false;

    for event in parser {
        match event {
            Event::Start(tag) => match tag {
                Tag::Paragraph => {
                    if !out.is_empty() && !out.ends_with('\n') {
                        out.push_str("\n\n");
                    } else if out.ends_with('\n') && !out.ends_with("\n\n") && list_stack.is_empty()
                    {
                        out.push('\n');
                    }
                }
                Tag::Heading { .. } => {
                    ensure_block_break(&mut out);
                    out.push_str("<b>");
                }
                Tag::BlockQuote(_) => {
                    ensure_block_break(&mut out);
                    out.push_str("<blockquote>");
                }
                Tag::CodeBlock(kind) => {
                    ensure_block_break(&mut out);
                    in_code_block = true;
                    let lang = match kind {
                        CodeBlockKind::Fenced(info) => sanitize_language(&info),
                        CodeBlockKind::Indented => None,
                    };
                    if let Some(lang) = lang {
                        out.push_str("<pre><code class=\"language-");
                        out.push_str(&lang);
                        out.push_str("\">");
                        code_block_has_lang = true;
                    } else {
                        out.push_str("<pre>");
                        code_block_has_lang = false;
                    }
                }
                Tag::List(start) => {
                    if list_stack.is_empty() {
                        ensure_block_break(&mut out);
                    } else if !out.is_empty() && !out.ends_with('\n') {
                        out.push('\n');
                    }
                    list_stack.push(start);
                }
                Tag::Item => {
                    if !out.is_empty() && !out.ends_with('\n') {
                        out.push('\n');
                    }
                    let depth = list_stack.len().saturating_sub(1);
                    for _ in 0..depth {
                        out.push_str("  ");
                    }
                    match list_stack.last_mut() {
                        Some(Some(num)) => {
                            out.push_str(&format!("{num}. "));
                            *num = num.saturating_add(1);
                        }
                        _ => out.push_str("• "),
                    }
                }
                Tag::Emphasis => out.push_str("<i>"),
                Tag::Strong => out.push_str("<b>"),
                Tag::Strikethrough => out.push_str("<s>"),
                Tag::Link { dest_url, .. } => {
                    if let Some(safe) = safe_href(&dest_url) {
                        out.push_str("<a href=\"");
                        escape_attr(&safe, &mut out);
                        out.push_str("\">");
                        link_stack.push(true);
                    } else {
                        link_stack.push(false);
                    }
                }
                _ => {}
            },
            Event::End(tag_end) => match tag_end {
                TagEnd::Paragraph => {
                    if list_stack.is_empty() {
                        out.push_str("\n\n");
                    } else if !out.ends_with('\n') {
                        out.push('\n');
                    }
                }
                TagEnd::Heading(_) => {
                    out.push_str("</b>\n\n");
                }
                TagEnd::BlockQuote(_) => {
                    trim_trailing_newlines(&mut out);
                    out.push_str("</blockquote>\n\n");
                }
                TagEnd::CodeBlock => {
                    if code_block_has_lang {
                        out.push_str("</code></pre>\n\n");
                    } else {
                        out.push_str("</pre>\n\n");
                    }
                    in_code_block = false;
                    code_block_has_lang = false;
                }
                TagEnd::List(_) => {
                    list_stack.pop();
                    if list_stack.is_empty() {
                        if !out.ends_with('\n') {
                            out.push('\n');
                        }
                        out.push('\n');
                    }
                }
                TagEnd::Item => {
                    if !out.ends_with('\n') {
                        out.push('\n');
                    }
                }
                TagEnd::Emphasis => out.push_str("</i>"),
                TagEnd::Strong => out.push_str("</b>"),
                TagEnd::Strikethrough => out.push_str("</s>"),
                TagEnd::Link if link_stack.pop().unwrap_or(false) => {
                    out.push_str("</a>");
                }
                _ => {}
            },
            Event::Text(text) => {
                escape_html(&text, &mut out);
            }
            Event::Code(code) => {
                out.push_str("<code>");
                escape_html(&code, &mut out);
                out.push_str("</code>");
            }
            Event::Html(html) | Event::InlineHtml(html) => {
                escape_html(&html, &mut out);
            }
            Event::SoftBreak => {
                out.push('\n');
            }
            Event::HardBreak => {
                out.push('\n');
            }
            Event::Rule => {
                ensure_block_break(&mut out);
                out.push_str("---\n\n");
            }
            Event::TaskListMarker(checked) => {
                if checked {
                    out.push_str("[x] ");
                } else {
                    out.push_str("[ ] ");
                }
            }
            Event::FootnoteReference(label) => {
                out.push('[');
                escape_html(&label, &mut out);
                out.push(']');
            }
            Event::InlineMath(math) | Event::DisplayMath(math) => {
                if in_code_block {
                    escape_html(&math, &mut out);
                } else {
                    out.push_str("<code>");
                    escape_html(&math, &mut out);
                    out.push_str("</code>");
                }
            }
        }
    }

    trim_trailing_newlines(&mut out);
    out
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

fn trim_trailing_newlines(out: &mut String) {
    while out.ends_with('\n') {
        out.pop();
    }
}

fn escape_html(input: &str, out: &mut String) {
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            other => out.push(other),
        }
    }
}

fn escape_attr(input: &str, out: &mut String) {
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            other => out.push(other),
        }
    }
}

fn safe_href(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let parsed = Url::parse(trimmed).ok()?;
    matches!(parsed.scheme(), "http" | "https" | "mailto").then(|| parsed.into())
}

fn sanitize_language(info: &str) -> Option<String> {
    let token = info.split_whitespace().next()?.trim();
    if token.is_empty() || token.len() > 32 {
        return None;
    }
    let clean: String = token
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '+' | '.' | '#'))
        .collect();
    (!clean.is_empty()).then_some(clean)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_common_markdown_to_balanced_telegram_html() {
        let md = "# Summary\n\nUse **bold**, _italic_, ~~strike~~, `code`, and [docs](https://example.com/a?x=1&y=2).\n\n- first\n- second\n\n```rust\nlet x = 1 < 2;\n```";
        let html = render_telegram_html(md);
        assert!(html.contains("<b>Summary</b>"));
        assert!(html.contains("<b>bold</b>"));
        assert!(html.contains("<i>italic</i>"));
        assert!(html.contains("<s>strike</s>"));
        assert!(html.contains("<code>code</code>"));
        assert!(html.contains("<a href=\"https://example.com/a?x=1&amp;y=2\">docs</a>"));
        assert!(html.contains("• first\n• second"));
        assert!(
            html.contains("<pre><code class=\"language-rust\">let x = 1 &lt; 2;\n</code></pre>")
        );
    }

    #[test]
    fn escapes_raw_html_and_rejects_unsafe_link_schemes() {
        let md = "Hello <script>alert(1)</script> [click](javascript:alert(1))";
        let html = render_telegram_html(md);
        assert!(!html.contains("<script>"));
        assert!(html.contains("&lt;script&gt;"));
        assert!(!html.contains("javascript:"));
        assert!(html.contains("click"));
    }
}
