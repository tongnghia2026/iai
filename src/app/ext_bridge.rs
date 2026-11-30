// Browser-extension bridge: a tiny localhost WebSocket server the IAI extension
// connects to. iai sends `edit` requests (image + prompt); the extension drives
// the user's real Gemini/ChatGPT tab in their own browser and sends the result
// image back. This replaces the embedded-webview "fake web" (which only worked on
// Windows/macOS) — the extension runs in the user's real Chromium browser
// (Chrome/Edge/Brave) so it behaves the same on Linux too.
//
// Sync `tungstenite` on a worker thread (matches the app's thread+mpsc pattern,
// e.g. `core/ai/edit.rs`); inbound events are drained once per frame by the app.

use std::collections::VecDeque;
use std::io::ErrorKind;
use std::net::{SocketAddr, TcpListener};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::time::{Duration, Instant};

use base64::Engine;
use tungstenite::Message;

/// Localhost-only. The extension connects to ws://127.0.0.1:PORT.
pub const PORT: u16 = 47821;
/// Longest edge uploaded to the browser (it forwards to Gemini/ChatGPT, which cap
/// around 1MP anyway). The result is kept at whatever resolution the model
/// returns — it is NOT upscaled back to the source canvas, which used to soften
/// (blur) results whenever the model returned an image smaller than the canvas.
const MAX_UPLOAD_EDGE: u32 = 1536;
const FIRST_PROGRESS_TIMEOUT: Duration = Duration::from_secs(18);

/// Events coming FROM the extension, drained by `App::poll_ext_bridge`.
pub enum ExtInbound {
    Connected,
    Disconnected,
    /// A human-readable progress line ("đính ảnh", "đang tạo"…).
    Status(String),
    /// The extension could not complete request `id`.
    Failed {
        id: u64,
        message: String,
        origin: Option<EditOrigin>,
    },
    /// A finished result image (base64 PNG) for request `id`.
    Result {
        id: u64,
        image_b64: String,
        origin: Option<EditOrigin>,
    },
    /// The extension clicked the site's "Copy image" control, so the full-resolution
    /// original now sits on the OS clipboard — the app reads it natively. No image
    /// bytes travel over the socket for this path.
    ResultClipboard {
        id: u64,
        origin: Option<EditOrigin>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EditOrigin {
    pub doc_id: u32,
    pub width: u32,
    pub height: u32,
    pub output_new_file: bool,
}

/// Upload image prepared off the UI thread: the downscaled RGBA for the OS
/// clipboard plus its PNG encoding for the socket.
pub struct PreparedUpload {
    png: Vec<u8>,
    small: image::RgbaImage,
}

impl PreparedUpload {
    /// Downscale + PNG-encode. CPU-heavy on large canvases; run it off the UI thread.
    pub fn from_rgba(rgba: Vec<u8>, w: u32, h: u32) -> Result<Self, String> {
        let img = image::RgbaImage::from_raw(w, h, rgba)
            .ok_or_else(|| "Không mã hoá được ảnh đầu vào".to_string())?;
        let small = downscale(image::DynamicImage::ImageRgba8(img), MAX_UPLOAD_EDGE).into_rgba8();
        let mut png = Vec::new();
        small
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .map_err(|e| format!("Không mã hoá được PNG: {e}"))?;
        Ok(Self { png, small })
    }
}

/// An extension edit whose upload is still being prepared on a worker.
pub struct PendingUpload {
    pub doc_id: u32,
    pub width: u32,
    pub height: u32,
    pub site: String,
    pub prompt: String,
    pub output_new_file: bool,
    pub rx: Receiver<Result<PreparedUpload, String>>,
}

/// A dispatched edit whose clipboard write and base64 payload were produced off
/// the UI thread; `drain` sends it only if the request is still current.
struct ReadyEdit {
    id: u64,
    site: String,
    prompt: String,
    image_b64: String,
    clipboard_hash: Option<u64>,
}

pub struct QueuedEdit {
    upload: PreparedUpload,
    pub doc_id: u32,
    pub width: u32,
    pub height: u32,
    pub site: String,
    prompt: String,
    output_new_file: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnqueueOutcome {
    Sent,
    Queued(usize),
}

/// Commands sent TO the extension.
enum ExtOutbound {
    Edit {
        id: u64,
        site: String,
        prompt: String,
        image_b64: String,
        /// True when iai already placed this image on the OS clipboard (native
        /// write — far more reliable than the extension's offscreen copy), so
        /// the extension can go straight to Ctrl+V.
        clipboard: bool,
    },
    Cancel {
        id: u64,
    },
}

pub struct ExtBridge {
    inbound: Receiver<ExtInbound>,
    outbound: Sender<ExtOutbound>,
    /// Shared secret the extension must echo in its `hello` — stops a random web
    /// page from connecting to the localhost port and stealing the canvas.
    pub token: String,
    pub connected: bool,
    pub status: String,
    /// Rolling log of recent status/error lines (newest last). The panel shows it
    /// so a message that flashed by in `status` can still be read.
    pub log: VecDeque<String>,
    /// Content hash of the image `send_edit` last wrote to the OS clipboard;
    /// `do_ext_edit` moves it into `App::os_clipboard_written` so paste keeps
    /// recognising app-written clipboard content.
    pub last_clipboard_write: Option<u64>,
    /// True between sending an edit and receiving its result.
    pub awaiting: bool,
    awaiting_id: Option<u64>,
    awaiting_started: Option<Instant>,
    awaiting_progress: bool,
    pub awaiting_site: Option<String>,
    next_id: u64,
    pub origin: Option<EditOrigin>,
    queue: VecDeque<QueuedEdit>,
    ready_tx: Sender<ReadyEdit>,
    ready_rx: Receiver<ReadyEdit>,
}

impl Default for ExtBridge {
    fn default() -> Self {
        Self::new()
    }
}

impl ExtBridge {
    pub fn new() -> Self {
        let (in_tx, in_rx) = mpsc::channel();
        let (out_tx, out_rx) = mpsc::channel();
        let (ready_tx, ready_rx) = mpsc::channel();
        #[cfg(not(test))]
        let token = {
            let token = load_or_create_token();
            let server_token = token.clone();
            std::thread::spawn(move || server_loop(in_tx, out_rx, server_token));
            token
        };
        // A test's App neither opens the real port (it would take the extension
        // away from an iAi the user has open) nor touches the user's token; the
        // far ends are kept so the channels read as connected.
        #[cfg(test)]
        let token = {
            Box::leak(Box::new((in_tx, out_rx)));
            "test-token".to_string()
        };
        Self {
            ready_tx,
            ready_rx,
            inbound: in_rx,
            outbound: out_tx,
            token,
            connected: false,
            status: String::new(),
            log: VecDeque::new(),
            last_clipboard_write: None,
            awaiting: false,
            awaiting_id: None,
            awaiting_started: None,
            awaiting_progress: false,
            awaiting_site: None,
            next_id: 1,
            origin: None,
            queue: VecDeque::new(),
        }
    }

    /// Append a line to the rolling status log (deduping consecutive repeats).
    pub fn push_log(&mut self, line: &str) {
        if line.is_empty() || self.log.back().is_some_and(|last| last == line) {
            return;
        }
        self.log.push_back(line.to_string());
        while self.log.len() > 12 {
            self.log.pop_front();
        }
    }

    /// Prepare the upload inline, then queue/send it. The app prepares uploads
    /// on a worker and calls [`Self::enqueue_prepared`] instead.
    #[cfg(test)]
    pub fn enqueue_edit(
        &mut self,
        rgba: Vec<u8>,
        w: u32,
        h: u32,
        site: &str,
        prompt: String,
        doc_id: u32,
        output_new_file: bool,
    ) -> Result<EnqueueOutcome, String> {
        if !self.connected {
            return Err("Extension chưa kết nối".to_string());
        }
        let upload = PreparedUpload::from_rgba(rgba, w, h)?;
        self.enqueue_prepared(upload, w, h, site, prompt, doc_id, output_new_file)
    }

    /// Queue or send a prepared upload. Clipboard ownership is deliberately
    /// deferred until this job actually reaches the single browser slot.
    #[allow(clippy::too_many_arguments)]
    pub fn enqueue_prepared(
        &mut self,
        upload: PreparedUpload,
        w: u32,
        h: u32,
        site: &str,
        prompt: String,
        doc_id: u32,
        output_new_file: bool,
    ) -> Result<EnqueueOutcome, String> {
        if !self.connected {
            return Err("Extension chưa kết nối".to_string());
        }
        let job = QueuedEdit {
            upload,
            doc_id,
            width: w,
            height: h,
            site: site.to_string(),
            prompt,
            output_new_file,
        };

        if self.awaiting {
            self.queue.push_back(job);
            let pos = self.queue.len();
            let line = format!("Đã thêm vào hàng chờ (vị trí {pos})…");
            self.status = line.clone();
            self.push_log(&line);
            Ok(EnqueueOutcome::Queued(pos))
        } else {
            self.dispatch(job)?;
            Ok(EnqueueOutcome::Sent)
        }
    }

    /// Claim the browser slot for `job`. The clipboard write and base64 encode
    /// run on a worker; `drain` sends the request once they are ready.
    fn dispatch(&mut self, job: QueuedEdit) -> Result<(), String> {
        let id = self.next_id;
        self.next_id += 1;
        self.awaiting = true;
        self.awaiting_id = Some(id);
        self.awaiting_started = Some(Instant::now());
        self.awaiting_progress = false;
        self.awaiting_site = Some(job.site.clone());
        self.origin = Some(EditOrigin {
            doc_id: job.doc_id,
            width: job.width,
            height: job.height,
            output_new_file: job.output_new_file,
        });
        let QueuedEdit {
            upload,
            site,
            prompt,
            ..
        } = job;
        let ready_tx = self.ready_tx.clone();
        let prepare = move || {
            let clipboard_hash = write_upload_to_clipboard(&upload.small);
            let image_b64 = base64::engine::general_purpose::STANDARD.encode(&upload.png);
            let _ = ready_tx.send(ReadyEdit {
                id,
                site,
                prompt,
                image_b64,
                clipboard_hash,
            });
        };
        #[cfg(not(test))]
        std::thread::spawn(prepare);
        #[cfg(test)]
        {
            // Deterministic in tests: prepare and send inline.
            prepare();
            if let Some(ExtInbound::Failed { message, .. }) = self.flush_ready().into_iter().next()
            {
                return Err(message);
            }
        }
        Ok(())
    }

    /// Send prepared requests that are still current; report send failures.
    fn flush_ready(&mut self) -> Vec<ExtInbound> {
        let mut failed = Vec::new();
        while let Ok(ready) = self.ready_rx.try_recv() {
            // iai owns the clipboard content even if the request was cancelled.
            if ready.clipboard_hash.is_some() {
                self.last_clipboard_write = ready.clipboard_hash;
            }
            if self.awaiting_id != Some(ready.id) {
                continue;
            }
            let sent = self.outbound.send(ExtOutbound::Edit {
                id: ready.id,
                site: ready.site,
                prompt: ready.prompt,
                image_b64: ready.image_b64,
                clipboard: ready.clipboard_hash.is_some(),
            });
            if sent.is_err() {
                let origin = self.clear_awaiting();
                let message = "Bridge extension đã dừng".to_string();
                self.status = message.clone();
                self.push_log(&message);
                failed.push(ExtInbound::Failed {
                    id: ready.id,
                    message,
                    origin,
                });
            }
        }
        failed
    }

    fn clear_awaiting(&mut self) -> Option<EditOrigin> {
        self.awaiting = false;
        self.awaiting_id = None;
        self.awaiting_started = None;
        self.awaiting_progress = false;
        self.awaiting_site = None;
        self.origin.take()
    }

    pub fn busy(&self) -> bool {
        self.awaiting || !self.queue.is_empty()
    }

    pub fn queue_len(&self) -> usize {
        self.queue.len()
    }

    pub fn doc_busy(&self, doc_id: u32) -> bool {
        self.origin.is_some_and(|origin| origin.doc_id == doc_id)
            || self.queue.iter().any(|job| job.doc_id == doc_id)
    }

    pub fn queued_pos(&self, doc_id: u32) -> Option<usize> {
        self.queue
            .iter()
            .position(|job| job.doc_id == doc_id)
            .map(|index| index + 1)
    }

    pub fn queued_for_doc(&self, doc_id: u32) -> Option<&QueuedEdit> {
        self.queue.iter().find(|job| job.doc_id == doc_id)
    }

    pub fn awaiting_started(&self) -> Option<Instant> {
        self.awaiting_started
    }

    pub fn cancel_for_doc(&mut self, doc_id: u32) -> bool {
        if self.origin.is_some_and(|origin| origin.doc_id == doc_id) {
            if let Some(id) = self.awaiting_id {
                let _ = self.outbound.send(ExtOutbound::Cancel { id });
            }
            self.clear_awaiting();
            self.status = "Đã hủy lệnh đang gửi sang extension".to_string();
            let line = self.status.clone();
            self.push_log(&line);
            return true;
        }
        if let Some(index) = self.queue.iter().position(|job| job.doc_id == doc_id) {
            self.queue.remove(index);
            self.status = "Đã xóa lệnh khỏi hàng chờ".to_string();
            let line = self.status.clone();
            self.push_log(&line);
            return true;
        }
        false
    }

    pub fn remove_doc_jobs(&mut self, doc_id: u32) -> bool {
        let mut removed = self.cancel_for_doc(doc_id);
        let before = self.queue.len();
        self.queue.retain(|job| job.doc_id != doc_id);
        removed |= self.queue.len() != before;
        if removed {
            self.status = "Đã hủy lệnh của tài liệu đã đóng".to_string();
            let line = self.status.clone();
            self.push_log(&line);
        }
        removed
    }

    /// Drain all pending events from the extension (called once per frame).
    pub fn drain(&mut self) -> Vec<ExtInbound> {
        let mut out = self.flush_ready();
        loop {
            match self.inbound.try_recv() {
                Ok(ev) => match ev {
                    ExtInbound::Connected => {
                        self.connected = true;
                        out.push(ExtInbound::Connected);
                    }
                    ExtInbound::Disconnected => {
                        self.connected = false;
                        self.push_log("Extension ngắt kết nối");
                        out.push(ExtInbound::Disconnected);
                        if self.awaiting {
                            let id = self.awaiting_id.unwrap_or(0);
                            let origin = self.clear_awaiting();
                            let message = "Extension ngắt kết nối khi đang xử lý".to_string();
                            self.status = message.clone();
                            self.push_log(&message);
                            out.push(ExtInbound::Failed {
                                id,
                                message,
                                origin,
                            });
                        }
                    }
                    ExtInbound::Status(s) => {
                        if self.awaiting {
                            self.awaiting_progress = true;
                        }
                        self.status = s.clone();
                        self.push_log(&s);
                        out.push(ExtInbound::Status(s));
                    }
                    ExtInbound::Failed { id, message, .. } => {
                        if id == 0 || self.awaiting_id.is_some_and(|cur| cur == id) {
                            let origin = self.clear_awaiting();
                            self.status = message.clone();
                            let line = format!("Lỗi: {message}");
                            self.push_log(&line);
                            out.push(ExtInbound::Failed {
                                id,
                                message,
                                origin,
                            });
                        }
                    }
                    ExtInbound::Result { id, image_b64, .. } => {
                        if self.awaiting_id.is_some_and(|cur| cur == id || id == 0) {
                            let origin = self.clear_awaiting();
                            out.push(ExtInbound::Result {
                                id,
                                image_b64,
                                origin,
                            });
                        }
                    }
                    ExtInbound::ResultClipboard { id, .. } => {
                        if self.awaiting_id.is_some_and(|cur| cur == id || id == 0) {
                            let origin = self.clear_awaiting();
                            out.push(ExtInbound::ResultClipboard { id, origin });
                        }
                    }
                },
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => break,
            }
        }
        if self.awaiting
            && !self.awaiting_progress
            && self
                .awaiting_started
                .is_some_and(|t| t.elapsed() >= FIRST_PROGRESS_TIMEOUT)
        {
            let id = self.awaiting_id.take().unwrap_or(0);
            let origin = self.clear_awaiting();
            let message =
                "Không thấy phản hồi từ extension sau khi gửi — thử reload extension/tab Gemini"
                    .to_string();
            self.status = message.clone();
            self.push_log(&message);
            out.push(ExtInbound::Failed {
                id,
                message,
                origin,
            });
        }

        // This is the only automatic queue-advance point. Every path that opens
        // the browser slot (result, failure, timeout, cancel, reconnect) converges
        // here on the next drain.
        if self.connected
            && !self.awaiting
            && let Some(job) = self.queue.pop_front()
        {
            let site = job.site.clone();
            let failed_origin = EditOrigin {
                doc_id: job.doc_id,
                width: job.width,
                height: job.height,
                output_new_file: job.output_new_file,
            };
            match self.dispatch(job) {
                Ok(()) => {
                    let line = format!("Gửi lệnh trong hàng chờ sang {site}…");
                    self.status = line.clone();
                    self.push_log(&line);
                }
                Err(message) => {
                    self.status = message.clone();
                    self.push_log(&message);
                    out.push(ExtInbound::Failed {
                        id: 0,
                        message,
                        origin: Some(failed_origin),
                    });
                }
            }
        }
        out
    }
}

/// How long a new connection has to finish the WebSocket upgrade, and then to
/// say a valid `hello`. A page that opens the port and goes quiet would
/// otherwise hold the single client slot, and the real extension out, for good.
#[derive(Clone, Copy)]
struct Patience {
    upgrade: Duration,
    hello: Duration,
}

const PATIENCE: Patience = Patience {
    upgrade: Duration::from_secs(5),
    hello: Duration::from_secs(5),
};

/// How often a window that found the port taken looks again.
#[cfg(not(test))]
const PORT_RETRY: Duration = Duration::from_secs(3);

/// Listen on `addr`, alone. Windows refuses a second listener on a port unless
/// both asked for `SO_REUSEADDR`, which is how two iAi windows used to end up
/// sharing this one with the extension reaching either at random — so it is not
/// set there. Elsewhere the option only lets a relaunch bind while the previous
/// socket lingers in `TIME_WAIT`.
fn bind_bridge_listener(addr: SocketAddr) -> std::io::Result<TcpListener> {
    let socket = socket2::Socket::new(
        socket2::Domain::IPV4,
        socket2::Type::STREAM,
        Some(socket2::Protocol::TCP),
    )?;
    #[cfg(not(windows))]
    socket.set_reuse_address(true)?;
    socket.bind(&addr.into())?;
    socket.listen(128)?;
    Ok(socket.into())
}

/// Hold the bridge port for as long as the app runs. When another iAi window
/// has it, say so once and keep looking, so this window takes over when that
/// one closes.
#[cfg(not(test))]
fn server_loop(inbound: Sender<ExtInbound>, outbound: Receiver<ExtOutbound>, token: String) {
    let addr: SocketAddr = ([127, 0, 0, 1], PORT).into();
    let mut waiting = false;
    let listener = loop {
        match bind_bridge_listener(addr) {
            Ok(listener) => break listener,
            Err(error) => {
                if !waiting {
                    waiting = true;
                    crate::diag::note("ext", &format!("port {PORT} not available: {error}"));
                    let _ = inbound.send(ExtInbound::Status(format!(
                        "Cổng {PORT} đang do cửa sổ iAi khác giữ — extension chỉ nối với cửa sổ \
                         mở trước"
                    )));
                }
                // Nothing can be sent while there is no client; an empty queue
                // with its sender gone means the app is closing.
                loop {
                    match outbound.try_recv() {
                        Ok(_) => {}
                        Err(TryRecvError::Empty) => break,
                        Err(TryRecvError::Disconnected) => return,
                    }
                }
                std::thread::sleep(PORT_RETRY);
            }
        }
    };
    if waiting {
        crate::diag::note("ext", &format!("port {PORT} taken over"));
        let _ = inbound.send(ExtInbound::Status(format!(
            "Đã nhận cổng {PORT} — extension nối được với cửa sổ này"
        )));
    }
    serve(listener, &inbound, &outbound, &token, PATIENCE);
}

/// Whether a WebSocket upgrade from `origin` may go on. A page's script always
/// sends the page's own origin, and no web page has business on this port; the
/// extension's service worker sends `chrome-extension://…`, and a client that is
/// not a browser sends none. The token still guards the image either way.
fn origin_allowed(origin: Option<&str>) -> bool {
    let Some(origin) = origin else {
        return true;
    };
    let origin = origin.trim().to_ascii_lowercase();
    !(origin.starts_with("http://")
        || origin.starts_with("https://")
        || origin.starts_with("file:")
        || origin == "null")
}

/// The WebSocket upgrade, given `limit` to complete. Also returns the `Origin`
/// the client named, whether or not it was let in.
fn accept_within(
    stream: std::net::TcpStream,
    limit: Duration,
) -> (
    Option<tungstenite::WebSocket<std::net::TcpStream>>,
    Option<String>,
) {
    use tungstenite::handshake::server::{ErrorResponse, Request, Response};

    // Short reads, retried until the deadline: one long read timeout would
    // abort an upgrade whose request merely arrived in two pieces.
    let _ = stream.set_read_timeout(Some(Duration::from_millis(100)));
    let _ = stream.set_write_timeout(Some(limit));
    let deadline = Instant::now() + limit;
    let origin = std::cell::RefCell::new(None);
    // The handshake callback's error type is tungstenite's to choose.
    #[allow(clippy::result_large_err)]
    let check = |request: &Request, response: Response| -> Result<Response, ErrorResponse> {
        let named = request
            .headers()
            .get("Origin")
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        let allowed = origin_allowed(named.as_deref());
        *origin.borrow_mut() = named;
        if allowed {
            Ok(response)
        } else {
            let mut refused = ErrorResponse::new(None);
            *refused.status_mut() = tungstenite::http::StatusCode::FORBIDDEN;
            Err(refused)
        }
    };
    let mut attempt = tungstenite::accept_hdr(stream, check);
    let ws = loop {
        match attempt {
            Ok(ws) => break Some(ws),
            Err(tungstenite::HandshakeError::Interrupted(mid)) if Instant::now() < deadline => {
                attempt = mid.handshake();
            }
            Err(_) => break None,
        }
    };
    (ws, origin.into_inner())
}

/// Accept loop: one client at a time. Reconnects after a drop.
fn serve(
    listener: TcpListener,
    inbound: &Sender<ExtInbound>,
    outbound: &Receiver<ExtOutbound>,
    token: &str,
    patience: Patience,
) {
    // Written to the flight recorder when it changes, to see what each browser
    // really sends.
    let mut origin_seen: Option<Option<String>> = None;
    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        let (ws, origin) = accept_within(stream, patience.upgrade);
        if origin_seen.as_ref() != Some(&origin) {
            crate::diag::note(
                "ext",
                &format!(
                    "connection from origin {origin:?}: {}",
                    if ws.is_some() {
                        "upgraded"
                    } else {
                        "turned away"
                    }
                ),
            );
            origin_seen = Some(origin);
        }
        let Some(mut ws) = ws else { continue };
        // A short per-message read timeout lets the single thread poll reads and
        // writes in turn.
        ws.get_ref()
            .set_read_timeout(Some(Duration::from_millis(120)))
            .ok();

        let mut authed = false;
        let hello_by = Instant::now() + patience.hello;

        loop {
            if !authed && Instant::now() >= hello_by {
                let _ = ws.close(None);
                break;
            }
            // Flush queued outbound commands (only once the client has authed).
            let mut send_err = false;
            while let Ok(cmd) = outbound.try_recv() {
                if !authed {
                    continue; // drop pre-auth commands
                }
                let json = match cmd {
                    ExtOutbound::Edit {
                        id,
                        site,
                        prompt,
                        image_b64,
                        clipboard,
                    } => serde_json::json!({
                        "type": "edit", "id": id, "site": site,
                        "prompt": prompt, "image": image_b64,
                        "clipboard": clipboard
                    })
                    .to_string(),
                    ExtOutbound::Cancel { id } => serde_json::json!({
                        "type": "cancel", "id": id
                    })
                    .to_string(),
                };
                if ws.send(Message::Text(json)).is_err() {
                    send_err = true;
                    break;
                }
            }
            if send_err {
                break;
            }

            match ws.read() {
                Ok(Message::Text(t)) => {
                    if handle_text(inbound, Some(&mut ws), t.as_str(), token, &mut authed)
                        .is_break()
                    {
                        break;
                    }
                }
                Ok(Message::Close(_)) => break,
                Ok(Message::Ping(p)) => {
                    let _ = ws.send(Message::Pong(p));
                }
                Ok(_) => {}
                Err(tungstenite::Error::Io(e))
                    if e.kind() == ErrorKind::WouldBlock || e.kind() == ErrorKind::TimedOut =>
                {
                    // No message within the read timeout — loop to flush outbound.
                }
                Err(_) => break,
            }
        }
        // Only a client that got as far as `hello` was ever announced.
        if authed && inbound.send(ExtInbound::Disconnected).is_err() {
            return;
        }
    }
}

use std::ops::ControlFlow;

fn handle_text(
    inbound: &Sender<ExtInbound>,
    mut ws: Option<&mut tungstenite::WebSocket<std::net::TcpStream>>,
    text: &str,
    token: &str,
    authed: &mut bool,
) -> ControlFlow<()> {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(text) else {
        return ControlFlow::Continue(());
    };
    match v["type"].as_str().unwrap_or("") {
        "hello" => {
            if v["token"].as_str() == Some(token) {
                *authed = true;
                let site = v["site"].as_str().unwrap_or("?").to_string();
                let _ = inbound.send(ExtInbound::Connected);
                let _ = inbound.send(ExtInbound::Status(format!("Extension đã kết nối ({site})")));
            } else {
                let message = "Sai token extension - copy lai token tu iAi vao popup".to_string();
                if let Some(ws) = ws.as_mut() {
                    let _ = ws.send(Message::Text(
                        serde_json::json!({ "type": "error", "id": 0, "message": message })
                            .to_string(),
                    ));
                }
                let _ = inbound.send(ExtInbound::Status(message));
                return ControlFlow::Break(());
            }
        }
        "status" if *authed => {
            if let Some(msg) = v["message"].as_str() {
                let _ = inbound.send(ExtInbound::Status(msg.to_string()));
            }
        }
        "error" if *authed => {
            let id = v["id"].as_u64().unwrap_or(0);
            let message = v["message"]
                .as_str()
                .unwrap_or("Extension khong hoan tat duoc request")
                .to_string();
            let _ = inbound.send(ExtInbound::Failed {
                id,
                message,
                origin: None,
            });
        }
        "result" if *authed => {
            if let Some(img) = v["image"].as_str() {
                let id = v["id"].as_u64().unwrap_or(0);
                let _ = inbound.send(ExtInbound::Result {
                    id,
                    image_b64: img.to_string(),
                    origin: None,
                });
            }
        }
        "result_clipboard" if *authed => {
            let id = v["id"].as_u64().unwrap_or(0);
            let _ = inbound.send(ExtInbound::ResultClipboard { id, origin: None });
        }
        _ => {}
    }
    ControlFlow::Continue(())
}

/// Put the upload on the OS clipboard so the extension can paste it natively.
/// Returns the read-back content hash (paste uses it to recognise iai's write).
fn write_upload_to_clipboard(small: &image::RgbaImage) -> Option<u64> {
    #[cfg(not(test))]
    {
        crate::app::os_clipboard::write_image(small.width(), small.height(), small.as_raw()).ok()
    }
    #[cfg(test)]
    {
        let _ = small;
        None
    }
}

fn downscale(img: image::DynamicImage, max_edge: u32) -> image::DynamicImage {
    let longest = img.width().max(img.height());
    if longest <= max_edge {
        return img;
    }
    let scale = max_edge as f32 / longest as f32;
    let nw = ((img.width() as f32 * scale).round() as u32).max(1);
    let nh = ((img.height() as f32 * scale).round() as u32).max(1);
    img.resize(nw, nh, image::imageops::FilterType::Lanczos3)
}

/// Decode a base64 PNG result into RGBA at exactly `w×h` (so it lines up as a
/// layer over the Background). Used by the app when a `Result` arrives.
/// Decode an extension result image at its NATIVE resolution — returns the RGBA
/// bytes plus the real pixel dimensions. Earlier this force-resized to the source
/// canvas size, which upscaled (and softened) any model output smaller than the
/// canvas; the result now keeps exactly the resolution the browser showed.
pub fn decode_result(image_b64: &str) -> Result<(Vec<u8>, u32, u32), String> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(image_b64.as_bytes())
        .map_err(|e| format!("decode base64: {e}"))?;
    let out = image::load_from_memory(&bytes).map_err(|e| format!("load result: {e}"))?;
    let rgba = out.to_rgba8();
    let (w, h) = (rgba.width(), rgba.height());
    Ok((rgba.into_raw(), w, h))
}

/// A fresh shared secret, 128 bits from the operating system's random source
/// (std seeds each `RandomState` from it; this keeps the crate free of a
/// dependency for one call).
fn gen_token() -> String {
    use std::hash::{BuildHasher, Hasher};
    let word = || {
        std::collections::hash_map::RandomState::new()
            .build_hasher()
            .finish()
    };
    format!("{:016x}{:016x}", word(), word())
}

/// Persist the token next to ai.json so it is STABLE across launches — the user
/// pastes it into the extension once, not every time iai restarts.
#[cfg(not(test))]
fn load_or_create_token() -> String {
    let path = token_path();
    if let Ok(s) = std::fs::read_to_string(&path) {
        let t = s.trim().to_string();
        if !t.is_empty() {
            return t;
        }
    }
    let t = gen_token();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = crate::core::atomic_file::write_bytes_atomic(&path, t.as_bytes());
    t
}

#[cfg(not(test))]
fn token_path() -> std::path::PathBuf {
    let dir = if let Ok(appdata) = std::env::var("APPDATA") {
        std::path::PathBuf::from(appdata).join("IAI")
    } else if let Ok(home) = std::env::var("HOME") {
        std::path::PathBuf::from(home)
            .join(".local")
            .join("share")
            .join("iai")
    } else {
        std::path::PathBuf::from(".")
    };
    dir.join("ext_token.txt")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_bridge() -> (ExtBridge, Sender<ExtInbound>, Receiver<ExtOutbound>) {
        let (in_tx, in_rx) = mpsc::channel();
        let (out_tx, out_rx) = mpsc::channel();
        let (ready_tx, ready_rx) = mpsc::channel();
        (
            ExtBridge {
                ready_tx,
                ready_rx,
                inbound: in_rx,
                outbound: out_tx,
                token: "good".to_string(),
                connected: true,
                status: String::new(),
                log: VecDeque::new(),
                last_clipboard_write: None,
                awaiting: false,
                awaiting_id: None,
                awaiting_started: None,
                awaiting_progress: false,
                awaiting_site: None,
                next_id: 1,
                origin: None,
                queue: VecDeque::new(),
            },
            in_tx,
            out_rx,
        )
    }

    #[test]
    fn decode_result_keeps_native_resolution() {
        // A 7x3 image must decode back as 7x3 — NOT resized to any canvas size.
        let img = image::RgbaImage::from_pixel(7, 3, image::Rgba([10, 20, 30, 255]));
        let mut png = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .expect("encode png");
        let b64 = base64::engine::general_purpose::STANDARD.encode(&png);
        let (rgba, w, h) = decode_result(&b64).expect("decode");
        assert_eq!((w, h), (7, 3), "native dimensions preserved");
        assert_eq!(rgba.len(), 7 * 3 * 4);
        assert_eq!(&rgba[0..4], &[10, 20, 30, 255]);
    }

    fn enqueue(bridge: &mut ExtBridge, doc_id: u32, site: &str) -> EnqueueOutcome {
        bridge
            .enqueue_edit(
                vec![10, 20, 30, 255],
                1,
                1,
                site,
                "edit".to_string(),
                doc_id,
                false,
            )
            .unwrap()
    }

    #[test]
    fn auth_gate_and_result_routing() {
        let (tx, rx) = mpsc::channel();

        // Wrong token → connection broken, not authed.
        let mut authed = false;
        let r = handle_text(
            &tx,
            None,
            r#"{"type":"hello","token":"bad","site":"gemini"}"#,
            "good",
            &mut authed,
        );
        assert!(r.is_break());
        assert!(!authed);

        // Right token → authed, continue.
        let mut authed = false;
        let r = handle_text(
            &tx,
            None,
            r#"{"type":"hello","token":"good","site":"gemini"}"#,
            "good",
            &mut authed,
        );
        assert!(r.is_continue());
        assert!(authed);

        // A result after auth is routed with its id.
        let _ = handle_text(
            &tx,
            None,
            r#"{"type":"result","id":7,"image":"QUJD"}"#,
            "good",
            &mut authed,
        );

        let mut got = false;
        while let Ok(ev) = rx.try_recv() {
            if let ExtInbound::Result { id, image_b64, .. } = ev {
                assert_eq!(id, 7);
                assert_eq!(image_b64, "QUJD");
                got = true;
            }
        }
        assert!(got, "result event should have been emitted");
    }

    /// A server on a port of the system's choosing.
    fn test_server(patience: Patience) -> (SocketAddr, Receiver<ExtInbound>, Sender<ExtOutbound>) {
        let listener = bind_bridge_listener(([127, 0, 0, 1], 0).into()).expect("bind");
        let addr = listener.local_addr().unwrap();
        let (in_tx, in_rx) = mpsc::channel();
        let (out_tx, out_rx) = mpsc::channel();
        std::thread::spawn(move || serve(listener, &in_tx, &out_rx, "good", patience));
        (addr, in_rx, out_tx)
    }

    const QUICK: Patience = Patience {
        upgrade: Duration::from_millis(300),
        hello: Duration::from_millis(300),
    };

    /// Ask for the WebSocket upgrade and return the first bytes of the answer.
    fn upgrade(addr: SocketAddr, origin: Option<&str>) -> (std::net::TcpStream, String) {
        use std::io::{Read, Write};
        let mut stream = std::net::TcpStream::connect(addr).expect("tcp connect");
        stream.set_read_timeout(Some(Duration::from_secs(10))).ok();
        let origin = origin.map_or(String::new(), |o| format!("Origin: {o}\r\n"));
        let request = format!(
            "GET / HTTP/1.1\r\nHost: 127.0.0.1\r\nUpgrade: websocket\r\n\
             Connection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
             {origin}Sec-WebSocket-Version: 13\r\n\r\n"
        );
        stream.write_all(request.as_bytes()).expect("write upgrade");
        let mut buf = [0u8; 256];
        let n = stream.read(&mut buf).expect("read the answer");
        let answer = String::from_utf8_lossy(&buf[..n]).into_owned();
        (stream, answer)
    }

    #[test]
    fn the_extension_and_a_plain_client_are_upgraded() {
        let (addr, _events, _commands) = test_server(PATIENCE);
        for origin in [Some("chrome-extension://abcdefghijklmnop"), None] {
            let (_stream, answer) = upgrade(addr, origin);
            assert!(
                answer.contains("101"),
                "{origin:?} must get 101 Switching Protocols, got: {answer}"
            );
        }
    }

    #[test]
    fn a_web_page_is_turned_away_before_it_can_speak() {
        let (addr, _events, _commands) = test_server(PATIENCE);
        for origin in ["https://evil.example", "http://localhost:3000", "null"] {
            let (_stream, answer) = upgrade(addr, Some(origin));
            assert!(answer.contains("403"), "{origin} got: {answer}");
        }
        // And the port is free again for the real extension at once.
        let (_stream, answer) = upgrade(addr, Some("chrome-extension://abcdefghijklmnop"));
        assert!(answer.contains("101"), "got: {answer}");
    }

    #[test]
    fn origins_are_judged_by_who_could_be_sending_them() {
        assert!(origin_allowed(None));
        assert!(origin_allowed(Some("chrome-extension://abcdefghijklmnop")));
        assert!(origin_allowed(Some("moz-extension://1234-5678")));
        assert!(!origin_allowed(Some("https://gemini.google.com")));
        assert!(!origin_allowed(Some("HTTP://127.0.0.1:8080")));
        assert!(!origin_allowed(Some("file://")));
        assert!(!origin_allowed(Some("null")));
    }

    #[test]
    fn a_second_listener_on_the_port_is_refused() {
        let first = bind_bridge_listener(([127, 0, 0, 1], 0).into()).expect("bind");
        let addr = first.local_addr().unwrap();
        assert!(
            bind_bridge_listener(addr).is_err(),
            "two windows must not share the port"
        );
        drop(first);
        assert!(bind_bridge_listener(addr).is_ok(), "free again once let go");
    }

    #[test]
    fn a_silent_connection_is_dropped_and_the_next_one_gets_in() {
        use std::io::Read;
        let (addr, _events, _commands) = test_server(QUICK);
        // Opens the port and says nothing, as a page probing localhost would.
        let mut silent = std::net::TcpStream::connect(addr).expect("tcp connect");
        silent.set_read_timeout(Some(Duration::from_secs(10))).ok();

        let (_stream, answer) = upgrade(addr, None);
        assert!(answer.contains("101"), "the one behind it got: {answer}");
        let mut buf = [0u8; 16];
        assert!(
            matches!(silent.read(&mut buf), Ok(0) | Err(_)),
            "the silent one was hung up on"
        );
    }

    #[test]
    fn a_client_that_never_says_hello_is_hung_up_on() {
        use std::io::Read;
        let (addr, events, _commands) = test_server(QUICK);
        let (mut stream, answer) = upgrade(addr, None);
        assert!(answer.contains("101"), "got: {answer}");
        // Either the close frame and then the end, or the end at once.
        let mut rest = Vec::new();
        let _ = stream.read_to_end(&mut rest);
        assert!(rest.len() <= 4, "nothing but a close frame: {rest:?}");
        assert!(
            events.try_recv().is_err(),
            "it was never announced, so it is not reported as gone either"
        );
        let (_stream, answer) = upgrade(addr, None);
        assert!(answer.contains("101"), "the next one got: {answer}");
    }

    #[test]
    fn a_token_is_fresh_each_time_and_32_hex_digits() {
        let (a, b) = (gen_token(), gen_token());
        assert_ne!(a, b);
        for token in [a, b] {
            assert_eq!(token.len(), 32);
            assert!(token.chars().all(|c| c.is_ascii_hexdigit()));
        }
    }

    #[test]
    fn result_before_auth_is_ignored() {
        let (tx, rx) = mpsc::channel();
        let mut authed = false;
        let _ = handle_text(
            &tx,
            None,
            r#"{"type":"result","id":1,"image":"x"}"#,
            "good",
            &mut authed,
        );
        assert!(rx.try_recv().is_err(), "pre-auth result must be dropped");
    }

    #[test]
    fn error_event_unlocks_awaiting_request() {
        let (mut bridge, tx, _out_rx) = test_bridge();
        bridge.awaiting = true;
        bridge.awaiting_id = Some(42);
        bridge.awaiting_started = Some(Instant::now());

        let mut authed = true;
        let _ = handle_text(
            &tx,
            None,
            r#"{"type":"error","id":42,"message":"timeout"}"#,
            "good",
            &mut authed,
        );
        bridge.drain();

        assert!(!bridge.awaiting);
        assert_eq!(bridge.awaiting_id, None);
        assert_eq!(bridge.status, "timeout");
    }

    #[test]
    fn cancel_for_doc_unlocks_local_request() {
        let (mut bridge, _in_tx, out_rx) = test_bridge();
        bridge.awaiting = true;
        bridge.awaiting_id = Some(9);
        bridge.awaiting_started = Some(Instant::now());
        bridge.origin = Some(EditOrigin {
            doc_id: 1,
            width: 2,
            height: 3,
            output_new_file: false,
        });

        assert!(bridge.cancel_for_doc(1));

        assert!(!bridge.awaiting);
        assert_eq!(bridge.awaiting_id, None);
        assert_eq!(bridge.origin, None);
        assert!(matches!(
            out_rx.try_recv(),
            Ok(ExtOutbound::Cancel { id: 9 })
        ));
    }

    #[test]
    fn queued_edit_waits_then_dispatches_after_result() {
        let (mut bridge, in_tx, out_rx) = test_bridge();
        assert_eq!(enqueue(&mut bridge, 1, "gemini"), EnqueueOutcome::Sent);
        assert!(matches!(
            out_rx.try_recv(),
            Ok(ExtOutbound::Edit { id: 1, .. })
        ));
        assert_eq!(
            enqueue(&mut bridge, 2, "chatgpt"),
            EnqueueOutcome::Queued(1)
        );
        assert!(
            out_rx.try_recv().is_err(),
            "queued edit must not hit socket"
        );

        in_tx
            .send(ExtInbound::Result {
                id: 1,
                image_b64: "result".to_string(),
                origin: None,
            })
            .unwrap();
        let events = bridge.drain();
        assert!(matches!(
            events.as_slice(),
            [ExtInbound::Result { id: 1, .. }]
        ));
        assert!(matches!(
            out_rx.try_recv(),
            Ok(ExtOutbound::Edit { id: 2, .. })
        ));
        assert_eq!(bridge.origin.unwrap().doc_id, 2);
    }

    #[test]
    fn cancel_for_doc_handles_queue_and_in_flight() {
        let (mut bridge, _in_tx, out_rx) = test_bridge();
        enqueue(&mut bridge, 1, "gemini");
        let _ = out_rx.try_recv();
        enqueue(&mut bridge, 2, "chatgpt");
        assert!(bridge.cancel_for_doc(2));
        assert_eq!(bridge.queue_len(), 0);
        assert!(bridge.cancel_for_doc(1));
        assert!(!bridge.awaiting);
        assert!(matches!(
            out_rx.try_recv(),
            Ok(ExtOutbound::Cancel { id: 1 })
        ));
    }

    #[test]
    fn timeout_fails_current_and_dispatches_queue_head() {
        let (mut bridge, _in_tx, out_rx) = test_bridge();
        enqueue(&mut bridge, 1, "gemini");
        let _ = out_rx.try_recv();
        enqueue(&mut bridge, 2, "chatgpt");
        bridge.awaiting_started = Some(Instant::now() - FIRST_PROGRESS_TIMEOUT);

        let events = bridge.drain();
        assert!(matches!(
            events.as_slice(),
            [ExtInbound::Failed { id: 1, .. }]
        ));
        assert!(matches!(
            out_rx.try_recv(),
            Ok(ExtOutbound::Edit { id: 2, .. })
        ));
    }

    #[test]
    fn disconnect_fails_in_flight_but_keeps_queue_for_reconnect() {
        let (mut bridge, in_tx, out_rx) = test_bridge();
        enqueue(&mut bridge, 1, "gemini");
        let _ = out_rx.try_recv();
        enqueue(&mut bridge, 2, "chatgpt");

        in_tx.send(ExtInbound::Disconnected).unwrap();
        let events = bridge.drain();
        assert!(matches!(
            events.as_slice(),
            [ExtInbound::Disconnected, ExtInbound::Failed { id: 1, .. }]
        ));
        assert_eq!(bridge.queue_len(), 1);
        assert!(out_rx.try_recv().is_err());

        in_tx.send(ExtInbound::Connected).unwrap();
        bridge.drain();
        assert!(matches!(
            out_rx.try_recv(),
            Ok(ExtOutbound::Edit { id: 2, .. })
        ));
    }

    #[test]
    fn stale_ready_edit_is_dropped_but_keeps_clipboard_ownership() {
        let (mut bridge, _in_tx, out_rx) = test_bridge();
        // A worker finishes preparing request 5 after it was cancelled.
        bridge
            .ready_tx
            .send(ReadyEdit {
                id: 5,
                site: "gemini".to_string(),
                prompt: "edit".to_string(),
                image_b64: "x".to_string(),
                clipboard_hash: Some(7),
            })
            .unwrap();
        bridge.drain();
        assert!(
            out_rx.try_recv().is_err(),
            "a cancelled request must not reach the socket"
        );
        assert_eq!(bridge.last_clipboard_write, Some(7));
    }

    #[test]
    fn remove_doc_jobs_culls_queued_job() {
        let (mut bridge, _in_tx, out_rx) = test_bridge();
        enqueue(&mut bridge, 1, "gemini");
        let _ = out_rx.try_recv();
        enqueue(&mut bridge, 2, "chatgpt");
        assert!(bridge.remove_doc_jobs(2));
        assert!(!bridge.doc_busy(2));
        assert_eq!(bridge.queue_len(), 0);
    }
}
