use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Block, Borders, Clear, List, ListItem, ListState, Paragraph, Wrap},
};

use crate::app::{App, Mode, PeopleTab};

const TEXT: Color = Color::Rgb(232, 236, 239);
const MUTED: Color = Color::Rgb(133, 149, 163);
const PANEL: Color = Color::Rgb(14, 24, 33);
const PANEL_ALT: Color = Color::Rgb(20, 33, 45);
const ACCENT: Color = Color::Rgb(255, 191, 87);
const ACCENT_COOL: Color = Color::Rgb(104, 214, 255);
const ACCENT_SUCCESS: Color = Color::Rgb(125, 224, 122);
const ACCENT_ERROR: Color = Color::Rgb(255, 120, 103);
const HIGHLIGHT_BG: Color = Color::Rgb(104, 214, 255);
const HIGHLIGHT_FG: Color = Color::Rgb(8, 17, 26);

pub fn render(frame: &mut Frame, app: &mut App) {
    let area = frame.area();
    let sections = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Min(10),
            Constraint::Length(2),
        ])
        .split(area);

    render_header(frame, app, sections[0]);
    render_main(frame, app, sections[1]);
    render_footer(frame, app, sections[2]);
    if app.help_overlay_visible() {
        render_help_overlay(frame, area);
    }
}

fn render_header(frame: &mut Frame, app: &App, area: Rect) {
    let identity = app
        .public_key
        .as_deref()
        .map(App::truncate_author)
        .unwrap_or_else(|| String::from("no identity"));
    let status_style = if app.status().starts_with("Error:") {
        Style::default()
            .fg(ACCENT_ERROR)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(ACCENT_COOL)
    };
    let header = Paragraph::new(Line::from(vec![
        Span::styled(
            "Koe",
            Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
        ),
        Span::raw("  "),
        Span::styled("id:", Style::default().fg(MUTED)),
        Span::raw(" "),
        Span::styled(identity, Style::default().fg(TEXT)),
        Span::raw("  "),
        Span::styled("unread:", Style::default().fg(MUTED)),
        Span::raw(" "),
        Span::styled(
            app.unread_count().to_string(),
            Style::default()
                .fg(ACCENT_SUCCESS)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw("  "),
        Span::styled(app.status(), status_style),
    ]))
    .style(Style::default().fg(TEXT).bg(PANEL))
    .block(primary_block("Nostr TUI"));
    frame.render_widget(header, area);
}

fn render_main(frame: &mut Frame, app: &mut App, area: Rect) {
    if matches!(
        app.mode(),
        Mode::Onboarding | Mode::ImportKey | Mode::BackupKey
    ) {
        render_timeline(frame, app, area);
        match app.mode() {
            Mode::Onboarding => render_onboarding(frame, area),
            Mode::ImportKey => render_import_key(frame, app, area),
            Mode::BackupKey => render_backup_key(frame, app, area),
            _ => {}
        }
        return;
    }

    if matches!(app.mode(), Mode::People | Mode::AddFollowing) {
        render_people(frame, app, area);
        if app.mode() == Mode::AddFollowing {
            render_add_following_popup(frame, app, area);
        }
        return;
    }

    render_timeline_and_detail(frame, app, area);
    if app.mode() == Mode::Compose {
        render_compose_popup(frame, app, area);
    }
}

fn render_timeline_and_detail(frame: &mut Frame, app: &mut App, area: Rect) {
    let columns = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(45), Constraint::Percentage(55)])
        .split(area);
    render_timeline(frame, app, columns[0]);
    render_detail(frame, app, columns[1]);
}

fn render_timeline(frame: &mut Frame, app: &App, area: Rect) {
    let visible = app.visible_notes();
    let items: Vec<ListItem> = if visible.is_empty() {
        vec![ListItem::new(Text::from(vec![
            Line::styled(
                "No notes yet.",
                Style::default().fg(TEXT).add_modifier(Modifier::BOLD),
            ),
            Line::styled(
                "Press r to refresh once relays are connected.",
                Style::default().fg(MUTED),
            ),
        ]))]
    } else {
        visible
            .iter()
            .map(|note| {
                let marker = if app.is_read(note) { "·" } else { "•" };
                let author = if note.mine {
                    String::from("you")
                } else {
                    note.author_label().to_owned()
                };
                let preview = note.content.lines().next().unwrap_or("(empty note)");
                ListItem::new(Text::from(vec![
                    Line::from(vec![
                        Span::styled(
                            marker,
                            Style::default()
                                .fg(if app.is_read(note) {
                                    MUTED
                                } else {
                                    ACCENT_COOL
                                })
                                .add_modifier(if app.is_read(note) {
                                    Modifier::empty()
                                } else {
                                    Modifier::BOLD
                                }),
                        ),
                        Span::raw(" "),
                        Span::styled(
                            App::truncate_author(&author),
                            Style::default().fg(if note.mine {
                                ACCENT_SUCCESS
                            } else {
                                ACCENT_COOL
                            }),
                        ),
                        Span::raw(" "),
                        Span::styled(
                            app.relative_time(note.created_at),
                            Style::default().fg(MUTED),
                        ),
                    ]),
                    Line::styled(preview, Style::default().fg(TEXT)),
                ]))
                .style(Style::default().bg(PANEL).fg(TEXT))
            })
            .collect()
    };

    let list = List::new(items)
        .block(primary_block(
            match (app.following_only(), app.unread_only()) {
                (true, true) => "Timeline (Following, Unread)",
                (true, false) => "Timeline (Following)",
                (false, true) => "Timeline (All, Unread)",
                (false, false) => "Timeline (All)",
            },
        ))
        .highlight_style(
            Style::default()
                .fg(HIGHLIGHT_FG)
                .bg(HIGHLIGHT_BG)
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol("› ");
    let mut state = ListState::default();
    state.select(app.selected_visible_index());
    frame.render_stateful_widget(list, area, &mut state);
}

fn render_detail(frame: &mut Frame, app: &mut App, area: Rect) {
    if let Some((title, content)) = app.selected_note_detail() {
        app.preview.render(frame, area, &title, &content);
    } else {
        let paragraph = Paragraph::new(Line::styled(
            "Select a note to inspect it.",
            Style::default().fg(MUTED),
        ))
        .block(accent_block("Detail"))
        .style(Style::default().bg(PANEL_ALT).fg(TEXT))
        .wrap(Wrap { trim: false });
        frame.render_widget(paragraph, area);
    }
}

fn render_footer(frame: &mut Frame, app: &App, area: Rect) {
    let help = match app.mode() {
        Mode::Compose => "? help  Esc cancel  Ctrl+S post  arrows move cursor",
        Mode::AddFollowing => "? help  Enter follow  Esc cancel",
        Mode::ImportKey => "? help  Enter import  Esc cancel",
        Mode::Onboarding => "? help  g generate  i import  q quit",
        Mode::BackupKey => "? help  Enter continue",
        Mode::People => {
            "? help  Tab switch  j/k move  a add  d unfollow  r refresh  u back  q quit"
        }
        Mode::Timeline => {
            "? help  j/k move  p post  m read  A read-all  h following-only  f unread-only  r refresh  u people  q quit"
        }
    };
    let footer = Paragraph::new(Line::styled(help, Style::default().fg(MUTED)))
        .block(accent_block("Keys"))
        .style(Style::default().bg(PANEL).fg(MUTED));
    frame.render_widget(footer, area);
}

fn render_people(frame: &mut Frame, app: &mut App, area: Rect) {
    let sections = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(3), Constraint::Min(10)])
        .split(area);

    render_people_tabs(frame, app, sections[0]);

    let columns = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(45), Constraint::Percentage(55)])
        .split(sections[1]);

    render_people_list(frame, app, columns[0]);
    render_people_detail(frame, app, columns[1]);
}

fn render_people_tabs(frame: &mut Frame, app: &App, area: Rect) {
    let tab_style = |active: bool| {
        if active {
            Style::default()
                .fg(HIGHLIGHT_FG)
                .bg(HIGHLIGHT_BG)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(MUTED)
        }
    };

    let tabs = Paragraph::new(Line::from(vec![
        Span::styled(
            format!(" Following ({}) ", app.following().len()),
            tab_style(app.people_tab() == PeopleTab::Following),
        ),
        Span::raw(" "),
        Span::styled(
            format!(" Followers ({}) ", app.followers().len()),
            tab_style(app.people_tab() == PeopleTab::Followers),
        ),
    ]))
    .block(primary_block("People"))
    .style(Style::default().bg(PANEL).fg(TEXT));
    frame.render_widget(tabs, area);
}

fn render_people_list(frame: &mut Frame, app: &App, area: Rect) {
    let active = app.active_people();
    let empty = match app.people_tab() {
        PeopleTab::Following => "No followed accounts yet. Press a to add one.",
        PeopleTab::Followers => "No followers found on connected relays yet.",
    };

    let items: Vec<ListItem> = if active.is_empty() {
        vec![ListItem::new(Text::from(vec![Line::styled(
            empty,
            Style::default().fg(MUTED),
        )]))]
    } else {
        active
            .iter()
            .map(|person| {
                ListItem::new(Text::from(vec![
                    Line::styled(person.label(), Style::default().fg(TEXT)),
                    Line::styled(
                        App::truncate_author(&person.pubkey),
                        Style::default().fg(MUTED),
                    ),
                ]))
                .style(Style::default().bg(PANEL).fg(TEXT))
            })
            .collect()
    };

    let list = List::new(items)
        .block(accent_block(match app.people_tab() {
            PeopleTab::Following => "Following",
            PeopleTab::Followers => "Followers",
        }))
        .highlight_style(
            Style::default()
                .fg(HIGHLIGHT_FG)
                .bg(HIGHLIGHT_BG)
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol("› ");
    let mut state = ListState::default();
    state.select(app.selected_person_index());
    frame.render_stateful_widget(list, area, &mut state);
}

fn render_people_detail(frame: &mut Frame, app: &App, area: Rect) {
    if let Some(person) = app.selected_person() {
        let action_hint = match app.people_tab() {
            PeopleTab::Following => "a add account\nd unfollow selected\nTab switch to followers",
            PeopleTab::Followers => {
                "Followers are discovered from kind-3 contact lists on connected relays."
            }
        };
        let paragraph = Paragraph::new(Text::from(vec![
            Line::styled(
                person.label(),
                Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
            ),
            Line::from(""),
            Line::styled("npub", Style::default().fg(MUTED)),
            Line::styled(person.pubkey.clone(), Style::default().fg(ACCENT_COOL)),
            Line::from(""),
            Line::styled(action_hint, Style::default().fg(TEXT)),
        ]))
        .block(accent_block("Person"))
        .style(Style::default().bg(PANEL_ALT).fg(TEXT))
        .wrap(Wrap { trim: false });
        frame.render_widget(paragraph, area);
    } else {
        let paragraph = Paragraph::new(Line::styled(
            "Select a person to inspect them.",
            Style::default().fg(MUTED),
        ))
        .block(accent_block("Person"))
        .style(Style::default().bg(PANEL_ALT).fg(TEXT))
        .wrap(Wrap { trim: false });
        frame.render_widget(paragraph, area);
    }
}

fn render_add_following_popup(frame: &mut Frame, app: &App, area: Rect) {
    let popup = popup_area(area, 74, 30);
    frame.render_widget(Clear, popup);
    let paragraph = Paragraph::new(Text::from(vec![
        Line::styled(
            "Paste an npub, hex pubkey, or nostr: URI:",
            Style::default().fg(TEXT),
        ),
        Line::from(""),
        Line::styled(
            app.follow_input.clone(),
            Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
        ),
    ]))
    .block(popup_block("Add Following"))
    .style(Style::default().bg(PANEL_ALT).fg(TEXT))
    .wrap(Wrap { trim: false });
    frame.render_widget(paragraph, popup);
}

fn render_onboarding(frame: &mut Frame, area: Rect) {
    let popup = popup_area(area, 70, 38);
    frame.render_widget(Clear, popup);
    let text = Paragraph::new(Text::from(vec![
        Line::styled(
            "Welcome to Koe.",
            Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
        ),
        Line::from(""),
        Line::styled(
            "This client reads and posts kind-1 text notes on Nostr.",
            Style::default().fg(TEXT),
        ),
        Line::from(""),
        Line::styled(
            "g  generate a new identity",
            Style::default().fg(ACCENT_COOL),
        ),
        Line::styled(
            "i  import an existing nsec",
            Style::default().fg(ACCENT_COOL),
        ),
        Line::styled("q  quit", Style::default().fg(MUTED)),
    ]))
    .block(popup_block("First Run"))
    .style(Style::default().bg(PANEL_ALT).fg(TEXT))
    .wrap(Wrap { trim: false });
    frame.render_widget(text, popup);
}

fn render_import_key(frame: &mut Frame, app: &App, area: Rect) {
    let popup = popup_area(area, 74, 30);
    frame.render_widget(Clear, popup);
    let paragraph = Paragraph::new(Text::from(vec![
        Line::styled(
            "Paste your nsec and press Enter:",
            Style::default().fg(TEXT),
        ),
        Line::from(""),
        Line::styled(
            app.import_input.clone(),
            Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
        ),
    ]))
    .block(popup_block("Import Key"))
    .style(Style::default().bg(PANEL_ALT).fg(TEXT))
    .wrap(Wrap { trim: false });
    frame.render_widget(paragraph, popup);
}

fn render_backup_key(frame: &mut Frame, app: &App, area: Rect) {
    let popup = popup_area(area, 80, 42);
    frame.render_widget(Clear, popup);
    let nsec = app.generated_nsec.as_deref().unwrap_or("(missing)");
    let paragraph = Paragraph::new(Text::from(vec![
        Line::styled(
            "Save this secret key now. It will not be shown again.",
            Style::default().fg(TEXT),
        ),
        Line::from(""),
        Line::styled(
            nsec,
            Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
        ),
        Line::from(""),
        Line::styled(
            "Press Enter once you have backed it up.",
            Style::default().fg(ACCENT_COOL),
        ),
    ]))
    .block(popup_block("Backup Your Key"))
    .style(Style::default().bg(PANEL_ALT).fg(TEXT))
    .wrap(Wrap { trim: false });
    frame.render_widget(paragraph, popup);
}

fn render_compose_popup(frame: &mut Frame, app: &mut App, area: Rect) {
    let popup = popup_area(area, 84, 72);
    frame.render_widget(Clear, popup);
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(8),
            Constraint::Min(8),
            Constraint::Length(3),
        ])
        .split(popup);

    let composer_text = if app.composer.lines().is_empty() {
        String::new()
    } else {
        app.composer.lines().join("\n")
    };
    let composer = Paragraph::new(composer_text)
        .block(popup_block("Compose"))
        .style(Style::default().bg(PANEL_ALT).fg(TEXT))
        .wrap(Wrap { trim: false });
    frame.render_widget(composer, chunks[0]);

    app.preview
        .render(frame, chunks[1], "Preview", &app.composer.text());

    let footer = Paragraph::new("Ctrl+S posts the note. Esc closes the composer.")
        .block(popup_block("Composer"))
        .style(Style::default().bg(PANEL_ALT).fg(MUTED));
    frame.render_widget(footer, chunks[2]);
}

fn render_help_overlay(frame: &mut Frame, area: Rect) {
    let popup = popup_area(area, 82, 84);
    frame.render_widget(Clear, popup);
    let text = Text::from(vec![
        Line::styled(
            "Timeline",
            Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
        ),
        Line::styled("j/k or up/down  Move selection", Style::default().fg(TEXT)),
        Line::styled(
            "g / G           Jump to first or last note",
            Style::default().fg(TEXT),
        ),
        Line::styled(
            "Ctrl+B / Ctrl+G Page up / page down",
            Style::default().fg(TEXT),
        ),
        Line::styled("p               Open composer", Style::default().fg(TEXT)),
        Line::styled(
            "h               Toggle followed-authors-only filter",
            Style::default().fg(TEXT),
        ),
        Line::styled(
            "m               Toggle read/unread on selected note",
            Style::default().fg(TEXT),
        ),
        Line::styled(
            "A               Mark all visible notes as read",
            Style::default().fg(TEXT),
        ),
        Line::styled(
            "f               Toggle unread-only filter",
            Style::default().fg(TEXT),
        ),
        Line::styled(
            "r               Refresh timeline and people",
            Style::default().fg(TEXT),
        ),
        Line::styled(
            "u               Open People view",
            Style::default().fg(TEXT),
        ),
        Line::styled("q               Quit", Style::default().fg(TEXT)),
        Line::from(""),
        Line::styled(
            "Compose",
            Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
        ),
        Line::styled(
            "Ctrl+S          Publish composed note",
            Style::default().fg(TEXT),
        ),
        Line::styled("Esc             Close composer", Style::default().fg(TEXT)),
        Line::styled("Enter           Insert newline", Style::default().fg(TEXT)),
        Line::styled(
            "Tab             Insert two spaces",
            Style::default().fg(TEXT),
        ),
        Line::styled("Arrows/Home/End Move cursor", Style::default().fg(TEXT)),
        Line::styled("Backspace       Delete backward", Style::default().fg(TEXT)),
        Line::from(""),
        Line::styled(
            "People",
            Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
        ),
        Line::styled(
            "Tab             Switch Following/Followers",
            Style::default().fg(TEXT),
        ),
        Line::styled("j/k or up/down  Move selection", Style::default().fg(TEXT)),
        Line::styled(
            "g / G           Jump to first or last person",
            Style::default().fg(TEXT),
        ),
        Line::styled(
            "Ctrl+B / Ctrl+G Page up / page down",
            Style::default().fg(TEXT),
        ),
        Line::styled(
            "a               Add followed account",
            Style::default().fg(TEXT),
        ),
        Line::styled(
            "d               Unfollow selected account",
            Style::default().fg(TEXT),
        ),
        Line::styled(
            "r               Refresh timeline and people",
            Style::default().fg(TEXT),
        ),
        Line::styled(
            "u or Esc        Return to timeline",
            Style::default().fg(TEXT),
        ),
        Line::styled("q               Quit", Style::default().fg(TEXT)),
        Line::from(""),
        Line::styled(
            "Add Following",
            Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
        ),
        Line::styled(
            "Enter           Follow entered npub/pubkey",
            Style::default().fg(TEXT),
        ),
        Line::styled("Backspace       Delete backward", Style::default().fg(TEXT)),
        Line::styled("Esc             Cancel", Style::default().fg(TEXT)),
        Line::from(""),
        Line::styled(
            "First Run / Identity",
            Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
        ),
        Line::styled(
            "Onboarding: g   Generate a new identity",
            Style::default().fg(TEXT),
        ),
        Line::styled(
            "Onboarding: i   Import an existing nsec",
            Style::default().fg(TEXT),
        ),
        Line::styled("Onboarding: q   Quit", Style::default().fg(TEXT)),
        Line::styled(
            "Import: Enter   Import typed nsec",
            Style::default().fg(TEXT),
        ),
        Line::styled("Import: Esc     Cancel import", Style::default().fg(TEXT)),
        Line::styled(
            "Backup: Enter   Continue after saving key",
            Style::default().fg(TEXT),
        ),
        Line::styled(
            "Backup: Esc     Continue after saving key",
            Style::default().fg(TEXT),
        ),
        Line::from(""),
        Line::styled(
            "Global",
            Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
        ),
        Line::styled(
            "?               Open this keybindings overlay",
            Style::default().fg(TEXT),
        ),
        Line::styled(
            "Esc             Close this overlay",
            Style::default().fg(TEXT),
        ),
    ]);
    let paragraph = Paragraph::new(text)
        .block(popup_block("Keybindings"))
        .style(Style::default().bg(PANEL_ALT).fg(TEXT))
        .wrap(Wrap { trim: false });
    frame.render_widget(paragraph, popup);
}

fn primary_block<'a>(title: &'a str) -> Block<'a> {
    Block::default()
        .borders(Borders::ALL)
        .title(title)
        .title_style(Style::default().fg(ACCENT).add_modifier(Modifier::BOLD))
        .border_style(Style::default().fg(ACCENT_COOL))
        .style(Style::default().bg(PANEL).fg(TEXT))
}

fn accent_block<'a>(title: &'a str) -> Block<'a> {
    Block::default()
        .borders(Borders::ALL)
        .title(title)
        .title_style(
            Style::default()
                .fg(ACCENT_COOL)
                .add_modifier(Modifier::BOLD),
        )
        .border_style(Style::default().fg(ACCENT))
        .style(Style::default().bg(PANEL_ALT).fg(TEXT))
}

fn popup_block<'a>(title: &'a str) -> Block<'a> {
    Block::default()
        .borders(Borders::ALL)
        .title(title)
        .title_style(Style::default().fg(ACCENT).add_modifier(Modifier::BOLD))
        .border_style(Style::default().fg(ACCENT))
        .style(Style::default().bg(PANEL_ALT).fg(TEXT))
}

fn popup_area(area: Rect, width_percent: u16, height_percent: u16) -> Rect {
    let vertical = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - height_percent) / 2),
            Constraint::Percentage(height_percent),
            Constraint::Percentage((100 - height_percent) / 2),
        ])
        .split(area);
    let horizontal = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - width_percent) / 2),
            Constraint::Percentage(width_percent),
            Constraint::Percentage((100 - width_percent) / 2),
        ])
        .split(vertical[1]);
    horizontal[1]
}
