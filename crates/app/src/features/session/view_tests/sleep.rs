//! A tab whose session its server put to sleep: it may ask it nothing on its
//! own (any message starts its agent, and nobody asked for that), and showing
//! its tab wakes it, once per show. The other machine's server is played by
//! the test, as in `remote_resume`.

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::{Entity, TestAppContext, VisualTestContext};
use pi_rpc::Incoming;
use pi_rpc::desktop_rpc::{ConfigStore, DesktopMethod, PROMPT_COMMAND, SCHEMA, WIDGET_KEY};
use pi_rpc::remote::relay::{self as wire, SessionInfo};
use pi_rpc::remote::{Connection, RemoteSession, Stream};
use serde_json::{Value, json};

use super::super::SessionView;
use super::super::state::{BackendStatus, Link};
use crate::features::remote::{self, SavedMachine};
use crate::features::session::{ReadRequest, ReadSupport};

/// The session the tab follows, and the machine whose server it is.
const SESSION: &str = "s1";

/// The attachment number the played host tags the tab's Desktop requests
/// with.
const TAG: u64 = 3;
const KEY: &str = "ssh://me@studio";
const MACHINE: &str = "studio";

/// How long a played exchange may take before the test fails.
const DEADLINE: Duration = Duration::from_secs(10);

/// A session as a server that hibernates lists it: asleep or awake, and idle
/// either way.
fn listed(hibernated: bool) -> SessionInfo {
    SessionInfo {
        hibernated,
        activity: Some(wire::Activity::Idle),
        ..SessionInfo::named(SESSION, "agent")
    }
}

/// A loopback pair: the app's end, and the other machine's.
fn pair() -> (Connection, Connection) {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let app = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    let (host, _) = listener.accept().unwrap();
    (
        Connection::plain(Stream::Tcp(app), MACHINE.into()).unwrap(),
        Connection::plain(Stream::Tcp(host), "tab".into()).unwrap(),
    )
}

/// What the tab sent on its session, in order.
struct Played {
    session: Arc<RemoteSession>,
    items: async_channel::Receiver<Incoming>,
    host: async_channel::Receiver<Value>,
    sent: Vec<Value>,
    _host: Connection,
    /// The machine's own connection's other end, kept open.
    _machine: Connection,
}

/// The app paired with a machine whose server lists `sessions`, and a tab
/// following [`SESSION`] there, attached through a played connection.
fn tab(
    sessions: Vec<SessionInfo>,
    cx: &mut TestAppContext,
) -> (Entity<SessionView>, Played, &mut VisualTestContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_reduce_motion(true);
        // The machine this computer keeps, whose server the test plays.
        remote::load(None, None, false, cx);
    });
    let (machine_side, machine_host) = pair();
    cx.update(|cx| {
        remote::serve_machine(
            SavedMachine {
                name: MACHINE.into(),
                host: "studio".into(),
                port: 22,
                fingerprint: KEY.into(),
            },
            machine_side,
            &json!({"version": 1}),
            sessions,
            cx,
        );
    });
    let (app_side, host_side) = pair();
    let (session, items) = RemoteSession::new(SESSION);
    session.attach(Arc::new(app_side));
    let (view, cx) = cx.add_window_view(|window, cx| {
        let at = remote::SessionRef {
            machine: KEY.into(),
            machine_name: MACHINE.into(),
            session: SESSION.into(),
            title: "agent".into(),
        };
        let mut view = SessionView::new_remote(std::env::temp_dir(), at, window, cx);
        view.backend.started = true;
        view.backend.status = BackendStatus::Ready(Link::Remote(session.clone()));
        view
    });
    let mut played = Played {
        session,
        items,
        host: host_side.incoming(),
        sent: Vec::new(),
        _host: host_side,
        _machine: machine_host,
    };
    // The attachment the tab starts with: the host's snapshot of its
    // conversation, and the Desktop channel it probes and settles, none of
    // it the tab asking on its own.
    session_attached(&played);
    played.settle_answering(&view, cx, true);
    played.sent.clear();
    (view, played, cx)
}

impl Played {
    /// Hand the tab what its host sent and collect what it sends, until
    /// nothing moves.
    fn settle(&mut self, view: &Entity<SessionView>, cx: &mut VisualTestContext) {
        self.settle_answering(view, cx, false);
    }

    /// [`Self::settle`], with a host that answers the tab's Desktop channel
    /// (`desktop_answer`) when `answering`.
    fn settle_answering(
        &mut self,
        view: &Entity<SessionView>,
        cx: &mut VisualTestContext,
        answering: bool,
    ) {
        let deadline = Instant::now() + DEADLINE;
        loop {
            cx.run_until_parked();
            let mut moved = false;
            while let Ok(message) = self.host.try_recv() {
                moved = true;
                if answering {
                    for reply in desktop_answer(&message) {
                        self.session.deliver(&reply);
                    }
                }
                self.sent.push(message);
            }
            let items: Vec<Incoming> = std::iter::from_fn(|| self.items.try_recv().ok()).collect();
            if !items.is_empty() {
                moved = true;
                view.update_in(cx, |view, window, cx| view.handle_batch(items, window, cx));
            }
            if !moved && self.quiet(cx) {
                return;
            }
            assert!(Instant::now() < deadline, "the played exchange never ended");
        }
    }

    /// Whether the connection is quiet for a moment: what the tab sends
    /// leaves on a writer thread and crosses a loopback pair, so an empty
    /// channel right now is not the end of what it sent.
    fn quiet(&self, cx: &mut VisualTestContext) -> bool {
        for _ in 0..3 {
            std::thread::sleep(Duration::from_millis(5));
            cx.run_until_parked();
            if !self.host.is_empty() {
                return false;
            }
        }
        true
    }

    /// The requests the tab sent to wake its session.
    fn woke(&self) -> Vec<Value> {
        self.sent_of("request")
            .into_iter()
            .filter(|request| request["command"]["type"] == "get_state")
            .collect()
    }

    /// Answer the request the tab sent last, as its host would.
    fn answer(&mut self, view: &Entity<SessionView>, cx: &mut VisualTestContext, data: Value) {
        let id = self
            .sent
            .last()
            .and_then(|message| message["id"].as_str())
            .expect("a request to answer")
            .to_string();
        let record = json!({"type": "response", "command": "get_state", "success": true,
                            "data": data});
        self.session.deliver(&wire::response(SESSION, &id, record));
        self.settle(view, cx);
    }

    /// What the tab sent of `kind`.
    fn sent_of(&self, kind: &str) -> Vec<Value> {
        self.sent
            .iter()
            .filter(|message| message["type"] == kind)
            .cloned()
            .collect()
    }

    /// The Desktop requests the tab sent, as their documents.
    fn desktop(&self) -> Vec<Value> {
        self.sent_of("desktop")
            .iter()
            .filter_map(|message| serde_json::from_str(message["payload"].as_str()?).ok())
            .collect()
    }
}

/// The host's snapshot of its conversation, which every attachment gets.
fn session_attached(played: &Played) {
    played.session.deliver(&wire::snapshot(
        SESSION,
        json!([{"role": "user", "content": "hello"}]),
        json!({"isStreaming": false}),
        Vec::new(),
    ));
}

/// What a host with Gentle Desktop answers to a request of the tab: its
/// command listing, and the channel's capabilities and snapshot, which let
/// the tab ask its own questions.
fn desktop_answer(message: &Value) -> Vec<Value> {
    let id = message["id"].as_str().unwrap_or_default();
    let handled = || {
        wire::response(
            SESSION,
            id,
            json!({"type": "response", "command": "prompt", "success": true,
                   "data": {"disposition": "handled"}}),
        )
    };
    match message["type"].as_str() {
        Some("request") => {
            let data = match message["command"]["type"].as_str() {
                Some("get_commands") => json!({"commands": [
                    {"name": "gentle:desktop",
                     "description": "Handle a versioned Gentle Desktop RPC request",
                     "source": "extension"},
                ]}),
                _ => json!({}),
            };
            vec![wire::response(
                SESSION,
                id,
                json!({"type": "response", "command": "x", "success": true, "data": data}),
            )]
        }
        Some("desktop") => {
            let payload = message["payload"].as_str().unwrap_or_default();
            let document: Value = wire::desktop_command(payload, TAG)
                .ok()
                .and_then(|tagged| {
                    let message = tagged["message"].as_str()?;
                    serde_json::from_str(message.strip_prefix(&format!("{PROMPT_COMMAND} "))?).ok()
                })
                .unwrap_or_default();
            let data = match document["method"].as_str() {
                Some("capabilities") => json!({"schema": SCHEMA, "command": PROMPT_COMMAND,
                    "widget": WIDGET_KEY, "methods": ["get_status", "get_snapshot", "get_config"],
                    "events": []}),
                Some("get_snapshot") => json!({"schema": SCHEMA, "sequence": 1, "state": {}}),
                _ => return vec![handled()],
            };
            let line = json!({"schema": SCHEMA, "kind": "response",
                "requestId": document["requestId"], "ok": true, "data": data});
            let widget = json!({"type": "extension_ui_request", "id": "w",
                "method": "setWidget", "widgetKey": WIDGET_KEY,
                "widgetLines": [line.to_string()]});
            let Some(record) = wire::desktop_record(widget, TAG) else {
                return vec![handled()];
            };
            vec![handled(), wire::event(SESSION, record)]
        }
        _ => Vec::new(),
    }
}

/// One frame of the workspace, which tells every agent pane whether its
/// session sleeps and whether it is on screen.
fn frame(view: &Entity<SessionView>, on_screen: bool, cx: &mut VisualTestContext) {
    view.update(cx, |view, cx| view.sync_sleep(on_screen, cx));
}

/// Every request the tab makes of itself: the read a screen asked for, and
/// the channel's pumps, run as a frame or an event would run them.
fn ask_on_its_own(view: &Entity<SessionView>, cx: &mut VisualTestContext) {
    view.update(cx, |view, cx| {
        let _ = view.config_get(ConfigStore::Models, cx);
        let _ = view.read(ReadRequest::Status, cx);
        view.sync_config(cx);
        view.sync_output(cx);
        view.sync_review(cx);
        view.sync_reads(cx);
    });
}

#[gpui_kit::test]
fn a_session_asleep_is_asked_nothing_on_its_own(cx: &mut TestAppContext) {
    let (view, mut played, cx) = tab(vec![listed(true)], cx);
    // A background tab: its frame runs, and it is not on screen.
    frame(&view, false, cx);
    ask_on_its_own(&view, cx);
    played.settle(&view, cx);
    assert!(
        played.sent.is_empty(),
        "an asleep session was asked {:?}",
        played.sent
    );
    // A screen that would read from it keeps its own path instead.
    assert_eq!(
        view.read_with(cx, |view, _| view.read_support(DesktopMethod::GetStatus)),
        ReadSupport::Legacy
    );
    assert!(played.desktop().is_empty());
}

#[gpui_kit::test]
fn showing_a_sleeping_tab_wakes_it_once_and_asks_nothing_else(cx: &mut TestAppContext) {
    let (view, mut played, cx) = tab(vec![listed(true)], cx);
    // The tab is on screen for a few frames.
    for _ in 0..3 {
        frame(&view, true, cx);
    }
    played.settle(&view, cx);
    let waking = played.woke();
    assert_eq!(waking.len(), 1, "the show asked {:?}", played.sent);
    assert!(played.desktop().is_empty());

    // The agent it started answers: this show asks nothing more.
    played.answer(
        &view,
        cx,
        json!({"isStreaming": false, "model": {"id": "m", "name": "M"}}),
    );
    for _ in 0..3 {
        frame(&view, true, cx);
    }
    played.settle(&view, cx);
    assert_eq!(played.woke().len(), 1);

    // Leaving the screen and coming back is another show: it wakes it again.
    frame(&view, false, cx);
    frame(&view, true, cx);
    played.settle(&view, cx);
    assert_eq!(played.woke().len(), 2, "{:?}", played.sent);
}

#[gpui_kit::test]
fn hibernation_wake_disconnect_adds_no_error_notice(cx: &mut TestAppContext) {
    use gentle_core::transcript::Item;

    let (view, mut played, cx) = tab(vec![listed(true)], cx);
    let notices = |cx: &mut VisualTestContext| {
        view.read_with(cx, |view, _| {
            view.transcript
                .items
                .iter()
                .filter_map(|item| match item {
                    Item::Notice { text, .. } => Some(text.clone()),
                    _ => None,
                })
                .collect::<Vec<_>>()
        })
    };
    let before = notices(cx);
    frame(&view, true, cx);
    played.settle(&view, cx);
    assert_eq!(played.woke().len(), 1);

    // Loss both fails the pending request and tells the tab it is reconnecting.
    played.session.lost();
    played.settle(&view, cx);
    assert!(view.read_with(cx, |view, _| view.reconnecting()));
    assert_eq!(notices(cx), before, "the reconnect state is enough");
    assert_eq!(played.woke().len(), 1);
}

#[gpui_kit::test]
fn hibernation_wake_still_reports_a_relay_refusal(cx: &mut TestAppContext) {
    use gentle_core::hibernation::Sleep;
    use gentle_core::transcript::{Item, NoticeLevel};

    let (view, mut played, cx) = tab(vec![listed(true)], cx);
    frame(&view, true, cx);
    played.settle(&view, cx);
    let wakes = played.woke();
    assert_eq!(wakes.len(), 1);
    let refusal = "the agent could not start";
    played
        .session
        .deliver(&json!({"type":"error", "id":wakes[0]["id"], "message":refusal}));
    played.settle(&view, cx);
    view.read_with(cx, |view, _| {
        assert_eq!(view.sleep(), Sleep::Asleep);
        assert!(!view.reconnecting());
        assert!(matches!(
            view.transcript.items.last(),
            Some(Item::Notice { level: NoticeLevel::Error, text }) if text == refusal
        ));
    });
    frame(&view, true, cx);
    played.settle(&view, cx);
    assert_eq!(played.woke().len(), 1);
}

#[gpui_kit::test]
fn hibernation_wake_deadline_leaves_a_later_show_one_retry(cx: &mut TestAppContext) {
    use gentle_core::hibernation::Sleep;

    let (view, mut played, cx) = tab(vec![listed(true)], cx);
    frame(&view, true, cx);
    played.settle(&view, cx);
    assert_eq!(played.woke().len(), 1);
    let sleep = |cx: &mut VisualTestContext| view.read_with(cx, |view, _| view.sleep());
    assert_eq!(sleep(cx), Sleep::Waking);

    cx.executor().advance_clock(Duration::from_secs(29));
    played.settle(&view, cx);
    assert_eq!(sleep(cx), Sleep::Waking);

    cx.executor().advance_clock(Duration::from_secs(1));
    played.settle(&view, cx);
    assert_eq!(
        sleep(cx),
        Sleep::Asleep,
        "stop saying Waking on a silent relay"
    );
    assert!(!view.read_with(cx, |view, _| view.reconnecting()));

    frame(&view, true, cx);
    ask_on_its_own(&view, cx);
    played.settle(&view, cx);
    assert_eq!(
        played.woke().len(),
        1,
        "no automatic retry on the same show"
    );
    assert!(
        played.desktop().is_empty(),
        "don't poll a still-asleep session"
    );

    frame(&view, false, cx);
    for _ in 0..3 {
        frame(&view, true, cx);
    }
    played.settle(&view, cx);
    let wakes = played.woke();
    assert_eq!(wakes.len(), 2);
    assert_ne!(wakes[0]["id"], wakes[1]["id"]);
    assert_eq!(sleep(cx), Sleep::Waking);

    let old = wakes[0]["id"].as_str().unwrap();
    played.session.deliver(&wire::response(
        SESSION,
        old,
        json!({"type":"response", "command":"get_state", "success":true, "data":{}}),
    ));
    played.settle(&view, cx);
    assert_eq!(
        sleep(cx),
        Sleep::Waking,
        "the old reply cannot finish the retry"
    );
    played.answer(&view, cx, json!({"isStreaming": false}));
    assert_eq!(sleep(cx), Sleep::Asleep);
}

#[gpui_kit::test]
fn hibernation_wake_ignores_a_late_success_after_retry(cx: &mut TestAppContext) {
    late_wake_reply_after_retry(cx, |id| {
        wire::response(
            SESSION,
            id,
            json!({"type":"response", "command":"get_state", "success":true,
                   "data":{"sessionName":"stale"}}),
        )
    });
}

#[gpui_kit::test]
fn hibernation_wake_ignores_a_late_refusal_after_retry(cx: &mut TestAppContext) {
    late_wake_reply_after_retry(
        cx,
        |id| json!({"type":"error", "id":id, "message":"the first wake failed"}),
    );
}

fn late_wake_reply_after_retry(cx: &mut TestAppContext, late: impl FnOnce(&str) -> Value) {
    use gentle_core::hibernation::Sleep;

    let (view, mut played, cx) = tab(vec![listed(true)], cx);
    frame(&view, true, cx);
    played.settle(&view, cx);
    cx.executor().advance_clock(Duration::from_secs(30));
    played.settle(&view, cx);
    frame(&view, false, cx);
    frame(&view, true, cx);
    played.settle(&view, cx);
    let wakes = played.woke();
    assert_eq!(wakes.len(), 2);
    played.answer(&view, cx, json!({"sessionName": "current"}));
    let items = view.read_with(cx, |view, _| {
        assert_eq!(view.sleep(), Sleep::Asleep);
        assert_eq!(view.session_name.as_deref(), Some("current"));
        view.transcript.items.len()
    });

    played
        .session
        .deliver(&late(wakes[0]["id"].as_str().unwrap()));
    played.settle(&view, cx);
    view.read_with(cx, |view, _| {
        assert_eq!(view.sleep(), Sleep::Asleep);
        assert_eq!(view.session_name.as_deref(), Some("current"));
        assert_eq!(view.transcript.items.len(), items, "no new error notice");
    });
}

#[gpui_kit::test]
fn a_server_that_never_says_leaves_the_tab_as_it_was(cx: &mut TestAppContext) {
    // A server from before hibernation: its list says nothing of it.
    let (view, mut played, cx) = tab(vec![SessionInfo::named(SESSION, "agent")], cx);
    // Showing it wakes nothing, since nothing was asleep.
    frame(&view, true, cx);
    played.settle(&view, cx);
    assert!(
        played.sent.is_empty(),
        "an awake session was asked {:?}",
        played.sent
    );
    // And it asks its own questions as it always did.
    ask_on_its_own(&view, cx);
    played.settle(&view, cx);
    assert!(
        played.sent_of("request").is_empty(),
        "an awake session was woken: {:?}",
        played.sent
    );
    assert!(
        !played.desktop().is_empty(),
        "the tab asked nothing at all: {:?}",
        played.sent
    );
    assert!(
        view.read_with(cx, |view, _| view.sleep().asks_on_its_own()),
        "an old server's session was taken for a sleeping one"
    );
    assert_ne!(
        view.read_with(cx, |view, _| view.read_support(DesktopMethod::GetStatus)),
        ReadSupport::Legacy,
        "a screen fell back to its own path for an awake session"
    );
}

/// The attachment the tab follows its session through, to tell a restart of
/// it from the tab keeping the one it has.
fn attachment(view: &Entity<SessionView>, cx: &mut VisualTestContext) -> Arc<RemoteSession> {
    view.read_with(cx, |view, _| match view.link() {
        Some(Link::Remote(session)) => session,
        _ => panic!("the tab is not following its session"),
    })
}

#[gpui_kit::test]
fn a_settings_change_does_not_restart_a_sleeping_session(cx: &mut TestAppContext) {
    let (view, mut played, cx) = tab(vec![listed(true)], cx);
    frame(&view, false, cx);
    let before = attachment(&view, cx);
    // A settings change and an update restart every tab's backend; a session
    // asleep has none to restart, and its next wake reads them as they are.
    view.update_in(cx, |view, window, cx| {
        view.reload_models(window, cx);
        view.restart_for_update(window, cx);
    });
    played.settle(&view, cx);
    assert!(
        Arc::ptr_eq(&before, &attachment(&view, cx)),
        "the backend of a sleeping session was restarted"
    );
    assert!(
        played.sent.is_empty(),
        "a sleeping session was restarted: {:?}",
        played.sent
    );
}

#[gpui_kit::test]
fn a_settings_change_restarts_an_awake_session_as_it_always_did(cx: &mut TestAppContext) {
    // The same call without a session asleep: the tab restarts its backend,
    // which attaches to the session again (and wakes it).
    let (view, mut played, cx) = tab(vec![SessionInfo::named(SESSION, "agent")], cx);
    frame(&view, false, cx);
    let before = attachment(&view, cx);
    view.update_in(cx, |view, window, cx| view.restart_for_update(window, cx));
    played.settle(&view, cx);
    assert!(
        !Arc::ptr_eq(&before, &attachment(&view, cx)),
        "an awake session was not restarted"
    );
}
