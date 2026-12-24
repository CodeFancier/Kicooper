//! A single, explicitly paired local Kiro window. No Kiro credentials, HTTP
//! endpoints or project paths cross this connection. Never reconnect a socket
//! or retry a turn: the IDE may already have accepted the previous prompt.
use crate::{Checked, app_identity, runtime_log::RuntimeLog};
use serde_json::{Value, json};
use std::{
    net::Ipv4Addr,
    path::{Path, PathBuf},
    time::Duration,
};
use subtle::ConstantTimeEq;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpStream,
    sync::{mpsc, oneshot, watch},
    time::timeout,
};
use uuid::Uuid;

const PAIR: &str = "无法连接 Kiro 扩展，请在 IDE 中重新配对";
const ACCOUNT: &str = "无法确认 Kiro APP 账户，请先在 IDE 中同步用量";
pub(crate) const CHANGED: &str = "Kiro APP 账户记录已变化或无法读取，请重新配对";
pub(crate) const CLOSED: &str = "Kiro APP bridge disconnected";
pub(crate) const DECLINED: &str = "Kiro APP request declined";
pub(crate) const TIMEOUT: &str = "Kiro APP timeout";
pub(crate) const TOOLS: &str = "Kiro APP tool output is not supported";
const FAILED: &str = "Kiro APP could not confirm a text reply";
const OUTPUT_LIMIT: usize = 4 * 1024 * 1024;

pub(crate) fn plain_text(text: &str) -> bool {
    text.len() <= 64 * 1024
        && !text.contains("#[[")
        && !text.chars().any(|c| {
            matches!(c, '\0'..='\u{8}' | '\u{b}' | '\u{c}' |
           '\u{e}'..='\u{1f}' | '\u{7f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}

type Socket = BufReader<TcpStream>;
struct Turn {
    text: String,
    reply: oneshot::Sender<Checked<String>>,
}

#[derive(Clone)]
pub(crate) struct Bridge(mpsc::Sender<Turn>);

async fn send(socket: &mut Socket, frame: Value) -> Checked<()> {
    let mut bytes = serde_json::to_vec(&frame).map_err(|_| CLOSED)?;
    bytes.push(b'\n');
    socket.get_mut().write_all(&bytes).await.map_err(|_| CLOSED)
}

async fn receive(socket: &mut Socket, limit: u64) -> Checked<Value> {
    let mut bytes = Vec::new();
    socket
        .take(limit)
        .read_until(b'\n', &mut bytes)
        .await
        .map_err(|_| CLOSED)?;
    if bytes.last() != Some(&b'\n') {
        return Err(CLOSED);
    }
    serde_json::from_slice(&bytes).map_err(|_| CLOSED)
}

async fn pair(code: &str) -> Checked<Socket> {
    let mut parts = code.split(':');
    let (Some("KCP1"), Some(port), Some(key), Some(proof), None) = (
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
    ) else {
        return Err(PAIR);
    };
    let valid = |s: &str| {
        s.len() == 32
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    };
    let port = port
        .parse::<u16>()
        .ok()
        .filter(|p| *p >= 1024 && p.to_string() == port)
        .ok_or(PAIR)?;
    if !valid(key) || !valid(proof) || key == proof {
        return Err(PAIR);
    }
    let mut socket = BufReader::new(
        TcpStream::connect((Ipv4Addr::LOCALHOST, port))
            .await
            .map_err(|_| PAIR)?,
    );
    // The other half of the pairing code is never sent to the listening port.
    // Even a recycled port cannot obtain a prompt by simply echoing our key.
    send(&mut socket, json!({"type":"hello","key":key})).await?;
    let frame = receive(&mut socket, 1024).await?;
    let returned = frame["proof"].as_str().ok_or(PAIR)?;
    if frame["type"] != "ready" || !bool::from(proof.as_bytes().ct_eq(returned.as_bytes())) {
        return Err(PAIR);
    }
    Ok(socket)
}

async fn exchange(
    socket: &mut Socket,
    text: &str,
    config: &Path,
    account: &app_identity::Account,
) -> Checked<String> {
    let id = Uuid::new_v4().simple().to_string();
    send(socket, json!({"type":"prompt","id":id,"text":text})).await?;
    let mut frame = receive(socket, 1024).await?;
    let approved = frame["type"] == "approved" && frame["id"] == id;
    if approved {
        // The user can change accounts while the confirmation is on screen.
        // Only release this exact turn to the IDE after checking again.
        if app_identity::account(config).await.as_ref() != Some(account) {
            return Err(CHANGED);
        }
        send(socket, json!({"type":"submit","id":id})).await?;
        // A JSON escape can expand a byte to six characters.
        frame = receive(socket, (6 * OUTPUT_LIMIT + 1024) as u64).await?;
    }
    if frame["id"] != id {
        return Err(CLOSED);
    }
    match frame["type"].as_str() {
        Some("result") if approved => frame["text"]
            .as_str()
            .filter(|s| s.len() <= OUTPUT_LIMIT && !s.trim().is_empty())
            .map(str::to_owned)
            .ok_or(FAILED),
        Some("error") => Err(match frame["reason"].as_str() {
            Some("declined") => DECLINED,
            Some("timeout") => TIMEOUT,
            Some("tools") => TOOLS,
            _ => FAILED,
        }),
        _ => Err(CLOSED),
    }
}

impl Bridge {
    pub(crate) async fn connect(
        config: PathBuf,
        code: &str,
        stop: watch::Sender<bool>,
        log: RuntimeLog,
    ) -> Checked<Self> {
        let account = app_identity::account(&config).await.ok_or(ACCOUNT)?;
        let mut socket = timeout(Duration::from_secs(5), pair(code))
            .await
            .ok()
            .and_then(Result::ok)
            .ok_or(PAIR)?;
        let (tx, mut rx) = mpsc::channel::<Turn>(1);
        let mut cancel = stop.subscribe();
        tokio::spawn(async move {
            let unchanged =
                || async { app_identity::account(&config).await.as_ref() == Some(&account) };
            let run = async {
                loop {
                    let mut turn = tokio::select! {
                        biased;
                        // While idle, EOF or unsolicited data invalidates pairing.
                        _ = socket.fill_buf() => break,
                        next = rx.recv() => match next { Some(t) => t, None => return },
                        _ = tokio::time::sleep(Duration::from_secs(30)) => {
                            if unchanged().await { continue; }
                            log.warn(CHANGED);
                            break;
                        }
                    };
                    if !unchanged().await {
                        log.warn(CHANGED);
                        let _ = turn.reply.send(Err(CHANGED));
                        break;
                    }
                    let result = tokio::select! {
                        biased;
                        // An abandoned request must never feed a subsequent one.
                        _ = turn.reply.closed() => break,
                        reply = timeout(Duration::from_secs(285), exchange(&mut socket, &turn.text, &config, &account)) =>
                            reply.unwrap_or(Err(TIMEOUT)),
                    };
                    if matches!(result, Err(CHANGED)) || (result.is_ok() && !unchanged().await) {
                        log.warn(CHANGED);
                        let _ = turn.reply.send(Err(CHANGED));
                        break;
                    }
                    let fatal = !matches!(result, Ok(_) | Err(DECLINED));
                    if turn.reply.send(result).is_err() || fatal {
                        break;
                    }
                }
                stop.send_replace(true);
            };
            tokio::select! { biased; _ = cancel.changed() => (), _ = run => () }
        });
        Ok(Self(tx))
    }

    pub(crate) async fn prompt(&self, text: String) -> Checked<String> {
        let (reply, rx) = oneshot::channel();
        self.0.try_send(Turn { text, reply }).map_err(|_| CLOSED)?;
        rx.await.unwrap_or(Err(CLOSED))
    }
}
