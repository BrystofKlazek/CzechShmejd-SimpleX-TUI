//! Rendering only: reads `App`, never changes chat state.
use crate::{
    app::App,
    model::{format_time, human_size, ChatKind, Delivery},
};
use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, List, ListItem, ListState, Paragraph, Wrap},
    Frame,
};

const DIM: Style = Style::new().fg(Color::DarkGray);
const ACCENT: Color = Color::Green;

pub fn draw(f: &mut Frame, a: &App) {
    let area = f.area();
    let warning = a.server_warning.is_some() as u16;
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length(warning),
            Constraint::Min(3),
            Constraint::Length(3),
            Constraint::Length(2),
        ])
        .split(area);
    header(f, a, rows[0]);
    if let Some(w) = &a.server_warning {
        f.render_widget(
            Paragraph::new(format!(" ⚠ {w}")).style(
                Style::new()
                    .fg(Color::White)
                    .bg(Color::Red)
                    .add_modifier(Modifier::BOLD),
            ),
            rows[1],
        );
    }
    // Sidebar shrinks on narrow terminals and disappears below 50 columns.
    let side = if area.width < 50 {
        0
    } else {
        (area.width / 4).clamp(16, 30)
    };
    let panes = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Length(side), Constraint::Min(10)])
        .split(rows[2]);
    if side > 0 {
        sidebar(f, a, panes[0]);
    }
    if a.show_log {
        log(f, a, panes[1]);
    } else {
        messages(f, a, panes[1]);
    }
    input(f, a, rows[3]);
    footer(f, a, rows[4]);
    if a.picker.is_some() {
        picker(f, a, area);
    }
}

fn header(f: &mut Frame, a: &App, area: Rect) {
    let (state, color) = if a.opts.demo {
        ("DEMO (offline)".to_owned(), Color::Yellow)
    } else if a.connected() {
        match &a.user {
            Some((_, name)) => (format!("Connected as {name}"), ACCENT),
            None => ("Connected".to_owned(), ACCENT),
        }
    } else {
        ("Disconnected, retrying".to_owned(), Color::Red)
    };
    let auto = if a.auto_images {
        "auto-images ON"
    } else {
        "auto-images off"
    };
    let left = " ČECHŠMEJD CHAT";
    let mut right = format!("{auto}  │  {state} ");
    if left.chars().count() + right.chars().count() + 1 > area.width as usize {
        right = format!("{state} "); // narrow terminal: keep only the important part
    }
    let pad = (area.width as usize).saturating_sub(left.chars().count() + right.chars().count());
    f.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(left, Style::new().fg(ACCENT).add_modifier(Modifier::BOLD)),
            Span::raw(" ".repeat(pad)),
            Span::styled(right, Style::new().fg(color)),
        ])),
        area,
    );
}

fn sidebar(f: &mut Frame, a: &App, area: Rect) {
    let mut items = vec![];
    let mut selected_row = None;
    let mut last_kind = None;
    for (i, c) in a.chats.iter().enumerate() {
        if last_kind != Some(c.kind) {
            last_kind = Some(c.kind);
            let title = if c.kind == ChatKind::Direct {
                "CONTACTS"
            } else {
                "GROUPS"
            };
            if !items.is_empty() {
                items.push(ListItem::new(""));
            }
            items.push(ListItem::new(Span::styled(
                title,
                DIM.add_modifier(Modifier::BOLD),
            )));
        }
        if i == a.selected {
            selected_row = Some(items.len());
        }
        let mut spans = vec![Span::raw(c.name.clone())];
        if c.unread > 0 {
            spans.push(Span::styled(
                format!(" ({})", c.unread),
                Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD),
            ));
        }
        let mut item = ListItem::new(Line::from(spans));
        if !c.ready {
            item = item.style(DIM);
        }
        items.push(item);
    }
    let mut state = ListState::default();
    state.select(selected_row);
    f.render_stateful_widget(
        List::new(items)
            .block(Block::default().borders(Borders::ALL))
            .highlight_style(Style::new().fg(Color::Black).bg(ACCENT))
            .highlight_symbol("> "),
        area,
        &mut state,
    );
}

fn messages(f: &mut Frame, a: &App, area: Rect) {
    let chat = a.active();
    let mut title = chat.map(|c| c.title()).unwrap_or_else(|| "no chat".into());
    if let Some(note) = chat.and_then(|c| c.note) {
        title = format!("{title} ({note})");
    }
    let block = Block::default().borders(Borders::ALL).title(Span::styled(
        format!(" {title} "),
        Style::new().add_modifier(Modifier::BOLD),
    ));
    let now = chrono::Local::now();
    let mut lines: Vec<Line> = vec![];
    for i in chat
        .and_then(|c| a.history.get(&c.id))
        .into_iter()
        .flatten()
    {
        let time = i.ts.map(|t| format_time(t, &now)).unwrap_or_default();
        if i.system {
            lines.push(Line::styled(
                format!("{time} · {}", i.message.replace('\n', " ")),
                DIM.add_modifier(Modifier::ITALIC),
            ));
            continue;
        }
        let who = Style::new()
            .fg(if i.sent { ACCENT } else { Color::Cyan })
            .add_modifier(Modifier::BOLD);
        let body = if i.deleted {
            "[deleted]".to_owned()
        } else {
            i.message.clone()
        };
        let file_span = i.file.as_ref().map(|file| {
            let color = if file.failed() {
                Color::Red
            } else if file.status == "rcvComplete" || file.status == "sndComplete" {
                ACCENT
            } else {
                Color::Yellow
            };
            Span::styled(
                format!(
                    "[file {}] {} · {} · {}",
                    file.id,
                    file.name,
                    human_size(file.size),
                    file.label()
                ),
                Style::new().fg(color),
            )
        });
        // A file without caption goes on the author line; with a caption, on its own line.
        let (inline_file, file_line) = match file_span {
            Some(s) if body.is_empty() => (Some(s), None),
            other => (None, other),
        };
        let mut body_lines = body.split('\n');
        let mut first = vec![
            Span::styled(format!("{time} "), DIM),
            Span::styled(i.who.clone(), who),
            Span::raw(": "),
        ];
        let rest: Vec<&str> = match inline_file {
            Some(s) => {
                first.push(s);
                vec![]
            }
            None => {
                first.push(Span::raw(body_lines.next().unwrap_or("").to_owned()));
                body_lines.collect()
            }
        };
        let mut tail: Vec<Span> = vec![];
        if i.edited {
            tail.push(Span::styled(" (edited)", DIM));
        }
        match i.delivery {
            Delivery::Pending => tail.push(Span::styled(" …", DIM)),
            Delivery::Sent => tail.push(Span::styled(" ✓", DIM)),
            Delivery::Received => tail.push(Span::styled(" ✓✓", Style::new().fg(ACCENT))),
            Delivery::Warning => {
                tail.push(Span::styled(" ! retrying", Style::new().fg(Color::Yellow)))
            }
            Delivery::Failed => tail.push(Span::styled(
                " ✗ not delivered",
                Style::new().fg(Color::Red),
            )),
            Delivery::None => {}
        }
        if rest.is_empty() {
            first.append(&mut tail);
        }
        lines.push(Line::from(first));
        let n = rest.len();
        for (k, l) in rest.into_iter().enumerate() {
            let mut spans = vec![Span::raw(format!("  {l}"))];
            if k + 1 == n {
                spans.append(&mut tail);
            }
            lines.push(Line::from(spans));
        }
        if let Some(s) = file_line {
            lines.push(Line::from(vec![Span::raw("    "), s]));
        }
    }
    if lines.is_empty() {
        let hint = if a.chats.is_empty() {
            "No chats yet. Type /connect to create an invitation link, or /help."
        } else {
            "No messages yet."
        };
        lines.push(Line::styled(hint, DIM));
    }
    scrolled(f, a, area, block, lines);
}

fn log(f: &mut Frame, a: &App, area: Rect) {
    let block = Block::default()
        .borders(Borders::ALL)
        .title(" Activity log (F2/Esc closes) ");
    let lines = a.log.iter().map(|s| Line::raw(s.as_str())).collect();
    scrolled(f, a, area, block, lines);
}

/// Bottom-anchored, wrapped paragraph scrolled up by `a.scroll` lines.
fn scrolled(f: &mut Frame, a: &App, area: Rect, block: Block, lines: Vec<Line>) {
    let inner = block.inner(area);
    let para = Paragraph::new(lines).wrap(Wrap { trim: false });
    let total = para.line_count(inner.width);
    let max = total.saturating_sub(inner.height as usize);
    a.max_scroll.set(max);
    let offset = max.saturating_sub(a.scroll.min(max));
    let mut block = block;
    if a.scroll > 0 {
        block = block.title_bottom(Line::styled(
            format!(" ↑ {} more lines below (PgDn) ", a.scroll.min(max)),
            Style::new().fg(Color::Yellow),
        ));
    }
    f.render_widget(
        para.block(block)
            .scroll((offset.min(u16::MAX as usize) as u16, 0)),
        area,
    );
}

fn input(f: &mut Frame, a: &App, area: Rect) {
    let block = Block::default().borders(Borders::ALL);
    let inner = block.inner(area);
    let (shown, cursor) = a.input.view(inner.width.saturating_sub(1) as usize);
    let para = if a.input.as_str().is_empty() {
        let hint = match a.active() {
            Some(c) if c.ready => format!("Message to {}…  (/help for commands)", c.title()),
            _ => "Type a command, e.g. /connect or /help".into(),
        };
        Paragraph::new(Span::styled(hint, DIM))
    } else {
        Paragraph::new(shown)
    };
    f.render_widget(para.block(block), area);
    if a.picker.is_none() {
        f.set_cursor_position((inner.x + cursor, inner.y));
    }
}

fn footer(f: &mut Frame, a: &App, area: Rect) {
    let keys =
        "F1 help │ Ctrl+F files │ Tab complete │ F2 log │ F4 preview │ F7 auto │ Ctrl+Q quit";
    f.render_widget(
        Paragraph::new(vec![Line::raw(a.status.as_str()), Line::styled(keys, DIM)]),
        area,
    );
}

fn picker(f: &mut Frame, a: &App, area: Rect) {
    let Some(p) = &a.picker else {
        return;
    };
    let w = area.width.saturating_sub(4).min(100);
    let h = area.height.saturating_sub(2).min(30);
    let popup = Rect::new(
        area.x + (area.width - w) / 2,
        area.y + (area.height - h) / 2,
        w,
        h,
    );
    f.render_widget(Clear, popup);
    let mut items: Vec<ListItem> = p
        .entries
        .iter()
        .map(|e| {
            let style = if e.is_dir {
                Style::new().fg(Color::Cyan)
            } else {
                Style::new()
            };
            ListItem::new(Span::styled(e.label.clone(), style))
        })
        .collect();
    if let Some(err) = &p.error {
        items.push(ListItem::new(Span::styled(
            err.clone(),
            Style::new().fg(Color::Red),
        )));
    } else if items.is_empty() {
        items.push(ListItem::new(Span::styled("(empty)", DIM)));
    }
    let mut state = ListState::default();
    state.select((!p.entries.is_empty()).then_some(p.selected));
    let hidden = if p.show_hidden { "shown" } else { "hidden" };
    let title = format!(
        " Send file: {} ",
        crate::model::one_line(&p.dir.to_string_lossy())
    );
    let help =
        format!(" Enter send/open │ Backspace up │ ~ home │ . dotfiles {hidden} │ Esc close ");
    f.render_stateful_widget(
        List::new(items)
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .title(title)
                    .title_bottom(Line::styled(help, DIM)),
            )
            .highlight_style(Style::new().fg(Color::Black).bg(ACCENT))
            .highlight_symbol("> "),
        popup,
        &mut state,
    );
}
