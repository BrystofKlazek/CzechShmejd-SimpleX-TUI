mod api;
mod model;
mod preview;
use anyhow::{bail, Context, Result};
use api::Backend;
use crossterm::{
    event::{
        self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyCode, KeyEventKind,
        KeyModifiers,
    },
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use model::{clean, one_line, text, Attachment, Chat, Item};
use preview::Preview;
use ratatui::{
    backend::CrosstermBackend,
    layout::{Constraint, Direction, Layout},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, List, ListItem, ListState, Paragraph, Wrap},
    Frame, Terminal,
};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    env, fs, io,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use unicode_width::UnicodeWidthStr;

const LIMIT: u64 = 20_000_000;
#[derive(Clone, Debug, PartialEq, Eq)]
enum Request {
    User,
    List,
    History(String),
    Action,
    Receive(i64),
}
struct App {
    backend: Option<Backend>,
    demo: bool,
    user: Option<i64>,
    chats: Vec<Chat>,
    selected: usize,
    history: HashMap<String, Vec<Item>>,
    input: String,
    status: String,
    console: Vec<String>,
    show_console: bool,
    scroll: u16,
    pending: HashMap<String, (Request, Instant)>,
    legacy_list: bool,
    last_list: Instant,
    last_history: Instant,
    root: PathBuf,
    home: PathBuf,
    auto_images: bool,
    accepted: HashSet<i64>,
    previewed: HashSet<i64>,
    preview: Preview,
    picker: Option<Picker>,
    quit: bool,
}
struct Picker {
    dir: PathBuf,
    entries: Vec<PathBuf>,
    selected: usize,
}
impl Picker {
    fn new(dir: PathBuf) -> Self {
        let mut p = Self {
            dir,
            entries: vec![],
            selected: 0,
        };
        p.refresh();
        p
    }
    fn refresh(&mut self) {
        self.entries = fs::read_dir(&self.dir)
            .into_iter()
            .flatten()
            .filter_map(|x| x.ok())
            .map(|e| e.path())
            .filter(|p| p.is_dir() || p.is_file())
            .collect();
        self.entries
            .sort_by_key(|p| (!p.is_dir(), p.file_name().map(|s| s.to_os_string())));
        self.selected = 0;
    }
}
impl App {
    fn new(
        backend: Option<Backend>,
        root: PathBuf,
        home: PathBuf,
        demo: bool,
        auto_images: bool,
    ) -> Result<Self> {
        let now = Instant::now() - Duration::from_secs(60);
        let mut a = Self {
            backend,
            demo,
            user: None,
            chats: vec![],
            selected: 0,
            history: HashMap::new(),
            input: String::new(),
            status: "Connecting to local backend…".into(),
            console: vec![],
            show_console: false,
            scroll: 0,
            pending: HashMap::new(),
            legacy_list: false,
            last_list: now,
            last_history: now,
            root,
            home,
            auto_images,
            accepted: HashSet::new(),
            previewed: HashSet::new(),
            preview: Preview::new()?,
            picker: None,
            quit: false,
        };
        if demo {
            a.chats = vec![
                Chat {
                    id: "@1".into(),
                    name: "@ktor".into(),
                    unread: 0,
                },
                Chat {
                    id: "#2".into(),
                    name: "#friends".into(),
                    unread: 0,
                },
            ];
            a.history.insert(
                "@1".into(),
                vec![Item {
                    id: 1,
                    who: "ktor".into(),
                    sent: false,
                    message: "Ahoj! This is an offline demo.".into(),
                    time: "22:38".into(),
                    file: None,
                }],
            );
            a.status = "DEMO — no network. Try typing, Ctrl+F or /demo-image PATH.".into();
        } else {
            a.request("/user", Request::User);
        }
        Ok(a)
    }
    fn active(&self) -> Option<&Chat> {
        self.chats.get(self.selected)
    }
    fn log(&mut self, s: &str) {
        self.status = one_line(s);
        self.console.push(clean(s));
        if self.console.len() > 100 {
            self.console.remove(0);
        }
    }
    fn request(&mut self, cmd: &str, kind: Request) {
        if self.demo {
            return;
        }
        if let Some(b) = self.backend.as_mut() {
            match b.send(cmd) {
                Ok(id) => {
                    self.pending.insert(id, (kind, Instant::now()));
                }
                Err(e) => {
                    self.backend = None;
                    self.log(&format!("Backend disconnected: {e}. Restart the TUI."));
                }
            }
        }
    }
    fn outstanding(&self, kind: &Request) -> bool {
        self.pending.values().any(|(r, _)| r == kind)
    }
    fn refresh_list(&mut self) {
        if let Some(uid) = self.user {
            if !self.outstanding(&Request::List) {
                self.last_list = Instant::now();
                self.request(&api::list_command(uid, self.legacy_list), Request::List);
            }
        }
    }
    fn refresh_history(&mut self) {
        if let Some(chat) = self.active().map(|c| c.id.clone()) {
            let r = Request::History(chat.clone());
            if !self.outstanding(&r) {
                self.last_history = Instant::now();
                self.request(&format!("/_get chat {chat} count=100"), r);
            }
        }
    }
    fn tick(&mut self) {
        if self.demo {
            return;
        }
        let mut expired = Vec::new();
        self.pending.retain(|_, (r, t)| {
            if t.elapsed() > Duration::from_secs(30) {
                expired.push(r.clone());
                false
            } else {
                true
            }
        });
        for r in expired {
            if let Request::Receive(id) = r {
                self.accepted.remove(&id);
            }
            self.log("A backend command timed out; use F5 to refresh.");
        }
        if self.backend.is_none() {
            return;
        }
        for _ in 0..8 {
            let response = self.backend.as_mut().unwrap().read();
            match response {
                Ok(Some(v)) => self.handle(v),
                Ok(None) => break,
                Err(e) => {
                    self.backend = None;
                    self.log(&format!("Backend disconnected: {e}. Restart the TUI."));
                    break;
                }
            }
        }
        if self.last_list.elapsed() > Duration::from_secs(5) {
            self.refresh_list();
        }
        if self.last_history.elapsed() > Duration::from_secs(2) {
            self.refresh_history();
        }
    }
    fn handle(&mut self, envelope: Value) {
        let request = envelope["corrId"]
            .as_str()
            .and_then(|id| self.pending.remove(id))
            .map(|(r, _)| r);
        let resp = &envelope["resp"];
        let tag = text(resp, "type");
        if let (Some(active), Some(incoming)) = (self.user, resp["user"]["userId"].as_i64()) {
            if active != incoming && tag != "activeUser" {
                return;
            }
        }
        match tag {
            "activeUser" => {
                self.user = resp["user"]["userId"].as_i64();
                if self.user.is_some() {
                    self.log("Local backend connected");
                    self.refresh_list();
                } else {
                    self.log("No active user ID. Initialize the profile in SimpleX CLI first.");
                }
            }
            "apiChats" => {
                let prev = self.active().map(|c| c.id.clone());
                if let Some(list) = resp["chats"].as_array() {
                    self.chats = list
                        .iter()
                        .filter_map(|c| {
                            Chat::parse(
                                &c["chatInfo"],
                                c["chatStats"]["unreadCount"].as_u64().unwrap_or(0),
                            )
                        })
                        .collect();
                }
                self.selected = prev
                    .as_ref()
                    .and_then(|id| self.chats.iter().position(|c| &c.id == id))
                    .unwrap_or(0);
                if prev != self.active().map(|c| c.id.clone()) {
                    self.scroll = 0;
                    self.refresh_history();
                }
                if self.chats.is_empty() {
                    self.status="No chats. Use /connect in the input or set up contacts in the official CLI.".into();
                }
            }
            "apiChat" => {
                let c = &resp["chat"];
                if let Some(chat) = Chat::parse(&c["chatInfo"], 0) {
                    if let Some(items) = c["chatItems"].as_array() {
                        let items: Vec<_> = items
                            .iter()
                            .filter_map(|x| Item::parse(x, &chat.name))
                            .collect();
                        self.history.insert(chat.id, items);
                    }
                }
            }
            "newChatItems" => {
                if let Some(items) = resp["chatItems"].as_array() {
                    for a in items {
                        self.handle_item(a, true);
                    }
                }
                self.refresh_list();
                self.refresh_history();
                if request == Some(Request::Action) {
                    self.log("Message accepted by backend (not necessarily delivered yet)");
                }
            }
            "rcvFileComplete" => {
                self.handle_item(&resp["chatItem"], false);
                self.refresh_history();
                self.log("File downloaded successfully");
            }
            "rcvFileDescrReady"
            | "rcvFileAccepted"
            | "rcvFileStart"
            | "sndFileCompleteXFTP"
            | "chatItemUpdated"
            | "chatItemStatusUpdated" => {
                self.handle_item(&resp["chatItem"], tag == "rcvFileDescrReady");
                self.refresh_history();
                if tag == "sndFileCompleteXFTP" {
                    self.log("File uploaded");
                }
            }
            "rcvFileError" | "rcvFileWarning" | "sndFileError" | "sndFileWarning" | "chatError" => {
                self.log(&format!("Backend reported {tag}. Check file status or use the official CLI for details."));
                self.refresh_history();
            }
            "chatCmdError" => {
                if request == Some(Request::List) && !self.legacy_list {
                    self.legacy_list = true;
                    self.refresh_list();
                    return;
                }
                if let Some(Request::Receive(id)) = &request {
                    self.accepted.remove(id);
                }
                let error_type = resp["chatError"]["errorType"]["type"]
                    .as_str()
                    .or_else(|| resp["chatError"]["type"].as_str())
                    .unwrap_or("unknown");
                self.log(&format!(
                    "Command rejected: {} ({:?}). Check CLI version, contact or file settings.",
                    one_line(error_type),
                    request
                ));
            }
            _ => {
                if request == Some(Request::Action) {
                    // Never dump arbitrary backend JSON: it may contain private keys/passwords.
                    if let Some(link) = find_link(resp) {
                        self.log(&format!("Invitation: {link}"));
                        self.show_console = true;
                    } else {
                        self.log(&format!("Backend response: {}", one_line(tag)));
                    }
                    self.refresh_list();
                    self.refresh_history();
                }
            }
        }
    }
    fn handle_item(&mut self, a: &Value, allow_accept: bool) {
        let Some(chat) = Chat::parse(&a["chatInfo"], 0) else {
            return;
        };
        let Some(item) = Item::parse(&a["chatItem"], &chat.name) else {
            return;
        };
        if !item.sent {
            if let Some(f) = &item.file {
                if allow_accept
                    && self.auto_images
                    && f.image()
                    && f.size <= LIMIT
                    && f.status == "rcvInvitation"
                    && !self.accepted.contains(&f.id)
                {
                    self.receive(f.id);
                }
                if self.auto_images
                    && f.image()
                    && f.size <= LIMIT
                    && f.status == "rcvComplete"
                    && !self.previewed.contains(&f.id)
                {
                    if let Some(path) = f.complete_path(&self.root) {
                        if self.preview.show(&path).is_ok() {
                            self.previewed.insert(f.id);
                        }
                    }
                }
            }
        }
        let items = self.history.entry(chat.id).or_default();
        if let Some(old) = items.iter_mut().find(|i| i.id == item.id) {
            *old = item;
        } else {
            items.push(item);
            items.sort_by_key(|i| i.id);
            if items.len() > 150 {
                items.remove(0);
            }
        }
    }
    fn receive(&mut self, id: i64) {
        if self.demo {
            self.log("Demo: no files are downloaded");
            return;
        }
        self.accepted.insert(id);
        self.request(&format!("/freceive {id} encrypt=off"), Request::Receive(id));
        self.log(&format!("Requested download of file {id}"));
    }
    fn send_file(&mut self, p: &Path) {
        let Some(chat) = self.active().map(|c| c.id.clone()) else {
            self.log("Select a chat first");
            return;
        };
        match p.canonicalize() {
            Ok(path) if path.is_file() => {
                let Some(s) = path.to_str() else {
                    self.log("This prototype requires UTF-8 filenames");
                    return;
                };
                if self.demo {
                    self.log(&format!("Demo: would send {}", path.display()));
                    if model::is_image(&path) {
                        let _ = self.preview.show(&path);
                    }
                    return;
                }
                self.request(&api::send_command(&chat, "", Some(s)), Request::Action);
                self.log(&format!(
                    "Requested file upload: {}",
                    path.file_name().unwrap_or_default().to_string_lossy()
                ));
            }
            _ => self.log("File does not exist or is not a regular file"),
        }
    }
    fn submit(&mut self) {
        let input = std::mem::take(&mut self.input);
        let s = input.trim();
        if s.is_empty() {
            return;
        }
        if let Some(p) = s.strip_prefix("/file ") {
            self.send_file(&model::expand_path(p, &self.home));
            return;
        }
        if let Some(id) = s.strip_prefix("/receive ") {
            match id.parse::<i64>() {
                Ok(id) if id > 0 => self.receive(id),
                _ => self.log("Usage: /receive FILE_ID"),
            }
            return;
        }
        if let Some(id) = s.strip_prefix("/cancel ") {
            if let Ok(id) = id.parse::<i64>() {
                self.request(&format!("/fcancel {id}"), Request::Action);
            } else {
                self.log("Usage: /cancel FILE_ID")
            }
            return;
        }
        if let Some(p) = s.strip_prefix("/demo-image ") {
            if self.demo {
                let path = model::expand_path(p, &self.home);
                if path.is_file() {
                    if let Err(e) = self.preview.show(&path) {
                        self.log(&e.to_string());
                    }
                } else {
                    self.log("Image not found");
                }
            }
            return;
        }
        if s == "/quit" {
            self.quit = true;
            return;
        }
        if s == "/help" {
            self.log("/file PATH · /receive ID · /cancel ID · /connect [LINK] · /group NAME · /add GROUP CONTACT · /join GROUP · F4 preview · F7 auto-images");
            self.show_console = true;
            return;
        }
        if s.starts_with('/') {
            let command = s.split_whitespace().next().unwrap_or("");
            if ["/connect", "/group", "/add", "/join", "/address"].contains(&command)
                && !s.contains('\n')
            {
                if self.demo {
                    self.log("Demo: backend commands disabled")
                } else {
                    self.request(s, Request::Action)
                }
            } else {
                self.log("Unsupported command. Use /help, or the official CLI for administration.");
            }
            return;
        }
        let Some(id) = self.active().map(|c| c.id.clone()) else {
            self.log("Select a chat first");
            self.input = input;
            return;
        };
        if self.demo {
            let items = self.history.entry(id).or_default();
            items.push(Item {
                id: items.len() as i64 + 1,
                who: "you".into(),
                sent: true,
                message: clean(s),
                time: "demo".into(),
                file: None,
            });
        } else if self.backend.is_some() {
            self.request(&api::send_command(&id, s, None), Request::Action);
        } else {
            self.log("Not connected; message not sent");
            self.input = input;
        }
        self.scroll = 0;
    }
    fn latest_image(&mut self) {
        let path = self
            .active()
            .and_then(|c| self.history.get(&c.id))
            .and_then(|items| {
                items
                    .iter()
                    .rev()
                    .filter_map(|i| i.file.as_ref())
                    .filter(|f| f.image())
                    .find_map(|f| f.complete_path(&self.root))
            });
        match path {
            Some(p) => {
                if let Err(e) = self.preview.show(&p) {
                    self.log(&e.to_string());
                }
            }
            None => self.log("No completed plaintext image in this chat's managed download folder"),
        }
    }
    fn choose(&mut self, delta: isize) {
        if !self.chats.is_empty() {
            self.selected =
                (self.selected as isize + delta).clamp(0, self.chats.len() as isize - 1) as usize;
            self.scroll = 0;
            self.refresh_history();
        }
    }
    fn key(&mut self, key: crossterm::event::KeyEvent) {
        if key.kind == KeyEventKind::Release {
            return;
        }
        if key.modifiers.contains(KeyModifiers::CONTROL)
            && matches!(key.code, KeyCode::Char('q') | KeyCode::Char('c'))
        {
            self.quit = true;
            return;
        }
        if let Some(p) = self.picker.as_mut() {
            match key.code {
                KeyCode::Esc => {
                    self.picker = None;
                }
                KeyCode::Up => p.selected = p.selected.saturating_sub(1),
                KeyCode::Down => {
                    p.selected = (p.selected + 1).min(p.entries.len().saturating_sub(1))
                }
                KeyCode::Backspace => {
                    if let Some(parent) = p.dir.parent() {
                        p.dir = parent.to_owned();
                        p.refresh();
                    }
                }
                KeyCode::Enter => {
                    if let Some(path) = p.entries.get(p.selected).cloned() {
                        if path.is_dir() {
                            p.dir = path;
                            p.refresh();
                        } else {
                            self.picker = None;
                            self.send_file(&path);
                        }
                    }
                }
                _ => {}
            }
            return;
        }
        match key.code {
            KeyCode::Char('f') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.picker = Some(Picker::new(self.home.clone()));
            }
            KeyCode::F(2) => self.show_console = !self.show_console,
            KeyCode::F(4) => self.latest_image(),
            KeyCode::F(5) => {
                self.refresh_list();
                self.refresh_history();
            }
            KeyCode::F(7) => {
                self.auto_images = !self.auto_images;
                self.log(if self.auto_images {
                    "Automatic image downloads/previews ON (20 MB limit)"
                } else {
                    "Automatic image downloads/previews OFF"
                });
            }
            KeyCode::F(6) => {
                if let Some(link) = self
                    .console
                    .iter()
                    .rev()
                    .find_map(|s| s.strip_prefix("Invitation: "))
                {
                    let result = copy_clipboard(link);
                    self.log(if result.is_ok() {
                        "Invitation copied to clipboard"
                    } else {
                        "Clipboard unavailable; use official CLI to copy invitation"
                    });
                }
            }
            KeyCode::Up => self.choose(-1),
            KeyCode::Down => self.choose(1),
            KeyCode::PageUp => self.scroll = self.scroll.saturating_add(5),
            KeyCode::PageDown => self.scroll = self.scroll.saturating_sub(5),
            KeyCode::Enter => self.submit(),
            KeyCode::Backspace => {
                self.input.pop();
            }
            KeyCode::Esc => {
                self.input.clear();
            }
            KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.input.clear()
            }
            KeyCode::Tab => {
                if let Some(s) = self.input.strip_prefix("/file ") {
                    let (p, n) = model::complete_path(s, &self.home);
                    self.input = format!("/file {p}");
                    self.status = format!("{n} matching paths; Ctrl+F opens file picker");
                }
            }
            KeyCode::Char(c)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
                    && !c.is_control() =>
            {
                if self.input.len() < 32768 {
                    self.input.push(c);
                }
            }
            _ => {}
        }
    }
}
fn copy_clipboard(s: &str) -> Result<()> {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let mut c = Command::new("wl-copy").stdin(Stdio::piped()).spawn()?;
    c.stdin
        .take()
        .context("clipboard stdin missing")?
        .write_all(s.as_bytes())?;
    if !c.wait()?.success() {
        bail!("wl-copy failed")
    }
    Ok(())
}
fn find_link(v: &Value) -> Option<String> {
    match v {
        Value::Object(o) => {
            for key in [
                "connFullLink",
                "connShortLink",
                "connReqInvitation",
                "connectionRequest",
            ] {
                if let Some(s) = o.get(key).and_then(Value::as_str) {
                    if s.starts_with("simplex:") || s.starts_with("https://") {
                        return Some(one_line(s));
                    }
                }
            }
            o.values().find_map(find_link)
        }
        Value::Array(a) => a.iter().find_map(find_link),
        _ => None,
    }
}
fn draw(f: &mut Frame, a: &App) {
    let outer = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Min(4),
            Constraint::Length(3),
            Constraint::Length(2),
        ])
        .split(f.area());
    f.render_widget(
        Paragraph::new(format!(
            " CECHSMEJD / {}    auto-images: {}",
            if a.demo {
                "DEMO"
            } else if a.backend.is_some() {
                "LOCAL API"
            } else {
                "OFFLINE"
            },
            if a.auto_images { "ON" } else { "OFF" }
        ))
        .style(
            Style::default()
                .fg(Color::Green)
                .add_modifier(Modifier::BOLD),
        ),
        outer[0],
    );
    let panes = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(27), Constraint::Percentage(73)])
        .split(outer[1]);
    let chats: Vec<_> = a
        .chats
        .iter()
        .map(|c| {
            ListItem::new(format!(
                "{}{}",
                c.name,
                if c.unread > 0 {
                    format!(" ({})", c.unread)
                } else {
                    String::new()
                }
            ))
        })
        .collect();
    let mut state = ListState::default();
    if !a.chats.is_empty() {
        state.select(Some(a.selected));
    }
    f.render_stateful_widget(
        List::new(chats)
            .block(Block::default().borders(Borders::ALL).title("Chats ↑↓"))
            .highlight_style(Style::default().fg(Color::Black).bg(Color::Green))
            .highlight_symbol("> "),
        panes[0],
        &mut state,
    );
    let title = a.active().map(|c| c.name.as_str()).unwrap_or("No chat");
    let block = Block::default()
        .borders(Borders::ALL)
        .title(if a.show_console {
            "Activity / invitations"
        } else {
            title
        });
    let mut lines: Vec<Line> = vec![];
    if a.show_console {
        lines.extend(a.console.iter().map(|s| Line::from(s.as_str())));
    } else if let Some(items) = a.active().and_then(|c| a.history.get(&c.id)) {
        for i in items {
            lines.push(Line::from(vec![
                Span::styled(
                    format!("{} {}: ", i.time, i.who),
                    Style::default().fg(if i.sent { Color::Green } else { Color::Cyan }),
                ),
                Span::raw(&i.message),
            ]));
            if let Some(Attachment {
                id,
                name,
                size,
                status,
                ..
            }) = &i.file
            {
                lines.push(Line::styled(
                    format!("    [file {id}] {name} · {size} B · {status}"),
                    Style::default().fg(Color::Yellow),
                ));
            }
        }
    }
    let inner = block.inner(panes[1]);
    let w = inner.width.max(1) as usize;
    let height: usize = lines
        .iter()
        .map(|l| {
            let s = l
                .spans
                .iter()
                .map(|x| x.content.as_ref())
                .collect::<String>();
            s.split('\n')
                .map(|s| (UnicodeWidthStr::width(s).max(1) + w - 1) / w)
                .sum::<usize>()
        })
        .sum();
    let scroll = height
        .saturating_sub(inner.height as usize)
        .saturating_sub(a.scroll as usize)
        .min(u16::MAX as usize) as u16;
    f.render_widget(
        Paragraph::new(lines)
            .block(block)
            .wrap(Wrap { trim: false })
            .scroll((scroll, 0)),
        panes[1],
    );
    let width = outer[2].width.saturating_sub(3) as usize;
    let input = if a.input.chars().count() > width {
        a.input
            .chars()
            .rev()
            .take(width)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect()
    } else {
        a.input.clone()
    };
    f.render_widget(
        Paragraph::new(format!("{input}▌")).block(
            Block::default()
                .borders(Borders::ALL)
                .title("Message / command"),
        ),
        outer[2],
    );
    f.render_widget(Paragraph::new(format!("{}\nCtrl+F files | Tab complete | F2 log | F4 image | F5 refresh | F6 copy invite | F7 auto | Ctrl+Q quit",a.status)).style(Style::default().fg(Color::Gray)),outer[3]);
    if let Some(p) = &a.picker {
        let area = f.area();
        let popup = ratatui::layout::Rect::new(
            area.x + area.width / 10,
            area.y + area.height / 10,
            area.width * 8 / 10,
            area.height * 8 / 10,
        );
        f.render_widget(ratatui::widgets::Clear, popup);
        let list: Vec<_> = p
            .entries
            .iter()
            .map(|path| {
                ListItem::new(format!(
                    "{}{}",
                    if path.is_dir() { "[DIR] " } else { "      " },
                    one_line(&path.file_name().unwrap_or_default().to_string_lossy())
                ))
            })
            .collect();
        let mut state = ListState::default();
        if !p.entries.is_empty() {
            state.select(Some(p.selected));
        }
        f.render_stateful_widget(
            List::new(list)
                .block(Block::default().borders(Borders::ALL).title(format!(
                    "{} | Enter select, Backspace up, Esc close",
                    one_line(&p.dir.to_string_lossy())
                )))
                .highlight_style(Style::default().bg(Color::Green).fg(Color::Black)),
            popup,
            &mut state,
        );
    }
}
struct Restore;
impl Drop for Restore {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let _ = execute!(
            io::stdout(),
            DisableBracketedPaste,
            LeaveAlternateScreen,
            crossterm::cursor::Show
        );
    }
}
fn main() -> Result<()> {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--viewer") {
        return preview::worker(Path::new(args.get(1).context("Missing viewer directory")?));
    }
    let home = PathBuf::from(env::var_os("HOME").context("HOME not set")?);
    let mut root = home.join(".local/share/cechsmejd-tui/files");
    let mut port = 5225u16;
    let mut demo = false;
    let mut auto = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--demo" => demo = true,
            "--auto-images" => auto = true,
            "--port" => {
                i += 1;
                port = args.get(i).context("Missing port")?.parse()?;
            }
            "--files" => {
                i += 1;
                root = PathBuf::from(args.get(i).context("Missing directory")?);
            }
            "--help" => {
                println!("cechsmejd-tui [--demo] [--auto-images] [--port 5225] [--files DIR]");
                return Ok(());
            }
            s => bail!("Unknown argument {s}"),
        }
        i += 1;
    }
    if !demo {
        fs::create_dir_all(&root)?;
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700))?;
        root = root.canonicalize()?;
    }
    let backend = if demo {
        None
    } else {
        Some(Backend::connect(port)?)
    };
    let mut app = App::new(backend, root, home, demo, auto)?;
    enable_raw_mode()?;
    let _restore = Restore;
    execute!(io::stdout(), EnterAlternateScreen, EnableBracketedPaste)?;
    let mut terminal = Terminal::new(CrosstermBackend::new(io::stdout()))?;
    while !app.quit {
        app.tick();
        terminal.draw(|f| draw(f, &app))?;
        if event::poll(Duration::from_millis(50))? {
            match event::read()? {
                Event::Key(k) => app.key(k),
                Event::Paste(s) => {
                    if app.picker.is_none() {
                        let safe = s.replace('\r', " ").replace('\n', " ");
                        app.input.push_str(
                            &one_line(&safe)
                                .chars()
                                .take(32768usize.saturating_sub(app.input.len()))
                                .collect::<String>(),
                        );
                    }
                }
                _ => {}
            }
        }
    }
    Ok(())
}
