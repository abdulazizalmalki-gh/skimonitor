//! Web front end: a small dependency-free HTTP/1.1 server (the dashboard page,
//! its assets, an SSE stream of rendered frames, and the action endpoints the
//! browser calls) plus the render loop that feeds it.
//!
//! Deliberately thread-per-connection with `std` only: a dashboard has one or
//! two browsers attached, so an async runtime would be more moving parts than
//! the problem needs.

use crate::app::{handle_key, App};
use crate::view;
use crossterm::event::{KeyCode, KeyModifiers};
use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

pub const INDEX_HTML: &str = include_str!("../web/index.html");
pub const APP_JS: &str = include_str!("../web/app.js");
pub const STYLE_CSS: &str = include_str!("../web/style.css");
pub const FONT_REGULAR: &[u8] = include_bytes!("../web/JetBrainsMono-Regular.woff2");
pub const FONT_BOLD: &[u8] = include_bytes!("../web/JetBrainsMono-Bold.woff2");

/// Cap on the request body. Every endpoint takes a tiny JSON object or query;
/// nothing legitimate comes close to this.
const MAX_BODY: usize = 64 * 1024;
/// Cap on the request head (request line + headers).
const MAX_HEAD: usize = 64 * 1024;
/// Whole-request deadline, not just a per-read timeout: a client that drips
/// one byte every few seconds must not hold a thread and a partial body
/// forever (slow-loris).
const REQUEST_DEADLINE: Duration = Duration::from_secs(10);
/// Simultaneous accepted connections. `/events` connections are long-lived, so
/// thread-per-connection needs a ceiling or a few clients can exhaust threads.
const MAX_CONNECTIONS: usize = 64;
/// Per-client queue depth for rendered frames. A browser that cannot keep up
/// is dropped instead of letting an unbounded channel grow behind it.
const CLIENT_QUEUE: usize = 4;

pub struct Shared {
    pub app: Mutex<App>,
    /// grid the browsers asked for (cells)
    size: Mutex<(u16, u16)>,
    clients: Mutex<Vec<(u64, SyncSender<String>)>>,
    /// something changed outside the stream (a key, a resize)
    dirty: AtomicBool,
    next_client: AtomicU64,
    /// Host header allowlist — the DNS-rebinding guard
    hosts: HostPolicy,
    live_conns: AtomicUsize,
}

impl Shared {
    fn new(app: App, hosts: HostPolicy) -> Arc<Self> {
        Arc::new(Self {
            app: Mutex::new(app),
            size: Mutex::new((150, 46)),
            clients: Mutex::new(Vec::new()),
            dirty: AtomicBool::new(true),
            next_client: AtomicU64::new(1),
            hosts,
            live_conns: AtomicUsize::new(0),
        })
    }

    fn mark_dirty(&self) {
        self.dirty.store(true, Ordering::SeqCst);
    }

    fn client_count(&self) -> usize {
        self.clients.lock().map(|c| c.len()).unwrap_or(0)
    }

    /// push one frame to every attached browser; drop the ones that went away
    /// or stopped reading (a full queue means it cannot keep up)
    fn broadcast(&self, frame: String) {
        let Ok(mut clients) = self.clients.lock() else {
            return;
        };
        clients.retain(|(_, tx)| tx.try_send(frame.clone()).is_ok());
    }
}

/// Which Host header values this server answers to.
///
/// The `Origin` check alone cannot stop DNS rebinding: a page on
/// `attacker.example` rebound to this port sends `Host: attacker.example` and
/// `Origin: http://attacker.example` — they match each other. The request is
/// only genuinely ours if the Host is a name/IP this server was configured to
/// serve. IP literals and `localhost` are safe because a rebinding attack
/// needs a DNS name; any other name must be passed with `--allow-host`.
#[derive(Clone, Debug, Default)]
pub struct HostPolicy {
    allowed_names: Vec<String>,
}

impl HostPolicy {
    pub fn new(bind: &str, extra: &[String]) -> Self {
        let mut allowed_names: Vec<String> = Vec::new();
        let bind_host = host_without_port(bind).unwrap_or("");
        if !bind_host.is_empty()
            && !bind_host.eq_ignore_ascii_case("localhost")
            && bind_host.parse::<std::net::IpAddr>().is_err()
        {
            // a bind hostname (e.g. `--bind mon.lan`) is explicitly ours
            allowed_names.push(bind_host.to_ascii_lowercase());
        }
        for n in extra {
            let n = n.trim();
            if !n.is_empty() {
                allowed_names.push(n.to_ascii_lowercase());
            }
        }
        Self { allowed_names }
    }

    /// `host_header` is the raw `Host` value, with or without a port.
    pub fn allows(&self, host_header: &str) -> bool {
        let Some(host) = host_without_port(host_header) else {
            return false;
        };
        if host.eq_ignore_ascii_case("localhost") {
            return true;
        }
        // Any IP literal is fine (attacker-controlled DNS names are the
        // rebinding vector; a literal address is not). Browsers normalise
        // exotic IPv4 forms to dotted-quad before sending Host.
        if host.parse::<std::net::IpAddr>().is_ok() {
            return true;
        }
        let h = host.to_ascii_lowercase();
        self.allowed_names.iter().any(|n| n == &h)
    }
}

/// Strip `:port` and `[ ]` from a Host header (or a `--bind` value); `None` if
/// it is empty.
fn host_without_port(value: &str) -> Option<&str> {
    let v = value.trim();
    if v.is_empty() {
        return None;
    }
    if let Some(rest) = v.strip_prefix('[') {
        let end = rest.find(']').unwrap_or(rest.len());
        let h = &rest[..end];
        return if h.is_empty() { None } else { Some(h) };
    }
    // host:port — only when the part after the last ':' is a numeric port
    if let Some((host, port)) = v.rsplit_once(':') {
        if !port.is_empty()
            && port.chars().all(|c| c.is_ascii_digit())
            && !host.contains(':')
        {
            return if host.is_empty() { None } else { Some(host) };
        }
    }
    Some(v)
}

fn set_size(shared: &Shared, cols: u16, rows: u16) {
    if let Ok(mut s) = shared.size.lock() {
        let (cols, rows) = crate::view::clamp_grid(cols, rows);
        if *s != (cols, rows) {
            *s = (cols, rows);
            shared.mark_dirty();
        }
    }
}

struct Request {
    method: String,
    path: String,
    query: String,
    body: String,
    headers: Vec<(String, String)>,
}

impl Request {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    /// A browser POST must come from the page we served: when an `Origin` is
    /// present it must name the same host as the request's `Host`. (The Host
    /// itself is checked against the server's `HostPolicy` first — matching
    /// Origin and Host alone would pass under DNS rebinding.) Non-browser
    /// clients send no Origin and are unaffected — they already need network
    /// access to the port.
    fn write_allowed(&self) -> bool {
        match self.header("origin") {
            Some(origin) => match self.header("host") {
                Some(host) => same_origin(origin, host),
                None => false,
            },
            None => true,
        }
    }
}

/// `origin` is scheme://host[:port]; `host` is the request's Host header.
fn same_origin(origin: &str, host: &str) -> bool {
    match origin.split_once("://") {
        Some((_, rest)) => rest.trim_end_matches('/').eq_ignore_ascii_case(host),
        None => false,
    }
}

fn parse_query(q: &str, key: &str) -> Option<String> {
    for pair in q.split('&') {
        let mut it = pair.splitn(2, '=');
        let k = it.next()?;
        let v = it.next().unwrap_or("");
        if k == key {
            return Some(v.to_string());
        }
    }
    None
}

fn find_head_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

fn read_request(stream: &mut TcpStream) -> Result<Request, u16> {
    let deadline = Instant::now() + REQUEST_DEADLINE;
    stream
        .set_read_timeout(Some(REQUEST_DEADLINE))
        .map_err(|_| 400u16)?;
    let mut buf: Vec<u8> = Vec::with_capacity(1024);
    let mut chunk = [0u8; 2048];
    let head_end;
    loop {
        if Instant::now() >= deadline {
            return Err(400);
        }
        match stream.read(&mut chunk) {
            Ok(0) => return Err(400),
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if let Some(p) = find_head_end(&buf) {
                    head_end = p;
                    break;
                }
                if buf.len() > MAX_HEAD {
                    return Err(413);
                }
            }
            Err(_) => return Err(400),
        }
    }
    let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
    let mut lines = head.split("\r\n");
    let request_line = lines.next().ok_or(400u16)?;
    let mut parts = request_line.split_whitespace();
    let method = parts.next().ok_or(400u16)?.to_string();
    let target = parts.next().ok_or(400u16)?.to_string();
    let (path, query) = match target.split_once('?') {
        Some((p, q)) => (p.to_string(), q.to_string()),
        None => (target, String::new()),
    };
    let mut content_length = 0usize;
    let mut headers: Vec<(String, String)> = Vec::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let (k, v) = (k.trim().to_string(), v.trim().to_string());
            if k.eq_ignore_ascii_case("content-length") {
                content_length = v.parse().unwrap_or(0);
            }
            headers.push((k, v));
        }
    }
    if content_length > MAX_BODY {
        return Err(413);
    }
    let body_start = head_end + 4;
    let mut body = buf.get(body_start..).map(|b| b.to_vec()).unwrap_or_default();
    while body.len() < content_length {
        if Instant::now() >= deadline {
            return Err(400);
        }
        match stream.read(&mut chunk) {
            Ok(0) => return Err(400), // body shorter than Content-Length
            Ok(n) => {
                let need = content_length - body.len();
                body.extend_from_slice(&chunk[..n.min(need)]);
            }
            Err(_) => return Err(400),
        }
    }
    body.truncate(content_length);
    Ok(Request {
        method,
        path,
        query,
        body: String::from_utf8_lossy(&body).to_string(),
        headers,
    })
}

fn reason(code: u16) -> &'static str {
    match code {
        200 => "OK",
        204 => "No Content",
        400 => "Bad Request",
        404 => "Not Found",
        403 => "Forbidden",
        405 => "Method Not Allowed",
        413 => "Payload Too Large",
        503 => "Service Unavailable",
        _ => "Error",
    }
}

fn respond(stream: &mut TcpStream, code: u16, mime: &str, body: &[u8]) {
    let head = format!(
        "HTTP/1.1 {code} {}\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n",
        reason(code),
        body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body);
    let _ = stream.flush();
}

/// Browser key message -> the key the TUI would have received, with the two
/// policies a server needs: a keystroke cannot stop it, and Esc closes help.
fn apply_web_key(app: &mut App, code: KeyCode) {
    if app.input.is_none() {
        match code {
            KeyCode::Char('q') => return,
            KeyCode::Esc => {
                app.help = false;
                return;
            }
            _ => {}
        }
    }
    handle_key(app, code, KeyModifiers::NONE);
}

fn key_from_json(v: &serde_json::Value) -> Option<KeyCode> {
    let k = v.get("k")?.as_str()?;
    Some(match k {
        "c" => {
            let s = v.get("v")?.as_str()?;
            let mut it = s.chars();
            let c = it.next()?;
            if it.next().is_some() {
                return None;
            }
            KeyCode::Char(c)
        }
        "enter" => KeyCode::Enter,
        "esc" => KeyCode::Esc,
        "up" => KeyCode::Up,
        "down" => KeyCode::Down,
        "left" => KeyCode::Left,
        "right" => KeyCode::Right,
        "tab" => KeyCode::Tab,
        "backtab" => KeyCode::BackTab,
        "pageup" => KeyCode::PageUp,
        "pagedown" => KeyCode::PageDown,
        "home" => KeyCode::Home,
        "end" => KeyCode::End,
        "backspace" => KeyCode::Backspace,
        "delete" => KeyCode::Delete,
        _ => return None,
    })
}

fn handle_connection(mut stream: TcpStream, shared: Arc<Shared>) {
    let req = match read_request(&mut stream) {
        Ok(r) => r,
        Err(code) => {
            let msg: &[u8] = if code == 413 {
                b"request too large\n"
            } else {
                b"bad request\n"
            };
            return respond(&mut stream, code, "text/plain; charset=utf-8", msg);
        }
    };
    // The request must name a host this server is configured to serve.
    // This is the DNS-rebinding guard: a rebound page sends its own domain as
    // Host and Origin, so the same-origin check alone cannot see the mismatch.
    let host_ok = req
        .header("host")
        .map(|h| shared.hosts.allows(h))
        .unwrap_or(false);
    if !host_ok {
        return respond(
            &mut stream,
            400,
            "text/plain; charset=utf-8",
            b"unrecognized Host header (use an IP/localhost or --allow-host NAME)\n",
        );
    }
    if req.method == "POST" && !req.write_allowed() {
        return respond(&mut stream, 403, "text/plain; charset=utf-8", b"cross-origin write refused\n");
    }
    let path = req.path.as_str();
    match (req.method.as_str(), path) {
        ("GET", "/") | ("GET", "/index.html") => {
            // the page loads nothing from anywhere else: no CDN, no inline
            // script. Inline *styles* are needed (the braille rules and the
            // per-cell style attributes).
            let body = INDEX_HTML.as_bytes();
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nContent-Security-Policy: default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; font-src 'self'; connect-src 'self'; img-src 'self' data:; base-uri 'none'; form-action 'none'; frame-ancestors 'none'\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(body);
            let _ = stream.flush();
        }
        ("GET", "/app.js") => respond(
            &mut stream,
            200,
            "application/javascript; charset=utf-8",
            APP_JS.as_bytes(),
        ),
        ("GET", "/style.css") => respond(
            &mut stream,
            200,
            "text/css; charset=utf-8",
            STYLE_CSS.as_bytes(),
        ),
        ("GET", "/font/regular.woff2") => {
            respond(&mut stream, 200, "font/woff2", FONT_REGULAR)
        }
        ("GET", "/font/bold.woff2") => respond(&mut stream, 200, "font/woff2", FONT_BOLD),
        ("GET", "/health") => respond(&mut stream, 200, "text/plain; charset=utf-8", b"ok\n"),
        ("GET", "/api/size") => {
            let (c, r) = *shared.size.lock().unwrap();
            let body = format!("{{\"cols\":{c},\"rows\":{r}}}");
            respond(
                &mut stream,
                200,
                "application/json; charset=utf-8",
                body.as_bytes(),
            );
        }
        ("GET", "/events") => stream_events(stream, shared),
        ("GET", "/api/screen") => {
            let (dc, dr) = *shared.size.lock().unwrap();
            let cols = parse_query(&req.query, "cols")
                .and_then(|v| v.parse().ok())
                .unwrap_or(dc);
            let rows = parse_query(&req.query, "rows")
                .and_then(|v| v.parse().ok())
                .unwrap_or(dr);
            let app = shared.app.lock().unwrap();
            let out = view::render_once(&app, cols, rows);
            drop(app);
            respond(
                &mut stream,
                200,
                "application/json; charset=utf-8",
                out.json.as_bytes(),
            );
        }
        ("POST", "/api/key") => {
            let v: serde_json::Value = match serde_json::from_str(&req.body) {
                Ok(v) => v,
                Err(_) => return respond(&mut stream, 400, "application/json", b"{\"ok\":false}"),
            };
            if let Some(code) = key_from_json(&v) {
                if let Ok(mut app) = shared.app.lock() {
                    apply_web_key(&mut app, code);
                }
                shared.mark_dirty();
            }
            respond(&mut stream, 204, "text/plain", b"");
        }
        ("POST", "/api/click") => {
            let v: serde_json::Value = serde_json::from_str(&req.body).unwrap_or_default();
            let x = v.get("x").and_then(|x| x.as_u64()).unwrap_or(0) as u16;
            let y = v.get("y").and_then(|y| y.as_u64()).unwrap_or(0) as u16;
            let mut changed = false;
            if let Ok(mut app) = shared.app.lock() {
                if let Some(i) = app.card_at(x, y) {
                    if app.sel != i {
                        app.sel = i;
                        changed = true;
                    }
                }
            }
            if changed {
                shared.mark_dirty();
            }
            respond(&mut stream, 204, "text/plain", b"");
        }
        ("POST", "/api/wheel") => {
            let v: serde_json::Value = serde_json::from_str(&req.body).unwrap_or_default();
            let x = v.get("x").and_then(|x| x.as_u64()).unwrap_or(0) as u16;
            let y = v.get("y").and_then(|y| y.as_u64()).unwrap_or(0) as u16;
            let d = v.get("d").and_then(|d| d.as_i64()).unwrap_or(0);
            if let Ok(mut app) = shared.app.lock() {
                let i = app.card_at(x, y).unwrap_or(app.sel);
                app.scroll_card(i, d as isize);
            }
            shared.mark_dirty();
            respond(&mut stream, 204, "text/plain", b"");
        }
        ("POST", "/api/size") => {
            let v: serde_json::Value = serde_json::from_str(&req.body).unwrap_or_default();
            let cols = v.get("cols").and_then(|x| x.as_u64()).unwrap_or(150) as u16;
            let rows = v.get("rows").and_then(|x| x.as_u64()).unwrap_or(46) as u16;
            set_size(&shared, cols, rows);
            respond(&mut stream, 204, "text/plain", b"");
        }
        ("POST", "/api/add") => {
            let v: serde_json::Value = serde_json::from_str(&req.body).unwrap_or_default();
            let targets = v.get("targets").and_then(|t| t.as_str()).unwrap_or("");
            if let Ok(mut app) = shared.app.lock() {
                for t in targets.split([',', ' ', ';', '\t']) {
                    app.add_target(t);
                }
            }
            shared.mark_dirty();
            respond(&mut stream, 204, "text/plain", b"");
        }
        ("POST", "/api/action") => {
            let v: serde_json::Value = serde_json::from_str(&req.body).unwrap_or_default();
            let action = v.get("a").and_then(|a| a.as_str()).unwrap_or("");
            if let Ok(mut app) = shared.app.lock() {
                match action {
                    "restart" => app.restart_all(),
                    "pause" => {
                        let p = !app.paused;
                        app.set_paused(p);
                    }
                    "drop" => app.remove_selected(),
                    _ => {}
                }
            }
            shared.mark_dirty();
            respond(&mut stream, 204, "text/plain", b"");
        }
        ("GET", _) | ("HEAD", _) => respond(&mut stream, 404, "text/plain", b"not found\n"),
        _ => respond(&mut stream, 405, "text/plain", b"method not allowed\n"),
    }
}

fn stream_events(mut stream: TcpStream, shared: Arc<Shared>) {
    stream.set_read_timeout(None).ok();
    let _ = stream.set_write_timeout(Some(Duration::from_secs(20)));
    let (tx, rx) = mpsc::sync_channel::<String>(CLIENT_QUEUE);
    let id = shared.next_client.fetch_add(1, Ordering::SeqCst);
    {
        let Ok(mut clients) = shared.clients.lock() else {
            return;
        };
        clients.push((id, tx));
    }
    shared.mark_dirty();
    let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-store\r\nConnection: keep-alive\r\nX-Accel-Buffering: no\r\n\r\nretry: 1000\n\n";
    if stream.write_all(head.as_bytes()).is_err() {
        return;
    }
    let _ = stream.flush();
    while let Ok(frame) = rx.recv() {
        let mut payload = String::with_capacity(frame.len() + 16);
        payload.push_str("data: ");
        payload.push_str(&frame);
        payload.push_str("\n\n");
        if stream.write_all(payload.as_bytes()).is_err() {
            break;
        }
        let _ = stream.flush();
    }
    if let Ok(mut clients) = shared.clients.lock() {
        clients.retain(|(i, _)| *i != id);
    }
}

/// Decrements the live-connection count when a connection thread ends.
struct ConnGuard(Arc<Shared>);

impl Drop for ConnGuard {
    fn drop(&mut self) {
        self.0.live_conns.fetch_sub(1, Ordering::SeqCst);
    }
}

fn accept_loop(listener: TcpListener, shared: Arc<Shared>) {
    for stream in listener.incoming() {
        let Ok(mut stream) = stream else { continue };
        if shared.live_conns.fetch_add(1, Ordering::SeqCst) >= MAX_CONNECTIONS {
            shared.live_conns.fetch_sub(1, Ordering::SeqCst);
            let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
            let _ = stream.write_all(
                b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            );
            let _ = stream.flush();
            continue;
        }
        let shared_for_thread = Arc::clone(&shared);
        if thread::Builder::new()
            .spawn(move || {
                let _guard = ConnGuard(shared_for_thread.clone());
                let _ = stream.set_nodelay(true);
                handle_connection(stream, shared_for_thread);
            })
            .is_err()
        {
            // spawn failed (thread limit): give the slot back
            shared.live_conns.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

/// Serve the dashboard on `bind:port` and keep it fed, until the process dies.
pub fn run(app: App, bind: &str, port: u16, allowed_hosts: &[String]) -> io::Result<()> {
    let addr = format!("{bind}:{port}");
    let listener = TcpListener::bind(&addr).map_err(|e| {
        io::Error::new(
            e.kind(),
            format!("cannot listen on {addr}: {e} (pick another --port)"),
        )
    })?;
    println!("skimonitor --web — http://{addr}/ — {}", app.describe_targets());
    let shared = Shared::new(app, HostPolicy::new(bind, allowed_hosts));
    let serving = Arc::clone(&shared);
    thread::spawn(move || accept_loop(listener, serving));

    // ---- render / supervision loop: the TUI's loop, minus the terminal ----
    let (cols, rows) = *shared.size.lock().unwrap();
    let mut renderer = view::Renderer::new(cols, rows);
    let (mut last_cols, mut last_rows) = (0u16, 0u16);
    let mut last_render = Instant::now() - Duration::from_secs(1);
    let mut last_tick = Instant::now();
    loop {
        {
            let mut app = shared.app.lock().unwrap();
            app.drain_samples();
            if last_tick.elapsed() >= Duration::from_millis(250) {
                last_tick = Instant::now();
                app.tick();
                app.drain_samples();
            }
        }
        let wanted = shared.client_count() > 0 || shared.dirty.swap(false, Ordering::SeqCst);
        if wanted && last_render.elapsed() >= Duration::from_millis(120) {
            let (cols, rows) = *shared.size.lock().unwrap();
            let mut app = shared.app.lock().unwrap();
            app.seq += 1;
            let scrolls = app.scrolls.clone();
            let out = renderer.draw(&app, cols, rows);
            // keep stored offsets honest after resize/data shrink, exactly as
            // the TUI loop does after each draw
            let mut clamped = scrolls;
            for (i, mx) in out.maxes.iter().enumerate() {
                if let Some(cur) = clamped.get_mut(i) {
                    *cur = (*cur).min(*mx);
                }
            }
            app.scrolls = clamped;
            app.card_max = out.maxes;
            app.card_geoms = out.geoms;
            if (out.cols, out.rows) != (last_cols, last_rows) {
                println!("grid {}x{}", out.cols, out.rows);
                last_cols = out.cols;
                last_rows = out.rows;
            }
            drop(app);
            shared.broadcast(out.json);
            last_render = Instant::now();
        }
        thread::sleep(Duration::from_millis(40));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_decode() {
        let v: serde_json::Value = serde_json::json!({"k":"c","v":"a"});
        assert_eq!(key_from_json(&v), Some(KeyCode::Char('a')));
        let v: serde_json::Value = serde_json::json!({"k":"pagedown"});
        assert_eq!(key_from_json(&v), Some(KeyCode::PageDown));
        // a multi-char payload is refused rather than silently truncated
        let v: serde_json::Value = serde_json::json!({"k":"c","v":"ab"});
        assert_eq!(key_from_json(&v), None);
    }

    #[test]
    fn q_cannot_stop_the_server_but_esc_closes_help() {
        let ts = vec!["a".to_string()];
        let mut app = App::new(&ts, 1, true);
        apply_web_key(&mut app, KeyCode::Char('q'));
        assert!(!app.quit);
        app.help = true;
        apply_web_key(&mut app, KeyCode::Esc);
        assert!(!app.help);
        assert!(!app.quit);
        // with the add-host prompt open, Esc cancels the prompt instead
        apply_web_key(&mut app, KeyCode::Char('a'));
        assert!(app.input.is_some());
        apply_web_key(&mut app, KeyCode::Esc);
        assert!(app.input.is_none());
    }

    #[test]
    fn cross_origin_writes_are_refused() {
        assert!(same_origin("http://127.0.0.1:8383", "127.0.0.1:8383"));
        assert!(same_origin("https://mon.lan", "mon.lan"));
        assert!(!same_origin("http://127.0.0.1:8383", "mon.lan"));
        assert!(!same_origin("http://evil.example", "127.0.0.1:8383"));
        assert!(!same_origin("null", "127.0.0.1:8383"));

        let req = |origin: Option<&str>| Request {
            method: "POST".into(),
            path: "/api/action".into(),
            query: String::new(),
            body: "{}".into(),
            headers: {
                let mut h = vec![("Host".to_string(), "127.0.0.1:8383".to_string())];
                if let Some(o) = origin {
                    h.push(("Origin".to_string(), o.to_string()));
                }
                h
            },
        };
        assert!(req(None).write_allowed()); // curl / scripts: no Origin
        assert!(req(Some("http://127.0.0.1:8383")).write_allowed());
        assert!(!req(Some("http://evil.example")).write_allowed());
        assert!(!req(Some("null")).write_allowed());
    }

    #[test]
    fn query_parsing() {
        assert_eq!(parse_query("cols=120&rows=40", "rows"), Some("40".into()));
        assert_eq!(parse_query("cols=120", "rows"), None);
    }

    #[test]
    fn host_policy_blocks_dns_rebinding_names() {
        let p = HostPolicy::new("0.0.0.0", &[]);
        assert!(p.allows("127.0.0.1:8383"));
        assert!(p.allows("localhost:8383"));
        assert!(p.allows("[::1]:8383"));
        assert!(p.allows("192.168.1.20"));
        assert!(!p.allows("attacker.example:8383"));
        assert!(!p.allows("evil.example"));
        assert!(!p.allows(""));
        // bind hostnames and --allow-host names are accepted, case-insensitively
        assert!(HostPolicy::new("mon.lan", &[]).allows("mon.lan:8383"));
        let p = HostPolicy::new("0.0.0.0", &["mon.lan".to_string()]);
        assert!(p.allows("MON.LAN:8383"));
        assert!(!p.allows("other.lan"));
        // no prefix/suffix sneaking
        assert!(!p.allows("mon.lan.attacker.example"));
        assert!(!p.allows("attacker.example/mon.lan"));
    }

    #[test]
    fn oversized_body_is_refused_before_it_is_read() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let mut client = TcpStream::connect(addr).unwrap();
        let (mut server, _) = listener.accept().unwrap();
        client
            .write_all(
                b"POST /api/key HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 999999999\r\n\r\n",
            )
            .unwrap();
        assert_eq!(read_request(&mut server).err(), Some(413));
    }

    #[test]
    fn truncated_body_is_a_bad_request() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let mut client = TcpStream::connect(addr).unwrap();
        let (mut server, _) = listener.accept().unwrap();
        client
            .write_all(b"POST /api/key HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 10\r\n\r\nabc")
            .unwrap();
        client.shutdown(std::net::Shutdown::Write).unwrap();
        assert_eq!(read_request(&mut server).err(), Some(400));
    }

    #[test]
    fn rebinding_host_gets_400_and_does_not_touch_state() {
        let app = App::new(&["a".to_string()], 1, true);
        let shared = Shared::new(app, HostPolicy::new("127.0.0.1", &[]));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let s2 = Arc::clone(&shared);
        let t = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            handle_connection(stream, s2);
        });
        let mut c = TcpStream::connect(addr).unwrap();
        c.write_all(
            b"POST /api/action HTTP/1.1\r\nHost: attacker.example:8383\r\nOrigin: http://attacker.example:8383\r\nContent-Length: 13\r\n\r\n{\"a\":\"pause\"}",
        )
        .unwrap();
        let mut resp = String::new();
        c.read_to_string(&mut resp).unwrap();
        t.join().unwrap();
        assert!(resp.starts_with("HTTP/1.1 400"), "got: {resp}");
        assert!(!shared.app.lock().unwrap().paused);
    }

    #[test]
    fn assets_are_embedded_and_nonempty() {
        assert!(INDEX_HTML.contains("skimonitor"));
        assert!(APP_JS.contains("EventSource"));
        assert!(!FONT_REGULAR.is_empty() && !FONT_BOLD.is_empty());
    }

    #[test]
    fn geometry_glyphs_paint_above_the_inline_cell_bg() {
        // app.js writes the cell background as an INLINE background-color.
        // Inline styles outrank stylesheet rules: a glyph filled with
        // background-color vanishes on every pinned scheme (each cell carries
        // the screen bg, which then overrides the fill). The fill must ride
        // on background-image, which inline background-color cannot touch.
        // Strip comments first so prose can't fake a rule.
        let mut code = String::new();
        let mut rest = STYLE_CSS;
        while let Some(start) = rest.find("/*") {
            code.push_str(&rest[..start]);
            match rest[start..].find("*/") {
                Some(end) => rest = &rest[start + end + 2..],
                None => {
                    rest = "";
                    break;
                }
            }
        }
        code.push_str(rest);
        let mut sels: Vec<String> = (1..=8).map(|n| format!(".ge.g{n}")).collect();
        sels.extend((1..=7).map(|n| format!(".ge.l{n}")));
        sels.push(".ge.sh".into());
        for sel in sels {
            let i = code
                .find(&sel)
                .unwrap_or_else(|| panic!("missing geometry rule {sel}"));
            let decls = code[i..]
                .split('}')
                .next()
                .unwrap()
                .split('{')
                .nth(1)
                .unwrap_or_else(|| panic!("rule {sel} has no body"));
            assert!(
                decls.contains("background-image"),
                "{sel}: fill must be background-image, got: {decls}"
            );
            assert!(
                !decls.contains("background-color"),
                "{sel}: inline cell bg overrides background-color: {decls}"
            );
        }
    }
}
