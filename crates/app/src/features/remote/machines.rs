//! The machines this computer reaches. Each one is added from the pairing
//! link its host shows (Configuration → Remote access → Machines): this
//! computer pairs with it under the name the person gives, showing the code
//! that host's owner confirms it by, pins its key and
//! saves it in `<remote>/machines.json` (`gentle_core::remote_machines`),
//! next to `identity.key`, the key this computer is known by as a host and
//! as a device alike. Or it is added by its SSH or tailnet address, when it
//! runs `gentle-shell-server`: this computer's `ssh` reaches it
//! (`pi_rpc::remote::ssh`), or a TCP connection over Tailscale
//! (`pi_rpc::remote::tailnet`), and sessions can be started there too
//! ([`open_session`]). While the app is open each machine is kept
//! connected: a connection that drops, fails or is refused is tried again
//! every [`RETRY`].
//!
//! One machine may be the host (Make host, [`make_host`]): its server keeps
//! the machine list every computer shares. This computer remembers which
//! one (`<remote>/machines-host`), reads the list from it whenever it
//! connects and sends it each change made here; `machines.json` stays as
//! the copy read at start and used while the host is unreachable. The
//! host's list as last heard (`<remote>/machines-shared.json`) tells what
//! changed here since: a list from the host is merged with those changes
//! (`remote_machines::merge_shared`), never taken over them, and the
//! host is sent the result when it differs, so an add or a removal made
//! while the host was unreachable reaches it once it is back. A computer
//! that knows no host takes the one whose `hello` says it is, its own
//! machines joining the host's.
//!
//! A connected machine lists its sessions, and a tab follows one through
//! the machine's connection ([`follow`]): what the host sends for a session
//! goes to the tabs following it. When the connection drops they show they
//! are reconnecting, and once it is back they attach again and get a fresh
//! snapshot.

use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasher as _, RandomState};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};
use std::time::Duration;

use gentle_core::remote_machines::{self, HostOffer, Machine as Saved, NewMachine, ServerAddress};
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::notification::Notification;
use gpui_kit::*;
use pi_rpc::Incoming;
use pi_rpc::remote::relay::{
    self as wire, BOT_ASSIGNMENT_LIMIT, BotAssignment, BotDailyActivation, BotDefinition, BotReply,
    BotSpec, DeviceMessage, MachineClock, MachineList, SessionInfo,
};
use pi_rpc::remote::{Connection, Execs, Identity, PairingLink, RemoteSession, plain};
use serde_json::{Value, json};

use super::{Remote, Runner, SessionRef, TerminalInfo};
use crate::shared::language;

/// The machine list, in the host's directory.
const FILE: &str = "machines.json";

/// The key of the machine that is the host, beside the list.
const HOST_FILE: &str = "machines-host";

/// The host's machine list as this computer last heard it, beside the list.
const SHARED_FILE: &str = "machines-shared.json";

/// How long a machine waits before it is tried again.
const RETRY: Duration = Duration::from_secs(5);

/// How long reconnect waits for a fresh session list before using the last one.
const REATTACH_LIST_WAIT: Duration = Duration::from_secs(3);

const BAD_LINK: &str = "That isn't a pairing link. Copy the whole link the other machine \
                        shows, starting with gentle-shell://pair.";
const BAD_CODE: &str = "The pairing code is wrong, expired or already used. Create a new \
                        code on the other machine and paste its link.";
const NO_DIR: &str = "This system has no data folder for the machine list.";
const GONE: &str = "This machine is no longer in the list of machines.";
const OPEN: &str = "This session is already open in a tab.";

/// What a machine's folder holds, from `browse`: its absolute path (`/`
/// between parts) and entries; why not, otherwise.
pub type Browsed = Result<(String, Vec<pi_rpc::remote::relay::FolderEntry>), String>;

/// How a machine's connection stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    Connecting,
    Connected,
    /// Why it can't be reached; it is tried again.
    Unreachable(String),
    /// Why it, or this computer, refused the connection; it is tried again.
    Refused(String),
}

/// A machine this computer reaches.
pub struct Machine {
    pub saved: Saved,
    pub state: State,
    /// Its sessions as it last listed them. They stay while it is
    /// unreachable, as last seen then.
    pub sessions: Vec<SessionInfo>,
    /// Session ids hidden during the close-with-undo window, with their
    /// last listed hibernation flag. They never appear in the visible list.
    closed: Vec<(String, bool)>,
    /// Its server said in its `hello` that a `close` with `undo` keeps the
    /// agent running that long; one that didn't stops it at once.
    close_undo: bool,
    terminal_sessions: bool,
    /// Present only on a connection whose hello offers this owner setting.
    pub(crate) idle_timeout: Option<IdleTimeout>,
    pub(crate) bots: BotInventory,
    assignments_supported: bool,
    assignments: HashMap<String, AssignmentInbox>,
    runs_supported: bool,
    assignment_runs: HashMap<String, HashMap<String, AssignmentRun>>,
    activations_supported: bool,
    delete_supported: bool,
    daily: HashMap<String, BotDaily>,
    /// Counts the session lists it sent, so a view can tell its sessions
    /// changed since it last read what bots do.
    sessions_listed: u64,
    /// Live shells reported by the relay since the machine attached.
    pub(crate) terminals: Option<Vec<TerminalInfo>>,
    /// Why its terminals couldn't be listed the last time, until a listing works.
    pub(crate) terminals_error: Option<String>,
    /// Orders inventory requests made on the same follower connection.
    terminal_refresh: u64,
    /// When its shells' folders were last asked for, and whether one wrote
    /// since ([`follow_shell_folders`]).
    shell_folders: ShellFolders,
    /// The system its server runs on, as its `hello` said.
    os: Option<String>,
    /// Its server said in its `hello` that it runs `exec` for the machine's
    /// owner: its tabs' git runs there ([`session_folder`]).
    exec: bool,
    /// Its server said in its `hello` that it reads its Engram for the
    /// machine's owner: its tabs' Memory reads there ([`engram_folder`]).
    engram: bool,
    /// Its server said in its `hello` that it lists and reads its files for
    /// the machine's owner: its tabs' Files show them there, read-only
    /// ([`files_folder`]).
    files: bool,
    /// Its server said in its `hello` that it signs in to providers there
    /// for the machine's owner, with its own helper and `auth.json`: its
    /// tabs' Sign in acts there ([`login_target`]).
    login: bool,
    /// Runs programs there through its connection, off the UI thread.
    runner: Runner,
    /// When its connection was lost (Unix ms), while it is; `None` while
    /// connected, or before it ever was.
    pub last_seen: Option<u64>,
    /// It listed its sessions since it connected: a tab can tell whether
    /// the session it had is still there.
    listed: bool,
    /// The id of the `open` sent and not answered yet.
    opening: Option<String>,
    /// The `browse` requests sent and not answered yet, by id.
    browsing: HashMap<String, async_channel::Sender<Browsed>>,
    /// The `open` requests a local tab sent and not answered yet, by id:
    /// the session started, or why not.
    starting: HashMap<String, async_channel::Sender<Result<String, String>>>,
    /// Why the last session it was asked to start didn't.
    pub open_error: Option<String>,
    connection: Option<Arc<Connection>>,
    /// The tabs following its sessions.
    followers: Vec<Follower>,
    /// Connects, reads and reconnects; dropping it closes the connection.
    _follow: Task<()>,
}

pub(super) struct Machines {
    /// `<app data dir>/remote`; `None` when the system has no data dir.
    dir: Option<PathBuf>,
    pub(super) list: Vec<Machine>,
    /// Why the list could not be read or saved.
    pub(super) error: Option<String>,
    pub(super) adding: bool,
    pub(super) add_error: Option<String>,
    /// What the last add that worked did, said in words.
    pub(super) added: Option<String>,
    /// Counts adds that worked, so the form can clear its field once.
    pub(super) adds: u64,
    /// The code this computer shows while the machine being added from a
    /// link waits for its owner to confirm it.
    pub(super) confirming: Option<String>,
    /// This computer's key, read on first use.
    identity: Option<Identity>,
    /// The key of the machine that keeps the shared list, once one was
    /// made host.
    pub(super) host: Option<String>,
    /// The Make host sent and not answered yet.
    making: Option<Making>,
    /// Numbers `open` requests.
    opens: u64,
    _adding: Task<()>,
}

/// A machine asked to be the host, and the previous host (its name and
/// connection) to step down to it, at its address when it has one.
struct Making {
    name: String,
    fingerprint: String,
    id: String,
    previous: Option<(String, Arc<Connection>)>,
    at: Option<String>,
}

impl Machines {
    /// Read the saved machines and start connecting to each, after this
    /// machine when `this_machine` (its own server; not in tests).
    pub(super) fn load(dir: Option<PathBuf>, this_machine: bool, cx: &mut App) -> Self {
        let mut machines = Self {
            dir,
            list: Vec::new(),
            error: None,
            adding: false,
            add_error: None,
            added: None,
            adds: 0,
            confirming: None,
            identity: None,
            host: None,
            making: None,
            opens: 0,
            _adding: Task::ready(()),
        };
        machines.host = machines
            .dir
            .as_deref()
            .and_then(|dir| std::fs::read_to_string(dir.join(HOST_FILE)).ok())
            .map(|host| host.trim().to_string())
            .filter(|host| !host.is_empty());
        let saved = match machines.dir.as_deref().map(|dir| read(dir, FILE)) {
            None => Vec::new(),
            Some(Ok(saved)) => saved,
            Some(Err(error)) => {
                machines.error = Some(error);
                Vec::new()
            }
        };
        let identity = if saved.is_empty() {
            None
        } else {
            match machines.identity() {
                Ok(identity) => Some(identity),
                Err(error) => {
                    machines.error = Some(error);
                    None
                }
            }
        };
        // This machine first, always: its server runs the local tabs.
        if this_machine {
            machines
                .list
                .push(Machine::follow(Saved::this_machine(), None, None, cx));
        }
        if let Some(identity) = identity {
            machines.list.extend(
                saved
                    .into_iter()
                    .map(|saved| Machine::follow(saved, Some(identity.clone()), None, cx)),
            );
        }
        machines
    }

    fn identity(&mut self) -> Result<Identity, String> {
        if let Some(identity) = &self.identity {
            return Ok(identity.clone());
        }
        let dir = self.dir.as_deref().ok_or(NO_DIR)?;
        let identity = Identity::load_or_create(dir).map_err(|err| format!("{err:#}"))?;
        self.identity = Some(identity.clone());
        Ok(identity)
    }

    /// Read the saved list, `edit` it and save it; the list saved.
    fn change(&self, edit: impl FnOnce(&mut Vec<Saved>)) -> Result<Vec<Saved>, String> {
        let dir = self.dir.as_deref().ok_or(NO_DIR)?;
        let mut list = read(dir, FILE)?;
        edit(&mut list);
        write(dir, FILE, &list)?;
        Ok(list)
    }

    /// Remember `host` as the machine that keeps the list, or none: then the
    /// host's list heard last goes too, so a host taken later gets all of
    /// this computer's machines.
    fn set_host(&mut self, host: Option<String>) {
        if self.host == host {
            return;
        }
        if let Some(dir) = self.dir.as_deref() {
            let removed = |file: &str| {
                let path = dir.join(file);
                std::fs::remove_file(&path)
                    .or_else(|error| match error.kind() {
                        std::io::ErrorKind::NotFound => Ok(()),
                        _ => Err(error),
                    })
                    .map_err(|error| format!("Couldn't save {}: {error}", path.display()))
            };
            let saved = match &host {
                Some(host) => {
                    let path = dir.join(HOST_FILE);
                    std::fs::create_dir_all(dir)
                        .and_then(|()| std::fs::write(&path, host))
                        .map_err(|error| format!("Couldn't save {}: {error}", path.display()))
                }
                None => removed(HOST_FILE).and_then(|()| removed(SHARED_FILE)),
            };
            if let Err(error) = saved {
                self.error = Some(error);
            }
        }
        self.host = host;
    }

    /// The connection to the host, while it is up.
    fn host_connection(&self) -> Option<Arc<Connection>> {
        let host = self.host.as_deref()?;
        self.list
            .iter()
            .find(|machine| machine.saved.fingerprint == host)?
            .connection
            .clone()
    }
}

#[derive(Default)]
pub(crate) struct BotInventory {
    pub(crate) supported: bool,
    pub(crate) listed: Option<Vec<BotDefinition>>,
    pub(crate) list_failed: bool,
    listing: Option<String>,
    /// The request and the bot of a deletion waiting for its answer.
    deleting: Option<(String, String)>,
    /// Why the server refused the last deletion, until it is shown.
    pub(crate) delete_refused: Option<String>,
    creating: Option<(
        String,
        async_channel::Sender<Result<String, BotCreateError>>,
    )>,
}

pub(crate) struct AssignmentInbox {
    pub(crate) history: AssignmentHistory,
    pub(crate) records: Vec<BotAssignment>,
    pub(crate) attempt: Option<AssignmentAttempt>,
    pub(crate) rejected: Option<String>,
}

impl Default for AssignmentInbox {
    fn default() -> Self {
        Self {
            history: AssignmentHistory::Unread,
            records: Vec::new(),
            attempt: None,
            rejected: None,
        }
    }
}

impl AssignmentInbox {
    fn reset_connection(&mut self) {
        self.history = AssignmentHistory::Unread;
        self.records.clear();
        if let Some(attempt) = &mut self.attempt {
            attempt.request = None;
        }
    }

    fn expire(&mut self, id: &str) -> bool {
        if matches!(&self.history, AssignmentHistory::Loading(request) if request == id) {
            self.history = AssignmentHistory::Failed;
        } else if let Some(attempt) = &mut self.attempt
            && attempt.request.as_deref() == Some(id)
        {
            attempt.request = None;
        } else {
            return false;
        }
        true
    }

    fn refused(&mut self) {
        let Some(attempt) = &mut self.attempt else {
            return;
        };
        if attempt.retry {
            // A refusal of the retry can't disprove an earlier save.
            attempt.request = None;
        } else {
            self.rejected = self.attempt.take().map(|attempt| attempt.text);
        }
    }

    fn listed(&mut self, records: Vec<BotAssignment>) {
        if self
            .attempt
            .as_ref()
            .is_some_and(|attempt| records.iter().any(|record| attempt.matches(record)))
        {
            self.attempt = None;
        }
        self.records = records;
        self.history = AssignmentHistory::Ready;
    }
}

#[derive(Default)]
pub(crate) enum AssignmentHistory {
    #[default]
    Unread,
    Loading(String),
    Ready,
    Failed,
}

pub(crate) struct AssignmentAttempt {
    submission_id: String,
    pub(crate) text: String,
    request: Option<String>,
    retry: bool,
}

impl AssignmentAttempt {
    pub(crate) fn is_pending(&self) -> bool {
        self.request.is_some()
    }

    /// The id the server keeps the submission under: the assignment it
    /// queues carries it.
    pub(crate) fn submission_id(&self) -> &str {
        &self.submission_id
    }

    fn matches(&self, assignment: &BotAssignment) -> bool {
        self.submission_id == assignment.submission_id && self.text == assignment.text
    }
}

pub(crate) enum AssignmentRun {
    Pending(String),
    Confirmed(AssignmentRunStatus),
    Unconfirmed(Option<String>),
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AssignmentRunStatus {
    pub(crate) state: AssignmentDelivery,
    session_id: Option<String>,
    pub(crate) session_available: bool,
    pub(crate) reason: Option<String>,
    pub(crate) unavailable_reason: Option<String>,
}

impl AssignmentRunStatus {
    /// Whether a start may launch it: still queued, or its start failed
    /// before a session was reserved (the server then tries again).
    pub(crate) fn startable(&self) -> bool {
        match self.state {
            AssignmentDelivery::Queued => true,
            AssignmentDelivery::NotDelivered => self.session_id.is_none(),
            AssignmentDelivery::Delivered | AssignmentDelivery::Unconfirmed => false,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum AssignmentDelivery {
    Queued,
    NotDelivered,
    Unconfirmed,
    Delivered,
}

/// A bot's daily rule as its server last confirmed it, and the one request
/// (read or change) waiting for an answer.
#[derive(Default)]
pub(crate) struct BotDaily {
    /// `Some(None)`: the server has no rule for the bot.
    pub(crate) rule: Option<Option<BotDailyActivation>>,
    request: Option<String>,
    pub(crate) refused: Option<String>,
    /// The machine's clock as its last read reported it; `None` from a
    /// server that takes no time or days.
    pub(crate) clock: Option<MachineClock>,
}

impl BotDaily {
    pub(crate) fn is_pending(&self) -> bool {
        self.request.is_some()
    }
}

pub(crate) enum BotCreateError {
    Unavailable,
    Busy,
    NotSent,
    Rejected(String),
    Unconfirmed,
}

impl Machine {
    pub(crate) fn bots_online(&self) -> bool {
        self.bots.supported && self.state == State::Connected && self.connection.is_some()
    }

    pub(crate) fn assignments_online(&self) -> bool {
        self.bots_online() && self.assignments_supported
    }

    pub(crate) fn assignments(&self, bot: &str) -> Option<&AssignmentInbox> {
        self.assignments.get(bot)
    }

    /// How many session lists it sent since this app started.
    pub(crate) fn sessions_listed(&self) -> u64 {
        self.sessions_listed
    }

    pub(crate) fn assignment_runs_online(&self) -> bool {
        self.assignments_online() && self.runs_supported
    }

    pub(crate) fn assignment_run(&self, bot: &str, assignment: &str) -> Option<&AssignmentRun> {
        self.assignment_runs.get(bot)?.get(assignment)
    }

    pub(crate) fn assignment_session(&self, bot: &str, assignment: &str) -> Option<SessionRef> {
        if !self.assignment_runs_online() {
            return None;
        }
        let AssignmentRun::Confirmed(status) = self.assignment_run(bot, assignment)? else {
            return None;
        };
        let session = status
            .session_id
            .as_ref()
            .filter(|_| status.session_available)?;
        let title = self
            .sessions
            .iter()
            .find(|row| row.id == *session)
            .map(|row| &row.title)
            .or_else(|| {
                self.bots
                    .listed
                    .as_ref()?
                    .iter()
                    .find(|row| row.id == bot)
                    .map(|row| &row.spec.name)
            });
        Some(SessionRef {
            machine: self.saved.fingerprint.clone(),
            machine_name: self.saved.name.clone(),
            session: session.clone(),
            title: title.unwrap_or(session).clone(),
        })
    }

    /// What the live session of an assignment's run does now, as this
    /// machine's sessions list says.
    pub(crate) fn assignment_activity(
        &self,
        bot: &str,
        assignment: &str,
    ) -> Option<wire::Activity> {
        let session = self.assignment_session(bot, assignment)?.session;
        self.sessions.iter().find(|row| row.id == session)?.activity
    }

    pub(crate) fn daily_online(&self) -> bool {
        self.bots_online() && self.activations_supported
    }

    /// Whether its server can delete a bot: the owner's connection says so.
    pub(crate) fn delete_online(&self) -> bool {
        self.bots_online() && self.delete_supported
    }

    pub(crate) fn bot_daily(&self, bot: &str) -> Option<&BotDaily> {
        self.daily.get(bot)
    }

    fn reset_assignment_connection(&mut self) {
        self.assignment_runs.clear();
        self.daily.clear();
        for state in self.assignments.values_mut() {
            state.reset_connection();
        }
    }

    pub(crate) fn supports_terminals(&self) -> bool {
        self.state == State::Connected && self.terminal_sessions
    }

    /// Whether its row offers Make host.
    pub fn host_offer(&self) -> HostOffer {
        remote_machines::host_offer(&self.saved, self.os.as_deref())
    }

    /// How its session `info` reads now: what it does, or, while this
    /// machine is unreachable, what it did when last seen.
    pub fn status(&self, info: &SessionInfo) -> Option<remote_machines::SessionStatus> {
        use pi_rpc::remote::relay::Activity as Wire;
        use remote_machines::Activity;
        let activity = info.activity.map(|activity| match activity {
            Wire::Working => Activity::Working,
            Wire::Idle => Activity::Idle,
            Wire::Waiting => Activity::Waiting,
            Wire::Error => Activity::Error,
        });
        remote_machines::session_status(
            activity,
            info.since,
            info.error.as_deref(),
            info.restored,
            info.hibernated,
            self.last_seen,
            crate::features::usage::now_ms().max(0) as u64,
            crate::features::usage::local_offset_secs(),
        )
    }

    /// Keep `saved` connected, starting with `connection` when there is one
    /// (and its server's `hello`). `identity` is this computer's key, for a
    /// paired host.
    fn follow(
        saved: Saved,
        identity: Option<Identity>,
        connection: Option<(Connection, Value)>,
        cx: &mut App,
    ) -> Self {
        let state = if connection.is_some() {
            State::Connected
        } else {
            State::Connecting
        };
        let target = saved.clone();
        let follow = cx.spawn(async move |cx| {
            let mut next = connection;
            loop {
                let connected = match next.take() {
                    Some(connection) => Ok(connection),
                    None => {
                        let (target, identity) = (target.clone(), identity.clone());
                        on_own_thread(move || reach(&target, identity.as_ref())).await
                    }
                };
                let state = match connected {
                    Ok((connection, hello)) => {
                        let connection = Arc::new(connection);
                        let incoming = connection.incoming();
                        let source = Arc::downgrade(&connection);
                        let execs =
                            cx.update(|cx| attached(&target.fingerprint, connection, &hello, cx));
                        serve(&target.fingerprint, &source, incoming, &execs, cx).await
                    }
                    Err(error) => failure(&error, &target, false),
                };
                cx.update(|cx| set_state(&target.fingerprint, state, cx));
                cx.background_executor().timer(RETRY).await;
            }
        });
        let runner = Runner::new(&saved.fingerprint, &saved.name);
        Self {
            saved,
            state,
            sessions: Vec::new(),
            closed: Vec::new(),
            close_undo: false,
            terminal_sessions: false,
            idle_timeout: None,
            bots: BotInventory::default(),
            assignments_supported: false,
            assignments: HashMap::new(),
            runs_supported: false,
            assignment_runs: HashMap::new(),
            activations_supported: false,
            delete_supported: false,
            daily: HashMap::new(),
            sessions_listed: 0,
            terminals: None,
            terminals_error: None,
            terminal_refresh: 0,
            shell_folders: ShellFolders::default(),
            os: None,
            exec: false,
            engram: false,
            files: false,
            login: false,
            runner,
            last_seen: None,
            listed: false,
            opening: None,
            browsing: HashMap::new(),
            starting: HashMap::new(),
            open_error: None,
            connection: None,
            followers: Vec::new(),
            _follow: follow,
        }
    }

    /// Take `sessions` as its list: the closed ones apart, never shown.
    fn list(&mut self, sessions: Vec<SessionInfo>) {
        let (closed, shown) = sessions
            .into_iter()
            .partition::<Vec<_>, _>(|session| session.closed);
        self.sessions = shown;
        self.closed = closed
            .into_iter()
            .map(|session| (session.id, session.hibernated))
            .collect();
        if !self.listed {
            self.reattach_waiting();
        }
        self.listed = true;
        self.sessions_listed += 1;
    }

    /// Reattach only followers waiting for the list. A sleeping session
    /// must stay deferred even when attaching would undo a pending close.
    fn reattach_waiting(&mut self) {
        let Some(connection) = &self.connection else {
            return;
        };
        for follower in &mut self.followers {
            if follower.attachment != Attachment::AwaitingList {
                continue;
            }
            let Some(session) = follower.session.upgrade().filter(|s| s.following()) else {
                continue;
            };
            if listed_asleep(&self.sessions, &self.closed, session.session()) {
                follower.attachment = Attachment::Deferred;
            } else {
                session.attach(connection.clone());
                follower.attachment = Attachment::Sent;
            }
        }
    }

    /// The tabs following its sessions, while they do.
    fn followers(&mut self) -> Vec<Arc<RemoteSession>> {
        self.followers
            .retain(|follower| follower.session.upgrade().is_some_and(|f| f.following()));
        self.followers
            .iter()
            .filter_map(|follower| follower.session.upgrade())
            .collect()
    }
}

/// Whether this session's server last listed it asleep.
fn listed_asleep(sessions: &[SessionInfo], closed: &[(String, bool)], session: &str) -> bool {
    sessions
        .iter()
        .any(|listed| listed.id == session && listed.hibernated)
        || closed.iter().any(|(id, asleep)| id == session && *asleep)
}

struct Follower {
    session: Weak<RemoteSession>,
    attachment: Attachment,
}

#[derive(PartialEq, Eq)]
enum Attachment {
    Sent,
    AwaitingList,
    /// Don't attach until shown, even if another client wakes the session first.
    Deferred,
}

/// The machine whose key is `fingerprint`.
fn machine<'a>(fingerprint: &str, cx: &'a mut App) -> Option<&'a mut Machine> {
    if !cx.has_global::<Remote>() {
        return None;
    }
    let machines = &mut cx.global_mut::<Remote>().machines;
    machines
        .list
        .iter_mut()
        .find(|machine| machine.saved.fingerprint == fingerprint)
}

/// Whether another machine's server opens terminals for this computer, as
/// its `hello` says: over SSH, the tailnet or paired alike (it refuses a
/// client that may not run programs there). This machine's own terminals
/// are this computer's, not its server's.
fn terminal_capability(saved: &Saved, hello: &Value) -> bool {
    !saved.is_this_machine() && plain::supports_terminal_sessions(hello)
}

/// This connection's last confirmed timeout and any request still waiting for a reply.
#[derive(Default)]
pub(crate) struct IdleTimeout {
    pub seconds: Option<u64>,
    pub error: Option<String>,
    pending: Option<String>,
}

impl IdleTimeout {
    pub(crate) fn reading_or_saving(&self) -> bool {
        self.pending.is_some()
    }
}

fn request_idle_timeout(fingerprint: &str, seconds: Option<u64>, cx: &mut App) {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    const REPLY_WAIT: Duration = Duration::from_secs(10);

    let Some(machine) = machine(fingerprint, cx) else {
        return;
    };
    let (Some(setting), Some(connection)) = (&mut machine.idle_timeout, &machine.connection) else {
        return;
    };
    // The cached value may have changed on the server through another owner connection.
    if setting.pending.is_some() {
        return;
    }
    let id = format!("idle-timeout-{}", NEXT.fetch_add(1, Ordering::Relaxed));
    setting.error = None;
    if let Err(error) = connection.send(&wire::idle_timeout(&id, seconds)) {
        setting.error = Some(format!("{error:#}"));
        return;
    }
    setting.pending = Some(id.clone());

    let fingerprint = fingerprint.to_owned();
    let deadline = cx.background_executor().timer(REPLY_WAIT);
    cx.spawn(async move |cx| {
        deadline.await;
        cx.update(|cx| {
            let error = language::text(cx, "settings.remote.idle_timeout.no_reply");
            let Some(setting) = self::machine(&fingerprint, cx)
                .and_then(|machine| machine.idle_timeout.as_mut())
                .filter(|setting| setting.pending.as_deref() == Some(id.as_str()))
            else {
                return;
            };
            // Only the matching request expires. The value is already the
            // last confirmed one, and clearing the id also ignores late replies.
            setting.pending = None;
            setting.error = Some(error);
            cx.refresh_windows();
        });
    })
    .detach();
}

pub(crate) fn refresh_idle_timeouts(cx: &mut App) {
    if let Some(remote) = cx.try_global::<Remote>() {
        let owners: Vec<_> = remote
            .machines
            .list
            .iter()
            .filter(|machine| machine.idle_timeout.is_some())
            .map(|machine| machine.saved.fingerprint.clone())
            .collect();
        for fingerprint in owners {
            request_idle_timeout(&fingerprint, None, cx);
        }
    }
}

pub(crate) fn set_idle_timeout(fingerprint: &str, seconds: u64, cx: &mut App) {
    request_idle_timeout(fingerprint, Some(seconds), cx);
    cx.refresh_windows();
}

fn receive_idle_timeout(fingerprint: &str, message: &Value, cx: &mut App) -> bool {
    let unavailable = language::text(cx, "settings.remote.idle_timeout.unavailable");
    let Some(setting) = machine(fingerprint, cx).and_then(|machine| machine.idle_timeout.as_mut())
    else {
        return false;
    };
    if setting.pending.is_none() || setting.pending.as_deref() != message["id"].as_str() {
        return false;
    }
    setting.pending = None;
    match (message["type"].as_str(), message["seconds"].as_u64()) {
        (Some("idle_timeout"), Some(seconds)) => setting.seconds = Some(seconds),
        _ => {
            setting.error = Some(
                message["message"]
                    .as_str()
                    .map_or(unavailable, str::to_string),
            );
        }
    }
    cx.refresh_windows();
    true
}

/// Bot request ids are independent of session requests and never reused
/// across machines or connections in this app process.
fn bot_request_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    format!("bot-{}", NEXT.fetch_add(1, Ordering::Relaxed))
}

pub(crate) fn refresh_bots(fingerprint: &str, cx: &mut App) {
    let Some(machine) = machine(fingerprint, cx) else {
        return;
    };
    if !machine.bots_online() || machine.bots.listing.is_some() {
        return;
    }
    let id = bot_request_id();
    let sent = machine
        .connection
        .as_ref()
        .unwrap()
        .send(&wire::bot_list(&id))
        .is_ok();
    machine.bots.list_failed = !sent;
    machine.bots.listing = sent.then_some(id);
    cx.refresh_windows();
}

pub(crate) fn create_bot(
    fingerprint: &str,
    spec: &BotSpec,
    cx: &mut App,
) -> Result<async_channel::Receiver<Result<String, BotCreateError>>, BotCreateError> {
    use BotCreateError::*;
    let machine = machine(fingerprint, cx).ok_or(Unavailable)?;
    if !machine.bots_online() || machine.bots.listed.is_none() {
        return Err(Unavailable);
    }
    if machine.bots.creating.is_some() {
        return Err(Busy);
    }
    let id = bot_request_id();
    let (answer, replies) = async_channel::bounded(1);
    machine
        .connection
        .as_ref()
        .unwrap()
        .send(&wire::bot_create(&id, spec))
        .map_err(|_| NotSent)?;
    machine.bots.creating = Some((id, answer));
    Ok(replies)
}

/// Ask the server to delete `bot`, which the owner confirmed. Its answer
/// drops the bot from the list; a refusal is kept for [`take_bot_delete_refusal`].
pub(crate) fn request_bot_delete(
    fingerprint: &str,
    bot: &str,
    cx: &mut App,
) -> Result<(), &'static str> {
    let machine = machine(fingerprint, cx)
        .filter(|m| {
            m.delete_online()
                && m.bots
                    .listed
                    .as_ref()
                    .is_some_and(|bots| bots.iter().any(|b| b.id == bot))
        })
        .ok_or("bots.delete.failed")?;
    if machine.bots.deleting.is_some() {
        return Err("bots.delete.in_progress");
    }
    let id = bot_request_id();
    let request = json!({"type": "bot_delete", "id": id, "botId": bot});
    DeviceMessage::parse(&request).map_err(|_| "bots.delete.failed")?;
    machine
        .connection
        .as_ref()
        .unwrap()
        .send(&request)
        .map_err(|_| "bots.not_sent")?;
    machine.bots.deleting = Some((id, bot.to_owned()));
    Ok(())
}

/// Keep `why` (a catalog key) as the reason a deletion did not go out, so the
/// sidebar shows it as it shows a server's refusal.
pub(crate) fn refuse_bot_delete(fingerprint: &str, why: &'static str, cx: &mut App) {
    let why = language::text(cx, why);
    if let Some(machine) = machine(fingerprint, cx) {
        machine.bots.delete_refused = Some(why);
    }
    cx.refresh_windows();
}

/// The reason a server refused a deletion, once.
pub(crate) fn take_bot_delete_refusal(cx: &mut App) -> Option<String> {
    if !cx.has_global::<Remote>() {
        return None;
    }
    (cx.global_mut::<Remote>().machines.list.iter_mut()).find_map(|m| m.bots.delete_refused.take())
}

fn receive_bot_deleted(fingerprint: &str, message: &Value, cx: &mut App) -> bool {
    let Some(machine) = machine(fingerprint, cx) else {
        return false;
    };
    let Some((request, bot)) = machine.bots.deleting.clone() else {
        return false;
    };
    if message["id"].as_str() != Some(request.as_str()) {
        return false;
    }
    let deleted =
        message["type"] == "bot_deleted" && message["botId"].as_str() == Some(bot.as_str());
    if deleted {
        if let Some(list) = machine.bots.listed.as_mut() {
            list.retain(|b| b.id != bot);
        }
        machine.assignments.remove(&bot);
        machine.assignment_runs.remove(&bot);
        machine.daily.remove(&bot);
        // The list as the server has it now, in case another client changed it.
        machine.bots.listing = None;
        refresh_bots(fingerprint, cx);
    } else {
        // An error without a reason, or the answer for another bot, ends this
        // deletion as unconfirmed: waiting for a better answer would block it for good.
        let why = match message["message"].as_str() {
            Some(why) if message["type"] == "error" => why.to_owned(),
            _ => language::text(cx, "bots.delete.unconfirmed"),
        };
        if let Some(machine) = self::machine(fingerprint, cx) {
            machine.bots.delete_refused = Some(why);
        }
    }
    if let Some(machine) = self::machine(fingerprint, cx) {
        machine.bots.deleting = None;
    }
    cx.refresh_windows();
    true
}

fn receive_bot_reply(fingerprint: &str, message: &Value, cx: &mut App) -> bool {
    let Some(machine) = machine(fingerprint, cx) else {
        return false;
    };
    let bots = &mut machine.bots;
    if let Some(reply) = bots
        .listing
        .as_deref()
        .and_then(|id| wire::parse_bot_reply(message, id))
    {
        match reply {
            Ok(BotReply::List(list)) => bots.listed = Some(list),
            Ok(BotReply::Created(_)) => return false,
            Err(_) => bots.list_failed = true,
        }
        bots.listing = None;
    } else if let Some(reply) = bots
        .creating
        .as_ref()
        .and_then(|(id, _)| wire::parse_bot_reply(message, id))
    {
        if matches!(reply, Ok(BotReply::List(_))) {
            return false;
        }
        let (_, answer) = bots.creating.take().unwrap();
        let outcome = match reply {
            Ok(BotReply::Created(bot)) => {
                let id = bot.id.clone();
                let list = bots.listed.get_or_insert_with(Vec::new);
                if let Some(existing) = list.iter_mut().find(|existing| existing.id == id) {
                    *existing = bot;
                } else {
                    list.push(bot);
                }
                // A response to an earlier inventory read cannot replace the
                // result of the create. Ask for the authoritative list again.
                bots.listing = None;
                refresh_bots(fingerprint, cx);
                Ok(id)
            }
            Err(why) if message["type"] == "error" && message["message"].is_string() => {
                Err(BotCreateError::Rejected(why))
            }
            _ => Err(BotCreateError::Unconfirmed),
        };
        let _ = answer.try_send(outcome);
    } else {
        return false;
    }
    cx.refresh_windows();
    true
}

fn assignment_machine<'a>(
    fingerprint: &str,
    bot: &str,
    cx: &'a mut App,
) -> Option<&'a mut Machine> {
    machine(fingerprint, cx).filter(|m| {
        m.assignments_online()
            && m.bots
                .listed
                .as_ref()
                .is_some_and(|bots| bots.iter().any(|b| b.id == bot))
    })
}

pub(crate) fn refresh_assignments(fingerprint: &str, bot: &str, cx: &mut App) {
    let Some(machine) = assignment_machine(fingerprint, bot, cx) else {
        return;
    };
    let state = machine.assignments.entry(bot.to_owned()).or_default();
    if let Some(id) = read_intake(machine.connection.as_ref().unwrap(), state, bot) {
        assignment_deadline(fingerprint, bot, id, cx);
    }
    cx.refresh_windows();
}

pub(crate) fn request_assignment_run(
    fingerprint: &str,
    bot: &str,
    assignment: &str,
    start: bool,
    cx: &mut App,
) {
    let Some(machine) = assignment_machine(fingerprint, bot, cx).filter(|m| {
        m.assignment_runs_online()
            && m.assignments(bot)
                .is_some_and(|inbox| inbox.records.iter().any(|row| row.id == assignment))
    }) else {
        return;
    };
    let runs = machine.assignment_runs.entry(bot.to_owned()).or_default();
    // Only an authoritative status that may launch enables Start. An explicit
    // status read may supersede a missing acknowledgement, never resend Start.
    if start
        && !matches!(runs.get(assignment), Some(AssignmentRun::Confirmed(status)) if status.startable())
    {
        return;
    }
    let kind = if start {
        "bot_assignment_start"
    } else {
        "bot_assignment_status"
    };
    let id = bot_request_id();
    let sent = machine
        .connection
        .as_ref()
        .unwrap()
        .send(&json!({
            "type": kind, "id": id, "botId": bot, "assignmentId": assignment,
        }))
        .is_ok();
    runs.insert(
        assignment.to_owned(),
        if sent {
            AssignmentRun::Pending(id)
        } else {
            AssignmentRun::Unconfirmed(None)
        },
    );
    cx.refresh_windows();
}

fn receive_assignment_run(fingerprint: &str, message: &Value, cx: &mut App) -> bool {
    let Some(id) = message["id"].as_str() else {
        return false;
    };
    let Some(machine) = machine(fingerprint, cx).filter(|m| m.assignment_runs_online()) else {
        return false;
    };
    for (bot, runs) in &mut machine.assignment_runs {
        for (assignment, run) in runs {
            if !matches!(run, AssignmentRun::Pending(request) if request == id) {
                continue;
            }
            *run = match message["type"].as_str() {
                Some("error") if message["message"].is_string() => {
                    AssignmentRun::Unconfirmed(message["message"].as_str().map(str::to_owned))
                }
                Some("bot_assignment_run")
                    if message["botId"].as_str() == Some(bot)
                        && message["assignmentId"].as_str() == Some(assignment) =>
                {
                    let Some(status) = run_status(message) else {
                        return false;
                    };
                    AssignmentRun::Confirmed(status)
                }
                _ => return false,
            };
            cx.refresh_windows();
            return true;
        }
    }
    false
}

/// A run as its server reports it, in a run answer or a list's summary;
/// `None` when it is malformed.
fn run_status(value: &Value) -> Option<AssignmentRunStatus> {
    let status = serde_json::from_value::<AssignmentRunStatus>(value.clone()).ok()?;
    let malformed = status
        .session_id
        .as_deref()
        .is_some_and(|id| !wire::saved_id(id))
        || (status.session_available && status.session_id.is_none())
        || match status.state {
            AssignmentDelivery::Queued => status.session_id.is_some(),
            AssignmentDelivery::Delivered | AssignmentDelivery::Unconfirmed => {
                status.session_id.is_none()
            }
            AssignmentDelivery::NotDelivered => false,
        };
    (!malformed).then_some(status)
}

/// Read the bot's daily rule (`set` is `None`), or change it: `Some(None)`
/// turns it off. The rule sent takes the work key read, or `daily` for a new
/// one, whatever `set` names: changing the text, time or days keeps the key,
/// so the server keeps that rule's schedule where it can.
pub(crate) fn request_bot_daily(
    fingerprint: &str,
    bot: &str,
    set: Option<Option<BotDailyActivation>>,
    cx: &mut App,
) -> Result<(), &'static str> {
    let machine = machine(fingerprint, cx)
        .filter(|m| {
            m.daily_online()
                && m.bots
                    .listed
                    .as_ref()
                    .is_some_and(|bots| bots.iter().any(|b| b.id == bot))
        })
        .ok_or("bots.daily.unavailable")?;
    let state = machine.daily.entry(bot.to_owned()).or_default();
    if state.is_pending() {
        return Ok(());
    }
    let id = bot_request_id();
    let request = match set {
        None => json!({"type": "bot_activation_daily_get", "id": id, "botId": bot}),
        Some(daily) => {
            let key = state.rule.as_ref().and_then(Option::as_ref);
            let daily = daily.map(|daily| BotDailyActivation {
                work_key: key.map_or("daily", |rule| rule.work_key.as_str()).into(),
                ..daily
            });
            json!({"type": "bot_activation_daily_set", "id": id, "botId": bot, "daily": daily})
        }
    };
    DeviceMessage::parse(&request).map_err(|_| "bots.assignments.invalid")?;
    machine
        .connection
        .as_ref()
        .unwrap()
        .send(&request)
        .map_err(|_| "bots.not_sent")?;
    state.request = Some(id);
    state.refused = None;
    cx.refresh_windows();
    Ok(())
}

fn receive_bot_daily(fingerprint: &str, message: &Value, cx: &mut App) -> bool {
    let Some(id) = message["id"].as_str() else {
        return false;
    };
    let Some(machine) = machine(fingerprint, cx).filter(|m| m.daily_online()) else {
        return false;
    };
    let Some((bot, state)) = machine
        .daily
        .iter_mut()
        .find(|(_, state)| state.request.as_deref() == Some(id))
    else {
        return false;
    };
    if message["type"] == "error"
        && let Some(why) = message["message"].as_str()
    {
        state.refused = Some(why.to_owned());
    } else if message["type"] == "bot_activation_daily"
        && message["botId"].as_str() == Some(bot.as_str())
    {
        let daily = &message["daily"];
        state.rule = Some(if daily.is_null() {
            None
        } else {
            let Ok(rule) = BotDailyActivation::parse(daily) else {
                return false;
            };
            Some(rule)
        });
        if let Some(clock) = MachineClock::parse(&message["clock"]) {
            state.clock = Some(clock);
        }
    } else {
        return false;
    }
    state.request = None;
    cx.refresh_windows();
    true
}

fn read_intake(connection: &Connection, state: &mut AssignmentInbox, bot: &str) -> Option<String> {
    if matches!(state.history, AssignmentHistory::Loading(_)) {
        return None;
    }
    let id = bot_request_id();
    let request = json!({"type": "bot_assignment_list", "id": id, "botId": bot});
    if connection.send(&request).is_err() {
        state.history = AssignmentHistory::Failed;
        return None;
    }
    state.history = AssignmentHistory::Loading(id.clone());
    Some(id)
}

/// `text` is supplied only for new work. Retrying an uncertain submission
/// uses the exact text and submission id already associated with that bot.
/// The submission id the assignment will carry once queued.
pub(crate) fn submit_assignment(
    fingerprint: &str,
    bot: &str,
    text: Option<&str>,
    cx: &mut App,
) -> Result<String, &'static str> {
    let machine = assignment_machine(fingerprint, bot, cx).ok_or("bots.assignments.unavailable")?;
    let state = machine.assignments.entry(bot.to_owned()).or_default();
    let id = write_intake(machine.connection.as_ref().unwrap(), state, bot, text)?;
    let submission = state
        .attempt
        .as_ref()
        .map(|attempt| attempt.submission_id.clone())
        .unwrap_or_default();
    assignment_deadline(fingerprint, bot, id, cx);
    cx.refresh_windows();
    Ok(submission)
}

fn write_intake(
    connection: &Connection,
    state: &mut AssignmentInbox,
    bot: &str,
    text: Option<&str>,
) -> Result<String, &'static str> {
    let id = bot_request_id();
    let (submission_id, text) = match (text, &state.attempt) {
        (Some(text), None) => {
            // Durable ids must not reset with the wire request counter (or
            // collide with another desktop's counter).
            let nonce = RandomState::new().hash_one(&id);
            (format!("desktop-{nonce:016x}-{id}"), text)
        }
        (None, Some(attempt)) if attempt.request.is_none() => {
            (attempt.submission_id.clone(), attempt.text.as_str())
        }
        _ => return Err("bots.assignments.unconfirmed"),
    };
    let request = json!({"type": "bot_assignment_submit", "id": id, "botId": bot,
        "submissionId": submission_id, "text": text});
    DeviceMessage::parse(&request).map_err(|_| "bots.assignments.invalid")?;
    connection.send(&request).map_err(|_| "bots.not_sent")?;
    state.attempt = Some(AssignmentAttempt {
        submission_id,
        text: text.to_owned(),
        request: Some(id.clone()),
        retry: state.attempt.is_some(),
    });
    state.rejected = None;
    Ok(id)
}

pub(crate) fn start_new_assignment(fingerprint: &str, bot: &str, cx: &mut App) {
    if let Some(state) = machine(fingerprint, cx).and_then(|m| m.assignments.get_mut(bot))
        && state
            .attempt
            .as_ref()
            .is_some_and(|attempt| attempt.request.is_none())
    {
        state.attempt = None;
        cx.refresh_windows();
    }
}

fn assignment_deadline(fingerprint: &str, bot: &str, id: String, cx: &mut App) {
    let (fingerprint, bot) = (fingerprint.to_owned(), bot.to_owned());
    let deadline = cx.background_executor().timer(Duration::from_secs(10));
    cx.spawn(async move |cx| {
        deadline.await;
        cx.update(|cx| {
            let Some(machine) = machine(&fingerprint, cx) else {
                return;
            };
            let expired = machine
                .assignments
                .get_mut(&bot)
                .is_some_and(|state| state.expire(&id));
            if expired {
                cx.refresh_windows();
            }
        });
    })
    .detach();
}

fn receive_assignment_reply(fingerprint: &str, message: &Value, cx: &mut App) -> bool {
    let Some(id) = message["id"].as_str() else {
        return false;
    };
    let Some(machine) = machine(fingerprint, cx).filter(|m| m.assignments_online()) else {
        return false;
    };
    let kind = message["type"].as_str().unwrap_or_default();
    let refused = kind == "error" && message["message"].is_string();
    for (bot, state) in &mut machine.assignments {
        if matches!(&state.history, AssignmentHistory::Loading(request) if request == id) {
            if refused {
                state.history = AssignmentHistory::Failed;
            } else if kind == "bot_assignments" && message["botId"].as_str() == Some(bot) {
                let Some(records) = assignment_records(&message["assignments"], bot) else {
                    return false;
                };
                state.listed(records);
                // Each row's run, as a status read would give it, except for
                // one still waiting for its own start or status answer.
                if let Some(summaries) = message["runs"].as_object() {
                    let runs = machine.assignment_runs.entry(bot.clone()).or_default();
                    for record in &state.records {
                        if let Some(status) = summaries.get(&record.id).and_then(run_status)
                            && !matches!(runs.get(&record.id), Some(AssignmentRun::Pending(_)))
                        {
                            runs.insert(record.id.clone(), AssignmentRun::Confirmed(status));
                        }
                    }
                }
            } else {
                return false;
            }
        } else if let Some(attempt) = &mut state.attempt
            && attempt.request.as_deref() == Some(id)
        {
            if refused {
                state.refused();
            } else if kind == "bot_assignment_submitted" {
                let Ok(record) =
                    serde_json::from_value::<BotAssignment>(message["assignment"].clone())
                else {
                    return false;
                };
                if !record.valid_for(bot) || !attempt.matches(&record) {
                    return false;
                }
                if let Some(previous) = state.records.iter_mut().find(|r| r.id == record.id) {
                    *previous = record;
                } else {
                    state.records.push(record);
                }
                state.attempt = None;
                // An older read cannot overwrite this acknowledgement. Read
                // the server's ordered history, including other clients' work.
                state.history = AssignmentHistory::Unread;
                let bot = bot.clone();
                refresh_assignments(fingerprint, &bot, cx);
                return true;
            } else {
                return false;
            }
        } else {
            continue;
        }
        cx.refresh_windows();
        return true;
    }
    false
}

fn assignment_records(value: &Value, bot: &str) -> Option<Vec<BotAssignment>> {
    if value.as_array()?.len() > BOT_ASSIGNMENT_LIMIT {
        return None;
    }
    let records: Vec<BotAssignment> = serde_json::from_value(value.clone()).ok()?;
    let (mut ids, mut submissions) = (HashSet::new(), HashSet::new());
    records
        .iter()
        .all(|record| {
            record.valid_for(bot)
                && ids.insert(&record.id)
                && submissions.insert(&record.submission_id)
        })
        .then_some(records)
}

/// Where a terminal of the machine whose key is `fingerprint` is opened:
/// the machine, and this computer's key for a paired one. The follower's
/// capability is a UI hint; terminal requests recheck on a fresh connection.
pub(crate) fn terminal_target(fingerprint: &str, cx: &App) -> Option<(Saved, Option<Identity>)> {
    let machines = &cx.try_global::<Remote>()?.machines;
    machines
        .list
        .iter()
        .find(|machine| machine.saved.fingerprint == fingerprint && machine.supports_terminals())
        .map(|machine| (machine.saved.clone(), machines.identity.clone()))
}

/// Where a tab following a session of the machine whose key is
/// `fingerprint` signs in: that machine, and this computer's key for a
/// paired one, when its server signs in there; else why not, by its name
/// (`name` once it isn't listed): it isn't connected, or its server is
/// from before signing in there.
pub(crate) fn login_target(
    fingerprint: &str,
    name: &str,
    cx: &App,
) -> Result<(Saved, Option<Identity>), String> {
    let remote = cx.try_global::<Remote>();
    let machine = remote.and_then(|remote| {
        remote
            .machines
            .list
            .iter()
            .find(|machine| machine.saved.fingerprint == fingerprint)
    });
    let why = match machine {
        Some(machine) if machine.state == State::Connected && machine.login => {
            let identity = remote.and_then(|remote| remote.machines.identity.clone());
            return Ok((machine.saved.clone(), identity));
        }
        Some(machine) if machine.state == State::Connected => "providers.machine.unoffered",
        _ => "providers.machine.offline",
    };
    let name = machine.map_or(name, |machine| machine.saved.name.as_str());
    Err(language::text(cx, why).replace("{}", name))
}

/// The machine whose key is `fingerprint`, when its server opens
/// terminals for this computer; else why a terminal can't open there, by
/// its name (`name` once it isn't listed): it isn't connected, or its
/// server doesn't offer terminals.
pub(crate) fn terminal_machine<'a>(
    fingerprint: &str,
    name: &str,
    cx: &'a App,
) -> Result<&'a Machine, String> {
    let machine = cx.try_global::<Remote>().and_then(|remote| {
        remote
            .machines
            .list
            .iter()
            .find(|machine| machine.saved.fingerprint == fingerprint)
    });
    let why = match machine {
        Some(machine) if machine.supports_terminals() => return Ok(machine),
        Some(machine) if machine.state == State::Connected && machine.connection.is_some() => {
            "remote.terminal_unoffered"
        }
        _ => "remote.terminal_offline",
    };
    let name = machine.map_or(name, |machine| machine.saved.name.as_str());
    Err(language::text(cx, why).replace("{}", name))
}

pub(crate) fn set_terminal_list(fingerprint: &str, terminals: Vec<TerminalInfo>, cx: &mut App) {
    if let Some(machine) = machine(fingerprint, cx) {
        machine.terminals = Some(terminals);
        machine.terminals_error = None;
        cx.refresh_windows();
    }
}

/// Ask the machine whose key is `fingerprint` for its terminals, once: a
/// listing that fails is logged and shown under the machine (kept until
/// one works); only [`follow_shell_folders`] asks again, while a focused
/// shell of it writes.
pub(crate) fn refresh_terminals(fingerprint: &str, cx: &mut App) {
    let now = cx.background_executor().now();
    let Some(current) = machine(fingerprint, cx).filter(|m| m.supports_terminals()) else {
        return;
    };
    let Some(connection) = current.connection.as_ref().map(Arc::downgrade) else {
        return;
    };
    current.terminal_refresh += 1;
    let revision = current.terminal_refresh;
    current.shell_folders.asked = Some(now);
    current.shell_folders.wrote = false;
    let Some(target) = terminal_target(fingerprint, cx) else {
        return;
    };
    let Some(epoch) = machine(fingerprint, cx).map(|current| {
        current.shell_folders.listing += 1;
        current.shell_folders.epoch
    }) else {
        return;
    };
    let unavailable = language::text(cx, "workspace.machines.terminal_unavailable");
    cx.spawn(async move |cx| {
        let (fingerprint, name) = (target.0.fingerprint.clone(), target.0.name.clone());
        let listed = super::terminals::list_terminals(target, unavailable, cx).await;
        if let Err(why) = &listed {
            eprintln!("gentle-shell-gpui: could not list the terminals of {name}: {why:#}");
        }
        cx.update(|cx| {
            // Counted for this Machine only: not one removed and added again.
            let wrote = machine(&fingerprint, cx)
                .filter(|current| current.shell_folders.epoch == epoch)
                .is_some_and(|current| {
                    let folders = &mut current.shell_folders;
                    folders.listing = folders.listing.saturating_sub(1);
                    folders.listing == 0 && folders.wrote
                });
            // A shell that wrote meanwhile asks again on the next draw.
            if wrote {
                cx.refresh_windows();
            }
            let Some(current) = machine(&fingerprint, cx).filter(|m| {
                m.terminal_refresh == revision
                    && m.connection
                        .as_ref()
                        .is_some_and(|current| connection.ptr_eq(&Arc::downgrade(current)))
            }) else {
                return;
            };
            match listed {
                Ok(terminals) => {
                    let same = current
                        .terminals
                        .as_ref()
                        .is_some_and(|before| same_folders(before, &terminals));
                    current.shell_folders.backed_off(same);
                    set_terminal_list(&fingerprint, terminals, cx);
                }
                Err(why) => {
                    current.terminals_error = Some(format!("{why:#}"));
                    cx.refresh_windows();
                }
            }
        });
    })
    .detach();
}

/// How long after a machine was asked for its shells (and their folders)
/// a focused shell of it that wrote asks again, at first.
const SHELL_FOLDERS_EVERY: Duration = Duration::from_secs(1);
/// The longest that wait grows to while its listings keep giving the same
/// folders (a shell writing on: `tail -f`, a build).
const SHELL_FOLDERS_MOST: Duration = Duration::from_secs(30);

/// Numbers each [`Machine`]'s [`ShellFolders`].
static SHELL_FOLDERS_EPOCH: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// When a machine was last asked for its shells, whether one of them wrote
/// since (a `cd` prints its prompt: a shell that wrote nothing is still
/// where it was listed), whether an ask waits for its time, how many
/// listings of it are still unanswered, and how long it waits between asks.
struct ShellFolders {
    /// This [`Machine`]'s own number: a listing asked of one since removed
    /// never counts for one added again.
    epoch: u64,
    asked: Option<std::time::Instant>,
    wrote: bool,
    due: bool,
    /// Numbers the waits for an ask, so one [`shell_focused`] cut short
    /// does nothing once it is up.
    timer: u64,
    listing: usize,
    /// [`SHELL_FOLDERS_EVERY`], doubled for each listing that gave the same
    /// folders, up to [`SHELL_FOLDERS_MOST`]; back to the first once one
    /// gives another folder or a shell of it gains focus.
    every: Duration,
}

impl Default for ShellFolders {
    fn default() -> Self {
        Self {
            epoch: SHELL_FOLDERS_EPOCH.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            asked: None,
            wrote: false,
            due: false,
            timer: 0,
            listing: 0,
            every: SHELL_FOLDERS_EVERY,
        }
    }
}

impl ShellFolders {
    /// A listing answered: the same folders as before (`same`) wait twice
    /// as long next time, others the shortest.
    fn backed_off(&mut self, same: bool) {
        self.every = if same {
            (self.every * 2).min(SHELL_FOLDERS_MOST)
        } else {
            SHELL_FOLDERS_EVERY
        };
    }
}

/// Whether two listings give the same shells in the same folders.
fn same_folders(before: &[TerminalInfo], after: &[TerminalInfo]) -> bool {
    before.len() == after.len()
        && before
            .iter()
            .zip(after)
            .all(|(a, b)| a.terminal == b.terminal && a.cwd == b.cwd)
}

/// A shell of the machine whose key is `fingerprint` gained focus: its
/// next ask waits the shortest again ([`follow_shell_folders`]), a longer
/// wait already started included.
pub(crate) fn shell_focused(fingerprint: &str, cx: &mut App) {
    if let Some(machine) = machine(fingerprint, cx) {
        let folders = &mut machine.shell_folders;
        folders.every = SHELL_FOLDERS_EVERY;
        folders.due = false;
        folders.timer += 1;
    }
}

/// A shell of the machine whose key is `fingerprint` wrote: it may have
/// moved ([`follow_shell_folders`]).
pub(crate) fn shell_wrote(fingerprint: &str, cx: &mut App) {
    if let Some(machine) = machine(fingerprint, cx) {
        machine.shell_folders.wrote = true;
    }
}

/// A shell of the machine whose key is `fingerprint` is focused: ask it
/// for its shells again ([`refresh_terminals`]), so the folders the docked
/// Files, Git and Memory follow are where those shells are now, once one
/// wrote since the last ask; at most once every [`SHELL_FOLDERS_EVERY`]
/// (longer while its listings keep giving the same folders, see
/// [`ShellFolders::every`]), the ask waiting for its time rather than
/// being lost, and never while
/// a listing of it is unanswered (each has a connection of its own and may
/// wait 10 s on a slow machine): its answer redraws, which asks again.
/// Never otherwise: no polling.
pub(crate) fn follow_shell_folders(fingerprint: &str, cx: &mut App) {
    let now = cx.background_executor().now();
    let Some(current) = machine(fingerprint, cx) else {
        return;
    };
    let folders = &mut current.shell_folders;
    if !folders.wrote || folders.due || folders.listing > 0 {
        return;
    }
    let wait = folders.asked.map_or(Duration::ZERO, |asked| {
        folders
            .every
            .saturating_sub(now.saturating_duration_since(asked))
    });
    if wait.is_zero() {
        refresh_terminals(fingerprint, cx);
        return;
    }
    folders.due = true;
    folders.timer += 1;
    let timer = folders.timer;
    let fingerprint = fingerprint.to_owned();
    cx.spawn(async move |cx| {
        cx.background_executor().timer(wait).await;
        cx.update(|cx| {
            let Some(machine) =
                machine(&fingerprint, cx).filter(|machine| machine.shell_folders.timer == timer)
            else {
                return;
            };
            machine.shell_folders.due = false;
            follow_shell_folders(&fingerprint, cx);
        });
    })
    .detach();
}

pub(crate) fn terminal_ended(fingerprint: &str, id: &str, cx: &mut App) {
    if let Some(terminals) = machine(fingerprint, cx).and_then(|m| m.terminals.as_mut()) {
        terminals.retain(|info| info.terminal != id);
        cx.refresh_windows();
    }
    refresh_terminals(fingerprint, cx);
}

/// Ends a shell without taking control or creating a pane.
pub(crate) fn close_detached_terminal(
    fingerprint: &str,
    id: &str,
    cx: &mut App,
) -> anyhow::Result<Task<anyhow::Result<()>>> {
    let unavailable = language::text(cx, "workspace.machines.terminal_unavailable");
    let target =
        terminal_target(fingerprint, cx).ok_or_else(|| anyhow::anyhow!("{unavailable}"))?;
    let id = id.to_owned();
    Ok(cx.spawn(async move |cx| {
        let fingerprint = target.0.fingerprint.clone();
        let result = super::terminals::close_terminal(target, &id, unavailable, cx).await;
        cx.update(|cx| {
            if result.is_ok() {
                terminal_ended(&fingerprint, &id, cx);
            } else {
                refresh_terminals(&fingerprint, cx);
            }
        });
        result
    }))
}

/// Run `reach` (connecting or pairing) on a thread of its own and wait for
/// it: it blocks, resolving the name without a bound and then for up to the
/// handshake's deadline, and the shared background executor may have only
/// two threads, which a few machines that are down would hold.
pub(super) async fn on_own_thread<T: Send + 'static>(
    reach: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
) -> anyhow::Result<T> {
    let (done, result) = async_channel::bounded(1);
    std::thread::Builder::new()
        .name("remote-reach".into())
        .spawn(move || {
            let _ = done.send_blocking(reach());
        })?;
    result
        .recv()
        .await
        .unwrap_or_else(|_| Err(anyhow::anyhow!("the connecting thread stopped")))
}

fn set_state(fingerprint: &str, state: State, cx: &mut App) {
    if let Some(machine) = machine(fingerprint, cx)
        && machine.state != state
    {
        machine.state = state;
        cx.refresh_windows();
    }
}

/// Read the machine's connection until it ends: each message from
/// `incoming` goes to the exec waiting for it through `execs`, else to whom
/// it is for; then its execs still waiting fail at once and its tabs show
/// they reconnect. What the machine shows next: refused, or connecting.
async fn serve(
    fingerprint: &str,
    source: &Weak<Connection>,
    incoming: async_channel::Receiver<Value>,
    execs: &Execs,
    cx: &mut AsyncApp,
) -> State {
    let mut refused = None;
    while let Ok(message) = incoming.recv().await {
        // An exec's answer goes to the run waiting for it.
        if execs.deliver(&message) {
            continue;
        }
        // After `hello`: the host can't serve it now.
        if message["type"] == "refused" {
            let reason = message["reason"].as_str().unwrap_or("no reason");
            refused = Some(refused_by_host(reason));
        } else {
            cx.update(|cx| {
                let kind = message["type"].as_str();
                let assignment =
                    matches!(kind, Some("bot_assignments" | "bot_assignment_submitted"));
                let run = kind == Some("bot_assignment_run");
                let daily = kind == Some("bot_activation_daily");
                let idle_timeout = kind == Some("idle_timeout");
                let error = kind == Some("error");
                if (assignment || run || daily || idle_timeout || error)
                    && is_current_connection(fingerprint, source, cx)
                {
                    if (idle_timeout || error) && receive_idle_timeout(fingerprint, &message, cx) {
                        return;
                    }
                    if (assignment || error) && receive_assignment_reply(fingerprint, &message, cx)
                    {
                        return;
                    }
                    if (run || error) && receive_assignment_run(fingerprint, &message, cx) {
                        return;
                    }
                    if (daily || error) && receive_bot_daily(fingerprint, &message, cx) {
                        return;
                    }
                }
                if !assignment && !run && !daily {
                    route(fingerprint, &message, cx);
                }
            });
        }
    }
    execs.lost();
    cx.update(|cx| {
        if is_current_connection(fingerprint, source, cx) {
            lost(fingerprint, cx);
        }
    });
    refused.unwrap_or(State::Connecting)
}

fn is_current_connection(fingerprint: &str, source: &Weak<Connection>, cx: &App) -> bool {
    cx.try_global::<Remote>()
        .and_then(|remote| {
            remote
                .machines
                .list
                .iter()
                .find(|m| m.saved.fingerprint == fingerprint)
        })
        .and_then(|m| m.connection.as_ref())
        .is_some_and(|connection| std::ptr::eq(source.as_ptr(), Arc::as_ptr(connection)))
}

/// `connection` to the machine is up, its server's `hello` saying how it
/// closes, whether it runs exec and reads Engram, what it runs on and whether it is the
/// host: it is asked for its sessions so tabs can attach again, and the
/// host is asked for the machine list. The execs its runner sends over
/// it, whose answers whoever reads it gives them ([`serve`]).
fn attached(
    fingerprint: &str,
    connection: Arc<Connection>,
    hello: &Value,
    cx: &mut App,
) -> Arc<Execs> {
    let execs = Arc::new(Execs::default());
    let _ = connection.send(&json!({"type": "list"}));
    if fingerprint == remote_machines::THIS_MACHINE {
        super::this_machine_connected(&connection, cx);
    }
    if cx.has_global::<Remote>() {
        let machines = &mut cx.global_mut::<Remote>().machines;
        // Made host from another computer: this one shares its list too.
        if machines.host.is_none() && plain::is_host(hello) {
            machines.set_host(Some(fingerprint.to_string()));
        }
        if machines.host.as_deref() == Some(fingerprint) {
            let _ = connection.send(&wire::machines());
        }
    }
    let Some(machine) = self::machine(fingerprint, cx) else {
        return execs;
    };
    let close_undo = plain::closes_with_undo(hello);
    machine.os = plain::server_os(hello).map(str::to_string);
    machine.exec = plain::runs_exec(hello);
    machine.engram = plain::runs_engram(hello);
    machine.files = plain::runs_files(hello);
    machine.login = plain::runs_login(hello);
    machine
        .runner
        .connect(Some((connection.clone(), execs.clone())));
    for follower in &mut machine.followers {
        if follower.attachment == Attachment::Sent {
            follower.attachment = Attachment::AwaitingList;
        }
    }
    machine.listed = false;
    let source = Arc::downgrade(&connection);
    machine.connection = Some(connection);
    machine.close_undo = close_undo;
    machine.terminal_sessions = terminal_capability(&machine.saved, hello);
    // The relay advertises this only to the server's owner. Transport
    // (local, SSH or tailnet) alone does not grant that role.
    machine.idle_timeout = wire::supports_idle_timeout(hello).then(IdleTimeout::default);
    machine.bots = BotInventory {
        supported: machine.saved.is_server() && wire::supports_bot_definitions(hello),
        ..BotInventory::default()
    };
    machine.assignments_supported = wire::supports_bot_assignments(hello);
    machine.runs_supported = wire::supports_bot_assignment_runs(hello);
    machine.activations_supported = hello["botActivations"] == true;
    machine.delete_supported = wire::supports_bot_delete(hello);
    machine.reset_assignment_connection();
    machine.state = State::Connected;
    machine.last_seen = None;
    if machine
        .followers
        .iter()
        .any(|follower| follower.attachment == Attachment::AwaitingList)
    {
        let fingerprint = fingerprint.to_owned();
        cx.spawn(async move |cx| {
            cx.background_executor().timer(REATTACH_LIST_WAIT).await;
            cx.update(|cx| {
                // A silent list must not strand followers. Use the last
                // listing, but never let a timer act on a newer connection.
                if is_current_connection(&fingerprint, &source, cx)
                    && let Some(machine) = self::machine(&fingerprint, cx).filter(|m| !m.listed)
                {
                    machine.reattach_waiting();
                    cx.refresh_windows();
                }
            });
        })
        .detach();
    }
    request_idle_timeout(fingerprint, None, cx);
    refresh_bots(fingerprint, cx);
    refresh_terminals(fingerprint, cx);
    cx.refresh_windows();
    execs
}

/// Give `message` from the machine to whom it is for: its session list to
/// the machine, the host's machine list to this computer's, a session's
/// messages to the tabs following that session.
pub(super) fn route(fingerprint: &str, message: &Value, cx: &mut App) {
    // What this machine's server says of its host.
    if fingerprint == remote_machines::THIS_MACHINE && super::heard_from_this_machine(message, cx) {
        return;
    }
    if matches!(message["type"].as_str(), Some("bot_deleted" | "error"))
        && receive_bot_deleted(fingerprint, message, cx)
    {
        return;
    }
    if matches!(
        message["type"].as_str(),
        Some("bots" | "bot_created" | "error")
    ) && receive_bot_reply(fingerprint, message, cx)
    {
        return;
    }
    made_host(fingerprint, message, cx);
    if step_down_refused(fingerprint, message, cx) {
        return;
    }
    if message["type"] == "machines" {
        let from_host = cx
            .try_global::<Remote>()
            .is_some_and(|remote| remote.machines.host.as_deref() == Some(fingerprint));
        if from_host && let Some(list) = wire::parse_machine_list(message) {
            heard_list(fingerprint, list, cx);
        }
        return;
    }
    let Some(machine) = machine(fingerprint, cx) else {
        return;
    };
    // A local tab's session started, or why not.
    if matches!(message["type"].as_str(), Some("opened" | "error"))
        && let Some(id) = message["id"].as_str()
        && let Some(answer) = machine.starting.remove(id)
    {
        let started = match message["type"].as_str() {
            Some("opened") => message["session"]
                .as_str()
                .map(str::to_string)
                .ok_or_else(|| "the server's answer named no session".to_string()),
            _ => Err(message["message"]
                .as_str()
                .unwrap_or("the server refused")
                .to_string()),
        };
        let _ = answer.try_send(started);
        return;
    }
    // A folder explorer's answer, or why there is none.
    if matches!(message["type"].as_str(), Some("folder" | "error"))
        && let Some(id) = message["id"].as_str()
        && let Some(answer) = machine.browsing.remove(id)
    {
        let browsed = match message["type"].as_str() {
            Some("folder") => pi_rpc::remote::relay::parse_folder(message)
                .ok_or_else(|| "The machine's answer had no folder.".to_string()),
            _ => match message["message"].as_str() {
                // A server from before folders could be browsed.
                Some(why) if why.starts_with("unknown message type") => Err(format!(
                    "{}'s gentle-shell-server can't list folders yet: update it there.",
                    machine.saved.name
                )),
                Some(why) => Err(why.to_string()),
                None => Err("The machine couldn't read that folder.".into()),
            },
        };
        let _ = answer.try_send(browsed);
        return;
    }
    match message["type"].as_str() {
        Some("sessions") => {
            machine.list(pi_rpc::remote::relay::parse_sessions(message));
            cx.refresh_windows();
            return;
        }
        Some("opened") if machine.opening.is_some() && message["id"] == json!(machine.opening) => {
            machine.opening = None;
            let session = message["session"].as_str().unwrap_or_default();
            let title = machine
                .sessions
                .iter()
                .find(|listed| listed.id == session)
                .map_or_else(|| session.to_string(), |listed| listed.title.clone());
            let at = SessionRef {
                machine: machine.saved.fingerprint.clone(),
                machine_name: machine.saved.name.clone(),
                session: session.to_string(),
                title,
            };
            // Where the person asked for it: the window in front.
            if let Some(window) = cx.active_window().or_else(|| cx.windows().first().copied()) {
                let _ = window.update(cx, |_, window, cx| {
                    window.dispatch_action(Box::new(super::OpenSession(at)), cx)
                });
            }
            cx.refresh_windows();
            return;
        }
        Some("error") if machine.opening.is_some() && message["id"] == json!(machine.opening) => {
            machine.opening = None;
            machine.open_error = message["message"].as_str().map(str::to_string);
            // Said where the person asked for it too: it may have been
            // asked from the folder explorer, which is gone by now.
            let said = machine
                .open_error
                .as_ref()
                .map(|why| format!("{} couldn't start a session: {why}", machine.saved.name));
            if let Some(why) = said
                && let Some(window) = cx.active_window().or_else(|| cx.windows().first().copied())
            {
                let _ = window.update(cx, |_, window, cx| {
                    window.push_notification(Notification::warning(why), cx)
                });
            }
            cx.refresh_windows();
            return;
        }
        _ => {}
    }
    if let Some(session) = message["session"].as_str() {
        for follower in machine.followers() {
            if follower.session() == session {
                follower.deliver(message);
            }
        }
    }
}

/// `message` from `fingerprint` answering its Make host: the host now (the
/// previous one steps down), or refused, why shown and the host unchanged.
fn made_host(fingerprint: &str, message: &Value, cx: &mut App) {
    if !cx.has_global::<Remote>() {
        return;
    }
    let machines = &mut cx.global_mut::<Remote>().machines;
    let Some(making) = machines.making.take_if(|making| {
        making.fingerprint == fingerprint
            && (message["type"] == "machines" && message["host"] == true
                || message["type"] == "error" && message["id"] == making.id.as_str())
    }) else {
        return;
    };
    if message["type"] == "error" {
        let why = message["message"].as_str().unwrap_or_default();
        let error = language::text(cx, "settings.remote.machines.host_refused")
            .replacen("{}", &making.name, 1)
            .replacen("{}", why, 1);
        cx.global_mut::<Remote>().machines.error = Some(error);
    } else {
        machines.set_host(Some(making.fingerprint));
        if let Some((previous, connection)) = making.previous {
            // Told where the host is now, or the person told why not.
            let stepped = match making.at {
                Some(at) => {
                    machines.opens += 1;
                    let mut message = wire::step_down(&at);
                    message["id"] = json!(format!("{STEP_DOWN}{}", machines.opens));
                    connection.send(&message).map_err(|err| {
                        language::text(cx, "settings.remote.machines.step_down_failed")
                            .replacen("{}", &previous, 1)
                            .replacen("{}", &format!("{err:#}"), 1)
                    })
                }
                None => Err(
                    language::text(cx, "settings.remote.machines.step_down_no_address")
                        .replace("{}", &previous),
                ),
            };
            if let Err(error) = stepped {
                cx.global_mut::<Remote>().machines.error = Some(error);
            }
        }
    }
    cx.refresh_windows();
}

/// The start of a `step_down`'s id.
const STEP_DOWN: &str = "step-down-";

/// Whether `message` is `fingerprint`'s refusal to step down; then said.
fn step_down_refused(fingerprint: &str, message: &Value, cx: &mut App) -> bool {
    let refused = message["type"] == "error"
        && message["id"]
            .as_str()
            .is_some_and(|id| id.starts_with(STEP_DOWN));
    if !refused {
        return false;
    }
    let Some(name) = machine(fingerprint, cx).map(|machine| machine.saved.name.clone()) else {
        return true;
    };
    let why = message["message"].as_str().unwrap_or_default();
    let error = language::text(cx, "settings.remote.machines.step_down_failed")
        .replacen("{}", &name, 1)
        .replacen("{}", why, 1);
    cx.global_mut::<Remote>().machines.error = Some(error);
    cx.refresh_windows();
    true
}

/// How the other computers reach this machine, were it the host: its
/// tailnet address while its server listens there; none otherwise (the
/// pairing link's address is a bare host, where no server is reached).
fn this_machine_at(cx: &App) -> Option<String> {
    Some(cx.try_global::<Remote>()?.tailnet()?.address.clone())
}

/// The host's machine list `list` came from `from`: this computer's list
/// becomes it; or, from a host that stepped down, the machine it names is
/// the host now (none when it isn't one of this computer's).
fn heard_list(from: &str, list: MachineList, cx: &mut App) {
    if list.host {
        let machines = list
            .machines
            .into_iter()
            .filter_map(|machine| serde_json::from_value::<Saved>(machine).ok())
            .filter(|machine| !machine.is_this_machine())
            .collect();
        adopt(machines, cx);
        return;
    }
    let this_machine = this_machine_at(cx);
    let machines = &mut cx.global_mut::<Remote>().machines;
    let known: Vec<Saved> = machines.list.iter().map(|m| m.saved.clone()).collect();
    let moved = list
        .moved
        .as_deref()
        .and_then(|moved| remote_machines::moved_host(&known, moved, this_machine.as_deref()))
        .map(|machine| machine.fingerprint.clone())
        .filter(|moved| moved != from);
    machines.set_host(moved);
    if let Some(connection) = machines.host_connection() {
        let _ = connection.send(&wire::machines());
    }
    cx.refresh_windows();
}

/// Take `heard`, the host's list, merged with what changed here since the
/// host's list was last heard, as this computer's machines: saved as the
/// copy read at start, the machines gone from it forgotten, the new ones
/// connected, and sent to the host when it differs from `heard`. The host
/// itself stays, whatever its list says.
fn adopt(heard: Vec<Saved>, cx: &mut App) {
    let machines = &mut cx.global_mut::<Remote>().machines;
    let host = machines.host.clone();
    let (local, mut base) = match machines.dir.as_deref() {
        Some(dir) => match read(dir, FILE) {
            // Not heard yet, or unreadable: every machine here is kept.
            Ok(local) => (local, read(dir, SHARED_FILE).unwrap_or_default()),
            Err(error) => {
                // This computer's list unread: nothing is replaced.
                machines.error = Some(error);
                cx.refresh_windows();
                return;
            }
        },
        None => (Vec::new(), Vec::new()),
    };
    // The host is never one this computer added: kept here, never sent
    // to it for that.
    if let Some(own) = local
        .iter()
        .find(|saved| Some(&saved.fingerprint) == host.as_ref())
        && !base
            .iter()
            .any(|saved| saved.fingerprint == own.fingerprint)
    {
        base.push(own.clone());
    }
    let shared = remote_machines::merge_shared(&base, &local, &heard);
    let mut list = shared.clone();
    let kept = machines.list.iter().find(|machine| {
        !machine.saved.is_this_machine() && Some(&machine.saved.fingerprint) == host.as_ref()
    });
    if let Some(kept) = kept
        && !list
            .iter()
            .any(|saved| saved.fingerprint == kept.saved.fingerprint)
    {
        list.push(kept.saved.clone());
    }
    if let Some(dir) = machines.dir.as_deref()
        && let Err(error) = write(dir, FILE, &list).and_then(|()| write(dir, SHARED_FILE, &heard))
    {
        machines.error = Some(error);
    }
    if shared != heard {
        share(&shared, cx);
    }
    let machines = &mut cx.global_mut::<Remote>().machines;
    let listed = |machine: &Machine| {
        machine.saved.is_this_machine()
            || list
                .iter()
                .any(|saved| saved.fingerprint == machine.saved.fingerprint)
    };
    for machine in &mut machines.list {
        if !listed(machine) {
            for follower in machine.followers() {
                follower.end(GONE.into());
            }
        }
    }
    machines.list.retain(listed);
    for machine in &mut machines.list {
        if let Some(saved) = list
            .iter()
            .find(|saved| saved.fingerprint == machine.saved.fingerprint)
        {
            machine.saved = saved.clone();
        }
    }
    let new: Vec<Saved> = list
        .into_iter()
        .filter(|saved| {
            !machines
                .list
                .iter()
                .any(|machine| machine.saved.fingerprint == saved.fingerprint)
        })
        .collect();
    let identity = if new.is_empty() {
        None
    } else {
        match machines.identity() {
            Ok(identity) => Some(identity),
            Err(error) => {
                machines.error = Some(error);
                None
            }
        }
    };
    if let Some(identity) = identity {
        for saved in new {
            let machine = Machine::follow(saved, Some(identity.clone()), None, cx);
            cx.global_mut::<Remote>().machines.list.push(machine);
        }
    }
    cx.refresh_windows();
}

/// `list` as the relay carries it.
fn entries(list: &[Saved]) -> Vec<Value> {
    list.iter()
        .filter_map(|saved| serde_json::to_value(saved).ok())
        .collect()
}

/// A change to the list made here, `list` now, goes to the host, which
/// every computer reads it from. Unreachable, the host misses it.
fn share(list: &[Saved], cx: &App) {
    let connection = cx
        .try_global::<Remote>()
        .and_then(|remote| remote.machines.host_connection());
    if let Some(connection) = connection {
        let _ = connection.send(&wire::put_machines(&entries(list)));
    }
}

/// Make the machine whose key is `fingerprint` the host: its server is
/// given this computer's machine list and keeps it, and the previous host,
/// when there is one and it is connected, steps down, pointing to it. From
/// then on the list is read and changed through it. Why not, when it can't
/// be.
pub fn make_host(fingerprint: &str, cx: &mut App) -> Result<(), String> {
    if !cx.has_global::<Remote>() {
        return Ok(());
    }
    let this_machine = this_machine_at(cx);
    let machines = &cx.global::<Remote>().machines;
    let target = machines
        .list
        .iter()
        .find(|machine| machine.saved.fingerprint == fingerprint)
        .ok_or(GONE)?;
    match target.host_offer() {
        HostOffer::Offered => {}
        HostOffer::Windows => {
            return Err(language::text(cx, "settings.remote.machines.host_windows"));
        }
        HostOffer::Never => return Err(language::text(cx, "settings.remote.machines.host_paired")),
    }
    let connection = target.connection.clone().ok_or_else(|| {
        language::text(cx, "settings.remote.machines.host_not_connected")
            .replace("{}", &target.saved.name)
    })?;
    let list = match machines.dir.as_deref() {
        Some(dir) => read(dir, FILE)?,
        None => Vec::new(),
    };
    let previous = machines
        .host
        .as_deref()
        .filter(|host| *host != fingerprint)
        .and_then(|host| {
            let machine = machines.list.iter().find(|m| m.saved.fingerprint == host)?;
            Some((machine.saved.name.clone(), machine.connection.clone()?))
        });
    let at = remote_machines::reached_at(&target.saved, this_machine.as_deref());
    let name = target.saved.name.clone();
    let machines = &mut cx.global_mut::<Remote>().machines;
    machines.opens += 1;
    let id = format!("host-{}", machines.opens);
    let mut message = wire::make_host(&entries(&list));
    message["id"] = json!(id);
    connection
        .send(&message)
        .map_err(|err| format!("{err:#}"))?;
    let fingerprint = fingerprint.to_string();
    machines.making = Some(Making {
        name,
        fingerprint,
        id,
        previous,
        at,
    });
    Ok(())
}

/// Start a session in `folder` on the machine whose key is `fingerprint`
/// (one running `gentle-shell-server`); it opens as a tab once started.
/// Why not, when it can't be asked.
pub fn open_session(fingerprint: &str, folder: &str, cx: &mut App) -> Result<(), String> {
    let folder = folder.trim();
    if folder.is_empty() {
        return Err("Enter a folder on that machine, like ~/code/app.".into());
    }
    if !cx.has_global::<Remote>() {
        return Ok(());
    }
    let machines = &mut cx.global_mut::<Remote>().machines;
    machines.opens += 1;
    let id = format!("open-{}", machines.opens);
    let machine = machines
        .list
        .iter_mut()
        .find(|machine| machine.saved.fingerprint == fingerprint)
        .ok_or(GONE)?;
    let connection = machine
        .connection
        .as_ref()
        .ok_or("That machine isn't connected right now.")?;
    connection
        .send(&pi_rpc::remote::relay::open(&id, folder))
        .map_err(|err| format!("{err:#}"))?;
    machine.opening = Some(id);
    machine.open_error = None;
    cx.refresh_windows();
    Ok(())
}

/// Whether the machine whose key is `fingerprint` last listed session
/// `session` asleep: no agent of its own runs, and a message would start one.
/// False for a server that doesn't say (one from before hibernation) and for
/// a session it doesn't list.
pub fn asleep(fingerprint: &str, session: &str, cx: &App) -> bool {
    cx.try_global::<Remote>().is_some_and(|remote| {
        remote
            .machines
            .list
            .iter()
            .find(|machine| machine.saved.fingerprint == fingerprint)
            .is_some_and(|machine| listed_asleep(&machine.sessions, &machine.closed, session))
    })
}

/// Attach a shown tab that was left out of a reconnect because its session
/// slept. Once sent, the snapshot is on its way: other frames must not attach
/// again, even if the session has meanwhile been listed awake.
pub(crate) fn attach_deferred(fingerprint: &str, session: &str, cx: &mut App) -> bool {
    let Some(machine) = machine(fingerprint, cx) else {
        return false;
    };
    let Some(connection) = &machine.connection else {
        return false;
    };
    for follower in &mut machine.followers {
        if follower.attachment == Attachment::Deferred
            && let Some(remote) = follower.session.upgrade()
            && remote.following()
            && remote.session() == session
        {
            remote.attach(connection.clone());
            follower.attachment = Attachment::Sent;
            return true;
        }
    }
    false
}

/// Stop the session `session` on the machine whose key is `fingerprint`:
/// its agent ends there, and the tabs following it are told. With `undo`
/// (seconds; a server only), its agent runs on hidden that long, and
/// following it again meanwhile brings it back; a server that didn't say in
/// its `hello` that it can isn't asked at all. Why not, when it can't be
/// asked.
pub fn close(
    fingerprint: &str,
    session: &str,
    undo: Option<u64>,
    cx: &mut App,
) -> Result<(), String> {
    let machine = machine(fingerprint, cx).ok_or(GONE)?;
    let connection = machine
        .connection
        .as_ref()
        .ok_or("That machine isn't connected right now.")?;
    let Some(secs) = undo else {
        return connection
            .send(&pi_rpc::remote::relay::close(session))
            .map_err(|err| format!("{err:#}"));
    };
    if !machine.close_undo {
        // Its server would stop the agent at once: the tab's detach leaves
        // it running and listed, as before the undo window.
        return Ok(());
    }
    connection
        .send(&pi_rpc::remote::relay::close_undoable(session, secs))
        .map_err(|err| format!("{err:#}"))?;
    // Hidden now, not once the server says so: no detached row between.
    let asleep = listed_asleep(&machine.sessions, &machine.closed, session);
    machine.sessions.retain(|listed| listed.id != session);
    machine.closed.push((session.to_string(), asleep));
    cx.refresh_windows();
    Ok(())
}

/// Whether the machine whose key is `fingerprint` runs
/// `gentle-shell-server` (this machine's, or one reached over SSH or the
/// tailnet), whose closed sessions can be brought back.
pub fn is_server(fingerprint: &str, cx: &App) -> bool {
    cx.try_global::<Remote>().is_some_and(|remote| {
        remote
            .machines
            .list
            .iter()
            .any(|machine| machine.saved.fingerprint == fingerprint && machine.saved.is_server())
    })
}

/// Whether the machine whose key is `fingerprint` said in its `hello` that a
/// close with `undo` keeps the agent running that long; one that didn't
/// stops it at once.
pub fn offers_close_undo(fingerprint: &str, cx: &App) -> bool {
    cx.try_global::<Remote>().is_some_and(|remote| {
        remote
            .machines
            .list
            .iter()
            .any(|machine| machine.saved.fingerprint == fingerprint && machine.close_undo)
    })
}

/// List the folder `path` (empty or `~`: the home) on the machine whose key
/// is `fingerprint`, one running `gentle-shell-server`. The answer comes on
/// the receiver; it closes unanswered when the connection drops. Why not,
/// when it can't be asked.
pub fn browse(
    fingerprint: &str,
    path: &str,
    cx: &mut App,
) -> Result<async_channel::Receiver<Browsed>, String> {
    if !cx.has_global::<Remote>() {
        return Err(GONE.into());
    }
    let machines = &mut cx.global_mut::<Remote>().machines;
    machines.opens += 1;
    let id = format!("browse-{}", machines.opens);
    let machine = machines
        .list
        .iter_mut()
        .find(|machine| machine.saved.fingerprint == fingerprint)
        .ok_or(GONE)?;
    let connection = machine
        .connection
        .as_ref()
        .ok_or("That machine isn't connected right now.")?;
    connection
        .send(&pi_rpc::remote::relay::browse(&id, path))
        .map_err(|err| format!("{err:#}"))?;
    let (answer, answered) = async_channel::bounded(1);
    machine.browsing.insert(id, answer);
    Ok(answered)
}

/// Whether the machine whose key is `fingerprint` is starting a session.
pub fn opening(fingerprint: &str, cx: &App) -> bool {
    cx.try_global::<Remote>().is_some_and(|remote| {
        remote
            .machines
            .list
            .iter()
            .any(|machine| machine.saved.fingerprint == fingerprint && machine.opening.is_some())
    })
}

/// The connection to the machine is gone: its tabs show they reconnect.
fn lost(fingerprint: &str, cx: &mut App) {
    if fingerprint == remote_machines::THIS_MACHINE {
        super::this_machine_lost(cx);
    }
    let Some(machine) = machine(fingerprint, cx) else {
        return;
    };
    machine.connection = None;
    machine.bots.listing = None;
    // Dropping the sender means the outcome is unknown, not that the write failed.
    machine.bots.creating = None;
    // Its answer, if it was sent, is lost with the connection.
    machine.bots.deleting = None;
    machine.reset_assignment_connection();
    machine.runner.connect(None);
    machine.terminal_sessions = false;
    machine.idle_timeout = None;
    machine.terminals = None;
    machine.terminals_error = None;
    machine.listed = false;
    // Its sessions stay, as last seen: from the first loss, not each retry.
    if machine.last_seen.is_none() && !machine.sessions.is_empty() {
        machine.last_seen = Some(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |since| since.as_millis() as u64),
        );
    }
    // Their answers won't come: the explorers waiting on them say so.
    machine.browsing.clear();
    machine.starting.clear();
    for follower in machine.followers() {
        follower.lost();
    }
    cx.refresh_windows();
}

/// Send `message` to this machine's server; why not when it isn't
/// connected.
pub(super) fn tell_this_machine(message: &Value, cx: &App) -> Result<(), String> {
    cx.try_global::<Remote>()
        .and_then(|remote| {
            remote
                .machines
                .list
                .iter()
                .find(|machine| machine.saved.is_this_machine())
        })
        .and_then(|machine| machine.connection.clone())
        .ok_or("this machine's gentle-shell-server isn't connected")?
        .send(message)
        .map_err(|err| format!("{err:#}"))
}

/// How this machine's server stands; `None` when the app doesn't reach it
/// (tests). Connecting until it listed its sessions.
pub fn this_machine(cx: &App) -> Option<State> {
    let machine = cx
        .try_global::<Remote>()?
        .machines
        .list
        .iter()
        .find(|machine| machine.saved.is_this_machine())?;
    Some(match &machine.state {
        State::Connected if !machine.listed => State::Connecting,
        state => state.clone(),
    })
}

/// Put this machine first in the list as `state`, never reached: what local
/// tabs do with its server in that state, without starting one.
#[cfg(all(test, unix))]
pub(crate) fn set_this_machine(state: State, cx: &mut App) {
    let list = &mut cx.global_mut::<Remote>().machines.list;
    list.retain(|machine| !machine.saved.is_this_machine());
    list.insert(0, unreached(Saved::this_machine(), state));
}

/// `saved` in `state`, never reached.
#[cfg(test)]
fn unreached(saved: Saved, state: State) -> Machine {
    let runner = Runner::new(&saved.fingerprint, &saved.name);
    Machine {
        saved,
        state,
        sessions: Vec::new(),
        closed: Vec::new(),
        close_undo: false,
        terminal_sessions: false,
        idle_timeout: None,
        bots: BotInventory::default(),
        assignments_supported: false,
        assignments: HashMap::new(),
        runs_supported: false,
        assignment_runs: HashMap::new(),
        activations_supported: false,
        delete_supported: false,
        daily: HashMap::new(),
        sessions_listed: 0,
        terminals: None,
        terminals_error: None,
        terminal_refresh: 0,
        shell_folders: ShellFolders::default(),
        os: None,
        exec: false,
        engram: false,
        files: false,
        login: false,
        runner,
        last_seen: None,
        listed: false,
        opening: None,
        browsing: HashMap::new(),
        starting: HashMap::new(),
        open_error: None,
        connection: None,
        followers: Vec::new(),
        _follow: Task::ready(()),
    }
}

/// Where git runs for a tab following `at`: its session's folder on that
/// machine, through its server, when that server runs exec and listed the
/// folder; `None` otherwise (a server from before exec, or a session not
/// listed with its folder), and the tab's Git stays conversation-only.
pub fn session_folder(at: &SessionRef, cx: &App) -> Option<crate::features::backend::Folder> {
    listed_folder(at, |machine| machine.exec, cx)
}

/// Where Memory reads Engram for a tab following `at`: its session's folder
/// on that machine, whose server reads its own Engram, when that server
/// says it does and listed the folder; `None` otherwise (a server from
/// before `engram`, or a session not listed with its folder), and the
/// tab's Memory keeps saying why it shows nothing.
pub fn engram_folder(at: &SessionRef, cx: &App) -> Option<crate::features::backend::Folder> {
    listed_folder(at, |machine| machine.engram, cx)
}

/// Where Files lists for a tab following `at`: its session's folder on
/// that machine, whose server lists and reads its files, read-only, when
/// that server says it does and listed the folder; `None` otherwise, and
/// the tab's Files keeps saying why it shows nothing.
pub fn files_folder(at: &SessionRef, cx: &App) -> Option<crate::features::backend::Folder> {
    listed_folder(at, |machine| machine.files, cx)
}

/// A machine in the list, other than this computer, whose server reads its
/// Engram: one Memory's machine picker offers.
pub struct EngramMachine {
    pub fingerprint: String,
    pub name: String,
    pub runner: Runner,
    /// A folder there to read its Engram for: the first of its sessions'
    /// folders as it listed them, else the first of its shells'; `None`
    /// when it listed neither.
    pub folder: Option<crate::features::backend::Folder>,
}

/// The machines in the list, other than this computer, whose server reads
/// its Engram, in the list's order.
pub fn engram_machines(cx: &App) -> Vec<EngramMachine> {
    let Some(remote) = cx.try_global::<Remote>() else {
        return Vec::new();
    };
    remote
        .machines
        .list
        .iter()
        .filter(|machine| machine.engram && !machine.saved.is_this_machine())
        .map(|machine| {
            let sessions = machine.sessions.iter().filter_map(|s| s.cwd.as_deref());
            let terminals = machine.terminals.iter().flatten().map(|t| t.cwd.as_str());
            let folder = sessions
                .chain(terminals)
                .find(|cwd| !cwd.is_empty())
                .map(|cwd| crate::features::backend::Folder::on(machine.runner.clone(), cwd));
            EngramMachine {
                fingerprint: machine.saved.fingerprint.clone(),
                name: machine.saved.name.clone(),
                runner: machine.runner.clone(),
                folder,
            }
        })
        .collect()
}

/// Whether the machine `runner` reaches is still in the list, that same
/// machine (not one removed and added again), and its server reads its
/// files: `None` once it was removed, so nothing keeps asking a runner no
/// connection serves any more.
pub fn offers_files(runner: &Runner, cx: &App) -> Option<bool> {
    offers(runner, |machine| machine.files, cx)
}

/// Whether the machine `runner` reaches is still in the list, as
/// [`offers_files`] says it, and its server reads its Engram.
pub fn offers_engram(runner: &Runner, cx: &App) -> Option<bool> {
    offers(runner, |machine| machine.engram, cx)
}

/// Whether the machine `runner` reaches is still in the list, as
/// [`offers_files`] says it, and its server runs programs (git) for this app.
pub fn offers_exec(runner: &Runner, cx: &App) -> Option<bool> {
    offers(runner, |machine| machine.exec, cx)
}

/// The folder the shell `id` of the machine whose key is `fingerprint` runs
/// in there, as that machine last listed its shells, while it is in the
/// list; `None` otherwise (removed, or the shell not listed yet).
pub fn terminal_folder(
    fingerprint: &str,
    id: &str,
    cx: &App,
) -> Option<crate::features::backend::Folder> {
    let machine = cx
        .try_global::<Remote>()?
        .machines
        .list
        .iter()
        .find(|machine| machine.saved.fingerprint == fingerprint)?;
    let cwd = &machine
        .terminals
        .as_ref()?
        .iter()
        .find(|terminal| terminal.terminal == id)?
        .cwd;
    (!cwd.is_empty()).then(|| crate::features::backend::Folder::on(machine.runner.clone(), cwd))
}

/// What `can` says of the machine `runner` reaches while it is still in
/// the list, that same machine; `None` once it was removed.
fn offers(runner: &Runner, can: impl Fn(&Machine) -> bool, cx: &App) -> Option<bool> {
    cx.try_global::<Remote>()?
        .machines
        .list
        .iter()
        .find(|machine| machine.runner.is(runner))
        .map(can)
}

/// The machine whose key is `fingerprint` runs what its tabs ask over
/// `connection` from now on (tests: a played machine).
#[cfg(all(test, unix))]
pub(crate) fn run_over(fingerprint: &str, connection: Connection, cx: &mut App) {
    if let Some(machine) = machine(fingerprint, cx) {
        machine.runner.answer_over(connection);
    }
}

/// `at`'s folder on its machine, as that machine listed it; `None` when it
/// didn't. Its past conversations (`/resume`) are that folder's there.
pub fn session_cwd(at: &SessionRef, cx: &App) -> Option<std::path::PathBuf> {
    listed_folder(at, |_| true, cx).map(|folder| folder.path().to_path_buf())
}

/// `at`'s folder on its machine, when the machine `can` and listed it.
fn listed_folder(
    at: &SessionRef,
    can: impl Fn(&Machine) -> bool,
    cx: &App,
) -> Option<crate::features::backend::Folder> {
    let machine = cx
        .try_global::<Remote>()?
        .machines
        .list
        .iter()
        .find(|machine| machine.saved.fingerprint == at.machine)?;
    if !can(machine) {
        return None;
    }
    let cwd = machine
        .sessions
        .iter()
        .find(|session| session.id == at.session)?
        .cwd
        .clone()?;
    Some(crate::features::backend::Folder::on(
        machine.runner.clone(),
        cwd,
    ))
}

/// Whether this machine's server, as it last listed its sessions, still
/// runs `served`: listed, and its agent not stopped on a failure.
pub fn serves(served: Option<&str>, cx: &App) -> bool {
    let Some(served) = served else {
        return false;
    };
    cx.try_global::<Remote>()
        .and_then(|remote| {
            remote
                .machines
                .list
                .iter()
                .find(|machine| machine.saved.is_this_machine())
        })
        .is_some_and(|machine| {
            machine.listed
                && machine.sessions.iter().any(|session| {
                    session.id == served
                        && session.activity != Some(pi_rpc::remote::relay::Activity::Error)
                })
        })
}

/// Put this machine first in the list, connected over `connection` to the
/// server the app ships and having listed `sessions`: what a local tab asks
/// its server goes there.
#[cfg(all(test, unix))]
pub(crate) fn serve_this_machine(connection: Connection, sessions: Vec<SessionInfo>, cx: &mut App) {
    set_this_machine(State::Connected, cx);
    let machine = &mut cx.global_mut::<Remote>().machines.list[0];
    machine.connection = Some(Arc::new(connection));
    machine.close_undo = true;
    machine.list(sessions);
}

/// Add `saved` to the list, connected over `connection` after its server's
/// `hello` and having listed `sessions`: what a tab following one of them
/// asks goes there.
#[cfg(test)]
pub(crate) fn serve_machine(
    saved: Saved,
    connection: Connection,
    hello: &Value,
    sessions: Vec<SessionInfo>,
    cx: &mut App,
) {
    let mut machine = unreached(saved, State::Connected);
    machine.connection = Some(Arc::new(connection));
    machine.close_undo = plain::closes_with_undo(hello);
    machine.terminal_sessions = terminal_capability(&machine.saved, hello);
    machine.os = plain::server_os(hello).map(str::to_string);
    machine.exec = plain::runs_exec(hello);
    machine.engram = plain::runs_engram(hello);
    machine.files = plain::runs_files(hello);
    machine.login = plain::runs_login(hello);
    machine.list(sessions);
    cx.global_mut::<Remote>().machines.list.push(machine);
}

/// The machine whose key is `fingerprint` loses its connection, and with
/// `connection` has it back after its server's `hello`, read as the
/// machine's own loop reads it until it ends.
#[cfg(test)]
pub(crate) fn reconnect(
    fingerprint: &str,
    connection: Option<Connection>,
    hello: &Value,
    cx: &mut App,
) {
    lost(fingerprint, cx);
    if let Some(connection) = connection {
        let connection = Arc::new(connection);
        let incoming = connection.incoming();
        let source = Arc::downgrade(&connection);
        let execs = attached(fingerprint, connection, hello, cx);
        let target = fingerprint.to_string();
        let reading = cx.spawn(async move |cx| {
            serve(&target, &source, incoming, &execs, cx).await;
        });
        if let Some(machine) = machine(fingerprint, cx) {
            machine._follow = reading;
        }
    }
}

/// Run a local tab's agent in this machine's server, started by `launch`
/// in `cwd`, resuming `resume`: the session `served` again when the server
/// still has it (just followed when `attach`, else restarted), a closed one
/// it keeps running hidden too, else a new one. The receiver gets the
/// session's id, or why not.
pub fn start_here(
    served: Option<&str>,
    attach: bool,
    cwd: &str,
    launch: &pi_rpc::remote::relay::Launch,
    resume: Option<&str>,
    cx: &mut App,
) -> Result<async_channel::Receiver<Result<String, String>>, String> {
    if !cx.has_global::<Remote>() {
        return Err(GONE.into());
    }
    let machines = &mut cx.global_mut::<Remote>().machines;
    machines.opens += 1;
    let id = format!("here-{}", machines.opens);
    let machine = machines
        .list
        .iter_mut()
        .find(|machine| machine.saved.is_this_machine())
        .ok_or(GONE)?;
    let connection = machine
        .connection
        .clone()
        .ok_or("this machine's server isn't connected")?;
    let (answer, answered) = async_channel::bounded(1);
    let listed = served.filter(|served| {
        machine.sessions.iter().any(|s| s.id == *served)
            || machine.closed.iter().any(|(closed, _)| closed == served)
    });
    let sent = match listed {
        Some(session) if attach => {
            let _ = answer.try_send(Ok(session.to_string()));
            Ok(())
        }
        Some(session) => {
            // Its error, if any, reaches the tab following it.
            let _ = answer.try_send(Ok(session.to_string()));
            connection.send(&pi_rpc::remote::relay::restart(
                session,
                cwd,
                Some(launch),
                resume,
            ))
        }
        None => {
            machine.starting.insert(id.clone(), answer);
            connection.send(&pi_rpc::remote::relay::open_with(&id, cwd, launch, resume))
        }
    };
    sent.map_err(|err| format!("{err:#}"))?;
    Ok(answered)
}

/// Follow `at` in a tab: what its host sends for it comes on the receiver.
/// Opening a tab attaches immediately while connected. With no connection,
/// the next list decides which followers attach and which defer.
pub fn follow(
    at: &SessionRef,
    cx: &mut App,
) -> Result<(Arc<RemoteSession>, async_channel::Receiver<Incoming>), String> {
    let machine = machine(&at.machine, cx).ok_or(GONE)?;
    let followers = machine.followers();
    if followers.iter().any(|f| f.session() == at.session) {
        return Err(OPEN.into());
    }
    let (follower, incoming) = RemoteSession::new(&at.session);
    let attachment = match &machine.connection {
        Some(connection) => {
            follower.attach(connection.clone());
            Attachment::Sent
        }
        None => {
            follower.lost();
            Attachment::AwaitingList
        }
    };
    machine.followers.push(Follower {
        session: Arc::downgrade(&follower),
        attachment,
    });
    Ok((follower, incoming))
}

/// Connect to `target` the way it was added: over SSH, over the tailnet,
/// as a paired host with its pinned key, or, for this machine, through the
/// server program the app ships with. With its server's `hello` (a paired
/// host's comes over TLS from its pairing host, with the same capabilities
/// and without the machine list's role).
pub(super) fn reach(
    target: &Saved,
    identity: Option<&Identity>,
) -> anyhow::Result<(Connection, Value)> {
    let server = if target.is_this_machine() {
        let (program, env) = super::this_machine_server()?;
        pi_rpc::remote::local::connect(&program, &env, env!("CARGO_PKG_VERSION"))?
    } else if let Some(ssh) = target.ssh() {
        pi_rpc::remote::ssh::connect(&ssh.destination, ssh.port)?
    } else if let Some(tailnet) = target.tailnet() {
        pi_rpc::remote::tailnet::connect(&tailnet.host, tailnet.port)?
    } else {
        let identity = identity.ok_or_else(|| anyhow::anyhow!(NO_DIR))?;
        pi_rpc::remote::connect(&target.host, target.port, &target.fingerprint, identity)?
    };
    Ok(server)
}

fn refused_by_host(reason: &str) -> State {
    let reason = reason.trim_end_matches('.');
    State::Refused(format!("The other machine refused: {reason}."))
}

/// Why reaching `target` failed, in plain words. `pairing`: it was being
/// added, so nothing was saved.
pub(super) fn failure(error: &anyhow::Error, target: &Saved, pairing: bool) -> State {
    // A server's failures (ssh's, the tailnet's) are already in plain
    // words, and name the address.
    if target.is_server() {
        return if error.is::<pi_rpc::remote::Unreachable>() {
            State::Unreachable(format!("{error:#}."))
        } else {
            State::Refused(format!("{error:#}."))
        };
    }
    if error.is::<pi_rpc::remote::Unreachable>() {
        return State::Unreachable(format!(
            "Couldn't reach {}:{}. Check that the other machine is on, hosting and \
             reachable from this network. ({error:#})",
            target.host, target.port
        ));
    }
    if let Some(reason) = error.to_string().strip_prefix("the host refused: ") {
        return match reason {
            "the pairing code is wrong, expired or already used" => State::Refused(BAD_CODE.into()),
            _ => refused_by_host(reason),
        };
    }
    if error
        .root_cause()
        .to_string()
        .ends_with("the host's key does not match the pinned fingerprint")
    {
        return State::Refused(if pairing {
            "The machine that answered isn't the one that made this link: its key \
             doesn't match. Nothing was saved."
                .into()
        } else {
            "The machine that answered isn't the one paired: its key changed. If it was \
             set up again, remove it and pair again."
                .into()
        });
    }
    State::Refused(format!(
        "Couldn't connect to {}:{}: {error:#}.",
        target.host, target.port
    ))
}

/// Add the machine `text` names, as Add a machine's field holds it: pair
/// with it when it is a pairing link, this computer named `device` there;
/// reach its server when it is an SSH or tailnet address. Why not, when it
/// is neither.
pub fn add(text: &str, device: &str, cx: &mut App) {
    if !cx.has_global::<Remote>() {
        return;
    }
    match NewMachine::parse(text) {
        Ok(NewMachine::PairingLink) => pair(text, device, cx),
        Ok(NewMachine::Server(address)) => add_server(&address, cx),
        Err(why) => {
            let machines = &mut cx.global_mut::<Remote>().machines;
            if machines.adding {
                return;
            }
            machines.added = None;
            machines.add_error = Some(why.to_string());
            cx.refresh_windows();
        }
    }
}

/// Pair with the machine whose pairing link is `link`, this computer named
/// `device` there, and save it. A machine paired again keeps its name.
fn pair(link: &str, device: &str, cx: &mut App) {
    let machines = &mut cx.global_mut::<Remote>().machines;
    if machines.adding {
        return;
    }
    machines.added = None;
    let checked = PairingLink::parse(link.trim())
        .map_err(|_| BAD_LINK.to_string())
        .and_then(|link| {
            let device = remote_machines::parse_name(device)
                .map_err(|_| "Enter a name for this computer.".to_string())?;
            Ok((link, device, machines.identity()?))
        });
    let (link, device, identity) = match checked {
        Ok(checked) => checked,
        Err(error) => {
            machines.add_error = Some(error);
            cx.refresh_windows();
            return;
        }
    };
    machines.adding = true;
    machines.add_error = None;
    // The code the other machine's owner checks, shown here while they do.
    let (show, shown) = async_channel::bounded::<String>(1);
    cx.spawn(async move |cx| {
        if let Ok(code) = shown.recv().await {
            cx.update(|cx| {
                let machines = &mut cx.global_mut::<Remote>().machines;
                if machines.adding {
                    machines.confirming = Some(code);
                }
                cx.refresh_windows();
            });
        }
    })
    .detach();
    let pairing = cx.spawn(async move |cx| {
        let paired = {
            let (link, identity) = (link.clone(), identity.clone());
            on_own_thread(move || {
                pi_rpc::remote::pair(&link, &device, &identity, |code| {
                    let _ = show.try_send(code.to_string());
                })
            })
            .await
        };
        let new = Saved {
            name: link.host.clone(),
            host: link.host,
            port: link.port,
            fingerprint: link.fingerprint,
        };
        cx.update(|cx| added(new, identity, paired, cx));
    });
    cx.global_mut::<Remote>().machines._adding = pairing;
    cx.refresh_windows();
}

/// Add the machine at `address` (SSH, or `tailscale://`), which runs
/// `gentle-shell-server`, once this computer reaches it.
fn add_server(address: &ServerAddress, cx: &mut App) {
    let machines = &mut cx.global_mut::<Remote>().machines;
    if machines.adding {
        return;
    }
    machines.added = None;
    let checked = machines
        .identity()
        .map(|identity| (address.machine(), identity));
    let (new, identity) = match checked {
        Ok(checked) => checked,
        Err(error) => {
            machines.add_error = Some(error);
            cx.refresh_windows();
            return;
        }
    };
    // The same address again would only reconnect it, silently.
    let known = machines
        .list
        .iter()
        .find(|known| known.saved.fingerprint == new.fingerprint)
        .map(|known| known.saved.name.clone());
    if let Some(name) = known {
        machines.add_error = None;
        machines.added = Some(format!("{name} is already in your machines."));
        machines.adds += 1;
        cx.refresh_windows();
        return;
    }
    machines.adding = true;
    machines.add_error = None;
    let reaching = cx.spawn(async move |cx| {
        let reached = {
            let (new, identity) = (new.clone(), identity.clone());
            on_own_thread(move || reach(&new, Some(&identity))).await
        };
        cx.update(|cx| added(new, identity, reached, cx));
    });
    cx.global_mut::<Remote>().machines._adding = reaching;
    cx.refresh_windows();
}

/// Reaching `new` to add it ended: save the machine and keep it connected,
/// or say why not.
fn added(
    new: Saved,
    identity: Identity,
    reached: anyhow::Result<(Connection, Value)>,
    cx: &mut App,
) {
    let machines = &mut cx.global_mut::<Remote>().machines;
    machines.adding = false;
    machines.confirming = None;
    let connection = match reached {
        Ok(connection) => connection,
        Err(error) => {
            machines.add_error = Some(match failure(&error, &new, true) {
                State::Unreachable(words) | State::Refused(words) => words,
                State::Connecting | State::Connected => format!("{error:#}"),
            });
            cx.refresh_windows();
            return;
        }
    };
    let saved = machines.change(|list| remote_machines::add(list, new.clone()));
    let (saved, shared) = match saved {
        Ok(list) => {
            let saved = list
                .iter()
                .find(|saved| saved.fingerprint == new.fingerprint)
                .cloned()
                .unwrap_or(new);
            (saved, list)
        }
        Err(error) => {
            machines.add_error = Some(format!(
                "Added, but the machine list couldn't be saved: {error}"
            ));
            cx.refresh_windows();
            return;
        }
    };
    machines.error = None;
    machines.added = Some(format!("Added {}.", saved.name));
    machines.adds += 1;
    share(&shared, cx);
    let fingerprint = saved.fingerprint.clone();
    let mut machine = Machine::follow(saved, Some(identity), Some(connection), cx);
    let list = &mut cx.global_mut::<Remote>().machines.list;
    match list
        .iter_mut()
        .find(|known| known.saved.fingerprint == fingerprint)
    {
        Some(known) => {
            machine.followers = std::mem::take(&mut known.followers);
            *known = machine;
        }
        None => list.push(machine),
    }
    cx.refresh_windows();
}

/// Forget the machine whose key is `fingerprint`: its connection closes.
pub fn remove(fingerprint: &str, cx: &mut App) {
    if !cx.has_global::<Remote>() || fingerprint == remote_machines::THIS_MACHINE {
        return;
    }
    let machines = &mut cx.global_mut::<Remote>().machines;
    match machines.change(|list| list.retain(|saved| saved.fingerprint != fingerprint)) {
        Ok(list) => {
            // The host removed: the list is this computer's alone again.
            if machines.host.as_deref() == Some(fingerprint) {
                machines.set_host(None);
            }
            share(&list, cx);
            let machines = &mut cx.global_mut::<Remote>().machines;
            machines.error = None;
            machines.added = None;
            for machine in &mut machines.list {
                if machine.saved.fingerprint == fingerprint {
                    for follower in machine.followers() {
                        follower.end(GONE.into());
                    }
                }
            }
            machines
                .list
                .retain(|machine| machine.saved.fingerprint != fingerprint);
        }
        Err(error) => machines.error = Some(error),
    }
    cx.refresh_windows();
}

/// Call the machine whose key is `fingerprint` `name`, or say why `name`
/// can't be one. A save that fails is kept in the list's error.
pub fn rename(fingerprint: &str, name: &str, cx: &mut App) -> Result<(), &'static str> {
    let name = remote_machines::parse_name(name)?;
    if !cx.has_global::<Remote>() || fingerprint == remote_machines::THIS_MACHINE {
        return Ok(());
    }
    let machines = &mut cx.global_mut::<Remote>().machines;
    let saved = machines.change(|list| {
        if let Some(saved) = list.iter_mut().find(|s| s.fingerprint == fingerprint) {
            saved.name = name.clone();
        }
    });
    match saved {
        Ok(list) => {
            share(&list, cx);
            let machines = &mut cx.global_mut::<Remote>().machines;
            machines.error = None;
            if let Some(machine) = machines
                .list
                .iter_mut()
                .find(|machine| machine.saved.fingerprint == fingerprint)
            {
                machine.saved.name = name;
            }
        }
        Err(error) => machines.error = Some(error),
    }
    cx.refresh_windows();
    Ok(())
}

/// The machines saved in `file`; none when it doesn't exist yet.
fn read(dir: &Path, file: &str) -> Result<Vec<Saved>, String> {
    let path = dir.join(file);
    match std::fs::read_to_string(&path) {
        Ok(text) => remote_machines::parse(&text).map_err(|e| format!("{} is {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(format!("Couldn't read {}: {e}", path.display())),
    }
}

/// Save `list` in `file` atomically: a temp file renamed over it.
fn write(dir: &Path, file: &str, list: &[Saved]) -> Result<(), String> {
    let path = dir.join(file);
    let temp = dir.join(format!(".{file}.{}.tmp", std::process::id()));
    let written = std::fs::create_dir_all(dir)
        .and_then(|()| std::fs::write(&temp, remote_machines::to_text(list)))
        .and_then(|()| std::fs::rename(&temp, &path));
    written.map_err(|e| {
        let _ = std::fs::remove_file(&temp);
        format!("Couldn't save {}: {e}", path.display())
    })
}
