//! Keybinding action handlers.

use super::*;

impl Workspace {
    /// A file pane's preview followed a link to another Markdown file: show
    /// it in that pane, or beside it while the pane has unsaved edits.
    pub(super) fn on_show_in_pane(
        &mut self,
        action: &ShowInPane,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self
            .panes
            .iter()
            .find(|(_, pane)| pane.item.view.entity_id() == action.pane)
            .map(|(id, _)| *id)
        else {
            return;
        };
        let unsaved = self.panes[&id]
            .item
            .unsaved
            .as_ref()
            .is_some_and(|probe| probe(cx));
        let Some(factory) = PaneFactories::get(cx).file.filter(|_| !unsaved) else {
            self.open_file_beside(action.path.clone(), window, cx);
            return;
        };
        let item = factory(action.path.clone(), window, cx);
        if let Some(pane) = self.panes.get_mut(&id) {
            pane.item = item;
            pane.cwd = action
                .path
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_default();
            pane.path = Some(action.path.clone());
            pane.sync_chrome(cx);
        }
        self.focus_pane(id, window, cx);
        self.schedule_save(cx);
        cx.notify();
    }

    pub(super) fn on_new_tab(&mut self, _: &NewTab, window: &mut Window, cx: &mut Context<Self>) {
        if self.ask_for_workspace(window, cx) {
            return;
        }
        let cwd = self.active_cwd(cx);
        self.open_tab(PaneKind::Agent, cwd, None, None, window, cx);
    }

    pub(super) fn on_new_terminal_tab(
        &mut self,
        _: &NewTerminalTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.ask_for_workspace(window, cx) || self.open_remote_terminal(false, window, cx) {
            return;
        }
        let cwd = self.active_cwd(cx);
        self.open_tab(PaneKind::Terminal, cwd, None, None, window, cx);
    }

    /// Remote access opened one of another machine's sessions: a tab of the
    /// shown workspace follows it, until it is closed. It is never saved.
    /// One of this machine's opens as a local tab on its agent, in the
    /// workspace whose folder holds the session's (where the sidebar lists
    /// it), else in a new workspace on its folder.
    pub(super) fn on_open_remote_session(
        &mut self,
        action: &crate::features::remote::OpenSession,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_relay_session(action.0.clone(), false, window, cx);
    }

    pub(super) fn open_relay_session(
        &mut self,
        at: crate::features::remote::SessionRef,
        attach_only: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A session already followed by a tab shows that tab: a second one
        // would be refused by its machine.
        if let Some(pane) = self.remote_session_pane(&at.machine, &at.session, cx) {
            self.close_overlay(window, cx);
            self.reveal_pane(pane, window, cx);
            return;
        }
        let here = at.machine == gentle_core::remote_machines::THIS_MACHINE;
        let listed_cwd = here
            .then(|| {
                let remote = crate::features::remote::get(cx)?;
                let machine = remote
                    .machines()
                    .iter()
                    .find(|m| m.saved.is_this_machine())?;
                let listed = machine.sessions.iter().find(|s| s.id == at.session)?;
                listed.cwd.clone()
            })
            .flatten();
        match self.workspace_holding(listed_cwd.as_deref()) {
            Some(index) if index != self.current => self.switch_workspace(index, window, cx),
            Some(_) => {}
            None => {
                if let Some(cwd) = &listed_cwd {
                    self.show_folder(PathBuf::from(cwd), window, cx);
                }
            }
        }
        if self.ask_for_workspace(window, cx) {
            return;
        }
        let cwd = listed_cwd.map_or_else(|| self.root(), PathBuf::from);
        let session = if here && !attach_only {
            cx.new(|cx| SessionView::new_served(cwd.clone(), at.session, window, cx))
        } else {
            // An assignment is already bound to this exact server session.
            // Use the ordinary attach path even on this machine: a local
            // launch tab can start a different agent if its listing is stale.
            cx.new(|cx| SessionView::new_remote(cwd.clone(), at, window, cx))
        };
        let pane = self.agent_pane(session, cwd, None, window, cx);
        self.close_overlay(window, cx);
        self.push_pane_tab(pane, window, cx);
    }

    pub(super) fn on_new_canvas_tab(
        &mut self,
        _: &NewCanvasTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.ask_for_workspace(window, cx) {
            return;
        }
        let cwd = self.active_cwd(cx);
        self.open_tab(PaneKind::Canvas, cwd, None, None, window, cx);
    }

    pub(super) fn on_close_tab(
        &mut self,
        _: &CloseTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(active) = self.space().map(|space| space.active) else {
            return;
        };
        self.close_tab(active, window, cx);
    }

    pub(super) fn on_activate_tab1(
        &mut self,
        _: &ActivateTab1,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.activate_drawn(0, window, cx);
    }

    pub(super) fn on_activate_tab2(
        &mut self,
        _: &ActivateTab2,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.activate_drawn(1, window, cx);
    }

    pub(super) fn on_activate_tab3(
        &mut self,
        _: &ActivateTab3,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.activate_drawn(2, window, cx);
    }

    pub(super) fn on_activate_tab4(
        &mut self,
        _: &ActivateTab4,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.activate_drawn(3, window, cx);
    }

    pub(super) fn on_activate_tab5(
        &mut self,
        _: &ActivateTab5,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.activate_drawn(4, window, cx);
    }

    pub(super) fn on_activate_tab6(
        &mut self,
        _: &ActivateTab6,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.activate_drawn(5, window, cx);
    }

    pub(super) fn on_activate_tab7(
        &mut self,
        _: &ActivateTab7,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.activate_drawn(6, window, cx);
    }

    pub(super) fn on_activate_tab8(
        &mut self,
        _: &ActivateTab8,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.activate_drawn(7, window, cx);
    }

    /// Go to tab 9: the last tab (9 only when there are nine or more).
    pub(super) fn on_activate_tab9(
        &mut self,
        _: &ActivateTab9,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let last = self.space().map_or(0, |s| s.tabs.len()).saturating_sub(1);
        self.activate_drawn(last.min(8), window, cx);
    }

    pub(super) fn on_focus_composer(
        &mut self,
        _: &FocusComposer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // For other pane kinds this focuses the active pane.
        self.focus_active(window, cx);
        // An agent hands the keyboard to a waiting question; this asks for
        // its composer, the pane's own handle.
        if let Some(pane) = self.focused_pane().and_then(|id| self.panes.get(&id))
            && let Some(session) = &pane.session
            && session.read(cx).keyboard_target(cx).is_focused(window)
        {
            pane.item.focus.focus(window, cx);
        }
    }

    pub(super) fn on_focus_files(
        &mut self,
        _: &FocusFiles,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.reveal_right_tool(LayoutTool::Files, window, cx);
        cx.emit(WorkspaceEvent::FocusSidebar(SidebarFocus::Files));
    }

    pub(super) fn on_focus_changes(
        &mut self,
        _: &FocusChanges,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.reveal_right_tool(LayoutTool::Git, window, cx);
        cx.emit(WorkspaceEvent::FocusSidebar(SidebarFocus::Changes));
    }

    pub(super) fn on_next_tab(&mut self, _: &NextTab, window: &mut Window, cx: &mut Context<Self>) {
        self.step_drawn(true, window, cx);
    }

    pub(super) fn on_prev_tab(&mut self, _: &PrevTab, window: &mut Window, cx: &mut Context<Self>) {
        self.step_drawn(false, window, cx);
    }

    pub(super) fn on_next_workspace(
        &mut self,
        _: &NextWorkspace,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.step_workspace(true, window, cx);
    }

    pub(super) fn on_prev_workspace(
        &mut self,
        _: &PrevWorkspace,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.step_workspace(false, window, cx);
    }

    pub(super) fn on_next_agent(
        &mut self,
        _: &NextAgent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.step_agent(true, window, cx);
    }

    pub(super) fn on_prev_agent(
        &mut self,
        _: &PrevAgent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.step_agent(false, window, cx);
    }

    pub(super) fn on_split_right(
        &mut self,
        _: &SplitRight,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.split(SplitAxis::Horizontal, None, false, window, cx);
    }

    /// ⌘D: a new pane tiled Hyprland-style (dwindle), splitting the focused
    /// pane along its longer side.
    pub(super) fn on_tile_pane(
        &mut self,
        _: &TilePane,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.tile(None, window, cx);
    }

    pub(super) fn on_split_down(
        &mut self,
        _: &SplitDown,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.split(SplitAxis::Vertical, None, false, window, cx);
    }

    pub(super) fn on_new_agent_pane(
        &mut self,
        _: &NewAgentPane,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.split_with_kind(PaneKind::Agent, window, cx);
    }

    pub(super) fn on_new_terminal_pane(
        &mut self,
        _: &NewTerminalPane,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.split_with_kind(PaneKind::Terminal, window, cx);
    }

    pub(super) fn on_close_pane(
        &mut self,
        _: &ClosePane,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Pane mode's selection is a card: leave the hidden pane alone.
        if self.pane_mode_card(cx).is_some() {
            return;
        }
        if let Some(pane) = self.focused_pane() {
            self.close_pane(pane, window, cx);
        }
    }

    pub(super) fn on_reopen_closed(
        &mut self,
        _: &ReopenClosed,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.reopen_closed(window, cx);
    }

    pub(super) fn on_focus_next_pane(
        &mut self,
        _: &FocusNextPane,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(next) = self
            .tab()
            .and_then(|t| t.built_tree()?.cycle(&t.focused()?, true))
        {
            self.focus_pane(next, window, cx);
        }
    }

    pub(super) fn on_focus_prev_pane(
        &mut self,
        _: &FocusPrevPane,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(prev) = self
            .tab()
            .and_then(|t| t.built_tree()?.cycle(&t.focused()?, false))
        {
            self.focus_pane(prev, window, cx);
        }
    }

    pub(super) fn on_toggle_sidebar(
        &mut self,
        _: &ToggleSidebar,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.request_sidebar(window, cx);
    }

    /// Compact the vertical tab sidebar to its icon rail, or expand it.
    pub(super) fn on_toggle_compact_sidebar(
        &mut self,
        _: &ToggleCompactSidebar,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_sidebar_compact(cx);
    }

    pub(super) fn request_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sidebar_visible && self.files_sidebar_motion.suspended {
            self.files_sidebar_motion.requested_at = Some(std::time::Instant::now());
            cx.notify();
        } else {
            self.toggle_sidebar(window, cx);
        }
    }

    pub(super) fn on_focus_pane_left(
        &mut self,
        _: &FocusPaneLeft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_neighbour(PaneDirection::Left, window, cx);
    }

    pub(super) fn on_focus_pane_right(
        &mut self,
        _: &FocusPaneRight,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_neighbour(PaneDirection::Right, window, cx);
    }

    pub(super) fn on_focus_pane_up(
        &mut self,
        _: &FocusPaneUp,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_neighbour(PaneDirection::Up, window, cx);
    }

    pub(super) fn on_focus_pane_down(
        &mut self,
        _: &FocusPaneDown,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_neighbour(PaneDirection::Down, window, cx);
    }

    pub(super) fn on_resize_pane_left(
        &mut self,
        _: &ResizePaneLeft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.resize_pane(PaneDirection::Left, window, cx);
    }

    pub(super) fn on_resize_pane_right(
        &mut self,
        _: &ResizePaneRight,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.resize_pane(PaneDirection::Right, window, cx);
    }

    pub(super) fn on_resize_pane_up(
        &mut self,
        _: &ResizePaneUp,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.resize_pane(PaneDirection::Up, window, cx);
    }

    pub(super) fn on_resize_pane_down(
        &mut self,
        _: &ResizePaneDown,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.resize_pane(PaneDirection::Down, window, cx);
    }

    pub(super) fn on_split_left(
        &mut self,
        _: &SplitLeft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.split(SplitAxis::Horizontal, None, true, window, cx);
    }

    pub(super) fn on_split_up(&mut self, _: &SplitUp, window: &mut Window, cx: &mut Context<Self>) {
        self.split(SplitAxis::Vertical, None, true, window, cx);
    }

    pub(super) fn on_toggle_pane_mode(
        &mut self,
        _: &TogglePaneMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pane_mode = !self.pane_mode;
        if self.pane_mode {
            self.mark_card_with_keyboard(window, cx);
            self.pane_mode_focus.focus(window, cx);
        } else {
            self.focus_active(window, cx);
        }
        cx.notify();
    }

    pub(super) fn on_exit_pane_mode(
        &mut self,
        _: &ExitPaneMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pane_mode {
            self.pane_mode = false;
            self.focus_active(window, cx);
            cx.notify();
        }
    }

    pub fn toggle_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hiding = self.sidebar_visible;
        self.files_sidebar_motion
            .retarget(self.sidebar_visible, cx.reduce_motion());
        self.sidebar_visible = !self.sidebar_visible;
        if self.sidebar_visible {
            self.files_sidebar_motion.requested_at = Some(std::time::Instant::now());
        }
        self.files_sidebar_motion.suspended = false;
        if hiding {
            // Hiding the panel must not leave focus on an element that is no
            // longer rendered: with it gone, the dispatch path never reaches
            // the workspace and every shortcut dies. Hand focus back to the
            // active pane while the old focus is still on the dispatch tree.
            self.refocus_after_sidebar_hide(window, cx);
        }
        cx.emit(WorkspaceEvent::FilesVisibilityChanged(
            self.files_sidebar_visible(),
        ));
        self.schedule_save(cx);
        cx.notify();
    }

    /// When the right sidebar closes, move focus out of it (if it was inside
    /// any view the sidebar shows) to the active pane. The container's own
    /// focus handle covers every focusable child, present and future.
    fn refocus_after_sidebar_hide(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.right_sidebar_focus.contains_focused(window, cx) {
            self.focus_active(window, cx);
        }
    }

    /// Files and Git only poll while their shared view is visible.
    pub fn files_sidebar_visible(&self) -> bool {
        self.sidebar_visible
            && !self.sidebar_memory_active
            && !self.sidebar_history_active
            && !self.sidebar_agents_active
    }

    pub(super) fn on_open_providers(
        &mut self,
        _: &OpenProviders,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_providers(window, cx);
    }

    /// The file view's header ✕ asks to close the pane showing it.
    pub(super) fn on_close_viewer(
        &mut self,
        action: &CloseViewer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self
            .panes
            .iter()
            .find(|(_, pane)| pane.item.view.entity_id() == action.pane)
            .map(|(id, _)| *id)
        else {
            return;
        };
        self.close_pane(id, window, cx);
    }

    /// The Git pane's file row: what a commit changed in that file, placed
    /// like a preview.
    pub(super) fn on_open_commit_diff(
        &mut self,
        action: &OpenCommitDiff,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(factory) = PaneFactories::get(cx).commit_diff else {
            return;
        };
        let item = factory(action, window, cx);
        let id = self.file_pane(item, action.root.join(&action.path), cx);
        self.place_preview(id, window, cx);
    }

    /// A remote tab's change or commit file: its diff, read on its machine,
    /// placed like a preview. Keyed by no path of this computer's (its path
    /// there isn't one here), so it is never taken for a file here.
    pub(super) fn on_open_machine_diff(
        &mut self,
        action: &crate::features::remote::OpenDiff,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let view = cx.new(|cx| {
            crate::features::files::FileView::machine_diff(
                action.root.clone(),
                action.path.clone(),
                action.commit.clone(),
                window,
                cx,
            )
        });
        self.place_machine_pane(view, window, cx);
    }

    /// A remote tab's file from its Files: shown read-only, read on its
    /// machine, placed like a preview. Keyed by no path of this computer's,
    /// as [`Self::on_open_machine_diff`]'s pane.
    pub(super) fn on_open_machine_file(
        &mut self,
        action: &crate::features::remote::OpenFile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let view = cx.new(|cx| {
            crate::features::files::FileView::machine_file(
                action.root.clone(),
                action.path.clone(),
                window,
                cx,
            )
        });
        self.place_machine_pane(view, window, cx);
    }

    /// Another machine's diff or file `view` as a pane placed like a
    /// preview, with nothing to save.
    fn place_machine_pane(
        &mut self,
        view: Entity<crate::features::files::FileView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title_view = view.clone();
        let item = PaneItem {
            kind: PaneKind::File,
            focus: view.focus_handle(cx),
            view: view.into(),
            title: Rc::new(move |cx: &App| title_view.read(cx).title()),
            unsaved: None,
        };
        let id = self.register_built_pane(item, self.root(), None, cx);
        self.place_preview(id, window, cx);
    }

    /// A new agent tab in `cwd` that starts with `prompt` (Explain with the
    /// agent, in the Git pane).
    pub(super) fn on_ask_agent(
        &mut self,
        action: &AskAgent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_tab(
            PaneKind::Agent,
            action.cwd.clone(),
            Some(action.prompt.clone()),
            None,
            window,
            cx,
        );
    }

    /// A terminal beside the focused pane, in `cwd`.
    pub(super) fn on_open_terminal_at(
        &mut self,
        action: &OpenTerminalAt,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.tile(Some((PaneKind::Terminal, action.cwd.clone())), window, cx);
    }

    /// A terminal beside the focused pane, on another machine in `cwd`
    /// there, as a remote tab's new terminal opens; or why it can't.
    pub(super) fn on_open_machine_terminal(
        &mut self,
        action: &crate::features::remote::OpenTerminal,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let start = crate::features::remote::terminal_machine(&action.machine, &action.name, cx)
            .map(|_| action.cwd.clone());
        let beside = self.focused_pane();
        self.open_terminal_there(&action.machine, start, beside, window, cx);
    }

    pub(super) fn on_close_overlay(
        &mut self,
        _: &CloseOverlay,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match &self.overlay {
            // An install is running: the screen stays until it ends.
            Some((Overlay::Onboarding(view), _)) if view.read(cx).busy() => {}
            Some((Overlay::Welcome(view), _)) if view.read(cx).busy(cx) => {}
            Some(_) => self.close_overlay(window, cx),
            None => {
                if let Some(session) = self.agents_overlay_session(cx) {
                    session.update(cx, |session, cx| session.close_agents_panel(cx));
                    self.focus_active(window, cx);
                    cx.notify();
                } else {
                    cx.propagate();
                }
            }
        }
    }

    pub(super) fn close_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let retry = match &self.overlay {
            Some((Overlay::Onboarding(view), _)) => view.read(cx).usable(),
            Some((Overlay::Welcome(view), _)) => view.read(cx).usable(cx),
            _ => false,
        };
        self.overlay = None;
        if retry {
            self.retry_failed_sessions(window, cx);
        }
        self.focus_active(window, cx);
        cx.notify();
    }

    pub(super) fn on_open_sessions(
        &mut self,
        _: &OpenSessions,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_sessions(window, cx);
    }

    pub(super) fn on_open_palette(
        &mut self,
        _: &OpenPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_palette(Category::All, window, cx);
    }

    /// ⌘, (Ctrl+, elsewhere): Configuration, or closes it when it's open.
    pub(super) fn on_open_settings(
        &mut self,
        _: &OpenSettings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if matches!(self.overlay, Some((Overlay::Settings(_), _))) {
            self.close_overlay(window, cx);
        } else {
            self.open_settings(window, cx);
        }
    }

    pub(super) fn on_open_explorer(
        &mut self,
        _: &OpenExplorer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_explorer(window, cx);
    }

    pub(super) fn on_open_workspaces(
        &mut self,
        _: &OpenWorkspaces,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_palette(Category::Workspaces, window, cx);
    }
}
