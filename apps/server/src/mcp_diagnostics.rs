//! Opt-in, payload-free diagnostics for the stdio MCP transport.
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs::File,
    io::{self, Write},
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context, Poll},
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

type Log = Option<Arc<Mutex<Recorder>>>;

struct Request {
    tool: Option<String>,
    operation_hash: Option<String>,
}

struct Recorder {
    file: File,
    connection_id: String,
    pending: HashMap<String, Request>,
}

impl Recorder {
    fn emit(&mut self, mut entry: serde_json::Value) {
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        entry["timestamp_ms"] = u64::try_from(timestamp).unwrap_or(u64::MAX).into();
        entry["pid"] = std::process::id().into();
        entry["connection_id"] = self.connection_id.clone().into();
        if let Ok(mut bytes) = serde_json::to_vec(&entry) {
            bytes.push(b'\n');
            let _ = self.file.write_all(&bytes);
        }
    }
}

fn open_log() -> Log {
    if std::env::var("RALLYSMITH_MCP_LOG").as_deref() != Ok("1") {
        return None;
    }
    let open = || -> Result<File, Box<dyn std::error::Error>> {
        let db = super::local_account::database_path()?;
        let directory = db.parent().ok_or("invalid storage directory")?;
        super::private_storage::create(directory)?;
        let path = directory.join("mcp-diagnostics.jsonl");
        if path.exists() {
            super::private_storage::check(&path)?;
        }
        let file = super::platform::private_options()
            .create(true)
            .append(true)
            .open(&path)?;
        super::private_storage::check(&path)?;
        Ok(file)
    };
    match open() {
        Ok(file) => {
            let Ok(connection_id) = super::ids::random() else {
                return None;
            };
            let mut recorder = Recorder {
                file,
                connection_id,
                pending: HashMap::new(),
            };
            let mut start = serde_json::json!({
                "kind":"lifecycle", "event":"startup", "version":env!("CARGO_PKG_VERSION")
            });
            if let Ok(bytes) = std::env::current_exe().and_then(std::fs::read) {
                start["executable_sha256"] = hex::encode(Sha256::digest(bytes)).into();
            }
            recorder.emit(start);
            Some(Arc::new(Mutex::new(recorder)))
        }
        Err(_) => {
            eprintln!("Rallysmith MCP diagnostics unavailable: check private storage permissions");
            None
        }
    }
}

fn safe_name(value: Option<&str>) -> Option<&str> {
    value.filter(|s| {
        !s.is_empty()
            && s.len() <= 96
            && s.bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_/-".contains(&c))
    })
}

fn record(log: &Log, direction: &str, line: &[u8]) {
    let Some(log) = log else { return };
    let Ok(message) = serde_json::from_slice::<serde_json::Value>(line) else {
        return;
    };
    let Some(object) = message.as_object() else {
        return;
    };
    let method = safe_name(object.get("method").and_then(|v| v.as_str()));
    let kind = if method.is_some() {
        if object.contains_key("id") {
            "request"
        } else {
            "notification"
        }
    } else if object.contains_key("id") {
        "response"
    } else {
        return;
    };
    let Ok(mut recorder) = log.lock() else { return };
    let mut entry = serde_json::json!({
        "direction": direction, "kind": kind
    });
    let key = if let Some(id) = object.get("id").filter(|v| v.is_number()) {
        entry["id"] = id.clone();
        Some(format!("n:{id}"))
    } else if let Some(id) = object.get("id").and_then(|v| v.as_str()) {
        let hash = hex::encode(Sha256::digest(id.as_bytes()));
        entry["id_hash"] = hash.clone().into();
        Some(format!("s:{hash}"))
    } else {
        None
    };
    if let Some(method) = method {
        entry["method"] = method.into();
        let mut request = Request {
            tool: None,
            operation_hash: None,
        };
        if method == "tools/call" {
            if let Some(tool) = safe_name(message.pointer("/params/name").and_then(|v| v.as_str()))
            {
                entry["tool"] = tool.into();
                request.tool = Some(tool.to_owned());
                if matches!(
                    tool,
                    "send_message"
                        | "get_send_status"
                        | "check_send_payload"
                        | "recover_send"
                        | "cancel_pending_send"
                ) {
                    let args = message.pointer("/params/arguments");
                    let ids = args.and_then(|a| {
                        Some((
                            a.get("message_id")?.as_str()?,
                            a.get("dedupe_key")?.as_str()?,
                        ))
                    });
                    if let Some((message_id, dedupe)) =
                        ids.filter(|(m, d)| super::ids::valid(m) && super::ids::valid(d))
                    {
                        // Hash only validated opaque operation UUIDs, never text,
                        // project/participant IDs, credentials or the payload.
                        let hash =
                            hex::encode(Sha256::digest(format!("send:{message_id}:{dedupe}")));
                        entry["operation_hash"] = hash.clone().into();
                        request.operation_hash = Some(hash);
                    }
                }
            }
        }
        if kind == "request" && recorder.pending.len() < 1024 {
            if let Some(key) = &key {
                recorder
                    .pending
                    .insert(format!("{direction}:{key}"), request);
            }
        }
    }
    if kind == "response" {
        if let Some(key) = &key {
            let origin = if direction == "out" { "in" } else { "out" };
            if let Some(request) = recorder.pending.remove(&format!("{origin}:{key}")) {
                if let Some(tool) = request.tool {
                    entry["tool"] = tool.into();
                }
                if let Some(hash) = request.operation_hash {
                    entry["operation_hash"] = hash.into();
                }
            }
        }
        entry["error"] = (object.contains_key("error")
            || message.pointer("/result/isError").and_then(|v| v.as_bool()) == Some(true))
        .into();
        if let Some(code) = message.pointer("/error/code").and_then(|v| v.as_i64()) {
            entry["error_code"] = code.into();
        }
        let tool_result = message
            .pointer("/result/content/0/text")
            .and_then(|v| v.as_str())
            .and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok());
        if let Some(code) = tool_result
            .as_ref()
            .and_then(|v| v.get("code").and_then(|c| c.as_str()))
            .filter(|c| {
                matches!(
                    *c,
                    "review_pending"
                        | "review_unavailable"
                        | "review_wait_timed_out"
                        | "review_wait_cancelled"
                        | "changes_requested"
                        | "owner_approval_required"
                        | "join_unavailable"
                        | "unauthorized"
                        | "chat_not_bound"
                        | "missing_host_identity"
                        | "unexpected_client"
                        | "invalid_request"
                        | "invalid_destination"
                        | "not_found_or_unauthorized"
                        | "dedupe_conflict"
                        | "message_id_conflict"
                        | "invalid_reply_reference"
                        | "artifact_scope_denied"
                )
            })
        {
            entry["result_code"] = code.into();
        }
        if direction == "out"
            && entry["result_code"] == "review_unavailable"
            && let Some(detail) = tool_result
                .as_ref()
                .and_then(|value| value.get("diagnostic"))
            && let Some(step) = safe_name(detail.get("step").and_then(|value| value.as_str()))
        {
            entry["review_step"] = step.into();
            if let Some(kind) = safe_name(detail.get("io_kind").and_then(|value| value.as_str())) {
                entry["review_io_kind"] = kind.into();
            }
            for key in ["storage_step", "storage_check"] {
                if let Some(value) = safe_name(detail.get(key).and_then(|value| value.as_str())) {
                    entry[key] = value.into();
                }
            }
            for key in ["os_error", "sqlite_error"] {
                if let Some(code) = detail.get(key).and_then(|value| value.as_i64()) {
                    entry[key] = code.into();
                }
            }
        }
        if let Some(state) = tool_result
            .and_then(|v| v.get("state").and_then(|s| s.as_str()).map(str::to_owned))
            .filter(|s| {
                matches!(
                    s.as_str(),
                    "stored"
                        | "existing"
                        | "pending"
                        | "decision_recorded"
                        | "cancelled"
                        | "matches_stored"
                        | "received"
                        | "acknowledged"
                )
            })
        {
            entry["result_state"] = state.into();
        }
    }
    recorder.emit(entry);
}

struct Framer {
    log: Log,
    direction: &'static str,
    buffer: Vec<u8>,
    overflow: bool,
    ended: bool,
}
impl Framer {
    fn new(log: Log, direction: &'static str) -> Self {
        Self {
            log,
            direction,
            buffer: Vec::new(),
            overflow: false,
            ended: false,
        }
    }
    fn end(&mut self, event: &str, error: Option<io::ErrorKind>) {
        if self.ended {
            return;
        }
        self.ended = true;
        if let Some(log) = &self.log {
            if let Ok(mut recorder) = log.lock() {
                let mut entry = serde_json::json!({"kind":"lifecycle","event":event});
                if let Some(kind) = error {
                    entry["io_error_kind"] = format!("{kind:?}").into();
                }
                recorder.emit(entry);
            }
        }
    }
    fn push(&mut self, data: &[u8]) {
        if self.log.is_none() {
            return;
        }
        for &byte in data {
            if byte == b'\n' {
                if !self.overflow {
                    record(&self.log, self.direction, &self.buffer);
                }
                self.buffer.clear();
                self.overflow = false;
            } else if self.buffer.len() < 2_097_152 && !self.overflow {
                self.buffer.push(byte);
            } else {
                self.buffer.clear();
                self.overflow = true;
            }
        }
    }
}

pub struct Reader<R> {
    inner: R,
    frames: Framer,
}
impl<R: AsyncRead + Unpin> AsyncRead for Reader<R> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let start = buf.filled().len();
        match Pin::new(&mut self.inner).poll_read(cx, buf) {
            Poll::Ready(Ok(())) => {
                self.frames.push(&buf.filled()[start..]);
                if buf.filled().len() == start && buf.remaining() > 0 {
                    self.frames.end("stdin_eof", None);
                }
                Poll::Ready(Ok(()))
            }
            Poll::Ready(Err(error)) => {
                self.frames.end("stdin_error", Some(error.kind()));
                Poll::Ready(Err(error))
            }
            other => other,
        }
    }
}
pub struct Writer<W> {
    inner: W,
    frames: Framer,
}
impl<W: AsyncWrite + Unpin> AsyncWrite for Writer<W> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        data: &[u8],
    ) -> Poll<io::Result<usize>> {
        match Pin::new(&mut self.inner).poll_write(cx, data) {
            Poll::Ready(Ok(n)) => {
                self.frames.push(&data[..n]);
                Poll::Ready(Ok(n))
            }
            Poll::Ready(Err(error)) => {
                self.frames.end("stdout_error", Some(error.kind()));
                Poll::Ready(Err(error))
            }
            other => other,
        }
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let result = Pin::new(&mut self.inner).poll_flush(cx);
        if let Poll::Ready(Err(error)) = &result {
            self.frames.end("stdout_error", Some(error.kind()));
        }
        result
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let result = Pin::new(&mut self.inner).poll_shutdown(cx);
        match &result {
            Poll::Ready(Ok(())) => self.frames.end("stdout_shutdown", None),
            Poll::Ready(Err(error)) => self.frames.end("stdout_error", Some(error.kind())),
            _ => {}
        }
        result
    }
}

pub fn stdio() -> (Reader<tokio::io::Stdin>, Writer<tokio::io::Stdout>) {
    let log = open_log();
    (
        Reader {
            inner: tokio::io::stdin(),
            frames: Framer::new(log.clone(), "in"),
        },
        Writer {
            inner: tokio::io::stdout(),
            frames: Framer::new(log, "out"),
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    struct Fixture {
        directory: std::path::PathBuf,
        log: Log,
    }
    impl Fixture {
        fn new() -> Self {
            let directory = std::env::temp_dir().canonicalize().unwrap().join(format!(
                "rs-diagnostics-{}",
                super::super::ids::random().unwrap()
            ));
            super::super::private_storage::create_new(&directory).unwrap();
            let file = super::super::platform::private_options()
                .create_new(true)
                .write(true)
                .open(directory.join("events.jsonl"))
                .unwrap();
            Self {
                directory,
                log: Some(Arc::new(Mutex::new(Recorder {
                    file,
                    connection_id: super::super::ids::random().unwrap(),
                    pending: HashMap::new(),
                }))),
            }
        }
        fn entries(&self) -> Vec<Value> {
            std::fs::read_to_string(self.directory.join("events.jsonl"))
                .unwrap()
                .lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect()
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            self.log.take();
            std::fs::remove_dir_all(&self.directory).unwrap();
        }
    }

    #[test]
    fn bidirectional_rpc_ids_and_string_ids_do_not_mix_requests() {
        let fixture = Fixture::new();
        let call = json!({"jsonrpc":"2.0", "id":"private-rpc-marker", "method":"tools/call",
            "params":{"name":"send_message", "arguments":{"body":"private-body-marker"}}});
        record(&fixture.log, "in", call.to_string().as_bytes());
        record(
            &fixture.log,
            "out",
            json!({"id":"private-rpc-marker", "method":"elicitation/create"})
                .to_string()
                .as_bytes(),
        );
        record(
            &fixture.log,
            "in",
            json!({"id":"private-rpc-marker", "result":{"action":"accept"}})
                .to_string()
                .as_bytes(),
        );
        record(&fixture.log, "out", json!({"id":"private-rpc-marker", "result":{"content":[{"type":"text","text":"{\"ok\":false,\"code\":\"unauthorized\"}"}],"isError":true}}).to_string().as_bytes());
        let entries = fixture.entries();
        assert!(entries[2].get("tool").is_none());
        assert_eq!(entries[3]["tool"], "send_message");
        assert_eq!(entries[3]["result_code"], "unauthorized");
        assert_eq!(entries[0]["id_hash"], entries[3]["id_hash"]);
        let encoded = serde_json::to_string(&entries).unwrap();
        assert!(!encoded.contains("private-rpc-marker"));
        assert!(!encoded.contains("private-body-marker"));
    }

    #[test]
    fn framing_recovers_after_oversized_line_without_recording_partial_payload() {
        let fixture = Fixture::new();
        let mut frames = Framer::new(fixture.log.clone(), "in");
        frames.push(&vec![b'x'; 2_097_153]);
        assert!(frames.buffer.is_empty());
        frames.push(b"\n{\"id\":7,\"method\":\"tools/");
        assert!(fixture.entries().is_empty());
        frames.push(b"list\"}\n");
        let entries = fixture.entries();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0]["method"], "tools/list");
    }

    #[tokio::test]
    async fn flush_only_failure_records_error_kind_without_error_text() {
        use tokio::io::AsyncWriteExt;
        struct FlushFailure;
        impl AsyncWrite for FlushFailure {
            fn poll_write(
                self: Pin<&mut Self>,
                _: &mut Context<'_>,
                bytes: &[u8],
            ) -> Poll<io::Result<usize>> {
                Poll::Ready(Ok(bytes.len()))
            }
            fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
                Poll::Ready(Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "private-flush-error-marker",
                )))
            }
            fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
                Poll::Ready(Ok(()))
            }
        }
        let fixture = Fixture::new();
        let mut writer = Writer {
            inner: FlushFailure,
            frames: Framer::new(fixture.log.clone(), "out"),
        };
        assert!(writer.flush().await.is_err());
        drop(writer);
        let entries = fixture.entries();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0]["event"], "stdout_error");
        assert_eq!(entries[0]["io_error_kind"], "BrokenPipe");
        assert!(
            !serde_json::to_string(&entries)
                .unwrap()
                .contains("private-flush-error-marker")
        );
    }

    #[tokio::test]
    async fn eof_and_broken_output_are_recorded_without_error_text() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let fixture = Fixture::new();
        let mut reader = Reader {
            inner: tokio::io::empty(),
            frames: Framer::new(fixture.log.clone(), "in"),
        };
        assert_eq!(reader.read(&mut [0]).await.unwrap(), 0);
        assert_eq!(reader.read(&mut [0]).await.unwrap(), 0);
        let (inner, peer) = tokio::io::duplex(8);
        drop(peer);
        let mut writer = Writer {
            inner,
            frames: Framer::new(fixture.log.clone(), "out"),
        };
        assert!(writer.write_all(b"not-written-marker").await.is_err());
        drop(reader);
        drop(writer);
        let entries = fixture.entries();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0]["event"], "stdin_eof");
        assert_eq!(entries[1]["event"], "stdout_error");
        assert!(entries[1].get("io_error_kind").is_some());
        assert!(
            !serde_json::to_string(&entries)
                .unwrap()
                .contains("not-written-marker")
        );
    }
}
