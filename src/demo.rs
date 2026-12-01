//! Offline demo data (`--demo`): no network, no database. Built from the same JSON shapes
//! the real backend sends, so the demo exercises the real parsing code.
use crate::{
    app::App,
    model::{Chat, Item},
};
use chrono::{Duration, Utc};
use serde_json::{json, Value};

fn contact(id: i64, name: &str, connected: bool) -> Value {
    let mut c = json!({"contactId": id, "localDisplayName": name, "contactStatus": "active"});
    if connected {
        c["activeConn"] = json!({});
    }
    json!({"type": "direct", "contact": c})
}

fn group(id: i64, name: &str, status: &str) -> Value {
    json!({"type": "group", "groupInfo": {"groupId": id, "localDisplayName": name,
           "membership": {"memberStatus": status}}})
}

fn item(
    id: i64,
    dir: &str,
    member: Option<&str>,
    minutes_ago: i64,
    text: &str,
    extra: Value,
) -> Value {
    let ts = (Utc::now() - Duration::minutes(minutes_ago)).to_rfc3339();
    let sent = dir.ends_with("Snd");
    let mut chat_dir = json!({"type": dir});
    if let Some(m) = member {
        chat_dir["groupMember"] = json!({"localDisplayName": m});
    }
    let mut v = json!({
        "chatDir": chat_dir,
        "content": {"type": if sent { "sndMsgContent" } else { "rcvMsgContent" }},
        "meta": {"itemId": id, "itemTs": ts, "itemText": text,
                 "itemStatus": {"type": if sent { "sndRcvd" } else { "rcvRead" }}},
    });
    if let Value::Object(extra) = extra {
        for (k, x) in extra {
            match k.as_str() {
                "content" | "file" => v[k] = x,
                _ => v["meta"][k] = x,
            }
        }
    }
    v
}

pub fn populate(a: &mut App) {
    let chats = [
        (contact(1, "ktor", true), 0),
        (contact(2, "Pavel", true), 2),
        (contact(3, "Ask SimpleX Team", false), 0),
        (group(1, "hospoda", "connected"), 0),
        (group(2, "technologie", "invited"), 0),
    ];
    a.chats = chats
        .iter()
        .filter_map(|(c, n)| Chat::parse(c, *n))
        .collect();
    let ktor = [
        item(
            1,
            "directRcv",
            None,
            90,
            "This conversation is protected by quantum resistant end-to-end encryption.",
            json!({"content": {"type": "rcvDirectE2EEInfo"}}),
        ),
        item(2, "directRcv", None, 31, "Tak co? Funguje to?", json!({})),
        item(
            3,
            "directSnd",
            None,
            30,
            "Už to funguje. Příliš žluťoučký kůň úpěl ďábelské ódy.",
            json!({}),
        ),
        item(
            4,
            "directRcv",
            None,
            29,
            "Tady máš fotku.",
            json!({"file": {"fileId": 1, "fileName": "fotka z výletu.jpg",
             "fileSize": 2_340_000, "fileStatus": {"type": "rcvComplete"}}}),
        ),
        item(
            5,
            "directRcv",
            None,
            28,
            "",
            json!({"file": {"fileId": 2, "fileName": "zápis ze schůze.pdf",
             "fileSize": 182_000, "fileStatus": {"type": "rcvInvitation"}}}),
        ),
        item(
            6,
            "directSnd",
            None,
            2,
            "",
            json!({"file": {"fileId": 3, "fileName": "mapa.png", "fileSize": 812_000,
             "fileStatus": {"type": "sndTransfer", "sndProgress": 40, "sndTotal": 100}},
             "itemStatus": {"type": "sndSent"}}),
        ),
        item(
            7,
            "directSnd",
            None,
            1,
            "Tahle zpráva ještě nedošla.",
            json!({"itemStatus": {"type": "sndNew"}}),
        ),
    ];
    let hospoda = [
        item(
            1,
            "groupRcv",
            Some("Martin"),
            300,
            "Kdo jde dneska?",
            json!({}),
        ),
        item(
            2,
            "groupRcv",
            Some("Pavel"),
            290,
            "Já!\nAle až v osm.",
            json!({}),
        ),
        item(3, "groupSnd", None, 280, "Jdu taky.", json!({})),
    ];
    let pavel = [item(
        1,
        "directRcv",
        None,
        5,
        "Ahoj, máš chvilku?",
        json!({"itemStatus": {"type": "rcvNew"}}),
    )];
    for (id, name, items) in [
        ("@1", "ktor", &ktor[..]),
        ("#1", "hospoda", &hospoda[..]),
        ("@2", "Pavel", &pavel[..]),
    ] {
        let parsed = items.iter().filter_map(|v| Item::parse(v, name)).collect();
        a.history.insert(id.into(), parsed);
    }
    a.note("DEMO: offline, nothing is sent. Try typing, Ctrl+F, Tab after /file, F1 for help.");
}

/// Show a "sent" message locally in demo mode.
pub fn echo(a: &mut App, chat: &str, text: &str) {
    let items = a.history.entry(chat.to_owned()).or_default();
    let id = items.last().map_or(1, |i| i.id + 1);
    if let Some(i) = Item::parse(&item(id, "directSnd", None, 0, text, json!({})), "") {
        items.push(i);
    }
}
