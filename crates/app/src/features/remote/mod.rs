//! Remote access: this machine as a host other machines reach. On or off,
//! where it listens and the address others dial live in Configuration →
//! Remote access and in the app's `settings.json` (`remoteHost`, modeled by
//! `gentle_core::remote_host`). This machine's `gentle-shell-server` hosts:
//! the app gives it the setting whenever it connects and when it changes,
//! asks it for pairing codes and its paired devices, and shows what it
//! answers: a device asking to pair, with the code it shows, waits until
//! the person confirms or denies it here, and with `--tailnet` the address
//! the tailnet reaches the server at shows as a QR. Reachable from the
//! tailnet switches the server's tailnet listener on and off ([`set_tailnet`]),
//! which it keeps across restarts, and Phone access, while this machine is
//! the host, its web client for the phone on loopback ([`set_web`]), and the
//! channels it notifies through besides Web Push ([`set_ntfy`],
//! [`test_notify`]). The server keeps
//! listening after the app quits, so a paired device reaches the agents
//! running here. The title bar shows a Host chip while it listens.
//!
//! The other way round, this computer reaches machines it paired with
//! (`machines.rs`): each is added from its pairing link, saved next to this
//! computer's identity and kept connected while the app is open. Their
//! sessions open as conversation-only tabs ([`OpenSession`]). One of them
//! (this machine too) may be made the host, which keeps the machine list
//! every computer shares ([`make_host`]).

use std::net::SocketAddr;
use std::path::PathBuf;
use std::rc::Rc;

use gentle_core::remote_host::RemoteHost;
use gentle_core::remote_machines::TailnetAddress;
use gpui_kit::*;
use pi_rpc::remote::relay::{self as wire, HostSetting, Hosting};
use pi_rpc::remote::{Device, PairingRequest};
use serde_json::Value;

use crate::shared::{data_dir, qr::Qr, themes};

mod login;
mod machines;
mod runner;
mod terminals;
#[cfg(test)]
mod tests;

pub use gentle_core::remote_machines::Machine as SavedMachine;
#[cfg(test)]
pub(crate) use login::TestLoginConnections;
pub(crate) use login::{RemoteLogin, open_login};
pub(crate) use machines::attach_deferred;
#[cfg(test)]
pub(crate) use machines::set_terminal_list;
pub(crate) use machines::{
    AssignmentDelivery, AssignmentHistory, AssignmentRun, BotCreateError, IdleTimeout,
    close_detached_terminal, create_bot, follow_shell_folders, login_target, refresh_assignments,
    refresh_bots, refresh_idle_timeouts, refresh_terminals, refuse_bot_delete,
    request_assignment_run, request_bot_daily, request_bot_delete, set_idle_timeout, shell_focused,
    shell_wrote, start_new_assignment, submit_assignment, take_bot_delete_refusal, terminal_ended,
    terminal_machine, terminal_target,
};
pub use machines::{
    Machine, State as MachineState, add as add_machine, asleep, browse, close as close_session,
    engram_folder, engram_machines, files_folder, follow, is_server, make_host, offers_close_undo,
    offers_engram, offers_exec, offers_files, open_session, opening as opening_session,
    remove as remove_machine, rename as rename_machine, serves, session_cwd, session_folder,
    start_here, terminal_folder, this_machine,
};
#[cfg(test)]
pub(crate) use machines::{reconnect, serve_machine};
#[cfg(all(test, unix))]
pub(crate) use machines::{run_over, serve_this_machine, set_this_machine};
pub use runner::Runner;
#[cfg(test)]
pub(crate) use terminals::TestTerminalConnections;
pub(crate) use terminals::{
    RelayTerminal, StartTerminal, TerminalInfo, TerminalRecord, start_terminal,
};

/// One of a machine's sessions, as a tab follows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionRef {
    /// The machine's key fingerprint.
    pub machine: String,
    pub machine_name: String,
    /// The host's id of the session.
    pub session: String,
    pub title: String,
}

/// Open `SessionRef` as a tab of the shown workspace.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = remote, no_json)]
pub struct OpenSession(pub SessionRef);

/// Browse the folders of the machine whose key it is, to start a session in
/// one (the folder explorer, on that machine).
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = remote, no_json)]
pub struct BrowseMachine(pub String);

/// Open a terminal on the machine whose key is `machine` (`name` once it
/// isn't listed), in `cwd` there, beside the focused pane; or say why it
/// can't ([`terminal_machine`]).
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = remote, no_json)]
pub struct OpenTerminal {
    pub machine: String,
    pub name: String,
    pub cwd: String,
}

/// Show a file's changes in `root`, a repository on another machine (a
/// remote tab's), read there by its git: against HEAD (`commit: None`), or
/// what a commit changed against its first parent (`None` for a root
/// commit). `path` is relative to `root`. The pane is read-only and is no
/// file of this computer's.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = remote, no_json)]
pub struct OpenDiff {
    pub root: crate::features::backend::Folder,
    pub path: String,
    pub commit: Option<(String, Option<String>)>,
}

/// Show `path`, a file of the folder `root` on another machine (a remote
/// tab's Files), read there, read-only: no file of this computer's is
/// read, written or opened for it.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = remote, no_json)]
pub struct OpenFile {
    pub root: crate::features::backend::Folder,
    pub path: std::path::PathBuf,
}

/// The color a session status of `tone` is drawn in.
pub fn status_color(tone: gentle_core::remote_machines::Tone) -> gpui_kit::Hsla {
    use crate::shared::ui;
    use gentle_core::remote_machines::Tone;
    match tone {
        Tone::Working => ui::accent(),
        Tone::Waiting => ui::warning(),
        Tone::Error => ui::danger(),
        Tone::Asleep => ui::faint(),
        Tone::Quiet => ui::faint(),
    }
}

/// Why something of a remote tab that would read this computer shows
/// nothing or is refused (its Files, Git and Memory with a server that
/// doesn't run them on `machine`, Browser, an export, a link to a file
/// here): its agent runs on `machine` (a new terminal opens there, or says
/// why not: [`terminal_machine`]).
pub fn conversation_only(machine: &str) -> String {
    format!(
        "This tab's agent runs on {machine}. This reads this computer, so it \
         isn't available for it; its conversation is."
    )
}

/// Why a remote tab's Files, Memory and Browser show nothing while its Git
/// runs on `machine`, whose server runs it but doesn't read its files or
/// its Engram (a new terminal opens there, or says why not:
/// [`terminal_machine`]); with `memory`, its Memory reads there too
/// ([`engram_folder`]), so only Files and Browser don't.
pub fn git_only(machine: &str, memory: bool, cx: &App) -> String {
    let key = if memory {
        "remote.git_and_memory"
    } else {
        "remote.git_only"
    };
    crate::shared::language::text(cx, key).replace("{}", machine)
}

/// Why something of a remote tab's Git can't open on this computer (an
/// editor or an agent here, or a file when `machine`'s server doesn't read
/// its files): it would open here, where that machine's files aren't; its
/// agent or a terminal there can.
pub fn opens_later(machine: &str, cx: &App) -> String {
    crate::shared::language::text(cx, "remote.opens_later").replace("{}", machine)
}

/// Why a file of `machine`'s, shown in a remote tab's Files or a pane,
/// can't be edited, saved, created, renamed, moved, copied, deleted or
/// opened in an app here: it is read there and shown read-only, and
/// changing it is the job of that tab's agent or a terminal there.
pub fn read_only(machine: &str, cx: &App) -> String {
    crate::shared::language::text(cx, "remote.files_read_only").replace("{}", machine)
}

/// Why a remote tab's Git (Changes, Branches, history) shows nothing while
/// its Files list `machine`'s folder there: that machine's server reads its
/// files but doesn't run git for this app.
pub fn files_only(machine: &str, cx: &App) -> String {
    crate::shared::language::text(cx, "remote.files_only").replace("{}", machine)
}

/// Why a screen that reads this computer (a file, the review of changes,
/// Memory, Tower) is refused for a remote tab whose Git
/// runs on `machine`: its conversation and that Git are what it has.
pub fn here_only(machine: &str, cx: &App) -> String {
    crate::shared::language::text(cx, "remote.here_only").replace("{}", machine)
}

/// A loopback port for a test host, free when chosen. It comes from
/// 20000-29999, which no system hands out for port 0 (the ephemeral ranges
/// start at 32768 or 49152), so tests that bind port 0 in parallel can't
/// take it between this choice and the host's listen. A port counts as free
/// when nothing answers on it: probing by binding would leave a listening
/// socket that a child another test is forking can hold on to until it
/// execs, and the host's listen would then fail.
#[cfg(test)]
pub(crate) fn test_port() -> u16 {
    use std::sync::atomic::{AtomicU16, Ordering};
    static NEXT: AtomicU16 = AtomicU16::new(0);
    let start = (std::process::id() % 10_000) as u16;
    (0..10_000)
        .map(|_| 20_000 + (start + NEXT.fetch_add(1, Ordering::SeqCst)) % 10_000)
        .find(|port| {
            let address = std::net::SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, *port));
            std::net::TcpStream::connect_timeout(&address, std::time::Duration::from_millis(200))
                .is_err()
        })
        .expect("a free port in 20000-29999")
}

/// Key of the app's `settings.json`.
const KEY: &str = "remoteHost";

/// A pairing code on screen: the link a device opens, and its QR.
pub struct Pairing {
    pub link: String,
    pub qr: Rc<Qr>,
}

/// Where the tailnet reaches this machine's server (`tailscale://…`), and
/// its QR: the address alone, no credential.
pub struct Tailnet {
    pub address: String,
    pub qr: Rc<Qr>,
}

pub struct Remote {
    setting: RemoteHost,
    /// The app's `settings.json`, where the setting is saved.
    store: Option<PathBuf>,
    /// Why the last change could not be saved: it applies until the app
    /// closes, and the saved value is read at the next start.
    save_error: Option<String>,
    /// How this machine's server says its host stands; `None` while the
    /// server isn't connected.
    hosting: Option<Hosting>,
    /// The tailnet address `hosting` gave, as shown.
    tailnet: Option<Tailnet>,
    /// How phone access stands, as `hosting` said.
    web: Option<wire::WebStatus>,
    /// How the server's notification channels stand (`notify`); `None`
    /// until it answers.
    notify: Option<wire::NotifyStatus>,
    /// The last test sent, and how it went (`None` while it goes).
    notify_test: Option<(wire::NotifyChannel, Option<Result<(), String>>)>,
    /// The code asked for last, or why it could not be minted; `None` while
    /// the server mints it too.
    pairing: Option<Result<Pairing, String>>,
    /// The `pair` id of the code asked for last.
    pairing_id: Option<String>,
    pairings: u64,
    devices: Vec<Device>,
    /// Why the server could not do what was asked of its host (read the
    /// devices, revoke one, apply the setting).
    devices_error: Option<String>,
    /// The machines this computer reaches.
    machines: machines::Machines,
}

impl Global for Remote {}

/// The `gentle-shell-server` this app runs for this machine's agents: the
/// one beside its own program (the installers put it there), else one on
/// the PATH. With it, what its environment needs: an isolated app
/// (`GENTLE_SHELL_GPUI_DATA_DIR`) gets a server of its own, in its folder.
/// Without it, an installed app downloads it beside itself from its own
/// release, once per run (`app_update::repair_server`): an update by
/// 0.1.31's updater brought only the app. Else how to get it: a
/// development build (the app's folder is Cargo's, which keeps its
/// `.cargo-lock` there) builds it. Blocking: it runs on the thread that
/// reaches this machine.
pub(crate) fn this_machine_server() -> anyhow::Result<(PathBuf, Vec<(String, std::ffi::OsString)>)>
{
    let name = if cfg!(windows) {
        "gentle-shell-server.exe"
    } else {
        "gentle-shell-server"
    };
    let folder = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(std::path::Path::to_path_buf));
    let beside = folder
        .as_deref()
        .map(|dir| dir.join(name))
        .filter(|program| program.is_file());
    let program = match beside.or_else(|| pi_rpc::find_program("gentle-shell-server")) {
        Some(program) => program,
        None if folder
            .as_deref()
            .is_some_and(|dir| dir.join(".cargo-lock").is_file()) =>
        {
            anyhow::bail!(gentle_core::remote_machines::server_missing(true))
        }
        None => crate::features::app_update::repair_server().map_err(anyhow::Error::msg)?,
    };
    let mut env = Vec::new();
    if data_dir::overridden()
        && let Some(dir) = data_dir::app()
    {
        env.push((
            "GENTLE_SHELL_SERVER_DIR".to_string(),
            dir.join("server").into_os_string(),
        ));
    }
    Ok((program, env))
}

/// Read the saved setting and reach this machine's server, which hosts.
pub fn init(cx: &mut App) {
    load(
        themes::store_path(),
        data_dir::app().map(|dir| dir.join("remote")),
        true,
        cx,
    );
}

/// [`init`] with the settings file and this computer's identity folder
/// given; this machine's server is reached when `this_machine`.
pub(crate) fn load(store: Option<PathBuf>, dir: Option<PathBuf>, this_machine: bool, cx: &mut App) {
    let host_name = sysinfo::System::host_name().unwrap_or_default();
    let saved = store
        .as_deref()
        .and_then(|path| themes::read_key(path, KEY));
    let setting = RemoteHost::from_json(saved.as_ref(), &host_name);
    let machines = machines::Machines::load(dir, this_machine, cx);
    cx.set_global(Remote {
        setting,
        store,
        save_error: None,
        hosting: None,
        tailnet: None,
        web: None,
        notify: None,
        notify_test: None,
        pairing: None,
        pairing_id: None,
        pairings: 0,
        devices: Vec::new(),
        devices_error: None,
        machines,
    });
}

pub fn get(cx: &App) -> Option<&Remote> {
    cx.try_global::<Remote>()
}

/// Where this machine listens for other machines; `None` while it doesn't.
pub fn listening(cx: &App) -> Option<SocketAddr> {
    get(cx)?.listening()
}

impl Remote {
    pub fn setting(&self) -> &RemoteHost {
        &self.setting
    }

    pub fn listening(&self) -> Option<SocketAddr> {
        self.hosting.as_ref()?.listening
    }

    /// Why it isn't listening although it is on: the server's reason, or
    /// that the server isn't connected.
    pub fn error(&self) -> Option<&str> {
        match &self.hosting {
            Some(hosting) => hosting.error.as_deref(),
            None => self
                .setting
                .enabled
                .then_some("this machine's gentle-shell-server isn't connected"),
        }
    }

    pub fn save_error(&self) -> Option<&str> {
        self.save_error.as_deref()
    }

    pub fn pairing(&self) -> Option<&Result<Pairing, String>> {
        self.pairing.as_ref()
    }

    /// The device asking to pair, while it waits for an answer.
    pub fn pairing_request(&self) -> Option<&PairingRequest> {
        self.hosting.as_ref()?.request.as_ref()
    }

    /// Where the tailnet reaches this machine's server, while it listens
    /// there.
    pub fn tailnet(&self) -> Option<&Tailnet> {
        self.tailnet.as_ref()
    }

    /// Whether this machine's server is switched to listen on the tailnet;
    /// `None` while the server isn't connected.
    pub fn tailnet_on(&self) -> Option<bool> {
        Some(self.hosting.as_ref()?.tailnet.is_some())
    }

    /// Why this machine's server doesn't listen on the tailnet although it
    /// is switched on.
    pub fn tailnet_error(&self) -> Option<&str> {
        self.hosting.as_ref()?.tailnet.as_ref()?.error.as_deref()
    }

    /// The key of the machine that keeps the shared machine list, once one
    /// was made host.
    pub fn host(&self) -> Option<&str> {
        self.machines.host.as_deref()
    }

    /// How this machine's server says phone access stands; `None` while the
    /// server isn't connected.
    pub fn web(&self) -> Option<&wire::WebStatus> {
        self.web.as_ref()
    }

    /// How this machine's server's notification channels stand; `None`
    /// until it answers.
    pub fn notify(&self) -> Option<&wire::NotifyStatus> {
        self.notify.as_ref()
    }

    /// The last notification test: its channel, and how it went (`None`
    /// while it goes).
    pub fn notify_test(&self) -> Option<&(wire::NotifyChannel, Option<Result<(), String>>)> {
        self.notify_test.as_ref()
    }

    /// The code this computer shows while another machine's owner confirms
    /// it, during an add.
    pub fn confirming(&self) -> Option<&str> {
        self.machines.confirming.as_deref()
    }

    pub fn devices(&self) -> &[Device] {
        &self.devices
    }

    pub fn devices_error(&self) -> Option<&str> {
        self.devices_error.as_deref()
    }

    /// The machines this computer reaches, in the order they were added.
    pub fn machines(&self) -> &[Machine] {
        &self.machines.list
    }

    /// Why the machine list could not be read or saved.
    pub fn machines_error(&self) -> Option<&str> {
        self.machines.error.as_deref()
    }

    /// A machine is being paired.
    pub fn adding_machine(&self) -> bool {
        self.machines.adding
    }

    /// Why the last machine could not be added.
    pub fn add_machine_error(&self) -> Option<&str> {
        self.machines.add_error.as_deref()
    }

    /// What the last add that worked did.
    pub fn added_machine(&self) -> Option<&str> {
        self.machines.added.as_deref()
    }

    /// How many adds have worked; it changes with each.
    pub fn adds(&self) -> u64 {
        self.machines.adds
    }

    /// The setting as the server takes it.
    fn host_setting(&self) -> HostSetting {
        HostSetting {
            enabled: self.setting.enabled,
            address: self.setting.listen,
            port: self.setting.port,
        }
    }
}

/// Save a new setting and give it to this machine's server: switching on
/// listens, switching off stops, and a new address or port listens there
/// instead. A code on screen goes: the server retires it, as it carries the
/// old address or port. The caller has validated it
/// (`gentle_core::remote_host`).
pub fn set(setting: RemoteHost, cx: &mut App) {
    if !cx.has_global::<Remote>() {
        return;
    }
    let remote = cx.global_mut::<Remote>();
    // The same value again only matters when it is on and not listening:
    // choosing On after a failed listen tries once more.
    let retry = setting.enabled && remote.listening().is_none();
    if remote.setting == setting && !retry {
        return;
    }
    remote.setting = setting.clone();
    remote.pairing = None;
    remote.pairing_id = None;
    // Written here, in order: two saves on other threads could land
    // swapped and leave the earlier choice on disk.
    if let Some(path) = &remote.store {
        remote.save_error = themes::write_key(path, KEY, setting.to_json())
            .err()
            .map(|err| err.to_string());
    }
    let message = wire::host(Some(&remote.host_setting()));
    // Not connected: it gets the setting when it connects.
    let _ = machines::tell_this_machine(&message, cx);
    cx.refresh_windows();
}

/// Switch this machine's server's tailnet listener on or off; it keeps the
/// choice, and every app on this machine hears the `hosting` that follows.
/// Not connected, nothing changes.
pub fn set_tailnet(on: bool, cx: &mut App) {
    let _ = machines::tell_this_machine(&wire::tailnet(Some(on)), cx);
}

/// Switch phone access on this machine's server on or off; it keeps the
/// choice, and serves only while this machine is the host. Every app on
/// this machine hears the `hosting` that follows. Not connected, nothing
/// changes.
pub fn set_web(on: bool, cx: &mut App) {
    let _ = machines::tell_this_machine(&wire::web(Some(on)), cx);
}

/// Ask this machine's server how its notification channels stand (how
/// many phones subscribed changes on the phone). Not connected, nothing.
pub fn ask_notify(cx: &App) {
    let _ = machines::tell_this_machine(&wire::notify(), cx);
}

/// Send through ntfy as `ntfy` says, or with `None` no longer; the server
/// answers how its channels stand. Not connected, nothing changes.
pub fn set_ntfy(ntfy: Option<&wire::NtfySetting>, cx: &mut App) {
    let _ = machines::tell_this_machine(&wire::set_ntfy(ntfy), cx);
}

/// Have this machine's server send a test through `channel`; how it went
/// shows when it answers.
pub fn test_notify(channel: wire::NotifyChannel, cx: &mut App) {
    if !cx.has_global::<Remote>() {
        return;
    }
    let sent = machines::tell_this_machine(&wire::notify_test(channel), cx);
    cx.global_mut::<Remote>().notify_test = Some((channel, sent.err().map(Err)));
    cx.refresh_windows();
}

/// This machine's server connected: it gets the setting, which it saves
/// and listens by, and is asked for its devices and its notification
/// channels.
pub(crate) fn this_machine_connected(connection: &pi_rpc::remote::Connection, cx: &App) {
    let Some(remote) = get(cx) else {
        return;
    };
    let _ = connection.send(&wire::host(Some(&remote.host_setting())));
    let _ = connection.send(&serde_json::json!({"type": "devices"}));
    let _ = connection.send(&wire::notify());
}

/// This machine's server went: nothing listens that the app can tell.
pub(crate) fn this_machine_lost(cx: &mut App) {
    if !cx.has_global::<Remote>() {
        return;
    }
    let remote = cx.global_mut::<Remote>();
    remote.hosting = None;
    remote.tailnet = None;
    remote.web = None;
    remote.notify = None;
    remote.notify_test = None;
    if remote.pairing_id.take().is_some() {
        remote.pairing = None;
    }
}

/// Take `message` from this machine's server when it is about its host;
/// whether it was.
pub(crate) fn heard_from_this_machine(message: &Value, cx: &mut App) -> bool {
    if !cx.has_global::<Remote>() {
        return false;
    }
    let remote = cx.global_mut::<Remote>();
    let id = message["id"].as_str();
    let asked = id.is_some() && id == remote.pairing_id.as_deref();
    match message["type"].as_str() {
        Some("hosting") => {
            remote.hosting = wire::parse_hosting(message);
            remote.web = wire::WebStatus::parse(message);
            let address = remote
                .hosting
                .as_ref()
                .and_then(|hosting| hosting.tailnet.as_ref()?.address.as_deref())
                .and_then(|address| TailnetAddress::parse(address).ok())
                .map(|address| address.to_url());
            if remote.tailnet.as_ref().map(|shown| &shown.address) != address.as_ref() {
                remote.tailnet = address.and_then(|address| {
                    let qr = Rc::new(Qr::new(&address)?);
                    Some(Tailnet { address, qr })
                });
            }
        }
        Some("notify") => remote.notify = wire::parse_notify_status(message),
        Some("notify_tested") => {
            let tested = wire::parse_notify_tested(message);
            remote.notify_test = tested.map(|(channel, outcome)| (channel, Some(outcome)));
        }
        Some("devices") => {
            remote.devices = wire::parse_devices(message);
            remote.devices_error = None;
        }
        Some("pairing") if asked => {
            remote.pairing_id = None;
            let link = message["link"].as_str().unwrap_or_default().to_string();
            remote.pairing = Some(match Qr::new(&link) {
                Some(qr) => Ok(Pairing {
                    link,
                    qr: Rc::new(qr),
                }),
                None => Err("The pairing link is too long for a QR code.".into()),
            });
        }
        Some("error") if asked => {
            remote.pairing_id = None;
            remote.pairing = Some(Err(message["message"]
                .as_str()
                .unwrap_or("this machine's server could not make a code")
                .to_string()));
        }
        // What it refused of its host has neither a session nor an id.
        Some("error") if message.get("session").is_none() && id.is_none() => {
            remote.devices_error = message["message"].as_str().map(str::to_string);
        }
        _ => return false,
    }
    cx.refresh_windows();
    true
}

/// Ask this machine's server for a pairing code for the address others
/// reach this machine by and the port it listens on. Only while listening.
pub fn new_pairing(cx: &mut App) {
    if !cx.has_global::<Remote>() {
        return;
    }
    let remote = cx.global_mut::<Remote>();
    if remote.listening().is_none() {
        return;
    }
    remote.pairings += 1;
    let id = format!("pair-{}", remote.pairings);
    let message = wire::pair(&id, &remote.setting.reach);
    remote.pairing_id = Some(id);
    remote.pairing = None;
    if let Err(error) = machines::tell_this_machine(&message, cx) {
        let remote = cx.global_mut::<Remote>();
        remote.pairing_id = None;
        remote.pairing = Some(Err(error));
    }
    cx.refresh_windows();
}

/// Confirm (`confirmed`) or deny the device with public key `key` asking to
/// pair: the server admits or refuses it, and every app on this machine
/// hears the `hosting` that follows.
pub fn decide(key: &str, confirmed: bool, cx: &mut App) {
    if !cx.has_global::<Remote>() {
        return;
    }
    let message = if confirmed {
        wire::confirm(key)
    } else {
        wire::deny(key)
    };
    if let Err(error) = machines::tell_this_machine(&message, cx) {
        cx.global_mut::<Remote>().devices_error = Some(error);
    }
    cx.refresh_windows();
}

/// Remove the device with public key `key`: the server closes its
/// connections and refuses its next one. What it already started (a run,
/// a shell command) keeps going until it ends or is stopped here.
pub fn revoke(key: &str, cx: &mut App) {
    if !cx.has_global::<Remote>() {
        return;
    }
    if let Err(error) = machines::tell_this_machine(&wire::revoke(key), cx) {
        cx.global_mut::<Remote>().devices_error = Some(error);
    }
    cx.refresh_windows();
}
