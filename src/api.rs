//! Local SimpleX WebSocket adapter. No cryptography and no direct database access:
//! everything goes through documented commands of the official backend
//! (bots/api/COMMANDS.md, checked against SimpleX Chat v7.1.5).
//!
//! Wire format: we send `{"corrId": "...", "cmd": "..."}`; the backend answers with
//! `{"corrId": "...", "resp": {...}}` and pushes events as `{"resp": {...}}` without corrId.
//!
//! Note: all WebSocket clients of one backend share a single event queue, so a second
//! client (another TUI, a bot, websocat) would "steal" events. Run only one client.
use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};
use std::{
    fs,
    io::ErrorKind,
    net::{SocketAddr, TcpStream},
    time::Duration,
};
use tungstenite::{client, Error, Message, WebSocket};

pub struct Backend {
    socket: WebSocket<TcpStream>,
    next: u64,
}

impl Backend {
    pub fn connect(port: u16) -> Result<Self> {
        ensure_loopback_only(port)?;
        let address = SocketAddr::from(([127, 0, 0, 1], port));
        let stream = TcpStream::connect_timeout(&address, Duration::from_secs(2))
            .with_context(|| format!("backend not reachable on 127.0.0.1:{port}"))?;
        stream.set_read_timeout(Some(Duration::from_secs(3)))?;
        stream.set_write_timeout(Some(Duration::from_secs(3)))?;
        let (socket, _) = client(format!("ws://127.0.0.1:{port}"), stream)
            .map_err(|e| anyhow!("WebSocket handshake failed: {e}"))?;
        // Short read timeout = non-blocking-ish polling from the UI loop. tungstenite keeps
        // partially received frames buffered, so a timeout mid-frame is harmless.
        socket
            .get_ref()
            .set_read_timeout(Some(Duration::from_millis(10)))?;
        Ok(Self { socket, next: 0 })
    }

    /// Send a command; returns the correlation id the response will carry.
    pub fn send(&mut self, command: &str) -> Result<String> {
        self.next += 1;
        let id = self.next.to_string();
        let frame = json!({"corrId": id, "cmd": command}).to_string();
        self.socket.send(Message::Text(frame))?;
        Ok(id)
    }

    /// Next message from the backend, or None if nothing is waiting.
    pub fn read(&mut self) -> Result<Option<Value>> {
        match self.socket.read() {
            Ok(Message::Text(s)) => Ok(serde_json::from_str(&s).ok()),
            Ok(Message::Close(_)) => bail!("backend closed the connection"),
            Ok(_) => {
                // Pings: tungstenite queued the pong; flush sends it.
                let _ = self.socket.flush();
                Ok(None)
            }
            Err(Error::Io(e))
                if matches!(
                    e.kind(),
                    ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
                ) =>
            {
                Ok(None)
            }
            Err(e) => Err(e.into()),
        }
    }
}

/// The WebSocket API has no authentication. Refuse to talk to it if anything is listening
/// on this port on a non-loopback address (e.g. 0.0.0.0 or a LAN IP). Linux-only check
/// via /proc/net/tcp{,6}; on other systems it is skipped.
pub fn ensure_loopback_only(port: u16) -> Result<()> {
    let mut exposed = Vec::new();
    for (file, v6) in [("/proc/net/tcp", false), ("/proc/net/tcp6", true)] {
        let Ok(table) = fs::read_to_string(file) else {
            continue;
        };
        exposed.extend(exposed_listeners(&table, port, v6));
    }
    if exposed.is_empty() {
        Ok(())
    } else {
        bail!(
            "SECURITY: port {port} is listening on a non-loopback address ({}). \
             The SimpleX API is unauthenticated; refusing to connect. Stop that process.",
            exposed.join(", ")
        )
    }
}

/// Parse a /proc/net/tcp table and return non-loopback LISTEN addresses on `port`.
fn exposed_listeners(table: &str, port: u16, v6: bool) -> Vec<String> {
    let mut out = Vec::new();
    for line in table.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        // cols[1] = local "ADDR:PORT" (hex), cols[3] = state (0A = LISTEN)
        if cols.len() < 4 || cols[3] != "0A" {
            continue;
        }
        let Some((addr, p)) = cols[1].split_once(':') else {
            continue;
        };
        if u16::from_str_radix(p, 16).ok() != Some(port) {
            continue;
        }
        let loopback = if v6 {
            // ::1, or IPv4-mapped 127.x.x.x (::ffff:127.0.0.1). Words are host-endian (LE).
            addr == "00000000000000000000000001000000"
                || (addr.starts_with("0000000000000000FFFF0000") && addr.ends_with("7F"))
        } else {
            addr.ends_with("7F") // 127.x.x.x, stored little-endian
        };
        if !loopback {
            out.push(if v6 {
                format!("[{addr}]")
            } else {
                addr.to_owned()
            });
        }
    }
    out
}

// ----- Command builders (syntax from bots/api/COMMANDS.md) -----

/// APISendMessages: `/_send <chatRef> json <composedMessages>`.
/// JSON encoding means message text and file paths never need shell-style quoting.
pub fn send_message(chat: &str, text: &str, file: Option<&str>) -> String {
    let mut msg = json!({
        "msgContent": {"type": if file.is_some() { "file" } else { "text" }, "text": text},
        "mentions": {}
    });
    if let Some(path) = file {
        msg["fileSource"] = json!({ "filePath": path });
    }
    format!("/_send {chat} json {}", json!([msg]))
}

/// APIGetChats: `/_get chats <userId> <json(query)>`.
pub fn list_chats(user: i64) -> String {
    format!(
        "/_get chats {user} {}",
        json!({"type": "filters", "favorite": false, "unread": false})
    )
}

/// APIGetChat: `/_get chat <chatRef> count=<n>` (last n items).
pub fn get_chat(chat: &str, count: u32) -> String {
    format!("/_get chat {chat} count={count}")
}

/// ReceiveFile: plaintext storage in the backend's --files-folder.
/// The backend picks a collision-free name (appends _1, _2, ...).
pub fn receive_file(id: i64) -> String {
    format!("/freceive {id} encrypt=off")
}

/// CancelFile.
pub fn cancel_file(id: i64) -> String {
    format!("/fcancel {id}")
}

/// APIChatItemsRead: `/_read chat items <chatRef> <id>[,<id>...]`.
pub fn read_items(chat: &str, ids: &[i64]) -> String {
    let ids: Vec<String> = ids.iter().map(i64::to_string).collect();
    format!("/_read chat items {chat} {}", ids.join(","))
}

/// APIGetUserServers: `/_servers <userId>`.
pub fn get_servers(user: i64) -> String {
    format!("/_servers {user}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sends_json_not_shell() {
        let command = send_message(
            "@7",
            "hello \"friend\"\nsecond",
            Some("/home/me/my photo.jpg"),
        );
        let value: Value = serde_json::from_str(command.split_once(" json ").unwrap().1).unwrap();
        assert_eq!(value[0]["fileSource"]["filePath"], "/home/me/my photo.jpg");
        assert_eq!(value[0]["msgContent"]["type"], "file");
        assert_eq!(value[0]["msgContent"]["text"], "hello \"friend\"\nsecond");
        assert!(command.starts_with("/_send @7 json "));
    }

    #[test]
    fn builds_documented_commands() {
        assert_eq!(
            list_chats(1),
            r#"/_get chats 1 {"favorite":false,"type":"filters","unread":false}"#
        );
        assert_eq!(get_chat("#2", 100), "/_get chat #2 count=100");
        assert_eq!(receive_file(3), "/freceive 3 encrypt=off");
        assert_eq!(read_items("@3", &[4, 5]), "/_read chat items @3 4,5");
    }

    #[test]
    fn detects_exposed_listeners() {
        // header, 127.0.0.1:5225 LISTEN, 0.0.0.0:5225 LISTEN, 0.0.0.0:22 LISTEN
        let v4 = "  sl  local_address rem_address   st\n\
                  0: 0100007F:1469 00000000:0000 0A\n\
                  1: 00000000:1469 00000000:0000 0A\n\
                  2: 00000000:0016 00000000:0000 0A\n";
        assert_eq!(exposed_listeners(v4, 5225, false), vec!["00000000"]);
        let ok = "  sl  local_address rem_address   st\n\
                  0: 0100007F:1469 00000000:0000 0A\n\
                  1: 0100007F:1469 0100007F:9C40 01\n";
        assert!(exposed_listeners(ok, 5225, false).is_empty());
        let v6 = "  sl  local_address rem_address st\n\
                  0: 00000000000000000000000001000000:1469 00000000000000000000000000000000:0000 0A\n\
                  1: 00000000000000000000000000000000:1469 00000000000000000000000000000000:0000 0A\n";
        assert_eq!(exposed_listeners(v6, 5225, true).len(), 1);
    }
}
