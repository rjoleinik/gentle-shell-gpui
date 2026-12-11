//! The machines this computer reaches (Configuration → Remote access →
//! Machines): `machines.json`, next to this computer's identity key, a JSON
//! array of [`Machine`]. Each one was added from a host's pairing link and
//! keeps the host key's fingerprint it was paired with, or from an SSH
//! address of a machine running `gentle-shell-server` ([`SshAddress`]).

use serde::{Deserialize, Serialize};

/// A machine this computer paired with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Machine {
    /// What the person calls it: the link's host until renamed.
    pub name: String,
    /// The address or host name it is dialed at.
    pub host: String,
    pub port: u16,
    /// The fingerprint of the host key pinned when pairing. For a machine
    /// reached over SSH, its address (`ssh://…`, [`SshAddress::to_url`]):
    /// SSH pins the host key itself, in `known_hosts`. Either way, what
    /// tells machines apart.
    pub fingerprint: String,
}

impl Machine {
    /// A machine reached over SSH at `address`, named after its host.
    pub fn over_ssh(address: &SshAddress) -> Self {
        Self {
            name: address.host().to_string(),
            host: address.destination.clone(),
            port: address.port.unwrap_or(22),
            fingerprint: address.to_url(),
        }
    }

    /// A machine reached over the tailnet at `address`, named after its
    /// host: a MagicDNS name's first label, an address whole.
    pub fn over_tailnet(address: &TailnetAddress) -> Self {
        let host = &address.host;
        let name = match host.parse::<std::net::IpAddr>() {
            Ok(_) => host.as_str(),
            Err(_) => host.split('.').next().unwrap_or(host),
        };
        Self {
            name: name.to_string(),
            host: host.clone(),
            port: address.port,
            fingerprint: address.to_url(),
        }
    }

    /// This machine, reached through its own server: never saved, always
    /// first in the list.
    pub fn this_machine() -> Self {
        Self {
            name: "This machine".into(),
            host: String::new(),
            port: 0,
            fingerprint: THIS_MACHINE.into(),
        }
    }

    /// Whether it is this machine.
    pub fn is_this_machine(&self) -> bool {
        self.fingerprint == THIS_MACHINE
    }

    /// Its SSH address, when it is reached over SSH.
    pub fn ssh(&self) -> Option<SshAddress> {
        self.fingerprint
            .starts_with(SSH_SCHEME)
            .then(|| SshAddress::parse(&self.fingerprint).ok())
            .flatten()
    }

    /// Its tailnet address, when it is reached over Tailscale.
    pub fn tailnet(&self) -> Option<TailnetAddress> {
        self.fingerprint
            .starts_with(TAILNET_SCHEME)
            .then(|| TailnetAddress::parse(&self.fingerprint).ok())
            .flatten()
    }

    /// Whether it is a headless server (`gentle-shell-server`), reached
    /// over SSH or the tailnet, or this machine's own, where sessions can be
    /// started from here.
    pub fn is_server(&self) -> bool {
        self.is_this_machine() || self.ssh().is_some() || self.tailnet().is_some()
    }

    /// Where it is reached, as shown under its name.
    pub fn address(&self) -> String {
        if self.is_this_machine() {
            return "its own gentle-shell-server".into();
        }
        match (self.ssh(), self.tailnet()) {
            (Some(ssh), _) => ssh.to_url(),
            (_, Some(tailnet)) => tailnet.to_url(),
            _ => format!("{}:{}", self.host, self.port),
        }
    }
}

/// This machine's key in the machine list ([`Machine::this_machine`]).
pub const THIS_MACHINE: &str = "local://this-machine";

/// Whether `machine` lists under the sidebar's Machines: every machine but
/// this one, whose sessions list under Workspaces ([`place_sessions`]).
/// With no other machine, Machines isn't shown.
pub fn in_machines(machine: &Machine) -> bool {
    !machine.is_this_machine()
}

/// Where one of this machine's sessions lists in the sidebar: under
/// Workspaces, exactly once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placement {
    /// A tab holds it: it lists as that tab.
    Tab,
    /// No tab holds it: detached, under the workspace at this index, the
    /// one whose folder holds the session's (the deepest, when they nest).
    Workspace(usize),
    /// Detached, and no workspace's folder holds the session's, or its
    /// server didn't say where it runs: in a group of its own after them.
    Elsewhere,
}

/// Where each of this machine's `sessions` (its id and folder, as its
/// server lists them) lists, in their order: as the tab that holds it when
/// its id is in `open`, else detached under the workspace whose root
/// (`roots`, by index) holds its folder. `ignore_case`: the file system
/// doesn't tell `Repo` from `repo` apart.
pub fn place_sessions(
    sessions: &[(&str, Option<&str>)],
    open: &[&str],
    roots: &[&str],
    ignore_case: bool,
) -> Vec<Placement> {
    sessions
        .iter()
        .map(|(id, cwd)| {
            if open.contains(id) {
                return Placement::Tab;
            }
            let Some(cwd) = cwd else {
                return Placement::Elsewhere;
            };
            roots
                .iter()
                .enumerate()
                .filter(|(_, root)| crate::paths::within(cwd, root, ignore_case))
                // The deepest; the first of equal ones.
                .rev()
                .max_by_key(|(_, root)| crate::paths::normalize(root).len())
                .map_or(Placement::Elsewhere, |(index, _)| {
                    Placement::Workspace(index)
                })
        })
        .collect()
}

/// Whether a machine's row offers Make host: making it the machine that
/// keeps the machine list every computer shares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostOffer {
    Offered,
    /// Its server runs on Windows, only while someone is signed in there:
    /// it can't serve the other devices while the person is away.
    Windows,
    /// It was paired from a link: this computer is one of its paired
    /// devices there, which may not make it host.
    Never,
}

/// Whether `machine`'s row offers Make host, its server running on `os`
/// (as its `hello` says; `None` before it connects).
pub fn host_offer(machine: &Machine, os: Option<&str>) -> HostOffer {
    if !machine.is_server() {
        HostOffer::Never
    } else if os == Some("windows") {
        HostOffer::Windows
    } else {
        HostOffer::Offered
    }
}

/// Where the other computers reach `machine` once it is the host: its
/// address, or for this machine `this_machine` (its tailnet address);
/// none when this machine has none.
pub fn reached_at(machine: &Machine, this_machine: Option<&str>) -> Option<String> {
    if machine.is_this_machine() {
        this_machine.map(str::to_string)
    } else {
        Some(machine.fingerprint.clone())
    }
}

/// The machine in `list` a host that stepped down says the host `moved`
/// to ([`reached_at`]); this machine when it is how this machine is reached
/// (`this_machine`).
pub fn moved_host<'a>(
    list: &'a [Machine],
    moved: &str,
    this_machine: Option<&str>,
) -> Option<&'a Machine> {
    list.iter().find(|machine| {
        if machine.is_this_machine() {
            this_machine == Some(moved)
        } else {
            machine.fingerprint == moved
        }
    })
}

/// The shared list once the host sends `host`, with what this computer
/// changed since it last heard the host's list (`base`; its own list is
/// `local`) applied: a machine added or changed here is kept as it is
/// here, one removed here stays removed, one the host no longer lists
/// that was heard before is gone (removed on another computer), and the
/// host's new ones come in. The host's order, then the ones added here.
pub fn merge_shared(base: &[Machine], local: &[Machine], host: &[Machine]) -> Vec<Machine> {
    fn find<'a>(list: &'a [Machine], fingerprint: &str) -> Option<&'a Machine> {
        list.iter()
            .find(|machine| machine.fingerprint == fingerprint)
    }
    let mut merged: Vec<Machine> = host
        .iter()
        .filter_map(|theirs| {
            let before = find(base, &theirs.fingerprint);
            match find(local, &theirs.fingerprint) {
                Some(ours) if before != Some(ours) => Some(ours.clone()),
                Some(_) => Some(theirs.clone()),
                None if before.is_some() => None,
                None => Some(theirs.clone()),
            }
        })
        .collect();
    merged.extend(
        local
            .iter()
            .filter(|ours| {
                find(host, &ours.fingerprint).is_none() && find(base, &ours.fingerprint).is_none()
            })
            .cloned(),
    );
    merged
}

/// What the person types to add a server: an SSH or a tailnet address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerAddress {
    Ssh(SshAddress),
    Tailnet(TailnetAddress),
}

impl ServerAddress {
    /// `tailscale://…` (or `ts://…`) is a tailnet address; anything else is
    /// read as an SSH one.
    pub fn parse(text: &str) -> Result<Self, &'static str> {
        let text = text.trim();
        if TAILNET_SCHEMES
            .iter()
            .any(|scheme| text.starts_with(scheme))
        {
            TailnetAddress::parse(text).map(Self::Tailnet)
        } else {
            SshAddress::parse(text).map(Self::Ssh)
        }
    }

    /// The machine it adds.
    pub fn machine(&self) -> Machine {
        match self {
            Self::Ssh(address) => Machine::over_ssh(address),
            Self::Tailnet(address) => Machine::over_tailnet(address),
        }
    }
}

/// What Add a machine's one field holds, told apart by its text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NewMachine {
    /// `gentle-shell://…`: a host's pairing link, checked when pairing.
    PairingLink,
    /// A server's SSH or tailnet address.
    Server(ServerAddress),
}

impl NewMachine {
    /// `gentle-shell://…` is a pairing link; `tailscale://…` or `ts://…` a
    /// tailnet address; anything else an SSH one (`ssh://user@host`,
    /// `user@host`). Why not, when it is none of them.
    pub fn parse(text: &str) -> Result<Self, &'static str> {
        const ENTER: &str = "Paste a machine's pairing link, or enter its SSH address \
                             (user@host) or tailnet address (tailscale://host).";
        let text = text.trim();
        if text.is_empty() {
            return Err(ENTER);
        }
        if text.starts_with(PAIRING_SCHEME) {
            return Ok(Self::PairingLink);
        }
        let tailnet = TAILNET_SCHEMES
            .iter()
            .any(|scheme| text.starts_with(scheme));
        ServerAddress::parse(text)
            .map(Self::Server)
            // A tailnet address says what it lacks; anything else may
            // have been meant as any of the three.
            .map_err(|why| if tailnet { why } else { ENTER })
    }
}

const PAIRING_SCHEME: &str = "gentle-shell://";
const TAILNET_SCHEME: &str = "tailscale://";
const TAILNET_SCHEMES: [&str; 2] = [TAILNET_SCHEME, "ts://"];

/// The port `gentle-shell-server --tailnet` listens on by default
/// (`pi_rpc::remote::tailnet::DEFAULT_PORT`, which this crate can't see).
pub const TAILNET_PORT: u16 = 47471;

/// Where to reach a `gentle-shell-server` on the tailnet: a MagicDNS name
/// or a tailnet address, and the port of its `--tailnet` listener.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TailnetAddress {
    pub host: String,
    pub port: u16,
}

impl TailnetAddress {
    /// `tailscale://host[:port]` or `ts://host[:port]`; an IPv6 host goes in
    /// brackets. Why not otherwise.
    pub fn parse(text: &str) -> Result<Self, &'static str> {
        const BAD: &str = "Enter a tailnet address like tailscale://build-box or \
                           tailscale://build-box.tail1234.ts.net:47471.";
        let text = text.trim();
        let rest = TAILNET_SCHEMES
            .iter()
            .find_map(|scheme| text.strip_prefix(scheme))
            .ok_or(BAD)?;
        let rest = rest.strip_suffix('/').unwrap_or(rest);
        let (host, port) = match rest.strip_prefix('[') {
            Some(bracketed) => {
                let (host, after) = bracketed.split_once(']').ok_or(BAD)?;
                match after {
                    "" => (host, None),
                    _ => (host, Some(after.strip_prefix(':').ok_or(BAD)?)),
                }
            }
            None => match rest.rsplit_once(':') {
                Some((host, port)) if !host.contains(':') => (host, Some(port)),
                _ => (rest, None),
            },
        };
        let port = match port {
            None => TAILNET_PORT,
            Some(port) => port.parse::<u16>().ok().filter(|p| *p > 0).ok_or(BAD)?,
        };
        let plain = !host.is_empty()
            && !host.starts_with(['-', '.'])
            && host
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-.:".contains(c));
        if !plain {
            return Err(BAD);
        }
        Ok(Self {
            host: host.to_ascii_lowercase(),
            port,
        })
    }

    /// `tailscale://host:port`.
    pub fn to_url(&self) -> String {
        if self.host.contains(':') {
            format!("{TAILNET_SCHEME}[{}]:{}", self.host, self.port)
        } else {
            format!("{TAILNET_SCHEME}{}:{}", self.host, self.port)
        }
    }
}

const SSH_SCHEME: &str = "ssh://";

/// Where to reach a `gentle-shell-server` over SSH: what `ssh` is given.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshAddress {
    /// `[user@]host`, or a `Host` of the person's ssh config.
    pub destination: String,
    /// `None`: ssh's own choice (its config, else 22).
    pub port: Option<u16>,
}

impl SshAddress {
    /// `ssh://[user@]host[:port]` or `[user@]host[:port]`, as typed; an
    /// IPv6 host goes in brackets when a port follows. Why not otherwise.
    pub fn parse(text: &str) -> Result<Self, &'static str> {
        const BAD: &str = "Enter an SSH address like ssh://user@host or user@host:2222.";
        let text = text.trim();
        let rest = text.strip_prefix(SSH_SCHEME).unwrap_or(text);
        let rest = rest.strip_suffix('/').unwrap_or(rest);
        let (user, host_port) = match rest.rsplit_once('@') {
            Some((user, host_port)) => (Some(user), host_port),
            None => (None, rest),
        };
        let (host, port) = if let Some(bracketed) = host_port.strip_prefix('[') {
            let (host, after) = bracketed.split_once(']').ok_or(BAD)?;
            let port = match after {
                "" => None,
                _ => Some(after.strip_prefix(':').ok_or(BAD)?),
            };
            (host, port)
        } else {
            match host_port.rsplit_once(':') {
                // A bare IPv6 address has several colons and no port.
                Some((host, port)) if !host.contains(':') => (host, Some(port)),
                _ => (host_port, None),
            }
        };
        let port = match port {
            None => None,
            Some(port) => Some(port.parse::<u16>().ok().filter(|p| *p > 0).ok_or(BAD)?),
        };
        let plain = |part: &str| {
            !part.is_empty()
                && !part.starts_with('-')
                && !part
                    .chars()
                    .any(|c| c.is_whitespace() || c.is_control() || "/@[]'\"\\`$;&|<>".contains(c))
        };
        if !plain(host) || user.is_some_and(|user| !plain(user)) {
            return Err(BAD);
        }
        let destination = match user {
            Some(user) => format!("{user}@{host}"),
            None => host.to_string(),
        };
        Ok(Self { destination, port })
    }

    /// The host, without the user.
    pub fn host(&self) -> &str {
        self.destination
            .rsplit_once('@')
            .map_or(self.destination.as_str(), |(_, host)| host)
    }

    /// `ssh://[user@]host[:port]`.
    pub fn to_url(&self) -> String {
        let host = self.host();
        let user = &self.destination[..self.destination.len() - host.len()];
        let host = if host.contains(':') {
            format!("[{host}]")
        } else {
            host.to_string()
        };
        match self.port {
            Some(port) => format!("{SSH_SCHEME}{user}{host}:{port}"),
            None => format!("{SSH_SCHEME}{user}{host}"),
        }
    }
}

/// The machines in `machines.json`'s text, or why it isn't a machine list.
pub fn parse(text: &str) -> Result<Vec<Machine>, String> {
    serde_json::from_str(text).map_err(|error| format!("not a machine list: {error}"))
}

/// `machines.json`'s text for `list`.
pub fn to_text(list: &[Machine]) -> String {
    let mut text = serde_json::to_string_pretty(list).unwrap_or_else(|_| "[]".into());
    text.push('\n');
    text
}

/// Add `machine` to `list`. A machine paired again (the same host key)
/// takes the new address and port and keeps the name it had.
pub fn add(list: &mut Vec<Machine>, machine: Machine) {
    match list
        .iter_mut()
        .find(|known| known.fingerprint == machine.fingerprint)
    {
        Some(known) => {
            known.host = machine.host;
            known.port = machine.port;
        }
        None => list.push(machine),
    }
}

/// A name as typed, trimmed; why not when it is empty.
pub fn parse_name(text: &str) -> Result<String, &'static str> {
    let name = text.trim();
    if name.is_empty() {
        return Err("Enter a name.");
    }
    Ok(name.to_string())
}

/// What a machine's session is doing, as its server lists it
/// (`pi_rpc::remote::relay::Activity`, which this crate can't see).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Activity {
    Working,
    Idle,
    Waiting,
    Error,
}

/// How a session's status reads: `tone` picks its color.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    /// A run is going.
    Working,
    /// Someone must answer.
    Waiting,
    /// The agent stopped, failing.
    Error,
    /// Asleep, with no agent of its own until the person uses it: quiet, and
    /// never a warning.
    Asleep,
    /// Idle, or only known from before the machine became unreachable.
    Quiet,
}

/// A session's status: `short` beside its name, `detail` in its tooltip.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionStatus {
    pub short: String,
    pub detail: String,
    pub tone: Tone,
}

/// The status of a session its server last listed as `activity` since
/// `since` (Unix ms), with `error` for a failure, and `restored` when the
/// server brought it back after a restart and it hasn't run since;
/// `hibernated` while it sleeps with no agent of its own.
/// `last_seen` (Unix ms) is when the machine became unreachable, if it is:
/// what it was doing is then only the last known, never shown as going on.
/// `now` and the local `offset_secs` from UTC place the times. `None` for a
/// host that doesn't say (an app's window).
#[allow(clippy::too_many_arguments)]
pub fn session_status(
    activity: Option<Activity>,
    since: Option<u64>,
    error: Option<&str>,
    restored: bool,
    hibernated: bool,
    last_seen: Option<u64>,
    now: u64,
    offset_secs: i64,
) -> Option<SessionStatus> {
    let activity = activity?;
    let at = |ms: u64| {
        let (ms, now) = (ms as i64, now as i64);
        let clock = crate::usage::time::clock(ms, offset_secs);
        let day = crate::usage::time::local_day(ms, offset_secs);
        if day == crate::usage::time::local_day(now, offset_secs) {
            clock
        } else {
            format!("{} {clock}", crate::usage::time::day_label(day))
        }
    };
    let failure = || format!("stopped: {}", error.unwrap_or("the agent ended"));
    if let Some(seen) = last_seen {
        let was = if hibernated {
            "asleep".to_string()
        } else {
            match activity {
                Activity::Working => "was working".to_string(),
                Activity::Waiting => "was waiting for you".to_string(),
                Activity::Idle => "idle".to_string(),
                Activity::Error => failure(),
            }
        };
        let seen = format!("last seen {}", at(seen));
        return Some(SessionStatus {
            short: seen.clone(),
            detail: format!("{was} · {seen}; the machine is unreachable"),
            tone: Tone::Quiet,
        });
    }
    let since = since
        .map(|ms| format!(" since {}", at(ms)))
        .unwrap_or_default();
    // A session asleep is quiet, not an error: it stays listed until the
    // person uses it, so it says what it is doing without a tone.
    if hibernated {
        return Some(SessionStatus {
            short: "asleep".into(),
            detail: format!("asleep{since}"),
            tone: Tone::Asleep,
        });
    }
    Some(match activity {
        Activity::Working => SessionStatus {
            short: "working".into(),
            detail: format!("working{since}"),
            tone: Tone::Working,
        },
        Activity::Waiting => SessionStatus {
            short: "waiting for you".into(),
            detail: format!("waiting for you{since}"),
            tone: Tone::Waiting,
        },
        Activity::Idle if restored => SessionStatus {
            short: "restored".into(),
            detail: format!(
                "restored after a restart{since}: the conversation is back; what was running then was interrupted"
            ),
            tone: Tone::Quiet,
        },
        Activity::Idle => SessionStatus {
            short: "idle".into(),
            detail: format!("idle{since}"),
            tone: Tone::Quiet,
        },
        Activity::Error => SessionStatus {
            short: "stopped".into(),
            detail: format!("{}{since}", failure()),
            tone: Tone::Error,
        },
    })
}

/// Why this machine's `gentle-shell-server` isn't found: neither beside the
/// app's program nor on the PATH. Said with how to get it: a development
/// build (`cargo_build`: the app runs from Cargo's build folder) builds it,
/// an installed app gets it from its installers and updater.
pub fn server_missing(cargo_build: bool) -> String {
    let missing = "gentle-shell-server isn't beside this app nor on the PATH.";
    if cargo_build {
        format!(
            "{missing} This is a development build: build the server beside it with \
             `cargo build -p gentle-shell-server` (add `--release` for a release build)"
        )
    } else {
        format!(
            "{missing} Install Gentle Shell GPUI again or update it: its installers and the \
             updater put the server beside the app"
        )
    }
}

/// [`server_missing`] for an installed app that tried to download the
/// server from its own release and put it beside itself, and couldn't:
/// `why`, in its words.
pub fn server_not_repaired(why: &str) -> String {
    format!(
        "{}. The app couldn't download it itself: {}",
        server_missing(false),
        why.trim().trim_end_matches('.')
    )
}

/// Why this machine's server didn't start a local tab's agent. Local tabs
/// run their agents only there, never in the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerTrouble<'a> {
    /// It couldn't be started or connected to, in its words.
    Down(&'a str),
    /// It answered, and wouldn't start the agent: its reason.
    Refused(&'a str),
    /// It was still starting after `secs` seconds.
    NoAnswer { secs: u64 },
}

/// What a local tab whose agent didn't start says, over its Try again.
pub fn local_agent_error(trouble: ServerTrouble) -> String {
    let words = |why: &str| why.trim().trim_end_matches('.').to_string();
    match trouble {
        ServerTrouble::Down(why) => format!(
            "This tab's agent runs in this machine's gentle-shell-server, which couldn't be \
             reached: {}.",
            words(why)
        ),
        ServerTrouble::Refused(why) => format!(
            "This machine's gentle-shell-server didn't start this tab's agent: {}.",
            words(why)
        ),
        ServerTrouble::NoAnswer { secs } => format!(
            "This machine's gentle-shell-server didn't answer within {secs} s. It starts when \
             none runs; Try again asks it again."
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn machine(name: &str, host: &str, fingerprint: &str) -> Machine {
        Machine {
            name: name.into(),
            host: host.into(),
            port: 47470,
            fingerprint: fingerprint.into(),
        }
    }

    #[test]
    fn a_session_a_tab_holds_lists_only_as_that_tab() {
        let sessions = [("a", Some("/code/app")), ("b", Some("/code/app"))];
        let placed = place_sessions(&sessions, &["a"], &["/code/app"], false);
        // Each session once: the open one as its tab, the other detached.
        assert_eq!(placed, [Placement::Tab, Placement::Workspace(0)]);
        // And never again under Machines: this machine isn't listed there.
        assert!(!in_machines(&Machine::this_machine()));
    }

    #[test]
    fn a_detached_session_lists_under_the_workspace_holding_its_folder() {
        let roots = ["/code", "/code/app", "C:\\Work\\Site"];
        let sessions = [
            ("inside", Some("/code/app/src")),
            ("root", Some("/code/app/")),
            ("parent", Some("/code/other")),
            ("prefix", Some("/codex")),
            ("windows", Some("c:/work/site/web")),
            ("outside", Some("/tmp/scratch")),
            ("unsaid", None),
        ];
        assert_eq!(
            place_sessions(&sessions, &[], &roots, true),
            [
                // The deepest workspace that holds it.
                Placement::Workspace(1),
                Placement::Workspace(1),
                Placement::Workspace(0),
                // Whole names only: /codex isn't inside /code.
                Placement::Elsewhere,
                Placement::Workspace(2),
                Placement::Elsewhere,
                Placement::Elsewhere,
            ]
        );
        // Case matters where the file system tells it apart.
        assert_eq!(
            place_sessions(&[("x", Some("/Code/app"))], &[], &["/code"], false),
            [Placement::Elsewhere]
        );
        // Two workspaces on the same folder: the first.
        assert_eq!(
            place_sessions(&[("x", Some("/code"))], &[], &["/code", "/code/"], false),
            [Placement::Workspace(0)]
        );
    }

    #[test]
    fn closing_its_tab_leaves_the_session_detached_where_it_can_be_stopped() {
        let sessions = [("a", Some("/code/app")), ("b", None)];
        let roots = ["/code/app"];
        assert_eq!(
            place_sessions(&sessions, &["a", "b"], &roots, false),
            [Placement::Tab, Placement::Tab]
        );
        // Its tab closed: it is still listed, detached, with its ×.
        assert_eq!(
            place_sessions(&sessions, &[], &roots, false),
            [Placement::Workspace(0), Placement::Elsewhere]
        );
    }

    #[test]
    fn machines_lists_only_the_other_machines() {
        let alone = [Machine::this_machine()];
        assert_eq!(alone.iter().filter(|m| in_machines(m)).count(), 0);
        let paired = [
            Machine::this_machine(),
            machine("studio", "studio.local", "SHA256:a"),
        ];
        let listed: Vec<_> = paired.iter().filter(|m| in_machines(m)).collect();
        assert_eq!(listed, [&paired[1]]);
    }

    #[test]
    fn a_server_reached_as_its_owner_offers_make_host_unless_it_runs_windows() {
        let ssh = ServerAddress::parse("me@vps").unwrap().machine();
        let tailnet = ServerAddress::parse("tailscale://box").unwrap().machine();
        assert_eq!(host_offer(&ssh, Some("linux")), HostOffer::Offered);
        assert_eq!(host_offer(&tailnet, Some("macos")), HostOffer::Offered);
        assert_eq!(
            host_offer(&Machine::this_machine(), Some("macos")),
            HostOffer::Offered
        );
        // Not connected yet: its system isn't known.
        assert_eq!(host_offer(&ssh, None), HostOffer::Offered);
        // Its server runs only while someone is signed in.
        assert_eq!(host_offer(&ssh, Some("windows")), HostOffer::Windows);
        assert_eq!(
            host_offer(&Machine::this_machine(), Some("windows")),
            HostOffer::Windows
        );
        // Paired from a link: this computer is one of its devices there.
        let paired = machine("studio", "studio.local", "SHA256:a");
        assert_eq!(host_offer(&paired, Some("linux")), HostOffer::Never);
    }

    #[test]
    fn the_host_is_named_by_its_address_and_found_where_it_moved() {
        let vps = ServerAddress::parse("me@vps").unwrap().machine();
        let here = Machine::this_machine();
        let at = "tailscale://laptop.tail1.ts.net:47471";
        assert_eq!(reached_at(&vps, Some(at)).as_deref(), Some("ssh://me@vps"));
        assert_eq!(reached_at(&here, Some(at)).as_deref(), Some(at));
        // Not on the tailnet, this machine has no address the others reach.
        assert_eq!(reached_at(&here, None), None);
        assert_eq!(reached_at(&vps, None).as_deref(), Some("ssh://me@vps"));
        let list = [here.clone(), vps.clone()];
        assert_eq!(moved_host(&list, "ssh://me@vps", Some(at)), Some(&vps));
        assert_eq!(moved_host(&list, at, Some(at)), Some(&here));
        assert_eq!(moved_host(&list, at, None), None);
        assert_eq!(moved_host(&list, "ssh://me@elsewhere", Some(at)), None);
    }

    #[test]
    fn the_hosts_list_takes_what_this_computer_changed_since_it_last_heard_it() {
        let a = machine("a", "a", "ssh://a");
        let b = machine("b", "b", "ssh://b");
        let c = machine("c", "c", "ssh://c");
        let d = machine("d", "d", "ssh://d");
        let renamed = machine("B", "b", "ssh://b");

        // Never heard a host's list: the union, the host's first.
        assert_eq!(
            merge_shared(&[], &[a.clone(), b.clone()], &[c.clone(), b.clone()]),
            [c.clone(), b.clone(), a.clone()]
        );
        // Added here (d) is kept; removed here (a) stays removed; renamed
        // here (b) keeps this computer's name.
        let base = [a.clone(), b.clone()];
        assert_eq!(
            merge_shared(
                &base,
                &[renamed.clone(), d.clone()],
                &[a.clone(), b.clone()]
            ),
            [renamed.clone(), d.clone()]
        );
        // Removed on another computer (a) is gone here too; added there
        // (c) comes in; unchanged here, the host's version wins.
        assert_eq!(
            merge_shared(
                &base,
                &[a.clone(), b.clone()],
                &[renamed.clone(), c.clone()]
            ),
            [renamed, c]
        );
        // Nothing changed on either side: the host's list as it is.
        assert_eq!(merge_shared(&base, &base, &base), base);
    }

    #[test]
    fn a_list_round_trips_through_its_file_text() {
        let list = vec![
            machine("studio", "studio.local", "SHA256:a"),
            machine("100.64.0.2", "100.64.0.2", "SHA256:b"),
        ];
        assert_eq!(parse(&to_text(&list)), Ok(list));
        assert_eq!(parse("[]"), Ok(Vec::new()));
    }

    #[test]
    fn a_damaged_file_is_refused_with_a_reason() {
        for text in ["", "{}", "[{\"name\":\"x\"}]", "[1]", "nope"] {
            assert!(
                parse(text).is_err_and(|reason| reason.starts_with("not a machine list")),
                "{text:?}"
            );
        }
    }

    #[test]
    fn pairing_the_same_host_again_moves_it_and_keeps_its_name() {
        let mut list = vec![machine("studio", "studio.local", "SHA256:a")];
        add(&mut list, machine("10.0.0.9", "10.0.0.9", "SHA256:a"));
        assert_eq!(list, [machine("studio", "10.0.0.9", "SHA256:a")]);
        add(&mut list, machine("laptop", "laptop", "SHA256:b"));
        assert_eq!(list.len(), 2);
        assert_eq!(list[1].name, "laptop");
    }

    #[test]
    fn a_name_is_trimmed_and_never_empty() {
        assert_eq!(parse_name("  studio "), Ok("studio".into()));
        assert_eq!(parse_name(" \t"), Err("Enter a name."));
    }

    #[test]
    fn ssh_addresses_parse_with_or_without_scheme_user_and_port() {
        let address = |destination: &str, port| SshAddress {
            destination: destination.into(),
            port,
        };
        for (text, expected) in [
            (
                "ssh://me@build.example.com",
                address("me@build.example.com", None),
            ),
            (" me@build:2222 ", address("me@build", Some(2222))),
            ("ssh://devbox/", address("devbox", None)),
            ("[fd00::2]:22", address("fd00::2", Some(22))),
            ("me@fd00::2", address("me@fd00::2", None)),
        ] {
            assert_eq!(SshAddress::parse(text), Ok(expected), "{text}");
        }
        for text in [
            "",
            "ssh://",
            "-oProxyCommand=x",
            "me@-host",
            "me@host:0",
            "me@host:99999",
            "me@host:22x",
            "me @host",
            "host;rm",
            "a@b@c",
            "[fd00::2",
        ] {
            assert!(SshAddress::parse(text).is_err(), "{text:?} was accepted");
        }
    }

    #[test]
    fn an_ssh_machine_is_told_apart_by_its_address_and_round_trips() {
        let address = SshAddress::parse("me@[fd00::2]:2200").unwrap();
        assert_eq!(address.to_url(), "ssh://me@[fd00::2]:2200");
        let over_ssh = Machine::over_ssh(&address);
        assert_eq!((over_ssh.name.as_str(), over_ssh.port), ("fd00::2", 2200));
        assert_eq!(over_ssh.ssh(), Some(address));
        let list = vec![over_ssh];
        assert_eq!(parse(&to_text(&list)), Ok(list));
        assert_eq!(machine("studio", "studio.local", "SHA256:a").ssh(), None);
    }

    #[test]
    fn tailnet_addresses_parse_with_the_default_port_and_round_trip() {
        let address = |host: &str, port| TailnetAddress {
            host: host.into(),
            port,
        };
        for (text, expected) in [
            ("tailscale://build-box", address("build-box", TAILNET_PORT)),
            (
                " ts://Build.tail1234.ts.net:7297/ ",
                address("build.tail1234.ts.net", 7297),
            ),
            (
                "tailscale://100.64.0.7",
                address("100.64.0.7", TAILNET_PORT),
            ),
            (
                "tailscale://[fd7a:115c:a1e0::7]:9",
                address("fd7a:115c:a1e0::7", 9),
            ),
        ] {
            let parsed = TailnetAddress::parse(text).unwrap();
            assert_eq!(parsed, expected, "{text}");
            assert_eq!(TailnetAddress::parse(&parsed.to_url()), Ok(parsed));
        }
        for text in [
            "build-box",
            "tailscale://",
            "tailscale://-x",
            "tailscale://me@box",
            "tailscale://box:0",
            "tailscale://box;ls",
        ] {
            assert!(
                TailnetAddress::parse(text).is_err(),
                "{text:?} was accepted"
            );
        }
    }

    #[test]
    fn a_server_address_is_tailnet_by_its_scheme_and_ssh_otherwise() {
        let tailnet = ServerAddress::parse("tailscale://build.tail1234.ts.net").unwrap();
        let named = tailnet.machine();
        assert_eq!(named.name, "build");
        assert!(named.tailnet().is_some() && named.ssh().is_none() && named.is_server());
        let ssh = ServerAddress::parse("me@build").unwrap().machine();
        assert!(ssh.ssh().is_some() && ssh.tailnet().is_none() && ssh.is_server());
        let ip = ServerAddress::parse("ts://100.64.0.7").unwrap().machine();
        assert_eq!(ip.name, "100.64.0.7");
        assert!(!machine("studio", "studio.local", "SHA256:a").is_server());
    }

    #[test]
    fn the_add_field_tells_a_pairing_link_from_a_tailnet_or_ssh_address() {
        assert_eq!(
            NewMachine::parse("  gentle-shell://pair?v=1&host=studio&port=47470  "),
            Ok(NewMachine::PairingLink)
        );
        let server = |text: &str| match NewMachine::parse(text) {
            Ok(NewMachine::Server(address)) => address,
            other => panic!("{text:?} read as {other:?}"),
        };
        assert_eq!(
            server("tailscale://build-box"),
            ServerAddress::Tailnet(TailnetAddress {
                host: "build-box".into(),
                port: TAILNET_PORT,
            })
        );
        assert!(matches!(
            server(" ts://100.64.0.7:9000 "),
            ServerAddress::Tailnet(TailnetAddress { port: 9000, .. })
        ));
        assert_eq!(
            server("ssh://me@build"),
            ServerAddress::Ssh(SshAddress {
                destination: "me@build".into(),
                port: None,
            })
        );
        assert_eq!(
            server("me@build:2222"),
            ServerAddress::Ssh(SshAddress {
                destination: "me@build".into(),
                port: Some(2222),
            })
        );
    }

    #[test]
    fn the_add_field_refuses_empty_or_garbage_text_saying_what_it_takes() {
        let enter = "Paste a machine's pairing link, or enter its SSH address (user@host) \
                     or tailnet address (tailscale://host).";
        for text in [
            "",
            "   ",
            "hello world",
            "me@",
            "ssh://",
            "https://example.com/pair",
        ] {
            assert_eq!(NewMachine::parse(text), Err(enter), "{text:?}");
        }
        // A tailnet address that lacks something says so.
        assert_eq!(
            NewMachine::parse("tailscale://"),
            Err(TailnetAddress::parse("tailscale://").unwrap_err())
        );
    }

    #[test]
    fn a_session_status_says_what_it_does_and_never_working_when_unreachable() {
        // 2023-11-14 22:13:20 UTC; the reader is at UTC-6.
        let now = 1_700_000_000_000;
        let offset = -6 * 3600;
        let ten_min_ago = now - 600_000;
        let status = |activity, last_seen| {
            session_status(
                Some(activity),
                Some(ten_min_ago),
                None,
                false,
                false,
                last_seen,
                now,
                offset,
            )
            .unwrap()
        };
        let working = status(Activity::Working, None);
        assert_eq!(
            (working.short.as_str(), working.tone),
            ("working", Tone::Working)
        );
        assert_eq!(working.detail, "working since 4:03 p.m.");
        let waiting = status(Activity::Waiting, None);
        assert_eq!(
            (waiting.short.as_str(), waiting.tone),
            ("waiting for you", Tone::Waiting)
        );

        let error = session_status(
            Some(Activity::Error),
            Some(ten_min_ago),
            Some("the agent exited with code 1"),
            false,
            false,
            None,
            now,
            offset,
        )
        .unwrap();
        assert_eq!(error.tone, Tone::Error);
        assert_eq!(
            error.detail,
            "stopped: the agent exited with code 1 since 4:03 p.m."
        );

        // Unreachable: the last known state, quiet, with when it was seen.
        let gone = status(Activity::Working, Some(now - 60_000));
        assert_eq!(gone.tone, Tone::Quiet);
        assert_eq!(gone.short, "last seen 4:12 p.m.");
        assert!(gone.detail.starts_with("was working · last seen 4:12 p.m."));
        // Seen on another day: the day too.
        let yesterday = status(Activity::Idle, Some(now - 86_400_000));
        assert_eq!(yesterday.short, "last seen Nov 13 4:13 p.m.");

        // Brought back after a restart: said so until it runs.
        let restored = session_status(
            Some(Activity::Idle),
            Some(ten_min_ago),
            None,
            true,
            false,
            None,
            now,
            offset,
        )
        .unwrap();
        assert_eq!(
            (restored.short.as_str(), restored.tone),
            ("restored", Tone::Quiet)
        );
        assert_eq!(
            restored.detail,
            "restored after a restart since 4:03 p.m.: the conversation is back; what was running then was interrupted"
        );

        // A host that doesn't say: nothing.
        assert_eq!(
            session_status(None, None, None, false, false, None, now, offset),
            None
        );
    }

    #[test]
    fn a_session_asleep_says_so_quietly_until_it_wakes() {
        // 2023-11-14 22:13:20 UTC; the reader is at UTC-6.
        let now = 1_700_000_000_000;
        let offset = -6 * 3600;
        let ten_min_ago = now - 600_000;
        // A server keeps it listed idle while it sleeps, and a restored one
        // that slept is not the interrupted run a restart leaves.
        let asleep = session_status(
            Some(Activity::Idle),
            Some(ten_min_ago),
            None,
            true,
            true,
            None,
            now,
            offset,
        )
        .unwrap();
        assert_eq!(
            (asleep.short.as_str(), asleep.tone),
            ("asleep", Tone::Asleep)
        );
        assert_eq!(asleep.detail, "asleep since 4:03 p.m.");

        // Its machine unreachable: what it was doing when last seen.
        let gone = session_status(
            Some(Activity::Idle),
            Some(ten_min_ago),
            None,
            false,
            true,
            Some(now - 60_000),
            now,
            offset,
        )
        .unwrap();
        assert_eq!(gone.tone, Tone::Quiet);
        assert_eq!(gone.short, "last seen 4:12 p.m.");
        assert_eq!(
            gone.detail,
            "asleep · last seen 4:12 p.m.; the machine is unreachable"
        );
    }

    #[test]
    fn a_missing_server_says_how_to_get_it() {
        assert_eq!(
            server_missing(false),
            "gentle-shell-server isn't beside this app nor on the PATH. Install Gentle Shell \
             GPUI again or update it: its installers and the updater put the server beside the app"
        );
        // A development build: the app's own folder is Cargo's.
        assert_eq!(
            server_missing(true),
            "gentle-shell-server isn't beside this app nor on the PATH. This is a development \
             build: build the server beside it with `cargo build -p gentle-shell-server` (add \
             `--release` for a release build)"
        );
    }

    #[test]
    fn a_server_that_could_not_be_brought_back_says_why() {
        let why = "GitHub answered HTTP 404 for https://x.";
        assert_eq!(
            server_not_repaired(why),
            format!(
                "{}. The app couldn't download it itself: GitHub answered HTTP 404 for \
                 https://x",
                server_missing(false)
            )
        );
        // What the tab says: the S1 words, then the reason, one period.
        assert_eq!(
            local_agent_error(ServerTrouble::Down(&format!(
                "{}.",
                server_not_repaired(why)
            ))),
            "This tab's agent runs in this machine's gentle-shell-server, which couldn't be \
             reached: gentle-shell-server isn't beside this app nor on the PATH. Install Gentle \
             Shell GPUI again or update it: its installers and the updater put the server beside \
             the app. The app couldn't download it itself: GitHub answered HTTP 404 for https://x."
        );
    }

    #[test]
    fn a_local_tab_says_why_this_machine_s_server_did_not_start_its_agent() {
        // It couldn't be started or connected to: its words, one period.
        assert_eq!(
            local_agent_error(ServerTrouble::Down(&format!("{}.", server_missing(true)))),
            format!(
                "This tab's agent runs in this machine's gentle-shell-server, which couldn't be \
                 reached: {}.",
                server_missing(true)
            )
        );
        // It answered and wouldn't start the agent.
        assert_eq!(
            local_agent_error(ServerTrouble::Refused("no such folder: /gone")),
            "This machine's gentle-shell-server didn't start this tab's agent: no such folder: \
             /gone."
        );
        // Still starting when the tab gave up waiting.
        assert_eq!(
            local_agent_error(ServerTrouble::NoAnswer { secs: 15 }),
            "This machine's gentle-shell-server didn't answer within 15 s. It starts when none \
             runs; Try again asks it again."
        );
    }
}
