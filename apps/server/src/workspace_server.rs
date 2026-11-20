//! On-demand local workspace app for the trusted owner.
//!
//! Loopback only, one request per connection, bounded request sizes. A per-launch secret in the
//! printed link becomes an HttpOnly SameSite=Strict cookie; writes also need a per-launch CSRF
//! header, and every request must carry the exact loopback Host (and Origin, when present).
//! The process remains running until explicitly stopped or an error occurs. Nothing is installed.
use super::*;
use crate::ui_terminal::{UiTerminal, paint, terminal_colors};
use std::io::Read;
use std::net::{TcpListener, TcpStream};
use std::process::{Child, Command, Stdio};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Receiver, TryRecvError},
};
use std::time::{Duration, Instant};

const MAX_HEAD: usize = 16 * 1024;
const MAX_BODY: usize = 64 * 1024;
const REQUEST_DEADLINE: Duration = Duration::from_secs(2);
const MAX_CONNECTIONS: usize = 16;
const DESKTOP_STARTUP_DEADLINE: Duration = Duration::from_secs(30);
struct Session {
    origin: String,
    host: String,
    token: String,
    csrf: String,
    cookie_name: String,
}
struct Request {
    method: String,
    target: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

fn secret() -> Result<String, Failure> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|_| "secret unavailable")?;
    Ok(hex::encode(bytes))
}
/// Length-checked comparison that does not stop at the first differing byte.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
}
fn header<'a>(request: &'a Request, name: &str) -> Option<&'a str> {
    request
        .headers
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.as_str())
}
fn cookie<'a>(request: &'a Request, name: &str) -> Option<&'a str> {
    header(request, "cookie")?
        .split(';')
        .filter_map(|part| part.trim().split_once('='))
        .find(|(k, _)| *k == name)
        .map(|(_, v)| v)
}

// Nonblocking sockets let shutdown cancel a worker promptly on Windows as well as Unix.
// A read/write timeout on a blocking cloned socket can delay shutdown until that timeout.
fn read_before(stream: &mut TcpStream, buffer: &mut [u8], deadline: Instant) -> Option<usize> {
    loop {
        let remaining = deadline.checked_duration_since(Instant::now())?;
        match stream.read(buffer) {
            Ok(count) => return Some(count),
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(remaining.min(Duration::from_millis(10)));
            }
            Err(_) => return None,
        }
    }
}

fn read_request(stream: &mut TcpStream) -> Option<Request> {
    let deadline = Instant::now() + REQUEST_DEADLINE;
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 4096];
    let end = loop {
        let n = read_before(stream, &mut chunk, deadline)?;
        if n == 0 {
            return None;
        }
        buffer.extend_from_slice(&chunk[..n]);
        if let Some(i) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
            if i > MAX_HEAD {
                return None;
            }
            break i;
        }
        if buffer.len() > MAX_HEAD {
            return None;
        }
    };
    let head = std::str::from_utf8(&buffer[..end]).ok()?;
    let mut lines = head.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let method = first.next()?.to_owned();
    let target = first.next()?.to_owned();
    let headers: Vec<(String, String)> = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_owned()))
        .collect();
    let length: usize = match headers.iter().find(|(k, _)| k == "content-length") {
        Some((_, v)) => v.parse().ok()?,
        None => 0,
    };
    if length > MAX_BODY {
        return None;
    }
    let mut body = buffer[end + 4..].to_vec();
    while body.len() < length {
        let n = read_before(stream, &mut chunk, deadline)?;
        if n == 0 {
            return None;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    body.truncate(length);
    Some(Request {
        method,
        target,
        headers,
        body,
    })
}

fn respond(
    stream: &mut TcpStream,
    status: &str,
    kind: &str,
    extra: &[(&str, String)],
    body: &[u8],
) {
    let mut head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nX-Frame-Options: DENY\r\nCross-Origin-Resource-Policy: same-origin\r\nConnection: close\r\n",
        body.len()
    );
    for (name, value) in extra {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    let deadline = Instant::now() + REQUEST_DEADLINE;
    for mut remaining in [head.as_bytes(), body] {
        while !remaining.is_empty() {
            let Some(timeout) = deadline.checked_duration_since(Instant::now()) else {
                return;
            };
            match stream.write(remaining) {
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(timeout.min(Duration::from_millis(10)));
                }
                Ok(0) | Err(_) => return,
                Ok(count) => remaining = &remaining[count..],
            }
        }
    }
}
fn json_response(stream: &mut TcpStream, status: &str, value: &Value) {
    respond(
        stream,
        status,
        "application/json; charset=utf-8",
        &[],
        value.to_string().as_bytes(),
    );
}

/// Handles one connection. Returns true when the owner asked the app to stop.
fn handle(mut stream: TcpStream, session: &Session) -> bool {
    let Some(request) = read_request(&mut stream) else {
        respond(
            &mut stream,
            "400 Bad Request",
            "text/plain",
            &[],
            b"Bad request",
        );
        return false;
    };
    // Exact loopback Host defeats DNS rebinding; a foreign Origin is never accepted.
    if header(&request, "host") != Some(session.host.as_str())
        || header(&request, "origin").is_some_and(|o| o != session.origin)
    {
        respond(
            &mut stream,
            "403 Forbidden",
            "text/plain",
            &[],
            b"Forbidden",
        );
        return false;
    }
    let (path, query) = request
        .target
        .split_once('?')
        .unwrap_or((request.target.as_str(), ""));
    let signed_in = cookie(&request, &session.cookie_name).is_some_and(|v| same(v, &session.token));
    let write_ok = signed_in
        && header(&request, "x-rallysmith-csrf").is_some_and(|v| same(v, &session.csrf))
        && header(&request, "content-type")
            .is_some_and(|v| v.split(';').next() == Some("application/json"));
    match (request.method.as_str(), path) {
        ("GET", "/")
            if query
                .strip_prefix("k=")
                .is_some_and(|k| same(k, &session.token)) =>
        {
            respond(
                &mut stream,
                "303 See Other",
                "text/plain",
                &[
                    ("Location", "/".into()),
                    (
                        "Set-Cookie",
                        format!(
                            "{}={}; HttpOnly; SameSite=Strict; Path=/",
                            session.cookie_name, session.token
                        ),
                    ),
                ],
                b"",
            );
        }
        ("GET", route)
            if signed_in
                && (matches!(route, "/" | "/projects" | "/archived")
                    || route.starts_with("/projects/")) =>
        {
            match workspace_data("served").and_then(|data| {
                page(
                    &data,
                    &json!({"mode":"served","csrf":session.csrf}),
                    "'self'",
                )
            }) {
                Ok((html, nonce)) => respond(
                    &mut stream,
                    "200 OK",
                    "text/html; charset=utf-8",
                    &[(
                        "Content-Security-Policy",
                        format!(
                            "default-src 'none'; script-src 'nonce-{nonce}'; style-src 'unsafe-inline'; img-src data:; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"
                        ),
                    )],
                    html.as_bytes(),
                ),
                Err(_) => respond(
                    &mut stream,
                    "500 Internal Server Error",
                    "text/plain",
                    &[],
                    b"Workspace unavailable",
                ),
            }
        }
        ("GET", "/api/workspace") if signed_in => match workspace_data("served") {
            Ok(data) => json_response(&mut stream, "200 OK", &data),
            Err(_) => json_response(
                &mut stream,
                "500 Internal Server Error",
                &error("workspace_unavailable"),
            ),
        },
        ("GET", route) if signed_in && route.starts_with("/api/messages/") => {
            let message_path = route["/api/messages/".len()..].split_once('/');
            match message_path {
                Some((project, message)) if ids::valid(project) && ids::valid(message) => {
                    match workspace_message_body(project, message) {
                        Ok(Some(body)) => {
                            json_response(&mut stream, "200 OK", &json!({"body":body}))
                        }
                        Ok(None) => json_response(
                            &mut stream,
                            "404 Not Found",
                            &error("message_unavailable"),
                        ),
                        Err(_) => json_response(
                            &mut stream,
                            "500 Internal Server Error",
                            &error("message_unavailable"),
                        ),
                    }
                }
                _ => json_response(&mut stream, "400 Bad Request", &error("invalid_request")),
            }
        }
        ("GET", "/api/activity") if signed_in => match activity::page(query, &session.token) {
            Ok(value) => json_response(&mut stream, "200 OK", &value),
            Err(_) => json_response(
                &mut stream,
                "500 Internal Server Error",
                &error("activity_unavailable"),
            ),
        },
        ("POST", "/api/task" | "/api/task/create" | "/api/archive" | "/api/team/remove-member")
            if write_ok =>
        {
            let result = match path {
                "/api/task/create" => serde_json::from_slice(&request.body)
                    .map_or_else(|_| Ok(error("invalid_request")), owner_record),
                "/api/archive" => serde_json::from_slice(&request.body)
                    .map_or_else(|_| Ok(error("invalid_request")), admin::set_archive),
                "/api/team/remove-member" => serde_json::from_slice(&request.body)
                    .map_or_else(|_| Ok(error("invalid_request")), admin::remove_member),
                _ => serde_json::from_slice(&request.body)
                    .map_or_else(|_| Ok(error("invalid_request")), owner_update),
            };
            match result {
                Ok(value) => json_response(&mut stream, "200 OK", &value),
                Err(_) => json_response(
                    &mut stream,
                    "500 Internal Server Error",
                    &error("storage_failure"),
                ),
            }
        }
        ("POST", "/api/stop") if write_ok => {
            json_response(
                &mut stream,
                "200 OK",
                &json!({"ok":true,"state":"stopping"}),
            );
            return true;
        }
        _ if !signed_in => respond(
            &mut stream,
            "401 Unauthorized",
            "text/plain",
            &[],
            b"Open the app from the link printed by rallysmith --web.",
        ),
        ("POST", _) => respond(
            &mut stream,
            "403 Forbidden",
            "text/plain",
            &[],
            b"Forbidden",
        ),
        _ => respond(
            &mut stream,
            "404 Not Found",
            "text/plain",
            &[],
            b"Not found",
        ),
    }
    false
}

fn startup_message(origin: &str, url: &str, open: bool, colors: bool) -> String {
    let opening = if open {
        "Opening your browser…\n\n"
    } else {
        ""
    };
    let instruction = if open {
        "If the browser doesn’t open, use this access link:"
    } else {
        "Open this link in your browser:"
    };
    format!(
        "{}\n\n  Address:        {}\n\n{opening}{}\n\n{instruction}\n{}\n",
        paint("Rallysmith UI is running", "1;32", colors),
        paint(&format!("{origin}/"), "36", colors),
        "Keep this window open.\n\nStop the UI from the browser.",
        paint(url, "36", colors),
    )
}

#[derive(Clone, Copy)]
enum DashboardStatus {
    Starting,
    Running,
}

impl DashboardStatus {
    fn label(self) -> &'static str {
        match self {
            Self::Starting => "Rallysmith UI is starting",
            Self::Running => "Rallysmith UI is running",
        }
    }

    fn color(self) -> &'static str {
        match self {
            Self::Starting => "1;33",
            Self::Running => "1;32",
        }
    }
}

fn dashboard_screen(mode: &str, status: DashboardStatus, detail: &str, colors: bool) -> String {
    format!(
        "\n  {}  {}\n  {}\n\n  {}\n\n{detail}\n\n  {}\n\n  {}\n",
        paint("RALLYSMITH", "1;33", colors),
        paint(mode, "2", colors),
        paint("──────────────────────────────────────", "2", colors),
        paint(status.label(), status.color(), colors),
        paint("──────────────────────────────────────", "2", colors),
        paint("Q  Quit", "1;33", colors),
    )
}

fn show_desktop_status(terminal: &UiTerminal, status: DashboardStatus) -> std::io::Result<()> {
    if terminal.interactive() {
        let colors = terminal_colors(terminal.supports_colors());
        let detail = match status {
            DashboardStatus::Starting => "  Opening the desktop dashboard…",
            DashboardStatus::Running => "  Close the Rallysmith window or quit here.",
        };
        print!(
            "\x1b[2J\x1b[H{}",
            dashboard_screen("Desktop dashboard", status, detail, colors)
        );
    } else {
        println!("{} (desktop).", status.label());
        if matches!(status, DashboardStatus::Running) {
            println!("Close the Rallysmith window or use Stop app to end the session.");
        }
    }
    std::io::stdout().flush()
}

fn listen(port: u16) -> Result<(TcpListener, Arc<Session>), Failure> {
    let listener = TcpListener::bind(("127.0.0.1", port))
        .map_err(|error| format!("Cannot start Rallysmith UI on 127.0.0.1:{port}: {error}"))?;
    let port = listener.local_addr()?.port();
    let session = Arc::new(Session {
        origin: format!("http://127.0.0.1:{port}"),
        host: format!("127.0.0.1:{port}"),
        token: secret()?,
        csrf: secret()?,
        // Cookie jars ignore TCP ports, so distinct listeners need distinct names.
        cookie_name: format!("rs_session_{port}"),
    });
    listener.set_nonblocking(true)?;
    Ok((listener, session))
}

fn access_url(session: &Session) -> String {
    format!("{}/?k={}", session.origin, session.token)
}

pub(super) fn serve_web(open: bool, port: u16) -> Result<(), Failure> {
    let (listener, session) = listen(port)?;
    let url = access_url(&session);
    let console = UiTerminal::new()?;
    let interactive = console.interactive();
    let colors = terminal_colors(console.supports_colors());
    if interactive {
        let detail = format!("  Private browser link\n  {}", paint(&url, "36", colors));
        print!(
            "{}",
            dashboard_screen("Web dashboard", DashboardStatus::Running, &detail, colors)
        );
    } else {
        print!("{}", startup_message(&session.origin, &url, open, colors));
    }
    std::io::stdout().flush()?;
    if open {
        if platform::open_browser(&url).is_err() {
            eprintln!("Could not open the browser. Open the private access link printed above.");
        }
    }
    run(listener, session, || Ok(console.quit_requested()?))?;
    drop(console);
    if !interactive {
        println!("{}", paint("Rallysmith UI stopped.", "2", colors));
    }
    Ok(())
}

struct DesktopWindow(Child);

impl Drop for DesktopWindow {
    fn drop(&mut self) {
        drop(self.0.stdin.take());
        let deadline = Instant::now() + Duration::from_secs(3);
        while let Ok(None) = self.0.try_wait() {
            if Instant::now() >= deadline {
                let _ = self.0.kill();
                let _ = self.0.wait();
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    }
}

fn read_desktop_ready(mut output: impl Read) -> Result<(), &'static str> {
    let mut frame = [0; 6];
    if output.read_exact(&mut frame).is_err() || &frame != b"ready\n" {
        return Err("Rallysmith desktop did not return a valid startup confirmation");
    }
    Ok(())
}

fn desktop_ready(
    result: &Receiver<Result<(), &'static str>>,
    deadline: Instant,
    now: Instant,
) -> Result<bool, Failure> {
    match result.try_recv() {
        Ok(result) => Ok(result.map(|()| true)?),
        Err(TryRecvError::Empty) if now < deadline => Ok(false),
        Err(TryRecvError::Empty) => {
            Err("Rallysmith desktop did not confirm startup within 30 seconds".into())
        }
        Err(TryRecvError::Disconnected) => {
            Err("Rallysmith desktop startup check disconnected".into())
        }
    }
}

pub(super) fn serve_desktop() -> Result<(), Failure> {
    let server = std::env::current_exe()?.canonicalize()?;
    let directory = server
        .parent()
        .ok_or("Cannot locate the Rallysmith package")?;
    let executable = directory.join(format!(
        "rallysmith-desktop{}",
        std::env::consts::EXE_SUFFIX
    ));
    let metadata = executable.symlink_metadata().map_err(|error| {
        format!("Cannot find the companion Rallysmith desktop executable: {error}. Build the desktop app or install a package that includes it.")
    })?;
    if !metadata.is_file() || executable.canonicalize()?.parent() != Some(directory) {
        return Err("Invalid companion Rallysmith desktop executable".into());
    }
    let (listener, session) = listen(0)?;
    let console = UiTerminal::new()?;
    show_desktop_status(&console, DashboardStatus::Starting)?;
    let mut window = DesktopWindow(
        Command::new(executable)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|error| format!("Cannot start the Rallysmith desktop window: {error}"))?,
    );
    // Send the launch secret through the private pipe, keeping it out of logs and argv.
    let pipe = window
        .0
        .stdin
        .as_mut()
        .ok_or("Desktop session pipe unavailable")?;
    writeln!(pipe, "{}", access_url(&session))?;
    let output = window
        .0
        .stdout
        .take()
        .ok_or("Desktop startup pipe unavailable")?;
    let (publish, startup) = mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("rallysmith-desktop-startup".into())
        .spawn(move || {
            let _ = publish.send(read_desktop_ready(output));
        })?;
    let deadline = Instant::now() + DESKTOP_STARTUP_DEADLINE;
    let mut ready = false;
    run(listener, session, || {
        if console.quit_requested()? {
            return Ok(true);
        }
        let status = window.0.try_wait()?;
        if let Some(status) = status
            && !status.success()
        {
            return Err(format!("Rallysmith desktop exited with {status}. Check that the platform webview is installed.").into());
        }
        if !ready {
            ready = desktop_ready(&startup, deadline, Instant::now())?;
            if ready && status.is_none() {
                show_desktop_status(&console, DashboardStatus::Running)?;
            }
        }
        Ok(ready && status.is_some())
    })
}

fn run(
    listener: TcpListener,
    session: Arc<Session>,
    mut quit_requested: impl FnMut() -> Result<bool, Failure>,
) -> Result<(), Failure> {
    let stopping = Arc::new(AtomicBool::new(false));
    let mut workers: Vec<(std::thread::JoinHandle<()>, TcpStream)> = Vec::new();
    let served = (|| -> Result<(), Failure> {
        loop {
            workers.retain(|(worker, _)| !worker.is_finished());
            if stopping.load(Ordering::Acquire) || quit_requested()? {
                break;
            }
            match listener.accept() {
                Ok((stream, _)) => {
                    if workers.len() >= MAX_CONNECTIONS {
                        continue;
                    }
                    stream.set_nonblocking(true)?;
                    let cancel = stream.try_clone()?;
                    let session = Arc::clone(&session);
                    let stop = Arc::clone(&stopping);
                    let worker = std::thread::Builder::new()
                        .name("rallysmith-ui-request".into())
                        .spawn(move || {
                            if !stop.load(Ordering::Acquire) && handle(stream, &session) {
                                stop.store(true, Ordering::Release);
                            }
                        })?;
                    workers.push((worker, cancel));
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(40));
                }
                Err(e) => return Err(e.into()),
            }
        }
        Ok(())
    })();
    stopping.store(true, Ordering::Release);
    for (_, stream) in &workers {
        let _ = stream.shutdown(std::net::Shutdown::Both);
    }
    for (worker, _) in workers {
        let _ = worker.join();
    }
    served
}

#[cfg(test)]
mod console_tests {
    use super::*;

    #[test]
    fn desktop_startup_requires_a_complete_ready_frame() {
        assert!(read_desktop_ready(&b"ready\n"[..]).is_ok());
        assert!(read_desktop_ready(&b"ready"[..]).is_err());
        assert!(read_desktop_ready(&b"wrong\n"[..]).is_err());
    }

    #[test]
    fn desktop_startup_reports_stalls_and_early_pipe_closures() {
        let now = Instant::now();
        let deadline = now + DESKTOP_STARTUP_DEADLINE;
        let (publish, startup) = mpsc::sync_channel(1);
        assert!(!desktop_ready(&startup, deadline, now).unwrap());
        assert!(
            desktop_ready(&startup, deadline, deadline)
                .unwrap_err()
                .to_string()
                .contains("within 30 seconds")
        );
        publish.send(read_desktop_ready(&b"ready\n"[..])).unwrap();
        assert!(desktop_ready(&startup, deadline, now).unwrap());
        publish.send(read_desktop_ready(&b""[..])).unwrap();
        assert!(desktop_ready(&startup, deadline, now).is_err());
        drop(publish);
        assert!(desktop_ready(&startup, deadline, now).is_err());
    }

    #[test]
    fn startup_colors_preserve_the_approved_text_and_access_link() {
        let origin = "http://127.0.0.1:5869";
        let url = format!("{origin}/?k={}", "a".repeat(64));
        let plain = startup_message(origin, &url, true, false);
        let colored = startup_message(origin, &url, true, true);
        assert!(plain.contains("Opening your browser…\n\n"));
        assert!(plain.contains("If the browser doesn’t open, use this access link:\n"));
        assert!(colored.starts_with("\x1b[1;32mRallysmith UI is running\x1b[0m"));
        assert!(colored.contains(&format!("\x1b[36m{url}\x1b[0m")));
        let stripped = ["\x1b[1;32m", "\x1b[36m", "\x1b[0m"]
            .iter()
            .fold(colored, |text, code| text.replace(code, ""));
        assert_eq!(stripped, plain);
        assert_eq!(
            paint("Rallysmith UI stopped.", "2", true),
            "\x1b[2mRallysmith UI stopped.\x1b[0m"
        );
    }

    #[test]
    fn interactive_dashboard_screen_shows_mode_status_and_quit() {
        for (status, label) in [
            (DashboardStatus::Starting, "Rallysmith UI is starting"),
            (DashboardStatus::Running, "Rallysmith UI is running"),
        ] {
            let screen = dashboard_screen("Desktop dashboard", status, "", false);
            assert!(screen.contains("RALLYSMITH  Desktop dashboard"));
            assert!(screen.contains(label));
            assert!(screen.contains("Q  Quit"));
            assert!(!screen.contains("\x1b["));
        }
    }
}
