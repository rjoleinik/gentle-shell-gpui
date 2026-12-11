//! Floating web pages and the title bar's instance tray. What an agent opens
//! (a dev server's URL, the design canvas, `gentle-open`) starts hidden in the
//! tray, so the window never rearranges on its own; the user looks at it from
//! the tray's circle. What the user opens (`/web`) shows at once. A hidden
//! page costs nothing: it has no native view. Simulators and emulators have
//! their own panel (`features::devices`).

use super::*;
use crate::features::browser::{
    BrowserEvent, BrowserPanel, CanvasNotice, card_layout, external, set_card_layout,
};
use crate::features::palette::{BrowserCard, CardCommand};
use crate::shared::button::ActionButton;
use crate::shared::floating;
use crate::shared::language;
use gentle_core::browser::CardLayout;
use gentle_core::web::same_page;
use gpui_kit::component::popover::{Popover, PopoverState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Selectable};

/// Last layout of the split tree and its adjacent dock, in window coordinates.
#[derive(Default)]
pub(super) struct BrowserDockRoom {
    conversation: std::cell::Cell<Bounds<Pixels>>,
    column: std::cell::Cell<f32>,
}

impl BrowserDockRoom {
    pub(super) fn get(&self) -> (f32, f32) {
        (
            self.conversation.get().size.width.as_f32(),
            self.column.get(),
        )
    }
}

/// One web page, shown (floating, or docked in the window's right column) or
/// kept in the tray.
pub(super) struct Stage {
    id: u64,
    /// Presentation order only. The tray and numbered tabs stay in creation order.
    dock_slot: u64,
    // Cards are window-wide, but their temporary zoom must not cover a new tab.
    maximized_in: Option<(usize, Option<usize>)>,
    panel: Entity<BrowserPanel>,
    shown: bool,
    /// The agent pane that opened it, named in the tray.
    origin: Option<PaneId>,
    /// What the tray last drew for it: title and address. The page's own
    /// redraws only redraw the window when this changes.
    summary: (String, String),
    _subscriptions: [Subscription; 2],
}

impl Stage {
    fn docked(&self, cx: &App) -> bool {
        self.panel.read(cx).mode() == floating::Mode::Docked
    }

    pub(super) fn focused_native_pane(&self, tab: &Tab, cx: &App) -> Option<PaneId> {
        let panel = self.panel.read(cx);
        panel
            .pane()
            .filter(|id| tab.state.contains(id) && panel.surface().read(cx).has_keyboard())
    }

    fn card_shown(&self, cx: &App) -> bool {
        self.shown && self.panel.read(cx).pane().is_none()
    }

    /// The floating card, while shown.
    pub(super) fn element(&self, cx: &App) -> Option<AnyElement> {
        let panel = self.panel.read(cx);
        (self.card_shown(cx)
            && !panel.responsive_suspended()
            && !panel.responsive_floating()
            && panel.mode() == floating::Mode::Floating)
            .then(|| self.panel.clone().into_any_element())
    }

    /// The temporarily floating browser card, constrained by the workspace.
    pub(super) fn responsive_element(&self, cx: &App) -> Option<AnyElement> {
        (self.card_shown(cx) && self.panel.read(cx).responsive_floating())
            .then(|| self.panel.clone().into_any_element())
    }

    fn set_shown(&mut self, shown: bool, cx: &mut App) {
        self.shown = shown;
        self.panel.update(cx, |panel, cx| {
            if shown {
                panel.show(cx)
            } else {
                panel.hide(cx)
            }
        });
    }

    /// What the tray shows for it: title and address.
    fn summary(panel: &Entity<BrowserPanel>, cx: &App) -> (String, String) {
        let panel = panel.read(cx);
        (panel.title(cx), address(panel.url()))
    }
}

/// A URL without its scheme, for status lines.
fn address(url: &str) -> String {
    url.trim_start_matches("http://")
        .trim_start_matches("https://")
        .to_string()
}

impl Workspace {
    // ── Opening ─────────────────────────────────────────────────────────────

    /// The card already showing `url` ([`same_page`]), whoever opened it:
    /// one page never gets two cards.
    fn stage_for(&self, url: &str, cx: &App) -> Option<(u64, Entity<BrowserPanel>)> {
        self.stages
            .iter()
            .find(|stage| same_page(stage.panel.read(cx).url(), url))
            .map(|stage| (stage.id, stage.panel.clone()))
    }

    /// Show a page in its own card. `reveal` is false for pages an agent
    /// opened (a dev server's URL, `gentle-open`): those wait in the tray. A
    /// page that is already open (the design canvas too) reuses its card;
    /// a web page reloads.
    pub(super) fn open_web(
        &mut self,
        url: String,
        origin: Option<PaneId>,
        reveal: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((id, entity)) = self.stage_for(&url, cx) {
            if !entity.read(cx).is_design() {
                entity.update(cx, |panel, cx| panel.navigate(url, None, cx));
            }
            if reveal {
                self.set_stage_shown(id, true, window, cx);
            }
            return;
        }
        let panel = cx.new(|cx| BrowserPanel::new(url, None, cx));
        self.add_stage(panel, origin, reveal, window, cx);
    }

    /// A page an agent opened (`gentle-open`, a dev server's URL in a tool's
    /// output): in the tray, or in the browser outside the app when
    /// Configuration › Devices › Browser says so. `once`: a URL picked out
    /// of a tool's output or a notice, which only opens outside the first
    /// time this window sees it.
    pub(super) fn open_agent_page(
        &mut self,
        url: String,
        origin: Option<PaneId>,
        once: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if external::agent_pages(cx).outside() {
            self.open_outside(url, once, cx);
        } else {
            self.open_web(url, origin, false, window, cx);
        }
    }

    fn open_outside(&mut self, url: String, once: bool, cx: &mut Context<Self>) {
        if !self.opened_outside.insert(url.clone()) && once {
            return;
        }
        external::open(&url, cx);
    }

    /// Gentle Design's canvas: kept in the tray when it opens, reloaded in
    /// place when it refreshes, removed when it stops. On **In my browser**
    /// each new open opens it in the browser outside the app (the page then
    /// reloads itself), a refresh opens nothing ([`opens_outside`]).
    pub(super) fn show_design_canvas(
        &mut self,
        canvas: CanvasNotice,
        origin: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let design = |stage: &Stage, cx: &App| {
            stage
                .panel
                .read(cx)
                .is_design()
                .then(|| stage.panel.clone())
        };
        let url = match &canvas {
            CanvasNotice::Stopped => {
                let ids: Vec<u64> = self
                    .stages
                    .iter()
                    .filter(|stage| design(stage, cx).is_some())
                    .map(|stage| stage.id)
                    .collect();
                for id in ids {
                    self.remove_stage(id, window, cx);
                }
                return;
            }
            CanvasNotice::Open { url, .. } | CanvasNotice::Reopen { url } => url.clone(),
        };
        // The design card, or a card already showing the canvas's page
        // (`gentle-open` of its URL), which becomes the design card.
        let card = self
            .stages
            .iter()
            .find_map(|stage| design(stage, cx))
            .or_else(|| self.stage_for(&url, cx).map(|(_, panel)| panel));
        let label = Some(language::text(cx, "workspace.browser.design_canvas"));
        match (card, canvas) {
            (Some(entity), CanvasNotice::Open { .. }) => {
                entity.update(cx, |panel, cx| panel.navigate(url, label, cx))
            }
            (None, canvas) if external::agent_pages(cx).outside() => {
                if opens_outside(&canvas)
                    && self.canvas_outside.opens(&url, std::time::Instant::now())
                {
                    self.opened_outside.insert(url.clone());
                    external::open(&url, cx);
                }
            }
            (None, CanvasNotice::Open { .. }) => {
                let panel = cx.new(|cx| BrowserPanel::new(url, label, cx));
                self.add_stage(panel, Some(origin), false, window, cx);
            }
            // Inside the app the card holds the page, or was closed on purpose.
            _ => {}
        }
    }

    fn new_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let panel = cx.new(|cx| BrowserPanel::blank(window, cx));
        self.add_stage(panel, None, true, window, cx);
    }

    fn add_stage(
        &mut self,
        panel: Entity<BrowserPanel>,
        origin: Option<PaneId>,
        shown: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = self.next_stage;
        self.next_stage += 1;
        // The card's − hides it in the tray, its X closes it (as the tray's
        // X). Docking or floating a card lays the others out again.
        let subscriptions = [
            cx.subscribe_in(
                &panel,
                window,
                move |this, panel: &Entity<BrowserPanel>, event: &BrowserEvent, window, cx| {
                    match event {
                        BrowserEvent::OpenAddress(url) => {
                            if let Some((existing, _)) = this.stage_for(url, cx) {
                                this.remove_stage(id, window, cx);
                                this.set_stage_shown(existing, true, window, cx);
                            } else {
                                panel.update(cx, |panel, cx| panel.navigate(url.clone(), None, cx));
                            }
                        }
                        BrowserEvent::ZoomPane => {
                            if let Some(pane) = panel.read(cx).pane() {
                                this.focus_pane(pane, window, cx);
                                this.toggle_pane_zoom(window, cx);
                            }
                        }
                        BrowserEvent::Promote => this.promote_browser(panel, window, cx),
                        BrowserEvent::Hide => this.set_stage_shown(id, false, window, cx),
                        BrowserEvent::Close => this.remove_stage(id, window, cx),
                        BrowserEvent::ReorderDock(source) => {
                            this.reorder_browser_dock(*source, id, cx)
                        }
                        BrowserEvent::Layout => {
                            this.detach_browser(panel, window, cx);
                            this.tile_stages(window, cx);
                            cx.notify();
                        }
                    }
                },
            ),
            cx.observe(&panel, move |this, _, cx| this.stage_changed(id, cx)),
        ];
        #[cfg(target_os = "macos")]
        {
            let workspace = cx.weak_entity();
            let source = panel.downgrade();
            let handle = window.window_handle();
            let app = cx.to_async();
            // AppKit calls back synchronously, maybe while the app is in an
            // update: only schedule entering this workspace's leader.
            panel.update(cx, |panel, cx| {
                panel.bind_pane_leader(
                    move |key| {
                        let (workspace, source) = (workspace.clone(), source.clone());
                        app.spawn(async move |cx| {
                            let _ = handle.update(cx, |_, window, cx| {
                                let Some(source) = source.upgrade() else {
                                    return;
                                };
                                let _ = workspace.update(cx, |ws, cx| {
                                    ws.start_browser_leader(&source, &key, window, cx)
                                });
                            });
                        })
                        .detach();
                    },
                    cx,
                )
            });
        }
        let summary = Stage::summary(&panel, cx);
        let mut stage = Stage {
            id,
            dock_slot: id,
            maximized_in: None,
            panel,
            shown: false,
            origin,
            summary,
            _subscriptions: subscriptions,
        };
        stage.set_shown(shown, cx);
        self.stages.push(stage);
        if shown {
            self.tile_stages(window, cx);
        }
        cx.notify();
    }

    // ── Showing, hiding, closing ────────────────────────────────────────────

    /// A page redraw only affects workspace presentation when its tray entry
    /// changes or it enters/leaves the maximized layer (including page Esc).
    fn stage_changed(&mut self, id: u64, cx: &mut Context<Self>) {
        let location = (self.current, self.tab().map(|t| t.id));
        let Some(stage) = self.stages.iter_mut().find(|stage| stage.id == id) else {
            return;
        };
        let summary = Stage::summary(&stage.panel, cx);
        let maximized = stage.panel.read(cx).is_maximized();
        if stage.maximized_in.is_some() != maximized {
            stage.maximized_in = maximized.then_some(location);
            cx.notify();
        }
        if stage.summary != summary {
            stage.summary = summary;
            cx.notify();
        }
    }

    pub(super) fn maximized_browser(&self, cx: &mut App) -> Option<Entity<BrowserPanel>> {
        let location = (self.current, self.tab().map(|t| t.id));
        for stage in &self.stages {
            if stage.shown && stage.panel.read(cx).is_maximized() {
                if stage.maximized_in.is_some_and(|origin| origin != location) {
                    stage.panel.update(cx, |panel, cx| panel.restore(cx));
                } else {
                    return Some(stage.panel.clone());
                }
            }
        }
        None
    }

    fn set_stage_shown(
        &mut self,
        id: u64,
        shown: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.stages.iter().position(|stage| stage.id == id) else {
            return;
        };
        let panel = self.stages[index].panel.clone();
        if !shown && panel.read(cx).is_maximized() {
            self.focus_active(window, cx);
        }
        if let Some(pane) = panel.read(cx).pane() {
            if shown {
                self.reveal_pane(pane, window, cx);
                return;
            }
            self.detach_browser(&panel, window, cx);
        }
        let stage = &mut self.stages[index];
        if stage.shown == shown {
            if shown {
                stage.panel.update(cx, |panel, _| panel.request_attention());
                cx.notify();
            }
            return;
        }
        stage.set_shown(shown, cx);
        self.tile_stages(window, cx);
        cx.notify();
    }

    fn hide_all_stages(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let shown: Vec<_> = self
            .stages
            .iter()
            .filter(|s| s.shown)
            .map(|s| s.id)
            .collect();
        for id in shown {
            self.set_stage_shown(id, false, window, cx);
        }
    }

    /// Close a page.
    fn remove_stage(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.stages.iter().position(|stage| stage.id == id) else {
            return;
        };
        let stage = self.stages.remove(index);
        if stage.panel.read(cx).is_maximized() {
            self.focus_active(window, cx);
        }
        self.detach_browser(&stage.panel, window, cx);
        if stage.shown {
            self.tile_stages(window, cx);
        }
        cx.notify();
    }

    /// Closing a pane (also as part of a tab or workspace close) closes its
    /// stage, and ends its agent where a server runs it
    /// (`SessionView::close_agent`).
    pub(super) fn drop_pane(&mut self, id: PaneId, cx: &mut App) {
        if let Some(agent) = self.pane_agent(id, cx) {
            agent.update(cx, |agent, cx| agent.close_agent(cx));
        }
        if let Some(pane) = self.panes.remove(&id)
            && pane.item.kind == PaneKind::Browser
        {
            self.stages
                .retain(|stage| stage.panel.entity_id() != pane.item.view.entity_id());
        }
    }

    /// The shown card with the keyboard (on the card or in its page), for
    /// the switcher's card commands.
    pub(super) fn focused_card(&self, window: &Window, cx: &App) -> Option<BrowserCard> {
        let stage = self.stages.iter().find(|stage| {
            stage.shown
                && !stage.panel.read(cx).responsive_suspended()
                && stage.panel.read(cx).has_keyboard(window, cx)
        })?;
        let panel = stage.panel.read(cx);
        Some(BrowserCard {
            stage: stage.id,
            title: panel.title(cx),
            maximized: panel.is_maximized(),
            docked: panel.pane().is_some() || stage.docked(cx),
        })
    }

    /// Whether a shown card fills the window, over the panes. A card docked
    /// again keeps its maximized flag but draws in its column.
    pub(super) fn card_maximized(&self, cx: &App) -> bool {
        self.stages.iter().any(|stage| {
            let panel = stage.panel.read(cx);
            stage.shown
                && !panel.responsive_suspended()
                && panel.mode() == floating::Mode::Floating
                && panel.is_maximized()
        })
    }

    /// A switcher command for the card it was opened on.
    pub(super) fn run_card_command(
        &mut self,
        id: u64,
        command: CardCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(panel) = self
            .stages
            .iter()
            .find(|stage| stage.id == id && stage.shown)
            .map(|stage| stage.panel.clone())
        else {
            return;
        };
        match command {
            CardCommand::Maximize => panel.update(cx, |panel, cx| panel.maximize(window, cx)),
            CardCommand::Restore => {
                panel.update(cx, |panel, cx| panel.restore(cx));
            }
            CardCommand::Hide => self.set_stage_shown(id, false, window, cx),
            CardCommand::Close => self.remove_stage(id, window, cx),
        }
    }

    // ── Agents driving pages (`gentle-browser`) ─────────────────────────────

    /// Answer a `gentle-browser` operation; the answer goes to `reply`, now
    /// or once the page did it.
    pub fn browser_request(
        &mut self,
        op: serde_json::Value,
        reply: std::sync::mpsc::Sender<serde_json::Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use gentle_core::browser::{Op, Profile, error, ok};
        use serde_json::json;
        let op = match serde_json::from_value::<Op>(op) {
            Ok(op) => op,
            Err(err) => {
                let _ = reply.send(error("bad_op", err.to_string()));
                return;
            }
        };
        let not_found = |tab: &str| {
            error(
                "not_found",
                format!("no page named \"{tab}\" is open (see `gentle-browser tabs`)"),
            )
        };
        match op {
            Op::Tabs => {
                let _ = reply.send(ok(json!({ "tabs": self.browser_tabs(cx) })));
            }
            Op::Open {
                name,
                url,
                profile,
                show,
            } => {
                if let Some(url) = &url
                    && !(url.starts_with("http://") || url.starts_with("https://"))
                {
                    let _ = reply.send(error("bad_url", "only http(s) pages open here"));
                    return;
                }
                let profile = profile.as_deref().map(Profile::parse);
                let found = name.as_deref().and_then(|name| self.find_stage(name, cx));
                // No page by that name, but one already shows the URL (the
                // design canvas, a `gentle-open` page): the agent takes that
                // card instead of opening a second one on the same page.
                let same = match (&found, &url) {
                    (None, Some(url)) => self.stage_for(url, cx),
                    _ => None,
                };
                let (id, panel) = match (found, same) {
                    (Some((id, panel)), _) => {
                        panel.update(cx, |panel, cx| {
                            if let Some(profile) = profile {
                                panel.set_profile(profile, cx);
                            }
                            panel.set_driven(true, cx);
                            if let Some(url) = url
                                && !same_page(panel.url(), &url)
                            {
                                panel.navigate(url, None, cx);
                            }
                        });
                        (id, panel)
                    }
                    (None, Some((id, panel))) => {
                        panel.update(cx, |panel, cx| {
                            // A card another agent named keeps its name;
                            // the answer's `tab` says which it is.
                            if panel.name().is_none() {
                                panel.set_name(name.clone(), cx);
                            }
                            if let Some(profile) = profile {
                                panel.set_profile(profile, cx);
                            }
                            panel.set_driven(true, cx);
                        });
                        (id, panel)
                    }
                    (None, None) => {
                        let Some(url) = url else {
                            let _ = reply.send(error("bad_op", "open needs a URL for a new page"));
                            return;
                        };
                        let root = self.root().display().to_string();
                        let panel = cx.new(|cx| {
                            let mut panel = BrowserPanel::new(url, None, cx);
                            panel.set_name(name.clone(), cx);
                            panel.set_repository(Some(root));
                            panel.set_profile(profile.unwrap_or(Profile::Agent), cx);
                            panel.set_driven(true, cx);
                            panel
                        });
                        let id = self.next_stage;
                        self.add_stage(panel.clone(), None, show, window, cx);
                        (id, panel)
                    }
                };
                if show {
                    self.set_stage_shown(id, true, window, cx);
                }
                let tab = self.tab_label(id, cx);
                let surface = panel.read(cx).surface().clone();
                cx.spawn_in(window, async move |_, cx| {
                    let mut answer =
                        crate::features::browser::automation::opened(surface, cx).await;
                    if let Some(state) = answer.get_mut("ok") {
                        state["tab"] = json!(tab);
                    }
                    let _ = reply.send(answer);
                })
                .detach();
            }
            other => {
                let tab = other.tab().unwrap_or_default().to_string();
                let Some((id, panel)) = self.find_stage(&tab, cx) else {
                    let _ = reply.send(not_found(&tab));
                    return;
                };
                match other {
                    Op::Close { .. } => {
                        self.remove_stage(id, window, cx);
                        let _ = reply.send(ok(json!({ "closed": tab })));
                    }
                    Op::Release { .. } => {
                        panel.update(cx, |panel, cx| panel.set_driven(false, cx));
                        let _ = reply.send(ok(json!({ "released": tab })));
                    }
                    op => {
                        if op.drives() {
                            panel.update(cx, |panel, cx| panel.set_driven(true, cx));
                        }
                        // The user picks on a page they can see.
                        if matches!(op, Op::Pick { .. }) {
                            self.set_stage_shown(id, true, window, cx);
                        }
                        let surface = panel.read(cx).surface().clone();
                        let weak = panel.downgrade();
                        cx.spawn_in(window, async move |_, cx| {
                            let answer =
                                crate::features::browser::automation::run(op, surface, cx).await;
                            // The header follows where the agent took the page.
                            if let Some(url) = answer["ok"]["url"].as_str() {
                                let url = url.to_string();
                                let _ = weak.update(cx, |panel, cx| panel.set_url(url, cx));
                            }
                            let _ = reply.send(answer);
                        })
                        .detach();
                    }
                }
            }
        }
    }

    /// A page by the name it was opened with, or its number in `tabs`.
    fn find_stage(&self, tab: &str, cx: &App) -> Option<(u64, Entity<BrowserPanel>)> {
        let tab = tab.trim();
        self.stages
            .iter()
            .find(|stage| stage.panel.read(cx).name() == Some(tab))
            .or_else(|| {
                let n: usize = tab.parse().ok()?;
                self.stages.get(n.checked_sub(1)?)
            })
            .map(|stage| (stage.id, stage.panel.clone()))
    }

    /// What `gentle-browser` calls a page: its name, or its number.
    fn tab_label(&self, id: u64, cx: &App) -> String {
        let Some(index) = self.stages.iter().position(|stage| stage.id == id) else {
            return String::new();
        };
        self.stages[index]
            .panel
            .read(cx)
            .name()
            .map_or_else(|| (index + 1).to_string(), str::to_string)
    }

    fn browser_tabs(&self, cx: &App) -> Vec<serde_json::Value> {
        self.stages
            .iter()
            .map(|stage| {
                let panel = stage.panel.read(cx);
                serde_json::json!({
                    "tab": self.tab_label(stage.id, cx),
                    "url": panel.url(),
                    "title": panel.title(cx),
                    "shown": stage.shown,
                    "driven": panel.is_driven(),
                    "profile": panel.profile(cx).key(),
                })
            })
            .collect()
    }

    /// Native pages sit above GPUI regardless of stage order. Walk the drawn
    /// cards front to back; their headers and bodies both cover lower pages.
    pub(super) fn set_stages_covered(
        &self,
        covered: bool,
        overlay: Option<responsive::Auxiliary>,
        maximized: Option<EntityId>,
        browser_pane_zoom: Option<PaneId>,
        cx: &mut App,
    ) {
        let tab = self.tab();
        let pane_zoom = tab.and_then(|tab| tab.state.zoomed_pane());
        let mut drawn = Vec::new();
        for stage in self.stages.iter().filter(|stage| stage.shown) {
            stage.panel.update(cx, |panel, cx| {
                let pane = panel.pane();
                let visible = if let Some(target) = maximized {
                    target == cx.entity_id()
                } else if let Some(id) = pane {
                    tab.is_some_and(|tab| tab.state.contains(&id))
                        && pane_zoom.is_none_or(|target| target == id)
                } else {
                    browser_pane_zoom.is_none() && !panel.responsive_suspended()
                };
                if visible {
                    drawn.push(stage);
                } else {
                    // Its last bounds (including its tooltip) are stale.
                    panel.set_covered(true, cx);
                }
            });
        }
        // Match paint order: pane tree, dock, floats, then responsive overlay.
        drawn.sort_by_key(|stage| {
            let panel = stage.panel.read(cx);
            if panel.pane().is_some() {
                (0, 0)
            } else if panel.responsive_floating() {
                (3, 0)
            } else if stage.docked(cx) {
                (1, stage.dock_slot)
            } else {
                (2, 0)
            }
        });
        let mut above: Vec<_> = drawn
            .iter()
            .filter_map(|stage| stage.panel.read(cx).geometry.tooltip.get())
            .collect();
        for stage in drawn.into_iter().rev() {
            stage.panel.update(cx, |panel, cx| {
                let concealed = covered
                    || (maximized.is_none() && overlay.is_some() && !panel.responsive_floating())
                    || panel
                        .geometry
                        .page
                        .get()
                        .is_some_and(|page| above.iter().any(|rect| rect.intersects(&page)));
                panel.set_covered(concealed, cx);
                if let Some(bounds) = panel.geometry.card.get() {
                    above.push(bounds);
                }
            });
        }
    }

    /// Tell agent panes whether their web views (an expanded HTML surface)
    /// may show: only those in the shown tab, with nothing over them. Only
    /// changes reach the panes, so hidden tabs aren't touched every frame.
    /// Tower panes are told apart: a hidden tab drops their page, while a
    /// screen or popover over them only conceals it, so it keeps its state.
    pub(super) fn sync_web_views(&mut self, covered: bool, cx: &mut App) {
        let in_tab: std::collections::HashSet<PaneId> = self
            .tab()
            .map(|tab| tab.leaves().into_iter().collect())
            .unwrap_or_default();
        let zoomed = self.tab().and_then(|tab| tab.state.zoomed_pane());
        for (id, pane) in &self.panes {
            if pane.item.kind == PaneKind::Tower
                && let Ok(tower) = pane.item.view.clone().downcast::<TowerView>()
            {
                let shown = in_tab.contains(id);
                tower.update(cx, |tower, cx| {
                    tower.set_shown(
                        shown,
                        covered || (shown && zoomed.is_some_and(|target| target != *id)),
                        cx,
                    )
                });
            }
        }
        let shown: std::collections::HashSet<PaneId> = if covered {
            Default::default()
        } else {
            in_tab
                .into_iter()
                .filter(|id| zoomed.is_none_or(|target| target == *id))
                .filter(|id| self.panes.get(id).is_some_and(|p| p.session.is_some()))
                .collect()
        };
        // Every agent pane hears what its server last listed of its session
        // (asleep: it starts its agent for any message of the tab), and the
        // one on screen wakes it. Both only act on a change.
        for (id, pane) in &self.panes {
            let Some(session) = &pane.session else {
                continue;
            };
            let on_screen = shown.contains(id);
            session.update(cx, |session, cx| session.sync_sleep(on_screen, cx));
        }
        if shown == self.web_shown {
            return;
        }
        for (id, pane) in &self.panes {
            let Some(session) = &pane.session else {
                continue;
            };
            let on = shown.contains(id);
            if on != self.web_shown.contains(id) {
                session.update(cx, |session, cx| session.set_web_shown(on, cx));
            }
        }
        self.web_shown = shown;
    }

    /// Shown cards floating over the window (docked ones are in its column).
    pub(super) fn floating_stages(&self, cx: &App) -> usize {
        self.stages
            .iter()
            .filter(|stage| {
                stage.card_shown(cx)
                    && !stage.panel.read(cx).responsive_suspended()
                    && !stage.docked(cx)
            })
            .count()
    }

    /// Dock the shown floating stages at the bottom-right
    /// ([`floating::docked`]): side by side at their natural size (the size
    /// the user last gave a card), shrunk together when they don't fit in the
    /// part of the window they may take, wrapped into rows past that. Cards
    /// stay draggable and resizable afterwards.
    pub(super) fn tile_stages(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let shown: Vec<&Stage> = self
            .stages
            .iter()
            .filter(|stage| {
                stage.card_shown(cx)
                    && !stage.panel.read(cx).responsive_suspended()
                    && !stage.docked(cx)
            })
            .collect();
        let frame = crate::features::browser::opening_frame(cx);
        let sizes: Vec<(f32, f32)> = shown.iter().map(|_| (frame.w, frame.h)).collect();
        let size = window.viewport_size();
        let title_bar = f32::from(rems(floating::TITLE_BAR / 16.).to_pixels(window.rem_size()));
        let frames = floating::docked(
            &sizes,
            (size.width.as_f32(), size.height.as_f32()),
            title_bar,
        );
        for (stage, frame) in shown.iter().zip(frames) {
            stage
                .panel
                .update(cx, |panel, cx| panel.set_frame(frame, cx));
        }
    }

    // ── The docked column ───────────────────────────────────────────────────

    /// Manual floating cards retain their ordinary behavior, including when
    /// the user explicitly brings one forward over an automatic overlay.
    pub(super) fn latest_manual_float(&self, cx: &App) -> Option<std::time::Instant> {
        let browser = self
            .stages
            .iter()
            .filter(|stage| {
                stage.card_shown(cx)
                    && stage.panel.read(cx).preferred_mode() == floating::Mode::Floating
            })
            .map(|stage| stage.panel.read(cx).requested_at())
            .max();
        let devices = self.devices.read(cx);
        let device = (devices.visible() && devices.preferred_mode() == floating::Mode::Floating)
            .then(|| devices.requested_at());
        browser.max(device)
    }

    /// Requested docked browser column, regardless of temporary placement.
    pub(super) fn browser_dock_request(
        &self,
        window: f32,
        scale: f32,
        cx: &App,
    ) -> responsive::DockRequest {
        let requested_at = self
            .stages
            .iter()
            .filter(|stage| {
                stage.card_shown(cx)
                    && stage.panel.read(cx).preferred_mode() == floating::Mode::Docked
            })
            .map(|stage| stage.panel.read(cx).requested_at())
            .max();
        if requested_at.is_some() {
            responsive::DockRequest {
                width: floating::dock_width(card_layout(cx).dock_width, window) / scale,
                minimum: floating::MIN_W / scale,
                requested_at,
            }
        } else {
            responsive::DockRequest::default()
        }
    }

    /// Apply ephemeral placements without hiding or closing native pages.
    /// When the browser column floats, only its latest card takes the overlay.
    pub(super) fn apply_responsive_docks(
        &self,
        plan: responsive::Coexistence,
        floating_area: (f32, f32, f32),
        browser_pane_zoom: Option<PaneId>,
        cx: &mut Context<Self>,
    ) {
        let latest_browser = self
            .stages
            .iter()
            .filter(|stage| {
                stage.card_shown(cx)
                    && stage.panel.read(cx).preferred_mode() == floating::Mode::Docked
            })
            .max_by_key(|stage| stage.panel.read(cx).requested_at())
            .map(|stage| stage.id);
        for stage in &self.stages {
            let preferred_dock = stage.card_shown(cx)
                && stage.panel.read(cx).preferred_mode() == floating::Mode::Docked;
            let floating = preferred_dock
                && plan.overlay == Some(responsive::Auxiliary::Browser)
                && Some(stage.id) == latest_browser;
            let suspended = stage.card_shown(cx)
                && if preferred_dock {
                    plan.browser_width == 0. && !floating
                } else {
                    plan.overlay.is_some()
                };
            stage.panel.update(cx, |panel, cx| {
                panel.set_pane_zoomed(
                    panel.pane().is_some() && panel.pane() == browser_pane_zoom,
                    cx,
                );
                panel.set_responsive_placement(floating, suspended, floating_area, cx);
            });
        }
        let devices = self.devices.read(cx);
        let preferred_dock =
            devices.visible() && devices.preferred_mode() == floating::Mode::Docked;
        let floating = preferred_dock && plan.overlay == Some(responsive::Auxiliary::Devices);
        let suspended = devices.visible()
            && if preferred_dock {
                !plan.devices_docked && !floating
            } else {
                plan.overlay.is_some()
            };
        self.devices.update(cx, |panel, cx| {
            panel.set_responsive_placement(floating, suspended, floating_area, cx);
        });
    }

    /// Indices into the creation-ordered stage list, in visible dock order.
    fn visible_browser_dock(&self, cx: &App) -> Vec<usize> {
        let mut cards: Vec<_> = self
            .stages
            .iter()
            .enumerate()
            .filter(|(_, stage)| {
                stage.card_shown(cx)
                    && stage.docked(cx)
                    && !stage.panel.read(cx).responsive_suspended()
            })
            .map(|(index, _)| index)
            .collect();
        cards.sort_unstable_by_key(|&i| self.stages[i].dock_slot);
        cards
    }

    /// Extend split navigation with the cards that are actually laid out. When
    /// a card owns focus, reaching an edge keeps it there (no split fallback).
    pub(super) fn focus_browser_neighbour(
        &mut self,
        direction: PaneDirection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        #[derive(PartialEq)]
        enum Target {
            Pane(PaneId),
            Card(usize),
        }

        // A maximized card covers the split and every other card; a zoomed
        // browser pane hides every card.
        if self.maximized_browser(cx).is_some() {
            return true;
        }
        if self.browser_pane_zoom().is_some() {
            return false;
        }
        let mut rects = Vec::new();
        let mut origin = self.focused_pane().map(Target::Pane);
        let cards = self.visible_browser_dock(cx).into_iter().chain(
            self.stages
                .iter()
                .enumerate()
                .filter(|(_, s)| s.card_shown(cx) && !s.docked(cx))
                .map(|(i, _)| i),
        );
        for i in cards {
            let panel = self.stages[i].panel.read(cx);
            let Some(b) = panel.navigation_bounds() else {
                continue;
            };
            // Outside pane mode a card leads when it has the keyboard, on its
            // own focus or (macOS) in its page, as the switcher sees it.
            let chosen = if self.pane_mode {
                panel.pane_mode_marked()
            } else {
                panel.has_keyboard(window, cx)
            };
            if chosen {
                origin = Some(Target::Card(i));
            }
            rects.push((
                Target::Card(i),
                b.left().as_f32(),
                b.top().as_f32(),
                b.size.width.as_f32(),
                b.size.height.as_f32(),
            ));
        }
        let Some(origin) = origin else { return false };
        if rects.is_empty() {
            return false;
        }
        if let Some(tab) = self.tab()
            && let Some(tree) = tab.built_tree()
        {
            let b = self.browser_dock_room.conversation.get();
            let (x, y, w, h) = (
                b.left().as_f32(),
                b.top().as_f32(),
                b.size.width.as_f32(),
                b.size.height.as_f32(),
            );
            if let Some(id) = tab.state.zoomed_pane() {
                rects.push((Target::Pane(id), x, y, w, h));
            } else {
                let mut leaves = Vec::new();
                tree.leaf_rects(x, y, w, h, &mut leaves);
                rects.extend(
                    leaves
                        .into_iter()
                        .map(|(id, x, y, w, h)| (Target::Pane(id), x, y, w, h)),
                );
            }
        }
        match crate::shared::pane::spatial_neighbour(rects, &origin, direction) {
            Some(Target::Card(i)) if self.pane_mode => {
                self.take_pane_mode_card(cx);
                self.stages[i]
                    .panel
                    .update(cx, |panel, cx| panel.set_pane_mode_marked(true, cx));
                cx.notify();
            }
            Some(Target::Card(i)) => self.stages[i]
                .panel
                .read(cx)
                .focus_handle(cx)
                .focus(window, cx),
            Some(Target::Pane(id)) if matches!(origin, Target::Card(_)) => {
                self.focus_pane(id, window, cx)
            }
            _ => return matches!(origin, Target::Card(_)),
        }
        true
    }

    /// The shown card pane mode moved onto, while pane mode is on.
    pub(super) fn pane_mode_card(&self, cx: &App) -> Option<Entity<BrowserPanel>> {
        self.pane_mode.then(|| self.marked_card(cx)).flatten()
    }

    fn marked_card(&self, cx: &App) -> Option<Entity<BrowserPanel>> {
        self.stages
            .iter()
            .find(|stage| {
                let panel = stage.panel.read(cx);
                panel.pane_mode_marked() && stage.card_shown(cx) && !panel.responsive_suspended()
            })
            .map(|stage| stage.panel.clone())
    }

    /// Clear pane mode's card, returning it while it is still a shown card.
    pub(super) fn take_pane_mode_card(&self, cx: &mut App) -> Option<Entity<BrowserPanel>> {
        let card = self.marked_card(cx);
        for stage in &self.stages {
            stage
                .panel
                .update(cx, |panel, cx| panel.set_pane_mode_marked(false, cx));
        }
        card
    }

    /// Pane mode entered from a card (its focus or its page has the
    /// keyboard, as after the leader pressed in a page) starts on that card.
    pub(super) fn mark_card_with_keyboard(&self, window: &Window, cx: &mut App) {
        let card = self.stages.iter().find(|stage| {
            let panel = stage.panel.read(cx);
            stage.card_shown(cx) && !panel.responsive_suspended() && panel.has_keyboard(window, cx)
        });
        if let Some(stage) = card {
            stage
                .panel
                .update(cx, |panel, cx| panel.set_pane_mode_marked(true, cx));
        }
    }

    /// The tab's zoomed pane when it is a browser: it hides every card.
    pub(super) fn browser_pane_zoom(&self) -> Option<PaneId> {
        self.tab()
            .and_then(|tab| tab.state.zoomed_pane())
            .filter(|id| {
                self.panes
                    .get(id)
                    .is_some_and(|p| p.item.kind == PaneKind::Browser)
            })
    }

    /// Cards measure themselves while drawn; forget last frame's bounds so a
    /// card that is not drawn (or is under a screen) is no navigation target.
    /// Promoted pages are cached pane views and keep theirs for occlusion.
    pub(super) fn forget_card_bounds(&self, cx: &App) {
        for stage in &self.stages {
            let panel = stage.panel.read(cx);
            if panel.pane().is_none() {
                panel.geometry.card.set(None);
            }
        }
    }

    fn reorder_browser_dock(&mut self, source: EntityId, target: u64, cx: &mut Context<Self>) {
        let mut cards = self.visible_browser_dock(cx);
        let Some(from) = cards
            .iter()
            .position(|&i| self.stages[i].panel.entity_id() == source)
        else {
            return;
        };
        let Some(to) = cards.iter().position(|&i| self.stages[i].id == target) else {
            return;
        };
        if from == to {
            return;
        }
        // Redistribute only these visible slots; hidden and floating cards keep theirs.
        let slots: Vec<_> = cards.iter().map(|&i| self.stages[i].dock_slot).collect();
        let moved = cards.remove(from);
        cards.insert(to, moved);
        for (index, slot) in cards.into_iter().zip(slots) {
            self.stages[index].dock_slot = slot;
        }
        cx.notify();
    }

    /// The docked cards, stacked in a column at the window's right (left of
    /// the device panel's), with the divider that changes its width. `None`
    /// while no shown card is docked. Its width leaves the conversation room
    /// ([`floating::dock_width`]).
    pub(super) fn render_browser_dock(
        &self,
        width: f32,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let cards = self.visible_browser_dock(cx);
        let (conversation, column) = self.browser_dock_room.get();
        if cards.is_empty() || width <= 0. {
            self.browser_dock_room.column.set(0.);
            return None;
        }
        let room = conversation + column;
        self.browser_dock_room.column.set(width);
        Some(
            div()
                .id("browser-dock")
                .relative()
                .flex_none()
                .h_full()
                .w(px(width))
                .child(
                    v_flex().size_full().gap_1p5().children(
                        cards
                            .into_iter()
                            .map(|i| div().flex_1().min_h_0().child(self.stages[i].panel.clone())),
                    ),
                )
                .child(floating::dock_divider(
                    "browser-dock-divider",
                    cx,
                    move |this, at, cx| {
                        this.browser_dock_drag = Some((at.x.as_f32(), width, room));
                        cx.notify();
                    },
                ))
                .into_any_element(),
        )
    }

    /// Measures the conversation's width for the docked column (see
    /// [`Self::render_browser_dock`]); goes inside the conversation's area.
    pub(super) fn measure_conversation(&self) -> impl IntoElement {
        let room = self.browser_dock_room.clone();
        canvas(
            move |bounds, _, _| {
                room.conversation.set(bounds);
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
    }

    /// While the docked column's divider is dragged, a layer over the window
    /// follows the pointer; the width is saved when it is let go.
    pub(super) fn browser_dock_drag_layer(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (start_x, start_width, room) = self.browser_dock_drag?;
        Some(floating::pointer_layer(
            CursorStyle::ResizeLeftRight,
            cx,
            "browser-dock-drag",
            move |_, at, cx| {
                // The column grows leftwards from the window's right edge.
                let asked = start_width + start_x - at.x.as_f32();
                if card_layout(cx).dock_width > start_width && asked >= start_width {
                    return;
                }
                let layout = CardLayout {
                    dock_width: floating::dock_width(asked, room),
                    ..card_layout(cx)
                };
                if layout != card_layout(cx) {
                    set_card_layout(layout, false, cx);
                    cx.notify();
                }
            },
            |this, cx| {
                this.browser_dock_drag = None;
                set_card_layout(card_layout(cx), true, cx);
                cx.notify();
            },
        ))
    }

    // ── The tray ────────────────────────────────────────────────────────────

    /// The title bar's Pages button: open a new page or manage existing cards.
    pub(super) fn render_tray(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let rows: Vec<TrayRow> = self
            .stages
            .iter()
            .map(|stage| {
                let (title, mut status) = stage.summary.clone();
                let suspended = stage.panel.read(cx).responsive_suspended();
                if suspended {
                    status.push_str(&format!(
                        " · {}",
                        language::text(cx, "workspace.browser.suspended")
                    ));
                }
                TrayRow {
                    id: stage.id,
                    design: stage.panel.read(cx).is_design(),
                    title,
                    status,
                    color: if stage.shown && !suspended {
                        ui::accent()
                    } else {
                        ui::faint()
                    },
                    source: stage
                        .origin
                        .map(|origin| self.pane_title(origin))
                        .unwrap_or_default(),
                    shown: stage.shown,
                }
            })
            .collect();
        let count = rows.len();
        let weak = cx.entity().downgrade();
        Some(
            div()
                // Clicks here are not title-bar drags.
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    Popover::new("instances")
                        .anchor(Anchor::TopRight)
                        .trigger(TrayTrigger { count, open: false })
                        .w(rems(380. / 16.))
                        .p_0()
                        .on_open_change(|open, window, cx| {
                            crate::features::browser::popover_open("instances", *open, window, cx)
                        })
                        .content(move |_, window, cx| {
                            ui::popover_in(
                                ElementId::Name("instances-in".into()),
                                tray_panel(rows.clone(), weak.clone(), window, cx),
                            )
                            .into_any_element()
                        }),
                )
                .into_any_element(),
        )
    }
}

/// What the tray shows for one stage, captured when the window draws.
#[derive(Clone)]
struct TrayRow {
    id: u64,
    design: bool,
    title: String,
    status: String,
    color: Hsla,
    /// The agent tab that opened it.
    source: SharedString,
    shown: bool,
}

fn tray_panel(
    rows: Vec<TrayRow>,
    workspace: WeakEntity<Workspace>,
    window: &mut Window,
    cx: &mut Context<PopoverState>,
) -> Div {
    // ↑/↓ through the pages, Enter opens one, as a click on its text.
    let keys = ui::PopoverKeys::new("instances-keys", 0, window, cx);
    let cursor = keys.cursor(cx);
    let ids: Vec<u64> = rows.iter().map(|row| row.id).collect();
    let any_shown = rows.iter().any(|row| row.shown);
    let header = h_flex()
        .px_3()
        .pt_2p5()
        .pb_2()
        .gap_2()
        .child(
            div()
                .text_size(rems(13. / 16.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(ui::fg())
                .child(language::text(cx, "workspace.browser.pages")),
        )
        .child(div().flex_1())
        .when(any_shown, |d| {
            let workspace = workspace.clone();
            d.child(
                div()
                    .id("instances-hide-all")
                    .px_2()
                    .h(rems(24. / 16.))
                    .flex()
                    .items_center()
                    .rounded(rems(6. / 16.))
                    .text_size(rems(11.5 / 16.))
                    .text_color(ui::muted())
                    .cursor_pointer()
                    .hover(|s| s.bg(ui::surface_hover()).text_color(ui::fg()))
                    .child(language::text(cx, "workspace.browser.hide_all"))
                    .on_click(move |_, window, cx| {
                        let _ = workspace.update(cx, |this, cx| this.hide_all_stages(window, cx));
                    }),
            )
        });
    let pick = {
        let workspace = workspace.clone();
        move |id: Option<u64>,
              state: &mut PopoverState,
              window: &mut Window,
              cx: &mut Context<PopoverState>| {
            state.dismiss(window, cx);
            let _ = workspace.update(cx, |this, cx| match id {
                Some(id) => this.set_stage_shown(id, true, window, cx),
                None => this.new_page(window, cx),
            });
        }
    };
    let new_page = ui::option_row("instances-new", cursor == 0)
        .debug_selector(|| "new-page".into())
        .on_hover(keys.hover(0))
        .child(Icon::new(IconName::Plus).xsmall())
        .child(language::text(cx, "browser.new_page"))
        .on_click(cx.listener({
            let pick = pick.clone();
            move |state, _, window, cx| pick(None, state, window, cx)
        }));
    let rows = rows.into_iter().enumerate().map(|(i, row)| {
        let id = row.id;
        let icon = if row.design {
            IconName::Palette
        } else {
            IconName::Globe
        };
        let mut meta = row.source.to_string();
        if !meta.is_empty() {
            meta.push_str("  ·  ");
        }
        meta.push_str(&row.status);
        let open = pick.clone();
        let toggle = workspace.clone();
        let close = workspace.clone();
        let shown = row.shown;
        h_flex()
            .id(("instance", id as usize))
            .w_full()
            .items_start()
            .gap_2p5()
            .px_2()
            .py_2()
            .rounded(rems(8. / 16.))
            .on_hover(keys.hover(i + 1))
            .when(i + 1 == cursor, |d| d.bg(ui::surface_hover()))
            .child(
                div()
                    .mt(px(1.))
                    .size(rems(22. / 16.))
                    .flex_none()
                    .relative()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(rems(6. / 16.))
                    .bg(row.color.opacity(0.12))
                    .child(Icon::new(icon).xsmall().text_color(row.color)),
            )
            .child(
                // The row's text opens the card and closes the list.
                v_flex()
                    .id(("instance-open", id as usize))
                    .debug_selector(move || format!("page-row-{id}"))
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .cursor_pointer()
                    .on_click(cx.listener(move |state: &mut PopoverState, _, window, cx| {
                        open(Some(id), state, window, cx);
                    }))
                    .child(
                        div()
                            .text_size(rems(12.5 / 16.))
                            .truncate()
                            .text_color(if shown { ui::fg() } else { ui::muted() })
                            .child(row.title),
                    )
                    .child(
                        div()
                            .text_size(rems(11. / 16.))
                            .text_color(ui::faint())
                            .truncate()
                            .child(meta),
                    ),
            )
            .child(
                h_flex()
                    .flex_none()
                    .gap_0p5()
                    .child(
                        ActionButton::new(("instance-toggle", id as usize))
                            .ghost()
                            .xsmall()
                            .icon(Icon::new(if shown {
                                IconName::EyeOff
                            } else {
                                IconName::Eye
                            }))
                            .tooltip(if shown {
                                language::text(cx, "workspace.browser.hide")
                            } else {
                                language::text(cx, "workspace.browser.show")
                            })
                            .on_click(move |_, window, cx| {
                                let _ = toggle.update(cx, |this, cx| {
                                    this.set_stage_shown(id, !shown, window, cx)
                                });
                            }),
                    )
                    .child(
                        ActionButton::new(("instance-close", id as usize))
                            .ghost()
                            .xsmall()
                            .icon(Icon::new(IconName::X))
                            .tooltip(language::text(cx, "workspace.browser.close"))
                            .on_click(move |_, window, cx| {
                                let _ =
                                    close.update(cx, |this, cx| this.remove_stage(id, window, cx));
                            }),
                    ),
            )
    });
    let scroll = keys.scroll(cx);
    let panel = v_flex()
        .w_full()
        .font_family(cx.theme().font_family.clone())
        .child(header)
        .child(div().h(px(1.)).bg(ui::border()))
        .child(
            div()
                .relative()
                .child(
                    v_flex()
                        .id("instances-list")
                        .max_h(rems(420. / 16.))
                        .overflow_y_scroll()
                        .track_scroll(&scroll)
                        .px_1()
                        .py_1()
                        .child(new_page)
                        .children(rows),
                )
                .vertical_scrollbar(&scroll),
        );
    keys.list(panel, ids.len() + 1, move |i, state, window, cx| {
        pick(i.checked_sub(1).map(|row| ids[row]), state, window, cx)
    })
}

/// The circle in the title bar, with a badge counting the pages.
#[derive(IntoElement)]
struct TrayTrigger {
    count: usize,
    open: bool,
}

impl Selectable for TrayTrigger {
    fn selected(mut self, selected: bool) -> Self {
        self.open = selected;
        self
    }

    fn is_selected(&self) -> bool {
        self.open
    }
}

impl RenderOnce for TrayTrigger {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        div()
            .id("instances-tray")
            .debug_selector(|| "pages-tray".into())
            .relative()
            .size(rems(28. / 16.))
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .cursor_pointer()
            .text_color(ui::fg())
            .hover(|s| s.bg(ui::surface_hover()))
            .when(self.open, |d| d.bg(ui::surface_hover()))
            .when(!self.open, |d| {
                d.tooltip(|window, cx| {
                    Tooltip::new(language::text(cx, "workspace.browser.pages_opened"))
                        .build(window, cx)
                })
            })
            .child(Icon::new(IconName::Globe).small())
            .when(self.count > 0, |d| {
                d.child(
                    div()
                        .absolute()
                        .debug_selector(|| "pages-count".into())
                        .top(px(2.))
                        .right(px(1.))
                        .h(rems(13. / 16.))
                        .min_w(rems(13. / 16.))
                        .px(rems(3. / 16.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .bg(ui::petal())
                        .text_color(ui::well().opacity(1.))
                        .text_size(rems(9. / 16.))
                        .font_weight(FontWeight::BOLD)
                        .line_height(relative(1.))
                        .child(self.count.to_string()),
                )
            })
    }
}

/// Whether a canvas notice opens the canvas in the browser outside the app:
/// every new open does, even at a URL shown before (Gentle Shell reports
/// `open` only while no page shows the canvas); a refresh reloads the page
/// already showing it, and a stop closes nothing out there.
fn opens_outside(canvas: &CanvasNotice) -> bool {
    matches!(
        canvas,
        CanvasNotice::Open {
            refreshed: false,
            ..
        } | CanvasNotice::Reopen { .. }
    )
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use gpui_kit::component::input::InputState;
    use gpui_kit::{App, AppContext as _, Entity, Task, TestAppContext, Window, WindowOptions};

    use super::super::view::tests::workspace_window;
    use super::super::{DevicePanel, Invisible, Music, Notices, Space, Workspace};
    use crate::features::browser::CanvasNotice;
    use crate::features::workspaces::TabLayout;

    const CANVAS: &str = "http://127.0.0.1:59156/fGw3aH90fb17vXLE/";

    /// A bare workspace in a test window; pages open with "Open pages" never
    /// chosen (settings.json without `agentPages`).
    fn with_workspace(
        cx: &mut TestAppContext,
        test: impl FnOnce(&Entity<Workspace>, &mut Window, &mut App),
    ) {
        cx.update(gpui_kit::init);
        let (handle, _) = cx
            .update(|cx| {
                gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| cx.new(|_| Invisible))
            })
            .unwrap();
        cx.update(|cx| {
            handle.update(cx, |_, window, cx| {
                let root = std::env::temp_dir();
                let workspace = cx.new(|cx| Workspace {
                    spaces: vec![Space::new("Pages".into(), root)],
                    current: 0,
                    panes: HashMap::new(),
                    next_id: 1,
                    tab_stamps: HashMap::new(),
                    last_stamp: 0,
                    overlay: None,
                    floating_terminal: None,
                    web_shown: Default::default(),
                    sidebar: None,
                    sidebar_cwd: None,
                    sidebar_memory_active: false,
                    sidebar_memory: None,
                    sidebar_agents_active: false,
                    sidebar_agents: None,
                    sidebar_history_active: false,
                    sidebar_history: None,
                    sidebar_visible: false,
                    layout_profiles: crate::features::workspaces::LayoutProfiles::from_saved(
                        &crate::features::workspaces::SavedState {
                            version: 1,
                            ..Default::default()
                        },
                    ),
                    tab_layout: TabLayout::Horizontal,
                    tabs_sidebar_motion: Default::default(),
                    files_sidebar_motion: Default::default(),
                    sidebar_compact: false,
                    tabs_sidebar_hidden: false,
                    tabs_sidebar_width: gentle_core::workspaces::SIDEBAR_DEFAULT_WIDTH,
                    files_sidebar_width: gentle_core::workspaces::SIDEBAR_DEFAULT_WIDTH,
                    badge_picker: None,
                    bots: Default::default(),
                    open_menu: None,
                    workspace_rename: None,
                    tab_selection: None,
                    tab_search: cx.new(|cx| InputState::new(window, cx)),
                    save_task: Some(Task::ready(())),
                    _title_poll: Task::ready(()),
                    _lifecycle: Vec::new(),
                    shell_check: Default::default(),
                    notices: cx.new(|_| Notices::default()),
                    renaming: None,
                    surge: None,
                    surge_runs: 0,
                    _surge_end: None,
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
                    tab_list: crate::features::workspace::sidebars::TabList::new(cx),
                    closed: Vec::new(),
                    recent_folders: Vec::new(),
                    music: cx.new(|cx| Music::new(window, cx)),
                    devices: cx.new(DevicePanel::new),
                    focus: cx.focus_handle(),
                    right_sidebar_focus: cx.focus_handle(),
                });
                test(&workspace, window, cx);
            })
        })
        .unwrap();
    }

    #[gpui::test]
    fn pages_is_available_before_any_page_has_opened(cx: &mut TestAppContext) {
        with_workspace(cx, |workspace, _, cx| {
            workspace.update(cx, |this, cx| {
                assert!(this.stages.is_empty());
                assert!(this.render_tray(cx).is_some());
            });
        });
    }

    fn click(cx: &mut gpui_kit::VisualTestContext, selector: &'static str) {
        cx.run_until_parked();
        let bounds = cx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("missing {selector}"));
        cx.simulate_click(bounds.center(), gpui_kit::Modifiers::none());
        cx.run_until_parked();
    }

    fn open_blank(cx: &mut gpui_kit::VisualTestContext) {
        click(cx, "pages-tray");
        click(cx, "new-page");
    }

    #[gpui::test]
    fn new_page_row_works_with_mouse_and_keyboard(cx: &mut TestAppContext) {
        let (ws, mut cx) = workspace_window(cx);
        cx.run_until_parked();
        assert!(cx.debug_bounds("pages-count").is_none());
        open_blank(&mut cx);
        assert!(cx.debug_bounds("pages-count").is_some());
        click(&mut cx, "pages-tray");
        cx.simulate_keystrokes("down up enter");
        assert_eq!(ws.read_with(&cx, |w, _| w.stages.len()), 2);
    }

    #[gpui::test]
    fn new_page_is_docked_and_accepts_typing_after_dismissal(cx: &mut TestAppContext) {
        let (ws, mut cx) = workspace_window(cx);
        open_blank(&mut cx);
        assert!(cx.debug_bounds("new-page").is_none());
        ws.read_with(&cx, |w, cx| {
            assert!(w.visible_browser_dock(cx).contains(&0))
        });
        cx.simulate_input(CANVAS);
        cx.simulate_keystrokes("enter");
        ws.read_with(&cx, |w, cx| {
            assert_eq!(w.stages[0].panel.read(cx).url(), CANVAS)
        });
    }

    #[gpui::test]
    fn address_field_requires_a_whole_web_address_with_a_host(cx: &mut TestAppContext) {
        let (ws, mut cx) = workspace_window(cx);
        open_blank(&mut cx);
        for bad in [
            "see https://example.com",
            "https://example.com more",
            "file:///tmp/a",
            "https://",
            "http:///path",
            "http://:8080",
        ] {
            cx.simulate_input(bad);
            cx.simulate_keystrokes("enter");
            cx.run_until_parked();
            assert!(cx.debug_bounds("address-error").is_some(), "{bad}");
            ws.read_with(&cx, |w, cx| {
                assert_eq!(w.stages[0].panel.read(cx).url(), "")
            });
            cx.simulate_keystrokes(if cfg!(target_os = "macos") {
                "cmd-a"
            } else {
                "ctrl-a"
            });
        }
        let url = "https://example.com/page?q=1#test";
        cx.simulate_input(url);
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert!(cx.debug_bounds("address-error").is_none());
        ws.read_with(&cx, |w, cx| {
            assert_eq!(w.stages[0].panel.read(cx).url(), url)
        });
    }

    #[gpui::test]
    fn matching_address_shows_existing_page_and_closes_only_its_blank(cx: &mut TestAppContext) {
        let (ws, mut cx) = workspace_window(cx);
        ws.update_in(&mut cx, |w, window, cx| {
            w.open_web(CANVAS.into(), None, false, window, cx)
        });
        open_blank(&mut cx);
        open_blank(&mut cx);
        assert_eq!(ws.read_with(&cx, |w, _| w.stages.len()), 3);
        cx.simulate_input(CANVAS.trim_end_matches('/'));
        cx.simulate_keystrokes("enter");
        ws.read_with(&cx, |w, cx| {
            assert_eq!(w.stages.len(), 2);
            assert!(w.stages[0].shown);
            assert_eq!(w.stages[0].panel.read(cx).url(), CANVAS);
            assert_eq!(w.stages[1].panel.read(cx).url(), "");
        });
    }

    #[gpui::test]
    fn new_page_keeps_layout_and_agent_destination(cx: &mut TestAppContext) {
        let (ws, mut cx) = workspace_window(cx);
        let before = cx.update(|_, cx| {
            super::set_card_layout(super::CardLayout::default(), false, cx);
            super::external::set_test_agent_pages(
                gentle_core::web_browsers::AgentPages::Browser,
                cx,
            );
            (super::card_layout(cx), super::external::agent_pages(cx))
        });
        open_blank(&mut cx);
        ws.read_with(&cx, |w, cx| {
            assert!(w.visible_browser_dock(cx).contains(&0))
        });
        let after = cx.update(|_, cx| (super::card_layout(cx), super::external::agent_pages(cx)));
        assert_eq!(before, after);
    }

    #[gpui::test]
    fn existing_tray_rows_still_show_their_page(cx: &mut TestAppContext) {
        let (ws, mut cx) = workspace_window(cx);
        ws.update_in(&mut cx, |w, window, cx| {
            w.open_web(CANVAS.into(), None, false, window, cx);
            w.open_web("http://localhost:3000/".into(), None, false, window, cx);
        });
        click(&mut cx, "pages-tray");
        cx.simulate_keystrokes("down down enter");
        ws.read_with(&cx, |w, _| {
            assert!(!w.stages[0].shown);
            assert!(w.stages[1].shown);
        });
        click(&mut cx, "pages-tray");
        click(&mut cx, "page-row-1");
        ws.read_with(&cx, |w, _| {
            assert!(w.stages[0].shown);
            assert_eq!(w.stages.len(), 2);
        });
    }

    fn rect(x: f32, y: f32, w: f32, h: f32) -> gpui_kit::Bounds<gpui_kit::Pixels> {
        use gpui_kit::{Bounds, point, px, size};
        Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
    }

    /// Toasts draw over the page; its native view would hide them, so it
    /// hides while one is up and comes back when they are gone.
    #[gpui::test]
    fn a_toast_hides_the_page_under_it(cx: &mut TestAppContext) {
        use super::super::view::tests::workspace_window;
        use gpui_kit::VisualTestContext;
        use gpui_kit::component::{WindowExt as _, notification::Notification};

        let (workspace, mut cx) = workspace_window(cx);
        let page = cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| {
                ws.open_web("about:blank#toast".into(), None, true, window, cx);
                ws.stage_for("about:blank#toast", cx).unwrap().1
            })
        });
        let covered = |cx: &mut VisualTestContext| {
            cx.run_until_parked();
            page.read_with(cx, |p, cx| p.surface().read(cx).is_covered())
        };
        assert!(!covered(&mut cx), "nothing is over the page yet");
        cx.update(|window, cx| {
            window.push_notification(Notification::warning("Blocked: T12").autohide(false), cx)
        });
        assert!(covered(&mut cx), "the page must not draw over the toast");
        cx.update(|window, cx| window.clear_notifications(cx));
        // It still draws while it slides out.
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(2));
        assert!(!covered(&mut cx), "the page comes back with the toast gone");
    }

    /// Insertion order is deliberately the opposite of paint order: even a
    /// newer dock sits behind the float. Only the float's header overlaps.
    #[gpui::test]
    fn browser_occlusion_float_above_dock(cx: &mut TestAppContext) {
        with_workspace(cx, |workspace, window, cx| {
            let mut cards = Vec::new();
            for docked in [false, true] {
                super::set_card_layout(
                    super::CardLayout {
                        docked,
                        ..Default::default()
                    },
                    false,
                    cx,
                );
                let url = format!("http://localhost/{docked}");
                workspace.update(cx, |w, cx| w.open_web(url.clone(), None, true, window, cx));
                cards.push(workspace.read(cx).stage_for(&url, cx).unwrap().1);
            }
            let (front, dock) = (&cards[0], &cards[1]);
            front
                .read(cx)
                .geometry
                .card
                .set(Some(rect(50., 78., 200., 150.)));
            front
                .read(cx)
                .geometry
                .page
                .set(Some(rect(55., 116., 190., 104.)));
            dock.read(cx)
                .geometry
                .card
                .set(Some(rect(0., 0., 300., 100.)));
            dock.read(cx)
                .geometry
                .page
                .set(Some(rect(5., 40., 290., 52.)));
            let covered = |panel: &Entity<super::BrowserPanel>, cx: &App| {
                panel.read(cx).surface().read(cx).is_covered()
            };
            let sync = |cx: &mut App| {
                workspace.update(cx, |w, cx| {
                    w.set_stages_covered(false, None, None, None, cx)
                })
            };
            sync(cx);
            assert!(
                covered(dock, cx),
                "the dock page would swallow the floating header"
            );
            assert!(!covered(front, cx), "the front page must remain usable");

            // Zoom removes both the floating card and its tooltip from paint order.
            front
                .read(cx)
                .geometry
                .tooltip
                .set(Some(rect(10., 28., 60., 22.)));
            workspace.update(cx, |w, cx| {
                w.set_stages_covered(false, None, Some(dock.entity_id()), None, cx)
            });
            assert!(covered(front, cx));
            assert!(
                !covered(dock, cx),
                "the hidden float cannot cover the zoomed dock"
            );
            front.read(cx).geometry.tooltip.set(None);
            front
                .read(cx)
                .geometry
                .card
                .set(Some(rect(50., 100., 200., 150.)));
            sync(cx);
            assert!(!covered(dock, cx), "moving clear restores the same surface");
        });
    }

    #[gpui::test]
    fn browser_occlusion_header_tooltip(cx: &mut TestAppContext) {
        with_workspace(cx, |workspace, window, cx| {
            let url = "http://localhost/page";
            workspace.update(cx, |w, cx| w.open_web(url.into(), None, true, window, cx));
            let panel = workspace.read(cx).stage_for(url, cx).unwrap().1;
            let geometry = panel.read(cx).geometry.clone();
            geometry.card.set(Some(rect(0., 0., 300., 180.)));
            geometry.page.set(Some(rect(5., 40., 290., 132.)));
            for (tooltip, expected) in [(Some(rect(10., 28., 60., 22.)), true), (None, false)] {
                geometry.tooltip.set(tooltip);
                workspace.update(cx, |w, cx| {
                    w.set_stages_covered(false, None, None, None, cx)
                });
                assert_eq!(
                    panel.read(cx).surface().read(cx).is_covered(),
                    expected,
                    "only a drawn tooltip over the page should conceal it"
                );
            }
        });
    }

    type Placements = std::rc::Rc<std::cell::Cell<(usize, bool)>>;

    fn idle_page(
        cx: &mut TestAppContext,
    ) -> (
        gpui_kit::VisualTestContext,
        Entity<super::BrowserPanel>,
        Placements,
    ) {
        let (workspace, mut cx) = super::super::render::tests::drawn_workspace(
            cx,
            Space::new("Idle page".into(), std::env::temp_dir()),
            1280.,
            1.,
        );
        let placements = Placements::default();
        let panel = cx.update(|window, cx| {
            workspace.update(cx, |w, cx| {
                let url = "http://localhost/idle";
                w.open_web(url.into(), None, true, window, cx);
                let panel = w.stage_for(url, cx).unwrap().1;
                panel
                    .read(cx)
                    .surface()
                    .clone()
                    .update(cx, |s, _| s.placements = Some(placements.clone()));
                panel
            })
        });
        cx.run_until_parked();
        assert!(
            placements.get().1,
            "page initially gets a visible placement"
        );
        (cx, panel, placements)
    }

    fn assert_revealed_then_idle(
        cx: &mut gpui_kit::VisualTestContext,
        placements: &std::cell::Cell<(usize, bool)>,
        before: usize,
    ) {
        cx.run_until_parked();
        let (placed, visible) = placements.get();
        assert!(
            placed > before && visible,
            "the same native surface needs a visible placement after dismissal; before={before} placements={placed} visible={visible}"
        );
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(100));
        cx.run_until_parked();
        assert_eq!(
            placements.get().0,
            placed,
            "an idle page must not keep requesting frames"
        );
    }

    #[gpui::test]
    fn browser_occlusion_idle_page_after_tooltip(cx: &mut TestAppContext) {
        use gpui_kit::{Modifiers, point, px};
        let (mut cx, panel, placements) = idle_page(cx);
        let reload = cx.debug_bounds("Reload").unwrap();
        cx.simulate_mouse_move(reload.center(), None, Modifiers::none());
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(2));
        cx.run_until_parked();
        assert!(
            panel.read_with(&cx, |p, cx| p.surface().read(cx).is_covered()),
            "tooltip covers the page"
        );
        let before = placements.get().0;
        cx.simulate_mouse_move(point(px(0.), px(0.)), None, Modifiers::none());
        assert_revealed_then_idle(&mut cx, &placements, before);
    }

    #[gpui::test]
    fn browser_occlusion_idle_page_after_dialog(cx: &mut TestAppContext) {
        use gpui_kit::component::WindowExt as _;
        let (mut cx, panel, placements) = idle_page(cx);
        cx.update(|window, cx| {
            window.open_alert_dialog(cx, |alert, _, _| alert.title("Cover the page"))
        });
        cx.run_until_parked();
        assert!(
            panel.read_with(&cx, |p, cx| p.surface().read(cx).is_covered()),
            "dialog covers the page"
        );
        let before = placements.get().0;
        cx.update(|window, cx| window.close_dialog(cx));
        assert_revealed_then_idle(&mut cx, &placements, before);
    }

    #[gpui::test]
    fn browser_directional_focus(cx: &mut TestAppContext) {
        use super::super::view::tests::{isolated, workspace_window};
        use super::super::{FocusPaneDown, FocusPaneLeft, FocusPaneRight, FocusPaneUp, SplitAxis};
        use super::{card_layout, set_card_layout};
        use gpui_kit::{px, size};

        if isolated("features::workspace::stages::tests::browser_directional_focus") {
            return;
        }
        let (workspace, mut cx) = workspace_window(cx);
        cx.simulate_resize(size(px(1800.), px(900.)));
        let (left, right) = cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| {
                cx.set_global(crate::features::session::InertTestBackend(
                    Default::default(),
                ));
                ws.open_agent_tab(ws.root(), window, cx);
                let left = ws.panes[&ws.focused_pane().unwrap()].item.focus.clone();
                ws.split(SplitAxis::Horizontal, None, false, window, cx);
                (
                    left,
                    ws.panes[&ws.focused_pane().unwrap()].item.focus.clone(),
                )
            })
        });
        cx.run_until_parked();
        cx.dispatch_action(FocusPaneLeft);
        cx.update(|window, _| assert!(left.is_focused(window)));
        cx.dispatch_action(FocusPaneRight);
        cx.update(|window, _| assert!(right.is_focused(window)));

        let (first, second) = cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| {
                let mut layout = card_layout(cx);
                layout.docked = true;
                set_card_layout(layout, false, cx);
                for (i, shown) in [true, false, true].into_iter().enumerate() {
                    ws.open_web(format!("about:blank#{i}"), None, shown, window, cx);
                }
                let first = ws.find_stage("1", cx).unwrap().1;
                let second = ws.find_stage("3", cx).unwrap().1;
                ws.reorder_browser_dock(second.entity_id(), 1, cx);
                ws.focus_active(window, cx);
                (first, second)
            })
        });
        cx.run_until_parked();
        cx.dispatch_action(FocusPaneRight);
        cx.update(|window, cx| assert!(second.read(cx).has_keyboard(window, cx), "top card"));
        cx.dispatch_action(FocusPaneDown);
        cx.update(|window, cx| assert!(first.read(cx).has_keyboard(window, cx), "bottom card"));
        cx.dispatch_action(FocusPaneDown);
        cx.update(|window, cx| assert!(first.read(cx).has_keyboard(window, cx), "dock edge"));
        cx.dispatch_action(FocusPaneUp);
        cx.update(|window, cx| assert!(second.read(cx).has_keyboard(window, cx), "top again"));
        cx.dispatch_action(FocusPaneLeft);
        cx.update(|window, _| assert!(right.is_focused(window), "adjacent agent"));
    }

    #[gpui::test]
    fn browser_directional_focus_floating_and_promoted(cx: &mut TestAppContext) {
        use super::super::view::tests::{isolated, workspace_window};
        use super::super::{FocusPaneLeft, FocusPaneRight, TogglePaneZoom};
        use gpui_kit::{px, size};

        if isolated(
            "features::workspace::stages::tests::browser_directional_focus_floating_and_promoted",
        ) {
            return;
        }
        let (workspace, mut cx) = workspace_window(cx);
        cx.simulate_resize(size(px(1800.), px(900.)));
        let (agent, page) = cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| {
                cx.set_global(crate::features::session::InertTestBackend(
                    Default::default(),
                ));
                ws.open_agent_tab(ws.root(), window, cx);
                let agent = ws.panes[&ws.focused_pane().unwrap()].item.focus.clone();
                let mut layout = super::card_layout(cx);
                layout.docked = false;
                super::set_card_layout(layout, false, cx);
                ws.open_web("about:blank#float".into(), None, true, window, cx);
                (agent, ws.find_stage("1", cx).unwrap().1)
            })
        });
        cx.run_until_parked();
        cx.dispatch_action(FocusPaneRight);
        cx.update(|window, cx| assert!(page.read(cx).has_keyboard(window, cx), "floating card"));
        cx.dispatch_action(FocusPaneLeft);
        cx.update(|window, _| assert!(agent.is_focused(window)));
        cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| ws.promote_browser(&page, window, cx))
        });
        cx.run_until_parked();
        cx.dispatch_action(FocusPaneLeft);
        cx.update(|window, _| assert!(agent.is_focused(window)));
        cx.dispatch_action(TogglePaneZoom);
        cx.dispatch_action(FocusPaneRight);
        cx.update(|window, _| {
            assert!(
                agent.is_focused(window),
                "zoom-hidden browser is not adjacent"
            )
        });
        cx.dispatch_action(TogglePaneZoom);
        cx.dispatch_action(FocusPaneRight);
        cx.update(|window, cx| {
            assert!(
                page.read(cx).has_keyboard(window, cx),
                "restored browser pane"
            )
        });
        let other_tab = cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| {
                ws.open_agent_tab(ws.root(), window, cx);
                ws.panes[&ws.focused_pane().unwrap()].item.focus.clone()
            })
        });
        cx.run_until_parked();
        cx.dispatch_action(FocusPaneRight);
        cx.update(|window, _| assert!(other_tab.is_focused(window), "browser on another tab"));
    }

    #[gpui::test]
    fn browser_directional_focus_stays_inside_browser_zoom(cx: &mut TestAppContext) {
        use super::super::view::tests::{isolated, workspace_window};
        use super::super::{
            FocusPaneDown, FocusPaneLeft, FocusPaneRight, SplitAxis, TogglePaneZoom,
        };
        use gpui_kit::{px, size};

        if isolated(
            "features::workspace::stages::tests::browser_directional_focus_stays_inside_browser_zoom",
        ) {
            return;
        }
        let (workspace, mut cx) = workspace_window(cx);
        cx.simulate_resize(size(px(1800.), px(900.)));
        let (agent, top, bottom) = cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| {
                cx.set_global(crate::features::session::InertTestBackend(
                    Default::default(),
                ));
                ws.open_agent_tab(ws.root(), window, cx);
                ws.split(SplitAxis::Horizontal, None, false, window, cx);
                let agent = ws.panes[&ws.focused_pane().unwrap()].item.focus.clone();
                let mut layout = super::card_layout(cx);
                layout.docked = true;
                super::set_card_layout(layout, false, cx);
                ws.open_web("about:blank#top".into(), None, true, window, cx);
                ws.open_web("about:blank#bottom".into(), None, true, window, cx);
                ws.focus_active(window, cx);
                (
                    agent,
                    ws.find_stage("1", cx).unwrap().1,
                    ws.find_stage("2", cx).unwrap().1,
                )
            })
        });
        cx.run_until_parked();
        cx.dispatch_action(FocusPaneRight);
        cx.update(|window, cx| assert!(top.read(cx).has_keyboard(window, cx), "top card"));

        // A maximized card hides the other cards and the split under it.
        cx.update(|window, cx| top.update(cx, |page, cx| page.maximize(window, cx)));
        cx.dispatch_action(FocusPaneDown);
        cx.dispatch_action(FocusPaneLeft);
        cx.update(|window, cx| {
            assert!(
                top.read(cx).has_keyboard(window, cx) && top.read(cx).is_maximized(),
                "zoom-hidden card or pane is not a target"
            )
        });
        cx.update(|_, cx| top.update(cx, |page, cx| page.restore(cx)));
        cx.run_until_parked();
        cx.dispatch_action(FocusPaneDown);
        cx.update(|window, cx| assert!(bottom.read(cx).has_keyboard(window, cx), "restored"));

        // A zoomed browser pane hides every card.
        cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| ws.promote_browser(&bottom, window, cx))
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| {
                let pane = bottom.read(cx).pane().unwrap();
                ws.focus_pane(pane, window, cx);
            })
        });
        cx.dispatch_action(TogglePaneZoom);
        cx.dispatch_action(FocusPaneRight);
        cx.dispatch_action(FocusPaneLeft);
        cx.update(|window, cx| {
            assert!(
                bottom.read(cx).has_keyboard(window, cx) && !agent.is_focused(window),
                "zoomed browser pane keeps focus"
            )
        });
        cx.dispatch_action(TogglePaneZoom);
        cx.run_until_parked();
        cx.dispatch_action(FocusPaneRight);
        cx.update(|window, cx| assert!(top.read(cx).has_keyboard(window, cx), "dock again"));
    }

    #[gpui::test]
    fn browser_pane_mode_stays_on_across_cards(cx: &mut TestAppContext) {
        use super::super::view::tests::{isolated, workspace_window};
        use super::super::{
            ExitPaneMode, FocusPaneDown, FocusPaneLeft, FocusPaneRight, TogglePaneMode,
        };
        use gpui_kit::{px, size};

        if isolated("features::workspace::stages::tests::browser_pane_mode_stays_on_across_cards") {
            return;
        }
        let (workspace, mut cx) = workspace_window(cx);
        cx.simulate_resize(size(px(1800.), px(900.)));
        let (agent, bottom) = cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| {
                cx.set_global(crate::features::session::InertTestBackend(
                    Default::default(),
                ));
                ws.open_agent_tab(ws.root(), window, cx);
                let agent = ws.focused_pane().unwrap();
                let mut layout = super::card_layout(cx);
                layout.docked = true;
                super::set_card_layout(layout, false, cx);
                ws.open_web("about:blank#top".into(), None, true, window, cx);
                ws.open_web("about:blank#bottom".into(), None, true, window, cx);
                ws.focus_active(window, cx);
                (agent, ws.find_stage("2", cx).unwrap().1)
            })
        });
        // An inactive window ends pane mode.
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        cx.dispatch_action(TogglePaneMode);
        cx.run_until_parked();
        let sticky = |cx: &mut gpui_kit::VisualTestContext, step: &str| {
            cx.update(|window, cx| {
                let ws = workspace.read(cx);
                assert!(ws.pane_mode, "{step}: pane mode ended");
                assert!(ws.pane_mode_focus.is_focused(window), "{step}: keyboard");
            })
        };
        cx.dispatch_action(FocusPaneRight);
        cx.run_until_parked();
        sticky(&mut cx, "onto the top card");
        cx.dispatch_action(FocusPaneDown);
        cx.run_until_parked();
        sticky(&mut cx, "card to card");
        cx.dispatch_action(FocusPaneLeft);
        cx.run_until_parked();
        sticky(&mut cx, "back to the pane");
        cx.dispatch_action(FocusPaneRight);
        cx.run_until_parked();
        sticky(&mut cx, "onto a card again");
        cx.update(|_, cx| {
            assert_eq!(workspace.read(cx).focused_pane(), Some(agent));
        });
        cx.dispatch_action(FocusPaneDown);
        cx.dispatch_action(ExitPaneMode);
        cx.run_until_parked();
        cx.update(|window, cx| {
            assert!(!workspace.read(cx).pane_mode);
            assert!(
                bottom.read(cx).has_keyboard(window, cx),
                "leaving keeps the chosen card"
            );
        });
    }

    #[gpui::test]
    fn browser_directional_focus_reaches_a_dock_card_under_a_float(cx: &mut TestAppContext) {
        use super::super::view::tests::{isolated, workspace_window};
        use super::super::{FocusPaneRight, FocusPaneUp};
        use gpui_kit::{px, size};

        if isolated(
            "features::workspace::stages::tests::browser_directional_focus_reaches_a_dock_card_under_a_float",
        ) {
            return;
        }
        let (workspace, mut cx) = workspace_window(cx);
        cx.simulate_resize(size(px(1800.), px(900.)));
        let (dock, float) = cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| {
                cx.set_global(crate::features::session::InertTestBackend(
                    Default::default(),
                ));
                ws.open_agent_tab(ws.root(), window, cx);
                let mut layout = super::card_layout(cx);
                layout.docked = true;
                super::set_card_layout(layout, false, cx);
                ws.open_web("about:blank#dock".into(), None, true, window, cx);
                layout.docked = false;
                super::set_card_layout(layout, false, cx);
                ws.open_web("about:blank#float".into(), None, true, window, cx);
                ws.focus_active(window, cx);
                (
                    ws.find_stage("1", cx).unwrap().1,
                    ws.find_stage("2", cx).unwrap().1,
                )
            })
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            let float = float.read(cx).geometry.card.get().unwrap();
            let dock = dock.read(cx);
            assert!(float.intersects(&dock.geometry.card.get().unwrap()));
            assert!(
                dock.surface().read(cx).is_covered(),
                "the float conceals the docked page"
            );
        });
        cx.dispatch_action(FocusPaneRight);
        cx.dispatch_action(FocusPaneUp);
        cx.update(|window, cx| {
            assert!(
                dock.read(cx).has_keyboard(window, cx),
                "a drawn card stays a target under a float"
            )
        });
    }

    #[gpui::test]
    fn browser_pane_mode_marks_and_zooms_the_card(cx: &mut TestAppContext) {
        use super::super::view::tests::{isolated, workspace_window};
        use super::super::{
            ClosePane, ExitPaneMode, FocusPaneRight, ResizePaneLeft, SplitAxis, SplitRight,
            TogglePaneMode, TogglePaneZoom,
        };
        use gpui_kit::{px, size};

        if isolated(
            "features::workspace::stages::tests::browser_pane_mode_marks_and_zooms_the_card",
        ) {
            return;
        }
        let (workspace, mut cx) = workspace_window(cx);
        cx.simulate_resize(size(px(1800.), px(900.)));
        let card = cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| {
                cx.set_global(crate::features::session::InertTestBackend(
                    Default::default(),
                ));
                ws.open_agent_tab(ws.root(), window, cx);
                ws.split(SplitAxis::Horizontal, None, false, window, cx);
                let mut layout = super::card_layout(cx);
                layout.docked = true;
                super::set_card_layout(layout, false, cx);
                ws.open_web("about:blank#card".into(), None, true, window, cx);
                ws.focus_active(window, cx);
                ws.find_stage("1", cx).unwrap().1
            })
        });
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        cx.dispatch_action(TogglePaneMode);
        cx.run_until_parked();
        assert!(cx.debug_bounds("workspace-focused-pane").is_some());
        assert!(cx.debug_bounds("browser-card-marked").is_none());
        let layout = |cx: &mut gpui_kit::VisualTestContext| {
            cx.update(|window, cx| workspace.read(cx).pane_sizes(window))
        };
        let before = layout(&mut cx);

        cx.dispatch_action(FocusPaneRight);
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("workspace-focused-pane").is_none(),
            "the hidden pane loses its highlight"
        );
        assert!(
            cx.debug_bounds("browser-card-marked").is_some(),
            "the marked card shows it"
        );

        cx.dispatch_action(SplitRight);
        cx.dispatch_action(ClosePane);
        cx.dispatch_action(ResizePaneLeft);
        cx.run_until_parked();
        assert_eq!(
            layout(&mut cx),
            before,
            "no pane action on the unrelated pane"
        );

        cx.dispatch_action(TogglePaneZoom);
        cx.run_until_parked();
        cx.update(|_, cx| {
            let ws = workspace.read(cx);
            assert!(card.read(cx).is_maximized(), "z zooms the marked card");
            assert!(ws.tab().unwrap().state.zoomed_pane().is_none());
            assert!(ws.pane_mode, "pane mode stays on");
        });
        cx.dispatch_action(TogglePaneZoom);
        cx.run_until_parked();
        cx.update(|_, cx| assert!(!card.read(cx).is_maximized(), "z restores it"));

        cx.dispatch_action(ExitPaneMode);
        cx.run_until_parked();
        cx.update(|window, cx| assert!(card.read(cx).has_keyboard(window, cx)));
        assert!(cx.debug_bounds("browser-card-marked").is_none());
        assert!(cx.debug_bounds("workspace-focused-pane").is_some());
    }

    /// Pane mode ending any other way (here the window going to the
    /// background) leaves no mark, and pane keys act on panes again.
    #[gpui::test]
    fn browser_pane_mode_exit_without_esc_clears_the_mark(cx: &mut TestAppContext) {
        use super::super::view::tests::{isolated, workspace_window};
        use super::super::{ClosePane, FocusPaneRight, SplitAxis, SplitRight, TogglePaneMode};
        use gpui_kit::{px, size};

        if isolated(
            "features::workspace::stages::tests::browser_pane_mode_exit_without_esc_clears_the_mark",
        ) {
            return;
        }
        let (workspace, mut cx) = workspace_window(cx);
        cx.simulate_resize(size(px(1800.), px(900.)));
        let card = cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| {
                cx.set_global(crate::features::session::InertTestBackend(
                    Default::default(),
                ));
                ws.open_agent_tab(ws.root(), window, cx);
                ws.split(SplitAxis::Horizontal, None, false, window, cx);
                let mut layout = super::card_layout(cx);
                layout.docked = true;
                super::set_card_layout(layout, false, cx);
                ws.open_web("about:blank#card".into(), None, true, window, cx);
                ws.focus_active(window, cx);
                ws.find_stage("1", cx).unwrap().1
            })
        });
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        cx.dispatch_action(TogglePaneMode);
        cx.dispatch_action(FocusPaneRight);
        cx.run_until_parked();
        assert!(cx.update(|_, cx| card.read(cx).pane_mode_marked()));

        cx.deactivate_window();
        cx.run_until_parked();
        let leaves = |cx: &mut gpui_kit::VisualTestContext| {
            cx.update(|_, cx| workspace.read(cx).tab().unwrap().leaves().len())
        };
        cx.update(|_, cx| {
            assert!(!workspace.read(cx).pane_mode);
            assert!(
                !card.read(cx).pane_mode_marked(),
                "no mark survives the mode"
            );
        });
        assert!(cx.debug_bounds("browser-card-marked").is_none());
        cx.update(|window, _| window.activate_window());
        cx.dispatch_action(SplitRight);
        assert_eq!(leaves(&mut cx), 3, "split works again");
        cx.dispatch_action(ClosePane);
        assert_eq!(leaves(&mut cx), 2, "close works again");

        // A mark is only pane mode's: outside it, it never blocks a pane key.
        cx.update(|_, cx| card.update(cx, |card, cx| card.set_pane_mode_marked(true, cx)));
        cx.dispatch_action(SplitRight);
        assert_eq!(leaves(&mut cx), 3, "a stale mark is ignored");
    }

    /// The production binding: a page added with `add_stage`, its native
    /// monitor called back by AppKit (possibly while the app is mid-update),
    /// takes the prefix at once and enters its own workspace's leader later,
    /// with that card as the source.
    #[cfg(target_os = "macos")]
    #[gpui::test]
    fn browser_page_leader_enters_its_own_workspace_later(cx: &mut TestAppContext) {
        use super::super::view::tests::{isolated, workspace_window};
        use gpui_kit::Modifiers;

        if isolated(
            "features::workspace::stages::tests::browser_page_leader_enters_its_own_workspace_later",
        ) {
            return;
        }
        let (workspace, mut cx) = workspace_window(cx);
        let (agent, card) = cx.update(|window, cx| {
            crate::app::bind_keys_from(gentle_core::keymap::parse("{}"), cx);
            workspace.update(cx, |ws, cx| {
                cx.set_global(crate::features::session::InertTestBackend(
                    Default::default(),
                ));
                ws.open_agent_tab(ws.root(), window, cx);
                let agent = ws.panes[&ws.focused_pane().unwrap()].item.focus.clone();
                ws.open_web("about:blank#page".into(), None, true, window, cx);
                (agent, ws.find_stage("1", cx).unwrap().1)
            })
        });
        // An inactive window cancels the guide.
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        let ctrl = Modifiers {
            control: true,
            ..Default::default()
        };
        cx.update(|window, cx| {
            window.focus(&agent, cx);
            assert!(!card.read(cx).press_in_page(Modifiers::default(), "a", cx));
            assert!(
                card.read(cx).press_in_page(ctrl, " ", cx),
                "the prefix is taken"
            );
            assert!(workspace.read(cx).leader.is_none(), "entering waits");
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| {
                assert!(ws.leader.is_some(), "its workspace's leader");
                ws.cancel_leader(window, cx);
            });
            assert!(
                card.read(cx).has_keyboard(window, cx),
                "the card is the source"
            );
        });
    }

    /// The second key after a leader pressed in a page resolves against the
    /// keymap the app really binds (`bind_keys_from`), a `keymap.json` leader
    /// and a user binding with a context predicate included.
    #[gpui::test]
    fn browser_leader_from_a_page_resolves_the_real_keymap(cx: &mut TestAppContext) {
        use super::super::SplitAxis;
        use super::super::view::tests::{isolated, workspace_window};
        use gpui_kit::{Keystroke, px, size};

        if isolated(
            "features::workspace::stages::tests::browser_leader_from_a_page_resolves_the_real_keymap",
        ) {
            return;
        }
        let (workspace, mut cx) = workspace_window(cx);
        cx.simulate_resize(size(px(1800.), px(900.)));
        let (left, right, top, bottom) = cx.update(|window, cx| {
            let user = gentle_core::keymap::parse(
                r#"{"leader":"ctrl-a","bindings":[
                    {"keys":"ctrl-a y","action":"gentle::FocusPaneUp","context":"Root > GentleWorkspace > BrowserCard"}
                ]}"#,
            );
            assert!(user.errors.is_empty(), "{:?}", user.errors);
            let messages = crate::app::bind_keys_from(user, cx);
            // Only the note that ctrl-a now leads instead of a text field's key.
            assert!(
                messages.iter().all(|m| !m.contains("bindings[")),
                "{messages:?}"
            );
            workspace.update(cx, |ws, cx| {
                super::super::leader::watch_leader_keys(cx.weak_entity(), cx).detach();
                cx.set_global(crate::features::session::InertTestBackend(
                    Default::default(),
                ));
                ws.open_agent_tab(ws.root(), window, cx);
                let left = ws.panes[&ws.focused_pane().unwrap()].item.focus.clone();
                ws.split(SplitAxis::Horizontal, None, false, window, cx);
                let right = ws.panes[&ws.focused_pane().unwrap()].item.focus.clone();
                let mut layout = super::card_layout(cx);
                layout.docked = true;
                super::set_card_layout(layout, false, cx);
                ws.open_web("about:blank#top".into(), None, true, window, cx);
                ws.open_web("about:blank#bottom".into(), None, true, window, cx);
                (
                    left,
                    right,
                    ws.find_stage("1", cx).unwrap().1,
                    ws.find_stage("2", cx).unwrap().1,
                )
            })
        });
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        let chord = |cx: &mut gpui_kit::VisualTestContext,
                     page: &Entity<super::BrowserPanel>,
                     key: &str| {
            cx.update(|window, cx| {
                window.focus(&left, cx);
                let prefix = Keystroke::parse("ctrl-a").unwrap();
                workspace.update(cx, |ws, cx| {
                    assert!(ws.start_browser_leader(page, &prefix, window, cx));
                });
            });
            cx.simulate_keystrokes(key);
            cx.run_until_parked();
        };
        let keyboard = |cx: &mut gpui_kit::VisualTestContext,
                        page: &Entity<super::BrowserPanel>| {
            cx.update(|window, cx| page.read(cx).has_keyboard(window, cx))
        };

        chord(&mut cx, &top, "l");
        assert!(keyboard(&mut cx, &top), "l: the dock edge keeps the card");
        chord(&mut cx, &top, "j");
        assert!(keyboard(&mut cx, &bottom), "j");
        chord(&mut cx, &bottom, "k");
        assert!(keyboard(&mut cx, &top), "k");
        chord(&mut cx, &top, "h");
        cx.update(|window, _| assert!(right.is_focused(window), "h"));
        chord(&mut cx, &bottom, "y");
        assert!(
            keyboard(&mut cx, &top),
            "a keymap.json binding in a card context"
        );
        chord(&mut cx, &bottom, "z");
        cx.update(|_, cx| assert!(bottom.read(cx).is_maximized(), "z"));
        cx.update(|_, cx| bottom.update(cx, |page, cx| page.restore(cx)));
        cx.run_until_parked();
        chord(&mut cx, &top, "space");
        cx.update(|_, cx| {
            let ws = workspace.read(cx);
            assert!(ws.pane_mode, "space");
            assert!(top.read(cx).pane_mode_marked(), "space starts on the card");
        });
    }

    /// macOS hands the leader pressed inside a page to the workspace with
    /// its card as the source; the choice acts from that card even though
    /// another pane held GPUI focus.
    #[gpui::test]
    fn browser_leader_from_a_page_acts_from_its_card(cx: &mut TestAppContext) {
        use super::super::view::tests::{isolated, workspace_window};
        use super::super::{
            FocusPaneDown, FocusPaneLeft, FocusPaneRight, SplitAxis, TogglePaneMode, TogglePaneZoom,
        };
        use gpui_kit::{KeyBinding, Keystroke, px, size};

        if isolated(
            "features::workspace::stages::tests::browser_leader_from_a_page_acts_from_its_card",
        ) {
            return;
        }
        let (workspace, mut cx) = workspace_window(cx);
        cx.simulate_resize(size(px(1800.), px(900.)));
        let (left, right, top, bottom) = cx.update(|window, cx| {
            cx.bind_keys([
                KeyBinding::new("ctrl-space h", FocusPaneLeft, None),
                KeyBinding::new("ctrl-space j", FocusPaneDown, None),
                KeyBinding::new("ctrl-space l", FocusPaneRight, None),
                KeyBinding::new("ctrl-space z", TogglePaneZoom, None),
                KeyBinding::new("ctrl-space space", TogglePaneMode, None),
            ]);
            workspace.update(cx, |ws, cx| {
                super::super::leader::watch_leader_keys(cx.weak_entity(), cx).detach();
                cx.set_global(crate::features::session::InertTestBackend(
                    Default::default(),
                ));
                ws.open_agent_tab(ws.root(), window, cx);
                let left = ws.panes[&ws.focused_pane().unwrap()].item.focus.clone();
                ws.split(SplitAxis::Horizontal, None, false, window, cx);
                let right = ws.panes[&ws.focused_pane().unwrap()].item.focus.clone();
                let mut layout = super::card_layout(cx);
                layout.docked = true;
                super::set_card_layout(layout, false, cx);
                ws.open_web("about:blank#top".into(), None, true, window, cx);
                ws.open_web("about:blank#bottom".into(), None, true, window, cx);
                (
                    left,
                    right,
                    ws.find_stage("1", cx).unwrap().1,
                    ws.find_stage("2", cx).unwrap().1,
                )
            })
        });
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        // The page's native monitor: GPUI focus is on the left pane.
        let from_page = |cx: &mut gpui_kit::VisualTestContext,
                         page: &Entity<super::BrowserPanel>| {
            cx.update(|window, cx| {
                window.focus(&left, cx);
                let prefix = Keystroke::parse("ctrl-space").unwrap();
                workspace.update(cx, |ws, cx| {
                    assert!(ws.start_browser_leader(page, &prefix, window, cx));
                });
            });
        };

        from_page(&mut cx, &top);
        cx.simulate_keystrokes("l");
        cx.update(|window, cx| {
            assert!(
                top.read(cx).has_keyboard(window, cx) && !right.is_focused(window),
                "l at the dock edge stays on the source card"
            )
        });
        from_page(&mut cx, &top);
        cx.simulate_keystrokes("j");
        cx.update(|window, cx| assert!(bottom.read(cx).has_keyboard(window, cx), "j"));
        from_page(&mut cx, &bottom);
        cx.simulate_keystrokes("z");
        cx.update(|_, cx| assert!(bottom.read(cx).is_maximized(), "z zooms the source"));
        cx.update(|_, cx| bottom.update(cx, |page, cx| page.restore(cx)));
        cx.run_until_parked();

        from_page(&mut cx, &top);
        cx.simulate_keystrokes("space");
        cx.run_until_parked();
        cx.update(|_, cx| {
            let ws = workspace.read(cx);
            assert!(ws.pane_mode);
            assert_eq!(
                ws.pane_mode_card(cx).map(|card| card.entity_id()),
                Some(top.entity_id()),
                "pane mode starts on the source card"
            );
        });
        cx.dispatch_action(FocusPaneDown);
        cx.run_until_parked();
        cx.update(|_, cx| assert!(bottom.read(cx).pane_mode_marked(), "and moves from it"));
    }

    #[gpui::test]
    fn reordering_the_browser_dock_moves_live_pages_only(cx: &mut TestAppContext) {
        use super::super::view::tests::{isolated, workspace_window};
        use super::{card_layout, set_card_layout};
        use gpui_kit::{Modifiers, MouseButton, VisualTestContext, point, px, size};

        if isolated(
            "features::workspace::stages::tests::reordering_the_browser_dock_moves_live_pages_only",
        ) {
            return;
        }
        let (workspace, mut cx) = workspace_window(cx);
        // Leave the bottom header above the floating sibling's 380 px card.
        cx.simulate_resize(size(px(1600.), px(1400.)));
        let (tabs, panels) = cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| {
                for (i, (docked, shown)) in [
                    (true, true),
                    (true, false),
                    (false, true),
                    (true, true),
                    (true, true),
                ]
                .into_iter()
                .enumerate()
                {
                    let mut layout = card_layout(cx);
                    layout.docked = docked;
                    set_card_layout(layout, false, cx);
                    ws.open_web(format!("about:blank#{i}"), None, shown, window, cx);
                }
                let panels: Vec<_> = (1..=5)
                    .map(|i| {
                        let (_, panel) = ws.find_stage(&i.to_string(), cx).unwrap();
                        (panel.entity_id(), panel.read(cx).surface().entity_id())
                    })
                    .collect();
                (ws.browser_tabs(cx), panels)
            })
        });
        cx.run_until_parked();
        // GPUI's test inspector accepts static selector names; allocate one per test card.
        let selectors: Vec<&'static str> = panels
            .iter()
            .map(|(panel, _)| {
                let name: &'static str =
                    Box::leak(format!("browser-dock-grip-{}", panel.as_u64()).into_boxed_str());
                name
            })
            .collect();
        let grip = |cx: &mut VisualTestContext, i: usize| {
            cx.debug_bounds(selectors[i]).map(|bounds| bounds.center())
        };
        assert!(grip(&mut cx, 1).is_none(), "hidden page");
        assert!(grip(&mut cx, 2).is_none(), "floating page");
        let slots = [0, 3, 4].map(|i| grip(&mut cx, i).expect("docked browser drag handle"));
        for (from, to, order) in [(0, 2, [3, 4, 0]), (2, 0, [0, 3, 4])] {
            let start = slots[from];
            let end = slots[to];
            cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
            cx.simulate_mouse_move(
                point(start.x + px(8.), start.y),
                Some(MouseButton::Left),
                Modifiers::none(),
            );
            cx.run_until_parked();
            cx.simulate_mouse_move(end, Some(MouseButton::Left), Modifiers::none());
            cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::none());
            cx.run_until_parked();
            assert_eq!(order.map(|i| grip(&mut cx, i).unwrap()), slots);
            cx.update(|_, cx| {
                let ws = workspace.read(cx);
                assert_eq!(
                    ws.browser_tabs(cx),
                    tabs,
                    "tab numbering, URLs and visibility stay put"
                );
                for (i, expected) in panels.iter().enumerate() {
                    let (_, panel) = ws.find_stage(&(i + 1).to_string(), cx).unwrap();
                    assert_eq!(
                        (panel.entity_id(), panel.read(cx).surface().entity_id()),
                        *expected
                    );
                }
            });
        }
    }

    #[gpui::test]
    fn browser_pane_moves_the_same_numbered_page_into_the_focused_split(cx: &mut TestAppContext) {
        use super::super::view::tests::{isolated, workspace_window};
        use super::super::{PaneDirection, PaneKind, PaneTree, SplitAxis};
        use gpui_kit::{Modifiers, px, size};

        if isolated(
            "features::workspace::stages::tests::browser_pane_moves_the_same_numbered_page_into_the_focused_split",
        ) {
            return;
        }
        let (workspace, mut cx) = workspace_window(cx);
        cx.simulate_resize(size(px(1800.), px(900.)));
        let (sibling, host, panel, surface, tabs) = cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| {
                cx.set_global(crate::features::session::InertTestBackend(
                    Default::default(),
                ));
                ws.open_agent_tab(ws.root(), window, cx);
                let sibling = ws.focused_pane().unwrap();
                ws.split(SplitAxis::Horizontal, None, false, window, cx);
                let host = ws.focused_pane().unwrap();
                ws.open_web("about:blank#hidden".into(), None, false, window, cx);
                ws.open_web("about:blank#shown".into(), Some(host), true, window, cx);
                let (_, panel) = ws.find_stage("2", cx).unwrap();
                (
                    sibling,
                    host,
                    panel.entity_id(),
                    panel.read(cx).surface().entity_id(),
                    ws.browser_tabs(cx),
                )
            })
        });
        cx.run_until_parked();
        let promote = cx
            .debug_bounds("browser-to-pane")
            .expect("split action in the browser header");
        cx.simulate_click(promote.center(), Modifiers::none());
        cx.run_until_parked();
        cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| {
                let pane = ws.focused_pane().unwrap();
                assert_eq!(ws.tab().unwrap().leaves(), [sibling, host, pane]);
                assert_eq!(ws.panes[&pane].item.view.entity_id(), panel);
                assert!(ws.panes[&pane].item.focus.is_focused(window));
                assert_eq!(ws.browser_tabs(cx), tabs);
                assert!(ws.visible_browser_dock(cx).is_empty());
                assert_eq!(ws.floating_stages(cx), 0);
                let before = ws.pane_sizes(window);
                let PaneTree::Split { second, .. } = ws.tab().unwrap().built_tree().unwrap() else {
                    panic!("lost original split")
                };
                let direction = match second.as_ref() {
                    PaneTree::Split {
                        axis: SplitAxis::Horizontal,
                        ..
                    } => PaneDirection::Left,
                    PaneTree::Split {
                        axis: SplitAxis::Vertical,
                        ..
                    } => PaneDirection::Up,
                    _ => panic!("expected a split"),
                };
                ws.resize_pane(direction, window, cx);
                assert_eq!(before[0], ws.pane_sizes(window)[0]);
                assert_ne!(before[2], ws.pane_sizes(window)[2]);
                assert_eq!(
                    ws.snapshot(cx).workspaces[0].tabs[0].layout.leaves().len(),
                    2
                );
                ws.open_tab(PaneKind::Agent, ws.root(), None, None, window, cx);
                let other = ws.focused_pane();
                ws.set_stage_shown(2, true, window, cx);
                assert_eq!(ws.focused_pane(), Some(pane));
                ws.activate(1, window, cx);
                ws.set_stage_shown(2, false, window, cx);
                assert_eq!(
                    ws.focused_pane(),
                    other,
                    "hiding a background pane must not switch tabs"
                );
                assert_eq!(ws.spaces[0].tabs[0].leaves(), [sibling, host]);
                let (_, page) = ws.find_stage("2", cx).unwrap();
                assert_eq!(
                    (page.entity_id(), page.read(cx).surface().entity_id()),
                    (panel, surface)
                );
                assert_eq!(ws.browser_tabs(cx)[1]["shown"], false);
                ws.set_stage_shown(2, true, window, cx);
            })
        });
        let click = |cx: &mut gpui_kit::VisualTestContext, selector| {
            cx.run_until_parked();
            let center = cx.debug_bounds(selector).expect(selector).center();
            cx.simulate_click(center, Modifiers::none());
            cx.run_until_parked();
        };
        click(&mut cx, "browser-to-pane");
        click(&mut cx, "browser-dock-toggle");
        cx.update(|_, cx| {
            let ws = workspace.read(cx);
            assert_eq!(ws.tab().unwrap().leaves().len(), 1);
            assert_eq!(ws.visible_browser_dock(cx), [1]);
            let (_, page) = ws.find_stage("2", cx).unwrap();
            assert_eq!(
                (page.entity_id(), page.read(cx).surface().entity_id()),
                (panel, surface)
            );
        });
        click(&mut cx, "browser-to-pane");
        cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| {
                let pane = ws.focused_pane().unwrap();
                ws.activate(0, window, cx);
                ws.reveal_pane(pane, window, cx);
                ws.move_pane_to_new_tab(pane, None, window, cx);
                ws.open_tab(PaneKind::Agent, ws.root(), None, None, window, cx);
                let saved = ws.snapshot(cx);
                assert_eq!(saved.workspaces[0].tabs.len(), 3);
                assert_eq!(
                    saved.workspaces[0].active_tab, 2,
                    "ephemeral tabs do not shift the saved selection"
                );
                ws.activate(0, window, cx);
                ws.close_pane(pane, window, cx);
                assert_eq!(ws.tab().unwrap().leaves(), [sibling, host]);
                assert!(ws.find_stage("2", cx).is_none());
            })
        });
    }

    #[gpui::test]
    fn browser_zoom_restores_each_live_placement(cx: &mut TestAppContext) {
        use super::super::view::tests::{isolated, workspace_window};
        use super::{card_layout, set_card_layout};
        use gpui_kit::{Modifiers, VisualTestContext, px, size};

        if isolated("features::workspace::stages::tests::browser_zoom_restores_each_live_placement")
        {
            return;
        }
        let (workspace, mut cx) = workspace_window(cx);
        cx.simulate_resize(size(px(1800.), px(900.)));
        let (page, surface) = cx.update(|window, cx| {
            window.activate_window();
            cx.set_reduce_motion(true);
            crate::shared::keymap::ensure(|| {
                gentle_core::keymap::template(Some("ctrl-a"), &[], &[])
            })
            .unwrap();
            crate::app::bind_keys(cx);
            workspace.update(cx, |ws, cx| {
                super::super::leader::watch_leader_keys(cx.weak_entity(), cx).detach();
                cx.set_global(crate::features::session::InertTestBackend(
                    Default::default(),
                ));
                ws.open_agent_tab(ws.root(), window, cx);
                set_card_layout(
                    gentle_core::browser::CardLayout {
                        docked: true,
                        ..card_layout(cx)
                    },
                    false,
                    cx,
                );
                ws.open_web("about:blank#first".into(), None, true, window, cx);
                ws.open_web("about:blank#second".into(), None, true, window, cx);
                let page = ws.find_stage("2", cx).unwrap().1;
                let surface = page.read(cx).surface().entity_id();
                (page, surface)
            })
        });
        let id = page.entity_id().as_u64();
        let selector: &'static str = Box::leak(format!("browser-zoom-{id}").into_boxed_str());
        let click = |cx: &mut VisualTestContext, name| {
            cx.run_until_parked();
            let at = cx.debug_bounds(name).expect(name).center();
            cx.simulate_click(at, Modifiers::none());
            cx.run_until_parked();
        };
        for placement in ["dock", "floating", "pane"] {
            cx.run_until_parked();
            let before = cx
                .debug_bounds(selector)
                .expect("zoom action on the selected page");
            let (layout, tree, order) = workspace.read_with(&cx, |ws, cx| {
                (
                    card_layout(cx).to_json(),
                    ws.tab().unwrap().built_tree().cloned(),
                    ws.visible_browser_dock(cx),
                )
            });
            click(&mut cx, selector);
            let after = cx.debug_bounds(selector).expect("restore action");
            assert_ne!(before, after, "{placement} should expand");
            assert!(!page.read_with(&cx, |p, cx| p.surface().read(cx).is_covered()));
            if placement == "pane" {
                // The tree caches promoted views. Dismissing a header tooltip
                // must still free the idle page without another pane update.
                let settle_tip = |cx: &mut VisualTestContext| {
                    cx.executor()
                        .advance_clock(std::time::Duration::from_secs(2));
                    cx.run_until_parked();
                };
                cx.simulate_mouse_move(after.center(), None, Modifiers::none());
                settle_tip(&mut cx);
                assert!(page.read_with(&cx, |p, cx| p.surface().read(cx).is_covered()));
                cx.simulate_mouse_move(gpui_kit::point(px(0.), px(0.)), None, Modifiers::none());
                settle_tip(&mut cx);
                assert!(!page.read_with(&cx, |p, cx| p.surface().read(cx).is_covered()));
            }
            assert!(
                workspace.read_with(&cx, |ws, _| ws.web_shown.is_empty()),
                "agent page must not cover the browser"
            );
            cx.simulate_keystrokes("ctrl-a z");
            cx.run_until_parked();
            assert_eq!(
                cx.debug_bounds(selector),
                Some(before),
                "restore {placement}"
            );
            workspace.read_with(&cx, |ws, cx| {
                assert_eq!(ws.tab().unwrap().built_tree(), tree.as_ref());
                assert_eq!(ws.visible_browser_dock(cx), order);
                assert_eq!(card_layout(cx).to_json(), layout);
                assert_eq!(
                    ws.find_stage("2", cx)
                        .unwrap()
                        .1
                        .read(cx)
                        .surface()
                        .entity_id(),
                    surface
                );
            });
            // Zoom from the restored card's keyboard as well, then leave it
            // via a tab switch, Hide, or Close rather than the restore action.
            cx.simulate_keystrokes("ctrl-a z");
            cx.run_until_parked();
            assert_eq!(cx.debug_bounds(selector), Some(after));
            cx.update(|window, cx| {
                workspace.update(cx, |ws, cx| match placement {
                    "dock" => ws.open_agent_tab(ws.root(), window, cx),
                    "floating" => ws.set_stage_shown(2, false, window, cx),
                    _ => ws.remove_stage(2, window, cx),
                })
            });
            cx.run_until_parked();
            assert!(workspace.read_with(&cx, |ws, _| !ws.web_shown.is_empty()));
            cx.update(|window, cx| {
                workspace.update(cx, |ws, cx| match placement {
                    "dock" => {
                        assert!(!page.read(cx).is_maximized());
                        ws.activate(0, window, cx);
                        ws.set_stage_shown(1, false, window, cx);
                    }
                    "floating" => {
                        ws.set_stage_shown(2, true, window, cx);
                        assert!(!page.read(cx).is_maximized());
                        ws.promote_browser(&page, window, cx);
                        assert!(
                            ws.tab_mut()
                                .unwrap()
                                .built_tree_mut()
                                .unwrap()
                                .set_ratio(&[], 0.39)
                        );
                    }
                    _ => assert!(ws.find_stage("2", cx).is_none()),
                })
            });
            if placement == "dock" {
                click(&mut cx, "browser-dock-toggle");
            }
        }
    }

    fn canvas_opened(workspace: &Entity<Workspace>, window: &mut Window, cx: &mut App) {
        let notice = CanvasNotice::Open {
            url: CANVAS.into(),
            refreshed: false,
        };
        workspace.update(cx, |w, cx| w.show_design_canvas(notice, 1, window, cx));
    }

    fn gentle_open(workspace: &Entity<Workspace>, url: &str, window: &mut Window, cx: &mut App) {
        workspace.update(cx, |w, cx| {
            w.open_agent_page(url.into(), Some(1), false, window, cx)
        });
    }

    fn browser_open(workspace: &Entity<Workspace>, window: &mut Window, cx: &mut App) {
        let (reply, _answer) = std::sync::mpsc::channel();
        let op = serde_json::json!({"op": "open", "url": CANVAS, "name": "gentle-design"});
        workspace.update(cx, |w, cx| w.browser_request(op, reply, window, cx));
    }

    /// What the agent in the bug report did: the design tool opened the
    /// canvas, then it ran `gentle-open` on its URL twice and `gentle-browser
    /// open --name gentle-design` on it. One card, the design one, which the
    /// agent now drives; nothing went outside the app.
    #[gpui::test]
    fn one_card_per_page_whoever_opens_it(cx: &mut TestAppContext) {
        with_workspace(cx, |workspace, window, cx| {
            canvas_opened(workspace, window, cx);
            gentle_open(workspace, CANVAS, window, cx);
            gentle_open(workspace, CANVAS.trim_end_matches('/'), window, cx);
            browser_open(workspace, window, cx);
            let workspace = workspace.read(cx);
            assert_eq!(workspace.stages.len(), 1);
            let panel = workspace.stages[0].panel.read(cx);
            assert!(panel.is_design());
            assert!(panel.is_driven());
            assert_eq!(panel.name(), Some("gentle-design"));
            assert!(workspace.opened_outside.is_empty());
        });
    }

    /// The physical prefix came from this page, not the last GPUI field.
    #[gpui::test]
    fn browser_pane_leader_restores_its_source(cx: &mut TestAppContext) {
        with_workspace(cx, |workspace, window, cx| {
            use gpui_kit::{KeyBinding, Keystroke};
            cx.bind_keys([KeyBinding::new("ctrl-space h", super::FocusPaneLeft, None)]);
            let panel = cx.new(|cx| super::BrowserPanel::new(CANVAS.into(), None, cx));
            workspace.update(cx, |ws, cx| {
                ws.add_stage(panel.clone(), None, true, window, cx);
                let other = Keystroke::parse("ctrl-b").unwrap();
                let prefix = Keystroke::parse("ctrl-space").unwrap();
                assert!(!ws.start_browser_leader(&panel, &other, window, cx));
                assert!(ws.leader.is_none());
                assert!(ws.start_browser_leader(&panel, &prefix, window, cx));
                assert!(ws.pane_mode_focus.is_focused(window));
                ws.cancel_leader(window, cx);
                assert!(panel.read(cx).has_keyboard(window, cx));
            });
        });
    }

    /// The other order: `gentle-open` first, then the canvas notice. The
    /// card becomes the design card instead of getting a twin.
    #[gpui::test]
    fn the_canvas_takes_the_card_already_on_its_page(cx: &mut TestAppContext) {
        with_workspace(cx, |workspace, window, cx| {
            gentle_open(workspace, CANVAS, window, cx);
            canvas_opened(workspace, window, cx);
            gentle_open(workspace, "http://localhost:3000/", window, cx);
            let workspace = workspace.read(cx);
            assert_eq!(workspace.stages.len(), 2);
            assert!(workspace.stages[0].panel.read(cx).is_design());
            assert!(!workspace.stages[1].panel.read(cx).is_design());
            assert!(workspace.opened_outside.is_empty());
        });
    }

    /// Inside the app a new open of the URL already shown leaves the card
    /// as it is: no second card, nothing outside.
    #[gpui::test]
    fn a_reopen_keeps_the_card_inside_the_app(cx: &mut TestAppContext) {
        with_workspace(cx, |workspace, window, cx| {
            canvas_opened(workspace, window, cx);
            let reopen = CanvasNotice::Reopen { url: CANVAS.into() };
            workspace.update(cx, |w, cx| w.show_design_canvas(reopen, 1, window, cx));
            let workspace = workspace.read(cx);
            assert_eq!(workspace.stages.len(), 1);
            assert!(workspace.opened_outside.is_empty());
        });
    }

    /// "In my browser": the open, the closed tab's open again, a refresh and
    /// the two reports of one open, as `show_design_canvas` decides them
    /// before starting the browser.
    #[test]
    fn the_canvas_opens_outside_on_every_new_open_only() {
        let mut outside = gentle_core::web_browsers::OutsideCanvas::default();
        let start = std::time::Instant::now();
        let mut opens = |canvas: CanvasNotice, after: std::time::Duration| {
            super::opens_outside(&canvas) && outside.opens(CANVAS, start + after)
        };
        let open = || CanvasNotice::Open {
            url: CANVAS.into(),
            refreshed: false,
        };
        let second = std::time::Duration::from_secs(1);
        assert!(opens(open(), std::time::Duration::ZERO));
        // The `notify` text and the result of that same open.
        assert!(!opens(open(), second / 10));
        // A refresh reloads the tab that shows it.
        let refresh = CanvasNotice::Open {
            url: CANVAS.into(),
            refreshed: true,
        };
        assert!(!opens(refresh, second * 10));
        // The tab was closed (no page connected): the next open reopens it.
        let reopen = || CanvasNotice::Reopen { url: CANVAS.into() };
        assert!(opens(reopen(), second * 20));
        assert!(opens(open(), second * 30));
        assert!(!opens(CanvasNotice::Stopped, second * 40));
    }
}
