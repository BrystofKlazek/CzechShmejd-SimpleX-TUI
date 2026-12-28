//! Rendering only: reads `App`, never changes chat state.
use crate::{
    app::App,
    inline::{Inline, View},
    model::{format_time, human_size, one_line, ChatKind, Delivery},
};
use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, List, ListItem, ListState, Paragraph, Wrap},
    Frame,
};
use ratatui_image::Image;
use std::cell::Cell;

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
    // An open picture pane takes part of the chat's room: the right side on a wide
    // terminal, the upper half on a narrow one.
    let mut chat = panes[1];
    if let Some(pane) = a.inline.as_ref().filter(|p| p.open().is_some()) {
        let wide = chat.width >= 80;
        let parts = Layout::default()
            .direction(if wide {
                Direction::Horizontal
            } else {
                Direction::Vertical
            })
            .constraints([Constraint::Percentage(55), Constraint::Percentage(45)])
            .split(chat);
        let (text, picture) = if wide {
            (parts[0], parts[1])
        } else {
            (parts[1], parts[0])
        };
        chat = text;
        image_pane(f, a, pane, picture);
    }
    if a.show_log {
        log(f, a, chat);
    } else {
        messages(f, a, chat);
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
    let mut heading_row = 0;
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
            heading_row = items.len();
            items.push(ListItem::new(Span::styled(
                title,
                DIM.add_modifier(Modifier::BOLD),
            )));
        }
        if i == a.selected {
            selected_row = Some(items.len());
            // First chat of its section: scroll far enough up to keep the heading in view.
            if items.len() == heading_row + 1 {
                a.sidebar_offset
                    .set(a.sidebar_offset.get().min(heading_row));
            }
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
    let block = Block::default().borders(Borders::ALL);
    scrolled_list(f, area, block, items, selected_row, &a.sidebar_offset);
}

/// A bordered list with the selected row highlighted. The first visible row is kept in
/// `offset` between frames, so the view only scrolls when the selection reaches the top or
/// bottom edge. (A fresh `ListState` every frame would keep the selection glued to the
/// bottom edge while moving up.)
fn scrolled_list(
    f: &mut Frame,
    area: Rect,
    block: Block,
    items: Vec<ListItem>,
    selected: Option<usize>,
    offset: &Cell<usize>,
) {
    let height = block.inner(area).height as usize;
    // Never leave empty rows at the bottom while rows above are hidden (e.g. after the
    // terminal got taller or the list got shorter).
    let start = offset.get().min(items.len().saturating_sub(height));
    let mut state = ListState::default()
        .with_offset(start)
        .with_selected(selected);
    f.render_stateful_widget(
        List::new(items)
            .block(block)
            .highlight_style(Style::new().fg(Color::Black).bg(ACCENT))
            .highlight_symbol("> "),
        area,
        &mut state,
    );
    offset.set(state.offset());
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

/// The picture pane. The picture was prepared by the worker in `inline`; here it is only
/// placed. The room inside the frame is left in `room`, so `tick` can ask for a new size.
fn image_pane(f: &mut Frame, a: &App, pane: &Inline, area: Rect) {
    let name = pane
        .open()
        .and_then(|p| p.file_name())
        .map(|n| one_line(&n.to_string_lossy()))
        .unwrap_or_default();
    let block = Block::default()
        .borders(Borders::ALL)
        .title(format!(" {name} "))
        .title_bottom(Line::styled(" Esc closes ", DIM));
    let inner = block.inner(area);
    pane.room.set((inner.width, inner.height));
    f.render_widget(block, area);
    if a.picker.is_some() {
        return; // the file picker is drawn over this area
    }
    match pane.view() {
        View::Ready(picture) => {
            let size = picture.area();
            let centred = Rect::new(
                inner.x + inner.width.saturating_sub(size.width) / 2,
                inner.y + inner.height.saturating_sub(size.height) / 2,
                size.width.min(inner.width),
                size.height.min(inner.height),
            );
            f.render_widget(Image::new(picture), centred);
        }
        View::Loading => f.render_widget(Paragraph::new(Span::styled("Loading…", DIM)), inner),
        View::Failed(e) => f.render_widget(
            Paragraph::new(Span::styled(
                format!("Cannot show this image: {e}"),
                Style::new().fg(Color::Red),
            ))
            .wrap(Wrap { trim: false }),
            inner,
        ),
    }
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
    let selected = (!p.entries.is_empty()).then_some(p.selected);
    let hidden = if p.show_hidden { "shown" } else { "hidden" };
    let title = format!(" Send file: {} ", one_line(&p.dir.to_string_lossy()));
    let help =
        format!(" Enter send/open │ Backspace up │ ~ home │ . dotfiles {hidden} │ Esc close ");
    let block = Block::default()
        .borders(Borders::ALL)
        .title(title)
        .title_bottom(Line::styled(help, DIM));
    scrolled_list(f, popup, block, items, selected, &p.offset);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{app::Options, model::Chat};
    use ratatui::{backend::TestBackend, Terminal};

    /// Draw a list of 50 numbered rows with `sel` selected; returns the first visible row.
    fn draw_list(term: &mut Terminal<TestBackend>, offset: &Cell<usize>, sel: usize) -> usize {
        term.draw(|f| {
            let items = (0..50).map(|i| ListItem::new(i.to_string())).collect();
            let block = Block::default().borders(Borders::ALL);
            scrolled_list(f, f.area(), block, items, Some(sel), offset);
        })
        .unwrap();
        offset.get()
    }

    #[test]
    fn list_scrolls_only_at_the_edges() {
        let mut term = Terminal::new(TestBackend::new(20, 12)).unwrap(); // 10 rows inside
        let offset = Cell::new(0);
        assert_eq!(draw_list(&mut term, &offset, 9), 0);
        // Down past the bottom edge: the view follows, selection on the bottom row.
        assert_eq!(draw_list(&mut term, &offset, 40), 31);
        // Back up: the view stays put until the selection reaches the top row.
        for sel in (31..40).rev() {
            assert_eq!(draw_list(&mut term, &offset, sel), 31, "selected {sel}");
        }
        assert_eq!(draw_list(&mut term, &offset, 30), 30);
    }

    #[test]
    fn list_fills_the_box_after_growing() {
        let offset = Cell::new(31);
        let mut term = Terminal::new(TestBackend::new(20, 32)).unwrap(); // 30 rows inside
        assert_eq!(draw_list(&mut term, &offset, 45), 20);
    }

    fn app() -> App {
        let d = std::env::temp_dir();
        App::new(Options {
            port: 1,
            files: d.clone(),
            home: d.clone(),
            cwd: d,
            auto_images: false,
            auto_limit: 0,
            image_viewer: None,
            demo: true,
        })
        .unwrap()
    }

    /// The screen as text, one line per row.
    fn screen(term: &Terminal<TestBackend>) -> Vec<String> {
        let buf = term.backend().buffer();
        (0..buf.area.height)
            .map(|y| {
                (0..buf.area.width)
                    .map(|x| buf[(x, y)].symbol().to_owned())
                    .collect()
            })
            .collect()
    }

    fn row_with(term: &Terminal<TestBackend>, text: &str) -> Option<usize> {
        screen(term).iter().position(|row| row.contains(text))
    }

    #[test]
    fn picture_pane_is_drawn_beside_the_chat() {
        use crate::inline::tests::{pane, picture, wait};
        let d = tempfile::tempdir().unwrap();
        let mut a = app();
        a.inline = Some(pane());
        let mut term = Terminal::new(TestBackend::new(120, 30)).unwrap();
        term.draw(|f| draw(f, &a)).unwrap();
        assert_eq!(
            row_with(&term, "Esc closes"),
            None,
            "closed pane takes no room"
        );

        let file = picture(d.path(), "kočka.png", 64, 64);
        a.inline.as_mut().unwrap().show(&file).unwrap();
        // The first frame only tells the pane how much room it has.
        term.draw(|f| draw(f, &a)).unwrap();
        assert!(row_with(&term, "Loading…").is_some());
        let title = row_with(&term, "kočka.png").unwrap();
        assert_eq!(
            Some(title),
            row_with(&term, "@"),
            "same row as the chat's title"
        );

        wait(a.inline.as_mut().unwrap());
        term.draw(|f| draw(f, &a)).unwrap();
        assert_eq!(row_with(&term, "Loading…"), None);
        let red = Color::Rgb(200, 30, 30);
        let buf = term.backend().buffer();
        let painted: Vec<u16> = (0..120)
            .filter(|x| (0..30).any(|y| buf[(*x, y)].fg == red || buf[(*x, y)].bg == red))
            .collect();
        assert!(!painted.is_empty(), "the picture is on screen");
        assert!(
            painted[0] > 60,
            "right of the chat, starts at {}",
            painted[0]
        );
    }

    #[test]
    fn picture_pane_is_above_the_chat_on_a_narrow_terminal() {
        use crate::inline::tests::{pane, picture};
        let d = tempfile::tempdir().unwrap();
        let mut a = app();
        a.inline = Some(pane());
        let file = picture(d.path(), "a.png", 8, 8);
        a.inline.as_mut().unwrap().show(&file).unwrap();
        let mut term = Terminal::new(TestBackend::new(70, 30)).unwrap();
        term.draw(|f| draw(f, &a)).unwrap();
        assert!(row_with(&term, "a.png").unwrap() < row_with(&term, "@").unwrap());
    }

    #[test]
    fn sidebar_shows_the_heading_above_the_first_chat() {
        let mut a = app();
        a.chats = (0..30)
            .map(|i| Chat {
                id: format!("@{i}"),
                name: format!("chat{i}"),
                kind: ChatKind::Direct,
                unread: 0,
                ready: true,
                note: None,
            })
            .collect();
        let mut term = Terminal::new(TestBackend::new(30, 12)).unwrap();
        for sel in [25, 0] {
            a.selected = sel;
            term.draw(|f| sidebar(f, &a, f.area())).unwrap();
        }
        assert_eq!(a.sidebar_offset.get(), 0);
        let top: String = (1..29)
            .map(|x| term.backend().buffer()[(x, 1)].symbol().to_owned())
            .collect();
        assert!(top.contains("CONTACTS"), "{top:?}");
    }
}
