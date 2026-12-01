use serde_json::Value;
use std::path::{Path, PathBuf};

pub fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}
// Prevent control sequences in messages/filenames from reaching the terminal.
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
#[derive(Clone, Debug)]
pub struct Chat {
    pub id: String,
    pub name: String,
    pub unread: u64,
}
impl Chat {
    pub fn parse(info: &Value, unread: u64) -> Option<Self> {
        let (prefix, entity, field) = match text(info, "type") {
            "direct" => ("@", &info["contact"], "contactId"),
            "group" if info["groupChatScope"].is_null() => ("#", &info["groupInfo"], "groupId"),
            _ => return None,
        };
        let id = entity[field].as_i64()?;
        let name = text(entity, "localDisplayName");
        Some(Self {
            id: format!("{prefix}{id}"),
            name: if name.is_empty() {
                format!("{prefix}{id}")
            } else {
                format!("{prefix}{}", one_line(name))
            },
            unread,
        })
    }
}
#[derive(Clone, Debug)]
pub struct Attachment {
    pub id: i64,
    pub name: String,
    pub size: u64,
    pub status: String,
    pub source: Option<PathBuf>,
    pub encrypted: bool,
}
impl Attachment {
    pub fn parse(v: &Value) -> Option<Self> {
        let id = v["fileId"].as_i64()?;
        let src = &v["fileSource"];
        let p = src["filePath"].as_str().or_else(|| v["filePath"].as_str());
        Some(Self {
            id,
            name: one_line(text(v, "fileName")),
            size: v["fileSize"].as_u64().unwrap_or(u64::MAX),
            status: v["fileStatus"]["type"]
                .as_str()
                .or_else(|| v["fileStatus"].as_str())
                .unwrap_or("unknown")
                .to_owned(),
            source: p.map(PathBuf::from),
            encrypted: !src["cryptoArgs"].is_null(),
        })
    }
    pub fn image(&self) -> bool {
        is_image(Path::new(&self.name))
    }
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
#[derive(Clone, Debug)]
pub struct Item {
    pub id: i64,
    pub who: String,
    pub sent: bool,
    pub message: String,
    pub time: String,
    pub file: Option<Attachment>,
}
impl Item {
    pub fn parse(v: &Value, name: &str) -> Option<Self> {
        let meta = &v["meta"];
        let dir = &v["chatDir"];
        let sent = text(dir, "type").ends_with("Snd");
        let group_name = text(&dir["groupMember"], "localDisplayName");
        let t = text(meta, "itemTs");
        let msg = meta["itemText"]
            .as_str()
            .or_else(|| v["content"]["msgContent"]["text"].as_str())
            .unwrap_or("");
        Some(Self {
            id: meta["itemId"].as_i64()?,
            who: if sent {
                "you".into()
            } else if !group_name.is_empty() {
                one_line(group_name)
            } else {
                name.into()
            },
            sent,
            message: clean(msg),
            time: t.get(11..16).unwrap_or("").into(),
            file: Attachment::parse(&v["file"]),
        })
    }
}
pub fn expand_path(input: &str, home: &Path) -> PathBuf {
    if input == "~" {
        home.to_owned()
    } else if let Some(s) = input.strip_prefix("~/") {
        home.join(s)
    } else {
        PathBuf::from(input)
    }
}
// Tab completion: if there are multiple matches, return their common prefix.
pub fn complete_path(input: &str, home: &Path) -> (String, usize) {
    let path = expand_path(input, home);
    let (parent, prefix) = if input.ends_with('/') {
        (path.as_path(), "")
    } else {
        (
            path.parent()
                .filter(|x| !x.as_os_str().is_empty())
                .unwrap_or(Path::new(".")),
            path.file_name().and_then(|x| x.to_str()).unwrap_or(""),
        )
    };
    let mut entries: Vec<(String, bool)> = std::fs::read_dir(parent)
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let n = e.file_name().into_string().ok()?;
            if n.chars().any(|c| c.is_control())
                || !n.starts_with(prefix)
                || (n.starts_with('.') && !prefix.starts_with('.'))
            {
                return None;
            }
            Some((n, e.path().is_dir()))
        })
        .collect();
    entries.sort();
    if entries.is_empty() {
        return (input.into(), 0);
    }
    let mut common = entries[0].0.clone();
    for (n, _) in &entries {
        common = common
            .chars()
            .zip(n.chars())
            .take_while(|(a, b)| a == b)
            .map(|(a, _)| a)
            .collect();
    }
    let leading = if input.ends_with('/') {
        input
    } else {
        input
            .rsplit_once('/')
            .map(|(a, _)| &input[..a.len() + 1])
            .unwrap_or("")
    };
    let suffix = if entries.len() == 1 && entries[0].1 {
        "/"
    } else {
        ""
    };
    (format!("{leading}{common}{suffix}"), entries.len())
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn handles_paths_and_controls() {
        assert_eq!(
            expand_path("~/x", Path::new("/home/test")),
            Path::new("/home/test/x")
        );
        assert_eq!(one_line("a\x1b\nb"), "a� b");
    }
    #[test]
    fn parses_received_file() {
        let v = json!({"chatDir":{"type":"directRcv"},"meta":{"itemId":9,"itemText":"hi","itemTs":"2026-12-01T22:15:00Z"},"file":{"fileId":3,"fileName":"image.png","fileSize":10,"fileStatus":{"type":"rcvInvitation"}}});
        let i = Item::parse(&v, "@friend").unwrap();
        assert_eq!(i.id, 9);
        assert!(i.file.unwrap().image());
    }
    #[test]
    fn refuses_preview_outside_root() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::NamedTempFile::new().unwrap();
        let f = Attachment {
            id: 1,
            name: "photo.jpg".into(),
            size: 1,
            status: "rcvComplete".into(),
            source: Some(outside.path().into()),
            encrypted: false,
        };
        assert!(f.complete_path(root.path()).is_none());
    }
    #[test]
    fn completes_spaces() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("my picture.jpg"), b"x").unwrap();
        let (p, n) = complete_path("~/my", d.path());
        assert_eq!(p, "~/my picture.jpg");
        assert_eq!(n, 1);
    }
}
