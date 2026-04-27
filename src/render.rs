use anyhow::Result;
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    widgets::{Block, Borders},
};
#[cfg(feature = "ghostty-render")]
use unicode_width::UnicodeWidthStr;

#[cfg(not(feature = "ghostty-render"))]
use ratatui::widgets::{Paragraph, Wrap};

const TEXT: Color = Color::Rgb(232, 236, 239);
const PANEL_ALT: Color = Color::Rgb(20, 33, 45);
const ACCENT: Color = Color::Rgb(255, 191, 87);
const ACCENT_COOL: Color = Color::Rgb(104, 214, 255);

pub struct NotePreview {
    #[cfg(feature = "ghostty-render")]
    terminal: libghostty_vt::terminal::Terminal<'static, 'static>,
    #[cfg(feature = "ghostty-render")]
    render_state: libghostty_vt::render::RenderState<'static>,
    #[cfg(feature = "ghostty-render")]
    last_signature: Option<(u16, u16, u64)>,
}

impl NotePreview {
    pub fn new() -> Result<Self> {
        #[cfg(feature = "ghostty-render")]
        {
            use libghostty_vt::{render::RenderState, terminal::Options as TerminalOptions};

            let terminal = libghostty_vt::terminal::Terminal::new(TerminalOptions {
                cols: 1,
                rows: 1,
                max_scrollback: 0,
            })?;
            let render_state = RenderState::new()?;
            Ok(Self {
                terminal,
                render_state,
                last_signature: None,
            })
        }

        #[cfg(not(feature = "ghostty-render"))]
        {
            Ok(Self {})
        }
    }

    pub fn render(&mut self, frame: &mut Frame, area: Rect, title: &str, content: &str) {
        #[cfg(feature = "ghostty-render")]
        {
            use ratatui_ghostty::widget::TerminalWidget;

            let block = preview_block(title);
            let inner = block.inner(area);
            frame.render_widget(block, area);
            if inner.width == 0 || inner.height == 0 {
                return;
            }

            let signature = (inner.width, inner.height, checksum(content));
            if self.last_signature != Some(signature) {
                let _ = self.terminal.resize(inner.width, inner.height, 8, 16);
                self.terminal.reset();
                self.terminal
                    .vt_write(format_ghostty_content(content, inner.width as usize).as_bytes());
                self.last_signature = Some(signature);
            }

            let mut widget = TerminalWidget::new(&mut self.terminal, &mut self.render_state);
            frame.render_widget(&mut widget, inner);
        }

        #[cfg(not(feature = "ghostty-render"))]
        {
            let paragraph = Paragraph::new(content)
                .block(preview_block(title))
                .style(Style::default().bg(PANEL_ALT).fg(TEXT))
                .wrap(Wrap { trim: false });
            frame.render_widget(paragraph, area);
        }
    }
}

fn preview_block<'a>(title: &'a str) -> Block<'a> {
    Block::default()
        .title(title)
        .borders(Borders::ALL)
        .title_style(
            Style::default()
                .fg(ACCENT_COOL)
                .add_modifier(Modifier::BOLD),
        )
        .border_style(Style::default().fg(ACCENT))
        .style(Style::default().bg(PANEL_ALT).fg(TEXT))
}

#[cfg(feature = "ghostty-render")]
fn format_ghostty_content(input: &str, width: usize) -> String {
    normalize_newlines(&linkify_urls(&wrap_content(input, width)))
}

#[cfg(feature = "ghostty-render")]
fn normalize_newlines(input: &str) -> String {
    if input.is_empty() {
        return String::from("(empty note)");
    }

    input.replace("\r\n", "\n").replace('\n', "\r\n")
}

#[cfg(feature = "ghostty-render")]
fn wrap_content(input: &str, width: usize) -> String {
    if input.is_empty() || width == 0 {
        return input.replace("\r\n", "\n");
    }

    input
        .replace("\r\n", "\n")
        .split('\n')
        .map(|line| wrap_line(line, width))
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(feature = "ghostty-render")]
fn wrap_line(line: &str, width: usize) -> String {
    if line.is_empty() {
        return String::new();
    }

    let indent_end = line
        .char_indices()
        .find(|(_, ch)| !ch.is_whitespace())
        .map(|(idx, _)| idx)
        .unwrap_or(line.len());
    let (indent, body) = line.split_at(indent_end);
    let indent_width = UnicodeWidthStr::width(indent);
    let available_width = width.saturating_sub(indent_width).max(1);
    let words: Vec<&str> = body.split_whitespace().collect();

    if words.is_empty() {
        return indent.to_string();
    }

    let mut wrapped_lines = Vec::new();
    let mut current_line = String::new();
    let mut current_width = 0;

    for word in words {
        let word_width = UnicodeWidthStr::width(word);
        if current_line.is_empty() {
            current_line.push_str(word);
            current_width = word_width;
            continue;
        }

        if current_width + 1 + word_width <= available_width {
            current_line.push(' ');
            current_line.push_str(word);
            current_width += 1 + word_width;
            continue;
        }

        wrapped_lines.push(format!("{indent}{current_line}"));
        current_line.clear();
        current_line.push_str(word);
        current_width = word_width;
    }

    wrapped_lines.push(format!("{indent}{current_line}"));
    wrapped_lines.join("\n")
}

#[cfg(feature = "ghostty-render")]
fn linkify_urls(input: &str) -> String {
    if input.is_empty() {
        return String::new();
    }

    let mut output = String::with_capacity(input.len());
    let mut index = 0;

    while index < input.len() {
        let rest = &input[index..];
        let Some(offset) = next_url_offset(rest) else {
            output.push_str(rest);
            break;
        };

        let url_start = index + offset;
        output.push_str(&input[index..url_start]);

        let candidate = &input[url_start..];
        let url_end = candidate
            .find(char::is_whitespace)
            .map(|relative| url_start + relative)
            .unwrap_or(input.len());
        let url = trim_trailing_punctuation(&input[url_start..url_end]);
        let trimmed_end = url_start + url.len();

        output.push_str("\x1b]8;;");
        output.push_str(url);
        output.push_str("\x1b\\");
        output.push_str(url);
        output.push_str("\x1b]8;;\x1b\\");
        output.push_str(&input[trimmed_end..url_end]);

        index = url_end;
    }

    output
}

#[cfg(feature = "ghostty-render")]
fn next_url_offset(input: &str) -> Option<usize> {
    let http = input.find("http://");
    let https = input.find("https://");
    match (http, https) {
        (Some(left), Some(right)) => Some(left.min(right)),
        (Some(left), None) => Some(left),
        (None, Some(right)) => Some(right),
        (None, None) => None,
    }
}

#[cfg(feature = "ghostty-render")]
fn trim_trailing_punctuation(input: &str) -> &str {
    input.trim_end_matches(|ch: char| {
        matches!(ch, '.' | ',' | ';' | ':' | '!' | '?' | ')' | ']' | '}')
    })
}

#[cfg(feature = "ghostty-render")]
fn checksum(input: &str) -> u64 {
    use std::hash::{Hash, Hasher};

    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    input.hash(&mut hasher);
    hasher.finish()
}

#[cfg(all(test, feature = "ghostty-render"))]
mod tests {
    use super::{wrap_content, wrap_line};

    #[test]
    fn wraps_lines_on_word_boundaries() {
        let wrapped = wrap_content("alpha beta gamma delta", 10);

        assert_eq!(wrapped, "alpha beta\ngamma\ndelta");
    }

    #[test]
    fn preserves_indentation_when_wrapping() {
        let wrapped = wrap_line("    this line wraps nicely", 12);

        assert_eq!(wrapped, "    this\n    line\n    wraps\n    nicely");
    }
}
