//! Phone access: the host's web client and its API, over plain HTTP/1.1 on
//! loopback (`127.0.0.1`, and `::1` when the machine has it), for
//! `tailscale serve --bg http://127.0.0.1:<port>/<prefix>` to put HTTPS in
//! front of on the owner's tailnet. One request per connection; the event
//! streams stay open. Every path below is served only under `/<prefix>`
//! ([`prefix`]); anything else is 404.
//!
//! - `GET /`, `/app.js`, `/app.css`, `/manifest.webmanifest`, `/sw.js`,
//!   `/icon.svg`: the client, built into the server (`crates/server/web`).
//! - `GET /api/events`: Server-Sent Events, `machines` with every machine
//!   of the hub (`hub.rs`) on connect and on every change.
//! - `GET /api/session?machine=<id>&session=<id>`: Server-Sent Events,
//!   `snapshot` `{messages,state,questions}`, then `record` per Pi record,
//!   `resolved` `{id}`, and `ended` `{reason}` last.
//! - `POST /api/command` `{machine,session,command}`: the Pi response.
//! - `POST /api/answer` `{machine,session,id,value|confirmed|cancelled}`:
//!   `{ok:true}`, or `{error}`.
//! - `GET /api/browse?machine=<id>&path=<path>`: the server's `folder`.
//! - `POST /api/open` `{machine,cwd}`: `{session}`.
//! - `GET /api/bots?machine=<id>`: the machine's private bot names and ids.
//! - `POST /api/bot-create` `{machine,name,cwd,instructions}`: create that bot
//!   and answer `{machine,bot}` with the definition the machine now holds.
//!   The machine's own validation decides, so a bad name, folder or set of
//!   instructions is refused with its reason.
//! - `GET /api/bot-assignments?machine=<id>&botId=<id>`: the bot's history.
//! - `POST /api/bot-assignments` `{machine,botId,submissionId,text}`: the
//!   recorded assignment, not a session or running work.
//! - `GET /api/bot-assignment-replies?machine=<id>&botId=<id>&assignmentId=<id>`:
//!   queued replies in append order for one assignment.
//! - `POST /api/bot-assignment-replies` `{machine,botId,assignmentId,replyId,text}`:
//!   the recorded reply, not delivered input or running work.
//! - `GET /api/bot-assignment-run?machine=<id>&botId=<id>&assignmentId=<id>`:
//!   read delivery and session availability without starting anything.
//! - `POST /api/bot-assignment-run` `{machine,botId,assignmentId}`: explicitly
//!   start that assignment and return the same run status projection.
//! - `POST /api/bot-delete` `{machine,botId}`: delete that bot (its
//!   conversations stay) and answer `{machine,botId,deleted:true}`.
//! - `GET /api/bot-daily?machine=<id>&botId=<id>`: `{machine,botId,daily}`,
//!   the bot's daily rule (`{workKey,text}`, with `time` and `days` when
//!   chosen) or `null`, and `clock` (`{time,utcOffsetMinutes}`) when the
//!   machine's server reports it.
//! - `POST /api/bot-daily` `{machine,botId,daily}`: set that rule, or turn it
//!   off with `null`; the same answer.
//!
//! Who gets in ([`admit`]): only connections from this machine, naming it
//! (`127.0.0.1`, `localhost`, `::1`) or its own MagicDNS name as the host,
//! so a web page elsewhere can't reach it by renaming itself to loopback.
//! `tailscale serve` adds `Tailscale-User-Login`, which must be this
//! machine's owner in Tailscale; a request without it is served only with
//! `--web-local`, for testing on this machine. That is read from Tailscale
//! again after [`MACHINE_FOR`]. No CORS, and no change a page of another
//! site asks for ([`same_site`], any method but `GET`): `Sec-Fetch-Site:
//! cross-site`, or an `Origin` other than this server's own, gets 403, and a `POST` must be
//! `application/json` (415), which a page elsewhere can't send without
//! CORS. API answers are never cached. Any process on this machine can
//! send those headers, so the prefix, which only the owner and `tailscale
//! serve` know, is what keeps another account out.
//!
//! Limits: [`CONNECTIONS`] at once (one more is closed at once), a request's
//! head and body within [`READ_DEADLINE`] in all, its head read and let in
//! before its body is, up to [`HEADERS`] headers (431 past them), and a body
//! only with a `Content-Length` (411).

use std::collections::{BTreeMap, HashMap};
use std::io::{Read as _, Write as _};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result};
use serde_json::{Value, json};

use crate::hub::{Failure, Hub};
use crate::tailnet::Tailscale;
use pi_rpc::remote::relay as wire;

/// The port phone access listens on unless told another.
pub const DEFAULT_PORT: u16 = 47472;

/// How often an idle event stream gets a comment, so proxies keep it and a
/// phone that left is noticed.
const KEEP_ALIVE: Duration = Duration::from_secs(15);

/// The longest request head, and body.
const HEAD_LIMIT: usize = 16 * 1024;
const BODY_LIMIT: usize = 1024 * 1024;
/// A message to the agent may carry images the phone already shrank: its
/// body may be larger, and take longer to arrive over a phone's network.
const COMMAND_LIMIT: usize = 24 * 1024 * 1024;
const COMMAND_DEADLINE: Duration = Duration::from_secs(120);
/// At most this many bodies larger than [`BODY_LIMIT`] are read at once;
/// another gets 503, so memory stays bounded.
const LARGE_BODIES: usize = 2;
static LARGE_READING: AtomicUsize = AtomicUsize::new(0);

/// The Desktop requests the phone may make of a session: what it reads, and
/// the few changes the composer offers (cancel a subagent or a job, refresh
/// the subscription usage, apply a profile). Settings, telemetry, sessions
/// and credentials stay with the computer.
const DESKTOP_METHODS: [&str; 13] = [
    "get_subscription_usage",
    "refresh_subscription_usage",
    "get_usage_stats",
    "list_subagents",
    "cancel_subagent",
    "list_jobs",
    "get_job_output",
    "cancel_job",
    "get_changes",
    "get_change_diff",
    "get_config",
    "apply_profile",
    "get_status",
];

/// The most headers a request may have.
const HEADERS: usize = 64;

/// How long a request, head and body, may take to arrive in all, and a
/// write to be taken.
const READ_DEADLINE: Duration = Duration::from_secs(10);
const WRITE_DEADLINE: Duration = Duration::from_secs(30);

/// How long a listener sleeps with nothing to accept: its stop's wait.
const ACCEPT_PAUSE: Duration = Duration::from_millis(50);

/// The most connections served at once, event streams included.
const CONNECTIONS: usize = 64;

/// How long what Tailscale says of this machine (its owner, its name) is
/// kept before it is read again.
const MACHINE_FOR: Duration = Duration::from_secs(5 * 60);

/// The client, by path: its type and its bytes, from `crates/server/web/`,
/// which is committed with the server and built into it (no build step).
const FILES: [(&str, &str, &[u8]); 12] = [
    (
        "/",
        "text/html; charset=utf-8",
        include_bytes!("../web/index.html"),
    ),
    (
        "/app.js",
        "text/javascript; charset=utf-8",
        include_bytes!("../web/app.js"),
    ),
    (
        "/dom.js",
        "text/javascript; charset=utf-8",
        include_bytes!("../web/dom.js"),
    ),
    (
        "/rich.js",
        "text/javascript; charset=utf-8",
        include_bytes!("../web/rich.js"),
    ),
    (
        "/surfaces.js",
        "text/javascript; charset=utf-8",
        include_bytes!("../web/surfaces.js"),
    ),
    (
        "/app.css",
        "text/css; charset=utf-8",
        include_bytes!("../web/app.css"),
    ),
    (
        "/manifest.webmanifest",
        "application/manifest+json",
        include_bytes!("../web/manifest.webmanifest"),
    ),
    (
        "/sw.js",
        "text/javascript; charset=utf-8",
        include_bytes!("../web/sw.js"),
    ),
    (
        "/icon.svg",
        "image/svg+xml",
        include_bytes!("../web/icon.svg"),
    ),
    // PNG for what can't read SVG: Android's notification icons (the badge,
    // a white silhouette on transparent), iOS's home screen.
    (
        "/icon-192.png",
        "image/png",
        include_bytes!("../web/icon-192.png"),
    ),
    (
        "/icon-512.png",
        "image/png",
        include_bytes!("../web/icon-512.png"),
    ),
    (
        "/badge.png",
        "image/png",
        include_bytes!("../web/badge.png"),
    ),
];

/// Give the offline-capable shell only the static catalog text it uses, not
/// private bot data. Keep both languages in the shell for browser selection.
fn localized_index(template: &[u8]) -> &[u8] {
    static INDEX: OnceLock<String> = OnceLock::new();
    INDEX
        .get_or_init(|| {
            let catalogs = [
                ("en", include_str!("../../core/locales/en.json")),
                ("es", include_str!("../../core/locales/es.json")),
            ]
            .into_iter()
            .map(|(language, catalog)| {
                let mut catalog: BTreeMap<String, String> =
                    serde_json::from_str(catalog).expect("valid interface catalog");
                catalog.retain(|key, _| {
                    key.starts_with("phone.bots.")
                        || key.starts_with("phone.ui.")
                        || key.starts_with("bots.status.")
                        || matches!(
                            key.as_str(),
                            "bots.title"
                                | "bots.reload"
                                | "bots.unavailable"
                                | "bots.loading"
                                | "bots.list_failed"
                                | "bots.empty"
                        )
                });
                (language, catalog)
            })
            .collect::<BTreeMap<_, _>>();
            let json = serde_json::to_string(&catalogs)
                .expect("interface texts serialize")
                .replace('<', "\\u003c");
            std::str::from_utf8(template)
                .expect("index is UTF-8")
                .replace("<!--BOT_TEXT-->", &json)
        })
        .as_bytes()
}

/// Phone access listening.
pub struct Running {
    pub port: u16,
    /// The secret first path segment it serves under.
    pub prefix: String,
    stop: Arc<AtomicBool>,
    threads: Vec<std::thread::JoinHandle<()>>,
}

impl Running {
    /// Stop listening: once this returns, nothing listens on its port. Event
    /// streams end at their next keep-alive.
    pub fn stop(self) {
        self.stop.store(true, Ordering::SeqCst);
        for thread in self.threads {
            let _ = thread.join();
        }
    }
}

/// Phone access bound to its port, not serving yet.
pub struct Bound {
    port: u16,
    prefix: String,
    listeners: Vec<TcpListener>,
    state: std::path::PathBuf,
}

/// Take loopback `port` for the phone, with the prefix kept in `state`.
pub fn bind(port: u16, state: &Path) -> Result<Bound> {
    let prefix = prefix(state)?;
    let mut listeners = vec![
        TcpListener::bind((Ipv4Addr::LOCALHOST, port))
            .with_context(|| format!("could not listen on 127.0.0.1 port {port}"))?,
    ];
    match TcpListener::bind((Ipv6Addr::LOCALHOST, port)) {
        Ok(listener) => listeners.push(listener),
        Err(error) => eprintln!("phone access: not on [::1]:{port}: {error}"),
    }
    for listener in &listeners {
        // Polled, so a stop needs no caller to wake it.
        listener.set_nonblocking(true)?;
    }
    Ok(Bound {
        port,
        prefix,
        listeners,
        state: state.to_path_buf(),
    })
}

impl Bound {
    /// Serve `hub`'s machines; `local`: without `Tailscale-User-Login` too
    /// (`--web-local`). Failing, nothing it started is left listening.
    pub fn serve(self, hub: Arc<Hub>, local: bool) -> Result<Running> {
        // Notifications: a phone that subscribed hears of what needs its
        // owner while phone access serves; one sender per hub, however
        // often serving starts again.
        let push = notifications(&hub, &self.state);
        let auth = Arc::new(Auth {
            local,
            prefix: self.prefix.clone(),
            machine: Mutex::default(),
            push,
        });
        let open = Arc::new(AtomicUsize::new(0));
        let mut running = Running {
            port: self.port,
            prefix: self.prefix,
            stop: Arc::new(AtomicBool::new(false)),
            threads: Vec::new(),
        };
        for listener in self.listeners {
            let (hub, auth, stop, open) = (
                hub.clone(),
                auth.clone(),
                running.stop.clone(),
                open.clone(),
            );
            let spawned = std::thread::Builder::new()
                .name("web".into())
                .spawn(move || accept(&listener, &hub, &auth, &stop, &open));
            match spawned {
                Ok(thread) => running.threads.push(thread),
                Err(error) => {
                    running.stop();
                    return Err(error).context("could not serve phone access");
                }
            }
        }
        eprintln!("phone access: listening on 127.0.0.1 port {}", running.port);
        Ok(running)
    }
}

/// One connection served, counted while it is held.
struct Slot(Arc<AtomicUsize>);

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

fn accept(
    listener: &TcpListener,
    hub: &Arc<Hub>,
    auth: &Arc<Auth>,
    stop: &Arc<AtomicBool>,
    open: &Arc<AtomicUsize>,
) {
    while !stop.load(Ordering::SeqCst) {
        let Ok((socket, peer)) = listener.accept() else {
            std::thread::sleep(ACCEPT_PAUSE);
            continue;
        };
        // Past the cap, closed at once.
        let slot = Slot(open.clone());
        if open.fetch_add(1, Ordering::SeqCst) >= CONNECTIONS {
            continue;
        }
        if socket.set_nonblocking(false).is_err() {
            continue;
        }
        let (hub, auth, stop) = (hub.clone(), auth.clone(), stop.clone());
        let _ = std::thread::Builder::new()
            .name("web-request".into())
            .spawn(move || {
                let _slot = slot;
                serve(socket, peer, &hub, &auth, &stop);
            });
    }
}

/// Who may use phone access.
struct Auth {
    /// `--web-local`: requests without `Tailscale-User-Login` too.
    local: bool,
    prefix: String,
    /// What Tailscale says of this machine, and when it was read.
    machine: Mutex<Option<(Instant, Machine)>>,
    /// Web Push, when its key could be read or made.
    push: Option<Arc<crate::push::Sender>>,
}

/// This machine as Tailscale says it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Machine {
    /// Its owner's login; empty for a tagged machine.
    owner: String,
    /// Its MagicDNS name, without the trailing dot.
    name: Option<String>,
}

impl Auth {
    fn machine(&self) -> Result<Machine, String> {
        self.machine_at(Instant::now(), || {
            let status = Tailscale::find()
                .and_then(|tailscale| tailscale.status())
                .map_err(|error| format!("{error:#}"))?;
            Ok(Machine {
                owner: status.owner_login,
                name: status.name,
            })
        })
    }

    /// What was read within [`MACHINE_FOR`] of `now`, else what `read` says.
    fn machine_at(
        &self,
        now: Instant,
        read: impl FnOnce() -> Result<Machine, String>,
    ) -> Result<Machine, String> {
        if let Some((at, machine)) = self.machine.lock().unwrap().as_ref()
            && now.saturating_duration_since(*at) < MACHINE_FOR
        {
            return Ok(machine.clone());
        }
        let machine = read()?;
        *self.machine.lock().unwrap() = Some((now, machine.clone()));
        Ok(machine)
    }
}

/// The secret path prefix, 64 hex digits, owner-only in `<state>/web-prefix`;
/// made on first use, and again once that file is deleted.
fn prefix(state: &Path) -> Result<String> {
    let file = state.join("web-prefix");
    if let Ok(saved) = std::fs::read_to_string(&file) {
        let saved = saved.trim();
        if saved.len() == 64 && saved.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Ok(saved.to_string());
        }
    }
    let prefix = crate::local::token()?;
    crate::saved::write_private(&file, &prefix).context("could not save the phone prefix")?;
    Ok(prefix)
}

/// `path` within `/<prefix>` (`/` for the prefix itself); none outside it.
fn under<'a>(path: &'a str, prefix: &str) -> Option<&'a str> {
    use subtle::ConstantTimeEq as _;
    let (head, rest) = path.strip_prefix('/')?.split_at_checked(prefix.len())?;
    let rest = if rest.is_empty() { "/" } else { rest };
    let secret = bool::from(head.as_bytes().ct_eq(prefix.as_bytes()));
    (secret && rest.starts_with('/')).then_some(rest)
}

/// Whether a request from `peer` naming `host`, with the
/// `Tailscale-User-Login` `login`, is served; why not. `machine` reads this
/// machine as Tailscale says it.
fn admit(
    peer: IpAddr,
    host: Option<&str>,
    login: Option<&str>,
    local: bool,
    machine: impl Fn() -> Result<Machine, String>,
) -> Result<(), String> {
    if !peer.is_loopback() {
        return Err("phone access answers only on this machine".into());
    }
    let name = host.map(host_name).unwrap_or_default();
    let named = match name.as_str() {
        "127.0.0.1" | "localhost" | "::1" => true,
        "" => false,
        name => machine().is_ok_and(|machine| {
            machine
                .name
                .is_some_and(|own| own.eq_ignore_ascii_case(name))
        }),
    };
    if !named {
        return Err("phone access answers only as this machine or its own tailnet name".into());
    }
    match login {
        Some(login) => {
            let owner = machine()?.owner;
            if owner.is_empty() {
                Err("this machine is tagged in Tailscale, so it has no owner to let in".into())
            } else if owner == login {
                Ok(())
            } else {
                Err(format!("{login} is not this machine's owner in Tailscale"))
            }
        }
        None if local => Ok(()),
        None => Err("phone access answers through tailscale serve, to this machine's owner".into()),
    }
}

/// The name in `host` (a `Host` header: a name, an IPv4 or a bracketed IPv6
/// address, and maybe a port), lowercase.
fn host_name(host: &str) -> String {
    let name = match host.strip_prefix('[') {
        Some(bracketed) => bracketed.split(']').next().unwrap_or_default(),
        None => match host.rsplit_once(':') {
            Some((name, port)) if port.chars().all(|c| c.is_ascii_digit()) => name,
            _ => host,
        },
    };
    name.to_ascii_lowercase()
}

/// Why `request` looks sent by a page of another site, which isn't
/// served: the browser says so (`Sec-Fetch-Site`), or names an `Origin`
/// that isn't this server's own (`http` or `https` with its `Host`).
fn same_site(request: &Request) -> Result<(), String> {
    let refused = || Err("phone access answers only its own pages".to_string());
    if request
        .header("sec-fetch-site")
        .is_some_and(|site| site.trim().eq_ignore_ascii_case("cross-site"))
    {
        return refused();
    }
    let Some(origin) = request.header("origin") else {
        return Ok(());
    };
    let host = request.header("host").unwrap_or_default().trim();
    let own = origin
        .trim()
        .split_once("://")
        .is_some_and(|(scheme, authority)| {
            ["http", "https"].contains(&scheme.to_ascii_lowercase().as_str())
                && !host.is_empty()
                && authority.eq_ignore_ascii_case(host)
        });
    if own { Ok(()) } else { refused() }
}

/// Whether `request`'s body is JSON, as its `Content-Type` says.
fn is_json(request: &Request) -> bool {
    request
        .header("content-type")
        .and_then(|kind| kind.split(';').next())
        .is_some_and(|kind| kind.trim().eq_ignore_ascii_case("application/json"))
}

/// A request as read.
struct Request {
    method: String,
    path: String,
    query: HashMap<String, String>,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Request {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    fn query(&self, name: &str) -> Option<&str> {
        self.query.get(name).map(String::as_str)
    }
}

/// The request head at the start of `buffer`: its length and the request,
/// without its body; none while it is cut short.
fn parse_head(buffer: &[u8]) -> Result<Option<(usize, Request)>, (u16, String)> {
    let bad = |why: &str| (400, why.to_string());
    let mut headers = [httparse::EMPTY_HEADER; HEADERS];
    let mut parsed = httparse::Request::new(&mut headers);
    let head = match parsed.parse(buffer) {
        Ok(httparse::Status::Complete(head)) => head,
        Ok(httparse::Status::Partial) if buffer.len() < HEAD_LIMIT => return Ok(None),
        Ok(httparse::Status::Partial) => {
            return Err((431, "the request head is too long".into()));
        }
        Err(httparse::Error::TooManyHeaders) => {
            return Err((431, format!("a request may have at most {HEADERS} headers")));
        }
        Err(_) => return Err(bad("not an HTTP request")),
    };
    let target = parsed.path.unwrap_or_default();
    let (path, query) = split_target(target).ok_or_else(|| bad("a bad request path"))?;
    let request = Request {
        method: parsed.method.unwrap_or_default().to_string(),
        path,
        query,
        headers: parsed
            .headers
            .iter()
            .map(|header| {
                let value = String::from_utf8_lossy(header.value).into_owned();
                (header.name.to_string(), value)
            })
            .collect(),
        body: Vec::new(),
    };
    Ok(Some((head, request)))
}

/// Read what comes next on `stream` into `chunk`, by `deadline`.
fn receive(
    stream: &mut TcpStream,
    chunk: &mut [u8],
    deadline: Instant,
) -> Result<usize, (u16, String)> {
    let late = || (408, "the request took too long".to_string());
    let left = deadline
        .checked_duration_since(Instant::now())
        .filter(|left| !left.is_zero())
        .ok_or_else(late)?;
    stream.set_read_timeout(Some(left)).map_err(|_| late())?;
    match stream.read(chunk) {
        Ok(0) => Err((400, "the request ended early".into())),
        Ok(read) => Ok(read),
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
            ) =>
        {
            Err(late())
        }
        Err(_) => Err((400, "the request did not arrive".into())),
    }
}

/// Read one request's head from `stream` by `deadline`: the request, and
/// what came after its head; the status and why, when it can't be.
fn read_head(
    stream: &mut TcpStream,
    deadline: Instant,
) -> Result<(Request, Vec<u8>), (u16, String)> {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let read = receive(stream, &mut chunk, deadline)?;
        buffer.extend_from_slice(&chunk[..read]);
        if let Some((head, request)) = parse_head(&buffer)? {
            return Ok((request, buffer.split_off(head)));
        }
    }
}

/// Read `request`'s body, which starts with `body`, from `stream` by
/// `deadline`.
fn read_body(
    stream: &mut TcpStream,
    deadline: Instant,
    request: &Request,
    mut body: Vec<u8>,
    limit: usize,
) -> Result<Vec<u8>, (u16, String)> {
    if request.header("transfer-encoding").is_some() {
        return Err((411, "a body must come with a Content-Length".into()));
    }
    let length = match request.header("content-length") {
        None => 0,
        Some(length) => length
            .trim()
            .parse::<usize>()
            .map_err(|_| (400, "a bad Content-Length".to_string()))?,
    };
    if length > limit {
        return Err((413, format!("a body may be at most {limit} bytes")));
    }
    let _large = if length > BODY_LIMIT {
        Some(Large::take().ok_or((503, "too many large requests at once".to_string()))?)
    } else {
        None
    };
    let mut chunk = [0u8; 4096];
    while body.len() < length {
        let read = receive(stream, &mut chunk, deadline)?;
        body.extend_from_slice(&chunk[..read]);
    }
    body.truncate(length);
    Ok(body)
}

/// One of the [`LARGE_BODIES`] bodies being read, until dropped.
struct Large;

impl Large {
    fn take() -> Option<Self> {
        let mut reading = LARGE_READING.load(Ordering::SeqCst);
        loop {
            if reading >= LARGE_BODIES {
                return None;
            }
            match LARGE_READING.compare_exchange_weak(
                reading,
                reading + 1,
                Ordering::SeqCst,
                Ordering::SeqCst,
            ) {
                Ok(_) => return Some(Self),
                Err(now) => reading = now,
            }
        }
    }
}

impl Drop for Large {
    fn drop(&mut self) {
        LARGE_READING.fetch_sub(1, Ordering::SeqCst);
    }
}

/// A request target's path and its query's fields, decoded.
fn split_target(target: &str) -> Option<(String, HashMap<String, String>)> {
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let mut fields = HashMap::new();
    for pair in query.split('&').filter(|pair| !pair.is_empty()) {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        fields.insert(decode(key)?, decode(value)?);
    }
    Some((decode(path)?, fields))
}

/// `text` with its `%XX` escapes and `+` decoded; none when they aren't
/// UTF-8 or are cut short.
fn decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        match bytes[at] {
            b'%' => {
                let hex = std::str::from_utf8(bytes.get(at + 1..at + 3)?).ok()?;
                out.push(u8::from_str_radix(hex, 16).ok()?);
                at += 3;
            }
            b'+' => {
                out.push(b' ');
                at += 1;
            }
            byte => {
                out.push(byte);
                at += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

/// Answer one request on `stream`.
fn serve(mut stream: TcpStream, peer: SocketAddr, hub: &Hub, auth: &Auth, stop: &AtomicBool) {
    let _ = stream.set_write_timeout(Some(WRITE_DEADLINE));
    let deadline = Instant::now() + READ_DEADLINE;
    let failed = |stream: &mut TcpStream, (status, why): (u16, String)| {
        let _ = reply(stream, status, &json!({"error": why}));
    };
    let (mut request, rest) = match read_head(&mut stream, deadline) {
        Ok(read) => read,
        Err(error) => return failed(&mut stream, error),
    };
    let Some(path) = under(&request.path, &auth.prefix).map(str::to_string) else {
        return failed(&mut stream, (404, "not found".into()));
    };
    let path = path.as_str();
    // Let in from the head, before its body is read.
    let admitted = admit(
        peer.ip(),
        request.header("host"),
        request.header("tailscale-user-login"),
        auth.local,
        || auth.machine(),
    )
    // Only what changes something needs to come from its own pages: a GET
    // from a link elsewhere (the URL in a chat) opens the app, and another
    // site can't read what a GET answers without CORS.
    .and_then(|()| match request.method.as_str() {
        "GET" => Ok(()),
        _ => same_site(&request),
    });
    if let Err(why) = admitted {
        eprintln!("phone access: refused {} {path}: {why}", request.method);
        return failed(&mut stream, (403, why));
    }
    if request.method == "POST" && !is_json(&request) {
        let why = "a request body must be application/json".to_string();
        return failed(&mut stream, (415, why));
    }
    // Only a message to the agent, which may carry images, may be large.
    let (limit, deadline) = match (request.method.as_str(), path) {
        ("POST", "/api/command") => (COMMAND_LIMIT, Instant::now() + COMMAND_DEADLINE),
        _ => (BODY_LIMIT, deadline),
    };
    match read_body(&mut stream, deadline, &request, rest, limit) {
        Ok(body) => request.body = body,
        Err(error) => return failed(&mut stream, error),
    }
    // `/<prefix>` alone: the client's relative URLs need the trailing slash.
    if request.path.len() == auth.prefix.len() + 1 {
        let _ = stream.write_all(
            format!(
                "HTTP/1.1 308 Permanent Redirect\r\nLocation: /{}/\r\nContent-Length: 0\r\n\
                 Connection: close\r\n\r\n",
                auth.prefix
            )
            .as_bytes(),
        );
        return;
    }
    let answered = match (request.method.as_str(), path) {
        ("GET", "/api/events") => {
            events(stream, hub, stop);
            return;
        }
        ("GET", "/api/session") => {
            session(stream, hub, &request, stop);
            return;
        }
        ("POST", "/api/command") => command(hub, &request),
        ("POST", "/api/answer") => answer(hub, &request),
        ("GET", "/api/browse") => browse(hub, &request),
        ("GET", "/api/bots") => bots(hub, &request),
        ("POST", "/api/bot-create") => create_bot(hub, &request),
        ("GET", "/api/bot-assignments") => bot_history(hub, &request),
        ("POST", "/api/bot-assignments") => submit_bot_assignment(hub, &request),
        ("GET", "/api/bot-assignment-replies") => bot_assignment_replies(hub, &request),
        ("POST", "/api/bot-assignment-replies") => append_bot_assignment_reply(hub, &request),
        ("GET", "/api/bot-assignment-run") => bot_assignment_run(hub, &request),
        ("POST", "/api/bot-assignment-run") => start_bot_assignment(hub, &request),
        ("GET", "/api/bot-daily") => bot_daily(hub, &request),
        ("POST", "/api/bot-daily") => set_bot_daily(hub, &request),
        ("POST", "/api/bot-delete") => delete_bot(hub, &request),
        ("POST", "/api/open") => open(hub, &request),
        ("POST", "/api/desktop") => desktop(hub, &request),
        ("POST", "/api/approve") => approve(hub, &request),
        ("GET", "/api/push") => push_state(auth, &request),
        ("POST", "/api/push") => push_change(auth, &request),
        ("POST", "/api/close") => close(hub, &request),
        (
            _,
            "/api/events" | "/api/session" | "/api/browse" | "/api/bots" | "/api/bot-assignments",
        )
        | (
            _,
            "/api/bot-assignment-replies"
            | "/api/bot-assignment-run"
            | "/api/bot-daily"
            | "/api/bot-delete"
            | "/api/bot-create",
        )
        | (_, "/api/command" | "/api/answer" | "/api/open" | "/api/desktop")
        | (_, "/api/approve" | "/api/push" | "/api/close") => {
            Err((405, "that method is not served there".into()))
        }
        (_, path) if path.starts_with("/api/") => Err((404, "no such API".into())),
        ("GET", path) => {
            let _ = match FILES.iter().find(|(served, _, _)| *served == path) {
                Some(("/", kind, bytes)) => {
                    send(&mut stream, 200, kind, localized_index(bytes), false)
                }
                Some((_, kind, bytes)) => send(&mut stream, 200, kind, bytes, false),
                None => send(
                    &mut stream,
                    404,
                    "text/plain; charset=utf-8",
                    b"not found",
                    false,
                ),
            };
            return;
        }
        _ => Err((405, "that method is not served there".into())),
    };
    let _ = match answered {
        Ok(body) => reply(&mut stream, 200, &body),
        Err((status, why)) => reply(&mut stream, status, &json!({"error": why})),
    };
}

type Answer = Result<Value, (u16, String)>;

/// `request`'s body as a JSON object.
fn body(request: &Request) -> Result<Value, (u16, String)> {
    serde_json::from_slice::<Value>(&request.body)
        .ok()
        .filter(Value::is_object)
        .ok_or((400, "the body must be a JSON object".into()))
}

/// `value[field]`, text.
fn text<'a>(value: &'a Value, field: &str) -> Result<&'a str, (u16, String)> {
    value[field]
        .as_str()
        .ok_or_else(|| (400, format!("{field} must be text")))
}

/// What a failure answers: a refusal is the machine's answer.
fn failed(failure: Failure) -> Answer {
    match failure {
        Failure::Unknown(why) => Err((404, why)),
        Failure::Unreachable(why) => Err((502, why)),
        Failure::Refused(why) => Ok(json!({"error": why})),
        Failure::Unsupported(why) => Err((501, why)),
    }
}

fn bots(hub: &Hub, request: &Request) -> Answer {
    let machine = request
        .query("machine")
        .ok_or((400, "machine is required".into()))?;
    hub.bots(machine).or_else(failed)
}

fn create_bot(hub: &Hub, request: &Request) -> Answer {
    let body = body(request)?;
    if body.as_object().is_none_or(|fields| fields.len() != 4) {
        return Err((
            400,
            "expected only machine, name, cwd and instructions".into(),
        ));
    }
    let fields = json!({
        "name": text(&body, "name")?,
        "cwd": text(&body, "cwd")?,
        "instructions": text(&body, "instructions")?,
    });
    let spec = wire::BotSpec::parse(&fields).map_err(|why| (400, why))?;
    hub.bot_create(text(&body, "machine")?, &spec)
        .or_else(failed)
}

fn bot_history(hub: &Hub, request: &Request) -> Answer {
    let machine = request
        .query("machine")
        .ok_or((400, "machine is required".into()))?;
    let bot = request
        .query("botId")
        .ok_or((400, "botId is required".into()))?;
    hub.bot_history(machine, bot).or_else(failed)
}

fn submit_bot_assignment(hub: &Hub, request: &Request) -> Answer {
    let body = body(request)?;
    if body.as_object().is_none_or(|fields| fields.len() != 4) {
        return Err((
            400,
            "expected only machine, botId, submissionId and text".into(),
        ));
    }
    hub.submit_bot_assignment(
        text(&body, "machine")?,
        text(&body, "botId")?,
        text(&body, "submissionId")?,
        text(&body, "text")?,
    )
    .or_else(failed)
}

fn bot_assignment_replies(hub: &Hub, request: &Request) -> Answer {
    let machine = request
        .query("machine")
        .ok_or((400, "machine is required".into()))?;
    let bot = request
        .query("botId")
        .ok_or((400, "botId is required".into()))?;
    let assignment = request
        .query("assignmentId")
        .ok_or((400, "assignmentId is required".into()))?;
    hub.bot_assignment_replies(machine, bot, assignment)
        .or_else(failed)
}

fn append_bot_assignment_reply(hub: &Hub, request: &Request) -> Answer {
    let body = body(request)?;
    if body.as_object().is_none_or(|fields| fields.len() != 5) {
        return Err((
            400,
            "expected only machine, botId, assignmentId, replyId and text".into(),
        ));
    }
    hub.append_bot_assignment_reply(
        text(&body, "machine")?,
        text(&body, "botId")?,
        text(&body, "assignmentId")?,
        text(&body, "replyId")?,
        text(&body, "text")?,
    )
    .or_else(failed)
}

fn bot_assignment_run(hub: &Hub, request: &Request) -> Answer {
    let machine = request
        .query("machine")
        .ok_or((400, "machine is required".into()))?;
    let bot = request
        .query("botId")
        .ok_or((400, "botId is required".into()))?;
    let assignment = request
        .query("assignmentId")
        .ok_or((400, "assignmentId is required".into()))?;
    hub.bot_assignment_run(machine, bot, assignment, false)
        .or_else(failed)
}

fn start_bot_assignment(hub: &Hub, request: &Request) -> Answer {
    let body = body(request)?;
    if body.as_object().is_none_or(|fields| fields.len() != 3) {
        return Err((400, "expected only machine, botId and assignmentId".into()));
    }
    hub.bot_assignment_run(
        text(&body, "machine")?,
        text(&body, "botId")?,
        text(&body, "assignmentId")?,
        true,
    )
    .or_else(failed)
}

fn bot_daily(hub: &Hub, request: &Request) -> Answer {
    let machine = request
        .query("machine")
        .ok_or((400, "machine is required".into()))?;
    let bot = request
        .query("botId")
        .ok_or((400, "botId is required".into()))?;
    hub.bot_daily(machine, bot, None).or_else(failed)
}

fn set_bot_daily(hub: &Hub, request: &Request) -> Answer {
    let body = body(request)?;
    let Some(daily) = body
        .get("daily")
        .filter(|_| body.as_object().is_some_and(|fields| fields.len() == 3))
    else {
        return Err((400, "expected only machine, botId and daily".into()));
    };
    hub.bot_daily(text(&body, "machine")?, text(&body, "botId")?, Some(daily))
        .or_else(failed)
}

fn delete_bot(hub: &Hub, request: &Request) -> Answer {
    let body = body(request)?;
    if body.as_object().is_none_or(|fields| fields.len() != 2) {
        return Err((400, "expected only machine and botId".into()));
    }
    hub.bot_delete(text(&body, "machine")?, text(&body, "botId")?)
        .or_else(failed)
}

fn command(hub: &Hub, request: &Request) -> Answer {
    let body = body(request)?;
    let (machine, session) = (text(&body, "machine")?, text(&body, "session")?);
    if !body["command"].is_object() {
        return Err((400, "command must be a JSON object".into()));
    }
    hub.command(machine, session, body["command"].clone())
        .or_else(failed)
}

fn answer(hub: &Hub, request: &Request) -> Answer {
    let body = body(request)?;
    let (machine, session) = (text(&body, "machine")?, text(&body, "session")?);
    match hub.answer(machine, session, text(&body, "id")?, &body) {
        Ok(()) => Ok(json!({"ok": true})),
        Err(failure) => failed(failure),
    }
}

/// The hub's notification sender, started with it the first time.
fn notifications(hub: &Arc<Hub>, state: &Path) -> Option<Arc<crate::push::Sender>> {
    type Started = Option<(std::sync::Weak<Hub>, Arc<crate::push::Sender>)>;
    static STARTED: Mutex<Started> = Mutex::new(None);
    let mut started = STARTED.lock().unwrap();
    if let Some((watched, sender)) = started.as_ref()
        && watched
            .upgrade()
            .is_some_and(|watched| Arc::ptr_eq(&watched, hub))
    {
        return Some(sender.clone());
    }
    let sender = crate::push::Sender::new(state)
        .map(Arc::new)
        .map_err(|error| eprintln!("phone access: no notifications: {error:#}"))
        .ok()?;
    if let Err(error) = crate::push::start(hub.clone(), sender.clone(), state.to_path_buf()) {
        eprintln!("phone access: no notifications: {error:#}");
        return None;
    }
    *started = Some((Arc::downgrade(hub), sender.clone()));
    Some(sender)
}

/// `POST /api/approve` `{machine, session, id, confirmed}`: answer the
/// yes/no question `id` a notification named, from its Approve or Deny.
fn approve(hub: &Hub, request: &Request) -> Answer {
    let body = body(request)?;
    let (machine, session) = (text(&body, "machine")?, text(&body, "session")?);
    let id = text(&body, "id")?;
    let confirmed = body["confirmed"]
        .as_bool()
        .ok_or((400, "confirmed must be true or false".to_string()))?;
    match hub.approve(machine, session, id, confirmed) {
        Ok(()) => Ok(json!({"ok": true})),
        Err(failure) => failed(failure),
    }
}

/// `GET /api/push?endpoint=…`: the key to subscribe with, and whether that
/// subscription is kept.
fn push_state(auth: &Auth, request: &Request) -> Answer {
    let push = auth
        .push
        .as_ref()
        .ok_or((503, "notifications are not available".to_string()))?;
    let subscribed = request.query("endpoint").is_some_and(|e| push.store.has(e));
    Ok(json!({"key": push.vapid.public(), "subscribed": subscribed}))
}

/// `POST /api/push` `{subscribe: <PushSubscription>}`, `{unsubscribe:
/// <endpoint>}` or `{test: <endpoint>}`.
fn push_change(auth: &Auth, request: &Request) -> Answer {
    let push = auth
        .push
        .as_ref()
        .ok_or((503, "notifications are not available".to_string()))?;
    let body = body(request)?;
    if body["subscribe"].is_object() {
        let subscription = crate::push::Subscription::parse(&body["subscribe"])
            .map_err(|error| (400, format!("{error:#}")))?;
        push.store
            .add(subscription)
            .map_err(|error| (500, format!("{error:#}")))?;
        return Ok(json!({"ok": true}));
    }
    if let Some(endpoint) = body["unsubscribe"].as_str() {
        push.store
            .remove(endpoint)
            .map_err(|error| (500, format!("{error:#}")))?;
        return Ok(json!({"ok": true}));
    }
    if let Some(endpoint) = body["test"].as_str() {
        let message = json!({"title": "Gentle Shell", "body": "Notifications work on this phone.", "state": "test"});
        return match push.send_to(endpoint, &message) {
            Ok(()) => Ok(json!({"ok": true})),
            Err(why) => Err((502, why)),
        };
    }
    Err((400, "say subscribe, unsubscribe or test".into()))
}

/// `POST /api/desktop`: one of [`DESKTOP_METHODS`] for a session, answered
/// with the extension's answer. `get_config` reads the profiles only.
fn desktop(hub: &Hub, request: &Request) -> Answer {
    let body = body(request)?;
    let (machine, session) = (text(&body, "machine")?, text(&body, "session")?);
    let method = text(&body, "method")?;
    desktop_allowed(method, &body["params"])?;
    let params = match &body["params"] {
        Value::Null => json!({}),
        params => params.clone(),
    };
    hub.desktop(machine, session, method, params)
        .or_else(failed)
}

/// Whether the phone may make the Desktop request `method` with `params`.
fn desktop_allowed(method: &str, params: &Value) -> Result<(), (u16, String)> {
    if !DESKTOP_METHODS.contains(&method) {
        return Err((403, format!("{method} is not offered to the phone")));
    }
    if !(params.is_null() || params.is_object()) {
        return Err((400, "params must be a JSON object".into()));
    }
    if method == "get_config" && params["store"] != "profiles" {
        return Err((403, "the phone reads only the profiles".into()));
    }
    // A profile applies to this session only, never as the default.
    if method == "apply_profile" && params["mode"] != "session" {
        return Err((
            403,
            "the phone applies a profile to its session only".into(),
        ));
    }
    Ok(())
}

/// `POST /api/close` `{machine, session}`: end the session; its agent stops.
fn close(hub: &Hub, request: &Request) -> Answer {
    let body = body(request)?;
    match hub.close(text(&body, "machine")?, text(&body, "session")?) {
        Ok(()) => Ok(json!({"ok": true})),
        Err(failure) => failed(failure),
    }
}

fn browse(hub: &Hub, request: &Request) -> Answer {
    let machine = request
        .query("machine")
        .ok_or((400, "machine is missing".to_string()))?;
    hub.browse(machine, request.query("path").unwrap_or_default())
        .or_else(failed)
}

fn open(hub: &Hub, request: &Request) -> Answer {
    let body = body(request)?;
    match hub.open(text(&body, "machine")?, text(&body, "cwd")?) {
        Ok(session) => Ok(json!({"session": session})),
        Err(failure) => failed(failure),
    }
}

/// `GET /api/events`: the machines now, then again on every change.
fn events(mut stream: TcpStream, hub: &Hub, stop: &AtomicBool) {
    let changes = hub.watch();
    if open_stream(&mut stream).is_err() {
        return;
    }
    let mut sent = Value::Null;
    loop {
        let machines = hub.machines();
        if machines != sent {
            if event(&mut stream, "machines", &machines).is_err() {
                return;
            }
            sent = machines;
        }
        match changes.recv_timeout(KEEP_ALIVE) {
            Ok(()) => {}
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if keep_alive(&mut stream).is_err() {
                    return;
                }
            }
            // The hub stopped: this machine stepped down.
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        }
        if stop.load(Ordering::SeqCst) {
            return;
        }
    }
}

/// `GET /api/session`: one session's snapshot, then its records, until it
/// ends, the phone leaves or phone access stops.
fn session(mut stream: TcpStream, hub: &Hub, request: &Request, stop: &AtomicBool) {
    let (Some(machine), Some(session)) = (request.query("machine"), request.query("session"))
    else {
        let _ = reply(
            &mut stream,
            400,
            &json!({"error": "machine and session are needed"}),
        );
        return;
    };
    if open_stream(&mut stream).is_err() {
        return;
    }
    let ended = |stream: &mut TcpStream, reason: &str| {
        let _ = event(stream, "ended", &json!({"reason": reason}));
    };
    let watching = match hub.view(machine, session) {
        Ok(watching) => watching,
        Err(
            Failure::Unknown(why)
            | Failure::Unreachable(why)
            | Failure::Refused(why)
            | Failure::Unsupported(why),
        ) => {
            ended(&mut stream, &why);
            return;
        }
    };
    let snapshot = &watching.snapshot;
    let first = json!({"messages": snapshot["messages"], "state": snapshot["state"],
        "questions": snapshot["questions"]});
    if event(&mut stream, "snapshot", &first).is_err() {
        return;
    }
    loop {
        let sent = match watching.records.recv_timeout(KEEP_ALIVE) {
            Ok(message) => match message["type"].as_str() {
                Some("event") => event(&mut stream, "record", &message["record"]),
                Some("resolved") => event(&mut stream, "resolved", &json!({"id": message["id"]})),
                Some("detached") => {
                    ended(
                        &mut stream,
                        message["reason"].as_str().unwrap_or("detached"),
                    );
                    return;
                }
                Some("error") => {
                    ended(
                        &mut stream,
                        message["message"].as_str().unwrap_or("refused"),
                    );
                    return;
                }
                _ => Ok(()),
            },
            Err(mpsc::RecvTimeoutError::Timeout) => keep_alive(&mut stream),
            // Too far behind: closed without `ended`, so the client comes
            // back for a fresh snapshot.
            Err(mpsc::RecvTimeoutError::Disconnected) if watching.fell_behind() => {
                let _ = stream.write_all(b": fell behind, reconnect for a fresh snapshot\n\n");
                return;
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                ended(&mut stream, "the connection to the machine closed");
                return;
            }
        };
        if sent.is_err() || stop.load(Ordering::SeqCst) {
            return;
        }
    }
}

fn open_stream(stream: &mut TcpStream) -> std::io::Result<()> {
    stream.write_all(
        b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-store\r\n\
          Connection: close\r\n\r\n",
    )?;
    stream.flush()
}

/// One Server-Sent Event: `name` with `data` as one line of JSON.
fn event(stream: &mut TcpStream, name: &str, data: &Value) -> std::io::Result<()> {
    stream.write_all(format!("event: {name}\ndata: {data}\n\n").as_bytes())?;
    stream.flush()
}

fn keep_alive(stream: &mut TcpStream) -> std::io::Result<()> {
    stream.write_all(b": keep-alive\n\n")?;
    stream.flush()
}

/// Answer with `body` as JSON, never cached.
fn reply(stream: &mut TcpStream, status: u16, body: &Value) -> std::io::Result<()> {
    send(
        stream,
        status,
        "application/json",
        body.to_string().as_bytes(),
        true,
    )
}

fn send(
    stream: &mut TcpStream,
    status: u16,
    kind: &str,
    body: &[u8],
    no_store: bool,
) -> std::io::Result<()> {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        411 => "Length Required",
        413 => "Payload Too Large",
        415 => "Unsupported Media Type",
        431 => "Request Header Fields Too Large",
        501 => "Not Implemented",
        _ => "Bad Gateway",
    };
    let cache = if no_store {
        "Cache-Control: no-store\r\n"
    } else {
        ""
    };
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n{cache}\
         Connection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn machine(owner: &str) -> Result<Machine, String> {
        Ok(Machine {
            owner: owner.into(),
            name: Some("box.tail1.ts.net".into()),
        })
    }

    #[test]
    fn only_this_machine_named_as_itself_or_its_own_tailnet_name_gets_in() {
        let loopback: IpAddr = "127.0.0.1".parse().unwrap();
        let owner = || machine("me@example.com");
        let local = Some("127.0.0.1:47472");
        // The owner through tailscale serve.
        assert!(
            admit(
                loopback,
                Some("Box.Tail1.ts.net"),
                Some("me@example.com"),
                false,
                owner
            )
            .is_ok()
        );
        assert!(
            admit(
                "::1".parse().unwrap(),
                Some("[::1]:47472"),
                Some("me@example.com"),
                false,
                owner
            )
            .is_ok()
        );
        // Another machine of the tailnet is not this one.
        assert_eq!(
            admit(
                loopback,
                Some("other.tail1.ts.net"),
                Some("me@example.com"),
                false,
                owner
            ),
            Err("phone access answers only as this machine or its own tailnet name".into())
        );
        // Someone else, or nobody without --web-local.
        assert_eq!(
            admit(loopback, local, Some("you@example.com"), true, owner),
            Err("you@example.com is not this machine's owner in Tailscale".into())
        );
        assert!(admit(loopback, local, None, false, owner).is_err());
        assert!(admit(loopback, Some("localhost:47472"), None, true, owner).is_ok());
        // Not from this machine, or a page renamed to loopback.
        assert!(admit("100.64.0.2".parse().unwrap(), local, None, true, owner).is_err());
        assert!(admit(loopback, Some("evil.example:47472"), None, true, owner).is_err());
        assert!(admit(loopback, None, None, true, owner).is_err());
        // Tailscale can't say who owns the machine, or it is tagged: nobody.
        let unknown = || Err("tailscale is not running".to_string());
        assert!(admit(loopback, local, Some("me@example.com"), false, unknown).is_err());
        assert!(admit(loopback, Some("box.tail1.ts.net"), None, true, unknown).is_err());
        let tagged = || machine("");
        assert!(admit(loopback, local, Some(""), false, tagged).is_err());
    }

    #[test]
    fn what_tailscale_says_of_this_machine_is_read_again_after_five_minutes() {
        let auth = Auth {
            local: false,
            prefix: String::new(),
            machine: Mutex::default(),
            push: None,
        };
        let start = Instant::now();
        let reads = std::cell::Cell::new(0);
        let read = |owner: &'static str| {
            let reads = &reads;
            move || {
                reads.set(reads.get() + 1);
                machine(owner)
            }
        };
        assert_eq!(auth.machine_at(start, read("a@x")).unwrap().owner, "a@x");
        let later = start + MACHINE_FOR - Duration::from_secs(1);
        assert_eq!(auth.machine_at(later, read("b@x")).unwrap().owner, "a@x");
        assert_eq!(reads.get(), 1);
        let stale = start + MACHINE_FOR;
        assert_eq!(auth.machine_at(stale, read("b@x")).unwrap().owner, "b@x");
        assert_eq!(reads.get(), 2);
        // A failed read keeps nothing.
        let failed = stale + MACHINE_FOR;
        assert!(auth.machine_at(failed, || Err("down".to_string())).is_err());
        assert_eq!(auth.machine_at(failed, read("c@x")).unwrap().owner, "c@x");
    }

    fn request(headers: &[(&str, &str)]) -> Request {
        Request {
            method: "POST".into(),
            path: "/api/open".into(),
            query: HashMap::new(),
            headers: headers
                .iter()
                .map(|(name, value)| (name.to_string(), value.to_string()))
                .collect(),
            body: Vec::new(),
        }
    }

    #[test]
    fn a_request_a_page_of_another_site_sends_is_refused() {
        let host = ("Host", "box.tail1.ts.net");
        assert!(same_site(&request(&[host])).is_ok());
        assert!(same_site(&request(&[host, ("Origin", "https://box.tail1.ts.net")])).is_ok());
        assert!(same_site(&request(&[host, ("Sec-Fetch-Site", "same-origin")])).is_ok());
        let local = [
            ("Host", "127.0.0.1:47472"),
            ("Origin", "http://127.0.0.1:47472"),
        ];
        assert!(same_site(&request(&local)).is_ok());
        for refused in [
            [host, ("Origin", "https://evil.example")],
            [host, ("Origin", "null")],
            [host, ("Origin", "https://box.tail1.ts.net:8443")],
            [host, ("Sec-Fetch-Site", "cross-site")],
        ] {
            assert_eq!(
                same_site(&request(&refused)),
                Err("phone access answers only its own pages".into()),
                "{refused:?}"
            );
        }
        assert!(is_json(&request(&[(
            "Content-Type",
            "application/json; charset=utf-8"
        )])));
        assert!(!is_json(&request(&[("Content-Type", "text/plain")])));
        assert!(!is_json(&request(&[])));
    }

    #[test]
    fn a_request_head_has_at_most_its_headers() {
        let head = |count: usize| {
            let mut head = "GET /x HTTP/1.1\r\n".to_string();
            for n in 0..count {
                head.push_str(&format!("X-{n}: y\r\n"));
            }
            head + "\r\n"
        };
        let (length, parsed) = parse_head(head(HEADERS).as_bytes()).unwrap().unwrap();
        assert_eq!(
            (length, parsed.headers.len()),
            (head(HEADERS).len(), HEADERS)
        );
        assert_eq!(
            parse_head(head(HEADERS + 1).as_bytes()).err().map(|e| e.0),
            Some(431)
        );
        assert!(parse_head(b"GET /x HTTP/1.1\r\n").unwrap().is_none());
    }

    #[test]
    fn a_request_target_is_decoded_into_its_path_and_fields() {
        let (path, query) =
            split_target("/api/session?machine=ssh%3A%2F%2Fme%40box&session=a1+b").unwrap();
        assert_eq!(path, "/api/session");
        assert_eq!(query["machine"], "ssh://me@box");
        assert_eq!(query["session"], "a1 b");
        assert_eq!(split_target("/").unwrap().1.len(), 0);
        assert!(split_target("/api/browse?path=%E2%28").is_none());
        assert!(split_target("/api/browse?path=%4").is_none());
    }

    #[test]
    fn the_client_is_built_in_and_asks_for_its_files_under_the_prefix() {
        for (path, _, bytes) in FILES {
            assert!(!bytes.is_empty(), "{path} is empty");
        }
        let index = String::from_utf8(FILES[0].2.to_vec()).unwrap();
        assert!(index.contains("src=\"app.js\""), "{index}");
        assert!(index.contains("href=\"app.css\""), "{index}");
        // The modules app.js imports are served too.
        let app = String::from_utf8(FILES[1].2.to_vec()).unwrap();
        for module in ["dom.js", "rich.js", "surfaces.js"] {
            assert!(app.contains(&format!("'./{module}'")), "{module}");
            assert!(
                FILES
                    .iter()
                    .any(|(path, _, _)| *path == format!("/{module}")),
                "{module}"
            );
        }
    }

    #[test]
    fn the_phone_makes_only_the_desktop_requests_offered_to_it() {
        for method in [
            "list_subagents",
            "list_jobs",
            "get_changes",
            "get_change_diff",
            "cancel_job",
            "get_subscription_usage",
        ] {
            assert_eq!(desktop_allowed(method, &json!({})), Ok(()), "{method}");
        }
        assert_eq!(
            desktop_allowed("apply_profile", &json!({"profile": "x", "mode": "session"})),
            Ok(())
        );
        assert_eq!(
            desktop_allowed("get_config", &json!({"store": "profiles"})),
            Ok(())
        );
        for (method, params) in [
            ("set_config", json!({})),
            ("set_telemetry", json!({})),
            ("reload_credentials", json!({})),
            ("switch_session", json!({})),
            ("get_config", json!({"store": "settings"})),
            ("get_config", json!({})),
            (
                "apply_profile",
                json!({"profile": "deep", "mode": "default"}),
            ),
            ("apply_profile", json!({"profile": "deep"})),
        ] {
            assert_eq!(
                desktop_allowed(method, &params).map_err(|(status, _)| status),
                Err(403),
                "{method} {params}"
            );
        }
        assert_eq!(
            desktop_allowed("list_jobs", &json!([1])).map_err(|(status, _)| status),
            Err(400)
        );
    }
}
