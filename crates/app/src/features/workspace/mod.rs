//! The window, after Tern: named workspaces (one shown at a time), each with
//! its own tabs; every tab tiles panes (agents, terminals, files) in a split
//! tree with draggable dividers. Vertical tabs live on the left, Files / Changes /
//! Branches on the right, and the layout is saved to disk as it changes.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariant;
use gpui_kit::component::input::{Escape, Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, Sizable as _, TitleBar, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::features::canvas::{CanvasEvent, CanvasView};
use crate::features::docs::{DocsEvent, DocsView};
use crate::features::explorer::{ExplorerEvent, ExplorerView};
use crate::features::files::FileTreeView;
use crate::features::memory::{MemoryEvent, MemoryView};
use crate::features::notices::{self, Notices};
use crate::features::onboarding::{OnboardingEvent, OnboardingView, Probe};
use crate::features::palette::{
    Activity, Category, PaletteAction, PaletteEvent, PaletteInput, PaletteView, WorkspaceRow,
};
use crate::features::profiles::{ModelChoice, ProfilesEvent, ProfilesView};
use crate::features::providers::{ProvidersEvent, ProvidersView};
use crate::features::review::{ReviewEvent, ReviewView};
use crate::features::session::{AgentsTab, ForkEvent, ForkView, SessionEvent, SessionView};
use crate::features::sessions::{OpenTab, SessionsEvent, SessionsView};
use crate::features::settings::{SettingsEvent, SettingsView};
use crate::features::tower::TowerView;
use crate::features::usage::{UsageEvent, UsageView};
use crate::features::welcome::{WelcomeEvent, WelcomeView};
use crate::features::workspaces::{
    self, Badge, LayoutPreset, LayoutProfiles, LayoutTool, SavedPane, SavedState, SavedTab,
    SavedWorkspace, TabLayout, ToolPlacement,
};
use crate::shared::language;
use crate::shared::pane::{
    AskAgent, CloseViewer, OpenCommitDiff, OpenTerminalAt, PaneDirection, PaneFactories, PaneId,
    PaneItem, PaneKind, PaneTree, ShowInPane, SplitAxis,
};
use crate::shared::ui;
use gentle_core::commands::Screen;

mod actions;
mod badge;
mod browser_pane;
mod closed;
mod commands;
mod floating_terminal;
pub(crate) mod last_tab;
mod layout;
mod leader;
mod menu;
mod overlays;
mod panes;
mod persistence;
mod quit;
pub(crate) mod remote_close;
mod render;
mod responsive;
mod right_sidebar;
mod shell_watch;
mod sidebar_motion;
pub mod sidebars;
mod spaces;
mod stages;
pub(crate) mod tab_order;
mod tab_panel;
mod tabs;
mod view;
mod which_key;
#[cfg(test)]
pub(crate) use view::tests::isolated as isolate_test_homes;
#[cfg(all(test, unix))]
pub(crate) use view::tests::{isolated_with_shell, settings_capture_window};

use menu::{OpenMenu, WorkspaceRename};

use leader::LeaderSelection;

use crate::features::devices::{DevicePanel, DevicePanelEvent};
use crate::features::music::{Music, MusicChanged};
use layout::*;
use stages::Stage;

actions!(
    gentle,
    [
        NewTab,
        NewTerminalTab,
        ToggleFloatingTerminal,
        NewCanvasTab,
        CloseTab,
        NextTab,
        PrevTab,
        SplitRight,
        TilePane,
        TogglePaneZoom,
        SplitDown,
        NewAgentPane,
        NewTerminalPane,
        ClosePane,
        ReopenClosed,
        FocusNextPane,
        FocusPrevPane,
        ToggleSidebar,
        ToggleCompactSidebar,
        BrowseTabs,
        OpenProviders,
        OpenSessions,
        OpenPalette,
        OpenWorkspaces,
        OpenSettings,
        OpenExplorer,
        CloseOverlay,
        Quit,
        ActivateTab1,
        ActivateTab2,
        ActivateTab3,
        ActivateTab4,
        ActivateTab5,
        ActivateTab6,
        ActivateTab7,
        ActivateTab8,
        ActivateTab9,
        NextWorkspace,
        PrevWorkspace,
        GoToWorkspace1,
        GoToWorkspace2,
        GoToWorkspace3,
        GoToWorkspace4,
        GoToWorkspace5,
        GoToWorkspace6,
        GoToWorkspace7,
        GoToWorkspace8,
        GoToWorkspace9,
        NextAgent,
        PrevAgent,
        FocusComposer,
        FocusFiles,
        FocusChanges,
        FocusPaneLeft,
        FocusPaneRight,
        FocusPaneUp,
        FocusPaneDown,
        ResizePaneLeft,
        ResizePaneRight,
        ResizePaneUp,
        ResizePaneDown,
        SplitLeft,
        SplitUp,
        TogglePaneMode,
        ExitPaneMode
    ]
);

// Both compact rails follow the right activity bar's width.
const COMPACT_SIDEBAR_WIDTH: f32 = right_sidebar::ACTIVITY_BAR_WIDTH;

/// What the window tells whoever embeds things in it (the sidebar's owner).
pub enum WorkspaceEvent {
    /// The shown workspace changed; its root folder.
    RootChanged(PathBuf),
    /// Whether the right-side Files panel is shown.
    FilesVisibilityChanged(bool),
    /// Ask the sidebar owner to show the panel and focus one of its tabs.
    FocusSidebar(SidebarFocus),
}

/// Which tab of the right Files sidebar should receive focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SidebarFocus {
    Files,
    Changes,
}

/// A window-level screen drawn over the active tab.
enum Overlay {
    Providers(Entity<ProvidersView>),
    Sessions(Entity<SessionsView>),
    Fork(Entity<ForkView>),
    Palette(Entity<PaletteView>),
    Explorer(Entity<ExplorerView>),
    Usage(Entity<UsageView>),
    Memory(Entity<MemoryView>),
    Docs(Entity<DocsView>),
    Settings(Entity<SettingsView>),
    Profiles(Entity<ProfilesView>),
    Review(Entity<ReviewView>),
    Onboarding(Entity<OnboardingView>),
    Welcome(Entity<WelcomeView>),
}

struct Pane {
    item: PaneItem,
    /// Set for agent panes.
    session: Option<Entity<SessionView>>,
    /// Folder of a terminal; parent folder of a file.
    cwd: PathBuf,
    /// The file of this computer's a file pane shows; `None` for another
    /// machine's diff or file ([`Pane::machine_folder`]), whose path isn't
    /// one here.
    path: Option<PathBuf>,
    /// Last conversation file seen, to save when it changes.
    session_file: Option<PathBuf>,
    /// Which conversation its agent shows (`SessionView::conversation`), so
    /// a notice from an earlier one doesn't open this one.
    conversation: u64,
    /// What the tab bar shows for this pane, kept here so drawing the chrome
    /// never reads the views of tabs that aren't shown (reading an entity
    /// while drawing makes its every notify redraw the window). Agents
    /// refresh it on `SessionEvent::ChromeChanged`, everything on the title poll.
    title: SharedString,
    running: bool,
    /// An agent waits on a dialog only you can answer.
    needs_you: bool,
    /// Its agent's task list, for the ring on its tab.
    todo: Option<crate::features::session::TodoBrief>,
    _subscriptions: Vec<Subscription>,
}

impl Pane {
    fn terminal_view(&self) -> Option<Entity<crate::features::terminal::TerminalView>> {
        (self.item.kind == PaneKind::Terminal)
            .then(|| self.item.view.clone().downcast().ok())
            .flatten()
    }

    /// The folder on another machine a diff pane reads
    /// ([`Workspace::on_open_machine_diff`]), a file pane was opened from
    /// ([`Workspace::on_open_machine_file`]) or a shell of that machine runs
    /// in (as the machine listed it); `None` for every other pane.
    fn machine_folder(&self, cx: &App) -> Option<crate::features::git::Folder> {
        if let Some(view) = self.terminal_view() {
            let view = view.read(cx);
            let (machine, id) = view.relay_terminal()?;
            return crate::features::remote::terminal_folder(machine, id, cx);
        }
        let view = (self.item.kind == PaneKind::File)
            .then(|| {
                self.item
                    .view
                    .clone()
                    .downcast::<crate::features::files::FileView>()
                    .ok()
            })
            .flatten()?;
        view.read(cx).machine_folder().cloned()
    }

    /// Re-read the title and activity; whether any changed.
    fn sync_chrome(&mut self, cx: &App) -> bool {
        let title = (self.item.title)(cx);
        let (running, needs_you, todo) = self.session.as_ref().map_or((false, false, None), |s| {
            let s = s.read(cx);
            (s.is_running(), s.needs_you(), s.todo_brief(cx))
        });
        let changed = title != self.title
            || running != self.running
            || needs_you != self.needs_you
            || todo != self.todo;
        self.title = title;
        self.running = running;
        self.needs_you = needs_you;
        self.todo = todo;
        changed
    }
}

/// A tab is either restored but not yet built (it holds its saved layout
/// until first shown), or has live panes.
pub(super) enum TabState {
    Unbuilt(SavedTab),
    Built {
        tree: PaneTree<PaneId>,
        focused: PaneId,
        // Presentation only; the tree and all of its live panes stay in place.
        zoomed: bool,
    },
}

impl TabState {
    pub(super) fn is_built(&self) -> bool {
        matches!(self, TabState::Built { .. })
    }

    /// Live panes; none while unbuilt.
    pub(super) fn leaves(&self) -> Vec<PaneId> {
        self.built_tree().map(PaneTree::leaves).unwrap_or_default()
    }

    /// Number of panes the tab tiles, built or not.
    pub(super) fn len(&self) -> usize {
        match self {
            TabState::Built { tree, .. } => tree.len(),
            TabState::Unbuilt(saved) => saved.layout.len(),
        }
    }

    pub(super) fn contains(&self, pane: &PaneId) -> bool {
        self.built_tree().is_some_and(|t| t.contains(pane))
    }

    pub(super) fn focused(&self) -> Option<PaneId> {
        match self {
            TabState::Built { focused, .. } => Some(*focused),
            TabState::Unbuilt(_) => None,
        }
    }

    fn zoomed_pane(&self) -> Option<PaneId> {
        match self {
            Self::Built {
                zoomed: true,
                focused,
                ..
            } => Some(*focused),
            _ => None,
        }
    }

    /// The focused pane of an unbuilt tab, as saved.
    pub(super) fn saved_focused(&self) -> Option<&SavedPane> {
        let TabState::Unbuilt(saved) = self else {
            return None;
        };
        let last = saved.layout.len().saturating_sub(1);
        saved.layout.leaf(saved.focused.min(last))
    }

    pub(super) fn built_tree(&self) -> Option<&PaneTree<PaneId>> {
        match self {
            TabState::Built { tree, .. } => Some(tree),
            TabState::Unbuilt(_) => None,
        }
    }

    pub(super) fn built_tree_mut(&mut self) -> Option<&mut PaneTree<PaneId>> {
        match self {
            TabState::Built { tree, .. } => Some(tree),
            TabState::Unbuilt(_) => None,
        }
    }

    pub(super) fn unbuilt(&self) -> Option<&SavedTab> {
        match self {
            TabState::Unbuilt(saved) => Some(saved),
            TabState::Built { .. } => None,
        }
    }

    pub(super) fn set_built(&mut self, tree: PaneTree<PaneId>, focused: PaneId) {
        *self = TabState::Built {
            tree,
            focused,
            zoomed: false,
        };
    }

    pub(super) fn set_focused(&mut self, pane: PaneId) {
        if let TabState::Built {
            focused, zoomed, ..
        } = self
            && *focused != pane
        {
            *zoomed = false;
            *focused = pane;
        }
    }

    /// Take `pane` out of the layout (its sibling takes the room); focus
    /// goes to the pane before it when it had focus. `false` when it isn't
    /// here or is the only pane.
    pub(super) fn remove_pane(&mut self, pane: &PaneId) -> bool {
        let TabState::Built {
            tree,
            focused,
            zoomed,
        } = self
        else {
            return false;
        };
        let next = tree.focus_after_close(pane);
        let Some(rest) = tree.clone().without(pane).filter(|_| tree.contains(pane)) else {
            return false;
        };
        if *focused == *pane || matches!(rest, PaneTree::Leaf(_)) {
            *zoomed = false;
        }
        *tree = rest;
        if *focused == *pane
            && let Some(next) = next
        {
            *focused = next;
        }
        true
    }
}

struct Tab {
    id: usize,
    pinned: bool,
    state: TabState,
}

impl Tab {
    fn is_built(&self) -> bool {
        self.state.is_built()
    }

    fn leaves(&self) -> Vec<PaneId> {
        self.state.leaves()
    }

    fn focused(&self) -> Option<PaneId> {
        self.state.focused()
    }

    fn built_tree(&self) -> Option<&PaneTree<PaneId>> {
        self.state.built_tree()
    }

    fn built_tree_mut(&mut self) -> Option<&mut PaneTree<PaneId>> {
        self.state.built_tree_mut()
    }
}

/// One named workspace.
struct Space {
    name: String,
    root: PathBuf,
    last_active: u64,
    tabs: Vec<Tab>,
    active: usize,
    /// The id of the tab shown before the active one: closing the active tab
    /// goes back to it. Not saved; it only lives while the app runs.
    previous: Option<usize>,
    /// The badge's chosen icon and color.
    badge: Badge,
    /// Whether this workspace's sessions are visible in the sidebar.
    sidebar_expanded: bool,
}

impl Space {
    fn new(name: String, root: PathBuf) -> Self {
        Self {
            name,
            root,
            last_active: workspaces::now(),
            tabs: Vec::new(),
            active: 0,
            previous: None,
            badge: Badge::default(),
            sidebar_expanded: true,
        }
    }
}

/// Dragged by a divider: which split it resizes.
#[derive(Clone)]
struct DividerDrag {
    tab: usize,
    path: Vec<bool>,
}

/// Which sidebar a drag handle is resizing.
#[derive(Clone, Copy)]
enum Side {
    Tabs,
    Files,
}

/// Dragged by a sidebar's inner edge.
#[derive(Clone)]
struct SidebarDrag {
    side: Side,
    owner: gpui::EntityId,
    revision: std::rc::Rc<std::cell::Cell<u64>>,
    gesture: std::cell::RefCell<gentle_core::workspaces::SidebarGesture>,
}

impl SidebarDrag {
    fn new(side: Side, owner: gpui::EntityId, revision: u64) -> Self {
        Self {
            side,
            owner,
            revision: std::rc::Rc::new(std::cell::Cell::new(revision)),
            gesture: Default::default(),
        }
    }
}

/// Dragged by a pane's grip pill: dropped near another pane's edge it moves
/// to that side, in the middle the two swap.
#[derive(Clone)]
struct PaneDrag {
    pane: PaneId,
    title: SharedString,
}

/// Dragged by a tab: dropped on another tab it takes that tab's place.
#[derive(Clone)]
struct TabDrag {
    tab: usize,
    title: SharedString,
}

/// Dragged by a workspace row in the vertical sidebar: dropped on another
/// workspace row it reorders the workspaces.
#[derive(Clone)]
struct WorkspaceDrag {
    index: usize,
    name: SharedString,
}

/// A multi-selection of tabs in the shown workspace. Ids are stable while
/// indices move, so the selection survives pin/reorder/close of non-selected
/// tabs and is cleared when one of its tabs disappears.
#[derive(Clone)]
struct TabSelection {
    space: usize,
    anchor: usize,
    selected: std::collections::HashSet<usize>,
}

/// The inline name field of an agent tab being renamed (double-click).
struct TabRename {
    pane: PaneId,
    input: Entity<InputState>,
    _subscription: Subscription,
}

struct DragChip(SharedString);

impl Render for DragChip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .gap_1p5()
            .px_2()
            .py_1()
            .rounded_lg()
            .bg(ui::raised())
            .border_1()
            .border_color(ui::petal().opacity(0.5))
            .shadow_lg()
            .text_xs()
            .text_color(ui::fg())
            .child(
                Icon::new(IconName::GripHorizontal)
                    .xsmall()
                    .text_color(ui::petal()),
            )
            .child(self.0.clone())
    }
}

struct Invisible;

impl Render for Invisible {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

pub struct Workspace {
    spaces: Vec<Space>,
    current: usize,
    panes: HashMap<PaneId, Pane>,
    next_id: usize,
    overlay: Option<(Overlay, Subscription)>,
    floating_terminal: Option<floating_terminal::FloatingTerminal>,
    /// Agent panes last told their web views may show (see
    /// `sync_web_views`).
    web_shown: std::collections::HashSet<PaneId>,
    sidebar: Option<Entity<FileTreeView>>,
    /// The focused tab's folder [`Self::sidebar`]'s Changes and Branches
    /// last followed (see `sync_sidebar_cwd`).
    sidebar_cwd: Option<PathBuf>,
    sidebar_memory_active: bool,
    sidebar_memory: Option<(Entity<MemoryView>, Subscription)>,
    /// The right sidebar shows the docked Agents panel.
    sidebar_agents_active: bool,
    sidebar_agents: Option<(
        Entity<crate::features::agents_dock::AgentsDock>,
        Subscription,
    )>,
    sidebar_history_active: bool,
    sidebar_history: Option<(
        crate::features::git::Folder,
        Entity<crate::features::history::HistoryView>,
    )>,
    sidebar_visible: bool,
    layout_profiles: LayoutProfiles,
    tabs_sidebar_motion: sidebar_motion::SidebarMotion,
    files_sidebar_motion: sidebar_motion::SidebarMotion,
    tab_layout: TabLayout,
    sidebar_compact: bool,
    /// Whether the vertical navigator is hidden (independent of the rail).
    tabs_sidebar_hidden: bool,
    /// Width of the vertical tabs sidebar (px at 100 % interface size).
    tabs_sidebar_width: f32,
    /// Width of the right Files sidebar (px at 100 % interface size).
    files_sidebar_width: f32,
    /// The workspace whose badge picker is open, and where it opened.
    badge_picker: Option<(usize, Point<Pixels>)>,
    /// The sidebar's bots: which show their assignments, what is being
    /// typed or started, and their sheets.
    bots: crate::features::bots::Bots,
    /// A right-click context menu owned by the workspace so its open state
    /// can suppress tooltips and hide native web views under it.
    open_menu: Option<OpenMenu>,
    /// Inline rename of a workspace, with the place it started (chip, header
    /// or sidebar row) so the text field draws there.
    workspace_rename: Option<WorkspaceRename>,
    tab_selection: Option<TabSelection>,
    tab_search: Entity<InputState>,
    save_task: Option<Task<()>>,
    /// Re-reads every pane's title and busy state once a second (non-agent
    /// views can't be observed through `AnyView`), redrawing only on change.
    _title_poll: Task<()>,
    _lifecycle: Vec<Subscription>,
    /// The bell's notification center, shared by every tab.
    notices: Entity<Notices>,
    renaming: Option<TabRename>,
    /// The max-effort surge playing over the window (its run number and when
    /// it started), and the timer that clears it.
    surge: Option<(u64, std::time::Instant, crate::shared::surge::Level)>,
    surge_runs: u64,
    _surge_end: Option<Task<()>>,
    /// Web and device stages, in creation order: shown ones float and tile,
    /// the rest wait in the title bar's instance tray.
    stages: Vec<Stage>,
    next_stage: u64,
    /// Pages agents opened in the browser outside the app, so one a tool
    /// keeps printing opens there once.
    opened_outside: std::collections::HashSet<String>,
    /// The design canvas's opens in the browser outside the app: every new
    /// open opens a tab, one open only once.
    canvas_outside: gentle_core::web_browsers::OutsideCanvas,
    /// The docked browser column's divider is being dragged: where the
    /// pointer went down (x), the column's width then, and the room it
    /// shares with the conversation.
    browser_dock_drag: Option<(f32, f32, f32)>,
    /// The conversation's width as last laid out, and the docked browser
    /// column's as last drawn: together, the room the column may take from.
    browser_dock_room: Rc<stages::BrowserDockRoom>,
    /// The welcome screen, kept while its "Sign in" shows Providers so closing
    /// Providers returns to it.
    resume_welcome: Option<Entity<WelcomeView>>,
    /// While a pane is dragged: the pane under the pointer and where it would
    /// land there.
    drop_hint: Option<(PaneId, DropZone)>,
    /// Sticky pane mode: hjkl/HJKL/v/s/x/z act on panes and other keys are
    /// swallowed until Esc or Enter.
    pane_mode: bool,
    /// Holds keyboard focus during pane mode: it has no input handler (no IME)
    /// and no deeper key contexts, so the pane-mode keys and the swallow of
    /// everything else apply wherever focus was before.
    pane_mode_focus: FocusHandle,
    /// The leader guide, pending until a choice, from whatever focus opened it.
    leader: Option<(Option<FocusHandle>, LeaderSelection)>,
    /// The machine selected in the sidebar's Machines (its key): ⌘O browses
    /// its folders instead of this computer's.
    selected_machine: Option<String>,
    /// A folder of another machine picked in its explorer (⌘O or the Files
    /// header) for a tab working there, by tab id: that tab's Files and Git
    /// show it instead of its own folder there while its focus is on that
    /// machine, until it closes or another folder is picked.
    tab_remote_roots: HashMap<usize, crate::features::git::Folder>,
    /// The which-key panel for a sequence GPUI holds pending (`gg`); the
    /// leader and pane mode draw their own.
    which_key: Option<which_key::WhichKey>,
    /// The tab sidebar while it is browsed from the keyboard.
    tab_list: sidebars::TabList,
    /// Panes and tabs closed, most recent last, to reopen.
    closed: Vec<closed::Closed>,
    /// Folders last opened or closed as workspaces (canonical), most recent
    /// first; saved with the workspaces.
    recent_folders: Vec<PathBuf>,
    /// gentle-stream, behind the title bar's ♪ button.
    music: Entity<Music>,
    /// Simulators and emulators, docked at the right or floating.
    devices: Entity<DevicePanel>,
    /// The window's keyboard focus when no pane owns it: an empty workspace
    /// shows only chrome (a button and a message), so nothing registers a
    /// focusable element and ⌘T / ⌘⇧T / ⌘O fall back to the root node, which
    /// has no actions. Focusing this handle on the root puts the window-level
    /// key bindings back in reach until a pane or an overlay takes over. An
    /// overlay without a focusable root of its own takes this one
    /// (`show_overlay`), so Esc closes it instead of reaching the pane.
    focus: gpui_kit::FocusHandle,
    /// Gentle Shell updated outside the app ([`shell_watch`]).
    shell_check: shell_watch::ShellCheck,
    /// Tracks the right sidebar's whole container (docked and floating), so
    /// hiding it can hand focus back to the active pane whatever view inside
    /// it held the keyboard.
    right_sidebar_focus: gpui_kit::FocusHandle,
    /// Each tab's opening and activity stamps, by tab id ([`tab_order`]).
    tab_stamps: HashMap<usize, workspaces::TabStamps>,
    /// The latest stamp given, so the next is always later.
    last_stamp: u64,
}

impl EventEmitter<WorkspaceEvent> for Workspace {}

impl Workspace {
    /// A screen's field that took the keyboard can vanish when it closes
    /// (Profiles' model search when its picker closes, its name field):
    /// nothing in the window has focus then, so the screen's own handle takes
    /// the keyboard back and Esc still reaches CloseOverlay.
    fn watch_lost_focus(window: &mut Window, cx: &mut Context<Self>) -> Subscription {
        cx.on_focus_lost(window, |this, window, cx| {
            if this.overlay.is_some() {
                this.focus.focus(window, cx);
            }
        })
    }

    /// Restores the saved workspaces. `folder` (the command-line argument)
    /// selects the workspace rooted there, creating it when new; `prompt`
    /// opens in a new agent tab.
    pub fn new(
        folder: Option<PathBuf>,
        prompt: Option<String>,
        url: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // The title bar's system monitor: one sampler for every window.
        crate::features::sysmon::start(cx);
        let saved = workspaces::load();
        let layout_profiles = LayoutProfiles::from_saved(&saved);
        let presentation = layout_profiles.current().clone();
        let mut restored = Vec::new();
        let spaces: Vec<Space> = saved
            .workspaces
            .into_iter()
            .map(|w| {
                restored.push((w.tabs, w.active_tab));
                Space {
                    name: w.name,
                    root: w.root,
                    last_active: w.last_active,
                    tabs: Vec::new(),
                    active: 0,
                    previous: None,
                    badge: w.badge,
                    sidebar_expanded: w.sidebar_expanded,
                }
            })
            .collect();
        let tab_search = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(language::text(cx, "workspace.tabs.search_placeholder"))
        });
        let music = cx.new(|cx| Music::new(window, cx));
        let devices = cx.new(DevicePanel::new);
        let mut lifecycle = vec![
            cx.on_app_quit(|this, cx| {
                this.music.read(cx).shutdown();
                this.save_now(cx);
                // The app exits before any tab is released: ask every backend
                // to stop now. A moment's wait lets the launchers pass SIGTERM
                // on to Pi before the exit closes its stdin (GPUI caps it).
                let mut signalled = false;
                for session in this.sessions() {
                    signalled |= session.read(cx).shutdown_backend();
                }
                let settle =
                    signalled.then(|| cx.background_executor().timer(Duration::from_millis(100)));
                async move {
                    if let Some(settle) = settle {
                        settle.await;
                    }
                }
            }),
            cx.on_release(|this, cx| this.save_now(cx)),
            // The title-bar update pill follows this app's own update state.
            cx.observe_global::<crate::features::app_update::AppUpdate>(|_, cx| cx.notify()),
            // The water reminder paints over the window while it shows.
            cx.observe_global::<crate::features::hydration::Hydration>(|_, cx| cx.notify()),
            // The tab order chosen in Configuration redraws the tab lists.
            cx.observe_global::<tab_order::Choice>(|_, cx| cx.notify()),
            // A language chosen later is read again where the tab bar kept what
            // it last read (a title, a brief, the tab search's prompt): the
            // title poll would get to the titles a second later, and the
            // prompt it never reaches. The window is here for the prompt,
            // which is only replaced through one.
            cx.observe_global_in::<language::InterfaceLanguage>(window, |this, window, cx| {
                this.refresh_language(window, cx)
            }),
            // Keep a multi-stage grid filling the window as it resizes. A
            // lone card keeps whatever size the user gave it. Dragging the
            // window only moves it: nothing to lay out again (the drag
            // reports every step, and GPUI already redraws for each).
            {
                let laid_out = std::cell::Cell::new(None);
                cx.observe_window_bounds(window, move |this, window, cx| {
                    let size = (window.viewport_size(), window.scale_factor());
                    if laid_out.replace(Some(size)) == Some(size) {
                        return;
                    }
                    if this.floating_stages(cx) >= 2 {
                        this.tile_stages(window, cx);
                    }
                    // Responsive sidebar widths depend on the viewport, even
                    // when no floating stages are present.
                    cx.notify();
                })
            },
            // The ♪ button's look follows the player; the player's own panel
            // redraws itself (its spectrum) without redrawing the window.
            cx.subscribe(&music, |_, _, _: &MusicChanged, cx| cx.notify()),
            cx.subscribe_in(
                &devices,
                window,
                |this, _, event: &DevicePanelEvent, window, cx| match event {
                    DevicePanelEvent::Layout => cx.notify(),
                    DevicePanelEvent::OpenSettings => this.open_settings(window, cx),
                },
            ),
            // Back from a terminal where Gentle Shell may have been updated.
            cx.observe_window_activation(window, |this, window, cx| this.check_shell(window, cx)),
        ];
        lifecycle.push(
            cx.subscribe_in(&tab_search, window, |_, _, _: &InputEvent, _, cx| {
                cx.notify()
            }),
        );
        lifecycle.push(leader::watch_leader_keys(cx.weak_entity(), cx));
        lifecycle.push(Self::watch_lost_focus(window, cx));
        // The which-key panel follows the window's pending key sequence.
        lifecycle.push(cx.observe_pending_input(window, |this, window, cx| {
            let hint = which_key::pending_hint(window, cx);
            if this.which_key != hint {
                this.which_key = hint;
                cx.notify();
            }
        }));
        let mut this = Self {
            current: saved.current.min(spaces.len().saturating_sub(1)),
            spaces,
            panes: HashMap::new(),
            next_id: 0,
            tab_stamps: HashMap::new(),
            last_stamp: 0,
            overlay: None,
            floating_terminal: None,
            web_shown: Default::default(),
            sidebar: None,
            sidebar_cwd: None,
            sidebar_memory_active: presentation.dock == LayoutTool::Engram,
            sidebar_memory: None,
            sidebar_agents_active: presentation.dock == LayoutTool::Agents,
            sidebar_agents: None,
            sidebar_history_active: presentation.dock == LayoutTool::History,
            sidebar_history: None,
            sidebar_visible: presentation.sidebar_visible,
            layout_profiles,
            tabs_sidebar_motion: Default::default(),
            files_sidebar_motion: Default::default(),
            tab_layout: presentation.tab_layout,
            sidebar_compact: presentation.navigation_compact(),
            tabs_sidebar_hidden: presentation.tabs_sidebar_hidden,
            tabs_sidebar_width: gentle_core::workspaces::saved_sidebar_width(
                presentation.tabs_width,
            ),
            files_sidebar_width: gentle_core::workspaces::saved_sidebar_width(
                presentation.files_width,
            ),
            badge_picker: None,
            bots: Default::default(),
            open_menu: None,
            workspace_rename: None,
            tab_selection: None,
            tab_search,
            save_task: None,
            notices: cx.new(|_| Notices::default()),
            renaming: None,
            surge: None,
            surge_runs: 0,
            stages: Vec::new(),
            next_stage: 1,
            opened_outside: Default::default(),
            canvas_outside: Default::default(),
            browser_dock_drag: None,
            browser_dock_room: Default::default(),
            resume_welcome: None,
            drop_hint: None,
            pane_mode: false,
            pane_mode_focus: cx.focus_handle(),
            leader: None,
            selected_machine: None,
            tab_remote_roots: HashMap::new(),
            which_key: None,
            tab_list: sidebars::TabList::new(cx),
            closed: Vec::new(),
            recent_folders: saved.recent_folders,
            music,
            devices,
            focus: cx.focus_handle(),
            shell_check: Default::default(),
            right_sidebar_focus: cx.focus_handle(),
            _surge_end: None,
            _title_poll: cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_secs(1)).await;
                    crate::shared::diagnostics::tick();
                    let Ok(()) = this.update(cx, |this, cx| this.refresh_titles(cx)) else {
                        break;
                    };
                }
            }),
            _lifecycle: lifecycle,
        };
        this.shell_check.watch = Some(Self::watch_shell(window, cx));
        // Restore every workspace's tab list as cheap unbuilt placeholders now,
        // so the sidebar, counts, search and menus see one model everywhere.
        for (index, (tabs, active)) in restored.into_iter().enumerate() {
            let tabs: Vec<Tab> = tabs
                .into_iter()
                .map(|saved| {
                    let id = this.alloc_id();
                    this.restore_tab_stamps(id, saved.stamps);
                    Tab {
                        id,
                        pinned: saved.pinned,
                        state: TabState::Unbuilt(saved),
                    }
                })
                .collect();
            let space = &mut this.spaces[index];
            space.active = active.min(tabs.len().saturating_sub(1));
            space.tabs = tabs;
        }
        this.show_launch(folder, prompt, window, cx);
        if let Some(url) = url {
            this.open_agent_page(url, None, false, window, cx);
        }
        this.schedule_save(cx);
        // First run: the welcome screen, from the very first frame (it looks
        // at the machine itself while its banner writes in), so the chat
        // never flashes underneath. Later, something required missing: the
        // onboarding screen, once the checks (blocking; PATH probes) return.
        if crate::features::setup::first_run() {
            this.open_welcome(None, window, cx);
        } else {
            let words = crate::features::setup::Words::read(cx);
            cx.spawn_in(window, async move |this, cx| {
                // Not while the first agent's backend boots: on a cold disk the
                // checks (`gentle-shell --version` is another Node start) slow
                // it down. They run once a tab's backend answers or fails, or
                // after `WAIT`; at once when no agent tab is starting.
                // Configuration and onboarding opened earlier look at the
                // machine themselves.
                const WAIT: Duration = Duration::from_secs(10);
                const POLL: Duration = Duration::from_millis(250);
                for _ in 0..WAIT.as_millis() / POLL.as_millis() {
                    let Ok(booting) = this.update(cx, |this, cx| {
                        let sessions = this.sessions();
                        let sessions = sessions.iter().map(|session| session.read(cx));
                        let mut booting = false;
                        for session in sessions {
                            if session.backend_settled() {
                                return false;
                            }
                            booting |= session.backend_booting();
                        }
                        booting
                    }) else {
                        return;
                    };
                    if !booting {
                        break;
                    }
                    cx.background_executor().timer(POLL).await;
                }
                let probe = cx
                    .background_executor()
                    .spawn(async move { Probe::run(&words) })
                    .await;
                if !probe.needs_onboarding() {
                    return;
                }
                let _ = this.update_in(cx, |this, window, cx| {
                    // The explorer a launch without workspaces opened gives
                    // way: its empty state reopens it.
                    let asking = this.spaces.is_empty()
                        && matches!(this.overlay, Some((Overlay::Explorer(_), _)));
                    if this.overlay.is_none() || asking {
                        this.open_onboarding(Some(probe), window, cx);
                    }
                });
            })
            .detach();
        }
        this
    }

    // ── Public hooks ────────────────────────────────────────────────────────

    /// A later launch's request (see `crate::platform::instance`): show the
    /// workspace rooted at `folder` (creating it), open `prompt` in a new
    /// agent tab, a page, or what `gentle-device` asked for.
    pub fn open_request(
        &mut self,
        request: crate::platform::instance::OpenRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let crate::platform::instance::OpenRequest {
            folder,
            prompt,
            url,
            device,
        } = request;
        if let Some(folder) = folder {
            self.show_folder(folder, window, cx);
        }
        if let Some(prompt) = prompt {
            let root = self.root();
            self.open_tab(PaneKind::Agent, root, Some(prompt), None, window, cx);
        }
        if let Some(url) = url {
            self.open_agent_page(url, None, false, window, cx);
        }
        if let Some(args) = device {
            self.device_request(&args, cx);
        }
        cx.notify();
    }

    /// `gentle-device`'s request: start the hub, open a device, close one.
    fn device_request(&mut self, args: &[String], cx: &mut Context<Self>) {
        use crate::features::devices::cli::{Request, parse};
        let Ok(request) = parse(args) else { return };
        self.devices.update(cx, |panel, cx| match request {
            Request::Ensure => {
                crate::features::devices::hub(cx).update(cx, |hub, cx| hub.ensure(cx))
            }
            Request::Open(query) => panel.open_query(query, cx),
            Request::Close { query, shutdown } => panel.close_query(&query, shutdown, cx),
        });
    }

    /// Mount the existing file/Git view for the active workspace.
    pub fn set_sidebar(
        &mut self,
        view: Entity<FileTreeView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let git = self.sidebar.as_ref().map_or(
            self.layout_profiles.current().dock == LayoutTool::Git,
            |tree| tree.read(cx).is_git_tab(),
        );
        let visible = self.files_sidebar_visible();
        let original_tabs = self.layout_profiles.current().original_controls;
        let integrated_history = self.layout_profiles.active == LayoutPreset::Expanded;
        view.update(cx, |tree, cx| {
            tree.set_original_tabs(original_tabs, cx);
            tree.set_integrated_history(integrated_history, cx);
            tree.select_sidebar_tool(git, window, cx);
            tree.set_visible(visible, cx);
        });
        self.sidebar = Some(view);
        self.sidebar_cwd = None;
        self.sidebar_memory = None;
        self.sidebar_history = None;
        if self.sidebar_memory_active {
            self.ensure_sidebar_memory(window, cx);
        } else if self.sidebar_history_active {
            self.ensure_sidebar_history(self.history_folder(cx), window, cx);
        } else if self.sidebar_agents_active {
            self.ensure_sidebar_agents(window, cx);
        }
        cx.notify();
    }

    /// Point the sidebar's Changes and Branches at the focused tab's folder
    /// when it moved (another tab, pane or workspace, or a tab's folder
    /// changed): a tab working in another worktree of the root's repository
    /// shows that worktree. Runs on render, which every focus change brings;
    /// git only runs once the folder differs.
    /// A tab following another machine's session whose server runs git
    /// shows its Changes and Branches there instead; its Files list its
    /// folder there, read-only, when that server reads files, and say why
    /// they don't otherwise. Files there without git there: Files list and
    /// only Git says why it shows nothing.
    pub(super) fn sync_sidebar_cwd(&mut self, cx: &mut App) {
        self.follow_focused_shell(cx);
        let Some(sidebar) = self.sidebar.clone() else {
            return;
        };
        let files = self.focused_remote_files(cx);
        let (unavailable, there) = match self.focused_remote_git(cx) {
            None => (None, None),
            Some(Ok(folder)) if files.is_some() => (None, Some(folder)),
            Some(Ok(folder)) => {
                let machine = folder.machine().map_or("", |machine| machine.name());
                let memory = self.focused_remote_memory(cx).is_some();
                let reason = crate::features::remote::git_only(machine, memory, cx);
                (Some(reason), Some(folder))
            }
            Some(Err(reason)) => match &files {
                Some(folder) => {
                    let machine = folder.machine().map_or("", |machine| machine.name());
                    (Some(crate::features::remote::files_only(machine, cx)), None)
                }
                None => (Some(reason), None),
            },
        };
        let remote_git = there.is_some();
        sidebar.update(cx, |tree, cx| {
            tree.set_unavailable(unavailable, cx);
            tree.follow_remote(there, cx);
            tree.follow_files(files, cx);
        });
        if remote_git {
            // Back on a tab here, Changes and Branches follow it again.
            self.sidebar_cwd = None;
            return;
        }
        let cwd = self.active_cwd(cx);
        if self.sidebar_cwd.as_ref() == Some(&cwd) {
            return;
        }
        self.sidebar_cwd = Some(cwd.clone());
        sidebar.update(cx, |tree, cx| tree.follow_cwd(cwd, cx));
    }

    /// A focused shell of another machine: ask that machine where its
    /// shells are now once one wrote (a `cd`), at most once a second
    /// ([`crate::features::remote::follow_shell_folders`]); the answer
    /// redraws, and the docked panels follow. A shell of this computer needs
    /// nothing here: it reads its folder when it writes or gains focus, and
    /// its pane syncs the docked panels then ([`Self::pane_cwd`]).
    fn follow_focused_shell(&self, cx: &mut App) {
        let machine = self
            .focused_pane()
            .and_then(|id| self.panes.get(&id))
            .and_then(Pane::terminal_view)
            .and_then(|view| view.read(cx).relay_machine().map(str::to_owned));
        if let Some(machine) = machine {
            crate::features::remote::follow_shell_folders(&machine, cx);
        }
    }

    /// The shown workspace's root folder; the launch folder (where the
    /// explorer starts) while no workspace is open.
    pub fn root(&self) -> PathBuf {
        self.space()
            .map_or_else(crate::cli::default_cwd, |space| space.root.clone())
    }

    /// Show `path` in the tab's preview pane, or a new split beside the largest pane.
    pub fn open_file(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if self.tab().is_none() {
            self.open_tab(PaneKind::File, path, None, None, window, cx);
            return;
        }
        if let Some(pane) = self
            .tab()
            .and_then(|tab| tab.built_tree())
            .and_then(|tree| {
                tree.leaves().into_iter().find(|id| {
                    self.panes.get(id).is_some_and(|pane| {
                        pane.item.kind == PaneKind::File
                            && pane.path.as_ref() == Some(&path)
                            && pane
                                .item
                                .unsaved
                                .as_ref()
                                .is_some_and(|unsaved| unsaved(cx))
                    })
                })
            })
        {
            self.focus_pane(pane, window, cx);
            return;
        }
        if let Some(pane) = self.new_pane(PaneKind::File, path, None, None, window, cx) {
            self.place_preview(pane, window, cx);
        }
    }

    /// [`Self::open_file`], then put its cursor at `line` (1-based).
    pub fn open_file_at(
        &mut self,
        path: PathBuf,
        line: Option<u32>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_file(path.clone(), window, cx);
        let Some(line) = line else { return };
        let view = self
            .panes
            .iter()
            .filter(|(_, pane)| pane.path.as_ref() == Some(&path))
            .max_by_key(|(id, _)| **id)
            .and_then(|(_, pane)| {
                pane.item
                    .view
                    .clone()
                    .downcast::<crate::features::files::FileView>()
                    .ok()
            });
        if let Some(view) = view {
            view.update(cx, |view, cx| view.go_to_line(line, window, cx));
        }
    }

    /// Show `path`'s changes against HEAD, placed like [`Self::open_file`].
    pub fn open_diff(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(factory), Some(_)) = (PaneFactories::get(cx).diff, self.focused_pane()) else {
            self.open_file(path, window, cx);
            return;
        };
        let item = factory(path.clone(), window, cx);
        let id = self.file_pane(item, path, cx);
        self.place_preview(id, window, cx);
    }

    /// Expanded keeps Git history inside Git; Minimal opens the original preview.
    pub fn open_history(&mut self, cwd: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if self.layout_profiles.active == LayoutPreset::Minimal {
            if let Some(id) = self.new_factory_pane(PaneKind::History, cwd, window, cx) {
                self.place_preview(id, window, cx);
            }
        } else {
            self.show_sidebar_history(crate::features::git::Folder::here(cwd), window, cx);
        }
    }

    /// Open `path` in a new split right of the focused pane (its own tab when
    /// there is no room), or like [`Self::open_file`] in an empty workspace.
    pub fn open_file_beside(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if self.focused_pane().is_none() {
            self.open_file(path, window, cx);
            return;
        }
        self.split(
            SplitAxis::Horizontal,
            Some((PaneKind::File, path)),
            false,
            window,
            cx,
        );
    }

    /// Open `path` as a tab of its own.
    pub fn open_file_in_tab(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.open_tab(PaneKind::File, path, None, None, window, cx);
    }

    /// Open an agent tab working in `folder` (a worktree from the sidebar).
    pub fn open_agent_tab(&mut self, folder: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.open_tab(PaneKind::Agent, folder, None, None, window, cx);
    }

    /// Type `text` at the active agent's prompt cursor, spaced from what is
    /// before it, and focus the prompt. `false` when no agent is open.
    pub fn insert_into_composer(
        &mut self,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.ensure_agent_built(window, cx);
        let Some(session) = self.active_session() else {
            return false;
        };
        let pane = self
            .panes
            .iter()
            .find(|(_, pane)| pane.session.as_ref() == Some(&session))
            .map(|(id, _)| *id);
        if let Some(pane) = pane {
            self.reveal_pane(pane, window, cx);
        }
        let composer = session.read(cx).composer();
        composer.update(cx, |state, cx| {
            let value = state.value();
            let before = value
                .get(..state.cursor())
                .and_then(|s| s.chars().next_back());
            let lead = if before.is_some_and(|c| !c.is_whitespace()) {
                " "
            } else {
                ""
            };
            state.insert(format!("{lead}{text} "), window, cx);
            state.focus(window, cx);
        });
        true
    }
}
