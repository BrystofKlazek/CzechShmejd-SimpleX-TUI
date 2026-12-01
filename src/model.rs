//! Typed subset of the SimpleX API JSON (bots/api/TYPES.md) plus text/path helpers.
//! Parsing is deliberately lenient: unknown fields and union tags are ignored.
use chrono::{DateTime, Datelike, TimeZone, Utc};
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
};

pub fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

/// Prevent control sequences in messages/filenames from reaching the terminal.
pub fn clean(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_control() && c != '\n' {
                '�'
            } else {
                c
            }
        })
        .collect()
}

pub fn one_line(s: &str) -> String {
    clean(s).replace('\n', " ")
}

/// Remove passwords from server URIs (`smp://fingerprint:password@host` → `smp://fingerprint@host`),
/// strip control characters and cap the length. Use for anything derived from backend errors.
pub fn redact(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find("://") {
        let (head, tail) = rest.split_at(i + 3);
        out.push_str(head);
        let end = tail
            .find(|c: char| c.is_whitespace() || matches!(c, '/' | '"' | ',' | '}'))
            .unwrap_or(tail.len());
        let authority = &tail[..end];
        match (authority.find(':'), authority.rfind('@')) {
            (Some(colon), Some(at)) if colon < at => {
                out.push_str(&authority[..colon]);
                out.push_str(&authority[at..]);
            }
            _ => out.push_str(authority),
        }
        rest = &tail[end..];
    }
    out.push_str(rest);
    let s = one_line(&out);
    if s.chars().count() > 300 {
        s.chars().take(300).collect::<String>() + "…"
    } else {
        s
    }
}

/// Short human-readable summary of a ChatError / AgentErrorType / FileError JSON value.
/// Only `type` tags and message-like string fields are used, never whole objects,
/// because responses can contain keys and file descriptions.
pub fn describe_error(v: &Value) -> String {
    fn walk(v: &Value, types: &mut Vec<String>, msgs: &mut Vec<String>, depth: usize) {
        if depth > 6 {
            return;
        }
        match v {
            Value::Object(o) => {
                for (k, x) in o {
                    match (k.as_str(), x) {
                        ("type", Value::String(s)) if s != "error" => types.push(s.clone()),
                        ("message" | "errorMessage" | "fileError" | "text", Value::String(s)) => {
                            msgs.push(s.clone())
                        }
                        (_, Value::Object(_) | Value::Array(_)) => walk(x, types, msgs, depth + 1),
                        _ => {}
                    }
                }
            }
            Value::Array(a) => a.iter().for_each(|x| walk(x, types, msgs, depth + 1)),
            Value::String(s) => msgs.push(s.clone()),
            _ => {}
        }
    }
    let (mut types, mut msgs) = (vec![], vec![]);
    walk(v, &mut types, &mut msgs, 0);
    let mut s = types.join("/");
    if !msgs.is_empty() {
        if !s.is_empty() {
            s.push_str(": ");
        }
        s.push_str(&msgs.join("; "));
    }
    if s.is_empty() {
        s = "unknown error".into();
    }
    redact(&s)
}

/// Explanations for errors that are caused by the environment, not by us or the user.
pub fn error_hint(s: &str) -> Option<&'static str> {
    if s.contains("cross-device") || s.contains("Invalid cross-device link") {
        Some(
            "the backend's temp folder and files folder are on different filesystems/mounts \
             (official backend renames instead of copying). Start it with ./backend.sh, which \
             keeps both in one directory.",
        )
    } else if s.contains("AUTH") {
        Some("server rejected authorization: check the server password in the server URI")
    } else {
        None
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChatKind {
    Direct,
    Group,
}

#[derive(Clone, Debug)]
pub struct Chat {
    /// API chat reference: `@<contactId>` or `#<groupId>`.
    pub id: String,
    /// localDisplayName (unique within the profile, used by CLI commands like /join).
    pub name: String,
    pub kind: ChatKind,
    pub unread: u64,
    /// False if messages cannot be sent yet; `note` explains why.
    pub ready: bool,
    pub note: Option<&'static str>,
}

impl Chat {
    pub fn parse(info: &Value, unread: u64) -> Option<Self> {
        let (kind, entity, field) = match text(info, "type") {
            "direct" => (ChatKind::Direct, &info["contact"], "contactId"),
            // Group "scopes" (member support chats) are not shown in this version.
            "group" if info["groupChatScope"].is_null() => {
                (ChatKind::Group, &info["groupInfo"], "groupId")
            }
            _ => return None,
        };
        let id = entity[field].as_i64()?;
        let note = match kind {
            // A contact without an active connection is pending or "prepared" (e.g. the
            // preset "Ask SimpleX Team" contact); sending to it would start a connection
            // through the servers in its link, possibly public ones.
            ChatKind::Direct if entity["activeConn"].is_null() => Some("not connected"),
            ChatKind::Direct if text(entity, "contactStatus") != "active" => Some("inactive"),
            ChatKind::Group => match text(&entity["membership"], "memberStatus") {
                "invited" => Some("invited: /join"),
                "removed" | "left" | "deleted" | "rejected" => Some("left"),
                "pending_approval" | "pending_review" => Some("pending approval"),
                _ => None,
            },
            _ => None,
        };
        let prefix = if kind == ChatKind::Direct { '@' } else { '#' };
        let name = one_line(text(entity, "localDisplayName"));
        Some(Self {
            id: format!("{prefix}{id}"),
            name: if name.is_empty() {
                id.to_string()
            } else {
                name
            },
            kind,
            unread,
            ready: note.is_none(),
            note,
        })
    }

    pub fn title(&self) -> String {
        let prefix = if self.kind == ChatKind::Direct {
            '@'
        } else {
            '#'
        };
        format!("{prefix}{}", self.name)
    }
}

#[derive(Clone, Debug)]
pub struct Attachment {
    pub id: i64,
    pub name: String,
    pub size: u64,
    /// CIFileStatus tag, e.g. rcvInvitation, rcvTransfer, rcvComplete, sndError.
    pub status: String,
    pub progress: Option<(u64, u64)>,
    pub error: Option<String>,
    /// Absolute, or relative to the backend's --files-folder (received files).
    pub source: Option<PathBuf>,
    pub encrypted: bool,
}

impl Attachment {
    pub fn parse(v: &Value) -> Option<Self> {
        let id = v["fileId"].as_i64()?;
        let src = &v["fileSource"];
        let st = &v["fileStatus"];
        let progress = match (
            st["rcvProgress"].as_u64().or(st["sndProgress"].as_u64()),
            st["rcvTotal"].as_u64().or(st["sndTotal"].as_u64()),
        ) {
            (Some(done), Some(total)) => Some((done, total)),
            _ => None,
        };
        let err = &st[if st["rcvFileError"].is_null() {
            "sndFileError"
        } else {
            "rcvFileError"
        }];
        Some(Self {
            id,
            name: one_line(text(v, "fileName")),
            size: v["fileSize"].as_u64().unwrap_or(u64::MAX),
            status: text(st, "type").to_owned(),
            progress,
            error: (!err.is_null()).then(|| describe_error(err)),
            source: src["filePath"].as_str().map(PathBuf::from),
            encrypted: !src["cryptoArgs"].is_null(),
        })
    }

    pub fn image(&self) -> bool {
        is_image(Path::new(&self.name))
    }

    pub fn failed(&self) -> bool {
        matches!(self.status.as_str(), "rcvError" | "sndError" | "rcvAborted")
    }

    /// Short state for the chat view.
    pub fn label(&self) -> String {
        let pct = || match self.progress {
            Some((done, total)) if total > 0 => format!(" {}%", done.min(total) * 100 / total),
            _ => String::new(),
        };
        let err = || self.error.clone().unwrap_or_default();
        match self.status.as_str() {
            "rcvInvitation" => format!("not downloaded, /receive {}", self.id),
            "rcvAccepted" => "download queued".into(),
            "rcvTransfer" => format!("downloading{}", pct()),
            "rcvComplete" => "downloaded".into(),
            "rcvCancelled" => "download cancelled".into(),
            "rcvAborted" => "download aborted".into(),
            "rcvError" => format!("download failed: {}", err()),
            "rcvWarning" => format!("download problem, retrying: {}", err()),
            "sndStored" => "preparing upload".into(),
            "sndTransfer" => format!("uploading{}", pct()),
            "sndComplete" => "uploaded".into(),
            "sndCancelled" => "upload cancelled".into(),
            "sndError" => format!("upload failed: {}", err()),
            "sndWarning" => format!("upload problem, retrying: {}", err()),
            other => one_line(other),
        }
    }

    /// Path of a completed plaintext download, only if it lies inside `root`
    /// (the backend's files folder). Prevents path traversal via crafted paths.
    pub fn complete_path(&self, root: &Path) -> Option<PathBuf> {
        if self.status != "rcvComplete" || self.encrypted {
            return None;
        }
        let source = self.source.as_ref()?;
        let p = if source.is_absolute() {
            source.clone()
        } else {
            root.join(source)
        };
        let p = p.canonicalize().ok()?;
        let root = root.canonicalize().ok()?;
        (p.starts_with(root) && p.is_file()).then_some(p)
    }
}

pub fn is_image(p: &Path) -> bool {
    p.extension()
        .and_then(|x| x.to_str())
        .map(|x| {
            matches!(
                x.to_ascii_lowercase().as_str(),
                "jpg" | "jpeg" | "png" | "webp" | "gif" | "bmp"
            )
        })
        .unwrap_or(false)
}

/// Delivery state of a sent message (CIStatus).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivery {
    None,
    Pending,
    Sent,
    Received,
    Warning,
    Failed,
}

#[derive(Clone, Debug)]
pub struct Item {
    pub id: i64,
    pub who: String,
    pub sent: bool,
    /// Feature/encryption/group-event notices generated by SimpleX itself.
    pub system: bool,
    pub deleted: bool,
    pub edited: bool,
    /// Received and not yet marked read.
    pub unread: bool,
    pub delivery: Delivery,
    pub message: String,
    pub ts: Option<DateTime<Utc>>,
    pub file: Option<Attachment>,
}

impl Item {
    /// `chat_name` is used as the author of received direct messages.
    pub fn parse(v: &Value, chat_name: &str) -> Option<Self> {
        let meta = &v["meta"];
        let dir = &v["chatDir"];
        let content_type = text(&v["content"], "type");
        if content_type == "chatBanner" {
            return None; // internal placeholder item with a 1970 timestamp
        }
        let sent = text(dir, "type").ends_with("Snd");
        let member = text(&dir["groupMember"], "localDisplayName");
        let status = text(&meta["itemStatus"], "type");
        let msg = meta["itemText"]
            .as_str()
            .or_else(|| v["content"]["msgContent"]["text"].as_str())
            .unwrap_or("");
        Some(Self {
            id: meta["itemId"].as_i64()?,
            who: if sent {
                "you".into()
            } else if !member.is_empty() {
                one_line(member)
            } else {
                chat_name.into()
            },
            sent,
            system: !matches!(content_type, "sndMsgContent" | "rcvMsgContent"),
            deleted: !meta["itemDeleted"].is_null(),
            edited: meta["itemEdited"].as_bool().unwrap_or(false),
            unread: status == "rcvNew",
            delivery: match status {
                "sndNew" => Delivery::Pending,
                "sndSent" => Delivery::Sent,
                "sndRcvd" => Delivery::Received,
                "sndWarning" => Delivery::Warning,
                "sndError" | "sndErrorAuth" => Delivery::Failed,
                _ => Delivery::None,
            },
            message: clean(msg),
            ts: DateTime::parse_from_rfc3339(text(meta, "itemTs"))
                .ok()
                .map(|t| t.with_timezone(&Utc)),
            file: Attachment::parse(&v["file"]),
        })
    }
}

/// "22:38" for today, "30.11. 22:38" this year, "30.11.2025" otherwise (in `now`'s timezone).
pub fn format_time<Tz: TimeZone>(ts: DateTime<Utc>, now: &DateTime<Tz>) -> String
where
    Tz::Offset: std::fmt::Display,
{
    let local = ts.with_timezone(&now.timezone());
    if local.date_naive() == now.date_naive() {
        local.format("%H:%M").to_string()
    } else if local.year() == now.year() {
        local.format("%d.%m. %H:%M").to_string()
    } else {
        local.format("%d.%m.%Y").to_string()
    }
}

pub fn human_size(n: u64) -> String {
    match n {
        u64::MAX => "? B".into(),
        n if n < 1024 => format!("{n} B"),
        n if n < 1024 * 1024 => format!("{:.1} kB", n as f64 / 1024.0),
        n if n < 1024 * 1024 * 1024 => format!("{:.1} MB", n as f64 / 1048576.0),
        n => format!("{:.1} GB", n as f64 / 1073741824.0),
    }
}

// ----- Paths -----

/// Expand a leading `~` and resolve relative paths against `cwd`.
pub fn expand_path(input: &str, home: &Path, cwd: &Path) -> PathBuf {
    let p = if input == "~" {
        home.to_owned()
    } else if let Some(s) = input.strip_prefix("~/") {
        home.join(s)
    } else {
        PathBuf::from(input)
    };
    if p.is_absolute() {
        p
    } else {
        cwd.join(p)
    }
}

/// Validate a file before handing it to the backend; returns the canonical UTF-8 path.
pub fn validate_upload(path: &Path) -> Result<String, String> {
    let shown = one_line(&path.to_string_lossy());
    let canonical = path
        .canonicalize()
        .map_err(|e| format!("cannot use {shown}: {e}"))?;
    let meta = fs::metadata(&canonical).map_err(|e| format!("cannot use {shown}: {e}"))?;
    if !meta.is_file() {
        return Err(format!("{shown} is not a regular file"));
    }
    fs::File::open(&canonical).map_err(|e| format!("cannot read {shown}: {e}"))?;
    canonical
        .to_str()
        .map(str::to_owned)
        .ok_or_else(|| format!("{shown}: file names must be valid UTF-8 for the SimpleX API"))
}

/// Tab completion. Returns the completed input (common prefix if ambiguous)
/// and the matching names so the UI can show the candidates.
pub fn complete_path(input: &str, home: &Path, cwd: &Path) -> (String, Vec<String>) {
    let path = expand_path(input, home, cwd);
    let (parent, prefix) = if input.is_empty() || input.ends_with('/') {
        (path.clone(), String::new())
    } else {
        (
            path.parent()
                .map(Path::to_owned)
                .unwrap_or_else(|| cwd.to_owned()),
            path.file_name()
                .and_then(|x| x.to_str())
                .unwrap_or("")
                .to_owned(),
        )
    };
    let mut entries: Vec<(String, bool)> = fs::read_dir(&parent)
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let n = e.file_name().into_string().ok()?;
            if n.chars().any(char::is_control)
                || !n.starts_with(&prefix)
                || (n.starts_with('.') && !prefix.starts_with('.'))
            {
                return None;
            }
            Some((n, e.path().is_dir()))
        })
        .collect();
    entries.sort();
    if entries.is_empty() {
        return (input.into(), vec![]);
    }
    let mut common = entries[0].0.clone();
    for (n, _) in &entries {
        let len: usize = common
            .chars()
            .zip(n.chars())
            .take_while(|(a, b)| a == b)
            .map(|(a, _)| a.len_utf8())
            .sum();
        common.truncate(len);
    }
    let leading = match input.rfind('/') {
        Some(i) => &input[..=i],
        None => "",
    };
    let suffix = if entries.len() == 1 && entries[0].1 {
        "/"
    } else {
        ""
    };
    let names = entries
        .into_iter()
        .map(|(n, dir)| if dir { n + "/" } else { n })
        .collect();
    (format!("{leading}{common}{suffix}"), names)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::FixedOffset;
    use serde_json::json;

    #[test]
    fn handles_paths_and_controls() {
        let home = Path::new("/home/test");
        let cwd = Path::new("/work");
        assert_eq!(expand_path("~/x", home, cwd), Path::new("/home/test/x"));
        assert_eq!(expand_path("~", home, cwd), home);
        assert_eq!(expand_path("a b/c", home, cwd), Path::new("/work/a b/c"));
        assert_eq!(expand_path("/abs", home, cwd), Path::new("/abs"));
        assert_eq!(one_line("a\x1b\nb"), "a� b");
    }

    #[test]
    fn redacts_server_passwords() {
        let e =
            "XFTP {serverAddress = \"xftp://abc=:s3cret@xftp.example.org:443\", xftpErr = AUTH}";
        let r = redact(e);
        assert!(!r.contains("s3cret"), "{r}");
        assert!(r.contains("xftp://abc=@xftp.example.org:443"));
        // host:port after @ must not be mistaken for a password
        assert_eq!(redact("smp://fp@host:5223"), "smp://fp@host:5223");
        assert_eq!(redact("no uri here"), "no uri here");
    }

    #[test]
    fn describes_real_errors() {
        // Captured from simplex-chat v7.1.5 (cross-device rename failure).
        let e = json!({"type":"error","errorType":{"type":"exception","message":"renameFile:renamePath:rename '/tmp/x' to '/home/u/f.png': unsupported operation (Invalid cross-device link)"}});
        let d = describe_error(&e);
        assert!(d.starts_with("exception: renameFile"), "{d}");
        assert!(error_hint(&d).is_some());
        let f = json!({"type":"other","fileError":"XFTP {serverAddress = \"xftp://k=:pw@127.0.0.1:18443\", xftpErr = FILE_IO}"});
        let d = describe_error(&f);
        assert!(d.contains("FILE_IO") && !d.contains("pw@"), "{d}");
    }

    #[test]
    fn parses_chats() {
        let bob = json!({"type":"direct","contact":{"contactId":3,"localDisplayName":"bob","contactStatus":"active","activeConn":{"connId":1}}});
        let c = Chat::parse(&bob, 2).unwrap();
        assert_eq!(
            (c.id.as_str(), c.name.as_str(), c.ready, c.unread),
            ("@3", "bob", true, 2)
        );
        let team = json!({"type":"direct","contact":{"contactId":2,"localDisplayName":"Ask SimpleX Team","contactStatus":"active"}});
        assert!(!Chat::parse(&team, 0).unwrap().ready);
        let g = json!({"type":"group","groupInfo":{"groupId":1,"localDisplayName":"hospoda","membership":{"memberStatus":"invited"}}});
        let g = Chat::parse(&g, 0).unwrap();
        assert_eq!(
            (g.id.as_str(), g.ready, g.title()),
            ("#1", false, "#hospoda".into())
        );
        let notes = json!({"type":"local","noteFolder":{"noteFolderId":1}});
        assert!(Chat::parse(&notes, 0).is_none());
    }

    #[test]
    fn parses_items() {
        let v = json!({"chatDir":{"type":"directRcv"},"content":{"type":"rcvMsgContent"},"meta":{"itemId":9,"itemText":"hi","itemTs":"2026-12-01T22:15:00Z","itemStatus":{"type":"rcvNew"}},"file":{"fileId":3,"fileName":"image.png","fileSize":10,"fileStatus":{"type":"rcvTransfer","rcvProgress":5,"rcvTotal":10}}});
        let i = Item::parse(&v, "friend").unwrap();
        assert_eq!(
            (i.id, i.who.as_str(), i.unread, i.system),
            (9, "friend", true, false)
        );
        let f = i.file.unwrap();
        assert!(f.image());
        assert_eq!(f.label(), "downloading 50%");
        let banner = json!({"chatDir":{"type":"directSnd"},"content":{"type":"chatBanner"},"meta":{"itemId":1,"itemTs":"1970-01-01T00:00:00Z"}});
        assert!(Item::parse(&banner, "x").is_none());
        let feature = json!({"chatDir":{"type":"directRcv"},"content":{"type":"rcvChatFeature"},"meta":{"itemId":3,"itemText":"Voice messages: enabled","itemTs":"2026-12-01T22:15:00Z","itemStatus":{"type":"rcvRead"}}});
        assert!(Item::parse(&feature, "x").unwrap().system);
        let sent = json!({"chatDir":{"type":"groupSnd"},"content":{"type":"sndMsgContent"},"meta":{"itemId":4,"itemText":"x","itemTs":"2026-12-01T22:15:00Z","itemStatus":{"type":"sndRcvd","msgRcptStatus":"ok"}}});
        let s = Item::parse(&sent, "x").unwrap();
        assert_eq!((s.who.as_str(), s.delivery), ("you", Delivery::Received));
        let failed = json!({"fileId":1,"fileName":"a.png","fileSize":5,"fileStatus":{"type":"sndError","sndFileError":{"type":"other","fileError":"XFTP FILE_IO"}}});
        let f = Attachment::parse(&failed).unwrap();
        assert!(f.failed() && f.label().contains("FILE_IO"));
    }

    #[test]
    fn formats_local_time() {
        let cet = FixedOffset::east_opt(3600).unwrap();
        let now = cet.with_ymd_and_hms(2026, 12, 1, 23, 50, 0).unwrap();
        let ts = |s: &str| DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc);
        assert_eq!(format_time(ts("2026-12-01T22:43:00Z"), &now), "23:43");
        assert_eq!(
            format_time(ts("2026-11-30T22:43:00Z"), &now),
            "30.11. 23:43"
        );
        assert_eq!(format_time(ts("2025-06-01T10:00:00Z"), &now), "01.06.2025");
    }

    #[test]
    fn refuses_preview_outside_root() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::NamedTempFile::new().unwrap();
        let mut f = Attachment::parse(&json!({"fileId":1,"fileName":"photo.jpg","fileSize":1,"fileStatus":{"type":"rcvComplete"}})).unwrap();
        f.source = Some(outside.path().into());
        assert!(f.complete_path(root.path()).is_none());
        f.source = Some(PathBuf::from("../escape.jpg"));
        assert!(f.complete_path(root.path()).is_none());
        fs::write(root.path().join("ok.jpg"), b"x").unwrap();
        f.source = Some(PathBuf::from("ok.jpg"));
        assert!(f.complete_path(root.path()).is_some());
    }

    #[test]
    fn completes_spaces_unicode_and_relative() {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("my picture.jpg"), b"x").unwrap();
        fs::write(d.path().join("žluťoučký kůň.png"), b"x").unwrap();
        fs::write(d.path().join("žluťoučká.txt"), b"x").unwrap();
        fs::create_dir(d.path().join("sub dir")).unwrap();
        let cwd = Path::new("/");
        assert_eq!(complete_path("~/my", d.path(), cwd).0, "~/my picture.jpg");
        assert_eq!(complete_path("~/sub", d.path(), cwd).0, "~/sub dir/");
        let (p, names) = complete_path("~/ž", d.path(), cwd);
        assert_eq!(p, "~/žluťoučk"); // common prefix of two Czech names, cut on a char boundary
        assert_eq!(names.len(), 2);
        assert_eq!(
            complete_path("my", Path::new("/nonexistent"), d.path()).0,
            "my picture.jpg"
        );
    }

    #[test]
    fn validates_uploads() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("dokument ěščř.txt");
        fs::write(&f, b"x").unwrap();
        assert!(validate_upload(&f).unwrap().ends_with("dokument ěščř.txt"));
        assert!(validate_upload(d.path())
            .unwrap_err()
            .contains("not a regular file"));
        assert!(validate_upload(&d.path().join("missing")).is_err());
    }
}
