//! The session relay's messages: what a paired device and its host say over
//! a [`super::Connection`] after `hello`, in protocol version
//! [`super::PROTOCOL_VERSION`]. A session is one of the host's agent tabs;
//! the relay forwards its own RPC records (Pi's events, UI requests and
//! responses) and translates only ids.
//!
//! A device sends:
//!
//! - `{"type":"list"}`: the host answers `sessions`.
//! - With `"idleTimeout": true` ([`supports_idle_timeout`]), the machine's
//!   owner may read `{"type":"idle_timeout","id":"…"}` or add `"seconds"`
//!   to set it. Both answer `idle_timeout` with `id` and `seconds`.
//! - To a headless server whose `hello` says `"botDefinitions": true`
//!   ([`supports_bot_definitions`]), the machine's owner may send
//!   `{"type":"bot_create","id":"…","bot":{"name":"…","instructions":"…","cwd":"…"}}`
//!   or `{"type":"bot_list","id":"…"}`. The server answers `bot_created`
//!   with one `bot`, or `bots` with an array of `bots`, respectively,
//!   and echoes the request id. Each definition adds a separate server-issued
//!   `id`. Neither request starts a session or submits an assignment.
//! - With `"botDelete": true` ([`supports_bot_delete`]), the owner may send
//!   `{"type":"bot_delete","id":"…","botId":"…"}`; the server answers
//!   `bot_deleted` (`id`, `botId`) once the bot is gone, or refuses while one
//!   of its assignments is being launched or its delivery is unconfirmed.
//!   Session conversations are never deleted.
//! - With `"botActivations": true`, the owner may set a daily work rule with
//!   `bot_activation_daily_set` (`id`, `botId`, `daily`), read it back with
//!   `bot_activation_daily_get` (`id`, `botId`); both answer
//!   `bot_activation_daily`. A rule may name a `time` and `days` on the
//!   machine's clock, which a newer server's read answer carries as `clock`
//!   ([`MachineClock`]). It may admit a work
//!   occurrence with `bot_activation_event` (`id`, `botId`, `workKey`,
//!   `occurrenceId`, `text`). See the integrations docs for the shared
//!   occurrence keys. These only configure or queue work, never execute it.
//! - With `"botAssignments": true` ([`supports_bot_assignments`]), the same
//!   owner may send `{"type":"bot_assignment_submit","id":"…","botId":"…","submissionId":"…","text":"…"}`
//!   or `{"type":"bot_assignment_list","id":"…","botId":"…"}`. The server
//!   echoes `id` in `bot_assignment_submitted` (one `assignment`) or
//!   `bot_assignments` (`botId` and its `assignments`). Within one bot,
//!   a valid replay of `submissionId` returns the original assignment.
//!   Intake only records the work as queued; neither operation runs it.
//!   A server with `botAssignmentRuns` adds `runs` to `bot_assignments`:
//!   each assignment's run, as `bot_assignment_status` reads it, plus the
//!   live session's `activity`; listing still starts nothing.
//! - With `"botAssignmentReplies": true`, the owner may append plain text to
//!   an existing queued assignment with `bot_assignment_reply_append`
//!   (`id`, `botId`, `assignmentId`, `replyId`, `text`) or read it with
//!   `bot_assignment_reply_list` (`id`, `botId`, `assignmentId`). The server
//!   echoes `id` in `bot_assignment_reply_appended` (one `reply`) or
//!   `bot_assignment_replies` (`botId`, `assignmentId`, ordered `replies`).
//!   A valid retry of the same reply id for that bot and assignment returns
//!   the original reply. Replies do not change the legacy assignment record,
//!   answer an approval, or start or deliver work.
//! - `{"type":"attach","session":"…"}`: the host sends `snapshot`, then an
//!   `event` for each record the session's backend writes, in order.
//! - `{"type":"detach","session":"…"}`: the host answers `detached`.
//! - `{"type":"request","session":"…","id":"…","command":{…}}`: any RPC
//!   command of an attached session; the host answers `response` with the
//!   device's `id`. Answers to questions go in `answer`, Desktop channel
//!   requests in `desktop`, and a `/gentle:desktop` prompt is refused.
//!   A `/gentle-ui:event` prompt is tagged per attachment, so its outcome
//!   reaches only the client that sent it.
//! - `{"type":"desktop","session":"…","id":"…","payload":"…"}`: one Gentle
//!   Desktop request (the JSON document a `/gentle:desktop` prompt carries)
//!   to an attached session. The host tags its `requestId` per attachment
//!   and sends the prompt, answering `response` with the device's `id`; the
//!   widget record that answers it reaches only this attachment, with its
//!   `requestId` back as sent. Another client's answers never reach it.
//! - `{"type":"answer","session":"…","id":"…","confirmed":true}` (or
//!   `"value":"…"`, or `"cancelled":true`): answers the attached session's
//!   question `id`. The first answer wins, from any client.
//! - `{"type":"open","id":"…","cwd":"…"}`: start a session in the host's
//!   folder `cwd`; the host answers `opened` with the device's `id`. The
//!   host (`gentle-shell-server`) starts an agent there. A client on its
//!   own machine (its local endpoint) may add
//!   `"launch":{"env":[["GENTLE_UI_MODE","full"]],"systemPrompt":"…","extensions":["…"],"path":["…"]}`
//!   ([`Launch`]: variables from [`LAUNCH_ENV`] only, never others; the
//!   app's instructions, Pi extensions and toolchain folders, on top of the
//!   server's own choice of `gentle-shell`), and `"resume":"<conversation
//!   file>"` (`--session`).
//! - `{"type":"restart","session":"…","cwd":"…"}` (with `launch` and
//!   `resume` as in `open`), to a server: stop the session's agent and start
//!   it again, in `cwd`, under the same id. Attached clients get `detached`
//!   and attach again for the new agent's snapshot.
//! - `{"type":"close","session":"…"}`: stop the session's agent; every
//!   device attached to it gets `detached`. To a server whose `hello` says
//!   `"closeUndo": true` ([`super::plain::closes_with_undo`]), with
//!   `"undo":<seconds>` (1 to [`MAX_UNDO_SECS`]): its agent keeps running
//!   that long, listed `closed` and no longer saved, and attaching to it
//!   meanwhile undoes the close; otherwise it stops when the time ends.
//! - `{"type":"browse","id":"…","path":"…"}`: list the host's folder `path`
//!   (`~` or empty is the account's home); the host answers `folder` with
//!   the device's `id`, so a device can pick where to `open`.
//! - To a server whose `hello` says `"exec": true`
//!   ([`super::plain::runs_exec`]), from the machine's owner only (its own
//!   programs, SSH, a paired device, its owner over the tailnet):
//!   `{"type":"exec","id":"…","cwd":"/abs/folder","argv":["git","status"],"env":{"NAME":"value"},"timeoutMs":30000}`
//!   ([`Exec`]; `env` and `timeoutMs` optional): run `argv[0]`, found on
//!   the login PATH the server starts agents with, directly (never through
//!   a shell; on Windows a `.cmd` or `.bat` runs through `cmd.exe`, as Rust
//!   starts batch files) with the rest as its arguments, in `cwd`, with `env` added.
//!   The host answers `exec_result` or `exec_error` with the device's `id`;
//!   each runs on its own, so several may be in flight while the
//!   connection's other messages go on. Past `timeoutMs` (default
//!   [`EXEC_TIMEOUT_MS`], at most [`EXEC_MAX_TIMEOUT_MS`]) it is stopped,
//!   with what it started, and so it is when the client's connection
//!   closes (it left, or was revoked).
//! - To a server whose `hello` says `"terminalSessions": true`
//!   ([`super::plain::supports_terminal_sessions`]: a Linux or macOS one),
//!   from the same clients `exec` is for, refused alike: terminals that
//!   outlive the connection. `{"type":"terminal_open","id":"…","cwd":"/abs/folder","rows":24,"cols":80}`
//!   starts the account's shell there (`cwd` may be `~`), answered
//!   `terminal_opened` with its `terminal` id; `terminal_list` is answered
//!   `terminals`; `terminal_attach`, `terminal_input` (`data` base64),
//!   `terminal_resize` and `terminal_close` name the `terminal`. Its output
//!   comes as `terminal_output` (base64 `data`) to the one client attached,
//!   and `terminal_exit` when its shell ends.
//! - To a server whose `hello` says `"engram": true`
//!   ([`super::plain::runs_engram`]), from the same clients `exec` is for,
//!   refused alike: `{"type":"engram","id":"…","read":{"kind":"recent","project":"shop","limit":61}}`
//!   reads the machine's own Engram ([`EngramRead`]: one of the five reads
//!   the app's Memory makes, `project` (with `cwd`), `recent`, `search`
//!   (with `q`), `observation` (with `id`) or `projects` (the list of
//!   projects); `project` absent reads every project). Nothing else: no writes, no other path. The server asks its
//!   Engram over HTTP (`ENGRAM_URL`, else loopback on `ENGRAM_PORT` or
//!   7437, with `ENGRAM_HTTP_TOKEN`) and answers `engram_result`, or
//!   `error` when it couldn't ask.
//! - To a server whose `hello` says `"files": true`
//!   ([`super::plain::runs_files`]), from the same clients `exec` is for,
//!   refused alike, two reads of its machine's files for a remote tab's
//!   Files, and nothing else (no write, create, rename or delete):
//!   `{"type":"fs_list","id":"…","path":"/abs/folder","showIgnored":false}`
//!   lists one folder level as the app's tree does ([`listing::list_dir`]:
//!   `.gitignore` and the other ignore files honored unless `showIgnored`,
//!   which lists ignored entries marked, never `.git`), answered
//!   `fs_list_result`; `{"type":"fs_read","id":"…","path":"/abs/file","limit":65536}`
//!   reads up to `limit` bytes (at most [`FS_READ_LIMIT`]; `0` reads only
//!   its stamp) of a file, never a folder, answered `fs_read_result`. A
//!   path that can't be read (a folder that can't be listed, a FIFO, a
//!   device or a socket, which a read is never opened on) is answered
//!   `error`.
//! - To a server whose `hello` says `"login": true`
//!   ([`super::plain::runs_login`]), from the same clients `exec` is for,
//!   refused alike: sign in to model providers on that machine, as the
//!   app's Sign in does here, on the machine's own `auth.json`.
//!   `{"type":"login_open","id":"…"}` starts the machine's own sign-in
//!   helper (`login-helper.mjs`, [`crate::LoginHelper`]), answered
//!   `login_opened`; `{"type":"login_input","id":"…","request":{"type":"list"}}`
//!   gives it one request ([`crate::LoginRequest`]: `list`, `login` with
//!   `provider` and `authType`, `logout` with `provider`, `response` with
//!   the prompt's `id` and `value`, `cancel_prompt` with `id`, `cancel`);
//!   `{"type":"login_close","id":"…"}` stops it. At most
//!   [`LOGIN_HELPERS_LIMIT`] per client, one per `id`; one that hears
//!   nothing from its client for [`LOGIN_IDLE_MS`] is stopped, and so is
//!   every one of a client whose connection closes.
//! - To a server, from a client on its own machine only, its pairing host
//!   (paired devices, a phone's way in): `{"type":"host"}` asks how it
//!   stands and `{"type":"host","enabled":true,"address":"0.0.0.0","port":47470}`
//!   sets it ([`HostSetting`]), answered `hosting`;
//!   `{"type":"pair","id":"…","reach":"<host name>"}` mints a one-time code,
//!   answered `pairing`; `{"type":"devices"}` and
//!   `{"type":"revoke","key":"…"}` are answered `devices`;
//!   `{"type":"confirm","key":"…"}` admits the device asking to pair (the
//!   one `hosting` names, once the owner saw it show the same code) and
//!   `{"type":"deny","key":"…"}` refuses it; every local client gets the
//!   `hosting` that follows. `{"type":"tailnet"}` asks whether it listens
//!   on the machine's tailnet addresses and `{"type":"tailnet","enabled":true}`
//!   switches that on or off, kept across restarts, answered `hosting`.
//!   `{"type":"web"}` asks how phone access stands (the host's HTTP
//!   endpoint for the phone, on loopback, behind `tailscale serve`) and
//!   `{"type":"web","enabled":true,"port":47472}` switches it, the port
//!   optional, kept across restarts; answered `hosting`, whose `web` is
//!   [`WebStatus`].
//! - To a server, from its own machine's clients or its owner over the
//!   tailnet only, the notification channels it sends through besides Web
//!   Push: `{"type":"notify"}` asks how they stand and
//!   `{"type":"notify","ntfy":{"url":"https://ntfy.sh/<topic>","token":"…"}}`
//!   sets ntfy ([`NtfySetting`]; `"ntfy":null` switches it off), both
//!   answered `notify` ([`NotifyStatus`]: the access token is never sent
//!   back, only whether one is kept); `{"type":"notify_test","channel":"ntfy"}`
//!   (or `"push"`, every subscribed phone) sends a test, answered
//!   `notify_tested` with whether it went and why not ([`notify_tested`]).
//! - To a server, the machine list it keeps as the host ([`MachineList`]),
//!   read by any client but a paired device and changed only by the
//!   machine's own programs or its owner over the tailnet:
//!   `{"type":"make_host","machines":[…]}`
//!   makes it the host with that list (machines as the app saves them:
//!   `name`, `host`, `port`, `fingerprint`); `{"type":"machines"}` reads the
//!   list and `{"type":"put_machines","machines":[…]}` replaces it, on the
//!   host only; `{"type":"step_down","host":"<address>"}` tells the host
//!   another machine is the host now, at that address. Each is answered
//!   `machines`, which every client but paired devices also gets on a
//!   change.
//!
//! The host sends:
//!
//! - `{"type":"sessions","sessions":[{"id":"…","title":"…"}]}`: on `list`,
//!   changes. A server's entries also carry `cwd`, `state` ([`Activity`]),
//!   `since` (Unix milliseconds the state began), for `error`, `error`,
//!   `restored` while a session it brought back after a restart hasn't run,
//!   and `closed` while one closed with `undo` waits to stop.
//! - `{"type":"opened","id":"…","session":"…"}`: the session `open` `id`
//!   started, listed before this.
//! - `{"type":"folder","id":"…","path":"…","entries":[{"name":"…","dir":true,"repo":false}]}`:
//!   what `browse` `id` found: the folder's absolute path (with `/`
//!   between its parts, on any system) and its entries, at most
//!   [`FOLDER_LIMIT`].
//! - `{"type":"snapshot","session":"…","messages":[…],"state":{…},"questions":[…]}`:
//!   the backend's `get_messages` and `get_state` data and the open
//!   questions (`extension_ui_request` records).
//! - `{"type":"event","session":"…","record":{…}}`
//! - `{"type":"response","session":"…","id":"…","record":{…}}`: the
//!   backend's response record, its `id` the device's.
//! - `{"type":"resolved","session":"…","id":"…"}`: a question was answered,
//!   or ended unanswered (its timeout passed, or its run was aborted).
//! - `{"type":"detached","session":"…","reason":"…"}`: on `detach`, when the
//!   session closes or its backend stops, when a hibernated session wakes for
//!   a client whose forwarder could not be started (it is let go of instead of
//!   staying attached to nothing), and when the host stops.
//! - `{"type":"exec_result","id":"…","code":0,"stdout":"…","stderr":"…","truncated":false}`:
//!   how exec `id` ended ([`ExecOutput`]): its exit code (`null` when a
//!   signal ended it) and what it printed, read as UTF-8 with invalid bytes
//!   replaced, each stream cut at [`EXEC_OUTPUT_LIMIT`] bytes as sent;
//!   `truncated` says a stream isn't all the program printed: one was cut
//!   there, couldn't be read, or was still held open by a process it left
//!   running when it ended.
//! - `{"type":"exec_error","id":"…","error":"…"}`: why exec `id` didn't run
//!   or finish: its folder isn't one, its program isn't found or can't
//!   start, it ran past its time, or this client isn't the machine's owner.
//! - `{"type":"engram_result","id":"…","status":200,"body":{…}}`: what
//!   Engram answered engram read `id` ([`EngramAnswer`]): its HTTP status and
//!   its JSON body, left out when the body wasn't JSON.
//! - `{"type":"fs_list_result","id":"…","entries":[{"name":"src","isDir":true,"hidden":false,"ignored":false}],"truncated":false}`:
//!   folders first, then files, at most [`FOLDER_LIMIT`] ([`FsEntry`]);
//!   `truncated` when the folder has more ([`FsListing`]; an older server
//!   leaves it out).
//! - `{"type":"fs_read_result","id":"…","len":1234,"modified":1765000000000,"data":"…","truncated":false}`:
//!   the file's size, when it was last written (Unix ms, `null` when the
//!   system doesn't say) and its first bytes, base64; `truncated` when
//!   they aren't all of it ([`FsFile`]).
//! - `{"type":"login_opened","id":"…"}`: the sign-in helper `id` runs;
//!   `{"type":"login_message","id":"…","message":{…}}` is one of its
//!   messages as it wrote it ([`crate::LoginMessage`]: `ready`,
//!   `providers`, `prompt`, `prompt_dismissed`, `event`, `done`, `error`;
//!   a line longer than [`LOGIN_LINE_LIMIT`] isn't relayed);
//!   `{"type":"login_closed","id":"…"}` once it ended (closed, idle, or
//!   it exited). Read with [`parse_login_reply`].
//! - `{"type":"error","message":"…"}`, with the `session` and `id` of the
//!   message it refuses when it has them; nothing changed.
//! - `{"type":"machines","host":true,"hostMoved":null,"machines":[…]}`:
//!   a server's machine list while it is the host; not the host, an empty
//!   list and, once it stepped down, where the host moved (`hostMoved`).
//! - `{"type":"refused","reason":"…"}`: the host can't serve this
//!   connection (it could not read its device list to check this device
//!   is still paired); it closes the connection, and nothing the device sent
//!   is handled. Connecting again may succeed.

use crate::UiAnswer;
use crate::desktop_rpc::{MAX_REQUEST_BYTES, PROMPT_COMMAND};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};

pub mod listing;

/// The longest session or request id a device may send.
const ID_LIMIT: usize = 256;

/// The longest folder a device may ask a session to start in.
const PATH_LIMIT: usize = 4096;

/// The most entries a `folder` or an `fs_list_result` lists.
pub const FOLDER_LIMIT: usize = 5_000;

/// The most bytes of a file an `fs_read` reads: the file pane's soft size
/// limit, so what it opens at once comes whole, in one relay line.
pub const FS_READ_LIMIT: u64 = 8 * 1024 * 1024;

/// The longest list of variables, extensions or folders a launch carries.
const LAUNCH_LIMIT: usize = 64;

/// The most machines a host's machine list holds.
pub const MACHINES_LIMIT: usize = 256;

/// The longest a server keeps a closed session's agent running so the
/// close can be undone (`close` with `undo`).
pub const MAX_UNDO_SECS: u64 = 600;

/// The longest `exec` id.
const EXEC_ID_LIMIT: usize = 64;

/// The most arguments, the program included, an `exec` runs with.
const EXEC_ARGS_LIMIT: usize = 4096;

/// The most variables an `exec` adds.
const EXEC_ENV_LIMIT: usize = 256;

/// The most sign-in helpers (`login_open`) one client may have open on a
/// server at once.
pub const LOGIN_HELPERS_LIMIT: usize = 2;

/// How long a sign-in helper runs with nothing from its client
/// (`login_input`) before the server stops it: long enough to finish a
/// sign-in in the browser.
pub const LOGIN_IDLE_MS: u64 = 30 * 60 * 1000;

/// The longest line of a sign-in helper's output a server relays
/// (`login_message`); a longer one is skipped.
pub const LOGIN_LINE_LIMIT: usize = 1024 * 1024;

/// The longest answer (`response`'s `value`: a key, a code, a URL) a client
/// may give a sign-in helper.
pub const LOGIN_VALUE_LIMIT: usize = 64 * 1024;

/// How long a server waits for its Engram to answer an `engram` read.
pub const ENGRAM_TIMEOUT_MS: u64 = 8_000;

/// The most observations an `engram` read may ask for.
pub const ENGRAM_LIMIT: usize = 10_000;

/// How long an `exec` may run when it doesn't say.
pub const EXEC_TIMEOUT_MS: u64 = 30_000;

/// The longest an `exec` may ask to run.
pub const EXEC_MAX_TIMEOUT_MS: u64 = 600_000;

/// The most of each stream an `exec_result` carries, in bytes as sent
/// (JSON-escaped): both fit in one relay line with room to spare.
pub const EXEC_OUTPUT_LIMIT: usize = 8 * 1024 * 1024;

/// How long a closed tab's session keeps running hidden in its server, so
/// reopening the tab brings it back as it was.
pub const UNDO_CLOSE_SECS: u64 = 300;

/// The variables a local tab's agent may be given (`launch.env`), as the
/// app sets them per tab: its Agent UI mode, where design pages open, the
/// canvas it works on, and the app's instance record. Any other is refused:
/// never `NODE_OPTIONS`, `LD_PRELOAD` or the like. The app's tests check
/// they match its own names.
pub const LAUNCH_ENV: [&str; 4] = [
    "GENTLE_UI_MODE",
    "GENTLE_DESIGN_OPEN_BROWSER",
    "GENTLE_CANVAS_FILE",
    "GENTLE_SHELL_GPUI_INSTANCE",
];

/// The generative UI's event prompt (`gentle_core::genui::EVENT_COMMAND`,
/// which this crate can't depend on: the app's tests check the two match).
pub const UI_EVENT_COMMAND: &str = "/gentle-ui:event";

/// The widget the generative UI's extension answers an event with
/// (`gentle_core::genui::OUTCOME_WIDGET`): `{"id", "version", "ok", …}`,
/// with the event's `reply` back when it had one.
pub const UI_OUTCOME_WIDGET: &str = "gentle-ui.outcome";

/// What a local tab adds to the agent the server starts for it: variables
/// from [`LAUNCH_ENV`], and the app's own launch options
/// ([`crate::LaunchOptions`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Launch {
    pub env: Vec<(String, String)>,
    pub system_prompt: Option<String>,
    pub extensions: Vec<String>,
    pub path: Vec<String>,
}

impl Launch {
    /// The launch options to resolve `gentle-shell` with.
    pub fn options(&self) -> crate::LaunchOptions {
        crate::LaunchOptions {
            extra_path: self.path.iter().map(PathBuf::from).collect(),
            system_prompt: self.system_prompt.as_ref().map(PathBuf::from),
            extensions: self.extensions.iter().map(PathBuf::from).collect(),
        }
    }

    pub fn to_json(&self) -> Value {
        json!({
            "env": self.env.iter().map(|(k, v)| json!([k, v])).collect::<Vec<_>>(),
            "systemPrompt": self.system_prompt,
            "extensions": self.extensions,
            "path": self.path,
        })
    }

    /// A launch as sent; why not, otherwise.
    pub fn parse(value: &Value) -> Result<Self, String> {
        let text = |value: &Value, what: &str| match value.as_str() {
            Some(text) if !text.is_empty() && text.len() <= PATH_LIMIT => Ok(text.to_string()),
            _ => Err(format!(
                "a launch's {what} must be text of 1 to {PATH_LIMIT} bytes"
            )),
        };
        let list = |field: &str| match value.get(field).filter(|list| !list.is_null()) {
            None => Ok(&[][..]),
            Some(Value::Array(list)) if list.len() <= LAUNCH_LIMIT => Ok(list.as_slice()),
            Some(_) => Err(format!(
                "a launch's {field} must be a list of up to {LAUNCH_LIMIT} entries"
            )),
        };
        let env = list("env")?
            .iter()
            .map(|pair| match pair.as_array().map(Vec::as_slice) {
                Some([key, value]) => {
                    let key = text(key, "variable")?;
                    if !LAUNCH_ENV.contains(&key.as_str()) {
                        return Err(format!("{key} is not a variable an agent may be given"));
                    }
                    let value = value
                        .as_str()
                        .filter(|v| v.len() <= PATH_LIMIT)
                        .ok_or(format!(
                            "a launch's value must be text of up to {PATH_LIMIT} bytes"
                        ))?;
                    Ok((key, value.to_string()))
                }
                _ => Err("a launch's env entries are [name, value]".to_string()),
            })
            .collect::<Result<_, _>>()?;
        let texts = |field: &str, what: &str| -> Result<Vec<String>, String> {
            list(field)?.iter().map(|item| text(item, what)).collect()
        };
        Ok(Self {
            env,
            system_prompt: match value.get("systemPrompt").filter(|p| !p.is_null()) {
                None => None,
                Some(prompt) => Some(text(prompt, "system prompt")?),
            },
            extensions: texts("extensions", "extension")?,
            path: texts("path", "folder")?,
        })
    }
}

/// A message from a device, validated.
#[derive(Debug, Clone)]
pub enum DeviceMessage {
    List,
    IdleTimeout {
        id: String,
        seconds: Option<u64>,
    },
    BotCreate {
        id: String,
        bot: BotSpec,
    },
    BotList {
        id: String,
    },
    BotDelete {
        id: String,
        bot_id: String,
    },
    BotActivationDailySet {
        id: String,
        bot_id: String,
        daily: Option<BotDailyActivation>,
    },
    BotActivationDailyGet {
        id: String,
        bot_id: String,
    },
    BotActivationEvent {
        id: String,
        bot_id: String,
        work_key: String,
        occurrence_id: String,
        text: String,
    },
    BotAssignmentSubmit {
        id: String,
        bot_id: String,
        submission_id: String,
        text: String,
    },
    BotAssignmentList {
        id: String,
        bot_id: String,
    },
    BotAssignmentRun {
        id: String,
        bot_id: String,
        assignment_id: String,
        start: bool,
    },
    BotAssignmentReplyAppend {
        id: String,
        reply: BotAssignmentReply,
    },
    BotAssignmentReplyList {
        id: String,
        bot_id: String,
        assignment_id: String,
    },
    Attach {
        session: String,
    },
    Detach {
        session: String,
    },
    /// `command` has a `type` and no `id`.
    Request {
        session: String,
        id: String,
        command: Value,
    },
    Answer {
        session: String,
        id: String,
        answer: UiAnswer,
    },
    /// `payload` is a JSON object with a text `requestId`.
    Desktop {
        session: String,
        id: String,
        payload: String,
        pure_read: bool,
    },
    /// `cwd` is not empty; the host checks it is a folder.
    Open {
        id: String,
        cwd: String,
        launch: Option<Launch>,
        resume: Option<String>,
    },
    /// As `Open`, for a session the server already has.
    Restart {
        session: String,
        cwd: String,
        launch: Option<Launch>,
        resume: Option<String>,
    },
    /// `path` may be empty: the home.
    Browse {
        id: String,
        path: String,
    },
    /// `undo`: seconds the agent keeps running, hidden, before it stops.
    Close {
        session: String,
        undo: Option<u64>,
    },
    /// Put a session that has nothing to do to sleep: its agent stops, its
    /// conversation stays, and it stays listed, hibernated, until a client
    /// attaches to it or writes to it (`hibernate`).
    Hibernate {
        session: String,
    },
    TerminalList {
        id: String,
    },
    TerminalOpen {
        id: String,
        cwd: String,
        rows: u16,
        cols: u16,
    },
    TerminalAttach {
        id: String,
        terminal: String,
    },
    /// `data` carries base64 text; the parser does not decode it.
    TerminalInput {
        id: String,
        terminal: String,
        data: String,
    },
    TerminalResize {
        id: String,
        terminal: String,
        rows: u16,
        cols: u16,
    },
    TerminalClose {
        id: String,
        terminal: String,
    },
    /// `None` asks how the pairing host stands.
    Host {
        setting: Option<HostSetting>,
    },
    /// `reach` is the address or host name devices dial.
    Pair {
        id: String,
        reach: String,
    },
    Devices,
    Revoke {
        key: String,
    },
    /// Confirm (`confirmed`) or deny the device with `key` asking to pair.
    Decide {
        key: String,
        confirmed: bool,
    },
    /// `None` asks whether the server listens on the tailnet.
    Tailnet {
        enabled: Option<bool>,
    },
    /// Phone access: both `None` asks how it stands.
    Web {
        enabled: Option<bool>,
        port: Option<u16>,
    },
    /// Each machine an object with `name`, `host`, `port` and `fingerprint`.
    MakeHost {
        machines: Vec<Value>,
    },
    Machines,
    PutMachines {
        machines: Vec<Value>,
    },
    /// `host`: where the machine made host is reached.
    StepDown {
        host: String,
    },
    /// Notification channels: `None` asks how they stand, `Some(None)`
    /// switches ntfy off, `Some(Some(_))` sets it.
    Notify {
        ntfy: Option<Option<NtfySetting>>,
    },
    /// Send a test through `channel`.
    NotifyTest {
        channel: NotifyChannel,
    },
    /// Run a program on the server's machine.
    Exec {
        id: String,
        exec: Exec,
    },
    /// Read the server's machine's Engram.
    Engram {
        id: String,
        read: EngramRead,
    },
    /// List a folder of the server's machine, as the app's tree does.
    FsList {
        id: String,
        path: String,
        show_ignored: bool,
    },
    /// Read up to `limit` bytes of a file of the server's machine.
    FsRead {
        id: String,
        path: String,
        limit: u64,
    },
    /// Start the server's machine's sign-in helper, as `id`.
    LoginOpen {
        id: String,
    },
    /// Give sign-in helper `id` one request.
    LoginInput {
        id: String,
        request: crate::LoginRequest,
    },
    /// Stop sign-in helper `id`.
    LoginClose {
        id: String,
    },
}

const BOT_NAME_LIMIT: usize = 128;
const BOT_INSTRUCTIONS_LIMIT: usize = 8192;
/// Cap a machine's definition list so it fits in one relay reply.
pub const BOT_LIMIT: usize = 128;
/// A full list after JSON escaping (up to 6 bytes per input byte), with room
/// for record keys and bot IDs. The server bounds reads of the stored array.
pub const BOT_LIST_BYTES_LIMIT: usize =
    BOT_LIMIT * (6 * (BOT_NAME_LIMIT + BOT_INSTRUCTIONS_LIMIT + PATH_LIMIT) + 128) + 2;

/// The fields a client can set. Instructions are text, not permissions.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct BotSpec {
    pub name: String,
    pub instructions: String,
    pub cwd: String,
}

impl BotSpec {
    /// The three fields a client can set, validated once for every writer
    /// that hands an agent a new private bot.
    pub fn parse(value: &Value) -> Result<Self, String> {
        let text = |field: &str, limit: usize| {
            value[field]
                .as_str()
                .filter(|text| !text.trim().is_empty() && text.len() <= limit)
        };
        Ok(Self {
            name: text("name", BOT_NAME_LIMIT)
                .filter(|name| !name.chars().any(char::is_control))
                .ok_or(format!(
                    "name must be nonblank text of up to {BOT_NAME_LIMIT} bytes without control characters"
                ))?
                .to_string(),
            instructions: text("instructions", BOT_INSTRUCTIONS_LIMIT)
                .filter(|instructions| !instructions.contains('\0'))
                .ok_or(format!(
                    "instructions must be nonblank text of up to {BOT_INSTRUCTIONS_LIMIT} bytes without NUL"
                ))?
                .to_string(),
            cwd: bot_workspace(value["cwd"].as_str().unwrap_or_default())?,
        })
    }
}

/// Validate the workspace text, not the client's filesystem. The owning
/// server resolves it and also checks that the resolved path fits.
pub fn bot_workspace(cwd: &str) -> Result<String, String> {
    if !cwd.trim().is_empty() && cwd.len() <= PATH_LIMIT && !cwd.contains('\0') {
        Ok(cwd.to_string())
    } else {
        Err(format!(
            "cwd must be text of 1 to {PATH_LIMIT} bytes without NUL"
        ))
    }
}

/// A definition on its owning server. Its id is not a request or session id.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct BotDefinition {
    pub id: String,
    #[serde(flatten)]
    pub spec: BotSpec,
}

/// An ID issued by the server's saved session or private bot stores.
pub fn saved_id(id: &str) -> bool {
    id.len() == 16
        && id
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

impl BotDefinition {
    fn parse(value: &Value) -> Option<Self> {
        let id = value["id"].as_str()?;
        if value.as_object()?.len() != 4 || !saved_id(id) {
            return None;
        }
        Some(Self {
            id: id.into(),
            spec: BotSpec::parse(value).ok()?,
        })
    }
}

/// Read a complete list, never a partial one: invalid or repeated records
/// make the whole list invalid.
pub fn parse_bot_definitions(value: &Value) -> Option<Vec<BotDefinition>> {
    let list = value.as_array()?;
    if list.len() > BOT_LIMIT {
        return None;
    }
    let definitions = list
        .iter()
        .map(BotDefinition::parse)
        .collect::<Option<Vec<_>>>()?;
    let mut ids = std::collections::HashSet::with_capacity(definitions.len());
    definitions
        .iter()
        .all(|bot| ids.insert(&bot.id))
        .then_some(definitions)
}

/// Whether this server offers private definition requests on this connection.
pub fn supports_bot_definitions(hello: &Value) -> bool {
    hello["botDefinitions"] == true
}

pub fn bot_create(id: &str, bot: &BotSpec) -> Value {
    json!({"type": "bot_create", "id": id, "bot": bot})
}

pub fn bot_list(id: &str) -> Value {
    json!({"type": "bot_list", "id": id})
}

pub fn supports_bot_delete(hello: &Value) -> bool {
    hello["botDelete"] == true
}

pub fn bot_deleted(id: &str, bot_id: &str) -> Value {
    json!({"type": "bot_deleted", "id": id, "botId": bot_id})
}

pub fn bot_created(id: &str, bot: &BotDefinition) -> Value {
    json!({"type": "bot_created", "id": id, "bot": bot})
}

pub fn bots(id: &str, list: &[BotDefinition]) -> Value {
    json!({"type": "bots", "id": id, "bots": list})
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BotReply {
    Created(BotDefinition),
    List(Vec<BotDefinition>),
}

/// The answer to request `id`, or `None` for another message.
pub fn parse_bot_reply(message: &Value, id: &str) -> Option<Result<BotReply, String>> {
    if message["id"].as_str() != Some(id) {
        return None;
    }
    Some(match message["type"].as_str()? {
        "bot_created" => BotDefinition::parse(&message["bot"])
            .map(BotReply::Created)
            .ok_or_else(|| "the server sent an invalid bot definition".into()),
        "bots" => parse_bot_definitions(&message["bots"])
            .map(BotReply::List)
            .ok_or_else(|| "the server sent an invalid bot list".into()),
        "error" => Err(refusal(message)),
        _ => return None,
    })
}

const ASSIGNMENT_TEXT_LIMIT: usize = 8192;
/// A full history fits in one relay reply without evicting older work.
pub const BOT_ASSIGNMENT_LIMIT: usize = 128;
/// Bound storage reads, allowing for JSON escaping and record metadata.
pub const BOT_ASSIGNMENT_BYTES_LIMIT: usize =
    BOT_ASSIGNMENT_LIMIT * (6 * (ASSIGNMENT_TEXT_LIMIT + ID_LIMIT) + 128) + 2;

fn valid_assignment_text(text: &str) -> bool {
    !text.trim().is_empty() && text.len() <= ASSIGNMENT_TEXT_LIMIT && !text.contains('\0')
}

fn assignment_text(message: &Value) -> Result<String, String> {
    message["text"]
        .as_str()
        .filter(|text| valid_assignment_text(text))
        .map(str::to_string)
        .ok_or_else(|| {
            format!("text must be nonblank text of up to {ASSIGNMENT_TEXT_LIMIT} bytes without NUL")
        })
}

fn private_bot_id(message: &Value) -> Result<String, String> {
    message["botId"]
        .as_str()
        .filter(|bot_id| saved_id(bot_id))
        .map(str::to_string)
        .ok_or_else(|| "botId must be a private bot id".into())
}

fn private_assignment_id(message: &Value) -> Result<String, String> {
    message["assignmentId"]
        .as_str()
        .filter(|assignment_id| saved_id(assignment_id))
        .map(str::to_string)
        .ok_or_else(|| "assignmentId must be a private bot assignment id".into())
}

/// The owner's single optional daily rule for a bot.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BotDailyActivation {
    pub work_key: String,
    pub text: String,
    /// `HH:MM` on the bot machine's clock; without it, 00:00 UTC.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub time: Option<String>,
    /// The weekdays it runs, ascending, 0 being Sunday; without it, every day.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub days: Option<Vec<u8>>,
}

impl BotDailyActivation {
    /// Validate the same fields when reading the request or the saved rule.
    pub fn parse(daily: &Value) -> Result<Self, String> {
        if !daily.as_object().is_some_and(|fields| {
            fields.contains_key("workKey")
                && fields.contains_key("text")
                && fields
                    .keys()
                    .all(|key| matches!(key.as_str(), "workKey" | "text" | "time" | "days"))
        }) {
            return Err(
                "daily must be null or contain workKey and text, and optionally time and days"
                    .into(),
            );
        }
        let time = daily
            .get("time")
            .map(|time| {
                time.as_str()
                    .filter(|time| minute_of_day(time).is_some())
                    .map(str::to_string)
                    .ok_or("time must be HH:MM, from 00:00 to 23:59")
            })
            .transpose()?;
        let days = daily
            .get("days")
            .map(|days| {
                days.as_array()
                    .and_then(|days| {
                        days.iter()
                            .map(|day| day.as_u64().filter(|day| *day < 7).map(|day| day as u8))
                            .collect::<Option<Vec<u8>>>()
                    })
                    .filter(|days| !days.is_empty() && days.windows(2).all(|w| w[0] < w[1]))
                    .ok_or("days must be weekdays from 0 (Sunday) to 6, ascending, at least one")
            })
            .transpose()?;
        if days.is_some() && time.is_none() {
            return Err("days needs a time".into());
        }
        Ok(Self {
            work_key: activation_key(daily, "workKey")?,
            text: assignment_text(daily)?,
            time,
            days,
        })
    }
}

/// The minutes since midnight of an `HH:MM` time of day.
pub fn minute_of_day(time: &str) -> Option<u32> {
    let (hour, minute) = time.split_once(':')?;
    let part = |text: &str, limit: u32| {
        (text.len() == 2 && text.bytes().all(|b| b.is_ascii_digit()))
            .then(|| text.parse::<u32>().ok())
            .flatten()
            .filter(|value| *value < limit)
    };
    Some(part(hour, 24)? * 60 + part(minute, 60)?)
}

/// A bot machine's clock as its server read a rule: its local `HH:MM` and
/// how far that is from UTC.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MachineClock {
    pub time: String,
    pub utc_offset_minutes: i32,
}

impl MachineClock {
    pub fn parse(clock: &Value) -> Option<Self> {
        let fields = clock.as_object().filter(|fields| fields.len() == 2)?;
        let time = fields
            .get("time")?
            .as_str()
            .filter(|t| minute_of_day(t).is_some())?;
        let offset = fields.get("utcOffsetMinutes")?.as_i64()?;
        Some(Self {
            time: time.to_string(),
            utc_offset_minutes: i32::try_from(offset).ok().filter(|o| o.abs() <= 24 * 60)?,
        })
    }
}

fn activation_key(message: &Value, field: &str) -> Result<String, String> {
    message[field]
        .as_str()
        .filter(|key| {
            (1..=64).contains(&key.len())
                && key
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        })
        .map(str::to_string)
        .ok_or_else(|| {
            format!("{field} must be 1 to 64 ASCII letters, digits, dots, underscores or hyphens")
        })
}

/// Work recorded by a bot's owning server, separate from a session.
#[derive(Debug, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct BotAssignment {
    pub id: String,
    pub bot_id: String,
    pub submission_id: String,
    pub text: String,
    pub state: AssignmentState,
}

impl BotAssignment {
    /// A record must be complete and belong to the bot whose history was read.
    pub fn valid_for(&self, bot_id: &str) -> bool {
        self.bot_id == bot_id
            && saved_id(&self.id)
            && !self.submission_id.is_empty()
            && self.submission_id.len() <= ID_LIMIT
            && valid_assignment_text(&self.text)
    }
}

/// Intake records work but does not execute it.
#[derive(Debug, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum AssignmentState {
    Queued,
}

pub fn supports_bot_assignments(hello: &Value) -> bool {
    hello["botAssignments"] == true
}

pub fn supports_bot_assignment_runs(hello: &Value) -> bool {
    hello["botAssignmentRuns"] == true
}

pub fn bot_assignment_submitted(id: &str, assignment: &BotAssignment) -> Value {
    json!({"type": "bot_assignment_submitted", "id": id, "assignment": assignment})
}

pub fn bot_assignments(id: &str, bot_id: &str, assignments: &[BotAssignment]) -> Value {
    json!({"type": "bot_assignments", "id": id, "botId": bot_id, "assignments": assignments})
}

/// Maximum retained replies across all assignments of one bot.
pub const BOT_ASSIGNMENT_REPLY_LIMIT: usize = 128;
/// A bounded on-disk read and a full list both allow for worst-case JSON escaping.
pub const BOT_ASSIGNMENT_REPLY_BYTES_LIMIT: usize =
    BOT_ASSIGNMENT_REPLY_LIMIT * (6 * (ASSIGNMENT_TEXT_LIMIT + ID_LIMIT) + 128) + 2;

/// A separately stored reply; legacy assignment records never carry it.
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct BotAssignmentReply {
    pub bot_id: String,
    pub assignment_id: String,
    pub reply_id: String,
    pub text: String,
}

impl BotAssignmentReply {
    pub fn valid_for(&self, bot_id: &str) -> bool {
        self.bot_id == bot_id
            && saved_id(&self.assignment_id)
            && !self.reply_id.is_empty()
            && self.reply_id.len() <= ID_LIMIT
            && valid_assignment_text(&self.text)
    }
}

pub fn bot_assignment_reply_appended(id: &str, reply: &BotAssignmentReply) -> Value {
    json!({"type": "bot_assignment_reply_appended", "id": id, "reply": reply})
}

pub fn bot_assignment_replies(
    id: &str,
    bot_id: &str,
    assignment_id: &str,
    replies: &[BotAssignmentReply],
) -> Value {
    json!({"type": "bot_assignment_replies", "id": id, "botId": bot_id,
        "assignmentId": assignment_id, "replies": replies})
}

/// `login_open`, to a server: start its sign-in helper as `id`.
pub fn login_open(id: &str) -> Value {
    json!({"type": "login_open", "id": id})
}

/// `login_input`, to a server: give its sign-in helper `id` `request`.
pub fn login_input(id: &str, request: &crate::LoginRequest) -> Value {
    json!({"type": "login_input", "id": id, "request": request.to_json()})
}

/// `login_close`, to a server: stop its sign-in helper `id`.
pub fn login_close(id: &str) -> Value {
    json!({"type": "login_close", "id": id})
}

/// `login_opened`: sign-in helper `id` runs.
pub fn login_opened(id: &str) -> Value {
    json!({"type": "login_opened", "id": id})
}

/// `login_message`: sign-in helper `id` wrote `message`.
pub fn login_message(id: &str, message: &Value) -> Value {
    json!({"type": "login_message", "id": id, "message": message})
}

/// `login_closed`: sign-in helper `id` ended.
pub fn login_closed(id: &str) -> Value {
    json!({"type": "login_closed", "id": id})
}

/// What a server said of a sign-in helper ([`parse_login_reply`]).
#[derive(Debug, Clone, PartialEq)]
pub enum LoginReply {
    /// It runs (`login_opened`).
    Opened,
    /// One of its messages (`login_message`).
    Message(crate::LoginMessage),
    /// It ended (`login_closed`).
    Closed,
    /// Why it didn't start, or a request to it was refused (`error`).
    Refused(String),
}

/// What `message` says of sign-in helper `id`; `None` when it is about
/// something else, or a `login_message` that isn't one of the helper's.
pub fn parse_login_reply(message: &Value, id: &str) -> Option<LoginReply> {
    if message["id"].as_str() != Some(id) {
        return None;
    }
    Some(match message["type"].as_str()? {
        "login_opened" => LoginReply::Opened,
        "login_message" => LoginReply::Message(crate::login::parse_message(&message["message"])?),
        "login_closed" => LoginReply::Closed,
        "error" => LoginReply::Refused(refusal(message)),
        _ => return None,
    })
}

/// `request`, a request to a sign-in helper ([`crate::LoginRequest`]),
/// checked: one of its six types with the fields it needs, a `provider` of
/// 1 to [`ID_LIMIT`] bytes without NUL, an answer of at most
/// [`LOGIN_VALUE_LIMIT`] bytes. Why not, never repeating what it carries.
fn login_request(request: &Value) -> Result<crate::LoginRequest, String> {
    use crate::LoginRequest;
    let provider = || match request["provider"].as_str() {
        Some(provider)
            if !provider.is_empty() && provider.len() <= ID_LIMIT && !provider.contains('\0') =>
        {
            Ok(provider.to_string())
        }
        _ => Err(format!(
            "a sign-in's provider must be text of 1 to {ID_LIMIT} bytes without NUL characters"
        )),
    };
    let prompt = || {
        request["id"]
            .as_u64()
            .ok_or_else(|| "a prompt's id must be a whole number".to_string())
    };
    Ok(match request["type"].as_str() {
        Some("list") => LoginRequest::List,
        Some("login") => LoginRequest::Login {
            provider: provider()?,
            oauth: match request["authType"].as_str() {
                Some("oauth") => true,
                Some("api_key") => false,
                _ => return Err("authType must be \"oauth\" or \"api_key\"".into()),
            },
        },
        Some("logout") => LoginRequest::Logout {
            provider: provider()?,
        },
        Some("response") => LoginRequest::Answer {
            id: prompt()?,
            value: match request["value"].as_str() {
                Some(value) if value.len() <= LOGIN_VALUE_LIMIT => value.to_string(),
                _ => {
                    return Err(format!(
                        "an answer must be text of at most {LOGIN_VALUE_LIMIT} bytes"
                    ));
                }
            },
        },
        Some("cancel_prompt") => LoginRequest::CancelPrompt { id: prompt()? },
        Some("cancel") => LoginRequest::Cancel,
        _ => {
            return Err(
                "request must be list, login, logout, response, cancel_prompt or cancel".into(),
            );
        }
    })
}

/// One entry of an `fs_list_result`, as the app's tree draws it
/// ([`listing::Entry`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FsEntry {
    pub name: String,
    pub is_dir: bool,
    /// A dotfile.
    pub hidden: bool,
    /// Matched by an ignore file (listed only when asked for).
    pub ignored: bool,
}

/// What an `fs_list` listed of a folder ([`fs_list_result`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FsListing {
    /// Its first entries, at most [`FOLDER_LIMIT`].
    pub entries: Vec<FsEntry>,
    /// It has more than `entries`.
    pub truncated: bool,
}

/// What an `fs_read` read of a file ([`fs_read_result`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FsFile {
    /// Its size, all of it.
    pub len: u64,
    /// When it was last written, in Unix milliseconds, when the system says.
    pub modified: Option<u64>,
    /// Its first bytes, up to the read's `limit`.
    pub data: Vec<u8>,
    /// `data` isn't all of it.
    pub truncated: bool,
}

/// `fs_list`, to a server: list its folder `path`, answered under `id`.
pub fn fs_list(id: &str, path: &str, show_ignored: bool) -> Value {
    json!({"type": "fs_list", "id": id, "path": path, "showIgnored": show_ignored})
}

/// `fs_list_result`: the entries `fs_list` `id` found, at most
/// [`FOLDER_LIMIT`], `truncated` when there were more.
pub fn fs_list_result(id: &str, entries: &[FsEntry]) -> Value {
    let truncated = entries.len() > FOLDER_LIMIT;
    let entries: Vec<Value> = entries
        .iter()
        .take(FOLDER_LIMIT)
        .map(|e| json!({"name": e.name, "isDir": e.is_dir, "hidden": e.hidden, "ignored": e.ignored}))
        .collect();
    json!({"type": "fs_list_result", "id": id, "entries": entries, "truncated": truncated})
}

/// `fs_read`, to a server: read up to `limit` bytes of its file `path`,
/// answered under `id`.
pub fn fs_read(id: &str, path: &str, limit: u64) -> Value {
    json!({"type": "fs_read", "id": id, "path": path, "limit": limit})
}

/// `fs_read_result`: what `fs_read` `id` read.
pub fn fs_read_result(id: &str, file: &FsFile) -> Value {
    json!({"type": "fs_read_result", "id": id, "len": file.len, "modified": file.modified,
        "data": BASE64.encode(&file.data), "truncated": file.truncated})
}

/// What `message` says of an `fs_list`, when it is an `fs_list_result` or
/// an `error`: the entries (those without a name skipped) and whether the
/// folder has more, or why there are none.
pub fn parse_fs_list_answer(message: &Value) -> Option<Result<FsListing, String>> {
    Some(match message["type"].as_str()? {
        "fs_list_result" => message["entries"]
            .as_array()
            .map(|entries| FsListing {
                entries: entries
                    .iter()
                    .take(FOLDER_LIMIT)
                    .filter_map(|e| {
                        Some(FsEntry {
                            name: e["name"].as_str().filter(|n| !n.is_empty())?.to_string(),
                            is_dir: e["isDir"].as_bool().unwrap_or(false),
                            hidden: e["hidden"].as_bool().unwrap_or(false),
                            ignored: e["ignored"].as_bool().unwrap_or(false),
                        })
                    })
                    .collect(),
                truncated: message["truncated"] == true || entries.len() > FOLDER_LIMIT,
            })
            .ok_or_else(|| MALFORMED.to_string()),
        "error" => Err(refusal(message)),
        _ => return None,
    })
}

/// What `message` says of an `fs_read`, when it is an `fs_read_result` or
/// an `error`: what was read, or why nothing was.
pub fn parse_fs_read_answer(message: &Value) -> Option<Result<FsFile, String>> {
    Some(match message["type"].as_str()? {
        "fs_read_result" => (|| {
            Some(FsFile {
                len: message["len"].as_u64()?,
                modified: message["modified"].as_u64(),
                data: BASE64.decode(message["data"].as_str()?).ok()?,
                truncated: message["truncated"].as_bool()?,
            })
        })()
        .ok_or_else(|| MALFORMED.to_string()),
        "error" => Err(refusal(message)),
        _ => return None,
    })
}

/// Why an answer couldn't be read.
const MALFORMED: &str = "the server's answer was malformed";

/// What an `error` answer says, or that it said nothing.
fn refusal(message: &Value) -> String {
    message["message"]
        .as_str()
        .unwrap_or("the server gave no reason")
        .to_string()
}

/// `message[field]` as a path on the server's machine: absolute, of 1 to
/// [`PATH_LIMIT`] bytes, without NUL characters.
fn absolute_path(message: &Value, field: &str) -> Result<String, String> {
    match message[field].as_str() {
        Some(path)
            if !path.is_empty()
                && path.len() <= PATH_LIMIT
                && !path.contains('\0')
                && Path::new(path).is_absolute() =>
        {
            Ok(path.to_string())
        }
        _ => Err(format!(
            "{field} must be an absolute path of 1 to {PATH_LIMIT} bytes without NUL characters"
        )),
    }
}

/// One of the reads the app's Memory makes of Engram (`engram`), and only
/// those: each is one `GET` on Engram's HTTP API ([`Self::path`]).
/// `project: None` reads every project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngramRead {
    /// The project Engram assigns to the folder `cwd`.
    Project { cwd: String },
    /// The `limit` newest observations.
    Recent {
        project: Option<String>,
        limit: usize,
    },
    /// The best `limit` matches of `query`.
    Search {
        query: String,
        project: Option<String>,
        limit: usize,
    },
    /// One observation.
    Observation { id: i64 },
    /// Every project, with its memory count.
    Projects,
}

impl EngramRead {
    /// The path and query Engram's HTTP API answers it at.
    pub fn path(&self) -> String {
        let scope = |project: &Option<String>| match project {
            Some(project) => format!("project={}", encode(project)),
            None => "all_projects=true".into(),
        };
        match self {
            Self::Project { cwd } => format!("/project/current?cwd={}", encode(cwd)),
            Self::Recent { project, limit } => {
                format!("/observations/recent?{}&limit={limit}", scope(project))
            }
            Self::Search {
                query,
                project,
                limit,
            } => format!(
                "/search?q={}&{}&limit={limit}",
                encode(query),
                scope(project)
            ),
            Self::Observation { id } => format!("/observations/{id}"),
            Self::Projects => "/projects".into(),
        }
    }

    /// As sent in `engram`'s `read`.
    pub fn to_json(&self) -> Value {
        let mut read = match self {
            Self::Project { cwd } => json!({"kind": "project", "cwd": cwd}),
            Self::Recent { limit, .. } => json!({"kind": "recent", "limit": limit}),
            Self::Search { query, limit, .. } => {
                json!({"kind": "search", "q": query, "limit": limit})
            }
            Self::Observation { id } => json!({"kind": "observation", "id": id}),
            Self::Projects => json!({"kind": "projects"}),
        };
        if let Self::Recent {
            project: Some(project),
            ..
        }
        | Self::Search {
            project: Some(project),
            ..
        } = self
        {
            read["project"] = json!(project);
        }
        read
    }

    /// `read`, checked: why not, when it isn't one of the five.
    fn parse(read: &Value) -> Result<Self, String> {
        let text = |field: &str, limit: usize| match read[field].as_str() {
            Some(text) if !text.is_empty() && text.len() <= limit && !text.contains('\0') => {
                Ok(text.to_string())
            }
            _ => Err(format!(
                "{field} must be text of 1 to {limit} bytes without NUL characters"
            )),
        };
        // Engram names a project after its folder or repository, so one
        // may be as long as a folder.
        let project = || match read.get("project").filter(|p| !p.is_null()) {
            None => Ok(None),
            Some(_) => text("project", PATH_LIMIT).map(Some),
        };
        let limit = || {
            read["limit"]
                .as_u64()
                .and_then(|limit| usize::try_from(limit).ok())
                .filter(|limit| (1..=ENGRAM_LIMIT).contains(limit))
                .ok_or(format!(
                    "limit must be a whole number from 1 to {ENGRAM_LIMIT}"
                ))
        };
        match read["kind"].as_str() {
            Some("project") => Ok(Self::Project {
                cwd: text("cwd", PATH_LIMIT)?,
            }),
            Some("recent") => Ok(Self::Recent {
                project: project()?,
                limit: limit()?,
            }),
            Some("search") => Ok(Self::Search {
                query: text("q", PATH_LIMIT)?,
                project: project()?,
                limit: limit()?,
            }),
            Some("observation") => Ok(Self::Observation {
                id: read["id"]
                    .as_i64()
                    .filter(|id| *id > 0)
                    .ok_or("id must be a whole number above 0")?,
            }),
            Some("projects") => Ok(Self::Projects),
            _ => Err(
                "read must be one of project, recent, search, observation or projects, as an object with its kind"
                    .into(),
            ),
        }
    }
}

/// `value` percent-encoded for a URL's query: all but unreserved
/// characters.
fn encode(value: &str) -> String {
    value
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// What Engram answered an `engram` read (`engram_result`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngramAnswer {
    /// Its HTTP status.
    pub status: u16,
    /// Its body; `None` when it wasn't JSON.
    pub body: Option<Value>,
}

/// `engram`, to a server: read its Engram, answered under `id`.
pub fn engram(id: &str, read: &EngramRead) -> Value {
    json!({"type": "engram", "id": id, "read": read.to_json()})
}

/// `engram_result`: what Engram answered engram read `id`.
pub fn engram_result(id: &str, answer: &EngramAnswer) -> Value {
    let mut message = json!({"type": "engram_result", "id": id, "status": answer.status});
    if let Some(body) = &answer.body {
        message["body"] = body.clone();
    }
    message
}

/// What `message` says of an `engram` read, when it is an `engram_result`
/// or an `error`: Engram's answer, or why there is none.
pub fn parse_engram_answer(message: &Value) -> Option<Result<EngramAnswer, String>> {
    Some(match message["type"].as_str()? {
        "engram_result" => message["status"]
            .as_u64()
            .and_then(|status| u16::try_from(status).ok())
            .map(|status| EngramAnswer {
                status,
                body: message.get("body").cloned(),
            })
            .ok_or_else(|| "the server's answer was malformed".to_string()),
        "error" => Err(message["message"]
            .as_str()
            .unwrap_or("the server gave no reason")
            .to_string()),
        _ => return None,
    })
}

/// A program to run on a server's machine (`exec`): `argv[0]` with the
/// rest as its arguments, never through a shell (but for a Windows `.cmd`
/// or `.bat`, which runs through `cmd.exe`), in `cwd` (absolute), with
/// `env` added, for at most `timeout_ms` (else [`EXEC_TIMEOUT_MS`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Exec {
    pub cwd: String,
    pub argv: Vec<String>,
    pub env: Vec<(String, String)>,
    pub timeout_ms: Option<u64>,
}

impl Exec {
    /// How long it may run.
    pub fn timeout(&self) -> std::time::Duration {
        std::time::Duration::from_millis(self.timeout_ms.unwrap_or(EXEC_TIMEOUT_MS))
    }

    /// `message`'s exec, checked: why not, otherwise.
    fn parse(message: &Value) -> Result<Self, String> {
        let no_nul = |text: &str| !text.contains('\0');
        let cwd = match message["cwd"].as_str() {
            Some(cwd)
                if !cwd.is_empty()
                    && cwd.len() <= PATH_LIMIT
                    && no_nul(cwd)
                    && Path::new(cwd).is_absolute() =>
            {
                cwd.to_string()
            }
            _ => {
                return Err(format!(
                    "cwd must be an absolute folder of 1 to {PATH_LIMIT} bytes"
                ));
            }
        };
        let argv: Option<Vec<String>> = message["argv"]
            .as_array()
            .filter(|argv| (1..=EXEC_ARGS_LIMIT).contains(&argv.len()))
            .and_then(|argv| {
                argv.iter()
                    .map(|arg| arg.as_str().filter(|arg| no_nul(arg)).map(str::to_string))
                    .collect()
            })
            .filter(|argv: &Vec<String>| !argv[0].is_empty());
        let argv = argv.ok_or(format!(
            "argv must be a list of 1 to {EXEC_ARGS_LIMIT} texts without NUL characters, the program first and not empty"
        ))?;
        let env = match message.get("env").filter(|env| !env.is_null()) {
            None => Some(Vec::new()),
            Some(Value::Object(env)) if env.len() <= EXEC_ENV_LIMIT => env
                .iter()
                .map(|(name, value)| {
                    let name_ok = !name.is_empty() && !name.contains('=') && no_nul(name);
                    match value.as_str() {
                        Some(value) if name_ok && no_nul(value) => {
                            Some((name.clone(), value.to_string()))
                        }
                        _ => None,
                    }
                })
                .collect(),
            Some(_) => None,
        };
        let env = env.ok_or(format!(
            "env must be an object of up to {EXEC_ENV_LIMIT} variables: each name not empty and without = or NUL, each value text without NUL"
        ))?;
        let timeout_ms = match message.get("timeoutMs").filter(|t| !t.is_null()) {
            None => None,
            Some(ms) => Some(
                ms.as_u64()
                    .filter(|ms| (1..=EXEC_MAX_TIMEOUT_MS).contains(ms))
                    .ok_or(format!(
                        "timeoutMs must be a whole number of milliseconds from 1 to {EXEC_MAX_TIMEOUT_MS}"
                    ))?,
            ),
        };
        Ok(Self {
            cwd,
            argv,
            env,
            timeout_ms,
        })
    }
}

/// How an `exec` ended (`exec_result`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExecOutput {
    /// Its exit code; `None` when a signal ended it.
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    /// A stream isn't all the program printed: it was longer than
    /// [`EXEC_OUTPUT_LIMIT`] and was cut, reading it failed, or a process
    /// the program left running still held it open when it ended.
    pub truncated: bool,
}

/// `exec`, to a server: run `exec` there, answered under `id`.
pub fn exec(id: &str, exec: &Exec) -> Value {
    let mut message = json!({"type": "exec", "id": id, "cwd": exec.cwd, "argv": exec.argv});
    if !exec.env.is_empty() {
        let env: Map<String, Value> = exec
            .env
            .iter()
            .map(|(name, value)| (name.clone(), json!(value)))
            .collect();
        message["env"] = Value::Object(env);
    }
    if let Some(ms) = exec.timeout_ms {
        message["timeoutMs"] = json!(ms);
    }
    message
}

/// `exec_result`: how exec `id` ended.
pub fn exec_result(id: &str, output: &ExecOutput) -> Value {
    json!({"type": "exec_result", "id": id, "code": output.code, "stdout": output.stdout,
        "stderr": output.stderr, "truncated": output.truncated})
}

/// `exec_error`: why exec `id` didn't run or finish.
pub fn exec_error(id: &str, error: &str) -> Value {
    json!({"type": "exec_error", "id": id, "error": error})
}

/// The id `message` answers and its outcome, when it answers an exec:
/// `exec_result`, `exec_error`, or an `error` (a malformed exec, or a
/// server from before exec) carrying an id. `None` for anything else.
pub fn parse_exec_answer(message: &Value) -> Option<(String, Result<ExecOutput, String>)> {
    let id = message["id"].as_str()?.to_string();
    let outcome = match message["type"].as_str()? {
        "exec_result" => {
            let text = |field: &str| message[field].as_str().map(str::to_string);
            let code = match &message["code"] {
                Value::Null => Some(None),
                code => code.as_i64().and_then(|c| i32::try_from(c).ok()).map(Some),
            };
            match (
                code,
                text("stdout"),
                text("stderr"),
                message["truncated"].as_bool(),
            ) {
                (Some(code), Some(stdout), Some(stderr), Some(truncated)) => Ok(ExecOutput {
                    code,
                    stdout,
                    stderr,
                    truncated,
                }),
                _ => Err("the server's answer was malformed".to_string()),
            }
        }
        "exec_error" => Err(message["error"]
            .as_str()
            .unwrap_or("the server gave no reason")
            .to_string()),
        "error" => Err(message["message"]
            .as_str()
            .unwrap_or("the server gave no reason")
            .to_string()),
        _ => return None,
    };
    Some((id, outcome))
}

/// Whether a server's pairing host listens, and where.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostSetting {
    pub enabled: bool,
    pub address: std::net::IpAddr,
    pub port: u16,
}

impl HostSetting {
    pub fn to_json(&self) -> Value {
        json!({"enabled": self.enabled, "address": self.address.to_string(), "port": self.port})
    }

    pub fn parse(value: &Value) -> Result<Self, String> {
        Ok(Self {
            enabled: value["enabled"]
                .as_bool()
                .ok_or("a host setting needs enabled")?,
            address: value["address"]
                .as_str()
                .and_then(|address| address.parse().ok())
                .ok_or("a host setting needs an IP address")?,
            port: value["port"]
                .as_u64()
                .and_then(|port| u16::try_from(port).ok())
                .filter(|port| *port != 0)
                .ok_or("a host setting needs a port of 1 to 65535")?,
        })
    }
}

/// How a server's pairing host stands (`hosting`): its setting, where it
/// listens while it does, and why not when it should and can't; the device
/// asking to pair, while one waits for the owner; and its tailnet listener,
/// while it is switched on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hosting {
    pub setting: HostSetting,
    pub listening: Option<std::net::SocketAddr>,
    pub error: Option<String>,
    pub request: Option<super::PairingRequest>,
    pub tailnet: Option<TailnetStatus>,
}

/// A server's tailnet listener, switched on (`hosting`'s `tailnetOn`):
/// while it listens with a MagicDNS name, the address it is reached at
/// there (`tailscale://<name>:<port>`, `hosting`'s `tailnet`), or why it
/// doesn't listen (`tailnetError`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TailnetStatus {
    pub address: Option<String>,
    pub error: Option<String>,
}

/// Phone access, as `hosting`'s `web` says it: switched on or off, on
/// which loopback port, and why it doesn't serve although it is on (this
/// machine isn't the host, the port is taken); while it serves, the secret
/// path `prefix` `tailscale serve` forwards to (told only to local clients).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebStatus {
    pub on: bool,
    pub port: u16,
    pub error: Option<String>,
    pub prefix: String,
}

impl WebStatus {
    pub fn to_json(&self) -> Value {
        json!({"on": self.on, "port": self.port, "error": self.error, "prefix": self.prefix})
    }

    /// A `hosting` message's `web`; `None` from a server without it.
    pub fn parse(hosting: &Value) -> Option<Self> {
        let web = &hosting["web"];
        Some(Self {
            on: web["on"].as_bool()?,
            port: web["port"]
                .as_u64()
                .and_then(|port| u16::try_from(port).ok())?,
            error: web["error"].as_str().map(str::to_string),
            prefix: web["prefix"].as_str().unwrap_or_default().to_string(),
        })
    }
}

/// ntfy as the host sends through it: a topic's URL, on ntfy.sh or a
/// self-hosted server, and its access token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NtfySetting {
    /// `https://<server>/<topic>`.
    pub url: String,
    /// `None` keeps the token saved for this same URL (`token` left out);
    /// `Some(None)` sends none (`null` or empty); `Some(Some(_))` replaces it.
    pub token: Option<Option<String>>,
}

/// The longest ntfy URL a client may set.
const NTFY_URL_LIMIT: usize = 2048;
/// The longest ntfy access token a client may set.
const NTFY_TOKEN_LIMIT: usize = 256;

impl NtfySetting {
    /// `{"url": …, "token"?: …}`, as a client sends it; why not, otherwise.
    pub fn parse(value: &Value) -> Result<Self, String> {
        let url = value["url"]
            .as_str()
            .map(str::trim)
            .filter(|url| is_ntfy_url(url))
            .ok_or("ntfy's url must be an https URL with a topic, as https://ntfy.sh/<topic>")?;
        let token = match value.get("token") {
            None => None,
            Some(Value::Null) => Some(None),
            Some(Value::String(token)) if token.trim().is_empty() => Some(None),
            Some(Value::String(token))
                if token.trim().len() <= NTFY_TOKEN_LIMIT
                    && token.trim().chars().all(|c| c.is_ascii_graphic()) =>
            {
                Some(Some(token.trim().to_string()))
            }
            Some(_) => {
                return Err(format!(
                    "ntfy's token must be text of up to {NTFY_TOKEN_LIMIT} letters, digits or symbols"
                ));
            }
        };
        Ok(Self {
            url: url.to_string(),
            token,
        })
    }

    fn to_json(&self) -> Value {
        let mut value = json!({"url": self.url});
        if let Some(token) = &self.token {
            value["token"] = json!(token);
        }
        value
    }
}

/// `https://<server>/<topic>`, visible characters only, no fragment.
fn is_ntfy_url(url: &str) -> bool {
    let Some((server, topic)) = url
        .strip_prefix("https://")
        .and_then(|rest| rest.split_once('/'))
    else {
        return false;
    };
    // No credentials in the URL (they go in the token, never echoed), and a
    // topic before any query.
    let path = topic.split('?').next().unwrap_or_default();
    url.len() <= NTFY_URL_LIMIT
        && !server.is_empty()
        && !server.contains('@')
        && !path.trim_matches('/').is_empty()
        && url.chars().all(|c| c.is_ascii_graphic() && c != '#')
}

/// A channel the host notifies through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotifyChannel {
    /// Web Push, to the phones that subscribed.
    Push,
    Ntfy,
}

impl NotifyChannel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Push => "push",
            Self::Ntfy => "ntfy",
        }
    }

    fn parse(text: Option<&str>) -> Option<Self> {
        match text? {
            "push" => Some(Self::Push),
            "ntfy" => Some(Self::Ntfy),
            _ => None,
        }
    }
}

/// How a server's notification channels stand (`notify`): ntfy's URL and
/// whether a token is kept for it (the token itself is never sent), and how
/// many phones subscribed to Web Push.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NotifyStatus {
    pub ntfy: Option<NtfyStatus>,
    pub push_phones: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NtfyStatus {
    pub url: String,
    pub token_set: bool,
}

/// A server's machine list (`machines`): the list while it is the host
/// (`host`); not the host, none, and where the host moved once it stepped
/// down.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MachineList {
    pub host: bool,
    pub moved: Option<String>,
    pub machines: Vec<Value>,
}

impl DeviceMessage {
    /// Validate a message from a client: every field it needs, with its
    /// type; why not, otherwise.
    pub fn parse(message: &Value) -> Result<Self, String> {
        let kind = message["type"].as_str().ok_or("a message needs a type")?;
        Ok(match kind {
            "list" => Self::List,
            "idle_timeout" => Self::IdleTimeout {
                id: id(message, "id")?,
                seconds: message
                    .get("seconds")
                    .map(|seconds| {
                        seconds
                            .as_u64()
                            .ok_or("seconds must be a non-negative integer")
                    })
                    .transpose()?,
            },
            "bot_create" => {
                let id = id(message, "id")?;
                if !message.as_object().is_some_and(|fields| fields.len() == 3)
                    || message.get("bot").is_none()
                {
                    return Err("bot_create accepts only type, id and bot".into());
                }
                let bot = &message["bot"];
                if !bot.as_object().is_some_and(|fields| {
                    fields.len() == 3
                        && ["name", "instructions", "cwd"]
                            .iter()
                            .all(|key| fields.contains_key(*key))
                }) {
                    return Err("bot must contain only name, instructions and cwd".into());
                }
                Self::BotCreate {
                    id,
                    bot: BotSpec::parse(bot)?,
                }
            }
            "bot_list" => {
                let id = id(message, "id")?;
                if !message.as_object().is_some_and(|fields| fields.len() == 2) {
                    return Err("bot_list accepts only type and id".into());
                }
                Self::BotList { id }
            }
            "bot_delete" => {
                let request_id = id(message, "id")?;
                let bot_id = private_bot_id(message)?;
                if message.as_object().expect("message has a type").len() != 3 {
                    return Err("bot_delete accepts only type, id and botId".into());
                }
                Self::BotDelete {
                    id: request_id,
                    bot_id,
                }
            }
            "bot_activation_daily_set" => {
                let request_id = id(message, "id")?;
                let bot_id = private_bot_id(message)?;
                let fields = message.as_object().expect("message has a type");
                if fields.len() != 4 || !fields.contains_key("daily") {
                    return Err(
                        "bot_activation_daily_set accepts only type, id, botId and daily".into(),
                    );
                }
                let daily = &message["daily"];
                Self::BotActivationDailySet {
                    id: request_id,
                    bot_id,
                    daily: if daily.is_null() {
                        None
                    } else {
                        Some(BotDailyActivation::parse(daily)?)
                    },
                }
            }
            "bot_activation_daily_get" => {
                let request_id = id(message, "id")?;
                let bot_id = private_bot_id(message)?;
                if message.as_object().expect("message has a type").len() != 3 {
                    return Err("bot_activation_daily_get accepts only type, id and botId".into());
                }
                Self::BotActivationDailyGet {
                    id: request_id,
                    bot_id,
                }
            }
            "bot_activation_event" => {
                let request_id = id(message, "id")?;
                let bot_id = private_bot_id(message)?;
                if message.as_object().expect("message has a type").len() != 6 {
                    return Err("bot_activation_event accepts only type, id, botId, workKey, occurrenceId and text".into());
                }
                Self::BotActivationEvent {
                    id: request_id,
                    bot_id,
                    work_key: activation_key(message, "workKey")?,
                    occurrence_id: activation_key(message, "occurrenceId")?,
                    text: assignment_text(message)?,
                }
            }
            "bot_assignment_submit" | "bot_assignment_list" => {
                let request_id = id(message, "id")?;
                let bot_id = private_bot_id(message)?;
                let fields = message.as_object().expect("message has a type");
                if kind == "bot_assignment_submit" {
                    if fields.len() != 5 {
                        return Err("bot_assignment_submit accepts only type, id, botId, submissionId and text".into());
                    }
                    Self::BotAssignmentSubmit {
                        id: request_id,
                        bot_id,
                        submission_id: id(message, "submissionId")?,
                        text: assignment_text(message)?,
                    }
                } else {
                    if fields.len() != 3 {
                        return Err("bot_assignment_list accepts only type, id and botId".into());
                    }
                    Self::BotAssignmentList {
                        id: request_id,
                        bot_id,
                    }
                }
            }
            "bot_assignment_start" | "bot_assignment_status" => {
                let request_id = id(message, "id")?;
                let bot_id = private_bot_id(message)?;
                let assignment_id = private_assignment_id(message)?;
                if message.as_object().expect("message has a type").len() != 4 {
                    return Err(format!(
                        "{kind} accepts only type, id, botId and assignmentId"
                    ));
                }
                Self::BotAssignmentRun {
                    id: request_id,
                    bot_id,
                    assignment_id,
                    start: kind == "bot_assignment_start",
                }
            }
            "bot_assignment_reply_append" | "bot_assignment_reply_list" => {
                let request_id = id(message, "id")?;
                let bot_id = private_bot_id(message)?;
                let assignment_id = private_assignment_id(message)?;
                let fields = message.as_object().expect("message has a type");
                if kind == "bot_assignment_reply_append" {
                    if fields.len() != 6 {
                        return Err("bot_assignment_reply_append accepts only type, id, botId, assignmentId, replyId and text".into());
                    }
                    Self::BotAssignmentReplyAppend {
                        id: request_id,
                        reply: BotAssignmentReply {
                            bot_id,
                            assignment_id,
                            reply_id: id(message, "replyId")?,
                            text: assignment_text(message)?,
                        },
                    }
                } else {
                    if fields.len() != 4 {
                        return Err("bot_assignment_reply_list accepts only type, id, botId and assignmentId".into());
                    }
                    Self::BotAssignmentReplyList {
                        id: request_id,
                        bot_id,
                        assignment_id,
                    }
                }
            }
            "attach" => Self::Attach {
                session: id(message, "session")?,
            },
            "detach" => Self::Detach {
                session: id(message, "session")?,
            },
            "request" => Self::Request {
                session: id(message, "session")?,
                id: id(message, "id")?,
                command: command(&message["command"])?,
            },
            "desktop" => {
                let session = id(message, "session")?;
                let id = id(message, "id")?;
                let (payload, pure_read) = desktop_payload(message)?;
                Self::Desktop {
                    session,
                    id,
                    payload,
                    pure_read,
                }
            }
            "answer" => Self::Answer {
                session: id(message, "session")?,
                id: id(message, "id")?,
                answer: answer(message)?,
            },
            "open" => Self::Open {
                id: id(message, "id")?,
                cwd: cwd(message)?,
                launch: launch(message)?,
                resume: resume(message)?,
            },
            "restart" => Self::Restart {
                session: id(message, "session")?,
                cwd: cwd(message)?,
                launch: launch(message)?,
                resume: resume(message)?,
            },
            "browse" => Self::Browse {
                id: id(message, "id")?,
                path: match message.get("path").filter(|path| !path.is_null()) {
                    None => String::new(),
                    Some(Value::String(path)) if path.len() <= PATH_LIMIT => path.clone(),
                    Some(_) => {
                        return Err(format!("path must be text of up to {PATH_LIMIT} bytes"));
                    }
                },
            },
            "close" => Self::Close {
                session: id(message, "session")?,
                undo: match message.get("undo").filter(|undo| !undo.is_null()) {
                    None => None,
                    Some(undo) => Some(
                        undo.as_u64()
                            .filter(|secs| (1..=MAX_UNDO_SECS).contains(secs))
                            .ok_or(format!(
                                "undo must be a whole number of seconds from 1 to {MAX_UNDO_SECS}"
                            ))?,
                    ),
                },
            },
            "hibernate" => Self::Hibernate {
                session: id(message, "session")?,
            },
            "terminal_list" => Self::TerminalList {
                id: id(message, "id")?,
            },
            "terminal_open" => Self::TerminalOpen {
                id: id(message, "id")?,
                cwd: cwd(message)?,
                rows: terminal_dimension(message, "rows")?,
                cols: terminal_dimension(message, "cols")?,
            },
            "terminal_attach" => Self::TerminalAttach {
                id: id(message, "id")?,
                terminal: id(message, "terminal")?,
            },
            "terminal_input" => Self::TerminalInput {
                id: id(message, "id")?,
                terminal: id(message, "terminal")?,
                data: message["data"]
                    .as_str()
                    .ok_or("data must be text")?
                    .to_string(),
            },
            "terminal_resize" => Self::TerminalResize {
                id: id(message, "id")?,
                terminal: id(message, "terminal")?,
                rows: terminal_dimension(message, "rows")?,
                cols: terminal_dimension(message, "cols")?,
            },
            "terminal_close" => Self::TerminalClose {
                id: id(message, "id")?,
                terminal: id(message, "terminal")?,
            },
            "host" if message.get("enabled").is_none() => Self::Host { setting: None },
            "host" => Self::Host {
                setting: Some(HostSetting::parse(message)?),
            },
            "pair" => Self::Pair {
                id: id(message, "id")?,
                reach: match message["reach"].as_str() {
                    Some(reach) if !reach.trim().is_empty() && reach.len() <= ID_LIMIT => {
                        reach.trim().to_string()
                    }
                    _ => return Err(format!("reach must be text of 1 to {ID_LIMIT} bytes")),
                },
            },
            "devices" => Self::Devices,
            "revoke" => Self::Revoke {
                key: id(message, "key")?,
            },
            "confirm" | "deny" => Self::Decide {
                key: id(message, "key")?,
                confirmed: kind == "confirm",
            },
            "tailnet" => Self::Tailnet {
                enabled: match message.get("enabled").filter(|on| !on.is_null()) {
                    None => None,
                    Some(on) => Some(on.as_bool().ok_or("enabled must be true or false")?),
                },
            },
            "web" => Self::Web {
                enabled: match message.get("enabled").filter(|on| !on.is_null()) {
                    None => None,
                    Some(on) => Some(on.as_bool().ok_or("enabled must be true or false")?),
                },
                port: match message.get("port").filter(|port| !port.is_null()) {
                    None => None,
                    Some(port) => Some(
                        port.as_u64()
                            .and_then(|port| u16::try_from(port).ok())
                            .filter(|port| *port > 0)
                            .ok_or("port must be a number from 1 to 65535")?,
                    ),
                },
            },
            "make_host" => Self::MakeHost {
                machines: machine_entries(message)?,
            },
            "machines" => Self::Machines,
            "put_machines" => Self::PutMachines {
                machines: machine_entries(message)?,
            },
            "step_down" => Self::StepDown {
                host: match message["host"].as_str() {
                    Some(host) if !host.trim().is_empty() && host.len() <= ID_LIMIT => {
                        host.trim().to_string()
                    }
                    _ => return Err(format!("host must be text of 1 to {ID_LIMIT} bytes")),
                },
            },
            "notify" => Self::Notify {
                ntfy: match message.get("ntfy") {
                    None => None,
                    Some(Value::Null) => Some(None),
                    Some(ntfy) if ntfy.is_object() => Some(Some(NtfySetting::parse(ntfy)?)),
                    Some(_) => return Err("ntfy must be an object or null".into()),
                },
            },
            "notify_test" => Self::NotifyTest {
                channel: NotifyChannel::parse(message["channel"].as_str())
                    .ok_or("channel must be \"push\" or \"ntfy\"")?,
            },
            "exec" => Self::Exec {
                id: match message["id"].as_str() {
                    Some(id) if !id.is_empty() && id.len() <= EXEC_ID_LIMIT => id.to_string(),
                    _ => return Err(format!("id must be text of 1 to {EXEC_ID_LIMIT} bytes")),
                },
                exec: Exec::parse(message)?,
            },
            "engram" => Self::Engram {
                id: id(message, "id")?,
                read: EngramRead::parse(&message["read"])?,
            },
            "fs_list" => Self::FsList {
                id: id(message, "id")?,
                path: absolute_path(message, "path")?,
                show_ignored: match message.get("showIgnored") {
                    None | Some(Value::Null) => false,
                    Some(Value::Bool(show)) => *show,
                    Some(_) => return Err("showIgnored must be true or false".into()),
                },
            },
            "fs_read" => Self::FsRead {
                id: id(message, "id")?,
                path: absolute_path(message, "path")?,
                limit: message["limit"]
                    .as_u64()
                    .filter(|limit| *limit <= FS_READ_LIMIT)
                    .ok_or(format!(
                        "limit must be a whole number of bytes from 0 to {FS_READ_LIMIT}"
                    ))?,
            },
            "login_open" => Self::LoginOpen {
                id: id(message, "id")?,
            },
            "login_input" => Self::LoginInput {
                id: id(message, "id")?,
                request: login_request(&message["request"])?,
            },
            "login_close" => Self::LoginClose {
                id: id(message, "id")?,
            },
            other => return Err(format!("unknown message type {other:?}")),
        })
    }
}

/// `message[field]` as an id: a string of 1 to [`ID_LIMIT`] bytes.
fn id(message: &Value, field: &str) -> Result<String, String> {
    match message[field].as_str() {
        Some(id) if !id.is_empty() && id.len() <= ID_LIMIT => Ok(id.to_string()),
        _ => Err(format!("{field} must be text of 1 to {ID_LIMIT} bytes")),
    }
}

fn terminal_dimension(message: &Value, field: &str) -> Result<u16, String> {
    message[field]
        .as_u64()
        .and_then(|size| u16::try_from(size).ok())
        .filter(|size| *size > 0)
        .ok_or_else(|| format!("{field} must be a whole number from 1 to 65535"))
}

/// `message`'s `machines`: up to [`MACHINES_LIMIT`] machines as the app
/// saves them, each with `name` and `fingerprint` (text of 1 to
/// [`ID_LIMIT`] bytes), `host` (text of up to that) and `port` (0 to
/// 65535), and only those.
fn machine_entries(message: &Value) -> Result<Vec<Value>, String> {
    let list = message["machines"]
        .as_array()
        .filter(|list| list.len() <= MACHINES_LIMIT)
        .ok_or(format!(
            "machines must be a list of up to {MACHINES_LIMIT} machines"
        ))?;
    list.iter()
        .map(|entry| {
            let text = |field: &str, empty: bool| match entry[field].as_str() {
                Some(text) if (empty || !text.is_empty()) && text.len() <= ID_LIMIT => {
                    Ok(text.to_string())
                }
                _ => Err(format!(
                    "a machine's {field} must be text of up to {ID_LIMIT} bytes"
                )),
            };
            let port = entry["port"]
                .as_u64()
                .and_then(|port| u16::try_from(port).ok())
                .ok_or("a machine's port must be a number from 0 to 65535")?;
            Ok(json!({
                "name": text("name", false)?,
                "host": text("host", true)?,
                "port": port,
                "fingerprint": text("fingerprint", false)?,
            }))
        })
        .collect()
}

/// `message`'s `cwd`: a folder of 1 to [`PATH_LIMIT`] bytes.
fn cwd(message: &Value) -> Result<String, String> {
    match message["cwd"].as_str() {
        Some(cwd) if !cwd.trim().is_empty() && cwd.len() <= PATH_LIMIT => Ok(cwd.to_string()),
        _ => Err(format!("cwd must be a folder of 1 to {PATH_LIMIT} bytes")),
    }
}

/// `message`'s `launch`, when it has one.
fn launch(message: &Value) -> Result<Option<Launch>, String> {
    match message.get("launch").filter(|launch| !launch.is_null()) {
        None => Ok(None),
        Some(launch) => Launch::parse(launch).map(Some),
    }
}

/// `message`'s `resume`, a conversation file, when it has one.
fn resume(message: &Value) -> Result<Option<String>, String> {
    match message.get("resume").filter(|resume| !resume.is_null()) {
        None => Ok(None),
        Some(Value::String(file)) if !file.is_empty() && file.len() <= PATH_LIMIT => {
            Ok(Some(file.clone()))
        }
        Some(_) => Err(format!("resume must be a file of 1 to {PATH_LIMIT} bytes")),
    }
}

/// A `desktop` message's payload: a JSON object of at most
/// [`MAX_REQUEST_BYTES`] whose `requestId` leaves room for the host's tag.
fn desktop_payload(message: &Value) -> Result<(String, bool), String> {
    let payload = message["payload"]
        .as_str()
        .ok_or("a desktop request needs a payload")?;
    if payload.len() > MAX_REQUEST_BYTES {
        return Err(format!(
            "a desktop payload must be at most {MAX_REQUEST_BYTES} bytes"
        ));
    }
    let document: Value = serde_json::from_str(payload)
        .map_err(|_| "a desktop payload must be a JSON object".to_string())?;
    match document["requestId"].as_str() {
        Some(id) if !id.is_empty() && id.len() <= DESKTOP_ID_LIMIT => {
            let pure_read = match document["method"].as_str() {
                Some("get_update_status") => document["params"]["refresh"] != true,
                Some(
                    "capabilities"
                    | "get_snapshot"
                    | "get_permission_mode"
                    | "list_subagents"
                    | "list_jobs"
                    | "get_subscription_usage"
                    | "get_design_canvas"
                    | "get_config"
                    | "get_job_output"
                    | "get_subagent_thread"
                    | "list_sessions"
                    | "get_changes"
                    | "get_change_diff"
                    | "get_review_mode"
                    | "get_usage_stats"
                    | "list_agent_definitions"
                    | "get_status"
                    | "get_background_subagents"
                    | "get_profile_binding"
                    | "get_auth_status"
                    | "get_telemetry",
                ) => true,
                _ => false,
            };
            Ok((payload.to_string(), pure_read))
        }
        _ => Err(format!(
            "a desktop payload's requestId must be text of 1 to {DESKTOP_ID_LIMIT} bytes"
        )),
    }
}

/// The longest `requestId` a device's Desktop request may carry: the host's
/// tag goes before it, within the server's 128.
const DESKTOP_ID_LIMIT: usize = 64;

/// A mark for one run of a host, to put before its session ids: a device
/// still following a session from before the host restarted never takes a
/// new session that got the same number for it. The clock, in hex.
pub fn run_id() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    format!("{:x}", now.as_nanos() & 0xffff_ffff_ffff)
}

/// What a host puts before the `requestId` of the Desktop requests it
/// relays: its window's own requests never start so, which is how a window
/// sharing the backend tells them apart
/// ([`crate::desktop_rpc::is_relayed_request`]).
pub const RELAYED_REQUEST: &str = crate::desktop_rpc::RELAYED_REQUEST;

/// The prompt that sends attachment `tag`'s Desktop `payload` (checked by
/// [`DeviceMessage::parse`]) to the backend, its `requestId` tagged.
pub fn desktop_command(payload: &str, tag: u64) -> Result<Value, String> {
    let mut document: Map<String, Value> = serde_json::from_str(payload)
        .map_err(|_| "a desktop payload must be a JSON object".to_string())?;
    let request = document
        .get("requestId")
        .and_then(Value::as_str)
        .ok_or("a desktop payload needs a requestId")?;
    let tagged = format!("{RELAYED_REQUEST}{tag}-{request}");
    document.insert("requestId".into(), Value::String(tagged));
    Ok(json!({
        "type": "prompt",
        "message": format!("{PROMPT_COMMAND} {}", Value::Object(document)),
    }))
}

/// What attachment `tag` gets of the backend's `record`: a Desktop widget
/// that answers one of its own requests, with the `requestId` as it sent
/// it; nothing for one answering anyone else's; anything else as it is.
pub fn desktop_record(mut record: Value, tag: u64) -> Option<Value> {
    let widget = record["type"] == "extension_ui_request"
        && record["method"] == "setWidget"
        && record["widgetKey"] == crate::desktop_rpc::WIDGET_KEY;
    let line = match &record["widgetLines"] {
        Value::Array(lines) if widget && lines.len() == 1 => lines[0].as_str(),
        _ => None,
    };
    let Some(line) = line else {
        return Some(record);
    };
    let Ok(Value::Object(mut document)) = serde_json::from_str::<Value>(line) else {
        return Some(record);
    };
    // Events carry no requestId: every client follows them.
    let Some(request) = document.get("requestId") else {
        return Some(record);
    };
    let mine = format!("{RELAYED_REQUEST}{tag}-");
    let restored = request.as_str()?.strip_prefix(&mine)?.to_string();
    document.insert("requestId".into(), Value::String(restored));
    record["widgetLines"] = json!([Value::Object(document).to_string()]);
    Some(record)
}

/// `command` as attachment `tag` sends it: a generative UI event gets
/// `"reply": "relay-<tag>-"`, which the extension puts back in its outcome,
/// so only this attachment gets that outcome ([`ui_outcome_record`]).
/// Anything else goes as it is; an event that isn't a JSON object is
/// refused.
pub fn tagged_command(mut command: Value, tag: u64) -> Result<Value, String> {
    let Some(message) = command["message"].as_str() else {
        return Ok(command);
    };
    let Some(event) = message.trim_start().strip_prefix(UI_EVENT_COMMAND) else {
        return Ok(command);
    };
    let mut event: Map<String, Value> = serde_json::from_str(event.trim())
        .map_err(|_| "an Agent UI event must be a JSON object".to_string())?;
    event.insert(
        "reply".into(),
        Value::String(format!("{RELAYED_REQUEST}{tag}-")),
    );
    command["message"] = json!(format!("{UI_EVENT_COMMAND} {}", Value::Object(event)));
    Ok(command)
}

/// What attachment `tag` gets of the backend's `record`: the outcome of one
/// of its own generative UI events, without the `reply` tag; nothing for
/// one sent by another attachment; anything else as it is.
pub fn ui_outcome_record(mut record: Value, tag: u64) -> Option<Value> {
    let widget = record["type"] == "extension_ui_request"
        && record["method"] == "setWidget"
        && record["widgetKey"] == UI_OUTCOME_WIDGET;
    let line = match &record["widgetLines"] {
        Value::Array(lines) if widget && lines.len() == 1 => lines[0].as_str(),
        _ => None,
    };
    let Some(line) = line else {
        return Some(record);
    };
    let Ok(Value::Object(mut outcome)) = serde_json::from_str::<Value>(line) else {
        return Some(record);
    };
    let Some(reply) = outcome.remove("reply") else {
        return Some(record);
    };
    if reply.as_str() != Some(format!("{RELAYED_REQUEST}{tag}-").as_str()) {
        return None;
    }
    record["widgetLines"] = json!([Value::Object(outcome).to_string()]);
    Some(record)
}

fn command(command: &Value) -> Result<Value, String> {
    let Some(object) = command.as_object() else {
        return Err("a request needs a command object".into());
    };
    match object.get("type").and_then(Value::as_str) {
        None | Some("") => return Err("a command needs a type".into()),
        Some(kind) if starts_with(kind, "extension_ui_response") => {
            return Err("questions are answered with an answer message".into());
        }
        Some(_) => {}
    }
    match object.get("message") {
        None => {}
        Some(Value::String(text)) => {
            // Its answers reach only the attachment that asked when it
            // comes as `desktop`, which tags it.
            if starts_with(text, PROMPT_COMMAND) {
                return Err("Desktop channel requests are sent as desktop messages".into());
            }
        }
        Some(_) => return Err("a command's message must be text".into()),
    }
    let mut object: Map<String, Value> = object.clone();
    // The host numbers it.
    object.remove("id");
    Ok(Value::Object(object))
}

/// Whether `text` starts with `prefix`, in any case and after any leading
/// whitespace or byte order marks.
fn starts_with(text: &str, prefix: &str) -> bool {
    let text = text.trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    text.get(..prefix.len())
        .is_some_and(|start| start.eq_ignore_ascii_case(prefix))
}

fn answer(message: &Value) -> Result<UiAnswer, String> {
    let field = |name| message.get(name).filter(|value| !value.is_null());
    match (field("value"), field("confirmed"), field("cancelled")) {
        (Some(Value::String(value)), None, None) => Ok(UiAnswer::Value(value.clone())),
        (None, Some(Value::Bool(confirmed)), None) => Ok(UiAnswer::Confirmed(*confirmed)),
        (None, None, Some(Value::Bool(true))) => Ok(UiAnswer::Cancelled),
        _ => Err(
            "an answer needs one of value (text), confirmed (true or false) or cancelled (true)"
                .into(),
        ),
    }
}

/// What a session's agent is doing, as a host reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Activity {
    /// A run is going.
    Working,
    /// Nothing is running and nothing is asked.
    Idle,
    /// A question (confirm, select, input) waits for someone.
    Waiting,
    /// The agent stopped on its own, with a failure.
    Error,
}

impl Activity {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Working => "working",
            Self::Idle => "idle",
            Self::Waiting => "waiting",
            Self::Error => "error",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        [Self::Working, Self::Idle, Self::Waiting, Self::Error]
            .into_iter()
            .find(|state| state.as_str() == text)
    }
}

/// One entry of `sessions`. `cwd`, `activity`, `since` and `error` are
/// optional on the wire.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionInfo {
    pub id: String,
    pub title: String,
    pub cwd: Option<String>,
    pub activity: Option<Activity>,
    /// Unix milliseconds `activity` began.
    pub since: Option<u64>,
    /// Why the agent stopped, for [`Activity::Error`].
    pub error: Option<String>,
    /// The server brought it back after a restart and it hasn't run since:
    /// its conversation is there, what was running then was interrupted.
    pub restored: bool,
    /// A client closed it with `undo`: its agent still runs, out of every
    /// list a person sees, until attaching undoes the close or it stops.
    pub closed: bool,
    /// It is asleep: it stays listed, its conversation with it, and no agent
    /// of its own runs until a client attaches to it or writes to it.
    pub hibernated: bool,
}

impl SessionInfo {
    /// A session known only by its id and title.
    pub fn named(id: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            cwd: None,
            activity: None,
            since: None,
            error: None,
            restored: false,
            closed: false,
            hibernated: false,
        }
    }

    fn to_json(&self) -> Value {
        let mut entry = json!({"id": self.id, "title": self.title});
        if let Some(cwd) = &self.cwd {
            entry["cwd"] = json!(cwd);
        }
        if let Some(activity) = self.activity {
            entry["state"] = json!(activity.as_str());
        }
        if let Some(since) = self.since {
            entry["since"] = json!(since);
        }
        if let Some(error) = &self.error {
            entry["error"] = json!(error);
        }
        if self.restored {
            entry["restored"] = json!(true);
        }
        if self.closed {
            entry["closed"] = json!(true);
        }
        if self.hibernated {
            entry["hibernated"] = json!(true);
        }
        entry
    }
}

/// `sessions`: each session's id and title, and what a host tracks of it.
pub fn sessions(list: &[SessionInfo]) -> Value {
    let list: Vec<Value> = list.iter().map(SessionInfo::to_json).collect();
    json!({"type": "sessions", "sessions": list})
}

/// A `sessions` message's entries; those without a text id and title are
/// skipped, and an unknown `state` is read as none.
pub fn parse_sessions(message: &Value) -> Vec<SessionInfo> {
    let text = |entry: &Value, field: &str| entry[field].as_str().map(str::to_string);
    message["sessions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            Some(SessionInfo {
                id: text(entry, "id")?,
                title: text(entry, "title")?,
                cwd: text(entry, "cwd"),
                activity: entry["state"].as_str().and_then(Activity::parse),
                since: entry["since"].as_u64(),
                error: text(entry, "error"),
                restored: entry["restored"] == true,
                closed: entry["closed"] == true,
                hibernated: entry["hibernated"] == true,
            })
        })
        .collect()
}

/// `opened`: the session a device's `open` (its `id`) started.
pub fn opened(id: &str, session: &str) -> Value {
    json!({"type": "opened", "id": id, "session": session})
}

/// `open`, from a device: a new session in the host's folder `cwd`, which
/// the host answers `opened` under `id`.
pub fn open(id: &str, cwd: &str) -> Value {
    json!({"type": "open", "id": id, "cwd": cwd})
}

/// `open` to a server on the client's own machine, started by `launch` and
/// resuming the conversation in `resume`.
pub fn open_with(id: &str, cwd: &str, launch: &Launch, resume: Option<&str>) -> Value {
    json!({"type": "open", "id": id, "cwd": cwd, "launch": launch.to_json(), "resume": resume})
}

/// `restart`, to a server: start session `session`'s agent again, in `cwd`.
pub fn restart(session: &str, cwd: &str, launch: Option<&Launch>, resume: Option<&str>) -> Value {
    json!({"type": "restart", "session": session, "cwd": cwd,
        "launch": launch.map(Launch::to_json), "resume": resume})
}

/// `close`, from a device: stop the session's agent.
pub fn close(session: &str) -> Value {
    json!({"type": "close", "session": session})
}

/// `close` to a server that keeps the agent running, hidden, for `secs`,
/// so attaching to it meanwhile undoes the close.
pub fn close_undoable(session: &str, secs: u64) -> Value {
    json!({"type": "close", "session": session, "undo": secs})
}

/// `hibernate`, to a server: stop session `session`'s agent and keep the
/// session listed, asleep, unless it has something to do (a turn, background
/// work or a question), it is closing or closed, or it ended.
pub fn hibernate(session: &str) -> Value {
    json!({"type": "hibernate", "session": session})
}

/// Whether an owner connection can read and write the server's idle timeout.
pub fn supports_idle_timeout(hello: &Value) -> bool {
    hello["idleTimeout"] == true
}

/// Query or set the server's idle timeout. Zero disables the idle sweep.
pub fn idle_timeout(id: &str, seconds: Option<u64>) -> Value {
    match seconds {
        Some(seconds) => idle_timeout_value(id, seconds),
        None => json!({"type": "idle_timeout", "id": id}),
    }
}

/// A server's configured idle timeout, in seconds (before applying its sweep floor).
pub fn idle_timeout_value(id: &str, seconds: u64) -> Value {
    json!({"type": "idle_timeout", "id": id, "seconds": seconds})
}

/// `host`, to a server: set its pairing host, or with `None` ask how it
/// stands.
pub fn host(setting: Option<&HostSetting>) -> Value {
    match setting {
        Some(setting) => {
            let mut message = setting.to_json();
            message["type"] = json!("host");
            message
        }
        None => json!({"type": "host"}),
    }
}

/// `pair`, to a server: a one-time code for devices that dial `reach`.
pub fn pair(id: &str, reach: &str) -> Value {
    json!({"type": "pair", "id": id, "reach": reach})
}

/// `revoke`, to a server: forget the paired device with this key.
pub fn revoke(key: &str) -> Value {
    json!({"type": "revoke", "key": key})
}

/// `confirm`, to a server: admit the device with this key asking to pair.
pub fn confirm(key: &str) -> Value {
    json!({"type": "confirm", "key": key})
}

/// `deny`, to a server: refuse the device with this key asking to pair.
pub fn deny(key: &str) -> Value {
    json!({"type": "deny", "key": key})
}

/// `hosting`, from a server.
pub fn hosting(status: &Hosting) -> Value {
    let mut message = status.setting.to_json();
    message["type"] = json!("hosting");
    message["listening"] = json!(status.listening.map(|address| address.to_string()));
    message["error"] = json!(status.error);
    message["request"] = json!(status.request.as_ref().map(|request| json!({
        "name": request.name, "key": request.key, "code": request.code
    })));
    let tailnet = status.tailnet.as_ref();
    message["tailnet"] = json!(tailnet.and_then(|tailnet| tailnet.address.as_ref()));
    message["tailnetOn"] = json!(tailnet.is_some());
    message["tailnetError"] = json!(tailnet.and_then(|tailnet| tailnet.error.as_ref()));
    message
}

/// A `hosting` message read back; a `request` missing any of its fields
/// is none.
pub fn parse_hosting(message: &Value) -> Option<Hosting> {
    let request = &message["request"];
    let text = |field: &str| request[field].as_str().map(str::to_string);
    Some(Hosting {
        setting: HostSetting::parse(message).ok()?,
        listening: message["listening"].as_str().and_then(|a| a.parse().ok()),
        error: message["error"].as_str().map(str::to_string),
        request: (|| {
            Some(super::PairingRequest {
                name: text("name")?,
                key: text("key")?,
                code: text("code")?,
            })
        })(),
        // A server from before the switch names only its address.
        tailnet: (message["tailnetOn"] == true || message["tailnet"].is_string()).then(|| {
            TailnetStatus {
                address: message["tailnet"].as_str().map(str::to_string),
                error: message["tailnetError"].as_str().map(str::to_string),
            }
        }),
    })
}

/// `tailnet`, to a server: switch its tailnet listener on or off, or with
/// `None` ask how it stands.
pub fn tailnet(enabled: Option<bool>) -> Value {
    match enabled {
        Some(enabled) => json!({"type": "tailnet", "enabled": enabled}),
        None => json!({"type": "tailnet"}),
    }
}

/// `web`, to a server: switch phone access on or off, or with `None` ask
/// how it stands.
pub fn web(enabled: Option<bool>) -> Value {
    match enabled {
        Some(enabled) => json!({"type": "web", "enabled": enabled}),
        None => json!({"type": "web"}),
    }
}

/// `notify`, to a server: how its notification channels stand.
pub fn notify() -> Value {
    json!({"type": "notify"})
}

/// `notify`, to a server: send through ntfy as `ntfy` says, or with `None`
/// no longer.
pub fn set_ntfy(ntfy: Option<&NtfySetting>) -> Value {
    json!({"type": "notify", "ntfy": ntfy.map(NtfySetting::to_json)})
}

/// `notify_test`, to a server: send a test through `channel`.
pub fn notify_test(channel: NotifyChannel) -> Value {
    json!({"type": "notify_test", "channel": channel.as_str()})
}

/// `notify`, from a server.
pub fn notify_status(status: &NotifyStatus) -> Value {
    json!({
        "type": "notify",
        "ntfy": status.ntfy.as_ref().map(|ntfy| json!({"url": ntfy.url, "tokenSet": ntfy.token_set})),
        "pushPhones": status.push_phones,
    })
}

/// A `notify` message read back.
pub fn parse_notify_status(message: &Value) -> Option<NotifyStatus> {
    let ntfy = &message["ntfy"];
    Some(NotifyStatus {
        ntfy: match ntfy {
            Value::Null => None,
            ntfy => Some(NtfyStatus {
                url: ntfy["url"].as_str()?.to_string(),
                token_set: ntfy["tokenSet"] == true,
            }),
        },
        push_phones: usize::try_from(message["pushPhones"].as_u64()?).ok()?,
    })
}

/// `notify_tested`, from a server: whether the test through `channel` went,
/// and why not.
pub fn notify_tested(channel: NotifyChannel, outcome: &Result<(), String>) -> Value {
    json!({
        "type": "notify_tested",
        "channel": channel.as_str(),
        "ok": outcome.is_ok(),
        "error": outcome.as_ref().err(),
    })
}

/// A `notify_tested` message read back.
pub fn parse_notify_tested(message: &Value) -> Option<(NotifyChannel, Result<(), String>)> {
    let channel = NotifyChannel::parse(message["channel"].as_str())?;
    let outcome = match message["ok"].as_bool()? {
        true => Ok(()),
        false => Err(message["error"].as_str().unwrap_or_default().to_string()),
    };
    Some((channel, outcome))
}

/// `make_host`, to a server: keep `machines` as the host.
pub fn make_host(machines: &[Value]) -> Value {
    json!({"type": "make_host", "machines": machines})
}

/// `machines`, to a server: its machine list.
pub fn machines() -> Value {
    json!({"type": "machines"})
}

/// `put_machines`, to the host: replace its machine list.
pub fn put_machines(machines: &[Value]) -> Value {
    json!({"type": "put_machines", "machines": machines})
}

/// `step_down`, to the host: the machine at `host` is the host now.
pub fn step_down(host: &str) -> Value {
    json!({"type": "step_down", "host": host})
}

/// `machines`, from a server.
pub fn machine_list(list: &MachineList) -> Value {
    json!({"type": "machines", "host": list.host, "hostMoved": list.moved,
        "machines": list.machines})
}

/// A `machines` message read back; `None` when it doesn't say whether the
/// server is the host.
pub fn parse_machine_list(message: &Value) -> Option<MachineList> {
    Some(MachineList {
        host: message["host"].as_bool()?,
        moved: message["hostMoved"].as_str().map(str::to_string),
        machines: message["machines"].as_array().cloned().unwrap_or_default(),
    })
}

/// `pairing`, from a server: the link for `pair` `id`.
pub fn pairing(id: &str, link: &str) -> Value {
    json!({"type": "pairing", "id": id, "link": link})
}

/// `devices`, from a server: its paired devices, oldest first.
pub fn devices(list: &[super::Device]) -> Value {
    json!({"type": "devices", "devices": list})
}

/// A `devices` message read back; entries that can't be read are skipped.
pub fn parse_devices(message: &Value) -> Vec<super::Device> {
    message["devices"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|device| serde_json::from_value(device.clone()).ok())
        .collect()
}

/// `browse`, from a device: list the host's folder `path` (empty or `~`:
/// the home), which the host answers `folder` under `id`.
pub fn browse(id: &str, path: &str) -> Value {
    json!({"type": "browse", "id": id, "path": path})
}

/// One entry of a `folder`: its name, whether it is a folder (links
/// followed) and, for a folder, whether it holds a git repository.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FolderEntry {
    pub name: String,
    pub dir: bool,
    pub repo: bool,
}

/// `folder`: what `browse` `id` found in `path`.
pub fn folder(id: &str, path: &str, entries: &[FolderEntry]) -> Value {
    let entries: Vec<Value> = entries
        .iter()
        .take(FOLDER_LIMIT)
        .map(|e| json!({"name": e.name, "dir": e.dir, "repo": e.repo}))
        .collect();
    json!({"type": "folder", "id": id, "path": path, "entries": entries})
}

/// `cwd` as typed, with `~` as `home`, when it is a folder: its absolute
/// path (without Windows' `\\?\` prefix, which tools started there may not
/// take); why not, otherwise.
pub fn resolve_folder(cwd: &str, home: Option<&Path>) -> Result<PathBuf, String> {
    let cwd = cwd.trim();
    let path = match (cwd.strip_prefix('~'), home) {
        (Some(rest), Some(home)) if rest.is_empty() || rest.starts_with(['/', '\\']) => {
            home.join(rest.trim_start_matches(['/', '\\']))
        }
        _ => PathBuf::from(cwd),
    };
    if !path.is_absolute() {
        return Err(format!(
            "{cwd} is not an absolute folder (start it with / or ~)"
        ));
    }
    match dunce::canonicalize(&path) {
        Ok(path) if path.is_dir() => Ok(path),
        Ok(_) => Err(format!("{cwd} is not a folder")),
        Err(error) => Err(format!("{cwd}: {error}")),
    }
}

/// What `browse` answers for `path` (empty is `home`): the folder's
/// absolute path with `/` between its parts, and its entries, at most
/// [`FOLDER_LIMIT`], links followed, folders holding a `.git` marked as
/// repositories.
pub fn read_folder(path: &str, home: Option<&Path>) -> Result<(String, Vec<FolderEntry>), String> {
    let path = if path.trim().is_empty() { "~" } else { path };
    let dir = resolve_folder(path, home)?;
    let entries = std::fs::read_dir(&dir)
        .map_err(|error| format!("{}: {error}", dir.display()))?
        .flatten()
        .take(FOLDER_LIMIT)
        .map(|item| {
            let at = item.path();
            let dir = at.is_dir();
            FolderEntry {
                name: item.file_name().to_string_lossy().into_owned(),
                dir,
                repo: dir && at.join(".git").exists(),
            }
        })
        .collect();
    let shown = dir.to_string_lossy();
    let shown = if cfg!(windows) {
        shown.replace('\\', "/")
    } else {
        shown.into_owned()
    };
    Ok((shown, entries))
}

/// A `folder` message's path and entries; entries without a name are
/// skipped. `None` when it has no path.
pub fn parse_folder(message: &Value) -> Option<(String, Vec<FolderEntry>)> {
    let path = message["path"].as_str()?.to_string();
    let entries = message["entries"]
        .as_array()
        .into_iter()
        .flatten()
        .take(FOLDER_LIMIT)
        .filter_map(|e| {
            Some(FolderEntry {
                name: e["name"].as_str().filter(|n| !n.is_empty())?.to_string(),
                dir: e["dir"].as_bool().unwrap_or(false),
                repo: e["repo"].as_bool().unwrap_or(false),
            })
        })
        .collect();
    Some((path, entries))
}

pub fn snapshot(session: &str, messages: Value, state: Value, questions: Vec<Value>) -> Value {
    json!({"type": "snapshot", "session": session, "messages": messages, "state": state,
        "questions": questions})
}

pub fn event(session: &str, record: Value) -> Value {
    json!({"type": "event", "session": session, "record": record})
}

/// `response` for the device's request `id`: the backend's `record`, with
/// that id in place of the host's.
pub fn response(session: &str, id: &str, mut record: Value) -> Value {
    record["id"] = json!(id);
    json!({"type": "response", "session": session, "id": id, "record": record})
}

pub fn resolved(session: &str, id: &str) -> Value {
    json!({"type": "resolved", "session": session, "id": id})
}

pub fn detached(session: &str, reason: &str) -> Value {
    json!({"type": "detached", "session": session, "reason": reason})
}

pub fn refused(reason: &str) -> Value {
    json!({"type": "refused", "reason": reason})
}

/// `attach`, from a device.
pub fn attach(session: &str) -> Value {
    json!({"type": "attach", "session": session})
}

/// `detach`, from a device.
pub fn detach(session: &str) -> Value {
    json!({"type": "detach", "session": session})
}

/// `request`, from a device: `command` under the device's `id`.
pub fn request(session: &str, id: &str, command: Value) -> Value {
    json!({"type": "request", "session": session, "id": id, "command": command})
}

/// `desktop`, from a device: the Desktop request `payload` under the
/// device's `id`.
pub fn desktop(session: &str, id: &str, payload: &str) -> Value {
    json!({"type": "desktop", "session": session, "id": id, "payload": payload})
}

/// `answer`, from a device, to the question `id`.
pub fn answer_to(session: &str, id: &str, answer: &UiAnswer) -> Value {
    let mut message = json!({"type": "answer", "session": session, "id": id});
    match answer {
        UiAnswer::Value(value) => message["value"] = json!(value),
        UiAnswer::Confirmed(confirmed) => message["confirmed"] = json!(confirmed),
        UiAnswer::Cancelled => message["cancelled"] = json!(true),
    }
    message
}

/// `error` for the device's `message`, refused for `reason`; it carries the
/// message's `session` and `id` when they are text. Bot requests carry only
/// a request id, echoed only if valid.
pub fn error(message: &Value, reason: &str) -> Value {
    let mut error = json!({"type": "error", "message": reason});
    if matches!(
        message["type"].as_str(),
        Some(
            "bot_create"
                | "bot_list"
                | "bot_delete"
                | "bot_activation_daily_set"
                | "bot_activation_daily_get"
                | "bot_activation_event"
                | "bot_assignment_submit"
                | "bot_assignment_list"
                | "bot_assignment_start"
                | "bot_assignment_status"
                | "bot_assignment_reply_append"
                | "bot_assignment_reply_list"
        )
    ) {
        if let Ok(id) = id(message, "id") {
            error["id"] = json!(id);
        }
        return error;
    }
    for field in ["session", "id"] {
        if let Some(text) = message.get(field).filter(|value| value.is_string()) {
            error[field] = text.clone();
        }
    }
    error
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosting_carries_the_device_asking_and_the_tailnet_address() {
        let status = Hosting {
            setting: HostSetting {
                enabled: true,
                address: "0.0.0.0".parse().unwrap(),
                port: 47470,
            },
            listening: Some("0.0.0.0:47470".parse().unwrap()),
            error: None,
            request: Some(super::super::PairingRequest {
                name: "Phone".into(),
                key: "key".into(),
                code: "123 456".into(),
            }),
            tailnet: Some(TailnetStatus {
                address: Some("tailscale://box.tail1234.ts.net:47471".into()),
                error: None,
            }),
        };
        let sent = hosting(&status);
        assert_eq!(
            sent["request"],
            json!({"name": "Phone", "key": "key", "code": "123 456"})
        );
        assert_eq!(sent["tailnet"], "tailscale://box.tail1234.ts.net:47471");
        assert_eq!(parse_hosting(&sent), Some(status.clone()));

        let quiet = Hosting {
            request: None,
            tailnet: None,
            ..status
        };
        let sent = hosting(&quiet);
        assert_eq!(
            (&sent["request"], &sent["tailnet"]),
            (&json!(null), &json!(null))
        );
        assert_eq!(parse_hosting(&sent), Some(quiet));
    }

    #[test]
    fn the_owner_confirms_or_denies_a_device_by_its_key() {
        let Ok(DeviceMessage::Decide { key, confirmed }) = DeviceMessage::parse(&confirm("k"))
        else {
            panic!("confirm is a decision");
        };
        assert_eq!((key.as_str(), confirmed), ("k", true));
        let Ok(DeviceMessage::Decide { key, confirmed }) = DeviceMessage::parse(&deny("k")) else {
            panic!("deny is a decision");
        };
        assert_eq!((key.as_str(), confirmed), ("k", false));
        assert_eq!(confirm("k"), json!({"type": "confirm", "key": "k"}));
        assert_eq!(deny("k"), json!({"type": "deny", "key": "k"}));
        for bad in [
            json!({"type": "confirm"}),
            json!({"type": "deny", "key": ""}),
            json!({"type": "confirm", "key": 7}),
        ] {
            assert!(DeviceMessage::parse(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_tailnet_switch_asks_or_sets_and_hosting_carries_how_it_stands() {
        assert!(matches!(
            DeviceMessage::parse(&tailnet(None)),
            Ok(DeviceMessage::Tailnet { enabled: None })
        ));
        assert!(matches!(
            DeviceMessage::parse(&tailnet(Some(true))),
            Ok(DeviceMessage::Tailnet {
                enabled: Some(true)
            })
        ));
        assert_eq!(
            tailnet(Some(false)),
            json!({"type": "tailnet", "enabled": false})
        );
        assert!(DeviceMessage::parse(&json!({"type": "tailnet", "enabled": "yes"})).is_err());
        let status = Hosting {
            setting: HostSetting {
                enabled: false,
                address: "0.0.0.0".parse().unwrap(),
                port: 47470,
            },
            listening: None,
            error: None,
            request: None,
            tailnet: Some(TailnetStatus {
                address: None,
                error: Some("this machine is tagged in Tailscale".into()),
            }),
        };
        let sent = hosting(&status);
        assert_eq!(
            (&sent["tailnetOn"], &sent["tailnetError"]),
            (&json!(true), &json!("this machine is tagged in Tailscale"))
        );
        assert_eq!(parse_hosting(&sent), Some(status.clone()));
        // Off: none of it.
        let off = Hosting {
            tailnet: None,
            ..status
        };
        assert_eq!(hosting(&off)["tailnetOn"], false);
        assert_eq!(parse_hosting(&hosting(&off)), Some(off.clone()));
        // A server from before the switch only names where it listens.
        let mut older = hosting(&off);
        older["tailnet"] = json!("tailscale://box:47471");
        older.as_object_mut().unwrap().remove("tailnetOn");
        assert_eq!(
            parse_hosting(&older).unwrap().tailnet,
            Some(TailnetStatus {
                address: Some("tailscale://box:47471".into()),
                error: None,
            })
        );
    }

    #[test]
    fn phone_access_is_asked_or_switched_and_hosting_says_how_it_stands() {
        assert!(matches!(
            DeviceMessage::parse(&web(None)),
            Ok(DeviceMessage::Web {
                enabled: None,
                port: None
            })
        ));
        assert!(matches!(
            DeviceMessage::parse(&json!({"type": "web", "enabled": true, "port": 8080})),
            Ok(DeviceMessage::Web {
                enabled: Some(true),
                port: Some(8080)
            })
        ));
        for bad in [
            json!({"type": "web", "enabled": "yes"}),
            json!({"type": "web", "port": 0}),
            json!({"type": "web", "port": 70000}),
        ] {
            assert!(DeviceMessage::parse(&bad).is_err(), "{bad}");
        }
        let status = WebStatus {
            on: true,
            port: 47472,
            error: Some("this machine isn't the host".into()),
            prefix: "ab".repeat(32),
        };
        let hosting = json!({"type": "hosting", "web": status.to_json()});
        assert_eq!(WebStatus::parse(&hosting), Some(status));
        assert_eq!(WebStatus::parse(&json!({"type": "hosting"})), None);
    }

    #[test]
    fn notification_channels_are_asked_set_and_tested_and_the_token_never_comes_back() {
        assert!(matches!(
            DeviceMessage::parse(&notify()),
            Ok(DeviceMessage::Notify { ntfy: None })
        ));
        assert!(matches!(
            DeviceMessage::parse(&set_ntfy(None)),
            Ok(DeviceMessage::Notify { ntfy: Some(None) })
        ));
        let set = NtfySetting {
            url: "https://ntfy.sh/gentle-x1".into(),
            token: Some(Some("tk_abc".into())),
        };
        let Ok(DeviceMessage::Notify {
            ntfy: Some(Some(parsed)),
        }) = DeviceMessage::parse(&set_ntfy(Some(&set)))
        else {
            panic!("ntfy not set");
        };
        assert_eq!(parsed, set);
        // Left out, the token saved is kept; null or empty, none is sent.
        for (token, expected) in [
            (None, None),
            (Some(json!(null)), Some(None)),
            (Some(json!("  ")), Some(None)),
        ] {
            let mut value = json!({"url": "https://ntfy.example.com/alerts"});
            if let Some(token) = token {
                value["token"] = token;
            }
            assert_eq!(NtfySetting::parse(&value).unwrap().token, expected);
        }
        for bad in [
            json!({"type": "notify", "ntfy": "https://ntfy.sh/x"}),
            json!({"type": "notify", "ntfy": {"url": "http://ntfy.sh/x"}}),
            json!({"type": "notify", "ntfy": {"url": "https://ntfy.sh/"}}),
            json!({"type": "notify", "ntfy": {"url": "https://user:pass@ntfy.sh/x"}}),
            json!({"type": "notify", "ntfy": {"url": "https://ntfy.sh/?topic=x"}}),
            json!({"type": "notify", "ntfy": {"url": "https://ntfy.sh"}}),
            json!({"type": "notify", "ntfy": {"url": "https://ntfy.sh/a b"}}),
            json!({"type": "notify", "ntfy": {"url": "https://ntfy.sh/x", "token": "a\r\nX: y"}}),
            json!({"type": "notify", "ntfy": {"url": "https://ntfy.sh/x", "token": 5}}),
            json!({"type": "notify_test", "channel": "moshi"}),
            json!({"type": "notify_test"}),
        ] {
            assert!(DeviceMessage::parse(&bad).is_err(), "{bad}");
        }
        assert!(matches!(
            DeviceMessage::parse(&notify_test(NotifyChannel::Ntfy)),
            Ok(DeviceMessage::NotifyTest {
                channel: NotifyChannel::Ntfy
            })
        ));

        let status = NotifyStatus {
            ntfy: Some(NtfyStatus {
                url: "https://ntfy.sh/gentle-x1".into(),
                token_set: true,
            }),
            push_phones: 2,
        };
        let sent = notify_status(&status);
        assert_eq!(
            sent,
            json!({"type": "notify", "ntfy": {"url": "https://ntfy.sh/gentle-x1", "tokenSet": true}, "pushPhones": 2})
        );
        assert_eq!(parse_notify_status(&sent), Some(status));
        assert_eq!(
            parse_notify_status(&notify_status(&NotifyStatus::default())),
            Some(NotifyStatus::default())
        );

        let failed = notify_tested(NotifyChannel::Ntfy, &Err("ntfy answered 403".into()));
        assert_eq!(
            failed,
            json!({"type": "notify_tested", "channel": "ntfy", "ok": false, "error": "ntfy answered 403"})
        );
        assert_eq!(
            parse_notify_tested(&failed),
            Some((NotifyChannel::Ntfy, Err("ntfy answered 403".into())))
        );
        assert_eq!(
            parse_notify_tested(&notify_tested(NotifyChannel::Push, &Ok(()))),
            Some((NotifyChannel::Push, Ok(())))
        );
    }

    #[test]
    fn the_host_role_messages_carry_the_machines_as_the_app_saves_them() {
        let studio = json!({"name": "studio", "host": "me@studio", "port": 22,
            "fingerprint": "ssh://me@studio", "extra": 1});
        let kept = json!({"name": "studio", "host": "me@studio", "port": 22,
            "fingerprint": "ssh://me@studio"});
        let Ok(DeviceMessage::MakeHost { machines }) =
            DeviceMessage::parse(&make_host(std::slice::from_ref(&studio)))
        else {
            panic!("make_host carries the list");
        };
        // Only the fields a machine has are kept.
        assert_eq!(machines, std::slice::from_ref(&kept));
        let Ok(DeviceMessage::PutMachines { machines }) =
            DeviceMessage::parse(&put_machines(std::slice::from_ref(&kept)))
        else {
            panic!("put_machines carries the list");
        };
        assert_eq!(machines, std::slice::from_ref(&kept));
        assert!(matches!(
            DeviceMessage::parse(&self::machines()),
            Ok(DeviceMessage::Machines)
        ));
        let Ok(DeviceMessage::StepDown { host }) =
            DeviceMessage::parse(&step_down(" tailscale://vps:47471 "))
        else {
            panic!("step_down names the new host");
        };
        assert_eq!(host, "tailscale://vps:47471");
        for bad in [
            json!({"type": "make_host"}),
            json!({"type": "make_host", "machines": {}}),
            json!({"type": "make_host", "machines": [{"name": "x"}]}),
            json!({"type": "put_machines", "machines": [{"name": "", "host": "h",
                "port": 1, "fingerprint": "f"}]}),
            json!({"type": "put_machines", "machines": [{"name": "n", "host": "h",
                "port": 70000, "fingerprint": "f"}]}),
            json!({"type": "put_machines",
                "machines": vec![kept.clone(); MACHINES_LIMIT + 1]}),
            json!({"type": "step_down"}),
            json!({"type": "step_down", "host": " "}),
        ] {
            assert!(DeviceMessage::parse(&bad).is_err(), "{bad}");
        }
        let list = MachineList {
            host: true,
            moved: None,
            machines: vec![kept],
        };
        let sent = machine_list(&list);
        assert_eq!(sent["type"], "machines");
        assert_eq!(parse_machine_list(&sent), Some(list));
        let moved = MachineList {
            host: false,
            moved: Some("ssh://me@vps".into()),
            machines: Vec::new(),
        };
        assert_eq!(parse_machine_list(&machine_list(&moved)), Some(moved));
        assert_eq!(parse_machine_list(&json!({"type": "machines"})), None);
    }

    #[test]
    fn browse_takes_an_optional_path_and_folder_round_trips() {
        let Ok(DeviceMessage::Browse { id, path }) =
            DeviceMessage::parse(&json!({"type": "browse", "id": "b"}))
        else {
            panic!("a browse without a path is the home");
        };
        assert_eq!((id.as_str(), path.as_str()), ("b", ""));
        assert!(DeviceMessage::parse(&json!({"type": "browse", "id": "b", "path": 3})).is_err());
        let entries = [FolderEntry {
            name: "app".into(),
            dir: true,
            repo: true,
        }];
        let sent = folder("b", "/home/me", &entries);
        assert_eq!(
            parse_folder(&sent),
            Some(("/home/me".to_string(), entries.to_vec()))
        );
    }

    #[test]
    fn valid_messages_parse_and_commands_lose_their_id() {
        assert!(matches!(
            DeviceMessage::parse(&json!({"type": "list"})),
            Ok(DeviceMessage::List)
        ));
        let request = json!({"type": "request", "session": "7", "id": "a",
            "command": {"type": "prompt", "message": "hi", "id": "x"}});
        let Ok(DeviceMessage::Request {
            session,
            id,
            command,
        }) = DeviceMessage::parse(&request)
        else {
            panic!("refused");
        };
        assert_eq!((session.as_str(), id.as_str()), ("7", "a"));
        assert_eq!(command, json!({"type": "prompt", "message": "hi"}));
        let answer = json!({"type": "answer", "session": "7", "id": "q", "value": "yes"});
        assert!(matches!(
            DeviceMessage::parse(&answer),
            Ok(DeviceMessage::Answer { answer: UiAnswer::Value(value), .. }) if value == "yes"
        ));
    }

    #[test]
    fn malformed_messages_are_refused_with_a_reason() {
        let long = "x".repeat(ID_LIMIT + 1);
        for message in [
            json!("list"),
            json!({"type": 1}),
            json!({"type": "teleport"}),
            json!({"type": "attach"}),
            json!({"type": "attach", "session": ""}),
            json!({"type": "attach", "session": long}),
            json!({"type": "detach", "session": 7}),
            json!({"type": "request", "session": "7", "id": "1"}),
            json!({"type": "request", "session": "7", "id": "1", "command": {"tag": "x"}}),
            json!({"type": "request", "session": "7", "command": {"type": "abort"}}),
            json!({"type": "request", "session": "7", "id": "1",
                "command": {"type": "extension_ui_response", "id": "q", "cancelled": true}}),
            json!({"type": "request", "session": "7", "id": "1",
                "command": {"type": "prompt", "message": " /gentle:desktop {}"}}),
            json!({"type": "answer", "session": "7", "id": "q"}),
            json!({"type": "answer", "session": "7", "id": "q", "value": 3}),
            json!({"type": "answer", "session": "7", "id": "q", "cancelled": false}),
            json!({"type": "answer", "session": "7", "id": "q", "value": "a", "confirmed": true}),
        ] {
            let refused = DeviceMessage::parse(&message);
            assert!(
                refused.as_ref().is_err_and(|reason| !reason.is_empty()),
                "{message}"
            );
        }
    }

    /// The sign-in messages read back as sent, each request to the helper
    /// as the helper reads it; anything else is refused, without repeating
    /// what it carried.
    #[test]
    fn login_messages_round_trip_and_refuse_what_the_helper_does_not_read() {
        use crate::LoginRequest;
        assert!(matches!(
            DeviceMessage::parse(&login_open("s1")),
            Ok(DeviceMessage::LoginOpen { id }) if id == "s1"
        ));
        assert!(matches!(
            DeviceMessage::parse(&login_close("s1")),
            Ok(DeviceMessage::LoginClose { id }) if id == "s1"
        ));
        let requests = [
            LoginRequest::List,
            LoginRequest::Login {
                provider: "openai".into(),
                oauth: true,
            },
            LoginRequest::Login {
                provider: "anthropic".into(),
                oauth: false,
            },
            LoginRequest::Logout {
                provider: "openai".into(),
            },
            LoginRequest::Answer {
                id: 3,
                value: "x".repeat(LOGIN_VALUE_LIMIT),
            },
            LoginRequest::CancelPrompt { id: 3 },
            LoginRequest::Cancel,
        ];
        for request in requests {
            assert!(matches!(
                DeviceMessage::parse(&login_input("s1", &request)),
                Ok(DeviceMessage::LoginInput { id, request: read }) if id == "s1" && read == request
            ));
        }
        // As the helper reads them (`login-helper.mjs`).
        let login = LoginRequest::Login {
            provider: "openai".into(),
            oauth: false,
        };
        assert_eq!(
            login.to_json(),
            json!({"type": "login", "provider": "openai", "authType": "api_key"})
        );
        let answer = LoginRequest::Answer {
            id: 7,
            value: "sk-secret".into(),
        };
        assert_eq!(
            answer.to_json(),
            json!({"type": "response", "id": 7, "value": "sk-secret"})
        );
        assert!(!format!("{answer:?}").contains("sk-secret"), "{answer:?}");

        let refused = |request: Value| {
            DeviceMessage::parse(&json!({"type": "login_input", "id": "s1", "request": request}))
                .unwrap_err()
        };
        let secret = "s".repeat(LOGIN_VALUE_LIMIT + 1);
        for (request, why) in [
            (
                json!({"type": "response", "id": 1, "value": secret}),
                "an answer must be text of at most 65536 bytes",
            ),
            (
                json!({"type": "response", "id": "1", "value": "k"}),
                "a prompt's id must be a whole number",
            ),
            (
                json!({"type": "login", "provider": "openai"}),
                "authType must be \"oauth\" or \"api_key\"",
            ),
            (
                json!({"type": "login", "provider": "", "authType": "oauth"}),
                "a sign-in's provider must be text of 1 to 256 bytes without NUL characters",
            ),
            (
                json!({"type": "logout", "provider": "p".repeat(ID_LIMIT + 1)}),
                "a sign-in's provider must be text of 1 to 256 bytes without NUL characters",
            ),
            (
                json!({"type": "logout", "provider": "a\u{0}b"}),
                "a sign-in's provider must be text of 1 to 256 bytes without NUL characters",
            ),
            (
                json!({"type": "eval", "code": "x"}),
                "request must be list, login, logout, response, cancel_prompt or cancel",
            ),
            (
                json!("list"),
                "request must be list, login, logout, response, cancel_prompt or cancel",
            ),
        ] {
            assert_eq!(refused(request), why);
        }
        assert!(DeviceMessage::parse(&json!({"type": "login_open"})).is_err());
        assert!(
            DeviceMessage::parse(&json!({"type": "login_open", "id": "i".repeat(ID_LIMIT + 1)}))
                .is_err()
        );
    }

    /// A server's answers about a sign-in helper read as what they say,
    /// only for that helper; a message the helper doesn't write is none.
    #[test]
    fn login_replies_are_read_for_their_helper_only() {
        use crate::LoginMessage;
        assert_eq!(
            parse_login_reply(&login_opened("s1"), "s1"),
            Some(LoginReply::Opened)
        );
        assert_eq!(parse_login_reply(&login_opened("s1"), "s2"), None);
        assert_eq!(
            parse_login_reply(&login_message("s1", &json!({"type": "done"})), "s1"),
            Some(LoginReply::Message(LoginMessage::Done))
        );
        assert_eq!(
            parse_login_reply(
                &login_message("s1", &json!({"type": "prompt_dismissed", "id": 2})),
                "s1"
            ),
            Some(LoginReply::Message(LoginMessage::PromptDismissed(2)))
        );
        assert_eq!(
            parse_login_reply(&login_message("s1", &json!({"type": "other"})), "s1"),
            None
        );
        assert_eq!(
            parse_login_reply(&login_closed("s1"), "s1"),
            Some(LoginReply::Closed)
        );
        assert_eq!(
            parse_login_reply(&json!({"type": "error", "id": "s1", "message": "no"}), "s1"),
            Some(LoginReply::Refused("no".into()))
        );
    }

    #[test]
    fn terminal_requests_accept_the_v1_wire_fields() {
        assert!(matches!(
            DeviceMessage::parse(&json!({"type": "terminal_list", "id": "req"})),
            Ok(DeviceMessage::TerminalList { id }) if id == "req"
        ));
        assert!(matches!(
            DeviceMessage::parse(
                &json!({"type": "terminal_open", "id": "req", "cwd": "/work", "rows": 24, "cols": 80})
            ),
            Ok(DeviceMessage::TerminalOpen { id, cwd, rows: 24, cols: 80 })
                if id == "req" && cwd == "/work"
        ));
        assert!(matches!(
            DeviceMessage::parse(&json!({"type": "terminal_attach", "id": "req", "terminal": "term"})),
            Ok(DeviceMessage::TerminalAttach { id, terminal }) if id == "req" && terminal == "term"
        ));
        for input in ["AAo=", "not base64"] {
            assert!(matches!(
                DeviceMessage::parse(
                    &json!({"type": "terminal_input", "id": "req", "terminal": "term", "data": input})
                ),
                Ok(DeviceMessage::TerminalInput { id, terminal, data })
                    if id == "req" && terminal == "term" && data == input
            ));
        }
        assert!(matches!(
            DeviceMessage::parse(
                &json!({"type": "terminal_resize", "id": "req", "terminal": "term", "rows": 1, "cols": 65535})
            ),
            Ok(DeviceMessage::TerminalResize { id, terminal, rows: 1, cols: 65535 })
                if id == "req" && terminal == "term"
        ));
        assert!(matches!(
            DeviceMessage::parse(&json!({"type": "terminal_close", "id": "req", "terminal": "term"})),
            Ok(DeviceMessage::TerminalClose { id, terminal }) if id == "req" && terminal == "term"
        ));
    }

    #[test]
    fn terminal_requests_reject_bad_fields_without_echoing_data() {
        for (message, reason) in [
            (
                json!({"type": "terminal_list"}),
                "id must be text of 1 to 256 bytes",
            ),
            (
                json!({"type": "terminal_open", "id": "req", "cwd": " ", "rows": 24, "cols": 80}),
                "cwd must be a folder of 1 to 4096 bytes",
            ),
            (
                json!({"type": "terminal_attach", "id": "req", "session": "term"}),
                "terminal must be text of 1 to 256 bytes",
            ),
            (
                json!({"type": "terminal_input", "id": "req", "terminal": "term", "data": [1, 2]}),
                "data must be text",
            ),
            (
                json!({"type": "terminal_resize", "id": "req", "terminal": "term", "rows": 0, "cols": 80}),
                "rows must be a whole number from 1 to 65535",
            ),
            (
                json!({"type": "terminal_resize", "id": "req", "terminal": "term", "rows": 24.5, "cols": 80}),
                "rows must be a whole number from 1 to 65535",
            ),
            (
                json!({"type": "terminal_resize", "id": "req", "terminal": "term", "rows": 24, "cols": 65536}),
                "cols must be a whole number from 1 to 65535",
            ),
            (
                json!({"type": "terminal_close", "id": "req", "terminal": ""}),
                "terminal must be text of 1 to 256 bytes",
            ),
        ] {
            assert_eq!(
                DeviceMessage::parse(&message).err().as_deref(),
                Some(reason)
            );
        }
    }

    #[test]
    fn terminal_detach_is_not_a_request_and_agent_detach_still_parses() {
        assert_eq!(
            DeviceMessage::parse(
                &json!({"type": "terminal_detach", "id": "req", "terminal": "term"})
            )
            .err()
            .as_deref(),
            Some("unknown message type \"terminal_detach\"")
        );
        assert!(matches!(
            DeviceMessage::parse(&json!({"type": "detach", "session": "agent"})),
            Ok(DeviceMessage::Detach { session }) if session == "agent"
        ));
    }

    fn request(command: Value) -> Value {
        json!({"type": "request", "session": "7", "id": "1", "command": command})
    }

    #[test]
    fn commands_that_bypass_the_tab_are_refused_however_they_are_spelled() {
        let mut refused = Vec::new();
        {
            let prefix = PROMPT_COMMAND;
            let spellings = [
                prefix.to_string(),
                prefix.to_uppercase(),
                prefix.replacen("/gentle", "/Gentle", 1),
                format!("{prefix}:2"),
            ];
            for lead in [
                "",
                " ",
                "   ",
                "\t",
                "\n",
                "\u{a0}",
                "\u{feff}",
                " \u{feff}\t",
            ] {
                for spelled in &spellings {
                    for kind in ["prompt", "steer", "follow_up"] {
                        let message = format!("{lead}{spelled} {{}}");
                        refused.push(request(json!({"type": kind, "message": message})));
                    }
                }
            }
        }
        for kind in [
            "extension_ui_response",
            "EXTENSION_UI_RESPONSE",
            "Extension_Ui_Response",
            " extension_ui_response",
            "\textension_ui_response",
            "\u{a0}extension_ui_response",
            "\u{feff}extension_ui_response",
        ] {
            refused.push(request(json!({"type": kind, "id": "q", "cancelled": true})));
        }
        for message in [
            json!(5),
            json!(null),
            json!(true),
            json!(["/gentle:desktop {}"]),
        ] {
            refused.push(request(json!({"type": "prompt", "message": message})));
        }
        let long = "x".repeat(ID_LIMIT + 1);
        let wide = format!("{}é", "x".repeat(ID_LIMIT - 1));
        for id in [long, wide] {
            refused.push(json!({"type": "attach", "session": id}));
            refused.push(json!({"type": "request", "session": "7", "id": id,
                "command": {"type": "abort"}}));
        }
        for message in refused {
            let parsed = DeviceMessage::parse(&message);
            assert!(
                parsed.as_ref().is_err_and(|reason| !reason.is_empty()),
                "{message} was not refused"
            );
        }

        let longest = "x".repeat(ID_LIMIT);
        for message in [
            json!({"type": "attach", "session": longest}),
            json!({"type": "request", "session": longest, "id": longest,
                "command": {"type": "abort"}}),
            request(json!({"type": "prompt", "message": "run /gentle:desktop later"})),
            request(json!({"type": "steer", "message": "/gentle:guide"})),
            request(json!({"type": "abort"})),
        ] {
            assert!(
                DeviceMessage::parse(&message).is_ok(),
                "{message} was refused"
            );
        }
    }

    #[test]
    fn errors_name_what_they_refuse_and_responses_carry_the_device_id() {
        let message = json!({"type": "answer", "session": "7", "id": "q", "value": 1});
        assert_eq!(
            error(&message, "no"),
            json!({"type": "error", "message": "no", "session": "7", "id": "q"})
        );
        assert_eq!(
            error(&json!({"id": 4}), "no"),
            json!({"type": "error", "message": "no"})
        );
        let record = json!({"type": "response", "id": "gs-9", "success": true});
        assert_eq!(
            response("7", "a", record),
            json!({"type": "response", "session": "7", "id": "a",
                "record": {"type": "response", "id": "a", "success": true}})
        );
    }

    #[test]
    fn more_spellings_of_refused_commands_and_non_text_messages_are_refused() {
        let req = |command: Value| json!({"type": "request", "session": "7", "id": "1", "command": command});
        for lead in [
            "\u{2028}",
            "\u{3000}",
            "\u{85}",
            "\u{1680}",
            "\u{202f}",
            "\u{feff}\u{feff} ",
            "\r\n",
        ] {
            for p in ["/gentle:desktop", "/GENTLE:DESKTOP", "/gEnTlE:DeSkToP"] {
                for kind in ["prompt", "steer", "follow_up", "anything"] {
                    let m = req(json!({"type": kind, "message": format!("{lead}{p}")}));
                    assert!(DeviceMessage::parse(&m).is_err(), "{m} accepted");
                }
            }
        }
        for message in [json!({}), json!([]), json!(1.5), json!(false)] {
            let m = req(json!({"type": "prompt", "message": message}));
            assert_eq!(
                DeviceMessage::parse(&m).unwrap_err(),
                "a command's message must be text"
            );
        }
        let multibyte = req(json!({"type": "prompt", "message": "/gentle:deskto\u{e9}"}));
        assert!(DeviceMessage::parse(&multibyte).is_ok());
        let steer = req(json!({"type": "steer", "message": "/gentle:desktop"}));
        assert!(DeviceMessage::parse(&steer).is_err());
    }

    #[test]
    fn a_server_takes_agent_ui_events_but_never_the_desktop_prompt() {
        let req = |message: &str| {
            json!({"type": "request", "session": "7", "id": "1",
                "command": {"type": "prompt", "message": message}})
        };
        let event = req("/gentle-ui:event {\"surface\":\"s\"}");
        assert!(DeviceMessage::parse(&event).is_ok());
        let desktop = req("/gentle:desktop {}");
        assert!(DeviceMessage::parse(&desktop).is_err());
    }

    #[test]
    fn an_agent_ui_outcome_reaches_only_the_attachment_that_sent_the_event() {
        let event =
            json!({"type": "prompt", "message": "/gentle-ui:event {\"id\":\"d1\",\"version\":2}"});
        let sent = tagged_command(event, 4).unwrap();
        let message = sent["message"].as_str().unwrap();
        let body: Value =
            serde_json::from_str(message.strip_prefix("/gentle-ui:event ").unwrap()).unwrap();
        assert_eq!(body["reply"], "relay-4-");
        assert_eq!(body["id"], "d1");
        // Anything else goes as it is; a broken event is refused.
        let other = json!({"type": "prompt", "message": "hi"});
        assert_eq!(tagged_command(other.clone(), 4).unwrap(), other);
        let broken = json!({"type": "prompt", "message": "/gentle-ui:event nope"});
        assert!(tagged_command(broken, 4).is_err());

        let outcome = |line: Value| {
            json!({"type": "extension_ui_request", "id": "w", "method": "setWidget",
                "widgetKey": UI_OUTCOME_WIDGET, "widgetLines": [line.to_string()]})
        };
        let answered = outcome(json!({"id": "d1", "version": 2, "ok": true, "reply": "relay-4-"}));
        let mine = ui_outcome_record(answered.clone(), 4).unwrap();
        let line: Value = serde_json::from_str(mine["widgetLines"][0].as_str().unwrap()).unwrap();
        assert_eq!(line, json!({"id": "d1", "version": 2, "ok": true}));
        assert!(ui_outcome_record(answered, 14).is_none());
        // An outcome nobody tagged (the app's own window) reaches everyone.
        let untagged = outcome(json!({"id": "d1", "version": 2, "ok": true}));
        assert_eq!(ui_outcome_record(untagged.clone(), 14), Some(untagged));
    }

    #[test]
    fn a_launch_round_trips_and_only_allowed_variables_pass() {
        let launch = Launch {
            env: vec![("GENTLE_UI_MODE".into(), "full".into())],
            system_prompt: Some("/app/agent-instructions.md".into()),
            extensions: vec!["/app/extensions/gentle-ui.ts".into()],
            path: vec!["/app/toolchain/bin".into()],
        };
        let Ok(DeviceMessage::Open {
            launch: got,
            resume,
            ..
        }) = DeviceMessage::parse(&open_with("o1", "/home/me/web", &launch, Some("/s.jsonl")))
        else {
            panic!("open refused");
        };
        assert_eq!(got, Some(launch.clone()));
        assert_eq!(resume.as_deref(), Some("/s.jsonl"));
        let Ok(DeviceMessage::Restart {
            session,
            launch: none,
            resume,
            ..
        }) = DeviceMessage::parse(&restart("ab", "/home/me", None, None))
        else {
            panic!("restart refused");
        };
        assert_eq!((session.as_str(), none, resume), ("ab", None, None));

        let bad = |launch: Value| {
            DeviceMessage::parse(&json!({"type": "open", "id": "o", "cwd": "/x", "launch": launch}))
                .unwrap_err()
        };
        for (name, value) in [
            ("NODE_OPTIONS", "--require /x.js"),
            ("LD_PRELOAD", "/x.so"),
            ("PATH", "/x"),
        ] {
            assert_eq!(
                bad(json!({"env": [[name, value]]})),
                format!("{name} is not a variable an agent may be given")
            );
        }
        assert!(bad(json!({"env": [["GENTLE_UI_MODE"]]})).contains("[name, value]"));
        assert!(bad(json!({"extensions": [""]})).contains("extension"));
        assert!(bad(json!({"path": "/x"})).contains("list"));
        // Nothing but the server's own choice.
        assert!(
            DeviceMessage::parse(&json!({"type": "open", "id": "o", "cwd": "/x", "launch": {}}))
                .is_ok()
        );
    }

    /// The widget record the backend writes for one Desktop document.
    fn widget(document: Value) -> Value {
        json!({"type": "extension_ui_request", "id": "w", "method": "setWidget",
            "widgetKey": crate::desktop_rpc::WIDGET_KEY,
            "widgetLines": [document.to_string()]})
    }

    fn line(record: &Value) -> Value {
        serde_json::from_str(record["widgetLines"][0].as_str().unwrap()).unwrap()
    }

    #[test]
    fn a_close_s_undo_is_a_whole_number_of_seconds_from_1_to_600_or_none() {
        let undo = |undo: Option<Value>| {
            let mut message = json!({"type": "close", "session": "s"});
            if let Some(undo) = undo {
                message["undo"] = undo;
            }
            match DeviceMessage::parse(&message) {
                Ok(DeviceMessage::Close { session, undo }) if session == "s" => Ok(undo),
                Ok(other) => panic!("{other:?}"),
                Err(why) => Err(why),
            }
        };
        let refused = Err("undo must be a whole number of seconds from 1 to 600".to_string());
        for bad in [json!(0), json!("x"), json!(601)] {
            assert_eq!(undo(Some(bad.clone())), refused, "{bad}");
        }
        assert_eq!(undo(Some(Value::Null)), Ok(None));
        assert_eq!(undo(None), Ok(None));
        assert_eq!(undo(Some(json!(600))), Ok(Some(600)));
    }

    #[test]
    fn hibernate_names_the_session_to_put_to_sleep_and_nothing_else() {
        let message = hibernate("s");
        assert_eq!(message, json!({"type": "hibernate", "session": "s"}));
        assert!(matches!(
            DeviceMessage::parse(&message),
            Ok(DeviceMessage::Hibernate { session }) if session == "s"
        ));
        for bad in [
            json!({"type": "hibernate"}),
            json!({"type": "hibernate", "session": ""}),
            json!({"type": "hibernate", "session": 3}),
        ] {
            assert!(DeviceMessage::parse(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_desktop_answer_reaches_only_the_attachment_that_asked_with_its_own_id() {
        let payload = json!({"schema": "s", "requestId": "desktop-3", "method": "get_config",
            "params": {"store": "profiles"}})
        .to_string();
        let message = desktop("7", "d-1", &payload);
        let Ok(DeviceMessage::Desktop { payload, .. }) = DeviceMessage::parse(&message) else {
            panic!("refused");
        };
        let command = desktop_command(&payload, 4).unwrap();
        let sent = command["message"].as_str().unwrap();
        let document: Value =
            serde_json::from_str(sent.strip_prefix("/gentle:desktop ").unwrap()).unwrap();
        assert_eq!(document["requestId"], "relay-4-desktop-3");
        assert_eq!(document["params"]["store"], "profiles");

        let answer = widget(json!({"requestId": "relay-4-desktop-3", "ok": true, "data": {}}));
        let mine = desktop_record(answer.clone(), 4).unwrap();
        assert_eq!(line(&mine)["requestId"], "desktop-3");
        // Attachment 14's tag starts like 4's: still not its answer.
        assert!(desktop_record(answer.clone(), 14).is_none());
        assert!(desktop_record(answer, 40).is_none());
        // The window's own answers and unparseable-request errors are no
        // device's.
        let window = widget(json!({"requestId": "desktop-3", "ok": true}));
        assert!(desktop_record(window, 4).is_none());
        let unparsed = widget(json!({"requestId": null, "ok": false}));
        assert!(desktop_record(unparsed, 4).is_none());
        // Events and other records reach every attachment unchanged.
        let event = widget(json!({"seq": 9, "event": "config_changed"}));
        assert_eq!(desktop_record(event.clone(), 4), Some(event));
        let status = json!({"type": "extension_ui_request", "id": "s", "method": "setStatus"});
        assert_eq!(desktop_record(status.clone(), 4), Some(status));
    }

    #[test]
    fn a_desktop_payload_must_be_an_object_with_a_short_request_id() {
        for payload in [
            json!("not json"),
            json!("[]"),
            json!("{}"),
            json!(r#"{"requestId": 3}"#),
            json!(r#"{"requestId": ""}"#),
            json!(format!(r#"{{"requestId": "{}"}}"#, "x".repeat(65))),
            json!(format!(
                r#"{{"requestId": "a", "pad": "{}"}}"#,
                "x".repeat(MAX_REQUEST_BYTES)
            )),
            json!(3),
        ] {
            let message = json!({"type": "desktop", "session": "7", "id": "1", "payload": payload});
            assert!(DeviceMessage::parse(&message).is_err(), "{payload}");
        }
        let longest = format!(r#"{{"requestId": "{}"}}"#, "x".repeat(64));
        assert!(DeviceMessage::parse(&desktop("7", "1", &longest)).is_ok());
    }

    #[test]
    fn a_session_says_when_it_hibernated_and_an_older_list_says_nothing() {
        let list = [
            SessionInfo {
                hibernated: true,
                ..SessionInfo::named("s", "web")
            },
            SessionInfo::named("awake", "api"),
        ];
        assert_eq!(parse_sessions(&sessions(&list)), list);
        let sent = sessions(&list);
        assert_eq!(sent["sessions"][0]["hibernated"], true);
        assert_eq!(sent["sessions"][1].get("hibernated"), None);
        // A server from before hibernation sends neither the field nor a
        // `closed` one: the entry reads as awake and open.
        let old = json!({"type": "sessions", "sessions": [
            {"id": "c", "title": "t", "cwd": "/w", "state": "idle", "since": 1}
        ]});
        assert_eq!(
            parse_sessions(&old),
            [SessionInfo {
                cwd: Some("/w".into()),
                activity: Some(Activity::Idle),
                since: Some(1),
                ..SessionInfo::named("c", "t")
            }]
        );
    }

    #[test]
    fn session_entries_round_trip_and_unknown_fields_are_dropped() {
        let list = [
            SessionInfo::named("a", "web"),
            SessionInfo {
                id: "b".into(),
                title: "api".into(),
                cwd: Some("/home/me/api".into()),
                activity: Some(Activity::Error),
                since: Some(1_700_000_000_000),
                error: Some("the agent exited with code 1".into()),
                restored: true,
                closed: true,
                hibernated: false,
            },
        ];
        assert_eq!(parse_sessions(&sessions(&list)), list);
        let odd = json!({"type": "sessions", "sessions": [
            {"id": "c", "title": "t", "state": "dreaming", "since": "soon"},
            {"id": 3, "title": "no text id"},
            {"title": "no id"},
        ]});
        assert_eq!(parse_sessions(&odd), [SessionInfo::named("c", "t")]);
    }

    /// An absolute folder on the system the tests run on.
    const ROOT: &str = if cfg!(windows) { r"C:\work" } else { "/work" };

    #[test]
    fn an_exec_carries_its_folder_program_variables_and_time() {
        let sent = Exec {
            cwd: ROOT.into(),
            argv: vec!["git".into(), "status".into(), "--short".into()],
            env: vec![("GIT_PAGER".into(), "cat".into())],
            timeout_ms: Some(5_000),
        };
        let message = exec("e1", &sent);
        assert_eq!(
            message,
            json!({"type": "exec", "id": "e1", "cwd": ROOT,
                "argv": ["git", "status", "--short"], "env": {"GIT_PAGER": "cat"},
                "timeoutMs": 5_000})
        );
        let Ok(DeviceMessage::Exec { id, exec: parsed }) = DeviceMessage::parse(&message) else {
            panic!("not an exec");
        };
        assert_eq!((id.as_str(), &parsed), ("e1", &sent));
        assert_eq!(parsed.timeout(), std::time::Duration::from_secs(5));

        // Variables and time may be left out: none added, the default time.
        let bare = Exec {
            cwd: ROOT.into(),
            argv: vec!["ls".into()],
            env: Vec::new(),
            timeout_ms: None,
        };
        let message = exec("e2", &bare);
        assert_eq!(
            message,
            json!({"type": "exec", "id": "e2", "cwd": ROOT, "argv": ["ls"]})
        );
        let Ok(DeviceMessage::Exec { exec: parsed, .. }) = DeviceMessage::parse(&message) else {
            panic!("not an exec");
        };
        assert_eq!(parsed, bare);
        assert_eq!(
            parsed.timeout(),
            std::time::Duration::from_millis(EXEC_TIMEOUT_MS)
        );
        let longest = json!({"type": "exec", "id": "x".repeat(64), "cwd": ROOT,
            "argv": ["ls"], "timeoutMs": EXEC_MAX_TIMEOUT_MS});
        assert!(DeviceMessage::parse(&longest).is_ok());
    }

    #[test]
    fn an_exec_is_refused_unless_well_formed() {
        let base = json!({"type": "exec", "id": "e1", "cwd": ROOT, "argv": ["ls"]});
        let with = |field: &str, value: Value| {
            let mut message = base.clone();
            message[field] = value;
            message
        };
        let id = "id must be text of 1 to 64 bytes";
        let cwd = "cwd must be an absolute folder of 1 to 4096 bytes";
        let argv = "argv must be a list of 1 to 4096 texts without NUL characters, the program first and not empty";
        let env = "env must be an object of up to 256 variables: each name not empty and without = or NUL, each value text without NUL";
        let timeout = "timeoutMs must be a whole number of milliseconds from 1 to 600000";
        for (message, why) in [
            (with("id", json!("")), id),
            (with("id", json!("x".repeat(65))), id),
            (with("id", json!(7)), id),
            (with("cwd", json!("work")), cwd),
            (with("cwd", json!("")), cwd),
            (with("cwd", json!("~")), cwd),
            (with("cwd", json!(format!("{ROOT}\0x"))), cwd),
            (
                with("cwd", json!(format!("{ROOT}{}", "x".repeat(4096)))),
                cwd,
            ),
            (with("argv", json!([])), argv),
            (with("argv", json!([""])), argv),
            (with("argv", json!("ls -la")), argv),
            (with("argv", json!(["ls", 3])), argv),
            (with("argv", json!(["ls", "a\0b"])), argv),
            (with("argv", json!(vec!["ls"; 4097])), argv),
            (with("env", json!([["A", "b"]])), env),
            (with("env", json!({"": "b"})), env),
            (with("env", json!({"A=B": "c"})), env),
            (with("env", json!({"A": 1})), env),
            (with("env", json!({"A": "b\0"})), env),
            (with("timeoutMs", json!(0)), timeout),
            (with("timeoutMs", json!(600_001)), timeout),
            (with("timeoutMs", json!(1.5)), timeout),
            (with("timeoutMs", json!("30")), timeout),
        ] {
            assert_eq!(
                DeviceMessage::parse(&message).err().as_deref(),
                Some(why),
                "{message}"
            );
        }
        let many: serde_json::Map<String, Value> =
            (0..257).map(|n| (format!("V{n}"), json!("x"))).collect();
        assert_eq!(
            DeviceMessage::parse(&with("env", Value::Object(many)))
                .err()
                .as_deref(),
            Some(env)
        );
        // Left out, or null: none.
        assert!(DeviceMessage::parse(&with("env", Value::Null)).is_ok());
        assert!(DeviceMessage::parse(&with("timeoutMs", Value::Null)).is_ok());
    }

    #[test]
    fn an_exec_answer_is_read_back_by_its_id() {
        let output = ExecOutput {
            code: Some(1),
            stdout: "out".into(),
            stderr: "err".into(),
            truncated: true,
        };
        let sent = exec_result("e1", &output);
        assert_eq!(
            sent,
            json!({"type": "exec_result", "id": "e1", "code": 1, "stdout": "out",
                "stderr": "err", "truncated": true})
        );
        assert_eq!(parse_exec_answer(&sent), Some(("e1".into(), Ok(output))));
        let killed = json!({"type": "exec_result", "id": "e2", "code": null,
            "stdout": "", "stderr": "", "truncated": false});
        assert_eq!(
            parse_exec_answer(&killed),
            Some((
                "e2".into(),
                Ok(ExecOutput {
                    code: None,
                    stdout: String::new(),
                    stderr: String::new(),
                    truncated: false,
                })
            ))
        );

        let failed = exec_error("e3", "program not found: gti");
        assert_eq!(
            failed,
            json!({"type": "exec_error", "id": "e3", "error": "program not found: gti"})
        );
        assert_eq!(
            parse_exec_answer(&failed),
            Some(("e3".into(), Err("program not found: gti".into())))
        );
        // A server from before exec refuses it as an unknown message.
        let older = error(
            &exec("e4", &Exec::default()),
            "unknown message type \"exec\"",
        );
        assert_eq!(
            parse_exec_answer(&older),
            Some(("e4".into(), Err("unknown message type \"exec\"".into())))
        );
        let odd = json!({"type": "exec_result", "id": "e5", "code": "0"});
        assert_eq!(
            parse_exec_answer(&odd),
            Some(("e5".into(), Err("the server's answer was malformed".into())))
        );
        assert_eq!(parse_exec_answer(&json!({"type": "sessions"})), None);
        assert_eq!(parse_exec_answer(&json!({"type": "exec_error"})), None);
    }

    /// Each Engram read goes as sent and comes back the same, and its answer
    /// keeps Engram's status and body (none when it wasn't JSON).
    #[test]
    fn engram_reads_go_and_come_back_the_same() {
        for read in [
            EngramRead::Project { cwd: "/w".into() },
            EngramRead::Recent {
                project: None,
                limit: 61,
            },
            EngramRead::Search {
                query: "a".into(),
                project: Some("p".into()),
                limit: 40,
            },
            EngramRead::Observation { id: 7 },
            EngramRead::Projects,
        ] {
            assert!(matches!(
                DeviceMessage::parse(&engram("m1", &read)),
                Ok(DeviceMessage::Engram { id, read: parsed }) if id == "m1" && parsed == read
            ));
        }
        for body in [Some(json!({"project": "p"})), None] {
            let answer = EngramAnswer { status: 404, body };
            assert_eq!(
                parse_engram_answer(&engram_result("m1", &answer)),
                Some(Ok(answer))
            );
        }
        assert_eq!(parse_engram_answer(&json!({"type": "sessions"})), None);
        // Query values are percent-encoded.
        let cwd = "/Users/a b/c&d".to_string();
        assert_eq!(
            EngramRead::Project { cwd }.path(),
            "/project/current?cwd=%2FUsers%2Fa%20b%2Fc%26d"
        );
        assert_eq!(EngramRead::Projects.path(), "/projects");
        assert_eq!(EngramRead::Projects.to_json(), json!({"kind": "projects"}));
    }

    /// The two file reads go as sent and come back the same; a path that
    /// isn't absolute, a limit past [`FS_READ_LIMIT`] or a `showIgnored`
    /// that isn't true or false is refused before anything is read.
    #[test]
    fn file_reads_go_and_come_back_the_same() {
        let dir = if cfg!(windows) { "C:\\w" } else { "/w" };
        for show in [false, true] {
            assert!(matches!(
                DeviceMessage::parse(&fs_list("m1", dir, show)),
                Ok(DeviceMessage::FsList { id, path, show_ignored })
                    if id == "m1" && path == dir && show_ignored == show
            ));
        }
        assert!(matches!(
            DeviceMessage::parse(&fs_read("m2", dir, FS_READ_LIMIT)),
            Ok(DeviceMessage::FsRead {
                limit: FS_READ_LIMIT,
                ..
            })
        ));
        for wrong in [
            fs_list("m1", "w/relative", false),
            fs_list("m1", "", false),
            json!({"type": "fs_list", "id": "m1", "path": dir, "showIgnored": "yes"}),
            fs_read("m2", "relative", 1),
            fs_read("m2", dir, FS_READ_LIMIT + 1),
            json!({"type": "fs_read", "id": "m2", "path": dir}),
        ] {
            assert!(DeviceMessage::parse(&wrong).is_err(), "{wrong}");
        }
        let entries = vec![
            FsEntry {
                name: "src".into(),
                is_dir: true,
                hidden: false,
                ignored: false,
            },
            FsEntry {
                name: ".env".into(),
                is_dir: false,
                hidden: true,
                ignored: true,
            },
        ];
        assert_eq!(
            parse_fs_list_answer(&fs_list_result("m1", &entries)),
            Some(Ok(FsListing {
                entries,
                truncated: false
            }))
        );
        let file = FsFile {
            len: 5,
            modified: Some(1_765_000_000_000),
            data: vec![0, 1, 2],
            truncated: true,
        };
        assert_eq!(
            parse_fs_read_answer(&fs_read_result("m2", &file)),
            Some(Ok(file))
        );
        let refused = json!({"type": "error", "id": "m2", "message": "no"});
        assert_eq!(parse_fs_read_answer(&refused), Some(Err("no".into())));
        assert_eq!(parse_fs_list_answer(&json!({"type": "sessions"})), None);
    }

    /// A listing of more than [`FOLDER_LIMIT`] entries goes with its first
    /// ones and says it was cut; one within it says it wasn't, and an
    /// answer that doesn't say (an older server) reads as not cut.
    #[test]
    fn a_listing_past_the_limit_says_it_was_cut() {
        let entry = |n: usize| FsEntry {
            name: format!("f{n}"),
            is_dir: false,
            hidden: false,
            ignored: false,
        };
        let many: Vec<FsEntry> = (0..=FOLDER_LIMIT).map(entry).collect();
        let sent = fs_list_result("m1", &many);
        assert_eq!(sent["entries"].as_array().map(Vec::len), Some(FOLDER_LIMIT));
        assert_eq!(sent["truncated"], true);
        let read = parse_fs_list_answer(&sent).unwrap().unwrap();
        assert_eq!((read.entries.len(), read.truncated), (FOLDER_LIMIT, true));
        assert_eq!(read.entries[..], many[..FOLDER_LIMIT]);
        let few = fs_list_result("m2", &many[..2]);
        assert_eq!(few["truncated"], false);
        let read = parse_fs_list_answer(&few).unwrap().unwrap();
        assert_eq!((read.entries.len(), read.truncated), (2, false));
        let older = json!({"type": "fs_list_result", "id": "m3", "entries": []});
        assert_eq!(parse_fs_list_answer(&older), Some(Ok(FsListing::default())));
    }

    /// The path the app (for its own Engram) and the server (for its
    /// machine's) both ask: a value holding `&`, `=`, `?`, `#`, `+`, `%`,
    /// `/` or non-ASCII stays one value of its own parameter, so a search
    /// adds no parameter and no read changes its path.
    #[test]
    fn engram_read_values_stay_values_of_their_own_path() {
        let tricky = "a&limit=1&all_projects=true?#+%/ñ";
        let encoded = "a%26limit%3D1%26all_projects%3Dtrue%3F%23%2B%25%2F%C3%B1";
        let cases = [
            (
                EngramRead::Search {
                    query: tricky.into(),
                    project: Some(tricky.into()),
                    limit: 40,
                },
                format!("/search?q={encoded}&project={encoded}&limit=40"),
            ),
            (
                EngramRead::Recent {
                    project: Some(tricky.into()),
                    limit: 61,
                },
                format!("/observations/recent?project={encoded}&limit=61"),
            ),
            (
                EngramRead::Project { cwd: tricky.into() },
                format!("/project/current?cwd={encoded}"),
            ),
        ];
        for (read, path) in cases {
            assert_eq!(read.path(), path);
            // As the server gets it, the same path.
            let Ok(DeviceMessage::Engram { read: parsed, .. }) =
                DeviceMessage::parse(&engram("m1", &read))
            else {
                panic!("{read:?} refused");
            };
            assert_eq!(parsed.path(), path);
        }
    }

    /// An Engram project may be as long as a folder (4096 bytes), no longer.
    #[test]
    fn an_engram_project_may_be_as_long_as_a_folder() {
        let read = |project: String| {
            DeviceMessage::parse(&json!({"type": "engram", "id": "m1",
                "read": {"kind": "recent", "project": project, "limit": 5}}))
        };
        let longest = "p".repeat(PATH_LIMIT);
        assert!(matches!(
            read(longest.clone()),
            Ok(DeviceMessage::Engram { read: EngramRead::Recent { project: Some(p), .. }, .. })
                if p == longest
        ));
        assert_eq!(
            read("p".repeat(PATH_LIMIT + 1)).err().as_deref(),
            Some("project must be text of 1 to 4096 bytes without NUL characters")
        );
    }
}
