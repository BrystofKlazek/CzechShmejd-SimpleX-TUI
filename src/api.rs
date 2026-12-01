//! Local SimpleX WebSocket adapter. No cryptography or direct database access.
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::{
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
        let address = SocketAddr::from(([127, 0, 0, 1], port));
        let stream = TcpStream::connect_timeout(&address, Duration::from_secs(3))
            .context("Cannot reach local SimpleX backend; start backend.sh first")?;
        stream.set_read_timeout(Some(Duration::from_secs(3)))?;
        stream.set_write_timeout(Some(Duration::from_secs(3)))?;
        let (socket, _) = client(format!("ws://127.0.0.1:{port}"), stream)
            .map_err(|e| anyhow::anyhow!("WebSocket handshake failed: {e}"))?;
        socket
            .get_ref()
            .set_read_timeout(Some(Duration::from_millis(20)))?;
        Ok(Self { socket, next: 0 })
    }
    pub fn send(&mut self, command: &str) -> Result<String> {
        self.next += 1;
        let id = self.next.to_string();
        self.socket.send(Message::Text(
            json!({"corrId":id,"cmd":command}).to_string().into(),
        ))?;
        Ok(id)
    }
    pub fn read(&mut self) -> Result<Option<Value>> {
        match self.socket.read() {
            Ok(Message::Text(s)) => Ok(serde_json::from_str(&s).ok()),
            Ok(Message::Close(_)) => bail!("Backend closed connection"),
            Ok(Message::Ping(_)) => {
                self.socket.flush()?;
                Ok(None)
            }
            Ok(_) => Ok(None),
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

pub fn send_command(chat: &str, text: &str, file: Option<&str>) -> String {
    let mut msg = json!({"msgContent":{"type":if file.is_some(){"file"}else{"text"},"text":text},"mentions":{}});
    if let Some(path) = file {
        msg["fileSource"] = json!({"filePath":path});
    }
    format!("/_send {chat} json {}", json!([msg]))
}

pub fn list_command(user: i64, legacy: bool) -> String {
    if legacy {
        format!("/_get chats {user}")
    } else {
        format!(
            "/_get chats {user} {}",
            json!({"type":"filters","favorite":false,"unread":false})
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sends_json_not_shell() {
        let command = send_command(
            "@7",
            "hello \"friend\"\nsecond",
            Some("/home/me/my photo.jpg"),
        );
        let value: Value = serde_json::from_str(command.split_once(" json ").unwrap().1).unwrap();
        assert_eq!(value[0]["fileSource"]["filePath"], "/home/me/my photo.jpg");
        assert_eq!(value[0]["msgContent"]["text"], "hello \"friend\"\nsecond");
    }
}
