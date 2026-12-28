//! Application state and logic: talks to the backend through `api`, never draws.
use crate::{
    api::{self, Backend},
    inline::Inline,
    input::{LineEditor, Picker},
    model::{
        self, clean, describe_error, error_hint, one_line, redact, text, Attachment, Chat,
        ChatKind, Delivery, Item,
    },
    preview::Preview,
};
use anyhow::{bail, Context, Result};
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use serde_json::Value;
use std::{
    cell::Cell,
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const HISTORY: u32 = 200;
const RECONNECT_EVERY: Duration = Duration::from_secs(3);
const LIST_EVERY: Duration = Duration::from_secs(30);
const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);

pub struct Options {
    pub port: u16,
    /// Must be the same directory the backend uses as --files-folder.
    pub files: PathBuf,
    pub home: PathBuf,
    pub cwd: PathBuf,
    pub auto_images: bool,
    pub auto_limit: u64,
    /// Program (and arguments) that shows images; `None` means a separate Kitty window.
    pub image_viewer: Option<Vec<String>>,
    pub demo: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Request {
    User,
    Servers,
    List,
    History(String),
    Send,
    Command,
    Receive(i64),
    Cancel(i64),
    Read,
    Operators,
    OperatorsOff,
}

pub struct App {
    pub opts: Options,
    backend: Option<Backend>,
    last_connect: Instant,
    connect_error: Option<String>,
    pub user: Option<(i64, String)>,
    pub chats: Vec<Chat>,
    pub selected: usize,
    /// First visible row of the sidebar, kept between frames by the renderer.
    pub sidebar_offset: Cell<usize>,
    pub history: HashMap<String, Vec<Item>>,
    pub input: LineEditor,
    pub status: String,
    pub log: Vec<String>,
    pub show_log: bool,
    /// Lines scrolled up from the bottom of the chat view.
    pub scroll: usize,
    /// Largest useful `scroll`, updated by the renderer.
    pub max_scroll: Cell<usize>,
    pending: HashMap<String, (Request, Instant)>,
    last_list: Instant,
    /// Set when the profile's server configuration is unsafe or incomplete.
    pub server_warning: Option<String>,
    pub auto_images: bool,
    accepted: HashSet<i64>,
    previewed: HashSet<i64>,
    preview: Preview,
    /// The picture pane (--inline-images). `None`: previews open in a separate window.
    pub inline: Option<Inline>,
    pub picker: Option<Picker>,
    pub last_invite: Option<String>,
    pub quit: bool,
}

impl App {
    pub fn new(opts: Options) -> Result<Self> {
        let long_ago = Instant::now() - Duration::from_secs(3600);
        let preview = Preview::new(opts.image_viewer.clone())?;
        let mut a = Self {
            auto_images: opts.auto_images,
            opts,
            backend: None,
            last_connect: long_ago,
            connect_error: None,
            user: None,
            chats: vec![],
            selected: 0,
            sidebar_offset: Cell::new(0),
            history: HashMap::new(),
            input: LineEditor::default(),
            status: String::new(),
            log: vec![],
            show_log: false,
            scroll: 0,
            max_scroll: Cell::new(0),
            pending: HashMap::new(),
            last_list: long_ago,
            server_warning: None,
            accepted: HashSet::new(),
            previewed: HashSet::new(),
            preview,
            inline: None,
            picker: None,
            last_invite: None,
            quit: false,
        };
        if a.opts.demo {
            crate::demo::populate(&mut a);
        } else {
            a.connect();
        }
        Ok(a)
    }

    /// For --inline-images. Call once, after entering the alternate screen and before the
    /// first key is read.
    pub fn enable_picture_pane(&mut self) {
        let window = "previews open in a separate window";
        match Inline::detect() {
            Ok(Some(pane)) => self.inline = Some(pane),
            Ok(None) => self.note(&format!("This terminal cannot draw images; {window}")),
            Err(e) => self.note(&format!("Picture pane unavailable ({e:#}); {window}")),
        }
    }

    /// Shows an image: in the picture pane if there is one, otherwise in a separate window.
    fn show_image(&mut self, path: &Path) {
        let result = match self.inline.as_mut() {
            Some(pane) => pane.show(path),
            None => self.preview.show(path),
        };
        if let Err(e) = result {
            self.note(&format!("Preview failed: {e:#}"));
        }
    }

    pub fn connected(&self) -> bool {
        self.backend.is_some()
    }

    pub fn active(&self) -> Option<&Chat> {
        self.chats.get(self.selected)
    }

    /// Status line + activity log (F2). Everything shown here is already sanitized.
    pub fn note(&mut self, s: &str) {
        self.status = one_line(s);
        let time = chrono::Local::now().format("%H:%M:%S");
        self.log.push(format!("{time} {}", clean(s)));
        if self.log.len() > 500 {
            self.log.remove(0);
        }
    }

    fn error(&mut self, what: &str, detail: &str) {
        match error_hint(detail) {
            Some(hint) => self.note(&format!("{what}: {detail}. Hint: {hint}")),
            None => self.note(&format!("{what}: {detail}")),
        }
    }

    // ----- Connection -----

    fn connect(&mut self) {
        self.last_connect = Instant::now();
        match Backend::connect(self.opts.port) {
            Ok(b) => {
                self.backend = Some(b);
                self.pending.clear();
                self.connect_error = None;
                self.note(&format!(
                    "Connected to local backend on 127.0.0.1:{}",
                    self.opts.port
                ));
                self.request("/user", Request::User);
            }
            Err(e) => {
                let msg = format!("{e:#}");
                if self.connect_error.as_deref() != Some(msg.as_str()) {
                    self.note(&format!("{msg}. Start it with ./backend.sh run; retrying…"));
                    self.connect_error = Some(msg);
                }
            }
        }
    }

    fn disconnect(&mut self, why: &str) {
        self.backend = None;
        self.pending.clear();
        self.last_connect = Instant::now();
        self.connect_error = Some(format!("connection lost: {why}"));
        self.note(&format!("Backend connection lost ({why}); reconnecting…"));
    }

    fn request(&mut self, cmd: &str, kind: Request) -> bool {
        if self.opts.demo {
            return false;
        }
        let Some(b) = self.backend.as_mut() else {
            self.note("Not connected to the backend");
            return false;
        };
        match b.send(cmd) {
            Ok(id) => {
                self.pending.insert(id, (kind, Instant::now()));
                true
            }
            Err(e) => {
                self.disconnect(&e.to_string());
                false
            }
        }
    }

    fn outstanding(&self, kind: &Request) -> bool {
        self.pending.values().any(|(r, _)| r == kind)
    }

    pub fn refresh_list(&mut self) {
        if let Some(uid) = self.user.as_ref().map(|u| u.0) {
            if !self.outstanding(&Request::List) {
                self.last_list = Instant::now();
                self.request(&api::list_chats(uid), Request::List);
            }
        }
    }

    pub fn refresh_history(&mut self) {
        if let Some(chat) = self.active().map(|c| c.id.clone()) {
            let r = Request::History(chat.clone());
            if !self.outstanding(&r) {
                self.request(&api::get_chat(&chat, HISTORY), r);
            }
        }
    }

    /// Called from the main loop roughly every 50 ms.
    pub fn tick(&mut self) {
        if let Some(e) = self.inline.as_mut().and_then(Inline::tick) {
            self.note(&format!("Preview failed: {e}"));
        }
        if self.opts.demo {
            return;
        }
        if self.backend.is_none() {
            if self.last_connect.elapsed() >= RECONNECT_EVERY {
                self.connect();
            }
            return;
        }
        let mut expired = vec![];
        self.pending.retain(|_, (r, t)| {
            let keep = t.elapsed() < COMMAND_TIMEOUT;
            if !keep {
                expired.push(r.clone());
            }
            keep
        });
        for r in expired {
            if let Request::Receive(id) = r {
                self.accepted.remove(&id);
            }
            self.note(&format!(
                "No response from backend to {r:?}; press F5 to refresh"
            ));
        }
        for _ in 0..50 {
            let Some(b) = self.backend.as_mut() else {
                break;
            };
            match b.read() {
                Ok(Some(v)) => self.handle(v),
                Ok(None) => break,
                Err(e) => {
                    self.disconnect(&e.to_string());
                    break;
                }
            }
        }
        if self.last_list.elapsed() > LIST_EVERY {
            self.refresh_list();
        }
    }

    // ----- Backend responses and events -----

    pub(crate) fn handle(&mut self, envelope: Value) {
        let request = envelope["corrId"]
            .as_str()
            .and_then(|id| self.pending.remove(id))
            .map(|(r, _)| r);
        let resp = &envelope["resp"];
        let tag = text(resp, "type");
        // One database can hold several profiles; only show the active one.
        if let (Some(active), Some(other)) = (
            self.user.as_ref().map(|u| u.0),
            resp["user"]["userId"].as_i64(),
        ) {
            if active != other && tag != "activeUser" {
                return;
            }
        }
        // Any chat items carried by this message update the history (new messages,
        // delivery statuses, file progress/completion, edits).
        if tag != "apiChat" {
            let mut items: Vec<&Value> = vec![];
            for key in ["chatItem", "chatItem_"] {
                if resp[key].is_object() {
                    items.push(&resp[key]);
                }
            }
            if let Some(list) = resp["chatItems"].as_array() {
                items.extend(list);
            }
            for a in items {
                self.update_item(a, tag);
            }
        }
        match tag {
            "activeUser" => {
                let uid = resp["user"]["userId"].as_i64();
                let name = one_line(text(&resp["user"], "localDisplayName"));
                match uid {
                    Some(uid) => {
                        self.user = Some((uid, name.clone()));
                        self.note(&format!("Profile: {name}"));
                        self.check_servers_again();
                        self.refresh_list();
                    }
                    None => self.note("No active profile. Run ./backend.sh init first."),
                }
            }
            "userServers" if request == Some(Request::Servers) => self.check_servers(resp),
            "serverOperatorConditions" if request == Some(Request::Operators) => {
                // Turn off every enabled preset operator (official CLI command /operators ID:off).
                let enabled: Vec<String> = resp["conditions"]["serverOperators"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|o| o["enabled"].as_bool() == Some(true))
                    .filter_map(|o| o["operatorId"].as_i64())
                    .map(|id| format!("{id}:off"))
                    .collect();
                if enabled.is_empty() {
                    self.note("No preset operators are enabled");
                    self.check_servers_again();
                } else {
                    let cmd = format!("/operators {}", enabled.join(","));
                    self.request(&cmd, Request::OperatorsOff);
                }
            }
            "serverOperatorConditions" if request == Some(Request::OperatorsOff) => {
                self.note("Preset servers disabled");
                self.check_servers_again();
            }
            "apiChats" => {
                let prev = self.active().map(|c| c.id.clone());
                if let Some(list) = resp["chats"].as_array() {
                    let mut chats: Vec<Chat> = list
                        .iter()
                        .filter_map(|c| {
                            Chat::parse(
                                &c["chatInfo"],
                                c["chatStats"]["unreadCount"].as_u64().unwrap_or(0),
                            )
                        })
                        .collect();
                    // Contacts first, then groups; backend order (most recent first) within.
                    chats.sort_by_key(|c| c.kind == ChatKind::Group);
                    self.chats = chats;
                }
                self.selected = prev
                    .as_ref()
                    .and_then(|id| self.chats.iter().position(|c| &c.id == id))
                    .unwrap_or(0);
                if prev != self.active().map(|c| c.id.clone()) || prev.is_none() {
                    self.scroll = 0;
                    self.refresh_history();
                }
                if self.chats.is_empty() {
                    self.note("No chats yet. Type /connect to create an invitation link.");
                }
            }
            "apiChat" => {
                let c = &resp["chat"];
                if let Some(chat) = Chat::parse(&c["chatInfo"], 0) {
                    let items: Vec<Item> = c["chatItems"]
                        .as_array()
                        .map(|a| {
                            a.iter()
                                .filter_map(|x| Item::parse(x, &chat.name))
                                .collect()
                        })
                        .unwrap_or_default();
                    self.history.insert(chat.id, items);
                    self.mark_read();
                }
            }
            "newChatItems" => {
                if request == Some(Request::Send) {
                    self.status = "Queued for delivery".into();
                }
                self.mark_read();
                self.refresh_list();
            }
            "itemsReadForChat" => self.refresh_list(),
            "rcvFileAccepted" => {
                if let Some(Request::Receive(id)) = request {
                    self.note(&format!("Downloading file {id}…"));
                }
            }
            "rcvFileAcceptedSndCancelled" => self.note("The sender cancelled this file"),
            "rcvFileCancelled" | "sndFileCancelled" => {
                let id = match request {
                    Some(Request::Cancel(id)) => format!(" {id}"),
                    _ => String::new(),
                };
                self.note(&format!("File transfer{id} cancelled"));
            }
            "sndFileCompleteXFTP" => {
                let name = file_name(resp);
                self.note(&format!("Upload complete: {name}"));
            }
            "rcvFileError" => {
                let d = describe_error(&resp["agentError"]);
                let name = file_name(resp);
                self.error(&format!("Download of {name} failed"), &d);
            }
            "rcvFileWarning" => {
                let d = describe_error(&resp["agentError"]);
                self.error("Download problem (backend keeps retrying)", &d);
            }
            "sndFileError" | "sndFileWarning" => {
                let d = redact(text(resp, "errorMessage"));
                let name = file_name(resp);
                let what = if tag == "sndFileError" {
                    "failed"
                } else {
                    "has a problem"
                };
                self.error(&format!("Upload of {name} {what}"), &d);
            }
            "chatError" => {
                let d = describe_error(&resp["chatError"]);
                self.error("Backend error", &d);
                if d.contains("cross-device") {
                    self.refresh_history();
                }
            }
            "chatErrors" => {
                let n = resp["chatErrors"].as_array().map_or(0, Vec::len);
                let d = describe_error(&resp["chatErrors"][0]);
                self.error(&format!("Backend reported {n} errors, first"), &d);
            }
            "messageError" => {
                let d = redact(text(resp, "errorMessage"));
                self.note(&format!(
                    "Message error ({}): {d}",
                    one_line(text(resp, "severity"))
                ));
            }
            "chatCmdError" => {
                if let Some(Request::Receive(id)) = &request {
                    self.accepted.remove(id);
                }
                let d = describe_error(&resp["chatError"]);
                let what = match &request {
                    Some(Request::Send) => "Message not sent".to_owned(),
                    Some(Request::Receive(id)) => format!("Cannot download file {id}"),
                    Some(Request::Cancel(id)) => format!("Cannot cancel file {id}"),
                    Some(r) => format!("Command failed ({r:?})"),
                    None => "Command failed".to_owned(),
                };
                self.error(&what, &d);
            }
            // "invitation" (the answer to /connect) has no branch: the `_` arm finds its link.
            "sentConfirmation" | "sentInvitation" => {
                self.note("Connection request sent; waiting for the other side to come online")
            }
            "contactAlreadyExists" => self.note("You are already connected to this contact"),
            "contactConnected" => {
                let name = one_line(text(&resp["contact"], "localDisplayName"));
                self.note(&format!("Connected with {name}"));
                self.refresh_list();
            }
            "receivedContactRequest" => {
                let name = one_line(text(&resp["contactRequest"], "localDisplayName"));
                self.note(&format!("Contact request from {name}: /accept @{name}"));
                self.refresh_list();
            }
            "receivedGroupInvitation" => {
                let g = one_line(text(&resp["groupInfo"], "localDisplayName"));
                self.note(&format!("Invited to group #{g}: type /join #{g}"));
                self.refresh_list();
            }
            "groupMembers" => {
                let members: Vec<String> = resp["group"]["members"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|m| {
                        format!(
                            "{} ({}, {})",
                            one_line(text(m, "localDisplayName")),
                            one_line(text(m, "memberRole")),
                            one_line(text(m, "memberStatus"))
                        )
                    })
                    .collect();
                self.note(&format!("Members: {}", members.join(", ")));
                self.show_log = true;
            }
            "chatItemsDeleted" | "groupChatItemsDeleted" => self.refresh_history(),
            "contactUpdated"
            | "groupUpdated"
            | "contactDeletedByContact"
            | "groupCreated"
            | "sentGroupInvitation"
            | "userAcceptedGroupSent"
            | "userJoinedGroup"
            | "joinedGroupMember"
            | "connectedToGroupMember"
            | "leftMember"
            | "deletedMember"
            | "deletedMemberUser"
            | "groupDeleted"
            | "contactConnecting"
            | "acceptingContactRequest"
            | "leftMemberUser" => {
                self.refresh_list();
                if request == Some(Request::Command) {
                    self.note(&format!("Done: {}", one_line(tag)));
                }
            }
            _ => {
                if request == Some(Request::Command) {
                    // Never dump backend JSON: it can contain keys and server passwords.
                    match find_link(resp) {
                        Some(link) => {
                            self.note(&format!("Link (F6 copies it): {link}"));
                            self.last_invite = Some(link);
                            self.show_log = true;
                        }
                        None => self.note(&format!("Backend: {}", one_line(tag))),
                    }
                    self.refresh_list();
                }
            }
        }
    }

    /// Warn loudly if the profile could use preset public servers, or lacks servers.
    fn check_servers(&mut self, resp: &Value) {
        let (mut public, mut smp, mut xftp) = (vec![], 0, 0);
        for group in resp["userServers"].as_array().into_iter().flatten() {
            let enabled = |key: &str| {
                group[key]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|s| s["enabled"].as_bool() == Some(true) && s["deleted"] != true)
                    .count()
            };
            let op = &group["operator"];
            if op.is_null() {
                smp += enabled("smpServers");
                xftp += enabled("xftpServers");
            } else if op["enabled"].as_bool() == Some(true) {
                public.push(one_line(text(op, "tradeName")));
            }
        }
        self.server_warning = if !public.is_empty() {
            Some(format!(
                "Preset servers of {} are ENABLED for this profile. Type /presets off to use only your own.",
                public.join(", ")
            ))
        } else if smp == 0 {
            Some("No SMP server configured for this profile. See README.".into())
        } else if xftp == 0 {
            Some("No XFTP server configured: file transfers will fail. See README.".into())
        } else {
            None
        };
        match self.server_warning.clone() {
            Some(w) => self.note(&format!("WARNING: {w}")),
            None => self.note(&format!(
                "Servers: {smp} SMP, {xftp} XFTP (your own only, presets disabled)"
            )),
        }
    }

    fn update_item(&mut self, a: &Value, tag: &str) {
        let Some(chat) = Chat::parse(&a["chatInfo"], 0) else {
            return;
        };
        let Some(item) = Item::parse(&a["chatItem"], &chat.name) else {
            return;
        };
        if !item.sent {
            if let Some(f) = &item.file {
                self.auto_file(&chat, f, tag);
            }
        }
        if item.sent && item.delivery == Delivery::Failed && tag == "chatItemsStatusesUpdated" {
            self.note(&format!(
                "Message to {} could not be delivered",
                chat.title()
            ));
        }
        let items = self.history.entry(chat.id).or_default();
        match items.iter_mut().find(|i| i.id == item.id) {
            Some(old) => *old = item,
            None => {
                items.push(item);
                items.sort_by_key(|i| i.id);
                if items.len() > HISTORY as usize + 100 {
                    items.remove(0);
                }
            }
        }
    }

    /// Automatic image download and preview, driven by real backend events only.
    fn auto_file(&mut self, chat: &Chat, f: &Attachment, tag: &str) {
        let small_image = f.image() && f.size <= self.opts.auto_limit;
        if self.auto_images
            && small_image
            && f.status == "rcvInvitation"
            && matches!(tag, "newChatItems" | "rcvFileDescrReady")
            && !self.accepted.contains(&f.id)
        {
            self.note(&format!(
                "Auto-downloading image {} from {}",
                f.name,
                chat.title()
            ));
            self.receive(f.id);
        }
        if f.status == "rcvComplete" && tag == "rcvFileComplete" {
            match f.complete_path(&self.opts.files) {
                Some(p) => {
                    self.note(&format!("Downloaded: {}", one_line(&p.to_string_lossy())));
                    if self.auto_images && small_image && self.previewed.insert(f.id) {
                        self.show_image(&p);
                    }
                }
                None => self.note(&format!(
                    "Downloaded {}, but it is not inside {} (does --files match the backend's --files-folder?)",
                    f.name,
                    self.opts.files.display()
                )),
            }
        }
    }

    /// Report unread messages of the open chat as read, and mark them read in our copy
    /// right away so they are not reported again before the history is reloaded.
    fn mark_read(&mut self) {
        let Some(chat) = self.active().map(|c| c.id.clone()) else {
            return;
        };
        if self.show_log {
            return;
        }
        let ids: Vec<i64> = self
            .history
            .get_mut(&chat)
            .into_iter()
            .flatten()
            .filter(|i| i.unread)
            .map(|i| {
                i.unread = false;
                i.id
            })
            .collect();
        if !ids.is_empty() {
            self.request(&api::read_items(&chat, &ids), Request::Read);
        }
    }

    // ----- User actions -----

    fn receive(&mut self, id: i64) {
        if self.opts.demo {
            self.note("Demo: no files are downloaded");
            return;
        }
        if self.accepted.insert(id) {
            self.request(&api::receive_file(id), Request::Receive(id));
        } else {
            self.note(&format!("File {id} was already requested"));
        }
    }

    fn find_file(&self, id: i64) -> Option<Attachment> {
        self.history
            .values()
            .flatten()
            .filter_map(|i| i.file.as_ref())
            .find(|f| f.id == id)
            .cloned()
    }

    /// /open ID: preview images; for other files show the path (never execute or open them).
    fn open(&mut self, id: i64) {
        let Some(f) = self.find_file(id) else {
            self.note(&format!("File {id} is not in the loaded history"));
            return;
        };
        let path = f.complete_path(&self.opts.files).or_else(|| {
            // Our own uploads: absolute path of the original file.
            f.source.clone().filter(|p| p.is_absolute() && p.is_file())
        });
        match path {
            Some(p) if f.image() => self.show_image(&p),
            Some(p) => {
                let shown = one_line(&p.to_string_lossy());
                let copied = copy_clipboard(&shown).is_ok();
                self.note(&format!(
                    "File is at {shown}{}",
                    if copied { " (path copied)" } else { "" }
                ));
            }
            None => self.note(&format!("File {id} is not downloaded ({})", f.label())),
        }
    }

    fn send_file(&mut self, path: PathBuf) {
        let Some(chat) = self.active().cloned() else {
            self.note("Select a chat first");
            return;
        };
        if !chat.ready {
            self.note(&format!(
                "Cannot send to {}: {}",
                chat.title(),
                chat.note.unwrap_or("")
            ));
            return;
        }
        match model::validate_upload(&path) {
            Ok(p) => {
                let name = one_line(&path.file_name().unwrap_or_default().to_string_lossy());
                if self.opts.demo {
                    self.note(&format!("Demo: would send {p}"));
                    if model::is_image(&path) {
                        self.show_image(&path);
                    }
                } else if self.request(&api::send_message(&chat.id, "", Some(&p)), Request::Send) {
                    self.note(&format!("Sending {name} to {}…", chat.title()));
                    self.scroll = 0;
                }
            }
            Err(e) => self.note(&e),
        }
    }

    fn send_text(&mut self, msg: &str) -> bool {
        let Some(chat) = self.active().cloned() else {
            self.note("Select a chat first");
            return false;
        };
        if !chat.ready {
            self.note(&format!(
                "Cannot send to {}: {}. (Sending would start a new connection.)",
                chat.title(),
                chat.note.unwrap_or("")
            ));
            return false;
        }
        self.scroll = 0;
        if self.opts.demo {
            crate::demo::echo(self, &chat.id, msg);
            return true;
        }
        self.request(&api::send_message(&chat.id, msg, None), Request::Send)
    }

    fn submit(&mut self) {
        let input = self.input.take();
        let s = input.trim();
        if s.is_empty() {
            return;
        }
        let (cmd, arg) = s.split_once(' ').map_or((s, ""), |(c, a)| (c, a.trim()));
        let id_arg = || arg.parse::<i64>().ok().filter(|id| *id > 0);
        match cmd {
            _ if s.starts_with("//") => {
                // "//text" sends a message starting with "/".
                if !self.send_text(&s[1..]) {
                    self.input.set(input);
                }
            }
            "/file" | "/f" if !arg.is_empty() => {
                let p = model::expand_path(arg, &self.opts.home, &self.opts.cwd);
                self.send_file(p);
            }
            "/receive" | "/r" => match id_arg() {
                Some(id) => self.receive(id),
                None => self.note("Usage: /receive FILE_ID"),
            },
            "/cancel" => match id_arg() {
                Some(id) => {
                    self.request(&api::cancel_file(id), Request::Cancel(id));
                }
                None => self.note("Usage: /cancel FILE_ID"),
            },
            "/open" | "/o" => match id_arg() {
                Some(id) => self.open(id),
                None => self.note("Usage: /open FILE_ID"),
            },
            "/presets" if arg == "off" => {
                if self.request("/_operators", Request::Operators) {
                    self.note("Disabling preset servers…");
                }
            }
            "/servers" => self.check_servers_again(),
            "/auto" => {
                self.auto_images = match arg {
                    "on" => true,
                    "off" => false,
                    _ => !self.auto_images,
                };
                self.note_auto();
            }
            "/demo-image" if self.opts.demo => {
                let p = model::expand_path(arg, &self.opts.home, &self.opts.cwd);
                self.show_image(&p);
            }
            "/quit" | "/q" => self.quit = true,
            "/help" | "/h" | "/?" => self.show_help(),
            // Selected official CLI commands are passed through unchanged; the backend parses
            // them (contact/group management stays in the official implementation).
            "/connect" | "/c" | "/group" | "/g" | "/add" | "/a" | "/join" | "/j" | "/leave"
            | "/l" | "/members" | "/ms" | "/address" | "/ad" | "/accept" | "/ac"
                if !arg.starts_with("remote") =>
            {
                if self.opts.demo {
                    self.note("Demo: backend commands are disabled");
                } else if self.request(s, Request::Command) {
                    self.note(&format!("Sent command: {cmd}"));
                }
            }
            _ if s.starts_with('/') => {
                self.note("Unknown command (see /help). To send text starting with /, type //");
                self.input.set(input);
            }
            _ => {
                if !self.send_text(s) {
                    self.input.set(input); // keep the text so it is not lost
                }
            }
        }
    }

    fn check_servers_again(&mut self) {
        if let Some(uid) = self.user.as_ref().map(|u| u.0) {
            self.request(&api::get_servers(uid), Request::Servers);
        }
    }

    fn show_help(&mut self) {
        self.log.extend(HELP.iter().map(|line| (*line).to_owned()));
        self.show_log = true;
    }

    fn note_auto(&mut self) {
        let mb = self.opts.auto_limit / 1_000_000;
        self.note(&if self.auto_images {
            format!("Automatic image download + preview ON (images up to {mb} MB)")
        } else {
            "Automatic image download + preview OFF".to_owned()
        });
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
                    .find_map(|f| f.complete_path(&self.opts.files))
            });
        match path {
            Some(p) => self.show_image(&p),
            None => self.note("No downloaded image in this chat (use /receive ID first)"),
        }
    }

    fn choose(&mut self, delta: isize) {
        if self.chats.is_empty() {
            return;
        }
        let max = self.chats.len() as isize - 1;
        let next = (self.selected as isize + delta).clamp(0, max) as usize;
        if next != self.selected {
            self.selected = next;
            self.scroll = 0;
            self.show_log = false;
            self.refresh_history();
            self.mark_read();
        }
    }

    fn complete(&mut self) {
        let text = self.input.as_str().to_owned();
        let Some((cmd, arg)) = text.split_once(' ') else {
            return;
        };
        if !matches!(cmd, "/file" | "/f") {
            return;
        }
        let (completed, names) = model::tab_complete(arg, &self.opts.home, &self.opts.cwd);
        self.input.set(format!("{cmd} {completed}"));
        self.status = match names.len() {
            0 => "No matching files (Ctrl+F opens the file picker)".into(),
            1 => String::new(),
            n => {
                let shown: Vec<&str> = names.iter().take(8).map(String::as_str).collect();
                let more = if n > 8 {
                    format!(" … (+{})", n - 8)
                } else {
                    String::new()
                };
                one_line(&format!("{n} matches: {}{more}", shown.join("  ")))
            }
        };
    }

    pub fn paste(&mut self, s: &str) {
        if self.picker.is_none() {
            self.input.insert_str(&s.replace(['\r', '\n'], " "));
        }
    }

    pub fn key(&mut self, key: KeyEvent) {
        if key.kind == KeyEventKind::Release {
            return;
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && matches!(key.code, KeyCode::Char('q') | KeyCode::Char('c')) {
            self.quit = true;
            return;
        }
        if self.picker.is_some() {
            self.picker_key(key);
            return;
        }
        match key.code {
            KeyCode::Char('f') if ctrl => {
                let start = self.opts.cwd.clone();
                self.picker = Some(Picker::new(start));
            }
            KeyCode::Char('u') if ctrl => self.input.clear(),
            KeyCode::Char('w') if ctrl => self.input.delete_word(),
            KeyCode::Char('a') if ctrl => self.input.home(),
            KeyCode::Char('e') if ctrl => self.input.end(),
            KeyCode::Char('n') if ctrl => self.choose(1),
            KeyCode::Char('p') if ctrl => self.choose(-1),
            KeyCode::F(1) => self.show_help(),
            KeyCode::F(2) => {
                self.show_log = !self.show_log;
                self.scroll = 0;
                self.mark_read();
            }
            KeyCode::F(4) => self.latest_image(),
            KeyCode::F(5) => {
                self.refresh_list();
                self.refresh_history();
                self.status = "Refreshing…".into();
            }
            KeyCode::F(6) => match self.last_invite.clone() {
                Some(link) => self.note(if copy_clipboard(&link).is_ok() {
                    "Link copied to clipboard"
                } else {
                    "Clipboard unavailable (wl-copy missing?); copy the link from the F2 log"
                }),
                None => self.note("No invitation link yet: type /connect"),
            },
            KeyCode::F(7) => {
                self.auto_images = !self.auto_images;
                self.note_auto();
            }
            KeyCode::Up => self.choose(-1),
            KeyCode::Down => self.choose(1),
            KeyCode::PageUp => {
                self.scroll = (self.scroll + 10).min(self.max_scroll.get());
            }
            KeyCode::PageDown => self.scroll = self.scroll.saturating_sub(10),
            KeyCode::End if ctrl => self.scroll = 0,
            KeyCode::Enter => self.submit(),
            KeyCode::Backspace => self.input.backspace(),
            KeyCode::Delete => self.input.delete(),
            KeyCode::Left => self.input.left(),
            KeyCode::Right => self.input.right(),
            KeyCode::Home => self.input.home(),
            KeyCode::End => self.input.end(),
            KeyCode::Esc => {
                let pane = self.inline.as_mut().filter(|p| p.open().is_some());
                if self.show_log {
                    self.show_log = false;
                } else if let Some(pane) = pane {
                    pane.close();
                } else {
                    self.input.clear();
                }
            }
            KeyCode::Tab => self.complete(),
            KeyCode::Char(c) if !ctrl && !key.modifiers.contains(KeyModifiers::ALT) => {
                self.input.insert(c)
            }
            _ => {}
        }
    }

    fn picker_key(&mut self, key: KeyEvent) {
        let Some(p) = self.picker.as_mut() else {
            return;
        };
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => self.picker = None,
            KeyCode::Up | KeyCode::Char('k') => p.move_by(-1),
            KeyCode::Down | KeyCode::Char('j') => p.move_by(1),
            KeyCode::PageUp => p.move_by(-15),
            KeyCode::PageDown => p.move_by(15),
            KeyCode::Home => p.selected = 0,
            KeyCode::End => p.selected = p.entries.len().saturating_sub(1),
            KeyCode::Backspace | KeyCode::Left | KeyCode::Char('h') => p.up(),
            KeyCode::Char('~') => p.enter(self.opts.home.clone()),
            KeyCode::Char('.') => p.toggle_hidden(),
            KeyCode::Enter | KeyCode::Right | KeyCode::Char('l') => {
                let Some(e) = p.entries.get(p.selected) else {
                    return;
                };
                let (path, is_dir) = (e.path.clone(), e.is_dir);
                if is_dir {
                    p.enter(path);
                } else if key.code == KeyCode::Enter {
                    self.picker = None;
                    self.send_file(path);
                }
            }
            _ => {}
        }
    }
}

const HELP: &[&str] = &[
    "── Help ─────────────────────────────────────────────",
    "Up/Down (or Ctrl+P/N)  switch chat      PgUp/PgDn  scroll history",
    "Enter  send             Ctrl+W  delete word   Ctrl+U  clear   Esc  clear / close panel",
    "Ctrl+F  file picker (Enter send, Backspace up, . hidden files, ~ home, Esc close)",
    "/file PATH  send a file (~, relative paths, spaces OK; Tab completes)",
    "/receive ID  download file   /cancel ID  cancel transfer   /open ID  preview image / show path",
    "/auto [on|off] or F7  automatic image download + preview    F4  preview latest image",
    "/connect  new invitation link (F6 copies)   /connect LINK  accept an invitation",
    "/accept @NAME  accept contact request   /group NAME  /add #GROUP @CONTACT  /join #GROUP",
    "/members #GROUP  /leave #GROUP  /address    //text  send text that starts with /",
    "/servers  check server configuration   /presets off  disable preset (public) SimpleX servers",
    "F2  activity log   F5  refresh   Ctrl+Q  quit",
];

/// File name from an event carrying `chatItem` or `chatItem_`.
fn file_name(resp: &Value) -> String {
    let ci = if resp["chatItem"].is_object() {
        &resp["chatItem"]
    } else {
        &resp["chatItem_"]
    };
    match ci["chatItem"]["file"]["fileName"].as_str() {
        Some(n) => one_line(n),
        None => "file".into(),
    }
}

fn copy_clipboard(s: &str) -> Result<()> {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let mut c = Command::new("wl-copy")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    c.stdin
        .take()
        .context("clipboard stdin missing")?
        .write_all(s.as_bytes())?;
    if !c.wait()?.success() {
        bail!("wl-copy failed")
    }
    Ok(())
}

/// Find a SimpleX link in a command response (e.g. /address) without exposing anything else.
fn find_link(v: &Value) -> Option<String> {
    match v {
        Value::Object(o) => {
            for key in ["connShortLink", "connFullLink"] {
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn app() -> App {
        let d = std::env::temp_dir();
        App::new(Options {
            port: 1,
            files: d.clone(),
            home: d.clone(),
            cwd: d,
            auto_images: false,
            auto_limit: 20_000_000,
            image_viewer: None,
            demo: true,
        })
        .unwrap()
    }

    fn rcv_item(chat_id: i64, item_id: i64, status: &str) -> Value {
        json!({"chatInfo":{"type":"direct","contact":{"contactId":chat_id,"localDisplayName":"bob","contactStatus":"active","activeConn":{}}},
               "chatItem":{"chatDir":{"type":"directRcv"},"content":{"type":"rcvMsgContent"},
                           "meta":{"itemId":item_id,"itemText":"hi","itemTs":"2026-12-01T22:15:00Z","itemStatus":{"type":"rcvNew"}},
                           "file":{"fileId":7,"fileName":"a.png","fileSize":10,"fileStatus":{"type":status}}}})
    }

    #[test]
    fn events_update_history_and_progress() {
        let mut a = app();
        a.history.clear();
        a.handle(
            json!({"resp":{"type":"newChatItems","chatItems":[rcv_item(3, 10, "rcvInvitation")]}}),
        );
        a.handle(json!({"resp":{"type":"rcvFileProgressXFTP","chatItem_":rcv_item(3, 10, "rcvTransfer"),"receivedSize":1,"totalSize":2}}));
        let items = &a.history["@3"];
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].file.as_ref().unwrap().status, "rcvTransfer");
    }

    #[test]
    fn errors_are_explained_and_redacted() {
        let mut a = app();
        a.handle(json!({"resp":{"type":"chatError","chatError":{"type":"error","errorType":{"type":"exception","message":"rename: unsupported operation (Invalid cross-device link)"}}}}));
        assert!(a.status.contains("Hint"), "{}", a.status);
        a.handle(json!({"resp":{"type":"sndFileError","errorMessage":"XFTP smp://k=:hunter2@host:1 AUTH","chatItem_":null}}));
        assert!(!a.status.contains("hunter2"), "{}", a.status);
    }

    #[test]
    fn detects_public_servers() {
        let mut a = app();
        let resp = json!({"type":"userServers","userServers":[
            {"operator":{"operatorId":1,"tradeName":"SimpleX Chat","enabled":true},"smpServers":[{"enabled":true}],"xftpServers":[]},
            {"smpServers":[{"server":"smp://x","enabled":true,"deleted":false}],"xftpServers":[{"enabled":true,"deleted":false}]}]});
        a.check_servers(&resp);
        assert!(a
            .server_warning
            .as_deref()
            .unwrap()
            .contains("SimpleX Chat"));
        let resp = json!({"type":"userServers","userServers":[
            {"operator":{"operatorId":1,"tradeName":"SimpleX Chat","enabled":false},"smpServers":[{"enabled":true}]},
            {"smpServers":[{"enabled":true,"deleted":false}],"xftpServers":[{"enabled":true,"deleted":false}]}]});
        a.check_servers(&resp);
        assert!(a.server_warning.is_none());
    }

    #[test]
    fn refuses_sending_to_unconnected_contact() {
        let mut a = app();
        a.chats = vec![Chat::parse(
            &json!({"type":"direct","contact":{"contactId":2,"localDisplayName":"Ask SimpleX Team","contactStatus":"active"}}),
            0,
        )
        .unwrap()];
        a.selected = 0;
        a.input.set("hello".into());
        a.submit();
        assert!(a.status.contains("not connected"), "{}", a.status);
        assert_eq!(a.input.as_str(), "hello", "text must be kept");
    }

    #[test]
    fn mark_read_clears_unread_in_the_open_chat_only() {
        let mut a = app();
        a.history.clear();
        a.chats = vec![
            Chat::parse(&rcv_item(3, 1, "rcvInvitation")["chatInfo"], 2).unwrap(),
            Chat::parse(&rcv_item(4, 1, "rcvInvitation")["chatInfo"], 1).unwrap(),
        ];
        a.selected = 0;
        a.handle(json!({"resp":{"type":"newChatItems","chatItems":[
            rcv_item(3, 10, "rcvInvitation"), rcv_item(3, 11, "rcvInvitation"),
            rcv_item(4, 20, "rcvInvitation")]}}));
        // handle() already called mark_read for the open chat @3.
        assert!(a.history["@3"].iter().all(|i| !i.unread));
        assert!(a.history["@4"][0].unread, "other chats stay unread");
    }

    #[test]
    fn images_go_to_the_picture_pane_and_esc_closes_it_first() {
        use crate::inline::tests::{pane, picture};
        let d = tempfile::tempdir().unwrap();
        let esc = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
        let mut a = app();
        a.inline = Some(pane());
        a.input.set("draft".into());
        a.show_image(&picture(d.path(), "a.png", 4, 4));
        assert!(a.inline.as_ref().unwrap().open().is_some());
        a.key(esc);
        assert!(a.inline.as_ref().unwrap().open().is_none());
        assert_eq!(a.input.as_str(), "draft", "first Esc only closes the pane");
        a.key(esc);
        assert_eq!(a.input.as_str(), "");
    }

    #[test]
    fn link_in_command_answer_is_shown_and_kept() {
        let mut a = app();
        a.pending
            .insert("5".into(), (Request::Command, Instant::now()));
        a.handle(json!({"corrId":"5","resp":{"type":"invitation","connLinkInvitation":{
            "connFullLink":"simplex:/invitation#full","connShortLink":"https://smp.example/i#short"}}}));
        assert_eq!(
            a.last_invite.as_deref(),
            Some("https://smp.example/i#short")
        );
        assert!(a.status.contains("F6 copies"), "{}", a.status);
        assert!(a.show_log);
    }
}
