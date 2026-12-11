//! One tab: a `gentle-shell --mode rpc` backend and its conversation UI.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::input::{InputEvent, InputState, TextareaState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::text::TextViewState;
use gpui_kit::*;
use pi_rpc::desktop_rpc::DesktopMethod;
use pi_rpc::{UiAnswer, UiMethod};

use crate::shared::{language, ui};
use gentle_core::double_interrupt::{self, Outcome};
use gentle_core::skill_source::{SkillScope, SkillSource};
use gentle_core::transcript::{NoticeLevel, Transcript};

mod agents;
mod agents_dock;
mod attachments;
pub(crate) mod builtins;
pub mod chat_width;
mod events;
mod fork;
pub mod input_style;
mod lifecycle;

// A UI test can keep a real session view without launching an RPC process.
#[cfg(test)]
pub(crate) struct InertTestBackend(pub std::rc::Rc<std::cell::Cell<usize>>);

#[cfg(test)]
impl Global for InertTestBackend {}

mod reads;
mod rpc;
mod sleep;
mod state;
mod submit;
pub mod thinking_view;
pub mod todo_style;
mod view;
pub use view::todo_styles::{TodoBrief, tab_ring};
#[cfg(test)]
mod view_tests;

pub use agents::{AgentsPanel, AgentsTab};
pub(crate) use fork::{ForkEvent, ForkView};
pub(crate) use reads::READ_DECIDE_WAIT;
pub(crate) use state::desktop::reads::{
    ReadFailure, ReadOutcome, ReadRequest, ReadSupport, ReadTicket,
};

actions!(session, [Abort, Stop, ToggleAgents]);

pub const CONTEXT: &str = "GentleSession";

/// After an Esc that closed something, how long further Esc presses only
/// close things and never stop the turn.
const ESCAPE_SETTLE: std::time::Duration = std::time::Duration::from_millis(600);

/// How much of the first prompt a tab shows while the session has no name.
const TITLE_CHARS: usize = 48;

/// Requests a tab makes of its window.
pub enum SessionEvent {
    OpenProviders,
    /// An extension's `notify`, for the window's notification center.
    /// Warnings and errors are also toasted by the tab itself.
    Notice {
        level: NoticeLevel,
        message: String,
    },
    /// Something the window chrome shows may have changed: [`SessionView::title`],
    /// [`SessionView::is_running`], [`SessionView::session_file`],
    /// [`SessionView::conversation`], [`SessionView::cwd`] or
    /// [`SessionView::model_choices`]. Streaming
    /// output does not emit it, so the window need not redraw per token.
    ChromeChanged,
    /// A message was sent to the agent (and taken), or its reply finished:
    /// the tab moves to the front when tabs are ordered by activity.
    /// Streaming output, failed sends and stopped turns don't emit it.
    Activity,
    /// The session's Agents window was opened or closed.
    AgentsPanelChanged,
    /// A helper was picked in the composer's Helpers card: show its
    /// activity in the docked Agents panel when it is open, else in the
    /// Agents window ([`SessionView::show_agent_activity`]).
    OpenAgentActivity(String),
    /// A Gentle Shell command whose UI is terminal-only was run (typed or
    /// from the palette): open the app's own screen for it instead.
    OpenScreen(gentle_core::commands::Screen),
    /// A typed /bug description, kept in the local report draft.
    BugReport(String),
    /// Explicit music controls or mood text, handled by the window's player.
    MusicCommand(String),
    /// Pi forked this process; restore the original in its old layout.
    ForkCreated {
        original: PathBuf,
    },
    /// The session's Engram status was clicked: the Memory screen on the
    /// project and memory it names.
    OpenMemory(gentle_core::engram::MemoryTarget),
    /// The thinking level was set (and the backend took it): the window
    /// plays that level's surge.
    Effort(String),
    /// Gentle Design's canvas opened, refreshed or stopped: the window keeps
    /// it in its instance tray (or reloads the card already showing it).
    DesignCanvas(crate::features::browser::CanvasNotice),
    /// A shell tool is starting an emulator or simulator: the window follows
    /// that device in its instance tray, without opening a card.
    Device(gentle_core::devices::LaunchIntent),
    /// A shell tool drove a device (adb, simctl, Maestro…): the tray shows it
    /// as what the agent is doing with that device.
    DeviceCommand(gentle_core::devices::DeviceCommand),
    /// The user asked for a page (`/web`, a web link clicked in an answer):
    /// the window shows it in a card.
    OpenWeb(String),
    /// A tool printed a local web app's URL: the window keeps it in its
    /// instance tray until the user looks.
    AgentWeb(String),
    /// Show this file in the file viewer, at this line (a code reference
    /// in a generative UI surface).
    OpenFile {
        path: std::path::PathBuf,
        line: Option<u32>,
    },
    /// A second Ctrl+C on the idle agent: close its pane, as ⌘W does (its
    /// confirmations included).
    CloseRequested,
    /// The tab's folder is gone and the person chose a new conversation in
    /// the workspace's folder: the window moves the tab there
    /// ([`SessionView::change_cwd`]), leaving its saved one behind.
    NewInWorkspace,
    /// A toast this tab raised was clicked: the window shows the tab (its
    /// workspace, its tab, its pane).
    Reveal,
}

/// What the window reads from a tab, to emit [`SessionEvent::ChromeChanged`]
/// only when it differs.
#[derive(PartialEq)]
struct Chrome {
    title: String,
    running: bool,
    needs_you: bool,
    session_file: Option<PathBuf>,
    conversation: u64,
    models: u64,
    skills: usize,
    todo: Option<TodoBrief>,
}

pub struct SessionView {
    cwd: PathBuf,
    backend: state::Backend,
    /// Gentle Desktop's RPC channel on this backend (see [`state::desktop`]).
    desktop: state::desktop::Desktop,
    /// Gentle Desktop's permission-mode state on this backend (see
    /// [`state::desktop::permission`]); it borrows `desktop`'s session.
    permission: state::desktop::permission::Permission,
    /// A `reload_credentials` sent after a sign-in, until it answers: a
    /// failure falls back to restarting the tab.
    credentials_reload: Option<ReadTicket>,
    transcript: Transcript,
    /// Rendered Markdown per (item, block): the state, the byte length of
    /// the shown text already pushed and how many Mermaid diagrams it showed
    /// drawn (a new drawing replaces source, so the text is set again).
    markdown: HashMap<(usize, usize), (Entity<TextViewState>, usize, usize)>,
    /// Source and segmentation plan for rendered blocks, discarded on transcript changes.
    segment_plans:
        std::cell::RefCell<HashMap<(usize, usize), (String, gentle_core::markdown::MarkdownPlan)>>,
    /// Which code spans in the answers name a file under `cwd` (see
    /// `view::paths`); remade with `cwd`.
    paths: std::sync::Arc<view::PathLookup>,
    /// What each file tool's card (by item) links, found off the main
    /// thread when the tool's path or status changes (`view::paths`).
    tool_paths: HashMap<usize, view::ToolPath>,
    /// The conversation's Mermaid diagrams, drawn by the diagram renderer.
    diagrams: std::sync::Arc<crate::features::files::MermaidDiagrams>,
    /// The `data:` images messages you sent show, decoded once.
    bubble_images: std::sync::Arc<crate::features::files::EmbeddedImages>,
    expanded: HashSet<usize>,
    /// Expanded answer code cards, keyed by item, text block and source offset.
    expanded_code: HashSet<(usize, usize, usize)>,
    /// Generative UI surfaces the agent showed (`gentle_ui`), rebuilt
    /// from the transcript.
    genui: crate::features::genui::GenUi,
    /// The Agent UI mode this tab's backend was last given (at launch or
    /// by command); a different choice in Configuration gets sent to it.
    genui_mode: gentle_core::genui::mode::Mode,
    /// The canvas this agent was opened beside to read and draw on (the
    /// canvas extension's tools act on it).
    canvas: Option<PathBuf>,
    /// Where this tab's agent runs (`features::backend`), fixed when it
    /// first starts so a restart resumes its conversation in the same place.
    runs_on: Option<gentle_core::backend::Backend>,
    /// This conversation is on screen with nothing over the window (the
    /// workspace says so): its web views may show.
    web_shown: bool,
    /// The backend's events repaint at most ~30 times a second.
    stream_pace: crate::shared::ui::StreamPace,
    /// Another machine's session this tab follows instead of a backend of
    /// its own: conversation-only, never saved.
    remote: Option<crate::features::remote::SessionRef>,
    /// The connection to that machine was lost and the tab waits for it.
    reconnecting: bool,
    /// Its server last listed the session asleep: no agent of its own runs,
    /// and a message of this tab would start one (`sleep.rs`).
    asleep: bool,
    /// The wake attempt shown as "Waking…" while waiting for an answer.
    waking: Option<u64>,
    /// Latest wake attempt, even after its indicator clears.
    wake_attempt: u64,
    /// The tab asked this show to wake it: showing it again asks anew, and no
    /// frame of the same show asks twice.
    wake_asked: bool,
    /// The session of this machine's server the tab's agent runs in, once
    /// it does: a restart starts it again there, under the same id.
    served: Option<String>,
    /// The next start only follows `served` again (it already runs there),
    /// instead of starting it again.
    attach_served: bool,
    /// "Leave running in background": closing the tab only detaches from
    /// its server's session, which then lists detached.
    keep_running: bool,
    /// The person answered "End it on <machine>": closing the tab ends the
    /// agent there, though its machine wouldn't end it on its own.
    end_remote: bool,
    /// The last snapshot of that session: how many of its messages were
    /// settled (all but the last, which may have been mid-turn), and a hash
    /// of its session id and them (`rpc::conversation_key`).
    remote_shown: Option<(usize, u64)>,
    composer: Entity<TextareaState>,
    /// The composer has the keyboard: its border takes the accent.
    composer_focused: bool,
    /// When the composer last took the keyboard: its pulse plays for
    /// `PULSE` from then (see `composer_shell`), a frame at a time.
    composer_pulse: Option<std::time::Instant>,
    /// Pixel kisses floating up from the caret as you type: when each was
    /// blown, where, and its number (for its own drift and size).
    kisses: Vec<(std::time::Instant, Point<Pixels>, usize)>,
    kisses_blown: usize,
    /// The composer's text length last time, to tell typing from deleting.
    composer_len: usize,
    /// The `@` file menu's files and highlight (see `view::path_menu`):
    /// references are inline text, so nothing here becomes a tile.
    path_menu: view::PathMenu,
    /// Images waiting to go with the next prompt, shown as the numbered
    /// thumbnails of its strip and sent in that order; the N-th is the one
    /// the text's `[Image #N]` token names.
    attachments: Vec<attachments::Attachment>,
    /// Regular files waiting to go with the next prompt, shown as cards in
    /// the same strip and sent as paths in the prompt's `message`.
    files: Vec<attachments::AttachedFile>,
    /// The attached files are being checked against the disk, off the UI
    /// thread, before the prompt is sent (see `submit`): a second Enter while
    /// one runs starts nothing, so a press sends once. Every answer clears it
    /// before it decides, whatever it decides (a composer the user changed
    /// while the check was out included), so it can never keep the next Enter
    /// from asking the disk again. It is a field of this view, so a view
    /// dropped while its check is out takes the flag with it: nothing else
    /// holds or inherits it.
    checking_files: bool,
    /// Long pastes waiting to go with the next prompt, each sent in place
    /// of its `[Pasted text #N]` token: the N-th is `pasted[N - 1]`.
    pasted: Vec<attachments::PastedText>,
    /// Decoded conversation images, by data hash.
    image_cache: attachments::ImageCache,
    extension: state::ExtensionUi,
    dialog_input: Entity<TextareaState>,
    activity: state::TurnActivity,
    agents_panel: AgentsPanel,
    agents_dock: agents::AgentsDockState,
    /// This session's live permission mode (Gentle Shell's `gentle:mode`
    /// status), and the default new sessions start in. Both follow Desktop
    /// RPC's `get_permission_mode` / `set_permission_mode` /
    /// `permission_mode_changed` once that slice answers. `default_mode`
    /// starts as `permission-mode.json`, only a placeholder until then and
    /// the source for an older Shell without Desktop RPC.
    mode: Option<gentle_core::gentle_state::PermissionMode>,
    default_mode: Option<gentle_core::gentle_state::PermissionMode>,
    _agents_ticker: Task<()>,
    /// The background job output on screen and its poll.
    job_output: agents::JobOutputView,
    todo: state::TodoIsland,
    git: state::GitStatus,
    models: state::Models,
    usage: state::Usage,
    commands: Vec<(String, String)>,
    /// The prompts sent from this tab, for ↑/↓ in the composer.
    prompt_history: gentle_core::prompt_history::PromptHistory,
    /// Each skill's folder, by name (without `skill:`).
    skill_dirs: Vec<(String, PathBuf)>,
    /// Where each skill comes from, by command name (`skill:…`).
    skill_sources: HashMap<String, SkillSource>,
    session_name: Option<String>,
    session_file: Option<PathBuf>,
    fork_pending: bool,
    /// Which conversation the tab shows, counting each time another one
    /// replaces it on this backend (`/new`, `/clone`, switching to
    /// another session); a restart or resume on the same one keeps it.
    conversation: u64,
    title: Option<String>,
    /// The title the tab had when the window last saved it: shown from the
    /// first frame of a restored tab, so it doesn't step through the folder
    /// and the first prompt while the conversation loads.
    restored_title: Option<String>,
    /// The conversation a model was asked to title ([`Self::conversation`]),
    /// so each one is asked once.
    title_asked: Option<u64>,
    _title_task: Task<()>,
    active_shell: Option<usize>,
    banner: crate::shared::banner::BannerConfig,
    banner_reveal: f32,
    _banner_anim: Task<()>,
    /// The conversation's virtualized list and its per-item display caches.
    list: view::TranscriptList,
    /// Where the live indicators of the conversation and the composer sit,
    /// and the layer that draws them moving (see [`crate::shared::overlay`]).
    live_slots: crate::shared::overlay::LiveSlots,
    live_layer: Entity<crate::shared::overlay::LiveLayer>,
    /// What the window was last told about: see [`SessionEvent::ChromeChanged`].
    chrome: Option<Chrome>,
    /// The pane's own width, measured each frame; narrow layouts adapt to it.
    pane_width: std::rc::Rc<std::cell::Cell<f32>>,
    /// Files are being dragged over this tab: it wears its drop veil. Written
    /// in two places: [`SessionView::follow_file_drag`], from every drag move
    /// of a file drag, and the frame itself, which clears it once no drag is
    /// live any more (a drop, a release elsewhere, a cancelled drag, a drag
    /// that left the window), since GPUI has no drag-leave hook.
    drop_over: bool,
    focus_handle: FocusHandle,
    _io: Task<()>,
    /// Reads the resumed session file while the backend starts; a restart
    /// drops it with the read.
    _preload: Task<()>,
    /// Reads the agent home's default model while the backend starts; a
    /// restart drops it with the read.
    _provisional: Task<()>,
    /// Starts the backend once setup stops installing (`start_after_setup`).
    _after_setup: Task<()>,
    _subscriptions: Vec<Subscription>,
    /// View-only state: live timers, the prompt in flight, picker highlights.
    live: view::Live,
    model_search: Entity<InputState>,
    history_search: Entity<InputState>,
    /// The `notify` output of the extension command last sent.
    capture: Option<builtins::Capture>,
    /// Numbers [`builtins::Capture`]s, to match Pi's replies.
    capture_seq: u64,
    /// This tab's window, for work that finishes outside a window update.
    window_handle: AnyWindowHandle,
    /// The local UTC offset in seconds, read once per tab: the plan-limits
    /// chip's reset clock uses it (never a `date` call per frame).
    local_offset: std::cell::OnceCell<i64>,
    /// When the plan-limits chip last asked for the subscription usage while
    /// it had nothing to show: the chip is hidden without data, so it can't
    /// wait for its card to open (at most once per `PLAN_SEED_EVERY`).
    plan_seed_asked: std::cell::Cell<Option<std::time::Instant>>,
}

impl EventEmitter<SessionEvent> for SessionView {}

/// Where a skill comes from, as the `/` menu and the palette word it:
/// the package spec or folder with its scope, the package a launch option
/// loaded it from, or an unknown source.
pub fn skill_source_text(source: &SkillSource, cx: &App) -> String {
    let scoped = |place: &str, scope: &Option<SkillScope>| {
        let key = match scope {
            Some(SkillScope::User) => "session.skill_source.user",
            Some(SkillScope::Project) => "session.skill_source.project",
            Some(SkillScope::Temporary) => "session.skill_source.temporary",
            None => return place.to_string(),
        };
        format!("{place} · {}", language::text(cx, key))
    };
    match source {
        SkillSource::Package { spec, scope } => scoped(spec, scope),
        SkillSource::Folder { dir, scope } => scoped(dir, scope),
        SkillSource::Launch { from } => format!(
            "{from} · {}",
            language::text(cx, "session.skill_source.launch")
        ),
        SkillSource::Unknown => language::text(cx, "session.skill_source.unknown"),
    }
}

impl SessionView {
    /// `start_now: false` defers the backend until [`Self::ensure_started`]
    /// (tabs that are not shown yet); `prompt` and a resumed session still
    /// run once it starts.
    pub fn new(
        cwd: PathBuf,
        prompt: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
        start_now: bool,
    ) -> Self {
        let composer = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 10)
                .submit_on_enter(true)
                .placeholder(language::text(cx, "session.tab.placeholder"))
        });
        let dialog_input = cx.new(|cx| TextareaState::new(window, cx).auto_grow(1, 8));
        let model_search = cx.new(|cx| {
            InputState::new(window, cx).placeholder(language::text(cx, "session.tab.search_models"))
        });
        let history_search = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(language::text(cx, "session.tab.search_prompts"))
        });
        // GPUI keeps decoded images until told to drop them.
        cx.on_release(|this, cx| {
            this.image_cache.release_all(cx);
            for attachment in this.attachments.drain(..) {
                attachment.image.remove_asset(cx);
            }
        })
        .detach();
        let weak = cx.entity().downgrade();
        crate::features::diagnostics::watch_tab(weak.clone());
        let subscriptions = vec![
            cx.subscribe_in(
                &composer,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter { shift: false, .. } => this.submit(window, cx),
                    InputEvent::Change => {
                        this.sync_tokens(window, cx);
                        this.blow_kiss(cx);
                        cx.notify();
                    }
                    InputEvent::Focus | InputEvent::Blur => {
                        this.composer_focused = matches!(event, InputEvent::Focus);
                        if this.composer_focused {
                            this.start_composer_pulse(cx);
                        }
                        cx.notify();
                    }
                    _ => {}
                },
            ),
            cx.subscribe_in(
                &dialog_input,
                window,
                |this, _, event: &InputEvent, window, cx| {
                    if let InputEvent::PressEnter {
                        secondary,
                        shift: false,
                    } = event
                    {
                        let submits = match this.extension.dialogs.front().map(|d| &d.method) {
                            Some(UiMethod::Input { .. }) => true,
                            Some(UiMethod::Editor { .. }) => *secondary,
                            _ => false,
                        };
                        if submits {
                            let value = this.dialog_input.read(cx).value().to_string();
                            this.answer_dialog(UiAnswer::Value(value), window, cx);
                        }
                    }
                },
            ),
            cx.subscribe(&history_search, |this, _, event: &InputEvent, cx| {
                if let InputEvent::Change = event {
                    this.live.history_cursor = 0;
                    this.live.history_scroll.scroll_to_item(0);
                    cx.notify();
                }
            }),
            cx.subscribe(&model_search, |this, _, event: &InputEvent, cx| {
                if let InputEvent::Change = event {
                    this.model_query_changed(cx);
                }
            }),
            // Ctrl+C must beat Copy (Ctrl+C off macOS) unless text is
            // selected, and every other key drops its pending first press
            // (and a pending first Esc).
            // The model picker's, the `@` file menu's and the `/` menu's
            // ↑/↓/Enter must beat the focused search field and composer (and
            // the `@` menu's arrows beat ↑/↓ prompt history).
            cx.intercept_keystrokes(move |event, window, cx| {
                let consumed = weak
                    .update(cx, |this, cx| {
                        this.escape_key(&event.keystroke, cx);
                        this.interrupt_key(&event.keystroke, window, cx)
                            || this.history_picker_key(&event.keystroke, window, cx)
                            || this.model_picker_key(&event.keystroke, window, cx)
                            || this.path_menu_key(&event.keystroke, window, cx)
                            || this.history_key(&event.keystroke, window, cx)
                            || this.slash_menu_key(&event.keystroke, window, cx)
                    })
                    .unwrap_or(false);
                if consumed {
                    cx.stop_propagation();
                }
            }),
            // Configuration › Agent UI changed: tell this tab's extension.
            crate::features::genui::mode::follow(cx, |this, _, cx| this.sync_genui_mode(cx)),
            // The diagram renderer was installed (or failed), or the theme
            // turned light or dark: draw Mermaid blocks already shown in its
            // colors, or show why not.
            cx.observe_global::<crate::features::files::DiagramRendererState>(|this, cx| {
                this.redraw_diagrams(cx)
            }),
            cx.observe_global::<crate::shared::themes::Themes>(|this, cx| this.redraw_diagrams(cx)),
            // Configuration › Appearance › Input style changed: draw in it.
            input_style::follow(cx),
            // Configuration › Appearance › Conversation width changed.
            chat_width::follow(cx),
            // Configuration › Appearance › Task list changed: show it so.
            todo_style::follow(cx),
            // Thinking shown or hidden (the effort card): every tab follows.
            thinking_view::follow(cx),
            // A language chosen later: the composer and the two pickers keep
            // the prompt they were made with until they are given the new one.
            cx.observe_global_in::<language::InterfaceLanguage>(window, |this, window, cx| {
                this.refresh_placeholders(window, cx)
            }),
        ];
        let live_slots = crate::shared::overlay::LiveSlots::default();
        let live_layer = cx.new(|_| crate::shared::overlay::LiveLayer::new(live_slots.clone()));
        let paths = std::sync::Arc::new(view::PathLookup::new(cwd.clone()));
        let mut this = Self {
            cwd,
            backend: state::Backend::new(prompt),
            desktop: state::desktop::Desktop::default(),
            permission: state::desktop::permission::Permission::default(),
            transcript: Transcript::default(),
            markdown: HashMap::new(),
            segment_plans: Default::default(),
            paths,
            tool_paths: HashMap::new(),
            diagrams: Default::default(),
            bubble_images: Default::default(),
            expanded: HashSet::new(),
            expanded_code: HashSet::new(),
            genui: Default::default(),
            genui_mode: crate::features::genui::mode::mode(cx),
            canvas: None,
            runs_on: None,
            web_shown: false,
            stream_pace: Default::default(),
            remote: None,
            reconnecting: false,
            asleep: false,
            waking: None,
            wake_attempt: 0,
            wake_asked: false,
            served: None,
            attach_served: false,
            keep_running: false,
            end_remote: false,
            remote_shown: None,
            composer,
            composer_focused: false,
            composer_pulse: None,
            kisses: Vec::new(),
            kisses_blown: 0,
            composer_len: 0,
            path_menu: view::PathMenu::default(),
            attachments: Vec::new(),
            files: Vec::new(),
            checking_files: false,
            pasted: Vec::new(),
            image_cache: attachments::ImageCache::default(),
            extension: state::ExtensionUi::default(),
            dialog_input,
            activity: state::TurnActivity::default(),
            agents_panel: AgentsPanel::default(),
            agents_dock: agents::AgentsDockState::default(),
            mode: None,
            default_mode: crate::shared::gentle_state::read_default_mode(
                &pi_rpc::resolve_homes().config,
            ),
            _agents_ticker: Task::ready(()),
            job_output: agents::JobOutputView::default(),
            todo: state::TodoIsland::default(),
            git: state::GitStatus::default(),
            models: state::Models::default(),
            usage: state::Usage::default(),
            pane_width: std::rc::Rc::new(std::cell::Cell::new(10_000.)),
            drop_over: false,
            commands: Vec::new(),
            prompt_history: Default::default(),
            skill_dirs: Vec::new(),
            skill_sources: HashMap::new(),
            session_name: None,
            session_file: None,
            fork_pending: false,
            conversation: 0,
            title: None,
            restored_title: None,
            title_asked: None,
            _title_task: Task::ready(()),
            active_shell: None,
            credentials_reload: None,
            banner: crate::shared::banner::read_config(&pi_rpc::resolve_homes().config),
            banner_reveal: 0.0,
            _banner_anim: Task::ready(()),
            list: view::TranscriptList::new(),
            live_slots,
            live_layer,
            chrome: None,
            focus_handle: cx.focus_handle(),
            _io: Task::ready(()),
            _preload: Task::ready(()),
            _provisional: Task::ready(()),
            _after_setup: Task::ready(()),
            _subscriptions: subscriptions,
            live: view::Live::default(),
            model_search,
            history_search,
            capture: None,
            capture_seq: 0,
            window_handle: window.window_handle(),
            local_offset: std::cell::OnceCell::new(),
            plan_seed_asked: std::cell::Cell::new(None),
        };
        if start_now {
            this.ensure_started(window, cx);
        }
        this
    }

    /// A language chosen later reaches the prompts this tab keeps between
    /// frames: the composer's, the model picker's and the prompt history's.
    fn refresh_placeholders(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let composer = language::text(cx, "session.tab.placeholder");
        self.composer
            .update(cx, |state, cx| state.set_placeholder(composer, window, cx));
        let models = language::text(cx, "session.tab.search_models");
        self.model_search
            .update(cx, |state, cx| state.set_placeholder(models, window, cx));
        let prompts = language::text(cx, "session.tab.search_prompts");
        self.history_search
            .update(cx, |state, cx| state.set_placeholder(prompts, window, cx));
        cx.notify();
    }

    /// The layer this view's live indicators move on (pulses, shimmers,
    /// spinners, the composer's orbit; see [`crate::shared::overlay`]).
    /// Whatever draws this view draws the layer right after it, over its
    /// bounds, outside this view: a frame of the layer then redraws the
    /// layer and the views above it, and this view is reused from cache.
    /// Without it the indicators don't show.
    pub fn live_layer(&self) -> Entity<crate::shared::overlay::LiveLayer> {
        self.live_layer.clone()
    }

    /// A tab following another machine's session `at`; `cwd` is the
    /// workspace's folder. It attaches when first shown.
    pub fn new_remote(
        cwd: PathBuf,
        at: crate::features::remote::SessionRef,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self::new(cwd, None, window, cx, false);
        this.remote = Some(at);
        this
    }

    /// A local tab for the session `id` already running in this machine's
    /// server, in `cwd`: it follows that agent when first shown.
    pub fn new_served(
        cwd: PathBuf,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self::new(cwd, None, window, cx, false);
        this.served = Some(id);
        this.attach_served = true;
        this
    }

    /// The session of this machine's server the tab's agent runs in.
    pub fn served(&self) -> Option<&str> {
        self.served.as_deref()
    }

    /// The server session this tab's agent runs in, as its machine's key
    /// and the session's id: this machine's, or another machine's server.
    /// A paired machine's tab isn't one: closing it detaches unless the
    /// person answered "End it there".
    pub fn on_server(&self, cx: &App) -> Option<(String, String)> {
        match (&self.served, &self.remote) {
            (Some(served), _) => Some((
                gentle_core::remote_machines::THIS_MACHINE.to_string(),
                served.clone(),
            )),
            (None, Some(at)) if crate::features::remote::is_server(&at.machine, cx) => {
                Some((at.machine.clone(), at.session.clone()))
            }
            _ => None,
        }
    }

    /// Closing the tab leaves its agent running in its server, detached,
    /// instead of ending it.
    pub fn leave_running(&mut self) {
        self.keep_running = true;
    }

    /// The person answered "End it on <machine>": closing the tab ends its
    /// agent there, with the undo window when that machine offers one.
    pub fn end_on_close(&mut self) {
        self.end_remote = true;
    }

    /// Whether closing the tab sends nothing today: its agent runs on a
    /// paired machine, or on a server whose connection doesn't offer the
    /// undo window. Those ask first; a session this app's own server runs,
    /// and a server that offers undo, keep their own close.
    pub fn close_needs_asking(&self, cx: &App) -> bool {
        let Some(at) = &self.remote else {
            return false;
        };
        !crate::features::remote::is_server(&at.machine, cx)
            || !crate::features::remote::offers_close_undo(&at.machine, cx)
    }

    /// The person closed this tab: an agent its server runs ends there,
    /// kept running hidden for [`UNDO_CLOSE_SECS`] first so reopening the
    /// tab follows it again as it was. A paired machine, or a server that
    /// doesn't offer undo, ends only when the person answered "End it
    /// there"; left running, nothing is sent.
    ///
    /// [`UNDO_CLOSE_SECS`]: pi_rpc::remote::relay::UNDO_CLOSE_SECS
    pub fn close_agent(&self, cx: &mut App) {
        if self.keep_running {
            return;
        }
        let undo = Some(pi_rpc::remote::relay::UNDO_CLOSE_SECS);
        if let Some(served) = &self.served {
            let here = gentle_core::remote_machines::THIS_MACHINE;
            let _ = crate::features::remote::close_session(here, served, undo, cx);
            return;
        }
        let Some(at) = &self.remote else {
            return;
        };
        if self.close_needs_asking(cx) {
            if self.end_remote {
                let undo = crate::features::remote::offers_close_undo(&at.machine, cx)
                    .then_some(pi_rpc::remote::relay::UNDO_CLOSE_SECS);
                let _ = crate::features::remote::close_session(&at.machine, &at.session, undo, cx);
            }
            return;
        }
        let _ = crate::features::remote::close_session(&at.machine, &at.session, undo, cx);
    }

    /// Follow the server session `served` when it still runs there, on the
    /// first start of a tab restored from the saved workspace.
    pub fn follow_served(&mut self, served: Option<String>) {
        self.attach_served = served.is_some();
        self.served = served;
    }

    /// Whether the tab follows another machine's session.
    pub fn is_remote(&self) -> bool {
        self.remote.is_some()
    }

    /// The machine a remote tab's session runs on.
    pub fn remote_machine(&self) -> Option<&str> {
        self.remote.as_ref().map(|at| at.machine_name.as_str())
    }

    /// The other machine's session a remote tab follows.
    pub fn remote_session(&self) -> Option<&crate::features::remote::SessionRef> {
        self.remote.as_ref()
    }

    /// Whether a remote tab waits for its machine to be reachable again.
    #[cfg(test)]
    pub(crate) fn reconnecting(&self) -> bool {
        self.reconnecting
    }

    /// What the tab is called: "<session> · <machine>" for another
    /// machine's session, else [`Self::named_title`], else the folder.
    pub fn title(&self) -> String {
        if let Some(at) = &self.remote {
            return format!("{} · {}", at.title, at.machine_name);
        }
        self.named_title()
            .unwrap_or_else(|| ui::split_path(&self.cwd).1)
    }

    /// What the conversation is about, when something says so: the session's
    /// name (`/name`, the one a model wrote from the first prompt, or the one
    /// Gentle Shell gives it from the task the agent declared), the title an
    /// extension set, the title a restored tab had, else the first prompt's
    /// first line until one of those arrives.
    pub fn named_title(&self) -> Option<String> {
        self.session_name
            .clone()
            .or_else(|| self.title.clone())
            .or_else(|| self.restored_title.clone())
            .or_else(|| {
                self.transcript.items.iter().find_map(|item| match item {
                    gentle_core::transcript::Item::User { text, .. } if !text.trim().is_empty() => {
                        Some(gentle_core::text::first_line(text.trim(), TITLE_CHARS))
                    }
                    _ => None,
                })
            })
    }

    /// The title a restored tab had; see [`Self::named_title`]. Without one,
    /// its session file names it (its name, else its first prompt), read in
    /// the background, so the tab, the sidebar and other machines see what it
    /// is about before it starts.
    pub fn set_restored_title(&mut self, title: Option<String>, cx: &mut Context<Self>) {
        self.restored_title = title;
        self.sync_chrome(cx);
        let (None, Some(file)) = (&self.restored_title, self.session_file()) else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let title = cx
                .background_executor()
                .spawn(async move { crate::features::sessions::file_title(&file) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.restored_title.is_none() {
                    this.restored_title = title;
                    this.sync_chrome(cx);
                }
            });
        })
        .detach();
    }

    /// Its conversation was named in the file while no backend of this tab
    /// ran it (the Sessions screen renamed it): the tab shows that name, which
    /// is the one its backend reads when it resumes the file.
    pub fn renamed_on_disk(&mut self, name: String, cx: &mut Context<Self>) {
        self.session_name = Some(name);
        self.sync_chrome(cx);
    }

    pub fn cwd(&self) -> &PathBuf {
        &self.cwd
    }

    /// Credentials belong to the backend fixed when this agent starts, not
    /// necessarily the choice currently saved for newly opened agents.
    pub(crate) fn credential_backend(&self) -> gentle_core::backend::Backend {
        self.runs_on
            .clone()
            .unwrap_or_else(|| crate::features::backend::for_tab(&self.cwd))
    }

    /// A restored fork origin must run on the same backend as its source.
    pub(crate) fn set_fork_backend(&mut self, backend: gentle_core::backend::Backend) {
        if !self.backend.started {
            self.runs_on = Some(backend);
        }
    }

    /// Pairs this agent with a canvas; set before its backend starts.
    pub fn set_canvas(&mut self, path: PathBuf) {
        self.canvas = Some(path);
    }

    pub fn is_running(&self) -> bool {
        self.transcript.running
    }

    /// The backend answered (its model list came back), or it isn't coming
    /// up: it failed to start, exited, or its folder is gone. The window
    /// holds its startup checks until one tab's is, so they don't compete
    /// with that boot.
    pub fn backend_settled(&self) -> bool {
        match self.backend.status {
            state::BackendStatus::Starting => false,
            state::BackendStatus::Ready(_) => self.models.loaded,
            state::BackendStatus::Failed(_)
            | state::BackendStatus::Exited(_)
            | state::BackendStatus::FolderMissing => true,
        }
    }

    /// Its backend was started and hasn't settled yet
    /// ([`Self::backend_settled`]): the window's startup checks wait on it.
    pub fn backend_booting(&self) -> bool {
        self.backend.started && !self.backend_settled()
    }

    /// A `!command` runs in its backend.
    pub fn is_running_shell(&self) -> bool {
        self.active_shell.is_some()
    }

    /// Something was said here, a turn is running or a saved conversation
    /// is about to be resumed: moving this agent to another folder loses it.
    pub fn has_conversation(&self) -> bool {
        self.transcript.running || !self.hero_shown() || self.backend.pending_session.is_some()
    }

    /// A dialog (a question, a confirmation) waits for an answer.
    pub fn needs_you(&self) -> bool {
        !self.extension.dialogs.is_empty()
    }

    /// Whether this conversation is on screen with nothing over the window;
    /// an expanded HTML surface's web view hides otherwise.
    pub fn set_web_shown(&mut self, shown: bool, cx: &mut Context<Self>) {
        if self.web_shown != shown {
            self.web_shown = shown;
            self.genui.set_obscured(!shown, cx);
            cx.notify();
        }
    }

    pub fn composer(&self) -> Entity<TextareaState> {
        self.composer.clone()
    }

    /// Where the keyboard goes when this session's pane is focused: a
    /// waiting dialog's field, the session itself for a select or a confirm
    /// (whose keys it reads), else the composer. Focusing it leaves what
    /// was typed in the dialog's field as it is.
    pub fn keyboard_target(&self, cx: &App) -> FocusHandle {
        match self.extension.dialogs.front().map(|d| &d.method) {
            Some(UiMethod::Input { .. } | UiMethod::Editor { .. }) => {
                self.dialog_input.read(cx).focus_handle(cx)
            }
            Some(_) => self.focus_handle.clone(),
            None => self.composer.read(cx).focus_handle(cx),
        }
    }

    /// Receive `request` as if the backend had sent it.
    #[cfg(test)]
    pub(crate) fn receive_ui(
        &mut self,
        request: pi_rpc::UiRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.handle_batch(vec![pi_rpc::Incoming::Ui(request)], window, cx);
    }

    #[cfg(test)]
    pub(crate) fn dialog_text(&self, cx: &App) -> String {
        self.dialog_input.read(cx).value().to_string()
    }

    /// Show an informational line in the conversation.
    pub fn note(&mut self, text: String, cx: &mut Context<Self>) {
        self.transcript.notice(NoticeLevel::Info, text);
        cx.notify();
    }

    /// Commands for the `/` menu and the palette: Pi's built-ins the app
    /// runs, then the session's Pi and extension commands. Unsupported user
    /// commands remain visible as SOON; internal channels are excluded.
    pub fn commands(&self) -> Vec<gentle_core::commands::SlashCommand> {
        let mut rows = gentle_core::commands::menu(
            builtins::BUILTINS,
            &self.desktop.sections().pi_commands(),
            &self.desktop.sections().extension_commands(),
            &self.commands,
        );
        // Every skill row says where it comes from, or that Pi did not say.
        for row in rows.iter_mut().filter(|row| row.name.starts_with("skill:")) {
            row.source = Some(
                self.skill_sources
                    .get(&row.name)
                    .cloned()
                    .unwrap_or(SkillSource::Unknown),
            );
        }
        rows
    }

    /// The same availability policy used by the menus and direct submission.
    fn command_pending(&self, name: &str) -> bool {
        matches!(name, "gentle:guide" | "gentle:panel")
            || gentle_core::commands::soon(name)
            || self
                .commands()
                .iter()
                .any(|command| command.name == name && command.is_soon())
    }

    /// Legacy native-screen fallback: only dispatch a command the backend registered.
    pub(crate) fn run_registered_extension(&mut self, name: &str, cx: &mut Context<Self>) {
        if !self.commands.iter().any(|(command, _)| command == name)
            && !self
                .desktop
                .sections()
                .extension_commands()
                .iter()
                .any(|command| command.name == name)
        {
            let not_available = language::text(cx, "session.tab.not_available");
            self.note(format!("/{name} {not_available}"), cx);
            return;
        }
        let weak = cx.entity().downgrade();
        self.run_extension_command(format!("/{name}"), cx, move |result, cx| {
            if let Err(error) = result {
                cx.defer(move |cx| {
                    let _ = weak.update(cx, |this, cx| this.note(error, cx));
                });
            }
        });
    }

    /// Where skill `name` lives, if this tab's Gentle Shell has it.
    pub fn skill_dir(&self, name: &str) -> Option<PathBuf> {
        self.skill_dirs
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, dir)| dir.clone())
    }

    /// The conversation this tab shows: a resume still in flight (or waiting
    /// for the backend to start) wins over the live session file.
    pub fn session_file(&self) -> Option<PathBuf> {
        self.backend
            .pending_session
            .clone()
            .or_else(|| self.session_file.clone())
    }

    /// The conversation file its running backend has open now: `None`
    /// while the backend is not up or is still switching to another one.
    /// Renaming that file goes through `set_session_name` ([`Self::rename`]),
    /// so the backend keeps the name and the tab title follows.
    pub fn live_session_file(&self) -> Option<&PathBuf> {
        if self.process().is_none() || self.backend.pending_session.is_some() {
            return None;
        }
        self.session_file.as_ref()
    }

    /// See the field: which conversation the tab shows, so the window can
    /// tell a notice from an earlier one in the same pane.
    pub fn conversation(&self) -> u64 {
        self.conversation
    }

    /// The agent is at work here (a turn or a `!command`): the theme's
    /// scene holds still meanwhile.
    pub fn scene_working(&self) -> bool {
        self.stoppable()
    }

    /// What the theme's scene reads of this conversation (`g.app`).
    pub fn scene_app(&self) -> crate::shared::backdrop::AppState {
        crate::shared::backdrop::AppState {
            context: self
                .usage
                .context_percent
                .map(|percent| (percent / 100.).clamp(0., 1.)),
            tokens: self.usage.context_tokens,
            window: self.usage.context_window,
            compacting: self.usage.compacting,
            compactions: self.usage.compactions,
        }
    }

    /// Current model, then the reported default, then by provider, keeping catalog order.
    fn ordered_models(&self) -> Vec<state::ModelInfo> {
        let mut models = self.models.available.clone();
        let current = self
            .models
            .current
            .as_ref()
            .map(|m| format!("{}/{}", m.provider, m.id));
        // A backend restart or exit resets the channel before the next refresh.
        let default = if self.read_support(DesktopMethod::ListAgentDefinitions) == ReadSupport::Rpc
        {
            self.models.default.as_deref()
        } else {
            None
        };
        gentle_core::profiles::sort_like_shell(
            &mut models,
            |m| (m.provider.clone(), m.id.clone()),
            current.as_deref(),
            default,
        );
        models
    }

    pub fn model_choices(&self) -> Vec<(String, String, String, bool)> {
        self.ordered_models()
            .iter()
            .map(|m| {
                (
                    m.provider.clone(),
                    m.id.clone(),
                    m.name.clone(),
                    m.reasoning,
                )
            })
            .collect()
    }

    /// The session's model as its agent last reported it: provider, id and
    /// name.
    pub fn current_model(&self) -> Option<(String, String, String)> {
        self.models
            .current
            .as_ref()
            .map(|m| (m.provider.clone(), m.id.clone(), m.name.clone()))
    }

    /// Whether the session's Agents window is open.
    pub fn agents_panel_open(&self) -> bool {
        self.agents_panel.open
    }

    /// Close the Agents window without stopping the session or its helpers.
    pub fn close_agents_panel(&mut self, cx: &mut Context<Self>) {
        if self.agents_panel.open {
            self.close_agents(cx);
        }
    }

    /// Opens the Agents window on `tab`.
    pub fn open_agents_panel(&mut self, tab: AgentsTab, cx: &mut Context<Self>) {
        self.agents_panel.tab = tab;
        self.open_agents(None, cx);
    }

    /// Tell the window when something it shows changed.
    fn sync_chrome(&mut self, cx: &mut Context<Self>) {
        let chrome = Chrome {
            title: self.title(),
            running: self.is_running(),
            needs_you: self.needs_you(),
            session_file: self.session_file(),
            conversation: self.conversation,
            models: self.models.rev,
            skills: self.skill_dirs.len(),
            todo: self.todo_brief(cx),
        };
        if self.chrome.as_ref() != Some(&chrome) {
            self.chrome = Some(chrome);
            cx.emit(SessionEvent::ChromeChanged);
        }
    }

    fn focus_composer(&self, window: &mut Window, cx: &mut App) {
        self.composer
            .update(cx, |state, cx| state.focus(window, cx));
    }

    /// A warning toast, as extension warnings show.
    fn warn(&self, message: String, window: &mut Window, cx: &mut Context<Self>) {
        window.push_notification(Notification::warning(message), cx);
    }

    /// Put `text` on the clipboard and say so.
    fn copy_text(&mut self, text: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        let copied = language::text(cx, "session.view.copied");
        self.toast(Notification::success(copied), cx);
    }

    /// Run `f` with this tab's window, after the current update.
    fn in_window(
        &self,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let handle = self.window_handle;
        cx.spawn(async move |this, cx| {
            let _ = cx.update_window(handle, |_, window, cx| {
                let _ = this.update(cx, |this, cx| f(this, window, cx));
            });
        })
        .detach();
    }

    /// A toast in this tab's window, from code without one at hand; a click
    /// on it brings the person to this agent. A toast with its own click
    /// (undo, retry) is pushed to the window directly instead.
    fn toast(&self, note: Notification, cx: &mut Context<Self>) {
        self.toast_then(note, |_, _| {}, cx);
    }

    /// [`Self::toast`], and `then` runs on this tab after the click.
    fn toast_then(
        &self,
        note: Notification,
        then: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let note = Self::revealing(note, then, cx);
        self.in_window(cx, move |_, window, cx| window.push_notification(note, cx));
    }

    /// `note` with a click that shows this tab ([`SessionEvent::Reveal`]) and
    /// runs `then` on it; once the tab is closed the click does nothing.
    fn revealing(
        note: Notification,
        then: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> Notification {
        let tab = cx.entity().downgrade();
        note.on_click(move |_, _, cx| {
            let _ = tab.update(cx, |this, cx| {
                cx.emit(SessionEvent::Reveal);
                then(this, cx);
            });
        })
    }

    /// Whether this tab's window is frontmost and focused (false inside an
    /// update of that window: use `Window::is_window_active` there).
    fn window_active(&self, cx: &mut App) -> bool {
        cx.update_window(self.window_handle, |_, window, _| window.is_window_active())
            .unwrap_or(false)
    }

    fn toggle_agents(&mut self, _: &ToggleAgents, _: &mut Window, cx: &mut Context<Self>) {
        if self.agents_panel.open {
            self.close_agents(cx);
        } else {
            self.open_agents(None, cx);
        }
    }

    /// Esc: close what's open (the session information card, the effort
    /// picker, the Agents panel, then a dialog, then an
    /// expanded generative UI surface that doesn't have the keyboard; the
    /// `/` menu and the model picker close earlier, from the composer), and
    /// with nothing open stop the running turn or `!command` on a double
    /// press: the first shows "Press Esc again to stop" for
    /// [`double_interrupt::WINDOW`] and a second within it stops. Any other
    /// key or a held Esc starts over, and an Esc that closes something never
    /// arms. An Esc right after one that closed something only propagates: a
    /// quick run of presses to close things never stops the agent by
    /// accident.
    fn abort(&mut self, _: &Abort, window: &mut Window, cx: &mut Context<Self>) {
        let now = std::time::Instant::now();
        let held = std::mem::replace(&mut self.live.escape_down, true);
        let closed = if self.usage.context_details_open {
            self.usage.context_details_open = false;
            self.usage.session_details_expanded = false;
            self.focus_composer(window, cx);
            cx.notify();
            true
        } else if self.live.effort_picker {
            self.live.effort_picker = false;
            self.focus_composer(window, cx);
            cx.notify();
            true
        } else if self.agents_panel.open {
            self.close_agents(cx);
            true
        } else if !self.extension.dialogs.is_empty() {
            self.answer_dialog(UiAnswer::Cancelled, window, cx);
            true
        } else if !self.slash_menu_open(cx) && self.genui.collapse_on_escape(window, cx) {
            // The `/` menu, open over an expanded surface, closes first.
            cx.notify();
            true
        } else {
            false
        };
        if closed {
            self.live.escape_closed = Some(now);
            // A press armed before (a dialog came meanwhile) goes with it.
            if self.live.escape_stop.reset() {
                cx.notify();
            }
            return;
        }
        let settling = self
            .live
            .escape_closed
            .is_some_and(|at| now.duration_since(at) < ESCAPE_SETTLE);
        let stoppable = self.stoppable() && !settling;
        match self.live.escape_stop.press(now, stoppable, held) {
            Outcome::Close => self.stop_and_send_queued(cx),
            Outcome::Hint => {
                self.live.close_hints += 1;
                cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(double_interrupt::WINDOW)
                        .await;
                    let _ = this.update(cx, |this, cx| {
                        if this.live.escape_stop.armed() == Some(now) {
                            this.live.escape_stop.reset();
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
            // A held Esc while something runs: neither stops nor leaves.
            Outcome::Interrupt if stoppable => {}
            Outcome::Interrupt => cx.propagate(),
        }
        cx.notify();
    }

    /// Any key but Esc, ahead of the key bindings: a pending first Esc
    /// starts over (its hint goes) and the next Esc is a new press.
    fn escape_key(&mut self, keystroke: &Keystroke, cx: &mut Context<Self>) {
        if keystroke.key == "escape" && !keystroke.modifiers.modified() {
            return;
        }
        self.live.escape_down = false;
        if self.live.escape_stop.reset() {
            cx.notify();
        }
    }

    /// ⌘. (Ctrl+. elsewhere): stop the running turn or `!command`.
    fn on_stop(&mut self, _: &Stop, _: &mut Window, cx: &mut Context<Self>) {
        if self.stoppable() {
            self.stop(cx);
        } else {
            cx.propagate();
        }
    }

    /// Ctrl+C in this tab, ahead of the key bindings. While a turn or
    /// `!command` runs it only stops it, as ⌘. does, and never arms the
    /// close; on the idle agent the first press shows the close hint for
    /// [`double_interrupt::WINDOW`] and a second within it asks the window to
    /// close the pane, as ⌘W does. Nothing reaches the agent. Off macOS
    /// Ctrl+C is also Copy, which wins while text is selected. Any other key
    /// starts over, and a held key never counts. A canvas's agent has no pane
    /// of its own: there Ctrl+C only stops.
    fn interrupt_key(
        &mut self,
        keystroke: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let m = &keystroke.modifiers;
        let interrupt =
            keystroke.key == "c" && m.control && !(m.platform || m.alt || m.shift || m.function);
        if !interrupt {
            self.live.interrupt_held = false;
            if self.live.double_interrupt.reset() {
                cx.notify();
            }
            return false;
        }
        if !self.focus_handle.contains_focused(window, cx)
            || (cfg!(not(target_os = "macos")) && self.has_selected_text(window, cx))
        {
            return false;
        }
        let held = std::mem::replace(&mut self.live.interrupt_held, true);
        let busy = self.stoppable();
        if busy && !held {
            self.stop(cx);
        }
        let now = std::time::Instant::now();
        let idle = !busy && self.canvas.is_none();
        match self.live.double_interrupt.press(now, idle, held) {
            Outcome::Interrupt => {}
            Outcome::Hint => {
                self.live.close_hints += 1;
                cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(double_interrupt::WINDOW)
                        .await;
                    let _ = this.update(cx, |this, cx| {
                        if this.live.double_interrupt.armed() == Some(now) {
                            this.live.double_interrupt.reset();
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
            Outcome::Close => cx.emit(SessionEvent::CloseRequested),
        }
        cx.notify();
        true
    }

    /// Text selected in the composer, a dialog's field, the prompt history or
    /// model search field, or the conversation: what Ctrl+C copies off macOS.
    fn has_selected_text(&self, window: &mut Window, cx: &mut App) -> bool {
        self.field_has_selection(cx)
            || !gpui_kit::base::TextSelection::selected_text(window, cx)
                .trim()
                .is_empty()
    }

    /// Text selected in the composer, a dialog's field, the prompt history or
    /// model search field: the field copies it.
    fn field_has_selection(&self, cx: &App) -> bool {
        self.composer.read(cx).is_copyable()
            || self.dialog_input.read(cx).is_copyable()
            || self.history_search.read(cx).is_copyable()
            || self.model_search.read(cx).is_copyable()
    }

    /// Copy (⌘C / Ctrl+C) ahead of the focused field and the window's own
    /// handler: text selected in the conversation goes to the clipboard with
    /// a toast saying so. A field's selection, or none, is left to them.
    fn copy_selection(
        &mut self,
        _: &gpui_kit::base::input::Copy,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.field_has_selection(cx) {
            return;
        }
        let text = gpui_kit::base::TextSelection::selected_text(window, cx);
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        cx.stop_propagation();
        self.copy_text(text.to_string(), cx);
    }

    /// A key came up: a Ctrl+C or Esc after it is a new press, not a key
    /// repeat.
    fn on_key_up(&mut self, _: &KeyUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.live.interrupt_held = false;
        self.live.escape_down = false;
    }
}

/// The wire permission mode for the picker's mode.
pub(in crate::features::session) fn to_desktop_mode(
    mode: gentle_core::gentle_state::PermissionMode,
) -> pi_rpc::desktop_rpc::PermissionMode {
    match mode {
        gentle_core::gentle_state::PermissionMode::Normal => {
            pi_rpc::desktop_rpc::PermissionMode::Normal
        }
        gentle_core::gentle_state::PermissionMode::Auto => {
            pi_rpc::desktop_rpc::PermissionMode::Auto
        }
        gentle_core::gentle_state::PermissionMode::Yolo => {
            pi_rpc::desktop_rpc::PermissionMode::Yolo
        }
        gentle_core::gentle_state::PermissionMode::SuperYolo => {
            pi_rpc::desktop_rpc::PermissionMode::SuperYolo
        }
    }
}

/// The picker's mode for a server-reported wire mode.
pub(in crate::features::session) fn from_desktop_mode(
    mode: pi_rpc::desktop_rpc::PermissionMode,
) -> gentle_core::gentle_state::PermissionMode {
    match mode {
        pi_rpc::desktop_rpc::PermissionMode::Normal => {
            gentle_core::gentle_state::PermissionMode::Normal
        }
        pi_rpc::desktop_rpc::PermissionMode::Auto => {
            gentle_core::gentle_state::PermissionMode::Auto
        }
        pi_rpc::desktop_rpc::PermissionMode::Yolo => {
            gentle_core::gentle_state::PermissionMode::Yolo
        }
        pi_rpc::desktop_rpc::PermissionMode::SuperYolo => {
            gentle_core::gentle_state::PermissionMode::SuperYolo
        }
    }
}

#[cfg(test)]
mod tests {
    use gentle_core::gentle_state::PermissionMode;

    use super::{from_desktop_mode, to_desktop_mode};

    #[test]
    fn desktop_permission_modes_round_trip() {
        for mode in PermissionMode::ALL {
            assert_eq!(from_desktop_mode(to_desktop_mode(mode)), mode);
        }
    }
}
