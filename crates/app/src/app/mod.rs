//! Composition root: starts GPUI, installs themes, key bindings and menus,
//! and opens the window around the workspace.

pub mod integration;
pub(crate) mod shortcuts;

use std::path::PathBuf;
use std::rc::Rc;

use gentle_core::{interface_size, keymap};
use gpui_kit::component::{Theme, ThemeMode, TitleBar};
use gpui_kit::*;
use shortcuts::command;

use crate::features::workspace::{
    ActivateTab1, ActivateTab2, ActivateTab3, ActivateTab4, ActivateTab5, ActivateTab6,
    ActivateTab7, ActivateTab8, ActivateTab9, ClosePane, CloseTab, FocusChanges, FocusComposer,
    FocusFiles, FocusNextPane, FocusPrevPane, GoToWorkspace1, GoToWorkspace2, GoToWorkspace3,
    GoToWorkspace4, GoToWorkspace5, GoToWorkspace6, GoToWorkspace7, GoToWorkspace8, GoToWorkspace9,
    NewCanvasTab, NewTab, NewTerminalTab, NextAgent, NextTab, NextWorkspace, PrevAgent, PrevTab,
    PrevWorkspace, Quit, ReopenClosed, SplitDown, SplitRight, TilePane, ToggleCompactSidebar,
    ToggleSidebar, Workspace,
};
use crate::features::workspace::{
    ExitPaneMode, FocusPaneDown, FocusPaneLeft, FocusPaneRight, FocusPaneUp, ResizePaneDown,
    ResizePaneLeft, ResizePaneRight, ResizePaneUp, TogglePaneMode, TogglePaneZoom,
};
use crate::{
    features::app_update, features::files, features::session, features::workspace,
    platform::instance, shared::assets, shared::language, shared::themes,
};

actions!(gentle, [ZoomIn, ZoomOut, ActualSize]);

/// Key context of the workspace while pane mode is on.
const PANE_MODE: &str = "GentleWorkspace && pane_mode";

/// The fastest the window redraws while another app is in front: 15 fps,
/// half of GPUI's default. An agent at work keeps the window drawing
/// (streamed text, live indicators) while the person waits elsewhere, and
/// every frame repaints the whole window, so behind other windows each
/// costs the GPU as much as in front. Text and indicators stay current.
const INACTIVE_FRAME: std::time::Duration = std::time::Duration::from_micros(66_667);

/// The leader (one-shot) bindings as `(keystrokes, action)`, all built from
/// `prefix` (the user's leader from `keymap.json`; `ctrl-space` by default).
/// Bound without a context: the leader must start from whatever has focus.
fn leader_bindings(prefix: &str) -> Vec<(String, Box<dyn Action>)> {
    fn entry<A: Action>(prefix: &str, key: &str, action: A) -> (String, Box<dyn Action>) {
        (format!("{prefix} {key}"), Box::new(action))
    }
    let p = prefix;
    vec![
        entry(p, "h", FocusPaneLeft),
        entry(p, "j", FocusPaneDown),
        entry(p, "k", FocusPaneUp),
        entry(p, "l", FocusPaneRight),
        entry(p, "z", TogglePaneZoom),
        entry(p, "v", SplitRight),
        entry(p, "s", SplitDown),
        entry(p, "x", ClosePane),
        entry(p, "u", ReopenClosed),
        entry(p, "c", NewTab),
        entry(p, "t", NewTerminalTab),
        entry(p, "shift-c", NewCanvasTab),
        entry(p, "shift-a", workspace::NewAgentPane),
        entry(p, "shift-t", workspace::NewTerminalPane),
        entry(p, "n", NextTab),
        entry(p, "p", PrevTab),
        entry(p, "1", ActivateTab1),
        entry(p, "2", ActivateTab2),
        entry(p, "3", ActivateTab3),
        entry(p, "4", ActivateTab4),
        entry(p, "5", ActivateTab5),
        entry(p, "6", ActivateTab6),
        entry(p, "7", ActivateTab7),
        entry(p, "8", ActivateTab8),
        entry(p, "9", ActivateTab9),
        entry(p, "i", FocusComposer),
        entry(p, "f", FocusFiles),
        entry(p, "g", FocusChanges),
        entry(p, "b", ToggleSidebar),
        entry(p, "shift-b", ToggleCompactSidebar),
        entry(p, "w", workspace::BrowseTabs),
        // `:` is shift-; on most layouts; platforms report it either way.
        entry(p, ":", workspace::OpenPalette),
        entry(p, "shift-;", workspace::OpenPalette),
        entry(p, "shift-w", workspace::OpenWorkspaces),
        entry(p, "]", NextAgent),
        entry(p, "[", PrevAgent),
        // `}` / `{` are shift-] / shift-[; platforms report them either way.
        entry(p, "}", NextWorkspace),
        entry(p, "shift-]", NextWorkspace),
        entry(p, "{", PrevWorkspace),
        entry(p, "shift-[", PrevWorkspace),
        entry(p, "space", TogglePaneMode),
    ]
}

/// Sticky pane mode bindings: active while the workspace root carries the
/// `pane_mode` context flag.
fn pane_mode_bindings() -> Vec<KeyBinding> {
    let c = Some(PANE_MODE);
    vec![
        KeyBinding::new("h", FocusPaneLeft, c),
        KeyBinding::new("j", FocusPaneDown, c),
        KeyBinding::new("k", FocusPaneUp, c),
        KeyBinding::new("l", FocusPaneRight, c),
        KeyBinding::new("shift-h", ResizePaneLeft, c),
        KeyBinding::new("shift-j", ResizePaneDown, c),
        KeyBinding::new("shift-k", ResizePaneUp, c),
        KeyBinding::new("shift-l", ResizePaneRight, c),
        KeyBinding::new("z", TogglePaneZoom, c),
        KeyBinding::new("v", SplitRight, c),
        KeyBinding::new("s", SplitDown, c),
        KeyBinding::new("x", ClosePane, c),
        KeyBinding::new("escape", ExitPaneMode, c),
        KeyBinding::new("enter", ExitPaneMode, c),
    ]
}

/// Runs the app until its last window closes. `requests` carries later
/// launches' folders and prompts to this window.
pub fn run(
    folder: Option<PathBuf>,
    prompt: Option<String>,
    url: Option<String>,
    requests: async_channel::Receiver<instance::Incoming>,
) {
    let app = gpui_kit::application().with_assets(assets::AppAssets);
    // Under a Wayland session the window runs on XWayland, where the in-app
    // browser can embed (`platform::display`).
    #[cfg(target_os = "linux")]
    let app = match crate::platform::display::windowing() {
        Some(request) => app.with_windowing(request),
        None => app,
    };
    app.run(move |cx| {
        gpui_kit::init(cx);
        Theme::change(ThemeMode::Dark, None, cx);
        themes::init(cx);
        crate::features::browser::init(cx);
        #[cfg(target_os = "macos")]
        crate::platform::icons::set_dock_icon();
        app_update::init(cx);
        crate::features::hydration::init(cx);
        crate::features::remote::init(cx);
        crate::shared::kisses::init(cx);
        crate::shared::panel_borders::init(cx);
        crate::features::genui::mode::init(cx);
        crate::features::session::input_style::init(cx);
        crate::features::session::chat_width::init(cx);
        crate::shared::language::init(cx);
        crate::features::session::todo_style::init(cx);
        crate::features::session::thinking_view::init(cx);
        crate::shared::vim_keys::init(cx);
        crate::shared::command_key::init(cx);
        crate::features::backend::init(cx);
        workspace::last_tab::init(cx);
        workspace::remote_close::init(cx);
        workspace::tab_order::init(cx);
        crate::features::diagnostics::start(cx);

        let key_messages = bind_keys(cx);
        cx.on_action(|_: &ZoomIn, cx| step_interface_size(interface_size::bigger, cx));
        cx.on_action(|_: &ZoomOut, cx| step_interface_size(interface_size::smaller, cx));
        cx.on_action(|_: &ActualSize, cx| themes::set_interface_size(interface_size::DEFAULT, cx));
        set_menus(cx);
        // The menu bar is the one surface that keeps its labels: `set_menus`
        // fixes them, so it runs again whenever the language changes.
        cx.observe_global::<language::InterfaceLanguage>(set_menus)
            .detach();
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();

        let options = WindowOptions {
            window_bounds: Some(WindowBounds::centered(size(px(1280.), px(820.)), cx)),
            window_min_size: Some(size(px(720.), px(480.))),
            window_background: crate::shared::themes::window_background(),
            titlebar: Some(TitlebarOptions {
                title: Some("Gentle Shell".into()),
                appears_transparent: true,
                // Centered in the 36 px title bar (workspace.rs).
                traffic_light_position: Some(point(px(14.), px(11.))),
            }),
            app_id: Some("dev.gentle-shell.gpui".into()),
            inactive_frame_interval: Some(INACTIVE_FRAME),
            #[cfg(target_os = "linux")]
            icon: crate::platform::icons::window_icon(),
            ..TitleBar::window_options()
        };
        integration::register(cx);
        // The window's root view is the backdrop's shell around the
        // workspace, so a moving scene redraws the shell, not the workspace.
        let mut built = None;
        let (handle, _) = gpui_kit::open_window(options, cx, |window, cx| {
            let workspace = cx
                .new(|cx| Workspace::new(folder.clone(), prompt.clone(), url.clone(), window, cx));
            integration::attach_sidebar(&workspace, window, cx);
            // The pop-up needs the window's root, which `open_window` adds
            // once this closure returns.
            let key_messages = key_messages.clone();
            workspace.update(cx, |_, cx| {
                cx.defer_in(window, move |w, window, cx| {
                    w.report_keymap(&key_messages, window, cx)
                })
            });
            // Closing the window quits: ask first when work would stop.
            let closing = workspace.downgrade();
            window.on_window_should_close(cx, move |window, cx| {
                closing
                    .update(cx, |w, cx| w.may_close(window, cx))
                    .unwrap_or(true)
            });
            built = Some(workspace.clone());
            // The scene reads the shown tab's conversation.
            // It holds still while that tab's agent works.
            let shown = workspace.clone();
            let working = workspace.clone();
            cx.new(|_| {
                crate::shared::backdrop::Shell::new(
                    workspace,
                    move |cx| shown.read(cx).scene_app(cx),
                    move |cx| working.read(cx).scene_working(cx),
                )
            })
        })
        .expect("failed to open the Gentle Shell window");
        let workspace = built.expect("open_window ran its build closure");
        // ⌘Q / Ctrl+Q and the menu's Quit ask first too. A key's action
        // arrives while the window is busy dispatching it: ask after.
        let quitting = workspace.downgrade();
        cx.on_action(move |_: &Quit, cx| {
            let quitting = quitting.clone();
            cx.defer(move |cx| {
                let asked = handle.update(cx, |_, window, cx| {
                    quitting.update(cx, |w, cx| w.request_quit(window, cx))
                });
                if !matches!(asked, Ok(Ok(()))) {
                    cx.quit();
                }
            });
        });
        // Requests from later launches: bring this window forward and act on them.
        // Weak, so quitting releases the workspace (and stops its tabs' backends).
        let workspace = workspace.downgrade();
        cx.spawn(async move |cx| {
            while let Ok(incoming) = requests.recv().await {
                let request = match incoming {
                    instance::Incoming::Open(request) => request,
                    instance::Incoming::Workspace { command, reply } => {
                        let activate = matches!(
                            &command,
                            gentle_core::workspace_commands::Command::Create { .. }
                                | gentle_core::workspace_commands::Command::Switch { .. }
                        );
                        let answered = handle.update(cx, |_, window, cx| {
                            workspace.update(cx, |w, cx| w.workspace_command(command, window, cx))
                        });
                        let result = match answered {
                            Ok(Ok(result)) => result,
                            _ => Err("The window is closed".into()),
                        };
                        if activate && result.is_ok() {
                            cx.update(|cx| cx.activate(true));
                        }
                        let _ = reply.send(result);
                        continue;
                    }
                    // An agent driving a page doesn't pull the window forward.
                    instance::Incoming::Browser { op, reply } => {
                        let answered = handle.update(cx, |_, window, cx| {
                            workspace.update(cx, |w, cx| {
                                w.browser_request(op, reply.clone(), window, cx)
                            })
                        });
                        if !matches!(answered, Ok(Ok(()))) {
                            let _ = reply.send(gentle_core::browser::error(
                                "closed",
                                "the window is closed",
                            ));
                        }
                        continue;
                    }
                };
                // An agent's `gentle-device` doesn't pull the window forward.
                let activate = request.device.is_none();
                let _ = handle.update(cx, |_, window, cx| {
                    if activate {
                        window.activate_window();
                    }
                    let _ = workspace.update(cx, |w, cx| w.open_request(request, window, cx));
                });
                if activate {
                    cx.update(|cx| cx.activate(true));
                }
            }
        })
        .detach();
        cx.activate(true);
    });
}

/// The interface size one step from the current one, in every window.
fn step_interface_size(step: fn(u16) -> u16, cx: &mut App) {
    let now = cx.global::<themes::Themes>().interface_size;
    themes::set_interface_size(step(now), cx);
}

/// Bindings other code registered before the app's own (text inputs, …): a
/// reload clears the keymap and puts these back.
struct Foreign(Vec<KeyBinding>);

impl Global for Foreign {}

/// The leader the keymap was last bound with; `None` when the file turns it
/// off.
struct ActiveLeader(Rc<std::cell::RefCell<Option<String>>>);

impl Default for ActiveLeader {
    fn default() -> Self {
        Self(Rc::new(std::cell::RefCell::new(Some(
            keymap::DEFAULT_LEADER.into(),
        ))))
    }
}

pub(crate) fn matches_leader(key: &Keystroke, prefix: &str) -> bool {
    keymap::same_keys(&stroke_string(key), prefix)
}

pub(crate) fn stroke_string(key: &Keystroke) -> String {
    let os = if cfg!(target_os = "macos") {
        OperatingSystem::Mac
    } else if cfg!(windows) {
        OperatingSystem::Windows
    } else {
        OperatingSystem::Linux
    };
    key.unparse(os)
}

/// The same live setting for native key handlers, which run outside a GPUI update.
pub(crate) fn native_leader_setting(cx: &mut App) -> Rc<std::cell::RefCell<Option<String>>> {
    cx.default_global::<ActiveLeader>().0.clone()
}

impl Global for ActiveLeader {}

/// What the keymap was last bound from: the keys bound before the user's
/// entries, and those entries.
struct Bound {
    defaults: Vec<keymap::DefaultKey>,
    user: Vec<keymap::Binding>,
}

impl Global for Bound {}

/// The keymap in use, for Configuration › Keyboard: every action an entry
/// can name, the keys bound without the user's entries, and those entries.
pub struct LiveKeymap {
    pub actions: Vec<String>,
    pub defaults: Vec<keymap::DefaultKey>,
    pub user: Vec<keymap::Binding>,
}

pub fn live_keymap(cx: &App) -> LiveKeymap {
    let (defaults, user) = cx
        .try_global::<Bound>()
        .map(|b| (b.defaults.clone(), b.user.clone()))
        .unwrap_or_default();
    LiveKeymap {
        actions: bindable_actions(cx),
        defaults,
        user,
    }
}

/// Every registered action a keymap entry can name (actions that need data
/// can't be built by name).
fn bindable_actions(cx: &App) -> Vec<String> {
    cx.all_action_names()
        .iter()
        .filter(|name| cx.build_action(name, None).is_ok())
        .map(|name| name.to_string())
        .collect()
}

/// The leader key in use: the user's `keymap.json` one, else the default;
/// `None` when the file sets `"leader": null`.
pub fn leader(cx: &App) -> Option<String> {
    cx.try_global::<ActiveLeader>().map_or_else(
        || Some(keymap::DEFAULT_LEADER.to_string()),
        |l| l.0.borrow().clone(),
    )
}

/// Binds every app shortcut: the defaults, then the user's `keymap.json` on
/// top (later bindings win). Calling it again reloads the keymap. Returns what
/// was wrong in the file, one line each; bad entries are skipped.
pub fn bind_keys(cx: &mut App) -> Vec<String> {
    bind_keys_from(crate::shared::keymap::load(), cx)
}

/// The user's keymap as last read, so the command key setting binds the
/// keys again without reading the file.
struct LoadedKeymap(keymap::Keymap);

impl Global for LoadedKeymap {}

/// Bind every shortcut again from the keymap read last (the command key
/// changed). What was wrong in the file was reported when it was read.
pub fn rebind_keys(cx: &mut App) {
    let user = cx
        .try_global::<LoadedKeymap>()
        .map(|loaded| loaded.0.clone())
        .unwrap_or_default();
    bind_keys_from(user, cx);
}

/// [`bind_keys`] with the user's keymap given, so tests don't need the file.
pub(crate) fn bind_keys_from(user: keymap::Keymap, cx: &mut App) -> Vec<String> {
    if cx.has_global::<Foreign>() {
        let foreign = cx.global::<Foreign>().0.clone();
        cx.clear_key_bindings();
        cx.bind_keys(foreign);
    } else {
        let snapshot = cx.key_bindings().borrow().bindings().cloned().collect();
        cx.set_global(Foreign(snapshot));
    }
    let mut messages: Vec<String> = user.errors.iter().map(|e| e.describe()).collect();
    bind_defaults(cx);
    let mut leader = Vec::new();
    if let Some(prefix) = &user.leader {
        for (keys, action) in leader_bindings(prefix) {
            match KeyBinding::load(&keys, action, None, false, None, cx) {
                Ok(binding) => leader.push(binding),
                Err(e) => messages.push(format!("keymap.json: leader {prefix}: {e}")),
            }
        }
    }
    cx.bind_keys(leader);
    *native_leader_setting(cx).borrow_mut() = user.leader.clone();
    cx.bind_keys(pane_mode_bindings());
    files::bind_keys(cx);
    workspace::sidebars::bind_keys(cx);
    crate::features::canvas::bind_keys(cx);
    crate::features::terminal::bind_keys(cx);
    // Defaults with no context: a user entry in a context never beats these.
    let globals: Vec<String> = cx
        .key_bindings()
        .borrow()
        .bindings()
        .filter(|b| b.predicate().is_none())
        .map(|b| {
            b.keystrokes()
                .iter()
                .map(keystroke_string)
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect();
    let defaults = bound_keys(cx);
    cx.set_global(Bound {
        defaults: defaults.clone(),
        user: user.bindings.clone(),
    });
    let mut bindings = Vec::new();
    for entry in &user.bindings {
        if let Some(issue) = keymap::contextual_override_warning(entry, &globals) {
            messages.push(issue.describe());
        }
        if let Some(issue) = keymap::replaced_warning(entry, &defaults) {
            messages.push(issue.describe());
        }
        match user_binding(entry, cx) {
            Ok(binding) => bindings.push(binding),
            Err(e) => messages.push(
                keymap::Issue {
                    index: Some(entry.index),
                    message: e,
                }
                .describe(),
            ),
        }
    }
    cx.bind_keys(bindings);
    if let Some(issue) = user
        .leader
        .as_deref()
        .and_then(|prefix| keymap::leader_warning(prefix, &bound_keys(cx)))
    {
        messages.push(issue.describe());
    }
    cx.set_global(LoadedKeymap(user));
    messages
}

/// Every binding in the keymap right now that runs an action, as the keymap
/// file spells it. Unbinds are left out, and so is what a later unbind
/// (`"action": null`) took away: the same keys, everywhere or in its context.
fn bound_keys(cx: &App) -> Vec<keymap::DefaultKey> {
    let keymap = cx.key_bindings();
    let keymap = keymap.borrow();
    let all: Vec<_> = keymap.bindings().collect();
    let unbind = |b: &&KeyBinding| b.action().as_any().is::<NoAction>();
    all.iter()
        .enumerate()
        .filter(|(i, b)| {
            !unbind(b)
                && !all[i + 1..].iter().any(|later| {
                    unbind(later)
                        && later.keystrokes() == b.keystrokes()
                        && (later.predicate().is_none() || later.predicate() == b.predicate())
                })
        })
        .map(|(_, b)| b)
        .map(|b| keymap::DefaultKey {
            keys: b
                .keystrokes()
                .iter()
                .map(keystroke_string)
                .collect::<Vec<_>>()
                .join(" "),
            action: b.action().name().to_string(),
            context: b.predicate().map(|p| p.to_string()),
        })
        .collect()
}

/// A `keymap.json` entry as a GPUI binding; the error names what GPUI rejects
/// (an unregistered action, a context it can't parse, a keystroke).
fn user_binding(entry: &keymap::Binding, cx: &App) -> Result<KeyBinding, String> {
    let action = match &entry.action {
        None => Box::new(NoAction) as Box<dyn Action>,
        Some(name) => cx.build_action(name, None).map_err(|_| {
            format!("unknown action {name:?} (see \"Keymap file\" in docs/integrations.md)")
        })?,
    };
    let context = match &entry.context {
        None => None,
        Some(c) => Some(Rc::new(
            KeyBindingContextPredicate::parse(c).map_err(|e| format!("context {c:?}: {e}"))?,
        )),
    };
    KeyBinding::load(&entry.keys, action, context, false, None, cx)
        .map_err(|e| format!("keys {:?}: {e}", entry.keys))
}

/// A `KeybindingKeystroke` as the binding string the keymap file is written
/// in (modifiers in the keymap's order, then the key).
fn keystroke_string(stroke: &gpui_kit::KeybindingKeystroke) -> String {
    stroke_string(stroke.inner())
}

/// The file "Open keymap file" creates: every registered action a keymap
/// entry can name (actions that need data can't be built by name), with the
/// keys bound to it right now. Only called while no file exists, so those
/// are the defaults.
pub fn keymap_template(leader: &Option<String>, cx: &App) -> String {
    let actions = bindable_actions(cx);
    let defaults: Vec<keymap::DefaultKey> = cx
        .key_bindings()
        .borrow()
        .bindings()
        .map(|b| keymap::DefaultKey {
            keys: b
                .keystrokes()
                .iter()
                .map(keystroke_string)
                .collect::<Vec<_>>()
                .join(" "),
            action: b.action().name().to_string(),
            context: b.predicate().map(|p| p.to_string()),
        })
        .collect();
    keymap::template(leader.as_deref(), &actions, &defaults)
}

crate::app::shortcuts::define_shortcuts! {
    bind_app_shortcuts, shortcut_catalog;
    // `command(mac, other)`: a ⌘ chord, spelled with Ctrl off macOS, where
    // on Linux Configuration › Keyboard › Command key can move it to Super
    // (`gentle_core::command_key`). Other keys are the same with either.
    ("Workspaces & tabs", "New agent tab", command("cmd-t", "ctrl-t"), NewTab, None),
    ("Workspaces & tabs", "Toggle floating terminal", "ctrl-`", workspace::ToggleFloatingTerminal, None),
    ("Workspaces & tabs", "New terminal tab", command("cmd-shift-t", "ctrl-shift-t"), NewTerminalTab, None),
    ("Workspaces & tabs", "New canvas tab", command("cmd-shift-e", "ctrl-alt-shift-e"), NewCanvasTab, None),
    ("Workspaces & tabs", "Close pane", command("cmd-w", "ctrl-w"), ClosePane, None),
    ("Workspaces & tabs", "Close tab", command("cmd-shift-w", "ctrl-shift-w"), CloseTab, None),
    ("Workspaces & tabs", "Reopen closed pane or tab", command("cmd-alt-t", "ctrl-alt-shift-t"), ReopenClosed, None),
    ("Workspaces & tabs", "Next tab", "ctrl-tab", NextTab, None),
    ("Workspaces & tabs", "Previous tab", "ctrl-shift-tab", PrevTab, None),
    ("Workspaces & tabs", "Tile pane", command("cmd-d", "ctrl-shift-d"), TilePane, None),
    ("Workspaces & tabs", "Split down", command("cmd-shift-d", "ctrl-shift-e"), SplitDown, None),
    ("Workspaces & tabs", "Focus next pane", command("cmd-]", "ctrl-]"), FocusNextPane, None),
    ("Workspaces & tabs", "Focus previous pane", command("cmd-[", "ctrl-["), FocusPrevPane, None),
    #[cfg(not(target_os = "macos"))]
    ("Workspaces & tabs", "Focus next pane (alternative)", "f6", FocusNextPane, None),
    #[cfg(not(target_os = "macos"))]
    ("Workspaces & tabs", "Focus previous pane (alternative)", "shift-f6", FocusPrevPane, None),
    ("Navigation", "Toggle Files sidebar", command("cmd-b", "ctrl-b"), ToggleSidebar, None),
    ("Workspaces & tabs", "Go to tab 1", command("cmd-1", "ctrl-1"), ActivateTab1, None),
    ("Workspaces & tabs", "Go to tab 2", command("cmd-2", "ctrl-2"), ActivateTab2, None),
    ("Workspaces & tabs", "Go to tab 3", command("cmd-3", "ctrl-3"), ActivateTab3, None),
    ("Workspaces & tabs", "Go to tab 4", command("cmd-4", "ctrl-4"), ActivateTab4, None),
    ("Workspaces & tabs", "Go to tab 5", command("cmd-5", "ctrl-5"), ActivateTab5, None),
    ("Workspaces & tabs", "Go to tab 6", command("cmd-6", "ctrl-6"), ActivateTab6, None),
    ("Workspaces & tabs", "Go to tab 7", command("cmd-7", "ctrl-7"), ActivateTab7, None),
    ("Workspaces & tabs", "Go to tab 8", command("cmd-8", "ctrl-8"), ActivateTab8, None),
    ("Workspaces & tabs", "Go to last tab", command("cmd-9", "ctrl-9"), ActivateTab9, None),
    // Beside the panes' ⌘] / ⌘[: ⌃⌘ moves between workspaces (like ⌃⌘K, the
    // switcher) and ⌥⌘ between agent tabs; ⌘⌥↑/↓ add a text field's cursors.
    // Off macOS Page Down / Up: Ctrl+Alt+[ is AltGr+[ on Windows (a character
    // on Spanish and German layouts) and Ctrl+Alt+↑/↓ switch desktops on Linux.
    ("Workspaces & tabs", "Next workspace", command("ctrl-cmd-]", "ctrl-alt-pagedown"), NextWorkspace, None),
    ("Workspaces & tabs", "Previous workspace", command("ctrl-cmd-[", "ctrl-alt-pageup"), PrevWorkspace, None),
    ("Workspaces & tabs", "Next agent", command("alt-cmd-]", "ctrl-shift-pagedown"), NextAgent, None),
    ("Workspaces & tabs", "Previous agent", command("alt-cmd-[", "ctrl-shift-pageup"), PrevAgent, None),
    // Workspace N: ⌃⌘1…9; off macOS Alt+1…9 (Ctrl+Alt+digit is AltGr, which
    // types @ or # on many layouts).
    ("Workspaces & tabs", "Go to workspace 1", command("ctrl-cmd-1", "alt-1"), GoToWorkspace1, None),
    ("Workspaces & tabs", "Go to workspace 2", command("ctrl-cmd-2", "alt-2"), GoToWorkspace2, None),
    ("Workspaces & tabs", "Go to workspace 3", command("ctrl-cmd-3", "alt-3"), GoToWorkspace3, None),
    ("Workspaces & tabs", "Go to workspace 4", command("ctrl-cmd-4", "alt-4"), GoToWorkspace4, None),
    ("Workspaces & tabs", "Go to workspace 5", command("ctrl-cmd-5", "alt-5"), GoToWorkspace5, None),
    ("Workspaces & tabs", "Go to workspace 6", command("ctrl-cmd-6", "alt-6"), GoToWorkspace6, None),
    ("Workspaces & tabs", "Go to workspace 7", command("ctrl-cmd-7", "alt-7"), GoToWorkspace7, None),
    ("Workspaces & tabs", "Go to workspace 8", command("ctrl-cmd-8", "alt-8"), GoToWorkspace8, None),
    ("Workspaces & tabs", "Go to last workspace", command("ctrl-cmd-9", "alt-9"), GoToWorkspace9, None),
    // Focus chords. Off macOS never bind plain ctrl-letter globally:
    // ctrl-l is the terminal's clear screen.
    ("Navigation", "Focus composer", command("cmd-l", "ctrl-shift-l"), FocusComposer, None),
    ("Navigation", "Focus Files", command("cmd-shift-b", "ctrl-shift-b"), FocusFiles, None),
    ("Navigation", "Focus Changes", command("cmd-shift-g", "ctrl-shift-g"), FocusChanges, None),
    ("Navigation", "Quit application", command("cmd-q", "ctrl-q"), Quit, None),
    ("Navigation", "Close overlay", "escape", workspace::CloseOverlay, Some("GentleWorkspace")),
    ("Navigation", "Restore maximized browser card", "escape", crate::features::browser::RestoreCard, Some(crate::features::browser::CONTEXT)),
    ("Agents", "Dismiss, or press twice to stop the response", "escape", session::Abort, Some("GentleSession && !pane_mode")),
    ("Agents", "Stop response", command("cmd-.", "ctrl-."), session::Stop, Some(session::CONTEXT)),
    ("Agents", "Toggle Agents panel", command("cmd-shift-a", "ctrl-shift-a"), session::ToggleAgents, Some(session::CONTEXT)),
    // ⌘N in an agent: a new session in a new agent tab, as ⌘T, never in
    // place of the conversation it shows.
    ("Agents", "New session (new tab)", command("cmd-n", "ctrl-n"), NewTab, Some(session::CONTEXT)),
    ("Navigation", "Command palette", command("cmd-k", "ctrl-k"), workspace::OpenPalette, None),
    ("Navigation", "Open folder", command("cmd-o", "ctrl-o"), workspace::OpenExplorer, None),
    ("Navigation", "Switch workspace", command("ctrl-cmd-k", "ctrl-alt-k"), workspace::OpenWorkspaces, None),
    ("Navigation", "Sessions", command("cmd-shift-o", "ctrl-shift-o"), workspace::OpenSessions, None),
    ("Navigation", "Configuration", command("cmd-,", "ctrl-,"), workspace::OpenSettings, None),
    ("Interface", "", command("cmd-=", "ctrl-="), ZoomIn, None),
    ("Interface", "Zoom in", command("cmd-+", "ctrl-+"), ZoomIn, None),
    ("Interface", "", command("cmd-shift-=", "ctrl-shift-="), ZoomIn, None),
    ("Interface", "Zoom out", command("cmd--", "ctrl--"), ZoomOut, None),
    ("Interface", "Reset zoom", command("cmd-0", "ctrl-0"), ActualSize, None),
    // Ctrl+Insert / Shift+Insert, the Windows and Linux alternatives to
    // Ctrl+C / Ctrl+V in text: Copy copies what Ctrl+C would (the focused
    // text field's selection, or text selected in the conversation), Paste
    // pastes into a text field. A terminal binds its own.
    #[cfg(not(target_os = "macos"))]
    ("Text", "Copy selected text (alternative)", "ctrl-insert", gpui_kit::base::input::Copy, Some("Root")),
    #[cfg(not(target_os = "macos"))]
    ("Text", "Paste into a text field (alternative)", "shift-insert", gpui_kit::base::input::Paste, Some("Input")),
}

fn bind_defaults(cx: &mut App) {
    bind_app_shortcuts(cx);
    // Off macOS these global chords are control keys a shell or vim needs
    // (Ctrl+W deletes a word, Ctrl+[ is Escape): a focused terminal gets
    // them, every other view keeps the command. Bound before the user's
    // keymap so a user binding for the same keys still wins.
    #[cfg(not(target_os = "macos"))]
    cx.bind_keys(
        TERMINAL_KEEPS
            .iter()
            .map(|keys| KeyBinding::new(keys, NoAction, Some("Terminal"))),
    );
}

/// Global chords off macOS that a focused terminal receives instead.
/// Ctrl+2…8 are terminal control codes and Ctrl+6 is Vim's alternate buffer,
/// so the tab chords stay with the shell; Alt+1…9 are a shell's digit
/// argument (readline, Emacs), so the workspace N chords stay with it too.
#[cfg(not(target_os = "macos"))]
const TERMINAL_KEEPS: [&str; 26] = [
    "ctrl-t", "ctrl-w", "ctrl-b", "ctrl-k", "ctrl-o", "ctrl-q", "ctrl-[", "ctrl-]", "ctrl-1",
    "ctrl-2", "ctrl-3", "ctrl-4", "ctrl-5", "ctrl-6", "ctrl-7", "ctrl-8", "ctrl-9", "alt-1",
    "alt-2", "alt-3", "alt-4", "alt-5", "alt-6", "alt-7", "alt-8", "alt-9",
];

/// The application's menu bar, in the interface language.
///
/// Called at startup ([`language::init`](crate::shared::language::init) runs
/// before it) and again on every change of the language (the observer `run`
/// registers): the labels are fixed when `cx.set_menus` receives them.
fn set_menus(cx: &mut App) {
    let menu = Menu {
        name: "Gentle Shell".into(),
        items: vec![
            MenuItem::action(language::text(cx, "menu.new_tab"), NewTab),
            MenuItem::action(language::text(cx, "menu.new_terminal_tab"), NewTerminalTab),
            MenuItem::action(language::text(cx, "menu.new_canvas_tab"), NewCanvasTab),
            MenuItem::action(language::text(cx, "menu.new_pane_tiled"), TilePane),
            MenuItem::action(language::text(cx, "menu.split_right"), SplitRight),
            MenuItem::action(language::text(cx, "menu.split_down"), SplitDown),
            MenuItem::action(language::text(cx, "menu.close_pane"), ClosePane),
            MenuItem::action(language::text(cx, "menu.close_tab"), CloseTab),
            MenuItem::action(language::text(cx, "menu.reopen_closed_pane"), ReopenClosed),
            MenuItem::separator(),
            MenuItem::action(language::text(cx, "menu.toggle_sidebar"), ToggleSidebar),
            MenuItem::action(
                language::text(cx, "menu.configuration"),
                workspace::OpenSettings,
            ),
            MenuItem::separator(),
            MenuItem::action(language::text(cx, "menu.zoom_in"), ZoomIn),
            MenuItem::action(language::text(cx, "menu.zoom_out"), ZoomOut),
            MenuItem::action(language::text(cx, "menu.actual_size"), ActualSize),
            MenuItem::separator(),
            MenuItem::action(language::text(cx, "menu.quit"), Quit),
        ],
        disabled: false,
    };
    cx.set_menus(vec![menu]);
}

#[cfg(test)]
mod tests {
    use super::{
        bind_keys_from, keymap_template, keystroke_string, leader_bindings, live_keymap,
        pane_mode_bindings,
    };
    use gentle_core::keymap::{self, DEFAULT_LEADER};
    use gpui_kit::{KeyBinding, OperatingSystem, TestAppContext};

    gpui_kit::actions!(keymap_test, [Probe]);

    #[gpui::test]
    fn floating_terminal_toggle_uses_the_live_shortcut_table(cx: &mut TestAppContext) {
        let action = "gentle::ToggleFloatingTerminal";
        cx.update(gpui_kit::init);
        cx.update(|cx| {
            for (file, keys) in [
                ("{}", "ctrl-`"),
                (r#"{"bindings":[{"keys":"ctrl-`","action":null},{"keys":"ctrl-alt-y","action":"gentle::ToggleFloatingTerminal"}]}"#, "ctrl-alt-y"),
            ] {
                assert!(bind_keys_from(keymap::parse(file), cx).is_empty());
                let live = super::live_keymap(cx);
                let row = keymap::rows(&live.actions, &live.defaults, &live.user)
                    .into_iter().find(|row| row.action == action).expect("configurable floating terminal");
                assert_eq!(row.keys.iter().map(|k| k.keys.as_str()).collect::<Vec<_>>(), [keys]);
            }
        });
    }

    fn count(cx: &mut TestAppContext) -> usize {
        cx.update(|cx| cx.key_bindings().borrow().bindings().count())
    }

    /// Reloading rebinds from scratch: the count is stable, the bindings other
    /// code registered survive, a context on a global default warns, and the
    /// terminal's Tab bindings stay part of the defaults before any terminal
    /// ever opens.
    #[gpui::test]
    fn reloading_the_keymap_is_idempotent_and_keeps_foreign_bindings(cx: &mut TestAppContext) {
        use gpui::{KeyContext, Keystroke};

        cx.update(gpui_kit::init);
        cx.update(|cx| cx.bind_keys([KeyBinding::new("ctrl-alt-9", Probe, None)]));
        let foreign = count(cx);
        let first = cx.update(|cx| bind_keys_from(keymap::Keymap::default(), cx));
        assert!(first.is_empty(), "{first:?}");
        let bound = count(cx);
        assert!(bound > foreign);
        let again = cx.update(|cx| bind_keys_from(keymap::Keymap::default(), cx));
        assert!(again.is_empty());
        assert_eq!(count(cx), bound);
        let kept = cx.update(|cx| {
            cx.key_bindings()
                .borrow()
                .bindings()
                .any(|b| b.action().name() == "keymap_test::Probe")
        });
        assert!(kept);

        // The terminal's Tab / Shift+Tab reach the shell even before any
        // terminal exists, and survive the reload.
        let terminal = KeyContext::parse("Terminal").unwrap();
        let root = KeyContext::parse("Root").unwrap();
        let contexts = [root, terminal];
        let resolve = |cx: &mut TestAppContext, key: &'static str| {
            cx.update(|cx| {
                let keymap = cx.key_bindings();
                let (route, pending) = keymap
                    .borrow()
                    .bindings_for_input(&[Keystroke::parse(key).unwrap()], &contexts);
                assert!(!pending, "{key} starts a longer binding sequence");
                assert!(!route.is_empty(), "{key} is not bound");
                route[0].action().name().to_string()
            })
        };
        assert_eq!(resolve(cx, "tab"), "terminal::Complete");
        assert_eq!(resolve(cx, "shift-tab"), "terminal::BackTab");

        // A user entry that names a context but overrides a global default
        // warns: the context-less default would rank deeper and win.
        let user = keymap::parse(
            r#"{"bindings":[{"keys":"ctrl-space h","action":null,"context":"GentleWorkspace"}]}"#,
        );
        let messages = cx.update(|cx| bind_keys_from(user, cx));
        assert_eq!(
            messages,
            [
                "keymap.json bindings[0]: \"ctrl-space h\" is bound globally by default; omit \"context\" to change it"
            ]
        );
        // And the reload still keeps the terminal's Tab bindings.
        assert_eq!(resolve(cx, "tab"), "terminal::Complete");
        assert_eq!(resolve(cx, "shift-tab"), "terminal::BackTab");
    }

    /// A leader the person freed in text fields (`"action": null` there)
    /// takes nothing from them, so there is nothing to report.
    #[gpui::test]
    fn a_leader_unbound_in_text_fields_is_not_reported(cx: &mut TestAppContext) {
        use gpui::{KeyContext, Keystroke};

        cx.update(gpui_kit::init);
        let user = keymap::parse(
            r#"{"leader": "ctrl-a", "bindings": [
                {"keys": "ctrl-a", "action": null, "context": "Input"},
                {"keys": "leader r", "action": "gentle::TogglePaneMode"}
            ]}"#,
        );
        let messages = cx.update(|cx| bind_keys_from(user, cx));
        // Other views may still bind ctrl-a (Select all on Linux and
        // Windows); the text fields' key, unbound, is no longer named.
        assert!(
            messages.iter().all(|m| !m.contains("(in Input)")),
            "{messages:?}"
        );
        // The leader still works in a text field.
        let input = [
            KeyContext::parse("GentleWorkspace").unwrap(),
            KeyContext::parse("Input").unwrap(),
        ];
        let leader_r = [
            Keystroke::parse("ctrl-a").unwrap(),
            Keystroke::parse("r").unwrap(),
        ];
        let (first, pending) = cx.update(|cx| {
            let (found, pending) = cx
                .key_bindings()
                .borrow()
                .bindings_for_input(&leader_r, &input);
            let first = found.first().map(|b| b.action().name().to_string());
            (first, pending)
        });
        assert_eq!(first.as_deref(), Some("gentle::TogglePaneMode"));
        assert!(!pending);
    }

    /// Keys a user entry or the leader take from another action are reported
    /// with what they run now; the entry wins, even over a text field's key.
    #[gpui::test]
    fn replaced_keys_are_reported_with_what_they_run_now(cx: &mut TestAppContext) {
        use gpui::{KeyContext, Keystroke};

        cx.update(gpui_kit::init);
        cx.update(|cx| cx.bind_keys([KeyBinding::new("ctrl-alt-9", Probe, Some("Input"))]));
        let user = keymap::parse(
            r#"{"leader": "ctrl-a", "bindings": [
                {"keys": "leader x", "action": "gentle::NewTab"},
                {"keys": "ctrl-alt-9", "action": "gentle::NewTab"},
                {"keys": "leader q", "action": "gentle::ClosePane"}
            ]}"#,
        );
        let messages = cx.update(|cx| bind_keys_from(user, cx));
        assert_eq!(messages.len(), 3, "{messages:?}");
        assert_eq!(
            messages[0],
            "keymap.json bindings[0]: \"ctrl-a x\" now runs gentle::NewTab instead of gentle::ClosePane"
        );
        assert_eq!(
            messages[1],
            "keymap.json bindings[1]: \"ctrl-alt-9\" now runs gentle::NewTab instead of keymap_test::Probe (in Input)"
        );
        assert!(
            messages[2].starts_with(
                "keymap.json: leader \"ctrl-a\" now starts the leader keys instead of "
            ) && messages[2].ends_with("; press ctrl-a twice to run it"),
            "{messages:?}"
        );
        let input = [
            KeyContext::parse("GentleWorkspace").unwrap(),
            KeyContext::parse("Input").unwrap(),
        ];
        let first = cx.update(|cx| {
            cx.key_bindings()
                .borrow()
                .bindings_for_input(&[Keystroke::parse("ctrl-alt-9").unwrap()], &input)
                .0
                .first()
                .map(|b| b.action().name().to_string())
        });
        assert_eq!(first.as_deref(), Some("gentle::NewTab"));
    }

    /// `"leader": null` installs no leader binding: the leader keystroke
    /// alone resolves to nothing (it is not a prefix), so it reaches the
    /// focused view, and the app reports no leader in use.
    #[gpui::test]
    fn a_null_leader_installs_no_leader_bindings(cx: &mut TestAppContext) {
        use gpui::{KeyContext, Keystroke};

        cx.update(gpui_kit::init);
        let messages = cx.update(|cx| bind_keys_from(keymap::parse(r#"{"leader": null}"#), cx));
        assert!(messages.is_empty(), "{messages:?}");
        assert_eq!(cx.update(|cx| super::leader(cx)), None);
        let leader_keys = cx.update(|cx| {
            cx.key_bindings()
                .borrow()
                .bindings()
                .filter(|b| {
                    b.keystrokes().len() > 1
                        && keystroke_string(&b.keystrokes()[0]) == DEFAULT_LEADER
                })
                .count()
        });
        assert_eq!(leader_keys, 0);
        let contexts = [
            KeyContext::parse("GentleWorkspace").unwrap(),
            KeyContext::parse("Terminal").unwrap(),
        ];
        let (route, pending) = cx.update(|cx| {
            let (route, pending) = cx
                .key_bindings()
                .borrow()
                .bindings_for_input(&[Keystroke::parse(DEFAULT_LEADER).unwrap()], &contexts);
            (route.len(), pending)
        });
        assert_eq!((route, pending), (0, false));
    }

    /// "Open keymap file" lists every action a keymap entry can name, with
    /// the keys bound to it by default, and nothing the file can't bind.
    #[gpui::test]
    fn keymap_template_lists_every_bindable_action_with_its_keys(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        cx.update(|cx| bind_keys_from(keymap::Keymap::default(), cx));
        let text = cx.update(|cx| keymap_template(&Some(DEFAULT_LEADER.to_string()), cx));
        let reference: Vec<String> = text
            .lines()
            .skip_while(|l| !l.starts_with("// Every action"))
            .skip(2)
            .take_while(|l| l.starts_with("//   "))
            .map(String::from)
            .collect();
        let line = |name: &str| {
            reference
                .iter()
                .find(|l| l.split_whitespace().nth(1) == Some(name))
                .cloned()
        };
        let files = line("gentle::FocusFiles").expect("FocusFiles is listed");
        assert!(files.contains("ctrl-space f"), "{files}");
        assert!(line("gentle::OpenPalette").is_some());
        assert!(line("file_tree::SelectNext").is_some());
        assert!(line("session::Abort").is_some());
        // Actions that need data, terminal plumbing and other crates' actions
        // can't be named in the file, so they aren't listed.
        for absent in [
            "gentle::ShowInPane",
            "terminal::Complete",
            "keymap_test::Probe",
        ] {
            assert!(line(absent).is_none(), "{absent} is listed");
        }
        cx.update(|cx| {
            for l in &reference {
                let name = l.split_whitespace().nth(1).unwrap();
                assert!(cx.build_action(name, None).is_ok(), "{name} can't be bound");
            }
        });
        let parsed = keymap::parse(&text);
        assert!(parsed.errors.is_empty(), "{:?}", parsed.errors);
    }

    /// The Keyboard page reads the live keymap: every bindable app action,
    /// the keys the app binds (without the user's entries) and the user's
    /// entries, so it can tell a default key from a user one; a reload
    /// replaces both.
    /// The Keyboard page names the app's own actions in the interface
    /// language: each has a text key, in English as the generated name and
    /// in Spanish as a real translation. The technical id never changes.
    #[gpui::test]
    fn every_app_action_has_a_title_in_both_languages(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        cx.update(|cx| bind_keys_from(keymap::Keymap::default(), cx));
        let live = cx.update(|cx| live_keymap(cx));
        let catalog = gentle_core::locale::Catalog::builtin();
        let mut checked = 0;
        for action in live.actions.iter().filter(|a| {
            [
                "gentle::",
                "session::",
                "canvas::",
                "file_tree::",
                "file_view::",
                "terminal::",
                "browser::",
            ]
            .iter()
            .any(|prefix| a.starts_with(prefix))
        }) {
            let key = keymap::action_text_key(action);
            assert_eq!(
                catalog.lookup("en", &key),
                Some(keymap::action_label(action).as_str()),
                "{action}"
            );
            let spanish = catalog.lookup("es", &key).unwrap_or_default();
            assert!(!spanish.is_empty(), "{action} has no Spanish title");
            checked += 1;
        }
        assert!(checked > 90, "{checked}");
        assert_eq!(
            catalog.lookup("es", &keymap::action_text_key("gentle::ActivateTab1")),
            Some("Ir a la pestaña 1")
        );
    }

    #[gpui::test]
    fn the_live_keymap_tells_default_keys_from_user_entries(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let user = keymap::parse(
            r#"{"bindings":[
                {"keys":"ctrl-space f","action":null},
                {"keys":"ctrl-alt-0","action":"gentle::FocusFiles"}
            ]}"#,
        );
        cx.update(|cx| bind_keys_from(user.clone(), cx));
        let live = cx.update(|cx| live_keymap(cx));
        assert_eq!(live.user, user.bindings);
        assert!(
            live.defaults
                .iter()
                .any(|d| d.keys == "ctrl-space f" && d.action == "gentle::FocusFiles")
        );
        assert!(!live.defaults.iter().any(|d| d.keys == "ctrl-alt-0"));
        assert!(live.actions.iter().any(|a| a == "gentle::FocusFiles"));
        assert!(!live.actions.iter().any(|a| a == "gentle::ShowInPane"));
        let rows = keymap::rows(&live.actions, &live.defaults, &live.user);
        let files = rows
            .iter()
            .find(|r| r.action == "gentle::FocusFiles")
            .expect("FocusFiles has a row");
        assert_eq!(files.label, "Focus files");
        assert!(files.customized);
        let keys: Vec<(&str, keymap::Source)> = files
            .keys
            .iter()
            .map(|k| (k.keys.as_str(), k.source))
            .collect();
        assert!(
            keys.contains(&("ctrl-alt-0", keymap::Source::User)),
            "{keys:?}"
        );
        assert!(!keys.iter().any(|(k, _)| *k == "ctrl-space f"), "{keys:?}");
        // Reloading without the file's entries: back to the defaults.
        cx.update(|cx| bind_keys_from(keymap::Keymap::default(), cx));
        let live = cx.update(|cx| live_keymap(cx));
        assert!(live.user.is_empty());
        let rows = keymap::rows(&live.actions, &live.defaults, &live.user);
        let files = rows
            .iter()
            .find(|r| r.action == "gentle::FocusFiles")
            .unwrap();
        assert!(!files.customized);
        assert!(
            files
                .keys
                .iter()
                .any(|k| k.keys == "ctrl-space f" && k.source == keymap::Source::Default)
        );
    }

    /// The leader's ⇧A and ⇧T split the focused pane with an agent or a
    /// terminal; the keys the pane menu and the palette show for them follow
    /// the leader in use.
    #[gpui::test]
    fn leader_splits_with_an_agent_or_a_terminal(cx: &mut TestAppContext) {
        use crate::features::workspace::{NewAgentPane, NewTerminalPane};
        use crate::shared::ui::action_keys;
        use gpui::{KeyContext, Keystroke};
        use gpui_kit::component::kbd::Kbd;

        cx.update(gpui_kit::init);
        for leader in [DEFAULT_LEADER, "ctrl-a"] {
            let user = keymap::parse(&format!(r#"{{"leader": "{leader}"}}"#));
            cx.update(|cx| bind_keys_from(user, cx));
            let workspace = [KeyContext::parse("GentleWorkspace").unwrap()];
            for (key, action) in [
                ("shift-a", &NewAgentPane as &dyn gpui_kit::Action),
                ("shift-t", &NewTerminalPane),
            ] {
                let input = [leader, key].map(|k| Keystroke::parse(k).unwrap());
                cx.update(|cx| {
                    let map = cx.key_bindings();
                    let (found, pending) = map.borrow().bindings_for_input(&input, &workspace);
                    assert!(!pending);
                    assert_eq!(
                        found.first().map(|b| b.action().name()),
                        Some(action.name()),
                        "{leader} {key}"
                    );
                    assert_eq!(
                        action_keys(action, None, cx).map(String::from),
                        Some(input.each_ref().map(Kbd::format).join(" ")),
                    );
                });
            }
        }
    }

    /// A user keymap entry becomes a binding; an unknown action and a bad
    /// context are reported as per-entry errors, not fatal.
    #[gpui::test]
    fn user_bindings_apply_and_bad_entries_report_errors(cx: &mut TestAppContext) {
        use gpui::{KeyContext, Keystroke};

        cx.update(gpui_kit::init);
        let user = keymap::parse(
            r#"{"bindings":[
                {"keys":"ctrl-alt-0","action":"keymap_test::Probe"},
                {"keys":"ctrl-alt-8","action":"gentle::NoSuchAction"},
                {"keys":"ctrl-alt-7","action":"keymap_test::Probe","context":"not a ( context"}
            ]}"#,
        );
        assert!(user.errors.is_empty(), "{:?}", user.errors);
        let messages = cx.update(|cx| bind_keys_from(user, cx));
        assert_eq!(messages.len(), 2, "{messages:?}");
        assert!(
            messages[0].starts_with("keymap.json bindings[1]: unknown action"),
            "{messages:?}"
        );
        assert!(
            messages[1].starts_with("keymap.json bindings[2]: context"),
            "{messages:?}"
        );
        let workspace = KeyContext::parse("GentleWorkspace").unwrap();
        let resolved = cx.update(|cx| {
            cx.key_bindings()
                .borrow()
                .bindings_for_input(
                    &[Keystroke::parse("ctrl-alt-0").unwrap()],
                    std::slice::from_ref(&workspace),
                )
                .0
                .into_iter()
                .map(|b| b.action().name().to_string())
                .collect::<Vec<_>>()
        });
        assert_eq!(resolved, ["keymap_test::Probe"]);
    }

    /// Tooltips, menus and the palette read the live keymap: a default shows
    /// its chord (not the leader keys bound after it), the compact sidebar
    /// its leader keys, which run it and nothing else, and a keymap.json
    /// binding shows as soon as it is bound.
    #[gpui::test]
    fn hints_show_the_live_bindings(cx: &mut TestAppContext) {
        use gpui::{KeyContext, Keystroke};

        use crate::features::session;
        use crate::features::workspace::{
            NewTab, OpenWorkspaces, ToggleCompactSidebar, ToggleSidebar,
        };

        cx.update(gpui_kit::init);
        cx.update(|cx| bind_keys_from(keymap::Keymap::default(), cx));
        let keys = |cx: &mut TestAppContext, action: &dyn gpui_kit::Action, context| {
            cx.update(|cx| crate::shared::ui::action_keys(action, context, cx).map(String::from))
        };
        let shown = |mac: &str, other: &str| {
            Some(
                if cfg!(target_os = "macos") {
                    mac
                } else {
                    other
                }
                .to_string(),
            )
        };
        assert_eq!(keys(cx, &OpenWorkspaces, None), shown("⌃⌘K", "Ctrl+Alt+K"));
        assert_eq!(keys(cx, &ToggleSidebar, None), shown("⌘B", "Ctrl+B"));
        assert_eq!(keys(cx, &NewTab, None), shown("⌘T", "Ctrl+T"));
        let in_session = Some(session::CONTEXT);
        assert_eq!(keys(cx, &NewTab, in_session), shown("⌘N", "Ctrl+N"));
        assert_eq!(keys(cx, &session::Stop, in_session), shown("⌘.", "Ctrl+."));
        assert_eq!(
            keys(cx, &ToggleCompactSidebar, None),
            shown("⌃Space ⇧B", "Ctrl+Space Shift+B")
        );

        let compact = ["ctrl-space", "shift-b"].map(|k| Keystroke::parse(k).unwrap());
        let (bound, runs, pending) = cx.update(|cx| {
            let keymap = cx.key_bindings();
            let keymap = keymap.borrow();
            let bound = keymap
                .bindings()
                .filter(|b| {
                    b.keystrokes()
                        .iter()
                        .map(keystroke_string)
                        .collect::<Vec<_>>()
                        == ["ctrl-space", "shift-b"]
                })
                .count();
            let (route, pending) = keymap.bindings_for_input(
                &compact,
                &[
                    KeyContext::parse("GentleWorkspace").unwrap(),
                    KeyContext::parse("Terminal").unwrap(),
                ],
            );
            let runs: Vec<String> = route.iter().map(|b| b.action().name().into()).collect();
            (bound, runs, pending)
        });
        assert_eq!(
            (bound, runs, pending),
            (1, vec!["gentle::ToggleCompactSidebar".to_string()], false)
        );

        let user = keymap::parse(
            r#"{"bindings":[{"keys":"ctrl-alt-b","action":"gentle::ToggleCompactSidebar"}]}"#,
        );
        let messages = cx.update(|cx| bind_keys_from(user, cx));
        assert!(messages.is_empty(), "{messages:?}");
        assert_eq!(
            keys(cx, &ToggleCompactSidebar, None),
            shown("⌃⌥B", "Ctrl+Alt+B")
        );
    }

    /// `keystroke_string` writes the keymap's modifier order and spelling, so
    /// the contextual-override warning matches however the default was bound.
    #[test]
    fn keystroke_string_uses_the_keymap_spelling() {
        let stroke = gpui_kit::KeybindingKeystroke::from_keystroke(
            gpui_kit::Keystroke::parse("ctrl-shift-t").unwrap(),
        );
        assert_eq!(keystroke_string(&stroke), "ctrl-shift-t");
    }

    #[gpui::test]
    fn pane_zoom_uses_the_configured_leader_or_sticky_mode(cx: &mut TestAppContext) {
        use gpui::{KeyContext, Keystroke};

        cx.update(gpui_kit::init);
        for leader in [DEFAULT_LEADER, "ctrl-a"] {
            cx.update(|cx| {
                bind_keys_from(keymap::parse(&format!(r#"{{"leader":"{leader}"}}"#)), cx);
                let bindings = cx.key_bindings();
                let map = bindings.borrow();
                for (keys, context, should_zoom) in [
                    (&[leader, "z"][..], "GentleWorkspace", true),
                    (&["z"][..], "GentleWorkspace pane_mode", true),
                    (&["z"][..], "GentleWorkspace", false),
                    (&["ctrl-a"][..], "GentleWorkspace", false),
                ] {
                    let input: Vec<_> = keys.iter().map(|k| Keystroke::parse(k).unwrap()).collect();
                    let (found, _) =
                        map.bindings_for_input(&input, &[KeyContext::parse(context).unwrap()]);
                    assert_eq!(
                        found
                            .first()
                            .is_some_and(|b| b.action().name() == "gentle::TogglePaneZoom"),
                        should_zoom,
                        "{keys:?} in {context}"
                    );
                }
            });
        }
    }

    /// The default leader binds exactly the documented keys.
    #[test]
    fn default_leader_bindings_cover_exactly_the_shipped_keys() {
        let got: Vec<String> = leader_bindings(DEFAULT_LEADER)
            .into_iter()
            .map(|(keys, _)| keys)
            .collect();
        let expected: Vec<String> = [
            "h", "j", "k", "l", "z", "v", "s", "x", "u", "c", "t", "shift-c", "shift-a", "shift-t",
            "n", "p", "1", "2", "3", "4", "5", "6", "7", "8", "9", "i", "f", "g", "b", "shift-b",
            "w", ":", "shift-;", "shift-w", "]", "[", "}", "shift-]", "{", "shift-[", "space",
        ]
        .into_iter()
        .map(|key| format!("{DEFAULT_LEADER} {key}"))
        .collect();
        assert_eq!(got, expected);
    }

    /// Moving between workspaces and agent tabs has direct chords (⌃⌘ / ⌥⌘
    /// with ] [ on macOS, Page Down / Up chords elsewhere), ⌃⌘1…9 / Alt+1…9
    /// for workspace N, and leader keys. Each resolves to its action alone,
    /// in a text field and in a terminal, so no default (a text field's
    /// multi-cursor, the terminal's keys) shares it, and the keymap file's
    /// template lists them with those keys. Off macOS a focused terminal
    /// keeps Alt+1…9 (a shell's digit argument), like Ctrl+1…9.
    #[gpui::test]
    fn workspace_and_agent_keys_reach_their_actions(cx: &mut TestAppContext) {
        use gpui::{KeyContext, Keystroke};

        cx.update(gpui_kit::init);
        let messages = cx.update(|cx| bind_keys_from(keymap::Keymap::default(), cx));
        assert!(messages.is_empty(), "{messages:?}");
        let mac = cfg!(target_os = "macos");
        let (next_space, prev_space, next_agent, prev_agent) = if mac {
            ("ctrl-cmd-]", "ctrl-cmd-[", "alt-cmd-]", "alt-cmd-[")
        } else {
            (
                "ctrl-alt-pagedown",
                "ctrl-alt-pageup",
                "ctrl-shift-pagedown",
                "ctrl-shift-pageup",
            )
        };
        let space_n = |n: usize| {
            if mac {
                format!("ctrl-cmd-{n}")
            } else {
                format!("alt-{n}")
            }
        };
        let mut expected: Vec<(String, String)> = vec![
            (next_space.into(), "gentle::NextWorkspace".into()),
            (prev_space.into(), "gentle::PrevWorkspace".into()),
            (next_agent.into(), "gentle::NextAgent".into()),
            (prev_agent.into(), "gentle::PrevAgent".into()),
            (format!("{DEFAULT_LEADER} ]"), "gentle::NextAgent".into()),
            (format!("{DEFAULT_LEADER} ["), "gentle::PrevAgent".into()),
            (
                format!("{DEFAULT_LEADER} }}"),
                "gentle::NextWorkspace".into(),
            ),
            (
                format!("{DEFAULT_LEADER} shift-]"),
                "gentle::NextWorkspace".into(),
            ),
            (
                format!("{DEFAULT_LEADER} {{"),
                "gentle::PrevWorkspace".into(),
            ),
            (
                format!("{DEFAULT_LEADER} shift-["),
                "gentle::PrevWorkspace".into(),
            ),
        ];
        for n in 1..=9 {
            expected.push((space_n(n), format!("gentle::GoToWorkspace{n}")));
        }
        let stacks = [
            vec![
                KeyContext::parse("GentleWorkspace").unwrap(),
                KeyContext::parse("GentleSession").unwrap(),
                KeyContext::parse("Input").unwrap(),
            ],
            vec![
                KeyContext::parse("GentleWorkspace").unwrap(),
                KeyContext::parse("Terminal").unwrap(),
            ],
        ];
        for (in_terminal, stack) in [false, true].into_iter().zip(&stacks) {
            for (keys, action) in &expected {
                let input: Vec<Keystroke> = keys
                    .split(' ')
                    .map(|k| Keystroke::parse_with_os(k, OperatingSystem::Mac).unwrap())
                    .collect();
                let (route, pending) = cx.update(|cx| {
                    let (route, pending) =
                        cx.key_bindings().borrow().bindings_for_input(&input, stack);
                    let names: Vec<String> = route
                        .iter()
                        .map(|b| b.action().name().to_string())
                        .collect();
                    (names, pending)
                });
                assert!(!pending, "{keys} waits for more keys");
                let kept = in_terminal && !mac && keys.starts_with("alt-");
                let want: &[String] = if kept {
                    &[]
                } else {
                    std::slice::from_ref(action)
                };
                assert_eq!(route, want, "{keys} in {stack:?}");
            }
        }
        let text = cx.update(|cx| keymap_template(&Some(DEFAULT_LEADER.to_string()), cx));
        for (name, keys) in [
            ("gentle::NextWorkspace", next_space),
            ("gentle::PrevWorkspace", prev_space),
            ("gentle::NextAgent", next_agent),
            ("gentle::PrevAgent", prev_agent),
        ] {
            let line = text
                .lines()
                .find(|l| l.starts_with("//   ") && l.split_whitespace().nth(1) == Some(name))
                .unwrap_or_else(|| panic!("{name} is not in the template"));
            assert!(line.contains(keys), "{line}");
        }
        let line = text
            .lines()
            .find(|l| {
                l.starts_with("//   ")
                    && l.split_whitespace().nth(1) == Some("gentle::GoToWorkspace9")
            })
            .expect("GoToWorkspace9 is in the template");
        assert!(line.contains(&space_n(9)), "{line}");
    }

    /// A configured prefix leads every leader binding.
    #[test]
    fn a_configured_prefix_prefixes_every_binding() {
        for (keys, _) in leader_bindings("ctrl-a") {
            assert!(keys.starts_with("ctrl-a "), "{keys}");
            assert_eq!(keys.split(' ').count(), 2, "{keys}");
        }
    }

    /// Each direct chord resolves to its action under GentleWorkspace.
    #[test]
    fn direct_chords_resolve_to_their_actions() {
        use gpui::{KeyContext, Keystroke};
        use gpui_kit::{Action as _, KeyBinding, Keymap};

        use crate::features::workspace::{
            ActivateTab1, ActivateTab2, ActivateTab3, ActivateTab4, ActivateTab5, ActivateTab6,
            ActivateTab7, ActivateTab8, ActivateTab9, FocusChanges, FocusComposer, FocusFiles,
        };

        // Bind only the direct chords; no window is needed for a Keymap.
        let bindings = [
            KeyBinding::new("cmd-1", ActivateTab1, None),
            KeyBinding::new("cmd-2", ActivateTab2, None),
            KeyBinding::new("cmd-3", ActivateTab3, None),
            KeyBinding::new("cmd-4", ActivateTab4, None),
            KeyBinding::new("cmd-5", ActivateTab5, None),
            KeyBinding::new("cmd-6", ActivateTab6, None),
            KeyBinding::new("cmd-7", ActivateTab7, None),
            KeyBinding::new("cmd-8", ActivateTab8, None),
            KeyBinding::new("cmd-9", ActivateTab9, None),
            KeyBinding::new("cmd-l", FocusComposer, None),
            KeyBinding::new("cmd-shift-b", FocusFiles, None),
            KeyBinding::new("cmd-shift-g", FocusChanges, None),
        ];
        let map = Keymap::new(bindings.to_vec());
        let workspace = KeyContext::parse("GentleWorkspace").unwrap();
        let resolve = |keys: &'static str, map: &Keymap| {
            let (bindings, pending) = map.bindings_for_input(
                &[Keystroke::parse(keys).unwrap()],
                std::slice::from_ref(&workspace),
            );
            assert!(!pending, "{keys} should resolve, not wait");
            assert_eq!(bindings.len(), 1, "{keys}");
            bindings[0].action().name().to_string()
        };
        for (keys, action) in [
            ("cmd-1", ActivateTab1.name()),
            ("cmd-2", ActivateTab2.name()),
            ("cmd-3", ActivateTab3.name()),
            ("cmd-4", ActivateTab4.name()),
            ("cmd-5", ActivateTab5.name()),
            ("cmd-6", ActivateTab6.name()),
            ("cmd-7", ActivateTab7.name()),
            ("cmd-8", ActivateTab8.name()),
            ("cmd-9", ActivateTab9.name()),
            ("cmd-l", FocusComposer.name()),
            ("cmd-shift-b", FocusFiles.name()),
            ("cmd-shift-g", FocusChanges.name()),
        ] {
            assert_eq!(resolve(keys, &map), action, "{keys}");
        }
    }

    #[test]
    fn pane_mode_bindings_map_each_key_to_its_action() {
        let got: Vec<(String, &'static str)> = pane_mode_bindings()
            .iter()
            .map(|binding| {
                let keystrokes = binding.keystrokes();
                assert_eq!(
                    keystrokes.len(),
                    1,
                    "pane-mode bindings are single keystrokes"
                );
                (
                    keystrokes[0].unparse(OperatingSystem::Mac),
                    binding.action().name(),
                )
            })
            .collect();
        let expected: Vec<(String, &str)> = vec![
            ("h".into(), "gentle::FocusPaneLeft"),
            ("j".into(), "gentle::FocusPaneDown"),
            ("k".into(), "gentle::FocusPaneUp"),
            ("l".into(), "gentle::FocusPaneRight"),
            ("shift-h".into(), "gentle::ResizePaneLeft"),
            ("shift-j".into(), "gentle::ResizePaneDown"),
            ("shift-k".into(), "gentle::ResizePaneUp"),
            ("shift-l".into(), "gentle::ResizePaneRight"),
            ("z".into(), "gentle::TogglePaneZoom"),
            ("v".into(), "gentle::SplitRight"),
            ("s".into(), "gentle::SplitDown"),
            ("x".into(), "gentle::ClosePane"),
            ("escape".into(), "gentle::ExitPaneMode"),
            ("enter".into(), "gentle::ExitPaneMode"),
        ];
        assert_eq!(got, expected);
    }

    /// Off macOS a focused terminal receives the shell/vim control keys;
    /// elsewhere the same chords keep their command.
    #[cfg(not(target_os = "macos"))]
    #[gpui::test]
    fn terminals_keep_their_control_keys_off_macos(cx: &mut TestAppContext) {
        use gpui::{KeyContext, Keystroke};
        use gpui_kit::Action as _;

        use crate::features::workspace::{
            ClosePane, FocusNextPane, FocusPrevPane, NewTab, NewTerminalTab, OpenExplorer,
            OpenPalette, Quit, ToggleSidebar,
        };

        cx.update(gpui_kit::init);
        cx.update(super::bind_keys);
        let workspace = KeyContext::parse("GentleWorkspace").unwrap();
        let terminal = KeyContext::parse("Terminal").unwrap();
        let resolve = |cx: &mut TestAppContext, keys: &'static str, stack: &[KeyContext]| {
            let input = [Keystroke::parse(keys).unwrap()];
            cx.update(|cx| {
                cx.key_bindings()
                    .borrow()
                    .bindings_for_input(&input, stack)
                    .0
                    .iter()
                    .map(|b| b.action().name().to_string())
                    .collect::<Vec<_>>()
            })
        };
        let in_terminal = [workspace.clone(), terminal];
        let elsewhere = [workspace];
        for (keys, action) in [
            ("ctrl-t", NewTab.name()),
            ("ctrl-w", ClosePane.name()),
            ("ctrl-b", ToggleSidebar.name()),
            ("ctrl-k", OpenPalette.name()),
            ("ctrl-o", OpenExplorer.name()),
            ("ctrl-q", Quit.name()),
            ("ctrl-[", FocusPrevPane.name()),
            ("ctrl-]", FocusNextPane.name()),
        ] {
            assert_eq!(
                resolve(cx, keys, &in_terminal),
                Vec::<String>::new(),
                "{keys}"
            );
            assert_eq!(resolve(cx, keys, &elsewhere), [action], "{keys}");
        }
        // F6 / Shift+F6 stay the app's everywhere: the way out of a terminal
        // pane from the keyboard.
        for (keys, action) in [
            ("f6", FocusNextPane.name()),
            ("shift-f6", FocusPrevPane.name()),
        ] {
            assert_eq!(resolve(cx, keys, &in_terminal), [action], "{keys}");
            assert_eq!(resolve(cx, keys, &elsewhere), [action], "{keys}");
        }
        // Chords with shift stay app commands inside a terminal.
        assert_eq!(
            resolve(cx, "ctrl-shift-t", &in_terminal),
            [NewTerminalTab.name()]
        );
        // Ctrl+1…9 are tab chords everywhere, and terminal control codes off
        // macOS, so a focused terminal receives them; Ctrl+2…8 are control
        // codes and Ctrl+6 is Vim's alternate buffer.
        use crate::features::workspace::{
            ActivateTab1, ActivateTab2, ActivateTab3, ActivateTab4, ActivateTab5, ActivateTab6,
            ActivateTab7, ActivateTab8, ActivateTab9,
        };
        for (keys, action) in [
            ("ctrl-1", ActivateTab1.name()),
            ("ctrl-2", ActivateTab2.name()),
            ("ctrl-3", ActivateTab3.name()),
            ("ctrl-4", ActivateTab4.name()),
            ("ctrl-5", ActivateTab5.name()),
            ("ctrl-6", ActivateTab6.name()),
            ("ctrl-7", ActivateTab7.name()),
            ("ctrl-8", ActivateTab8.name()),
            ("ctrl-9", ActivateTab9.name()),
        ] {
            assert_eq!(
                resolve(cx, keys, &in_terminal),
                Vec::<String>::new(),
                "{keys}"
            );
            assert_eq!(resolve(cx, keys, &elsewhere), [action], "{keys}");
        }
    }

    /// ⌘N (Ctrl+N elsewhere) in an agent opens the new session in a new
    /// agent tab, exactly as ⌘T does: it never replaces the conversation the
    /// agent shows.
    #[gpui::test]
    fn new_session_opens_a_new_agent_tab(cx: &mut gpui_kit::TestAppContext) {
        use gpui::{KeyContext, Keystroke};
        use gpui_kit::Action as _;

        use crate::features::session;
        use crate::features::workspace::NewTab;

        cx.update(gpui_kit::init);
        cx.update(super::bind_keys);
        let in_agent = [
            KeyContext::parse("GentleWorkspace").unwrap(),
            KeyContext::parse(session::CONTEXT).unwrap(),
        ];
        let resolve = |cx: &mut gpui_kit::TestAppContext, keys: &'static str| {
            let input = [Keystroke::parse(keys).unwrap()];
            cx.update(|cx| {
                cx.key_bindings()
                    .borrow()
                    .bindings_for_input(&input, &in_agent)
                    .0
                    .iter()
                    .map(|b| b.action().name().to_string())
                    .collect::<Vec<_>>()
            })
        };
        let (new_session, new_tab) = if cfg!(target_os = "macos") {
            ("cmd-n", "cmd-t")
        } else {
            ("ctrl-n", "ctrl-t")
        };
        assert_eq!(resolve(cx, new_session), [NewTab.name()]);
        assert_eq!(resolve(cx, new_tab), [NewTab.name()]);
    }

    /// With Super as the command key the app's shortcuts answer to Super and
    /// their Ctrl chords reach terminals and the composer; a chord the
    /// desktop keeps stays on Ctrl, and choosing Ctrl again binds the keys
    /// back at once. The desktop is GNOME whatever the system running this.
    #[gpui::test]
    fn super_as_the_command_key_frees_ctrl_and_moves_back(cx: &mut gpui_kit::TestAppContext) {
        use gentle_core::command_key::{CommandKey, Desktop};
        use gpui::{KeyContext, Keystroke};
        use gpui_kit::Action as _;

        use crate::features::session;
        use crate::features::workspace::{ClosePane, NewTab, NewTerminalTab, OpenPalette};
        use crate::shared::command_key;

        cx.update(gpui_kit::init);
        cx.update(|cx| {
            command_key::set_for_test(CommandKey::Super, Desktop::Gnome, cx);
            bind_keys_from(keymap::Keymap::default(), cx);
        });
        let workspace = KeyContext::parse("GentleWorkspace").unwrap();
        let in_agent = [
            workspace.clone(),
            KeyContext::parse(session::CONTEXT).unwrap(),
        ];
        let in_terminal = [workspace, KeyContext::parse("Terminal").unwrap()];
        let resolve =
            |cx: &mut gpui_kit::TestAppContext, keys: &'static str, stack: &[KeyContext]| {
                let input = [Keystroke::parse(keys).unwrap()];
                cx.update(|cx| {
                    cx.key_bindings()
                        .borrow()
                        .bindings_for_input(&input, stack)
                        .0
                        .iter()
                        .map(|b| b.action().name().to_string())
                        .collect::<Vec<_>>()
                })
            };
        let app_actions = [
            OpenPalette.name(),
            ClosePane.name(),
            NewTab.name(),
            NewTerminalTab.name(),
            session::Stop.name(),
        ];
        for stack in [&in_agent[..], &in_terminal[..]] {
            for keys in ["ctrl-k", "ctrl-w", "ctrl-t", "ctrl-shift-t", "ctrl-."] {
                let run = resolve(cx, keys, stack);
                assert!(
                    !run.iter().any(|name| app_actions.contains(&name.as_str())),
                    "{keys} still runs {run:?}"
                );
            }
            assert_eq!(resolve(cx, "super-k", stack), [OpenPalette.name()]);
            assert_eq!(resolve(cx, "super-w", stack), [ClosePane.name()]);
            assert_eq!(resolve(cx, "super-shift-t", stack), [NewTerminalTab.name()]);
        }
        assert_eq!(resolve(cx, "super-.", &in_agent), [session::Stop.name()]);
        // GNOME's Super+N focuses a notification: a new session stays on Ctrl+N.
        assert_eq!(resolve(cx, "ctrl-n", &in_agent), [NewTab.name()]);
        assert!(resolve(cx, "super-n", &in_agent).is_empty());

        cx.update(|cx| {
            command_key::set_for_test(CommandKey::Ctrl, Desktop::Gnome, cx);
            super::rebind_keys(cx);
        });
        assert_eq!(resolve(cx, "ctrl-k", &in_agent), [OpenPalette.name()]);
        assert!(resolve(cx, "super-k", &in_agent).is_empty());
    }
}
