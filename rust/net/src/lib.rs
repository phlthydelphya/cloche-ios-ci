//! meet-signal transport for the standard build: one WebSocket per member and
//! the two REST calls a guest needs. Blocking on purpose: shells drive it from
//! a worker thread, with no async runtime to carry across the C ABI.
//!
//! TLS is rustls with the webpki roots. Plain `ws://` is accepted only when the
//! origin itself is plain `http://`, which the invite parser allows only for
//! localhost in development builds. Errors never carry tokens or message bodies.
#![forbid(unsafe_code)]

mod resolve;

use std::fmt;
use std::net::TcpStream;
use std::time::{Duration, Instant};

use serde::Deserialize as _;

use rustwinui_engine::beta::{self, BetaPass};
use rustwinui_engine::protocol::{
    Auth, InvitePayload, Message, RoomRules, TYPE_ERROR, TYPE_JOINED,
};
use tungstenite::client::IntoClientRequest;
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{HandshakeError, Message as Frame, WebSocket};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NetError {
    /// The origin is not http(s)://host[:port].
    BadOrigin,
    /// Could not connect, or the connection dropped.
    Connection,
    /// Nothing arrived in time.
    Timeout,
    /// The server closed the socket, with its fixed reason (never user data).
    Closed(String),
    /// The server answered with an `error` message: its text is a fixed
    /// string, and `code` names the refusal when the server gives one
    /// (`no-share-slot`, `share-rate`, ...).
    /// `client_id` is the member the refusal is about, when it names one
    /// (a Welcome's target).
    Server {
        error: String,
        code: String,
        client_id: String,
    },
    /// An HTTP status other than the one expected.
    Http(u16),
    /// The server's beta gate refused to open a room: it needs a beta pass,
    /// and none was given or it is no longer active.
    PassRequired,
    /// The server would not open a paid room for the host token
    /// ([`create_room`]'s `host_token`).
    TokenRefused(TokenRefusal),
    /// A body or frame that does not parse.
    Protocol,
}

/// Why meet-signal refused a host token (site/rooms.go `admitToken`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenRefusal {
    /// Malformed, forged, spent, or this server takes no host tokens.
    Invalid,
    /// Its key has not started yet: the device clock or the server's is off.
    NotActive,
    /// Its key has expired: a new token is needed.
    Expired,
    /// It already holds as many open rooms as its plan allows.
    ConcurrentLimit,
}

impl TokenRefusal {
    /// The refusal the server's `error` code names; anything unknown is
    /// [`TokenRefusal::Invalid`].
    fn from_code(code: &str) -> Self {
        match code {
            "key_not_active" => Self::NotActive,
            "key_expired" => Self::Expired,
            "concurrent_limit" => Self::ConcurrentLimit,
            _ => Self::Invalid,
        }
    }
}

impl fmt::Display for NetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NetError::BadOrigin => f.write_str("not a Cloche address"),
            NetError::Connection => f.write_str("could not reach the server"),
            NetError::Timeout => f.write_str("the server did not answer in time"),
            NetError::Closed(r) => write!(f, "the server closed the connection ({r})"),
            NetError::Server { error, .. } => write!(f, "the server refused: {error}"),
            NetError::Http(s) => write!(f, "the server answered {s}"),
            NetError::PassRequired => f.write_str("starting a room needs a beta pass"),
            NetError::TokenRefused(r) => write!(f, "the server refused the host token ({r:?})"),
            NetError::Protocol => f.write_str("the server sent something unexpected"),
        }
    }
}

impl std::error::Error for NetError {}

pub type Result<T> = std::result::Result<T, NetError>;

fn ws_url(origin: &str) -> Result<String> {
    ws_url_at(origin, "/ws")
}

fn ws_url_at(origin: &str, path: &str) -> Result<String> {
    if let Some(rest) = origin.strip_prefix("https://") {
        Ok(format!("wss://{rest}{path}"))
    } else if let Some(rest) = origin.strip_prefix("http://") {
        Ok(format!("ws://{rest}{path}"))
    } else {
        Err(NetError::BadOrigin)
    }
}

/// `/bridge?token=…`, the token percent-encoded as the web's encodeURIComponent.
fn bridge_url(origin: &str, token: &str) -> Result<String> {
    let mut query = String::with_capacity(token.len());
    for b in token.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            query.push(b as char);
        } else {
            query.push_str(&format!("%{b:02X}"));
        }
    }
    ws_url_at(origin, &format!("/bridge?token={query}"))
}

/// Connecting, and each step of the handshake, takes at most this long; a
/// write that can't go out for this long is a dropped line.
pub(crate) const DIAL: Duration = Duration::from_secs(10);

/// A WebSocket to `url`. Unlike `tungstenite::connect` it gives up on a name
/// lookup or an address that never answers, as on a phone between two networks
/// or a network that drops DNS answers.
fn dial(url: &str) -> Result<WebSocket<MaybeTlsStream<TcpStream>>> {
    let request = url.into_client_request().map_err(|_| NetError::BadOrigin)?;
    let uri = request.uri();
    let host = uri.host().ok_or(NetError::BadOrigin)?;
    let secure = uri.scheme_str() == Some("wss");
    let port = uri.port_u16().unwrap_or(if secure { 443 } else { 80 });
    let tcp = resolve::resolve(&resolve::target(host, port))
        .map_err(|_| NetError::Connection)?
        .into_iter()
        .take(resolve::TRIES)
        .find_map(|a| TcpStream::connect_timeout(&a, DIAL).ok())
        .ok_or(NetError::Connection)?;
    tcp.set_nodelay(true)
        .and_then(|()| tcp.set_read_timeout(Some(DIAL)))
        .and_then(|()| tcp.set_write_timeout(Some(DIAL)))
        .map_err(|_| NetError::Connection)?;
    match tungstenite::client_tls(request, tcp) {
        Ok((ws, _)) => Ok(ws),
        Err(HandshakeError::Failure(tungstenite::Error::Http(r))) => {
            Err(NetError::Http(r.status().as_u16()))
        }
        Err(_) => Err(NetError::Connection),
    }
}

fn set_read_timeout(ws: &mut WebSocket<MaybeTlsStream<TcpStream>>, t: Option<Duration>) {
    let tcp = match ws.get_mut() {
        MaybeTlsStream::Plain(s) => s,
        MaybeTlsStream::Rustls(s) => s.get_mut(),
        _ => return,
    };
    let _ = tcp.set_read_timeout(t);
}

fn set_nonblocking(ws: &mut WebSocket<MaybeTlsStream<TcpStream>>, on: bool) {
    let tcp = match ws.get_mut() {
        MaybeTlsStream::Plain(s) => s,
        MaybeTlsStream::Rustls(s) => s.get_mut(),
        _ => return,
    };
    let _ = tcp.set_nonblocking(on);
}

/// The reason meet-signal closes a guest whose invite or return pass the door
/// does not accept (revoked, rotated, expired or wrong): the same words as the
/// knock's outcome, so it ends as a refused knock does.
pub const DOOR_REFUSED: &str = "invite-invalid";

/// The reason meet-signal closes a connection when the room, or the door for
/// guests who have not knocked yet, is full (`refuseTaken`).
pub const ROOM_FULL: &str = "duplicate clientId or room full";

/// The edge (cloche deploy/caddy) answers a /ws upgrade over its per-address
/// limit (8 in any 10 s) with 429. People on one address (a household, an
/// office, a carrier NAT) can meet it together, so the upgrade is tried again
/// about every 3 s, four times, covering that window, as the web client does.
const REFUSED_UPGRADE_RETRIES: u32 = 4;
const REFUSED_UPGRADE_WAIT: Duration = Duration::from_millis(2500);

/// The door holds at most 10 guests who have not knocked yet, so a crowd
/// arriving in the same second can find it full for a moment: a guest tries
/// again twice, a second or two apart, as the web client does.
const DOOR_FULL_RETRIES: u32 = 2;
const DOOR_FULL_WAIT: Duration = Duration::from_millis(1000);

/// Runs `attempt`, and again after `wait` plus up to a second, at most
/// `retries` more times while it fails with an error `retry` accepts.
fn again<T>(
    retries: u32,
    wait: Duration,
    retry: impl Fn(&NetError) -> bool,
    mut attempt: impl FnMut() -> Result<T>,
    sleep: impl Fn(Duration),
) -> Result<T> {
    let mut tries = 0;
    loop {
        match attempt() {
            Err(e) if tries < retries && retry(&e) => {
                tries += 1;
                sleep(wait + jitter());
            }
            r => return r,
        }
    }
}

/// Up to a second, so callers turned away together don't all come back at once.
fn jitter() -> Duration {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    Duration::from_millis(u64::from(nanos % 1000))
}

/// The server pings every 20 s (meet-signal `pingPeriod`): a line that has
/// carried nothing for this long is dead, though the socket has not said so.
const SILENCE: Duration = Duration::from_secs(45);

/// One member's signaling connection.
pub struct Signal {
    ws: WebSocket<MaybeTlsStream<TcpStream>>,
    /// When anything last arrived, pings included.
    heard: Instant,
    lost: bool,
}

impl fmt::Debug for Signal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Signal(..)")
    }
}

impl Signal {
    /// Connects, sends the auth message, and waits for `joined`.
    /// `creator_token` makes this connection the room's host.
    pub fn connect(
        origin: &str,
        room: &str,
        client_id: &str,
        creator_token: Option<&str>,
    ) -> Result<(Self, Message)> {
        Self::auth(
            origin,
            Auth {
                creator_token,
                ..Auth::new(room, client_id)
            },
        )
    }

    /// A guest connects, shows its door credentials, and waits for `joined`:
    /// the invite it will knock with and, when a moderator sent it back to the
    /// waiting room, the return pass (empty when there is none). Since
    /// meet-signal's door check (cloche e42a65c) a guest without live ones is
    /// closed with [`DOOR_REFUSED`]; nothing is spent at the door, and the
    /// knock checks both again.
    pub fn visit(
        origin: &str,
        room: &str,
        client_id: &str,
        invite: &InvitePayload,
        return_pass: &str,
    ) -> Result<(Self, Message)> {
        again(
            DOOR_FULL_RETRIES,
            DOOR_FULL_WAIT,
            |e| matches!(e, NetError::Closed(r) if r == ROOM_FULL),
            || Self::auth(origin, Auth::guest(room, client_id, invite, return_pass)),
            std::thread::sleep,
        )
    }

    /// The host's line dropped: takes its seat back inside the server's grace
    /// window, with the `token` of its last `joined`. Until the server has
    /// noticed the drop it answers [`NetError::Closed`] as for a duplicate.
    pub fn reclaim(
        origin: &str,
        room: &str,
        client_id: &str,
        token: &str,
    ) -> Result<(Self, Message)> {
        Self::auth(
            origin,
            Auth {
                session_token: Some(token),
                ..Auth::new(room, client_id)
            },
        )
    }

    fn auth(origin: &str, auth: Auth<'_>) -> Result<(Self, Message)> {
        let url = ws_url(origin)?;
        let ws = again(
            REFUSED_UPGRADE_RETRIES,
            REFUSED_UPGRADE_WAIT,
            |e| *e == NetError::Http(429),
            || dial(&url),
            std::thread::sleep,
        )?;
        let mut s = Self {
            ws,
            heard: Instant::now(),
            lost: false,
        };
        s.send_json(&auth)?;
        let joined = s.recv_kind(TYPE_JOINED, Duration::from_secs(10))?;
        Ok((s, joined))
    }

    /// The line dropped, as opposed to the server ending it with a reason.
    pub fn is_lost(&self) -> bool {
        self.lost
    }

    /// Nothing arrived in time; past [`SILENCE`] the line is dead.
    fn quiet(&mut self) -> NetError {
        if self.heard.elapsed() < SILENCE {
            return NetError::Timeout;
        }
        self.dropped()
    }

    fn dropped(&mut self) -> NetError {
        self.lost = true;
        NetError::Connection
    }

    fn send_json<T: serde::Serialize>(&mut self, v: &T) -> Result<()> {
        let text = serde_json::to_string(v).map_err(|_| NetError::Protocol)?;
        self.ws.send(Frame::text(text)).map_err(|_| self.dropped())
    }

    pub fn send(&mut self, m: &Message) -> Result<()> {
        self.send_json(m)
    }

    /// A message already here, without waiting for one.
    fn read_ready(&mut self) -> tungstenite::Result<Frame> {
        set_nonblocking(&mut self.ws, true);
        let frame = self.ws.read();
        set_nonblocking(&mut self.ws, false);
        frame
    }

    /// The next message, answering pings on the way. `error` messages become `NetError::Server`.
    /// With no `timeout` it only looks at what has already arrived.
    pub fn recv(&mut self, timeout: Duration) -> Result<Message> {
        let deadline = Instant::now() + timeout;
        loop {
            let frame = if timeout.is_zero() {
                self.read_ready()
            } else {
                let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                    return Err(self.quiet());
                };
                set_read_timeout(&mut self.ws, Some(left.max(Duration::from_millis(1))));
                self.ws.read()
            };
            if frame.is_ok() {
                self.heard = Instant::now();
            }
            match frame {
                Ok(Frame::Text(t)) => {
                    let m: Message =
                        serde_json::from_str(t.as_str()).map_err(|_| NetError::Protocol)?;
                    if m.kind == TYPE_ERROR {
                        return Err(NetError::Server {
                            error: m.error,
                            code: m.code,
                            client_id: m.client_id,
                        });
                    }
                    return Ok(m);
                }
                Ok(Frame::Close(c)) => {
                    let reason = c.map(|c| c.reason.to_string()).unwrap_or_default();
                    self.lost = reason.is_empty();
                    return Err(NetError::Closed(reason));
                }
                Ok(_) => continue, // ping, pong and binary frames: tungstenite answers pings itself
                Err(tungstenite::Error::Io(e))
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    return Err(self.quiet());
                }
                Err(_) => return Err(self.dropped()),
            }
        }
    }

    /// The next message of `kind`, skipping others (room rules, door counts, ...).
    pub fn recv_kind(&mut self, kind: &str, timeout: Duration) -> Result<Message> {
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline
                .checked_duration_since(Instant::now())
                .ok_or(NetError::Timeout)?;
            let m = self.recv(left)?;
            if m.kind == kind {
                return Ok(m);
            }
        }
    }

    pub fn close(mut self) {
        self.hang_up();
    }

    /// Closes the line without giving it up, for one that takes its place.
    pub fn hang_up(&mut self) {
        let _ = self.ws.close(None);
        let _ = self.ws.flush();
    }
}

/// A receiver's bridge channel: meet-signal's `/bridge` proxy to its JVB
/// endpoint (app.js `openBridge`). The server reads the bridge's source maps
/// on the way through and re-offers from them, so the channel must stay open
/// and be read; what it carries is the server's business, not the member's.
/// The member sends its ReceiverVideoConstraints on it.
pub struct Bridge {
    ws: WebSocket<MaybeTlsStream<TcpStream>>,
}

impl fmt::Debug for Bridge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Bridge(..)")
    }
}

impl Bridge {
    /// Opens the channel a `bridge-token` grants.
    pub fn open(origin: &str, token: &str) -> Result<Self> {
        let ws = dial(&bridge_url(origin, token)?)?;
        Ok(Self { ws })
    }

    /// Reads and drops whatever has arrived, without waiting. An error means
    /// the channel is gone.
    pub fn drain(&mut self) -> Result<()> {
        set_read_timeout(&mut self.ws, Some(Duration::from_millis(1)));
        loop {
            match self.ws.read() {
                Ok(Frame::Close(c)) => {
                    return Err(NetError::Closed(
                        c.map(|c| c.reason.to_string()).unwrap_or_default(),
                    ))
                }
                Ok(_) => continue,
                Err(tungstenite::Error::Io(e))
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    return Ok(())
                }
                Err(_) => return Err(NetError::Connection),
            }
        }
    }

    /// Sends one Colibri message, such as ReceiverVideoConstraints.
    pub fn send(&mut self, text: &str) -> Result<()> {
        self.ws
            .send(Frame::text(text))
            .map_err(|_| NetError::Connection)
    }

    pub fn close(mut self) {
        let _ = self.ws.close(None);
        let _ = self.ws.flush();
    }
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Created {
    creator_token: String,
}

/// Whether `pass` has the shape of a beta pass: the gate's tokens are
/// unpadded base64url. Anything else is never put in a header.
pub fn is_beta_pass(pass: &str) -> bool {
    (16..=128).contains(&pass.len())
        && pass
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// meet-signal's cap on the whole `Authorization` header (hosttoken.go
/// `maxHeader`), less `"ClocheToken "`.
const MAX_HOST_TOKEN: usize = 1024 - HOST_TOKEN_SCHEME.len() - 1;
const HOST_TOKEN_SCHEME: &str = "ClocheToken";

/// Whether `token` has the shape of a host token: base64url of its JSON,
/// within the server's size. Anything else is never put in a header.
pub fn is_host_token(token: &str) -> bool {
    (1..=MAX_HOST_TOKEN).contains(&token.len())
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'=')
}

/// `POST /api/rooms {roomId}`: creates a room; the creator token makes the first
/// connection that presents it the host. Returned in memory only. A server in
/// private beta opens rooms only for a beta pass: `pass` goes with this request
/// alone, as the browser's cookie would. `host_token`, a blind ClocheToken
/// from billing, opens a paid room: the server learns the plan, never who
/// paid. A token it refuses opens no room at all, never a free one.
pub fn create_room(
    origin: &str,
    room_id: &str,
    pass: Option<&str>,
    host_token: Option<&str>,
) -> Result<String> {
    let mut req = resolve::agent().post(&format!("{origin}/api/rooms"));
    if let Some(pass) = pass {
        if !is_beta_pass(pass) {
            return Err(NetError::PassRequired);
        }
        req = req.set("Cookie", &format!("{}={pass}", beta::COOKIE));
    }
    if let Some(token) = host_token {
        if !is_host_token(token) {
            return Err(NetError::TokenRefused(TokenRefusal::Invalid));
        }
        req = req.set("Authorization", &format!("{HOST_TOKEN_SCHEME} {token}"));
    }
    let resp = req
        .send_json(serde_json::json!({ "roomId": room_id }))
        .map_err(|e| match e {
            ureq::Error::Status(401 | 429, r) if host_token.is_some() => {
                NetError::TokenRefused(token_refusal(r))
            }
            other => gate_err(other),
        })?;
    if resp.status() != 201 {
        return Err(NetError::Http(resp.status()));
    }
    let c: Created = resp.into_json().map_err(|_| NetError::Protocol)?;
    Ok(c.creator_token)
}

/// The refusal a token error's body names (site/rooms.go `writeTokenError`).
fn token_refusal(r: ureq::Response) -> TokenRefusal {
    #[derive(serde::Deserialize)]
    struct Body {
        error: String,
    }
    use std::io::Read as _;
    let mut text = String::new();
    // A token error is a small JSON object; read no more than that.
    let _ = r.into_reader().take(1024).read_to_string(&mut text);
    serde_json::from_str::<Body>(&text)
        .map_or(TokenRefusal::Invalid, |b| TokenRefusal::from_code(&b.error))
}

/// `POST /api/rooms/{room}/keypackages`, authorized by this connection's token.
pub fn upload_key_package(
    origin: &str,
    room: &str,
    token: &str,
    client_id: &str,
    key_package: &[u8],
) -> Result<()> {
    let resp = resolve::agent()
        .post(&format!("{origin}/api/rooms/{room}/keypackages"))
        .set("Authorization", &format!("Bearer {token}"))
        .send_json(serde_json::json!({
            "clientId": client_id,
            "keyPackage": rustwinui_engine::protocol::b64(key_package),
        }))
        .map_err(http_err)?;
    match resp.status() {
        200..=299 => Ok(()),
        s => Err(NetError::Http(s)),
    }
}

/// `GET /api/rooms/{room}/meta`: the room's rules for cameras and mics, read
/// before the knock (the web's RoomGate). `Http(404)` means no such room.
pub fn room_rules(origin: &str, room: &str) -> Result<Option<RoomRules>> {
    let resp = resolve::agent()
        .get(&format!("{origin}/api/rooms/{room}/meta"))
        .timeout(Duration::from_secs(10))
        .call()
        .map_err(http_err)?;
    let body: serde_json::Value = resp.into_json().map_err(|_| NetError::Protocol)?;
    // Rules that aren't an object ask nothing, as the web reads them.
    Ok(body
        .get("rules")
        .and_then(|r| RoomRules::deserialize(r).ok())
        .and_then(RoomRules::asks))
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Fetched {
    key_package: String,
}

/// Host: `GET /api/rooms/{room}/keypackages/{clientId}`. Single use: the server
/// deletes the package as it hands it over.
pub fn fetch_key_package(
    origin: &str,
    room: &str,
    token: &str,
    client_id: &str,
) -> Result<Vec<u8>> {
    let resp = resolve::agent()
        .get(&format!(
            "{origin}/api/rooms/{room}/keypackages/{client_id}"
        ))
        .set("Authorization", &format!("Bearer {token}"))
        .call()
        .map_err(http_err)?;
    let f: Fetched = resp.into_json().map_err(|_| NetError::Protocol)?;
    rustwinui_engine::protocol::unb64_vec(&f.key_package, 256 * 1024).ok_or(NetError::Protocol)
}

/// Longest wait for one question to the beta gate.
const GATE_TIMEOUT: Duration = Duration::from_secs(10);

/// Whether the beta gate on `origin` takes `pass`: it answers a pass link with a redirect home
/// when the pass is active, and refuses it otherwise. The pass travels in the URL, as the gate
/// expects, and only over the origin's own scheme (https outside development).
pub fn beta_pass_active(origin: &str, pass: &BetaPass) -> Result<bool> {
    let agent = resolve::agent_builder()
        .redirects(0)
        .timeout(GATE_TIMEOUT)
        .build();
    match agent
        .get(&format!("{origin}/"))
        .query("beta_pass", pass.as_str())
        .call()
    {
        Ok(r) => Ok(r.status() == 302 && r.header("Location") == Some("/")),
        Err(e) => match gate_err(e) {
            NetError::PassRequired => Ok(false),
            other => Err(other),
        },
    }
}

/// The Telegram bot the beta gate on `origin` hands passes out through, as its notice page links
/// it (`https://t.me/<bot>`; the gate learns the name from Telegram). `None` when the page names
/// no bot or the gate cannot be reached. Nothing is sent but the page request.
pub fn beta_pass_bot(origin: &str) -> Option<String> {
    let resp = match resolve::agent()
        .get(&format!("{origin}/beta/notice"))
        .timeout(GATE_TIMEOUT)
        .call()
    {
        Ok(r) => r,
        // The gate draws its notice with its refusal status.
        Err(ureq::Error::Status(_, r)) => r,
        Err(_) => return None,
    };
    let mut page = String::new();
    std::io::Read::read_to_string(
        &mut std::io::Read::take(resp.into_reader(), 64 * 1024),
        &mut page,
    )
    .ok()?;
    telegram_bot(&page)
}

/// The first `https://t.me/<name>` in `page` whose name is a Telegram username (5 to 32 of
/// A-Z, a-z, 0-9 and `_`).
fn telegram_bot(page: &str) -> Option<String> {
    page.match_indices("https://t.me/").find_map(|(at, link)| {
        let name: String = page[at + link.len()..]
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect();
        (5..=32).contains(&name.len()).then_some(name)
    })
}

/// `http_err`, with the beta gate's refusal told apart.
fn gate_err(e: ureq::Error) -> NetError {
    match e {
        ureq::Error::Status(403, r) if r.header(beta::DENY_HEADER) == Some(beta::PASS_REQUIRED) => {
            NetError::PassRequired
        }
        other => http_err(other),
    }
}

fn http_err(e: ureq::Error) -> NetError {
    match e {
        ureq::Error::Status(code, _) => NetError::Http(code),
        ureq::Error::Transport(_) => NetError::Connection,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_host_token_of_its_shape_goes_in_a_header() {
        assert!(is_host_token("eyJ2IjoxLCJrZXlfaWQiOiJrMSJ9"));
        assert!(!is_host_token(""));
        assert!(!is_host_token("abc def"));
        assert!(!is_host_token("abc\r\nX-Evil: 1"));
        assert!(is_host_token(&"a".repeat(MAX_HOST_TOKEN)));
        assert!(!is_host_token(&"a".repeat(MAX_HOST_TOKEN + 1)));
    }

    #[test]
    fn each_token_error_code_names_its_refusal() {
        assert_eq!(
            TokenRefusal::from_code("key_expired"),
            TokenRefusal::Expired
        );
        assert_eq!(
            TokenRefusal::from_code("key_not_active"),
            TokenRefusal::NotActive
        );
        assert_eq!(
            TokenRefusal::from_code("concurrent_limit"),
            TokenRefusal::ConcurrentLimit
        );
        assert_eq!(
            TokenRefusal::from_code("token_invalid"),
            TokenRefusal::Invalid
        );
        assert_eq!(TokenRefusal::from_code("anything"), TokenRefusal::Invalid);
    }

    #[test]
    fn only_a_pass_of_the_gates_shape_goes_in_a_header() {
        assert!(is_beta_pass("hTq0-c_9ZkLmNoPqRsTuVwXyZ012345"));
        assert!(!is_beta_pass("short"));
        assert!(!is_beta_pass("hTq0c9ZkLmNoPqRs; other=1"));
        assert!(!is_beta_pass("hTq0c9ZkLmNoPqRs\r\nX-Evil: 1"));
        assert!(!is_beta_pass(&"a".repeat(129)));
    }

    #[test]
    fn the_gates_bot_is_read_from_its_notice() {
        let page = r#"<a class="btn" href="https://t.me/cloche_beta_bot" rel="noreferrer">"#;
        assert_eq!(telegram_bot(page).as_deref(), Some("cloche_beta_bot"));
        assert_eq!(telegram_bot("no link here"), None);
        assert_eq!(
            telegram_bot(r#"href="https://t.me/abc""#),
            None,
            "too short"
        );
        assert_eq!(
            telegram_bot(r#"https://t.me/"><a href="https://t.me/second_bot""#).as_deref(),
            Some("second_bot")
        );
    }

    #[test]
    fn again_retries_only_what_it_is_told_to_and_stops_at_the_limit() {
        use std::cell::Cell;
        let calls = Cell::new(0);
        let slept = Cell::new(0);
        let refused = || {
            calls.set(calls.get() + 1);
            Err::<(), _>(NetError::Http(429))
        };
        let r = again(
            4,
            Duration::ZERO,
            |e| *e == NetError::Http(429),
            refused,
            |_| slept.set(slept.get() + 1),
        );
        assert_eq!(r, Err(NetError::Http(429)));
        assert_eq!(
            (calls.get(), slept.get()),
            (5, 4),
            "four retries, then the error"
        );

        calls.set(0);
        let other = || {
            calls.set(calls.get() + 1);
            Err::<(), _>(NetError::Http(403))
        };
        assert_eq!(
            again(
                4,
                Duration::ZERO,
                |e| *e == NetError::Http(429),
                other,
                |_| ()
            ),
            Err(NetError::Http(403))
        );
        assert_eq!(calls.get(), 1, "another error is not retried");

        calls.set(0);
        let full_then_in = || {
            calls.set(calls.get() + 1);
            if calls.get() < 3 {
                Err(NetError::Closed(ROOM_FULL.into()))
            } else {
                Ok(7)
            }
        };
        let door = |e: &NetError| matches!(e, NetError::Closed(r) if r == ROOM_FULL);
        assert_eq!(again(2, Duration::ZERO, door, full_then_in, |_| ()), Ok(7));
        assert_eq!(calls.get(), 3, "a full door, twice, then in");
    }

    #[test]
    fn jitter_is_under_a_second() {
        for _ in 0..50 {
            assert!(jitter() < Duration::from_secs(1));
        }
    }

    #[test]
    fn ws_urls_follow_the_origin_scheme() {
        assert_eq!(
            ws_url("https://getcloche.app").unwrap(),
            "wss://getcloche.app/ws"
        );
        assert_eq!(
            ws_url("http://localhost:18089").unwrap(),
            "ws://localhost:18089/ws"
        );
        assert_eq!(ws_url("ftp://x").unwrap_err(), NetError::BadOrigin);
    }

    #[test]
    fn bridge_tokens_are_encoded_as_the_web_encodes_them() {
        assert_eq!(
            bridge_url("http://localhost:18089", "aGk_-x.c2ln").unwrap(),
            "ws://localhost:18089/bridge?token=aGk_-x.c2ln"
        );
        assert_eq!(
            bridge_url("https://getcloche.app", "a b/+=").unwrap(),
            "wss://getcloche.app/bridge?token=a%20b%2F%2B%3D"
        );
    }
}
