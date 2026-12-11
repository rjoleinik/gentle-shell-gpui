//! Machines, under the workspaces: each other machine this computer
//! reaches, how its connection stands, and its sessions on an indent guide.
//! A session opens as a tab of the shown workspace, or shows the tab
//! already following it; a machine's `+` launches an agent or a relay shell.
//! With no other machine the section isn't drawn.
//!
//! This machine's sessions list under Workspaces instead, each once: as
//! the tab that holds it, or, held by none (left running in background;
//! a closed tab's runs on hidden), detached under the workspace
//! whose folder holds its own (`remote_machines::place_sessions`), where
//! opening it gives a tab attached to it and its × stops it.

use super::parts::{INDENT, ROW};
use super::*;
use crate::features::remote::{
    self, MachineState, SavedMachine, SessionRef, StartTerminal, TerminalInfo,
};
use crate::features::terminal::{INITIAL_GRID, TerminalView};
use gentle_core::remote_machines::{self as machines, Placement, SessionStatus, Tone};

/// Whether folders compare without case: the file system doesn't tell
/// `Repo` from `repo` apart.
const IGNORE_CASE: bool = cfg!(any(windows, target_os = "macos"));

/// One of this machine's sessions no tab holds, as the sidebar lists it.
pub(super) struct Detached {
    pub at: SessionRef,
    pub status: Option<SessionStatus>,
    /// Where its agent runs, as its server says.
    pub cwd: Option<String>,
    /// Under which workspace it lists; never [`Placement::Tab`].
    pub placement: Placement,
}

/// A machine's header and matching agents, open panes, and detached shells.
type Listed = (
    SavedMachine,
    MachineState,
    usize,
    Vec<(String, String, Option<SessionStatus>)>,
    Vec<(PaneId, SharedString)>,
    bool,
    Vec<TerminalInfo>,
    bool,
    Option<String>,
);

impl Workspace {
    fn relay_terminal<'a>(&self, pane: PaneId, cx: &'a App) -> Option<(&'a str, &'a TerminalView)> {
        let terminal = self.panes.get(&pane)?.terminal_view()?.read(cx);
        Some((terminal.relay_machine()?, terminal))
    }

    /// Move only a standalone relay terminal's row, and only while its
    /// owner actually has a Machines group. Mixed tabs remain navigable.
    pub(super) fn tab_lists_under_machine(&self, tab: &TabState, cx: &App) -> bool {
        let Some(PaneTree::Leaf(pane)) = tab.built_tree() else {
            return false;
        };
        let Some((owner, _)) = self.relay_terminal(*pane, cx) else {
            return false;
        };
        remote::get(cx).is_some_and(|state| {
            state.machines().iter().any(|machine| {
                machine.saved.fingerprint == owner && machines::in_machines(&machine.saved)
            })
        })
    }

    /// The Machines section, while another machine is saved; while
    /// searching, only the machines and sessions that match.
    pub(super) fn machines_section(&self, cx: &mut Context<Self>) -> Option<Div> {
        let state = remote::get(cx)?;
        let query = self.tab_search.read(cx).value().trim().to_lowercase();
        let found = |text: &str| query.is_empty() || text.to_lowercase().contains(&query);
        let mut open_terminals: HashMap<_, Vec<_>> = HashMap::new();
        for pane in self
            .spaces
            .iter()
            .flat_map(|space| &space.tabs)
            .flat_map(Tab::leaves)
        {
            if let Some((owner, terminal)) = self.relay_terminal(pane, cx) {
                open_terminals
                    .entry(owner)
                    .or_default()
                    .push((pane, terminal));
            }
        }
        let machines: Vec<Listed> = state
            .machines()
            .iter()
            .filter(|machine| machines::in_machines(&machine.saved))
            .filter_map(|machine| {
                let named = found(&machine.saved.name);
                let sessions: Vec<_> = machine
                    .sessions
                    .iter()
                    .filter(|info| named || found(&info.title))
                    .map(|info| (info.id.clone(), info.title.clone(), machine.status(info)))
                    .collect();
                let fingerprint = machine.saved.fingerprint.as_str();
                let open = open_terminals
                    .get(fingerprint)
                    .map_or(&[][..], Vec::as_slice);
                let matching_open: Vec<_> = open
                    .iter()
                    .filter_map(|(pane, _)| {
                        let title = self.pane_title(*pane);
                        (named || found(&title)).then_some((*pane, title))
                    })
                    .collect();
                let detached: Vec<_> = machine
                    .terminals
                    .iter()
                    .flatten()
                    .filter(|info| {
                        !open.iter().any(|(_, terminal)| {
                            terminal.follows_terminal(fingerprint, &info.terminal)
                        })
                    })
                    .collect();
                let total = machine.sessions.len() + open.len() + detached.len();
                let has_terminals = !open.is_empty() || !detached.is_empty();
                let matching_detached: Vec<_> = detached
                    .into_iter()
                    .filter(|info| named || found(&info.cwd) || found(&info.terminal))
                    .cloned()
                    .collect();
                (named
                    || !sessions.is_empty()
                    || !matching_open.is_empty()
                    || !matching_detached.is_empty()
                    || machine
                        .bots
                        .listed
                        .iter()
                        .flatten()
                        .any(|bot| found(&bot.spec.name)))
                .then(|| {
                    (
                        machine.saved.clone(),
                        machine.state.clone(),
                        total,
                        sessions,
                        matching_open,
                        machine.supports_terminals(),
                        matching_detached,
                        has_terminals,
                        machine
                            .terminals_error
                            .clone()
                            .filter(|_| machine.supports_terminals()),
                    )
                })
            })
            .collect();
        if machines.is_empty() {
            return None;
        }
        let mut section = v_flex().gap_px().child(
            h_flex()
                .px_2()
                .pt_3()
                .pb_1()
                .justify_between()
                .child(ui::section_label(language::text(
                    cx,
                    "workspace.machines.section",
                )))
                .child(self.add_machine_action(cx)),
        );
        for (
            ix,
            (
                saved,
                connection,
                total,
                sessions,
                open,
                can_terminal,
                detached,
                has_terminals,
                terminals_error,
            ),
        ) in machines.into_iter().enumerate()
        {
            section = section.child(self.machine_sidebar_row(
                ix,
                &saved,
                &connection,
                total,
                can_terminal,
                cx,
            ));
            let mut guide = v_flex()
                .flex_none()
                .ml(rems(10. / 16.))
                .pl(rems(4. / 16.))
                .border_l_1()
                .border_color(ui::border().opacity(0.6))
                .gap_px();
            if sessions.is_empty() && !has_terminals && connection == MachineState::Connected {
                guide = guide.child(
                    Self::quiet_row(
                        language::text(cx, "workspace.sidebar.no_sessions"),
                        INDENT - 14.,
                    )
                    .debug_selector(|| "machine-no-sessions".into()),
                );
            }
            for (n, (id, title, status)) in sessions.into_iter().enumerate() {
                let at = SessionRef {
                    machine: saved.fingerprint.clone(),
                    machine_name: saved.name.clone(),
                    session: id,
                    title,
                };
                guide =
                    guide.child(self.remote_session_row(format!("{ix}-{n}"), at, status, None, cx));
            }
            for (pane, title) in open {
                guide = guide.child(
                    Self::terminal_row(
                        ("open-relay-terminal", pane).into(),
                        title,
                        self.focused_pane() == Some(pane),
                        move |this, window, cx| this.close_pane(pane, window, cx),
                        cx,
                    )
                    .debug_selector(|| "open-relay-terminal".into())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let attach = this.relay_terminal(pane, cx).and_then(|(owner, terminal)| {
                            if !terminal.can_reattach() {
                                return None;
                            }
                            remote::get(cx)?
                                .machines()
                                .iter()
                                .find(|m| m.saved.fingerprint == owner && m.supports_terminals())?
                                .terminals
                                .as_ref()?
                                .iter()
                                .find(|info| terminal.follows_terminal(owner, &info.terminal))
                                .map(|info| (owner.to_owned(), info.terminal.clone()))
                        });
                        if let Some((owner, id)) = attach {
                            this.open_relay_terminal(
                                &owner,
                                StartTerminal::Attach(id),
                                None,
                                window,
                                cx,
                            );
                        } else {
                            this.reveal_pane(pane, window, cx);
                        }
                    })),
                );
            }
            for info in detached {
                guide = guide.child(self.detached_terminal_row(&saved.fingerprint, info, cx));
            }
            if let Some(why) = terminals_error {
                // One line; the whole reason in its tooltip.
                let text: SharedString =
                    language::text(cx, "workspace.machines.terminal_list_failed")
                        .replace("{}", &why)
                        .into();
                let tip = text.clone();
                guide = guide.child(
                    Self::quiet_row(text.to_string(), INDENT - 14.)
                        .truncate()
                        .id(("machine-terminals-error", ix))
                        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                        .debug_selector(|| "machine-terminals-error".into()),
                );
            }
            let bot_query = if found(&saved.name) { "" } else { &query };
            section =
                section.child(guide.children(self.bots_sidebar(&saved.fingerprint, bot_query, cx)));
        }
        Some(section)
    }

    /// This machine's sessions no tab holds, each with where it lists, in
    /// its server's order.
    pub(super) fn detached_sessions(&self, cx: &App) -> Vec<Detached> {
        let Some(here) = remote::get(cx).and_then(|state| {
            state
                .machines()
                .iter()
                .find(|machine| machine.saved.is_this_machine())
        }) else {
            return Vec::new();
        };
        let open = self.served_here(cx);
        let open: Vec<&str> = open.iter().map(String::as_str).collect();
        let roots = self.space_roots();
        let roots: Vec<&str> = roots.iter().map(String::as_str).collect();
        let listed: Vec<(&str, Option<&str>)> = here
            .sessions
            .iter()
            .map(|info| (info.id.as_str(), info.cwd.as_deref()))
            .collect();
        machines::place_sessions(&listed, &open, &roots, IGNORE_CASE)
            .into_iter()
            .zip(&here.sessions)
            .filter(|(placement, _)| *placement != Placement::Tab)
            .map(|(placement, info)| Detached {
                at: SessionRef {
                    machine: here.saved.fingerprint.clone(),
                    machine_name: here.saved.name.clone(),
                    session: info.id.clone(),
                    title: info.title.clone(),
                },
                status: here.status(info),
                cwd: info.cwd.clone(),
                placement,
            })
            .collect()
    }

    /// Where a session of this machine running in `cwd` lists once no tab
    /// holds it: the workspace whose folder holds `cwd`, if one does.
    pub(in super::super) fn workspace_holding(&self, cwd: Option<&str>) -> Option<usize> {
        let roots = self.space_roots();
        let roots: Vec<&str> = roots.iter().map(String::as_str).collect();
        match machines::place_sessions(&[("", cwd)], &[], &roots, IGNORE_CASE)[..] {
            [Placement::Workspace(index)] => Some(index),
            _ => None,
        }
    }

    fn space_roots(&self) -> Vec<String> {
        self.spaces
            .iter()
            .map(|space| space.root.to_string_lossy().into_owned())
            .collect()
    }

    /// The ids of this machine's sessions a tab holds: the agents of built
    /// tabs (a canvas's floating one too), and the sessions tabs not built
    /// yet follow once shown.
    fn served_here(&self, cx: &App) -> Vec<String> {
        let built = self.panes.iter().filter_map(|(id, pane)| {
            let agent = pane
                .session
                .clone()
                .or_else(|| self.canvas_view(*id)?.read(cx).agent_session())?;
            agent.read(cx).served().map(str::to_string)
        });
        let unbuilt = self
            .spaces
            .iter()
            .flat_map(|space| &space.tabs)
            .filter_map(|tab| tab.state.unbuilt())
            .flat_map(|saved| saved.layout.leaves())
            .filter_map(|pane| pane.served.clone());
        built.chain(unbuilt).collect()
    }

    /// The ids of this machine's sessions its server lists as stopped,
    /// failing.
    pub(super) fn failed_here(&self, cx: &App) -> Vec<String> {
        remote::get(cx)
            .and_then(|state| {
                state
                    .machines()
                    .iter()
                    .find(|machine| machine.saved.is_this_machine())
            })
            .map(|here| {
                here.sessions
                    .iter()
                    .filter(|info| here.status(info).is_some_and(|s| s.tone == Tone::Error))
                    .map(|info| info.id.clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// This machine's detached sessions no workspace holds: a group of
    /// their own after the workspaces; while searching, those that match.
    /// Opening one adds the workspace of its folder.
    pub(super) fn other_folders_group(
        &self,
        detached: &[Detached],
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let query = self.tab_search.read(cx).value().trim().to_lowercase();
        let rows: Vec<&Detached> = detached
            .iter()
            .filter(|d| d.placement == Placement::Elsewhere)
            .filter(|d| query.is_empty() || d.at.title.to_lowercase().contains(&query))
            .collect();
        if rows.is_empty() {
            return None;
        }
        let tip: SharedString = language::text(cx, "workspace.sidebar.other_folders_tip").into();
        let header = h_flex()
            .id("sidebar-other-folders")
            .flex_none()
            .w_full()
            .h(rems(ROW / 16.))
            .pl(rems(8. / 16.))
            .pr_2()
            .gap_1p5()
            .when(!self.popups_open(), |d| {
                d.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            })
            .child(Icon::new(IconName::Folder).xsmall().text_color(ui::muted()))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(rems(ui::SIDEBAR_TEXT_SIZE / 16.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(ui::muted())
                    .child(language::text(cx, "workspace.sidebar.other_folders")),
            );
        let mut guide = v_flex()
            .flex_none()
            .ml(rems(10. / 16.))
            .pl(rems(4. / 16.))
            .border_l_1()
            .border_color(ui::border().opacity(0.6))
            .gap_px();
        for d in rows {
            guide = guide.child(self.detached_row(d, cx));
        }
        Some(v_flex().gap_px().child(header).child(guide))
    }

    /// One of this machine's detached sessions as a row.
    pub(super) fn detached_row(&self, d: &Detached, cx: &mut Context<Self>) -> Stateful<Div> {
        self.remote_session_row(
            format!("here-{}", d.at.session),
            d.at.clone(),
            d.status.clone(),
            Some(d.cwd.as_deref().unwrap_or_default()),
            cx,
        )
    }

    /// The pane of the tab following `machine`'s session `session`, if one
    /// does: for this machine, the local tab whose agent runs in it.
    pub(in super::super) fn remote_session_pane(
        &self,
        machine: &str,
        session: &str,
        cx: &App,
    ) -> Option<PaneId> {
        let here = machine == gentle_core::remote_machines::THIS_MACHINE;
        self.panes.iter().find_map(|(id, pane)| {
            let view = pane.session.as_ref()?.read(cx);
            let found = (here && view.served() == Some(session))
                || view
                    .remote_session()
                    .is_some_and(|at| at.machine == machine && at.session == session);
            found.then_some(*id)
        })
    }

    /// A machine as a 26 px row: its icon, name, connection dot and session
    /// count. A click selects it (⌘O then browses its folders) or, selected,
    /// unselects it; a right click opens it in Remote access. A connected
    /// relay gets a launcher; a connected older machine still offers Agent.
    fn machine_sidebar_row(
        &self,
        ix: usize,
        saved: &SavedMachine,
        connection: &MachineState,
        sessions: usize,
        can_terminal: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let address = saved.address();
        let (status, why) = match connection {
            MachineState::Connecting => ("settings.remote.machines.connecting", None),
            MachineState::Connected => ("settings.remote.machines.connected", None),
            MachineState::Unreachable(why) => {
                ("settings.remote.machines.unreachable", Some(why.as_str()))
            }
            MachineState::Refused(why) => ("settings.remote.machines.refused", Some(why.as_str())),
        };
        let status = language::text(cx, status);
        // One highlight: the machine's row, unless the tab shown is one of
        // its sessions, whose row has it then.
        let selected = self.selected_machine.as_deref() == Some(saved.fingerprint.as_str())
            && self
                .shown_remote(cx)
                .is_none_or(|at| at.machine != saved.fingerprint);
        let tip: SharedString = match why {
            Some(why) => format!("{} · {status} · {address}\n{why}", saved.name),
            None => format!("{} · {status} · {address}", saved.name),
        }
        .into();
        let dot = match connection {
            MachineState::Connecting => {
                ui::spinner(gpui_kit::component::Size::XSmall, ui::muted()).into_any_element()
            }
            state => div()
                .size(rems(6. / 16.))
                .rounded_full()
                .bg(match state {
                    MachineState::Connected => ui::success(),
                    MachineState::Unreachable(_) => ui::warning(),
                    _ => ui::danger(),
                })
                .into_any_element(),
        };
        let can_start = *connection == MachineState::Connected;
        let fingerprint = saved.fingerprint.clone();
        h_flex()
            .id(("sidebar-machine", ix))
            .debug_selector(|| format!("sidebar-machine-{ix}"))
            .flex_none()
            .w_full()
            .h(rems(ROW / 16.))
            .pl(rems(8. / 16.))
            .pr_2()
            .gap_1p5()
            .rounded_md()
            .cursor_pointer()
            .when(selected, |d| d.bg(ui::raised()))
            .when(!selected, |d| d.hover(|d| d.bg(ui::surface_hover())))
            .when(!self.popups_open(), |d| {
                d.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.selected_machine = match this.selected_machine.take() {
                    Some(was) if was == fingerprint => None,
                    _ => Some(fingerprint.clone()),
                };
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, window, cx| this.open_remote_access(window, cx)),
            )
            .child(
                Icon::new(if saved.is_server() {
                    IconName::Server
                } else {
                    IconName::Monitor
                })
                .xsmall()
                .text_color(ui::muted()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(rems(ui::SIDEBAR_TEXT_SIZE / 16.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(ui::muted())
                    .child(saved.name.clone()),
            )
            .child(
                h_flex()
                    .flex_none()
                    .size(rems(12. / 16.))
                    .items_center()
                    .justify_center()
                    .child(dot),
            )
            .child(
                div()
                    .flex_none()
                    .font_family(ui::mono())
                    .text_size(ui::code_rems(ui::SIDEBAR_METADATA_SIZE))
                    .text_color(ui::faint())
                    .child(sessions.to_string()),
            )
            .when(can_start, |d| {
                let fingerprint = saved.fingerprint.clone();
                let weak = cx.entity().downgrade();
                d.child(
                    div()
                        .flex_none()
                        .occlude()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                            ActionButton::new(("sidebar-machine-new-session", ix))
                                .ghost()
                                .xsmall()
                                .icon(Icon::new(IconName::Plus).xsmall())
                                .debug_selector(|| "machine-launcher".into())
                                .tooltip(language::text(cx, "workspace.machines.new_session"))
                                .dropdown_menu(move |menu, window, cx| {
                                    let item = |icon, label, detail| {
                                        let label = language::text(cx, label);
                                        let detail = language::text(cx, detail);
                                        PopupMenuItem::element(move |_, _| {
                                            super::super::view::menu_row(
                                                icon,
                                                label.clone(),
                                                detail.clone(),
                                                None,
                                            )
                                        })
                                    };
                                    let (agent, terminal) = (weak.clone(), weak.clone());
                                    let (agent_machine, shell_machine) =
                                        (fingerprint.clone(), fingerprint.clone());
                                    menu.min_w(rems(260. / 16.).to_pixels(window.rem_size()))
                                        .item(
                                            item(
                                                IconName::SquareTerminal,
                                                "workspace.pane_kind.terminal",
                                                if can_terminal {
                                                    "workspace.machines.terminal_home"
                                                } else {
                                                    "workspace.machines.terminal_unavailable"
                                                },
                                            )
                                            .disabled(!can_terminal)
                                            .on_click(
                                                move |_, window, cx| {
                                                    let (rows, cols) = INITIAL_GRID;
                                                    let _ = terminal.update(cx, |this, cx| {
                                                        // In the account's home there.
                                                        this.open_relay_terminal(
                                                            &shell_machine,
                                                            StartTerminal::Open {
                                                                cwd: "~".into(),
                                                                rows,
                                                                cols,
                                                            },
                                                            None,
                                                            window,
                                                            cx,
                                                        )
                                                    });
                                                },
                                            ),
                                        )
                                        .item(
                                            item(
                                                IconName::Bot,
                                                "workspace.pane_kind.agent",
                                                "workspace.machines.agent_folder",
                                            )
                                            .on_click(
                                                move |_, window, cx| {
                                                    let _ = agent.update(cx, |this, cx| {
                                                        this.open_remote_explorer(
                                                            agent_machine.clone(),
                                                            None,
                                                            window,
                                                            cx,
                                                        )
                                                    });
                                                },
                                            ),
                                        )
                                })
                                .on_open_change(|open, window, cx| {
                                    crate::features::browser::popover_open(
                                        "machine-launcher",
                                        *open,
                                        window,
                                        cx,
                                    );
                                }),
                        ),
                )
            })
    }

    fn add_machine_action(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let tip = language::text(cx, "workspace.machines.add");
        h_flex()
            .id("sidebar-add-machine")
            .flex_none()
            .size(rems(22. / 16.))
            .justify_center()
            .rounded_md()
            .cursor_pointer()
            .hover(|d| d.bg(ui::surface_hover()))
            .when(!self.popups_open(), |d| {
                d.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            })
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|this, _, window, cx| {
                cx.stop_propagation();
                this.open_remote_access(window, cx)
            }))
            .child(Icon::new(IconName::Plus).xsmall().text_color(ui::muted()))
    }

    fn detached_terminal_row(
        &self,
        machine: &str,
        info: TerminalInfo,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let fingerprint = machine.to_owned();
        let terminal = info.terminal.clone();
        let label = format!("{} · {}", info.cwd, terminal).into();
        let id = SharedString::from(format!("detached-relay-terminal-{machine}-{terminal}"));
        let owner = fingerprint.clone();
        Self::terminal_row(
            id.into(),
            label,
            false,
            move |_, window, cx| match remote::close_detached_terminal(&owner, &terminal, cx) {
                Ok(close) => {
                    cx.spawn_in(window, async move |this, cx| {
                        if let Err(why) = close.await {
                            let _ = this.update_in(cx, |_, window, cx| {
                                window
                                    .push_notification(Notification::warning(why.to_string()), cx);
                            });
                        }
                    })
                    .detach();
                }
                Err(why) => window.push_notification(Notification::warning(why.to_string()), cx),
            },
            cx,
        )
        .debug_selector(|| "detached-relay-terminal".into())
        .on_click(cx.listener(move |this, _, window, cx| {
            this.open_relay_terminal(
                &fingerprint,
                StartTerminal::Attach(info.terminal.clone()),
                None,
                window,
                cx,
            );
        }))
    }

    fn terminal_row(
        id: ElementId,
        label: SharedString,
        shown: bool,
        end: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let tip = label.clone();
        let close_tip = language::text(cx, "terminal.relay.end");
        h_flex()
            .id(id)
            .h(rems(ROW / 16.))
            .min_w_0()
            .gap_1p5()
            .px_2()
            .rounded_md()
            .cursor_pointer()
            .when(shown, |d| d.bg(ui::raised()))
            .when(!shown, |d| d.hover(|d| d.bg(ui::surface_hover())))
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            .child(
                Icon::new(IconName::SquareTerminal)
                    .xsmall()
                    .text_color(if shown { ui::fg() } else { ui::muted() }),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(rems(ui::SIDEBAR_TEXT_SIZE / 16.))
                    .child(label),
            )
            .child(
                h_flex()
                    .id("close-relay-terminal")
                    .debug_selector(|| "close-relay-terminal".into())
                    .flex_none()
                    .size(rems(18. / 16.))
                    .justify_center()
                    .rounded_md()
                    .text_color(ui::faint())
                    .hover(|d| d.bg(ui::surface_hover()).text_color(ui::fg()))
                    .tooltip(move |window, cx| Tooltip::new(close_tip.clone()).build(window, cx))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        end(this, window, cx);
                    }))
                    .child(Icon::new(IconName::X).xsmall()),
            )
    }

    /// The remote session the tab shown follows, if it does.
    fn shown_remote(&self, cx: &App) -> Option<SessionRef> {
        let pane = self.panes.get(&self.focused_pane()?)?;
        pane.session.as_ref()?.read(cx).remote_session().cloned()
    }

    /// One of a machine's sessions as a 26 px row: bright while a tab
    /// follows it, with what its agent does (working, waiting for you,
    /// stopped). A click shows that tab, or opens one; its × ends the
    /// session on that machine. One of this machine's, detached (`folder`:
    /// where it runs), shows it has no tab.
    fn remote_session_row(
        &self,
        key: String,
        at: SessionRef,
        status: Option<SessionStatus>,
        folder: Option<&str>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let pane = self.remote_session_pane(&at.machine, &at.session, cx);
        let open = pane.is_some();
        let shown = pane.is_some()
            && pane == self.focused_pane()
            && self.selected_machine.as_deref() == Some(at.machine.as_str());
        let what = status
            .as_ref()
            .map(|status| format!(" · {}", status.detail))
            .unwrap_or_default();
        let named = match folder.filter(|folder| !folder.is_empty()) {
            Some(folder) => format!("{}{what}\n{folder}", at.title),
            None => format!("{}{what}", at.title),
        };
        let tip: SharedString = language::text(
            cx,
            match (folder, open) {
                (Some(_), _) => "workspace.sidebar.detached_open",
                (None, true) => "workspace.machines.session_shown",
                (None, false) => "workspace.machines.session_open",
            },
        )
        .replace("{}", &named)
        .into();
        // The same slot as a tab's: a spinner while it works, an amber dot
        // while it waits for you, a red one once it stopped failing.
        let indicator = match status.as_ref().map(|status| status.tone) {
            Some(Tone::Working) => super::expanded_agent_status(true, false, cx.reduce_motion()),
            Some(Tone::Waiting) => super::expanded_agent_status(false, true, cx.reduce_motion()),
            Some(Tone::Error) => Some(super::failed_agent_status()),
            Some(Tone::Asleep) => Some(super::asleep_agent_status()),
            Some(Tone::Quiet) | None => None,
        };
        let title = at.title.clone();
        let close_tip: SharedString = match folder {
            Some(_) => {
                language::text(cx, "workspace.sidebar.detached_stop").replace("{}", &at.title)
            }
            None => language::text(cx, "workspace.machines.session_end")
                .replace("{title}", &at.title)
                .replace("{machine}", &at.machine_name),
        }
        .into();
        let (machine, session) = (at.machine.clone(), at.session.clone());
        h_flex()
            .id(SharedString::from(format!("sidebar-remote-session-{key}")))
            .flex_none()
            .w_full()
            .h(rems(ROW / 16.))
            .pl(rems((6. + INDENT - 14.) / 16.))
            .pr_2()
            .gap_1p5()
            .rounded_md()
            .group("sidebar-remote-session")
            .cursor_pointer()
            .when(shown, |d| d.bg(ui::raised()))
            .when(!shown, |d| d.hover(|d| d.bg(ui::surface_hover())))
            .when(!self.popups_open(), |d| {
                d.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                this.on_open_remote_session(&remote::OpenSession(at.clone()), window, cx)
            }))
            .child(
                Icon::new(if folder.is_some() {
                    IconName::Unlink
                } else {
                    IconName::MessageSquare
                })
                .xsmall()
                .text_color(if open { ui::fg() } else { ui::muted() }),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(rems(ui::SIDEBAR_TEXT_SIZE / 16.))
                    .text_color(if open { ui::fg() } else { ui::muted() })
                    .child(title),
            )
            .children(indicator)
            .child(
                div()
                    .id(SharedString::from(format!(
                        "sidebar-close-remote-session-{key}"
                    )))
                    .flex_none()
                    .size(rems(18. / 16.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_md()
                    .text_color(ui::faint())
                    // The same space in every row, shown on hover.
                    .when(!shown, |d| {
                        d.invisible()
                            .group_hover("sidebar-remote-session", |s| s.visible())
                    })
                    .hover(|s| s.bg(ui::surface_hover()).text_color(ui::fg()))
                    .tooltip(move |window, cx| Tooltip::new(close_tip.clone()).build(window, cx))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |_, _, window, cx| {
                        cx.stop_propagation();
                        if let Err(why) = remote::close_session(&machine, &session, None, cx) {
                            window.push_notification(Notification::error(why), cx);
                        }
                    }))
                    .child(Icon::new(IconName::X).xsmall()),
            )
    }
}

/// A folder for Remote access's files, removed after.
#[cfg(test)]
struct Scratch(std::path::PathBuf);

#[cfg(test)]
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
pub(super) mod launcher_tests {
    use super::super::super::{Overlay, Space, TabLayout, render::tests::drawn_workspace};
    use super::{PaneKind, SavedMachine, Scratch, TerminalInfo, remote};
    use gentle_core::remote_machines::{SshAddress, TailnetAddress};
    use gpui_kit::{TestAppContext, VisualTestContext, component::WindowExt as _};
    use pi_rpc::remote::{Connection, Stream};
    use std::time::{Duration, Instant};

    #[gpui_kit::test]
    fn relay_terminal_launcher_on_an_old_relay_keeps_the_agent_folder_picker(
        cx: &mut TestAppContext,
    ) {
        let saved = SavedMachine::over_ssh(&SshAddress::parse("ssh://me@old").unwrap());
        exercise_launcher(cx, saved, false);
    }

    #[gpui_kit::test]
    fn relay_terminal_launcher_only_opens_the_folder_picker_for_agent(cx: &mut TestAppContext) {
        // The Agent picker uses the mock follower. The fresh terminal connection
        // rejects loopback before dialing; remote::terminals tests the home open on the wire.
        let saved =
            SavedMachine::over_tailnet(&TailnetAddress::parse("tailscale://127.0.0.1").unwrap());
        cx.executor().allow_parking();
        exercise_launcher(cx, saved, true);
    }

    #[gpui_kit::test]
    fn relay_terminal_sidebar_reveals_or_reattaches_the_existing_pane(cx: &mut TestAppContext) {
        use base64::{Engine as _, engine::general_purpose::STANDARD};
        use remote::TestTerminalConnections;
        use serde_json::json;

        cx.executor().allow_parking();
        let scratch = Scratch(std::env::temp_dir().join(format!(
            "gentle-relay-sidebar-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        )));
        std::fs::create_dir_all(&scratch.0).unwrap();
        let mut space = Space::new("app".into(), scratch.0.clone());
        space.sidebar_expanded = true;
        let (workspace, mut cx) = drawn_workspace(cx, space, 1280., 1.);
        let (follower, _follower_peer) = relay_pair();
        let (shell, shell_peer) = relay_pair();
        let shell_incoming = shell.incoming();
        let saved =
            SavedMachine::over_tailnet(&TailnetAddress::parse("tailscale://127.0.0.1").unwrap());
        let machine = saved.fingerprint.clone();
        let mut hello = pi_rpc::remote::plain::hello();
        hello["terminalSessions"] = true.into();
        let (pane, view) = cx.update(|window, cx| {
            remote::load(
                Some(scratch.0.join("settings.json")),
                Some(scratch.0.join("remote")),
                false,
                cx,
            );
            remote::serve_machine(saved, follower, &hello, Vec::new(), cx);
            cx.set_global(TestTerminalConnections::default());
            remote::set_terminal_list(
                &machine,
                vec![TerminalInfo {
                    terminal: "shell".into(),
                    cwd: "/home/me".into(),
                }],
                cx,
            );
            workspace.update(cx, |ws, cx| {
                ws.set_tab_layout(TabLayout::Vertical, cx);
                ws.show_relay_terminal(
                    machine.clone(),
                    "Relay shell".into(),
                    remote::RelayTerminal::for_test(shell, "shell"),
                    None,
                    window,
                    cx,
                );
                let pane = ws.focused_pane().unwrap();
                let view = ws.panes[&pane].item.view.entity_id();
                ws.open_tab(
                    PaneKind::Terminal,
                    scratch.0.clone(),
                    None,
                    None,
                    window,
                    cx,
                );
                assert!(ws.selected_machine.is_none());
                assert_ne!(ws.focused_pane(), Some(pane));
                (pane, view)
            })
        });
        let draw = |cx: &mut VisualTestContext| {
            cx.run_until_parked();
            cx.update(|window, cx| {
                let _ = window.draw(cx);
            });
        };
        let click = |cx: &mut VisualTestContext, selector| {
            let at = cx.debug_bounds(selector).expect(selector).center();
            cx.simulate_click(at, gpui_kit::Modifiers::none());
            draw(cx);
        };
        draw(&mut cx);
        assert!(
            cx.debug_bounds("open-relay-terminal").is_some(),
            "Machines must list the shell even when its owner isn't selected"
        );
        assert!(
            cx.debug_bounds("sidebar-tab-0-0").is_none(),
            "relay tab under Workspaces"
        );
        assert!(
            cx.debug_bounds("sidebar-tab-0-1").is_some(),
            "local tab lost its row or raw index"
        );
        assert!(cx.debug_bounds("machine-no-sessions").is_none());
        assert!(cx.debug_bounds("browse-relay-terminals").is_none());

        let queue = |cx: &mut VisualTestContext| {
            let (desktop, relay) = relay_pair();
            cx.update(|_, cx| {
                cx.global_mut::<TestTerminalConnections>()
                    .0
                    .push_back((desktop, hello.clone()));
            });
            relay
        };
        let list = queue(&mut cx);
        click(&mut cx, "open-relay-terminal");
        workspace.read_with(&cx, |ws, cx| {
            assert_eq!(ws.focused_pane(), Some(pane));
            assert_eq!(ws.panes[&pane].item.view.entity_id(), view);
            assert_eq!(ws.spaces[0].tabs.len(), 2);
            assert_eq!(
                cx.global::<TestTerminalConnections>().0.len(),
                1,
                "live reveal redialed"
            );
        });
        click(&mut cx, "sidebar-machine-0");
        assert!(cx.debug_bounds("browse-relay-terminals").is_none());
        assert!(
            cx.debug_bounds("detached-relay-terminal").is_none(),
            "cached attached shell duplicated"
        );
        assert!(
            cx.debug_bounds("relay-terminals-empty").is_none(),
            "already-listed shell reported empty"
        );

        cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| {
                ws.tab_search
                    .update(cx, |input, cx| input.set_value("Relay shell", window, cx));
            });
        });
        draw(&mut cx);
        assert!(
            cx.debug_bounds("open-relay-terminal").is_some(),
            "terminal title not searchable under Machines"
        );
        workspace.read_with(&cx, |ws, cx| {
            assert!(
                ws.palette_tabs(cx)
                    .iter()
                    .any(|tab| tab.title == "Relay shell")
            );
        });
        cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| {
                ws.tab_search
                    .update(cx, |input, cx| input.set_value("", window, cx));
            });
        });
        let output = |relay: &Connection, bytes: &[u8]| {
            relay
                .send(&json!({"type":"terminal_output", "terminal":"shell", "data":STANDARD.encode(bytes)}))
                .unwrap();
        };
        let replay = b"prompt> \x1b]0;Shell replay\x07";
        output(&shell_peer, replay);
        redraw_until(&mut cx, |cx| {
            workspace.read_with(cx, |ws, _| ws.pane_title(pane) == "Shell replay")
        });
        // The focused shell wrote: its machine is asked where its shells are now.
        assert_eq!(
            next_record(&mut cx, &list),
            json!({"type":"terminal_list", "id":"list"})
        );
        list.send(&json!({"type":"terminals", "id":"list", "terminals":[
            {"terminal":"shell", "cwd":"/home/me"}
        ]}))
        .unwrap();
        let list = queue(&mut cx);

        // Drop just the shell socket: the Desktop pane and relay shell stay alive.
        drop(shell_peer);
        redraw_until(&mut cx, |_| shell_incoming.is_closed());
        let (follower, follower_peer) = relay_pair();
        cx.update(|_, cx| remote::reconnect(&machine, Some(follower), &hello, cx));
        assert_eq!(next_record(&mut cx, &follower_peer), json!({"type":"list"}));
        assert_eq!(
            next_record(&mut cx, &list),
            json!({"type":"terminal_list", "id":"list"})
        );
        list.send(&json!({"type":"terminals", "id":"list", "terminals":[
            {"terminal":"shell", "cwd":"/home/me"}
        ]}))
        .unwrap();
        redraw_until(&mut cx, |cx| {
            workspace.read_with(cx, |_, cx| {
                remote::get(cx).unwrap().machines().iter().any(|entry| {
                    entry.saved.fingerprint == machine
                        && entry.terminals.as_ref().is_some_and(|terminals| {
                            terminals.iter().any(|info| info.terminal == "shell")
                        })
                })
            })
        });

        let attach = |cx: &mut VisualTestContext| {
            assert!(cx.debug_bounds("open-relay-terminal").is_some());
            assert!(cx.debug_bounds("detached-relay-terminal").is_none());
            let relay = queue(cx);
            click(cx, "open-relay-terminal");
            workspace.read_with(cx, |ws, cx| {
                assert!(
                    cx.global::<TestTerminalConnections>().0.is_empty(),
                    "clicking the disconnected shell row revealed stale scrollback instead of attaching"
                );
                assert_eq!(ws.panes[&pane].item.view.entity_id(), view);
                assert_eq!(ws.pane_title(pane), "Shell replay");
                assert_eq!(ws.panes.len(), 2);
            });
            assert_eq!(
                next_record(cx, &relay),
                json!({"type":"terminal_attach", "id":"attach", "terminal":"shell"})
            );
            relay
        };
        let refused = attach(&mut cx);
        refused
            .send(&json!({"type":"error", "id":"attach", "message":"fixture refused"}))
            .unwrap();
        redraw_until(&mut cx, |_| refused.incoming().is_closed());

        let relay = attach(&mut cx);
        relay
            .send(&json!({"type":"terminal_attached", "id":"attach", "terminal":"shell"}))
            .unwrap();
        output(&relay, replay);
        output(&relay, b"\x1b[6n");
        let next_shell_record = |cx: &mut VisualTestContext| loop {
            let record = next_record(cx, &relay);
            if record["type"] != "terminal_resize" {
                break record;
            }
        };
        let reply = next_shell_record(&mut cx);
        assert_eq!(reply["type"], "terminal_input");
        assert_eq!(reply["terminal"], "shell");
        assert_eq!(
            reply["data"],
            STANDARD.encode(b"\x1b[1;9R"),
            "replay was appended to the old screen"
        );
        draw(&mut cx);
        workspace.read_with(&cx, |ws, _| {
            assert_eq!(ws.focused_pane(), Some(pane));
            assert_eq!(ws.panes.len(), 2);
            assert_eq!(ws.spaces[0].tabs.len(), 2);
        });
        assert!(cx.debug_bounds("open-relay-terminal").is_some());
        assert!(cx.debug_bounds("detached-relay-terminal").is_none());

        cx.update(|_, cx| workspace.update(cx, |ws, cx| ws.set_sidebar_compact(true, cx)));
        draw(&mut cx);
        assert!(cx.debug_bounds("open-relay-terminal").is_none());
        assert!(
            cx.debug_bounds("sidebar-tab-0-0").is_some(),
            "relay tab lost from compact navigation"
        );

        cx.update(|_, cx| workspace.update(cx, |ws, cx| ws.set_sidebar_compact(false, cx)));
        draw(&mut cx);
        click(&mut cx, "close-relay-terminal");
        let close = next_shell_record(&mut cx);
        assert_eq!(close["type"], "terminal_close");
        assert_eq!(close["terminal"], "shell");
        workspace.read_with(&cx, |ws, _| assert!(ws.panes.contains_key(&pane)));
        let after_close = queue(&mut cx);
        relay
            .send(&json!({"type":"terminal_closed", "id":close["id"], "terminal":"shell"}))
            .unwrap();
        assert_eq!(
            next_record(&mut cx, &after_close),
            json!({"type":"terminal_list", "id":"list"})
        );
        after_close
            .send(&json!({"type":"terminals", "id":"list", "terminals":[]}))
            .unwrap();
        redraw_until(&mut cx, |cx| {
            after_close.incoming().is_closed()
                && workspace.read_with(cx, |ws, _| !ws.panes.contains_key(&pane))
        });
        assert!(cx.debug_bounds("open-relay-terminal").is_none());
        assert!(cx.debug_bounds("detached-relay-terminal").is_none());
    }

    /// A remote tab's new terminal, as a tab or beside it, opens on its
    /// machine in its session's folder when that machine's server has
    /// terminals (a paired machine too); one without them keeps the tab's
    /// reason and asks nothing of the machine.
    #[gpui_kit::test]
    fn a_remote_tabs_new_terminal_opens_on_its_machine_in_its_session_folder(
        cx: &mut TestAppContext,
    ) {
        use super::super::super::{NewTerminalPane, NewTerminalTab, PaneId};
        use pi_rpc::remote::relay::SessionInfo;
        use remote::{OpenSession, SessionRef, TestTerminalConnections};
        use serde_json::json;

        cx.executor().allow_parking();
        let scratch = Scratch(std::env::temp_dir().join(format!(
            "gentle-relay-remote-tab-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        )));
        std::fs::create_dir_all(&scratch.0).unwrap();
        let (workspace, mut cx) =
            drawn_workspace(cx, Space::new("app".into(), scratch.0.clone()), 1280., 1.);
        // Paired: reached neither over SSH nor over the tailnet.
        let paired = |name: &str| SavedMachine {
            name: name.into(),
            host: "127.0.0.1".into(),
            port: 1,
            fingerprint: format!("SHA256:{name}"),
        };
        let (studio, old) = (paired("studio"), paired("old"));
        let mut app = SessionInfo::named("s1", "app");
        app.cwd = Some("/home/me/app".into());
        let with = json!({"type":"hello", "version":1, "exec":true, "terminalSessions":true});
        let without = json!({"type":"hello", "version":1, "exec":true});
        let (follower, _follower_peer) = relay_pair();
        let (old_follower, _old_peer) = relay_pair();
        cx.update(|_, cx| {
            remote::load(
                Some(scratch.0.join("settings.json")),
                Some(scratch.0.join("remote")),
                false,
                cx,
            );
            remote::serve_machine(studio.clone(), follower, &with, vec![app.clone()], cx);
            remote::serve_machine(old.clone(), old_follower, &without, vec![app.clone()], cx);
            cx.set_global(TestTerminalConnections::default());
        });
        let open_tab = |saved: &SavedMachine, cx: &mut VisualTestContext| {
            let at = SessionRef {
                machine: saved.fingerprint.clone(),
                machine_name: saved.name.clone(),
                session: "s1".into(),
                title: "app".into(),
            };
            cx.update(|window, cx| {
                workspace.update(cx, |ws, cx| {
                    ws.on_open_remote_session(&OpenSession(at), window, cx);
                    ws.focused_pane().unwrap()
                })
            })
        };
        let queue = |cx: &mut VisualTestContext| {
            let (desktop, relay) = relay_pair();
            cx.update(|_, cx| {
                cx.global_mut::<TestTerminalConnections>()
                    .0
                    .push_back((desktop, with.clone()));
            });
            relay
        };
        let opened = |relay: &Connection, terminal: &str, cx: &mut VisualTestContext| {
            assert_eq!(
                next_record(cx, relay),
                json!({"type":"terminal_open", "id":"open", "cwd":"/home/me/app",
                    "rows":24, "cols":80})
            );
            relay
                .send(&json!({"type":"terminal_opened", "id":"open", "terminal":terminal}))
                .unwrap();
            let mut pane = None;
            redraw_until(cx, |cx| {
                pane = workspace.read_with(cx, |ws, cx| {
                    ws.relay_terminal_pane(&studio.fingerprint, terminal, cx)
                        .map(|(pane, _)| pane)
                });
                pane.is_some()
            });
            pane.unwrap()
        };
        let tab_of = |pane: PaneId, cx: &mut VisualTestContext| {
            workspace.read_with(cx, |ws, _| ws.pane_location(pane).unwrap())
        };

        let agent = open_tab(&studio, &mut cx);
        let relay = queue(&mut cx);
        cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| {
                ws.on_new_terminal_tab(&NewTerminalTab, window, cx)
            })
        });
        let tab = opened(&relay, "t1", &mut cx);
        assert_ne!(
            tab_of(tab, &mut cx),
            tab_of(agent, &mut cx),
            "a tab of its own"
        );

        cx.update(|window, cx| workspace.update(cx, |ws, cx| ws.reveal_pane(agent, window, cx)));
        let relay = queue(&mut cx);
        cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| {
                ws.on_new_terminal_pane(&NewTerminalPane, window, cx)
            })
        });
        let beside = opened(&relay, "t2", &mut cx);
        assert_eq!(tab_of(beside, &mut cx), tab_of(agent, &mut cx), "beside it");

        // A machine whose server has no terminals: the tab's reason, and
        // nothing asked of it.
        open_tab(&old, &mut cx);
        let _unused = queue(&mut cx);
        let (panes, shown) = cx.update(|window, cx| {
            (
                workspace.read(cx).panes.len(),
                window.notifications(cx).len(),
            )
        });
        cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| {
                ws.on_new_terminal_tab(&NewTerminalTab, window, cx);
                ws.on_new_terminal_pane(&NewTerminalPane, window, cx);
            })
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            assert_eq!(workspace.read(cx).panes.len(), panes);
            assert_eq!(window.notifications(cx).len(), shown + 2);
            assert_eq!(cx.global::<TestTerminalConnections>().0.len(), 1);
        });
    }

    #[gpui_kit::test]
    fn relay_terminal_lists_on_attachment_and_closes_without_attaching(cx: &mut TestAppContext) {
        use remote::TestTerminalConnections;
        use serde_json::json;

        cx.executor().allow_parking();
        let scratch = Scratch(std::env::temp_dir().join(format!(
            "gentle-relay-inventory-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        )));
        std::fs::create_dir_all(&scratch.0).unwrap();
        let (workspace, mut cx) =
            drawn_workspace(cx, Space::new("app".into(), scratch.0.clone()), 1280., 1.);
        let saved =
            SavedMachine::over_tailnet(&TailnetAddress::parse("tailscale://127.0.0.1").unwrap());
        let fingerprint = saved.fingerprint.clone();
        let hello = json!({"type":"hello", "version":1, "terminalSessions":true});
        let (follower, follower_peer) = relay_pair();
        cx.update(|window, cx| {
            remote::load(
                Some(scratch.0.join("settings.json")),
                Some(scratch.0.join("remote")),
                false,
                cx,
            );
            remote::serve_machine(saved, follower, &pi_rpc::remote::plain::hello(), vec![], cx);
            cx.set_global(TestTerminalConnections::default());
            workspace.update(cx, |ws, cx| ws.set_tab_layout(TabLayout::Vertical, cx));
            let _ = window.draw(cx);
        });

        let queue = |cx: &mut VisualTestContext| {
            let (desktop, relay) = relay_pair();
            cx.update(|_, cx| {
                cx.global_mut::<TestTerminalConnections>()
                    .0
                    .push_back((desktop, hello.clone()));
            });
            relay
        };
        let refresh = |cx: &mut VisualTestContext, shell: &str| {
            let relay = queue(cx);
            let (follower, follower_peer) = relay_pair();
            cx.update(|_, cx| remote::reconnect(&fingerprint, Some(follower), &hello, cx));
            assert_eq!(next_record(cx, &follower_peer), json!({"type":"list"}));
            assert_eq!(
                next_record(cx, &relay),
                json!({"type":"terminal_list", "id":"list"})
            );
            relay
                .send(&json!({"type":"terminals", "id":"list", "terminals":[
                    {"terminal":shell, "cwd":"/home/me"}
                ]}))
                .unwrap();
            redraw_until(cx, |cx| {
                cx.debug_bounds("detached-relay-terminal").is_some()
            });
            assert!(follower_peer.incoming().try_recv().is_err());
            follower_peer
        };
        let _first_follower = refresh(&mut cx, "first");
        let stale = queue(&mut cx);
        cx.update(|_, cx| remote::refresh_terminals(&fingerprint, cx));
        assert_eq!(next_record(&mut cx, &stale)["type"], "terminal_list");
        let _second_follower = refresh(&mut cx, "second");
        stale
            .send(&json!({"type":"terminals", "id":"list", "terminals":[
                {"terminal":"first", "cwd":"/home/me"}
            ]}))
            .unwrap();
        redraw_until(&mut cx, |_| stale.incoming().is_closed());
        assert!(follower_peer.incoming().try_recv().is_err());
        let panes = workspace.read_with(&cx, |ws, _| {
            assert!(ws.selected_machine.is_none());
            ws.panes.len()
        });
        assert!(cx.debug_bounds("machine-no-sessions").is_none());
        let close = |cx: &mut VisualTestContext| {
            let relay = queue(cx);
            let at = cx.debug_bounds("close-relay-terminal").unwrap().center();
            cx.simulate_click(at, gpui_kit::Modifiers::none());
            let request = next_record(cx, &relay);
            assert_eq!(request["type"], "terminal_close");
            assert_eq!(request["terminal"], "second");
            (relay, request["id"].clone())
        };

        // A same-request acknowledgment for a different shell must not hide this row.
        let (relay, id) = close(&mut cx);
        let list = queue(&mut cx);
        relay
            .send(&json!({"type":"terminal_closed", "id":id, "terminal":"other"}))
            .unwrap();
        assert_eq!(next_record(&mut cx, &list)["type"], "terminal_list");
        assert!(cx.debug_bounds("detached-relay-terminal").is_some());

        let (relay, id) = close(&mut cx);
        let after_close = queue(&mut cx);
        relay
            .send(&json!({"type":"terminal_closed", "id":"unrelated", "terminal":"second"}))
            .unwrap();
        relay
            .send(&json!({"type":"terminal_closed", "id":id, "terminal":"second"}))
            .unwrap();
        assert_eq!(next_record(&mut cx, &after_close)["type"], "terminal_list");
        after_close
            .send(&json!({"type":"terminals", "id":"list", "terminals":[]}))
            .unwrap();
        redraw_until(&mut cx, |_| after_close.incoming().is_closed());
        // The earlier refresh of the same connection must not resurrect the shell.
        list.send(&json!({"type":"terminals", "id":"list", "terminals":[
            {"terminal":"second", "cwd":"/home/me"}
        ]}))
        .unwrap();
        redraw_until(&mut cx, |cx| {
            list.incoming().is_closed() && cx.debug_bounds("machine-no-sessions").is_some()
        });
        assert!(cx.debug_bounds("detached-relay-terminal").is_none());
        assert!(cx.debug_bounds("browse-relay-terminals").is_none());
        assert!(cx.debug_bounds("relay-terminals-empty").is_none());
        workspace.read_with(&cx, |ws, _| assert_eq!(ws.panes.len(), panes));
    }

    #[gpui_kit::test]
    fn relay_terminal_explicit_pane_close_waits_for_matching_ack(cx: &mut TestAppContext) {
        use serde_json::json;

        cx.executor().allow_parking();
        let scratch = Scratch(std::env::temp_dir().join(format!(
            "gentle-relay-pane-close-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        )));
        std::fs::create_dir_all(&scratch.0).unwrap();
        let (workspace, mut cx) =
            drawn_workspace(cx, Space::new("app".into(), scratch.0.clone()), 1280., 1.);
        let (desktop, relay) = relay_pair();
        let (follower, _peer) = relay_pair();
        let saved =
            SavedMachine::over_tailnet(&TailnetAddress::parse("tailscale://127.0.0.1").unwrap());
        let machine = saved.fingerprint.clone();
        let pane = cx.update(|window, cx| {
            remote::load(
                Some(scratch.0.join("settings.json")),
                Some(scratch.0.join("remote")),
                false,
                cx,
            );
            remote::serve_machine(
                saved,
                follower,
                &json!({"type":"hello", "version":1, "terminalSessions":true}),
                vec![],
                cx,
            );
            workspace.update(cx, |ws, cx| {
                ws.set_tab_layout(TabLayout::Vertical, cx);
                ws.show_relay_terminal(
                    machine,
                    "Relay shell".into(),
                    remote::RelayTerminal::for_test(desktop, "shell"),
                    None,
                    window,
                    cx,
                );
                let pane = ws.focused_pane().unwrap();
                ws.close_pane(pane, window, cx);
                assert!(
                    ws.panes.contains_key(&pane),
                    "close detached without an ack"
                );
                pane
            })
        });
        let request = next_record(&mut cx, &relay);
        assert_eq!(request["type"], "terminal_close");
        assert_eq!(request["terminal"], "shell");
        relay
            .send(&json!({"type":"terminal_closed", "id":request["id"], "terminal":"other"}))
            .unwrap();
        relay
            .send(&json!({"type":"error", "id":request["id"], "message":"fixture refused"}))
            .unwrap();
        // Retry through the same view until the refusal clears the pending close.
        let inbox = relay.incoming();
        let mut retry = None;
        redraw_until(&mut cx, |cx| {
            if let Ok(record) = inbox.try_recv()
                && record["type"] != "terminal_resize"
            {
                retry = Some(record);
                return true;
            }
            workspace.read_with(cx, |ws, _| {
                assert!(ws.panes.contains_key(&pane), "refusal removed the pane");
            });
            let at = cx.debug_bounds("close-relay-terminal").unwrap().center();
            cx.simulate_click(at, gpui_kit::Modifiers::none());
            false
        });
        let retry = retry.unwrap();
        assert_ne!(retry["id"], request["id"]);
        assert_eq!(retry["type"], "terminal_close");
        relay
            .send(&json!({"type":"terminal_closed", "id":retry["id"], "terminal":"shell"}))
            .unwrap();
        redraw_until(&mut cx, |cx| {
            workspace.read_with(cx, |ws, _| !ws.panes.contains_key(&pane))
        });
    }

    /// A detached shell that can't be ended (machine gone, close refused) still closes its pane.
    #[gpui_kit::test]
    fn relay_terminal_detached_pane_closes_when_its_shell_cannot_end(cx: &mut TestAppContext) {
        use serde_json::json;
        cx.executor().allow_parking();
        let dir =
            Scratch(std::env::temp_dir().join(format!("relay-detached-{}", std::process::id())));
        let (workspace, mut cx) =
            drawn_workspace(cx, Space::new("app".into(), dir.0.clone()), 1280., 1.);
        let saved =
            SavedMachine::over_tailnet(&TailnetAddress::parse("tailscale://127.0.0.1").unwrap());
        let hello = json!({"type":"hello", "version":1, "terminalSessions":true});
        let ((follower, _peer), (closer, close_peer)) = (relay_pair(), relay_pair());
        cx.update(|_, cx| {
            remote::load(Some(dir.0.join("s")), Some(dir.0.join("r")), false, cx);
            remote::serve_machine(saved.clone(), follower, &hello, vec![], cx);
            cx.set_global(remote::TestTerminalConnections([(closer, hello)].into()));
        });
        for machine in ["gone".to_owned(), saved.fingerprint] {
            let (desktop, shell) = relay_pair();
            let (pane, view) = cx.update(|window, cx| {
                workspace.update(cx, |ws, cx| {
                    let terminal = remote::RelayTerminal::for_test(desktop, "shell");
                    let title = "Box".into();
                    ws.show_relay_terminal(machine.clone(), title, terminal, None, window, cx);
                    let pane = ws.focused_pane().unwrap();
                    (pane, ws.panes[&pane].terminal_view().unwrap())
                })
            });
            drop(shell);
            redraw_until(&mut cx, |cx| view.read_with(cx, |v, _| v.can_reattach()));
            let notices = cx.update(|window, cx| window.notifications(cx).len());
            cx.update(|window, cx| workspace.update(cx, |ws, cx| ws.close_pane(pane, window, cx)));
            if machine != "gone" {
                let id = next_record(&mut cx, &close_peer)["id"].clone();
                close_peer
                    .send(&json!({"type":"error", "id":id, "message":"x"}))
                    .unwrap();
            }
            redraw_until(&mut cx, |cx| {
                workspace.read_with(cx, |ws, _| !ws.panes.contains_key(&pane))
            });
            assert_eq!(cx.update(|w, cx| w.notifications(cx).len()), notices + 1);
        }
    }

    /// A machine with terminals and its follower, plus `sessions` listed.
    fn studio_with_terminals(
        cx: &mut VisualTestContext,
        dir: &Scratch,
        sessions: Vec<pi_rpc::remote::relay::SessionInfo>,
    ) -> (SavedMachine, serde_json::Value, Connection) {
        let saved = SavedMachine {
            name: "studio".into(),
            host: "127.0.0.1".into(),
            port: 1,
            fingerprint: "SHA256:studio".into(),
        };
        let hello = serde_json::json!({"type":"hello", "version":1, "terminalSessions":true});
        let (follower, follower_peer) = relay_pair();
        cx.update(|_, cx| {
            remote::load(Some(dir.0.join("s")), Some(dir.0.join("r")), false, cx);
            remote::serve_machine(saved.clone(), follower, &hello, sessions, cx);
            cx.set_global(remote::TestTerminalConnections::default());
        });
        (saved, hello, follower_peer)
    }

    /// A terminal connection the next terminal request takes, and its relay end.
    fn queue_terminal(cx: &mut VisualTestContext, hello: &serde_json::Value) -> Connection {
        let (desktop, relay) = relay_pair();
        cx.update(|_, cx| {
            cx.global_mut::<remote::TestTerminalConnections>()
                .0
                .push_back((desktop, hello.clone()));
        });
        relay
    }

    /// A remote tab whose session lists no folder opens its new terminal in
    /// that machine's home (`~`), not a refusal.
    #[gpui_kit::test]
    fn a_remote_tab_without_a_listed_folder_opens_its_terminal_at_home(cx: &mut TestAppContext) {
        use super::super::super::NewTerminalTab;
        use pi_rpc::remote::relay::SessionInfo;
        use remote::{OpenSession, SessionRef};
        use serde_json::json;

        cx.executor().allow_parking();
        let dir = Scratch(std::env::temp_dir().join(format!(
            "gentle-relay-no-cwd-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        )));
        let (workspace, mut cx) =
            drawn_workspace(cx, Space::new("app".into(), dir.0.clone()), 1280., 1.);
        let session = SessionInfo::named("s1", "app");
        let (studio, hello, _follower) = studio_with_terminals(&mut cx, &dir, vec![session]);
        let at = SessionRef {
            machine: studio.fingerprint.clone(),
            machine_name: studio.name.clone(),
            session: "s1".into(),
            title: "app".into(),
        };
        cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| {
                ws.on_open_remote_session(&OpenSession(at), window, cx)
            })
        });
        let relay = queue_terminal(&mut cx, &hello);
        cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| {
                ws.on_new_terminal_tab(&NewTerminalTab, window, cx)
            })
        });
        assert_eq!(
            next_record(&mut cx, &relay),
            json!({"type":"terminal_open", "id":"open", "cwd":"~", "rows":24, "cols":80})
        );
    }

    /// With a relay terminal focused (its own tab), a new terminal, as a
    /// tab or beside it, opens on that same machine in that terminal's
    /// folder there: never a shell on this computer.
    #[gpui_kit::test]
    fn a_relay_terminals_new_terminal_opens_on_its_machine_in_its_folder(cx: &mut TestAppContext) {
        use super::super::super::{NewTerminalPane, NewTerminalTab};
        use serde_json::json;

        cx.executor().allow_parking();
        let dir = Scratch(std::env::temp_dir().join(format!(
            "gentle-relay-from-relay-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        )));
        let (workspace, mut cx) =
            drawn_workspace(cx, Space::new("app".into(), dir.0.clone()), 1280., 1.);
        let (studio, hello, _follower) = studio_with_terminals(&mut cx, &dir, vec![]);
        let (desktop, _shell) = relay_pair();
        let relay_pane = cx.update(|window, cx| {
            remote::set_terminal_list(
                &studio.fingerprint,
                vec![TerminalInfo {
                    terminal: "shell".into(),
                    cwd: "/srv/box".into(),
                }],
                cx,
            );
            workspace.update(cx, |ws, cx| {
                let terminal = remote::RelayTerminal::for_test(desktop, "shell");
                let (fingerprint, title) = (studio.fingerprint.clone(), "studio".into());
                ws.show_relay_terminal(fingerprint, title, terminal, None, window, cx);
                ws.focused_pane().unwrap()
            })
        });
        let expect_open = |cx: &mut VisualTestContext, relay: &Connection, terminal: &str| {
            assert_eq!(
                next_record(cx, relay),
                json!({"type":"terminal_open", "id":"open", "cwd":"/srv/box",
                    "rows":24, "cols":80})
            );
            relay
                .send(&json!({"type":"terminal_opened", "id":"open", "terminal":terminal}))
                .unwrap();
            let mut pane = None;
            redraw_until(cx, |cx| {
                pane = workspace.read_with(cx, |ws, cx| {
                    ws.relay_terminal_pane(&studio.fingerprint, terminal, cx)
                        .map(|(pane, _)| pane)
                });
                pane.is_some()
            });
            pane.unwrap()
        };
        let panes = workspace.read_with(&cx, |ws, _| ws.panes.len());
        let relay = queue_terminal(&mut cx, &hello);
        cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| {
                ws.on_new_terminal_tab(&NewTerminalTab, window, cx)
            })
        });
        workspace.read_with(&cx, |ws, _| {
            assert_eq!(ws.panes.len(), panes, "a shell opened on this computer")
        });
        let tab = expect_open(&mut cx, &relay, "t1");
        let tab_of = |pane, cx: &mut VisualTestContext| {
            workspace.read_with(cx, |ws, _| ws.pane_location(pane).unwrap())
        };
        assert_ne!(tab_of(tab, &mut cx), tab_of(relay_pane, &mut cx));

        cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| ws.reveal_pane(relay_pane, window, cx))
        });
        let relay = queue_terminal(&mut cx, &hello);
        cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| {
                ws.on_new_terminal_pane(&NewTerminalPane, window, cx)
            })
        });
        let beside = expect_open(&mut cx, &relay, "t2");
        assert_eq!(tab_of(beside, &mut cx), tab_of(relay_pane, &mut cx));
    }

    /// A shell of another machine, focused, points the docked Memory at that
    /// machine's Engram for the shell's folder there (and Git and Files at
    /// that folder), as its agent's pane does; on a machine whose server
    /// doesn't read its Engram, Memory says why instead of reading this
    /// computer's.
    #[gpui_kit::test]
    fn a_relay_terminal_keeps_memory_on_its_machine(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let dir = Scratch(std::env::temp_dir().join(format!(
            "gentle-relay-memory-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        )));
        let (workspace, mut cx) =
            drawn_workspace(cx, Space::new("app".into(), dir.0.clone()), 1280., 1.);
        let docked = |engram: bool, cx: &mut VisualTestContext| {
            let saved = SavedMachine {
                name: "studio".into(),
                host: "127.0.0.1".into(),
                port: 1,
                fingerprint: format!("SHA256:studio-{engram}"),
            };
            let hello = serde_json::json!({"type":"hello", "version":1,
                "terminalSessions":true, "exec":true, "engram":engram, "files":true});
            let (follower, _peer) = relay_pair();
            let (desktop, _shell) = relay_pair();
            cx.update(|window, cx| {
                remote::load(Some(dir.0.join("s")), Some(dir.0.join("r")), false, cx);
                remote::serve_machine(saved.clone(), follower, &hello, vec![], cx);
                cx.set_global(remote::TestTerminalConnections::default());
                remote::set_terminal_list(
                    &saved.fingerprint,
                    vec![TerminalInfo {
                        terminal: "shell".into(),
                        cwd: "/srv/box".into(),
                    }],
                    cx,
                );
                workspace.update(cx, |ws, cx| {
                    ws.ensure_sidebar_memory(window, cx);
                    let memory = ws.sidebar_memory.as_ref().unwrap().0.clone();
                    memory.update(cx, |memory, _| memory.without_engram());
                    let terminal = remote::RelayTerminal::for_test(desktop, "shell");
                    let fingerprint = saved.fingerprint.clone();
                    ws.show_relay_terminal(
                        fingerprint,
                        "studio".into(),
                        terminal,
                        None,
                        window,
                        cx,
                    );
                    ws.sync_docked(window, cx);
                });
            });
            cx.run_until_parked();
            cx.update(|_, cx| {
                let there = remote::terminal_folder(&saved.fingerprint, "shell", cx).unwrap();
                workspace.read_with(cx, |ws, cx| {
                    let memory = ws.sidebar_memory.as_ref().unwrap().0.read(cx);
                    let git = ws.focused_remote_git(cx);
                    (
                        there,
                        memory.folder().clone(),
                        memory.unavailable().map(str::to_string),
                        git,
                    )
                })
            })
        };

        let (there, folder, reason, git) = docked(true, &mut cx);
        assert_eq!(there.path(), std::path::Path::new("/srv/box"));
        assert!(there.is_remote());
        assert_eq!(folder, there, "Memory reads the shell's machine");
        assert_eq!(reason, None);
        assert_eq!(git, Some(Ok(there)), "Git runs in the shell's folder there");

        let (there, folder, reason, _) = docked(false, &mut cx);
        assert!(
            folder.is_remote(),
            "never this computer's Engram: {folder:?}"
        );
        assert_ne!(folder, there);
        assert!(reason.is_some_and(|reason| reason.contains("studio")));
    }

    /// A shell of another machine, focused, that `cd`s there: once it
    /// writes (a `cd` prints its prompt), that machine is asked for its
    /// shells' folders again and the docked Git and Memory follow the one
    /// it reports. Never while it writes nothing or a listing is unanswered,
    /// and at most once a second (the last ask kept for when the second is
    /// up).
    #[gpui_kit::test]
    fn a_relay_terminal_after_cd_moves_git_and_memory_there(cx: &mut TestAppContext) {
        use base64::{Engine as _, engine::general_purpose::STANDARD};
        use serde_json::json;

        cx.executor().allow_parking();
        let dir = Scratch(std::env::temp_dir().join(format!(
            "gentle-relay-cd-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        )));
        let (workspace, mut cx) =
            drawn_workspace(cx, Space::new("app".into(), dir.0.clone()), 1280., 1.);
        let saved = SavedMachine {
            name: "studio".into(),
            host: "127.0.0.1".into(),
            port: 1,
            fingerprint: "SHA256:studio-cd".into(),
        };
        let hello = json!({"type":"hello", "version":1,
            "terminalSessions":true, "exec":true, "engram":true, "files":true});
        let (follower, _peer) = relay_pair();
        let (desktop, shell) = relay_pair();
        cx.update(|window, cx| {
            remote::load(Some(dir.0.join("s")), Some(dir.0.join("r")), false, cx);
            remote::serve_machine(saved.clone(), follower, &hello, vec![], cx);
            cx.set_global(remote::TestTerminalConnections::default());
            remote::set_terminal_list(
                &saved.fingerprint,
                vec![TerminalInfo {
                    terminal: "shell".into(),
                    cwd: "/srv/box".into(),
                }],
                cx,
            );
            workspace.update(cx, |ws, cx| {
                ws.ensure_sidebar_memory(window, cx);
                let memory = ws.sidebar_memory.as_ref().unwrap().0.clone();
                memory.update(cx, |memory, _| memory.without_engram());
                let terminal = remote::RelayTerminal::for_test(desktop, "shell");
                let fingerprint = saved.fingerprint.clone();
                ws.show_relay_terminal(fingerprint, "studio".into(), terminal, None, window, cx);
            });
        });
        let pane = workspace.read_with(&cx, |ws, _| ws.focused_pane().unwrap());
        let queued = |cx: &mut VisualTestContext| {
            cx.update(|_, cx| cx.global::<remote::TestTerminalConnections>().0.len())
        };
        let draw = |cx: &mut VisualTestContext| {
            cx.run_until_parked();
            cx.update(|window, cx| {
                let _ = window.draw(cx);
            });
        };
        let relay = queue_terminal(&mut cx, &hello);
        draw(&mut cx);
        draw(&mut cx);
        assert_eq!(queued(&mut cx), 1, "asked while the shell wrote nothing");

        let write = |text: &str| {
            let data = STANDARD.encode(text);
            shell
                .send(&json!({"type":"terminal_output", "terminal":"shell", "data":data}))
                .unwrap();
        };
        write("cd app\r\n$ ");
        let incoming = relay.incoming();
        let mut asked = None;
        redraw_until(&mut cx, |_| {
            asked = incoming.try_recv().ok();
            asked.is_some()
        });
        assert_eq!(asked, Some(json!({"type":"terminal_list", "id":"list"})));
        // Written once its output is read: its title is set with it.
        let wrote = |title: &str, cx: &mut VisualTestContext| {
            write(&format!("x\x1b]0;{title}\x07"));
            redraw_until(cx, |cx| {
                workspace.read_with(cx, |ws, _| ws.pane_title(pane) == title)
            });
            for _ in 0..5 {
                draw(cx);
            }
        };

        // Unanswered, it is never asked again, past the second too.
        let second = queue_terminal(&mut cx, &hello);
        cx.executor().advance_clock(Duration::from_secs(2));
        wrote("busy", &mut cx);
        assert_eq!(
            queued(&mut cx),
            1,
            "asked again while a listing was unanswered"
        );
        relay
            .send(&json!({"type":"terminals", "id":"list",
                "terminals":[{"terminal":"shell", "cwd":"/srv/box/app"}]}))
            .unwrap();
        let at = |path: &str, cx: &mut VisualTestContext| {
            let path = std::path::Path::new(path).to_path_buf();
            cx.update(|window, cx| {
                workspace.update(cx, |ws, cx| {
                    ws.sync_docked(window, cx);
                    let git = ws.focused_remote_git(cx).and_then(Result::ok);
                    let memory = ws.sidebar_memory.as_ref().unwrap().0.read(cx);
                    git.is_some_and(|git| git.is_remote() && git.path() == path)
                        && memory.folder().is_remote()
                        && memory.folder().path() == path
                })
            })
        };
        redraw_until(&mut cx, |cx| at("/srv/box/app", cx));
        // Answered, what it wrote meanwhile is asked for.
        assert_eq!(
            next_record(&mut cx, &second),
            json!({"type":"terminal_list", "id":"list"})
        );
        second
            .send(&json!({"type":"terminals", "id":"list",
                "terminals":[{"terminal":"shell", "cwd":"/srv/box/lib"}]}))
            .unwrap();
        redraw_until(&mut cx, |cx| at("/srv/box/lib", cx));

        // Within the second, a new `cd` waits for it, then is asked for.
        let relay = queue_terminal(&mut cx, &hello);
        write("cd src\r\n$ ");
        wrote("src", &mut cx);
        assert_eq!(queued(&mut cx), 1, "asked again within the second");
        cx.executor().advance_clock(Duration::from_secs(1));
        assert_eq!(
            next_record(&mut cx, &relay),
            json!({"type":"terminal_list", "id":"list"})
        );
        relay
            .send(&json!({"type":"terminals", "id":"list",
                "terminals":[{"terminal":"shell", "cwd":"/srv/box/app/src"}]}))
            .unwrap();
        redraw_until(&mut cx, |cx| at("/srv/box/app/src", cx));
    }

    /// A focused shell of another machine that keeps writing in the same
    /// folder (`tail -f`, a build) has that machine asked less and less
    /// often: each listing that gives the same folders doubles the wait
    /// (1 s, 2 s, 4 s…, on the app's clock); one that gives another folder,
    /// or the shell gaining focus, brings it back to a second.
    #[gpui_kit::test]
    fn a_relay_shell_that_keeps_writing_is_asked_less_often(cx: &mut TestAppContext) {
        use base64::{Engine as _, engine::general_purpose::STANDARD};
        use serde_json::json;

        cx.executor().allow_parking();
        let dir = Scratch(std::env::temp_dir().join(format!(
            "gentle-relay-backoff-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        )));
        let (workspace, mut cx) =
            drawn_workspace(cx, Space::new("app".into(), dir.0.clone()), 1280., 1.);
        let saved = SavedMachine {
            name: "studio".into(),
            host: "127.0.0.1".into(),
            port: 1,
            fingerprint: "SHA256:studio-backoff".into(),
        };
        let hello = json!({"type":"hello", "version":1, "terminalSessions":true, "exec":true});
        let (follower, _peer) = relay_pair();
        let (desktop, shell) = relay_pair();
        cx.update(|window, cx| {
            remote::load(Some(dir.0.join("s")), Some(dir.0.join("r")), false, cx);
            remote::serve_machine(saved.clone(), follower, &hello, vec![], cx);
            cx.set_global(remote::TestTerminalConnections::default());
            remote::set_terminal_list(
                &saved.fingerprint,
                vec![TerminalInfo {
                    terminal: "shell".into(),
                    cwd: "/srv/box".into(),
                }],
                cx,
            );
            workspace.update(cx, |ws, cx| {
                let terminal = remote::RelayTerminal::for_test(desktop, "shell");
                let fingerprint = saved.fingerprint.clone();
                ws.show_relay_terminal(fingerprint, "studio".into(), terminal, None, window, cx);
            });
        });
        let pane = workspace.read_with(&cx, |ws, _| ws.focused_pane().unwrap());
        let draw = |cx: &mut VisualTestContext| {
            cx.run_until_parked();
            cx.update(|window, cx| {
                let _ = window.draw(cx);
            });
        };
        let queued = |cx: &mut VisualTestContext| {
            cx.update(|_, cx| cx.global::<remote::TestTerminalConnections>().0.len())
        };
        // Written once its output is read (its title is set with it).
        let wrote = |title: &str, cx: &mut VisualTestContext| {
            let data = STANDARD.encode(format!("x\x1b]0;{title}\x07"));
            shell
                .send(&json!({"type":"terminal_output", "terminal":"shell", "data":data}))
                .unwrap();
            redraw_until(cx, |cx| {
                workspace.read_with(cx, |ws, _| ws.pane_title(pane) == title)
            });
            draw(cx);
        };
        // The listing asked on `relay`, answered with the shell in `cwd`.
        let answer = |relay: &Connection, cwd: &str, cx: &mut VisualTestContext| {
            assert_eq!(
                next_record(cx, relay),
                json!({"type":"terminal_list", "id":"list"})
            );
            relay
                .send(&json!({"type":"terminals", "id":"list",
                    "terminals":[{"terminal":"shell", "cwd":cwd}]}))
                .unwrap();
            redraw_until(cx, |_| relay.incoming().is_closed());
            draw(cx);
        };
        // Written right after the last answer: nothing is asked until
        // `wait` seconds are up, then it is (0: at once).
        let asked_after = |wait: u64, title: &str, cx: &mut VisualTestContext| {
            let relay = queue_terminal(cx, &hello);
            wrote(title, cx);
            if wait > 0 {
                cx.executor().advance_clock(Duration::from_secs(wait - 1));
                draw(cx);
                assert_eq!(queued(cx), 1, "{title}: asked before {wait} s");
                cx.executor().advance_clock(Duration::from_secs(1));
            }
            relay
        };

        let relay = asked_after(0, "first", &mut cx);
        answer(&relay, "/srv/box", &mut cx);
        let relay = asked_after(2, "same once", &mut cx);
        answer(&relay, "/srv/box", &mut cx);
        let relay = asked_after(4, "same twice", &mut cx);
        answer(&relay, "/srv/box/app", &mut cx);
        let relay = asked_after(1, "moved", &mut cx);
        answer(&relay, "/srv/box/app", &mut cx);

        // Two seconds now, unless the shell gains focus: then one.
        let relay = queue_terminal(&mut cx, &hello);
        wrote("focused", &mut cx);
        cx.update(|window, _| window.activate_window());
        draw(&mut cx);
        draw(&mut cx);
        assert_eq!(queued(&mut cx), 1, "asked on focus without a wait");
        cx.executor().advance_clock(Duration::from_secs(1));
        answer(&relay, "/srv/box/app", &mut cx);
    }

    /// In a tab with panes of this computer and of other machines, the
    /// focused pane decides where a new terminal opens: with a terminal of
    /// this computer focused, here; with another machine's terminal
    /// focused, on that machine in its folder.
    #[gpui_kit::test]
    fn a_mixed_tabs_new_terminal_opens_where_its_focused_pane_is(cx: &mut TestAppContext) {
        use super::super::super::NewTerminalPane;
        use pi_rpc::remote::relay::SessionInfo;
        use remote::{OpenSession, SessionRef};
        use serde_json::json;

        cx.executor().allow_parking();
        let dir = Scratch(std::env::temp_dir().join(format!(
            "gentle-relay-mixed-tab-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        )));
        std::fs::create_dir_all(&dir.0).unwrap();
        let (workspace, mut cx) =
            drawn_workspace(cx, Space::new("app".into(), dir.0.clone()), 1280., 1.);
        let mut app = SessionInfo::named("s1", "app");
        app.cwd = Some("/home/me/app".into());
        let (studio, hello, _follower) = studio_with_terminals(&mut cx, &dir, vec![app]);
        let other = SavedMachine {
            name: "box".into(),
            host: "127.0.0.1".into(),
            port: 1,
            fingerprint: "SHA256:box".into(),
        };
        let (box_follower, _box_peer) = relay_pair();
        let (desktop, _shell) = relay_pair();
        let (agent, local, relay_pane) = cx.update(|window, cx| {
            remote::serve_machine(other.clone(), box_follower, &hello, vec![], cx);
            remote::set_terminal_list(
                &other.fingerprint,
                vec![TerminalInfo {
                    terminal: "shell".into(),
                    cwd: "/srv/box".into(),
                }],
                cx,
            );
            workspace.update(cx, |ws, cx| {
                let at = SessionRef {
                    machine: studio.fingerprint.clone(),
                    machine_name: studio.name.clone(),
                    session: "s1".into(),
                    title: "app".into(),
                };
                ws.on_open_remote_session(&OpenSession(at), window, cx);
                let agent = ws.focused_pane().unwrap();
                ws.tile(Some((PaneKind::Terminal, dir.0.clone())), window, cx);
                let local = ws.focused_pane().unwrap();
                let terminal = remote::RelayTerminal::for_test(desktop, "shell");
                let (fingerprint, title) = (other.fingerprint.clone(), "box".into());
                ws.show_relay_terminal(fingerprint, title, terminal, Some(agent), window, cx);
                (agent, local, ws.focused_pane().unwrap())
            })
        });
        workspace.read_with(&cx, |ws, _| {
            let tab = ws.pane_location(agent).unwrap();
            assert_eq!(ws.pane_location(local).unwrap(), tab, "not one tab");
            assert_eq!(ws.pane_location(relay_pane).unwrap(), tab, "not one tab");
        });

        // This computer's terminal focused: a shell here, nothing asked of
        // any machine.
        let relay = queue_terminal(&mut cx, &hello);
        let panes = cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| {
                ws.reveal_pane(local, window, cx);
                assert_eq!(ws.tab_terminal_start(cx), None);
                let panes = ws.panes.len();
                ws.on_new_terminal_pane(&NewTerminalPane, window, cx);
                panes
            })
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert_eq!(workspace.read(cx).panes.len(), panes + 1, "no shell here");
            assert_eq!(cx.global::<remote::TestTerminalConnections>().0.len(), 1);
        });

        // The other machine's terminal focused: on that machine.
        cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| {
                ws.reveal_pane(relay_pane, window, cx);
                ws.on_new_terminal_pane(&NewTerminalPane, window, cx);
            })
        });
        assert_eq!(
            next_record(&mut cx, &relay),
            json!({"type":"terminal_open", "id":"open", "cwd":"/srv/box",
                "rows":24, "cols":80})
        );
    }

    /// History's Open terminal on another machine's repository opens a
    /// terminal on that machine in the repository's folder, as a remote
    /// tab's new terminal does; on a machine that can't open one, it says
    /// why in terms of terminals and asks nothing of it.
    #[gpui_kit::test]
    fn a_remote_repositorys_open_terminal_opens_on_its_machine(cx: &mut TestAppContext) {
        use serde_json::json;

        cx.executor().allow_parking();
        let dir = Scratch(std::env::temp_dir().join(format!(
            "gentle-relay-history-terminal-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        )));
        let (workspace, mut cx) =
            drawn_workspace(cx, Space::new("app".into(), dir.0.clone()), 1280., 1.);
        let (studio, hello, _follower) = studio_with_terminals(&mut cx, &dir, vec![]);
        let old = SavedMachine {
            name: "old".into(),
            host: "127.0.0.1".into(),
            port: 1,
            fingerprint: "SHA256:old".into(),
        };
        let (old_follower, _old_peer) = relay_pair();
        cx.update(|_, cx| {
            let without = json!({"type":"hello", "version":1, "exec":true});
            remote::serve_machine(old.clone(), old_follower, &without, vec![], cx);
        });
        let open = |saved: &SavedMachine, cx: &mut VisualTestContext| {
            let action = remote::OpenTerminal {
                machine: saved.fingerprint.clone(),
                name: saved.name.clone(),
                cwd: "/home/me/repo".into(),
            };
            cx.update(|window, cx| {
                workspace.update(cx, |ws, cx| {
                    ws.on_open_machine_terminal(&action, window, cx)
                })
            });
        };

        let relay = queue_terminal(&mut cx, &hello);
        open(&studio, &mut cx);
        assert_eq!(
            next_record(&mut cx, &relay),
            json!({"type":"terminal_open", "id":"open", "cwd":"/home/me/repo",
                "rows":24, "cols":80})
        );
        relay
            .send(&json!({"type":"terminal_opened", "id":"open", "terminal":"t1"}))
            .unwrap();
        redraw_until(&mut cx, |cx| {
            workspace.read_with(cx, |ws, cx| {
                ws.relay_terminal_pane(&studio.fingerprint, "t1", cx)
                    .is_some()
            })
        });

        let _unused = queue_terminal(&mut cx, &hello);
        let (panes, shown) = cx.update(|window, cx| {
            (
                workspace.read(cx).panes.len(),
                window.notifications(cx).len(),
            )
        });
        open(&old, &mut cx);
        cx.run_until_parked();
        cx.update(|window, cx| {
            assert_eq!(workspace.read(cx).panes.len(), panes);
            assert_eq!(window.notifications(cx).len(), shown + 1);
            assert_eq!(cx.global::<remote::TestTerminalConnections>().0.len(), 1);
        });
    }

    /// A remote tab whose machine can't open a terminal for it says why in
    /// terms of terminals (its server doesn't offer them, or it isn't
    /// connected), opens nothing here and asks nothing of the machine.
    #[gpui_kit::test]
    fn a_remote_tabs_terminal_refusal_says_why_in_terms_of_terminals(cx: &mut TestAppContext) {
        use super::super::super::{NewTerminalPane, NewTerminalTab};
        use crate::shared::language;
        use pi_rpc::remote::relay::SessionInfo;
        use remote::{OpenSession, SessionRef};
        use serde_json::json;

        cx.executor().allow_parking();
        let dir = Scratch(std::env::temp_dir().join(format!(
            "gentle-relay-refusal-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        )));
        let (workspace, mut cx) =
            drawn_workspace(cx, Space::new("app".into(), dir.0.clone()), 1280., 1.);
        let mut app = SessionInfo::named("s1", "app");
        app.cwd = Some("/home/me/app".into());
        let (studio, hello, _follower) = studio_with_terminals(&mut cx, &dir, vec![app.clone()]);
        let old = SavedMachine {
            name: "old".into(),
            host: "127.0.0.1".into(),
            port: 1,
            fingerprint: "SHA256:old".into(),
        };
        let (old_follower, _old_peer) = relay_pair();
        cx.update(|_, cx| {
            let without = json!({"type":"hello", "version":1, "exec":true});
            remote::serve_machine(old.clone(), old_follower, &without, vec![app], cx);
        });
        let _unused = queue_terminal(&mut cx, &hello);
        let refused = |saved: &SavedMachine, key: &'static str, cx: &mut VisualTestContext| {
            let at = SessionRef {
                machine: saved.fingerprint.clone(),
                machine_name: saved.name.clone(),
                session: "s1".into(),
                title: "app".into(),
            };
            cx.update(|window, cx| {
                workspace.update(cx, |ws, cx| {
                    ws.on_open_remote_session(&OpenSession(at), window, cx)
                })
            });
            let (panes, shown) = cx.update(|window, cx| {
                (
                    workspace.read(cx).panes.len(),
                    window.notifications(cx).len(),
                )
            });
            cx.update(|window, cx| {
                let why = language::text(cx, key).replace("{}", &saved.name);
                workspace.update(cx, |ws, cx| {
                    let start = Some((saved.fingerprint.clone(), Err(why)));
                    assert_eq!(ws.tab_terminal_start(cx), start);
                    ws.on_new_terminal_tab(&NewTerminalTab, window, cx);
                    ws.on_new_terminal_pane(&NewTerminalPane, window, cx);
                })
            });
            cx.run_until_parked();
            cx.update(|window, cx| {
                assert_eq!(workspace.read(cx).panes.len(), panes);
                assert_eq!(window.notifications(cx).len(), shown + 2);
                assert_eq!(cx.global::<remote::TestTerminalConnections>().0.len(), 1);
            });
        };
        refused(&old, "remote.terminal_unoffered", &mut cx);
        cx.update(|_, cx| remote::reconnect(&studio.fingerprint, None, &hello, cx));
        refused(&studio, "remote.terminal_offline", &mut cx);
    }

    /// Closing a detached relay pane whose machine never answers the close
    /// ends in a warning and closes the pane, instead of "Ending terminal…"
    /// for good.
    #[gpui_kit::test]
    fn a_silent_relay_ends_closing_a_detached_pane_with_a_warning(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let dir = Scratch(std::env::temp_dir().join(format!(
            "gentle-relay-silent-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        )));
        let (workspace, mut cx) =
            drawn_workspace(cx, Space::new("app".into(), dir.0.clone()), 1280., 1.);
        let (studio, hello, _follower) = studio_with_terminals(&mut cx, &dir, vec![]);
        let silent = queue_terminal(&mut cx, &hello);
        let (desktop, shell) = relay_pair();
        let (pane, view) = cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| {
                let terminal = remote::RelayTerminal::for_test(desktop, "shell");
                let (fingerprint, title) = (studio.fingerprint.clone(), "studio".into());
                ws.show_relay_terminal(fingerprint, title, terminal, None, window, cx);
                let pane = ws.focused_pane().unwrap();
                (pane, ws.panes[&pane].terminal_view().unwrap())
            })
        });
        drop(shell);
        redraw_until(&mut cx, |cx| view.read_with(cx, |v, _| v.can_reattach()));
        let notices = cx.update(|window, cx| window.notifications(cx).len());
        cx.update(|window, cx| workspace.update(cx, |ws, cx| ws.close_pane(pane, window, cx)));
        assert_eq!(next_record(&mut cx, &silent)["type"], "terminal_close");
        // Past the request's 10 s, before the warning's own timeout.
        cx.executor().advance_clock(Duration::from_secs(11));
        redraw_until(&mut cx, |cx| {
            workspace.read_with(cx, |ws, _| !ws.panes.contains_key(&pane))
        });
        assert_eq!(cx.update(|w, cx| w.notifications(cx).len()), notices + 1);
    }

    /// A machine whose terminals can't be listed says so under it, once;
    /// a later listing that works clears it.
    #[gpui_kit::test]
    fn a_failed_terminal_listing_shows_under_its_machine(cx: &mut TestAppContext) {
        use serde_json::json;

        cx.executor().allow_parking();
        let dir = Scratch(std::env::temp_dir().join(format!(
            "gentle-relay-list-error-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        )));
        let (workspace, mut cx) =
            drawn_workspace(cx, Space::new("app".into(), dir.0.clone()), 1280., 1.);
        cx.update(|_, cx| {
            workspace.update(cx, |ws, cx| ws.set_tab_layout(TabLayout::Vertical, cx))
        });
        let (studio, hello, _follower) = studio_with_terminals(&mut cx, &dir, vec![]);
        let list = |answer: serde_json::Value, cx: &mut VisualTestContext| {
            let relay = queue_terminal(cx, &hello);
            cx.update(|_, cx| remote::refresh_terminals(&studio.fingerprint, cx));
            assert_eq!(
                next_record(cx, &relay),
                json!({"type":"terminal_list", "id":"list"})
            );
            relay.send(&answer).unwrap();
            redraw_until(cx, |_| relay.incoming().is_closed());
        };
        list(
            json!({"type":"error", "id":"list", "message":"no ptys"}),
            &mut cx,
        );
        redraw_until(&mut cx, |cx| {
            cx.debug_bounds("machine-terminals-error").is_some()
        });
        // The whole reason, not only its outermost line.
        let why = |cx: &mut VisualTestContext| {
            cx.update(|_, cx| {
                let machine = remote::terminal_machine(&studio.fingerprint, "studio", cx);
                machine.unwrap().terminals_error.clone()
            })
        };
        list(
            json!({"type":"terminals", "id":"list", "terminals":[{"terminal":"t"}]}),
            &mut cx,
        );
        redraw_until(&mut cx, |cx| why(cx).as_deref() != Some("no ptys"));
        assert_eq!(
            why(&mut cx).as_deref(),
            Some("invalid terminal listing: missing field `cwd`")
        );
        list(
            json!({"type":"terminals", "id":"list", "terminals":[]}),
            &mut cx,
        );
        redraw_until(&mut cx, |cx| {
            cx.debug_bounds("machine-terminals-error").is_none()
        });
    }

    /// A workspace's count in the Accordion leaves out, once each, the tabs
    /// that list under Machines: another machine's session and a relay
    /// terminal of a listed machine.
    #[gpui_kit::test]
    fn the_accordion_counts_only_the_tabs_it_lists(cx: &mut TestAppContext) {
        use pi_rpc::remote::relay::SessionInfo;
        use remote::{OpenSession, SessionRef};

        cx.executor().allow_parking();
        let dir = Scratch(std::env::temp_dir().join(format!(
            "gentle-accordion-count-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        )));
        let (workspace, mut cx) =
            drawn_workspace(cx, Space::new("app".into(), dir.0.clone()), 1280., 1.);
        let session = SessionInfo::named("s1", "app");
        let (studio, _hello, _follower) = studio_with_terminals(&mut cx, &dir, vec![session]);
        let (desktop, _shell) = relay_pair();
        let count = |cx: &mut VisualTestContext| {
            workspace.read_with(cx, |ws, cx| ws.accordion_tab_count(0, cx))
        };
        let before = count(&mut cx);
        cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| {
                let root = ws.root();
                ws.open_tab(PaneKind::Terminal, root, None, None, window, cx);
                let terminal = remote::RelayTerminal::for_test(desktop, "shell");
                let (fingerprint, title) = (studio.fingerprint.clone(), "studio".into());
                ws.show_relay_terminal(fingerprint, title, terminal, None, window, cx);
                let at = SessionRef {
                    machine: studio.fingerprint.clone(),
                    machine_name: studio.name.clone(),
                    session: "s1".into(),
                    title: "app".into(),
                };
                ws.on_open_remote_session(&OpenSession(at), window, cx);
            })
        });
        assert_eq!(count(&mut cx), before + 1);
    }

    #[gpui_kit::test]
    fn a_tab_with_a_remote_session_listed_asleep_marks_it_asleep(cx: &mut TestAppContext) {
        use pi_rpc::remote::relay::{Activity, SessionInfo};
        use remote::{OpenSession, SessionRef};

        let (workspace, mut cx) = drawn_workspace(
            cx,
            Space::new("app".into(), std::env::temp_dir()),
            1280.,
            1.,
        );
        let studio = SavedMachine {
            name: "studio".into(),
            host: "127.0.0.1".into(),
            port: 1,
            fingerprint: "ssh://me@studio".into(),
        };
        let (desktop, _relay) = relay_pair();
        cx.update(|window, cx| {
            remote::load(None, None, false, cx);
            let mut session = SessionInfo::named("s1", "agent");
            session.activity = Some(Activity::Idle);
            session.hibernated = true;
            remote::serve_machine(
                studio.clone(),
                desktop,
                &serde_json::json!({}),
                vec![session],
                cx,
            );
            workspace.update(cx, |ws, cx| {
                ws.on_open_remote_session(
                    &OpenSession(SessionRef {
                        machine: studio.fingerprint,
                        machine_name: studio.name,
                        session: "s1".into(),
                        title: "agent".into(),
                    }),
                    window,
                    cx,
                );
                assert!(
                    ws.tab_asleep(ws.tab().unwrap(), cx),
                    "the remote session has no strip asleep mark"
                );

                // The remote pane lists under Machines when focused. In a split
                // with a local pane focused, the whole tab also lists under its workspace.
                let root = ws.root();
                ws.tile(Some((PaneKind::Terminal, root)), window, cx);
                let tab = ws.tab().unwrap();
                let entry = ws
                    .sidebar_tabs(ws.current, cx)
                    .into_iter()
                    .find(|row| row.id == tab.id)
                    .unwrap();
                assert!(
                    entry.asleep,
                    "the remote session has no sidebar asleep mark"
                );
                assert!(!entry.failed);
            });
        });
    }

    pub(in crate::features::workspace::sidebars) fn relay_pair() -> (Connection, Connection) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let desktop = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (relay, _) = listener.accept().unwrap();
        (
            Connection::plain(Stream::Tcp(desktop), "relay".into()).unwrap(),
            Connection::plain(Stream::Tcp(relay), "desktop".into()).unwrap(),
        )
    }

    pub(in crate::features::workspace::sidebars) fn next_record(
        cx: &mut VisualTestContext,
        relay: &Connection,
    ) -> serde_json::Value {
        let deadline = Instant::now() + Duration::from_secs(5);
        let incoming = relay.incoming();
        loop {
            cx.run_until_parked();
            if let Ok(record) = incoming.try_recv() {
                return record;
            }
            assert!(Instant::now() < deadline, "relay did not receive request");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    pub(in crate::features::workspace::sidebars) fn redraw_until(
        cx: &mut VisualTestContext,
        mut ready: impl FnMut(&mut VisualTestContext) -> bool,
    ) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            cx.run_until_parked();
            cx.update(|window, cx| {
                let _ = window.draw(cx);
            });
            if ready(cx) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "expected sidebar state did not render"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn exercise_launcher(cx: &mut TestAppContext, saved: SavedMachine, enabled: bool) {
        let scratch = Scratch(std::env::temp_dir().join(format!(
            "gentle-relay-launcher-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        )));
        std::fs::create_dir_all(&scratch.0).unwrap();
        let (workspace, mut cx) =
            drawn_workspace(cx, Space::new("app".into(), scratch.0.clone()), 1280., 1.);
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let ours = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (theirs, _) = listener.accept().unwrap();
        let connection = Connection::plain(Stream::Tcp(ours), "relay".into()).unwrap();
        let relay = Connection::plain(Stream::Tcp(theirs), "desktop".into()).unwrap();
        let received = relay.incoming();
        let mut hello = pi_rpc::remote::plain::hello();
        if enabled {
            hello["terminalSessions"] = true.into();
        }
        cx.update(|window, cx| {
            remote::load(
                Some(scratch.0.join("settings.json")),
                Some(scratch.0.join("remote")),
                false,
                cx,
            );
            remote::serve_machine(saved, connection, &hello, Vec::new(), cx);
            workspace.update(cx, |ws, cx| ws.set_tab_layout(TabLayout::Vertical, cx));
            let _ = window.draw(cx);
        });
        let click = |cx: &mut gpui_kit::VisualTestContext, selector| {
            let at = cx.debug_bounds(selector).expect(selector).center();
            cx.simulate_click(at, gpui_kit::Modifiers::none());
            cx.run_until_parked();
            cx.update(|window, cx| {
                let _ = window.draw(cx);
            });
        };
        let picker = |cx: &mut gpui_kit::VisualTestContext| {
            workspace.read_with(cx, |ws, _| {
                matches!(ws.overlay, Some((Overlay::Explorer(_), _)))
            })
        };
        let notices = |cx: &mut gpui_kit::VisualTestContext| {
            cx.update(|window, cx| window.notifications(cx).len())
        };
        let before = notices(&mut cx);
        click(&mut cx, "machine-launcher");
        assert!(!picker(&mut cx), "opening + should not choose Agent yet");
        click(&mut cx, "Terminal");
        assert!(!picker(&mut cx), "Terminal should not open a picker");
        if enabled {
            let deadline = Instant::now() + Duration::from_secs(5);
            while notices(&mut cx) == before {
                assert!(Instant::now() < deadline, "Terminal did not try to connect");
                std::thread::sleep(Duration::from_millis(5));
                cx.run_until_parked();
            }
            assert_eq!(notices(&mut cx), before + 1, "fresh connection refusal");
            assert!(
                !picker(&mut cx),
                "Terminal refusal should not open a picker"
            );
        } else {
            assert_eq!(
                notices(&mut cx),
                before,
                "disabled Terminal tried to launch"
            );
        }
        assert!(
            received.try_recv().is_err(),
            "Terminal used the Agent follower"
        );
        if cx.debug_bounds("Agent").is_none() {
            click(&mut cx, "machine-launcher");
        }
        click(&mut cx, "Agent");
        assert!(
            picker(&mut cx),
            "Agent should open the existing remote picker"
        );
        let browse = smol::block_on(smol::future::or(
            async { received.recv().await.ok() },
            async {
                smol::Timer::after(Duration::from_secs(5)).await;
                None
            },
        ))
        .expect("picker should browse the remote folder");
        assert_eq!(browse["type"], "browse");
        assert_eq!(browse["path"], "~");
    }
}

#[cfg(all(test, unix))]
mod tests {
    use gpui_kit::TestAppContext;
    use gpui_kit::component::WindowExt as _;
    use pi_rpc::remote::relay::SessionInfo;

    // Not a glob: GPUI exports a `test` attribute that would shadow `#[test]`.
    use gentle_core::remote_tab_close::RemoteTabClose;

    use super::super::super::remote_close;
    use super::super::super::render::tests::drawn_workspace;
    use super::super::super::{Space, Tab, TabState};
    use super::{Placement, SavedMachine, SessionRef, remote};
    use crate::features::workspaces::{SavedPane, SavedTab};
    use crate::shared::pane::{PaneKind, PaneTree};
    use gentle_core::remote_machines::SshAddress;

    use super::Scratch;

    fn listed(id: &str, cwd: &std::path::Path) -> SessionInfo {
        SessionInfo {
            cwd: Some(cwd.to_string_lossy().into_owned()),
            ..SessionInfo::named(id, id)
        }
    }

    /// A tab not built yet whose agent runs in this machine's server as
    /// `served`, in `root`.
    fn served_tab(id: usize, served: &str, root: &std::path::Path) -> Tab {
        Tab {
            id,
            pinned: false,
            state: TabState::Unbuilt(SavedTab {
                layout: PaneTree::Leaf(SavedPane {
                    kind: PaneKind::Agent,
                    cwd: root.to_path_buf(),
                    path: None,
                    session: None,
                    title: Some(served.into()),
                    served: Some(served.into()),
                }),
                pinned: false,
                focused: 0,
                stamps: Default::default(),
            }),
        }
    }

    /// A machine's connection whose other end records each message sent.
    fn recorded() -> (
        pi_rpc::remote::Connection,
        std::sync::mpsc::Receiver<serde_json::Value>,
    ) {
        use std::io::BufRead as _;

        let (ours, theirs) = std::os::unix::net::UnixStream::pair().unwrap();
        let connection =
            pi_rpc::remote::Connection::plain(pi_rpc::remote::Stream::Unix(ours), "here".into())
                .unwrap();
        let (sent, received) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for line in std::io::BufReader::new(theirs).lines() {
                let Ok(line) = line else { break };
                if let Ok(message) = serde_json::from_str::<serde_json::Value>(&line) {
                    let _ = sent.send(message);
                }
            }
        });
        (connection, received)
    }

    /// Nothing that lets go of a session (`close` or `detach`) was sent.
    fn lets_go_nothing(received: &std::sync::mpsc::Receiver<serde_json::Value>) {
        while let Ok(message) = received.try_recv() {
            assert!(
                !matches!(message["type"].as_str(), Some("close" | "detach")),
                "the tab let go of its session: {message}"
            );
        }
    }

    /// The next `close` or `detach` sent, whichever comes first: how a tab
    /// lets go of its session. Sends go out on the connection's own thread:
    /// the wait is long enough for a loaded machine, and ends as one comes.
    fn let_go(received: &std::sync::mpsc::Receiver<serde_json::Value>) -> serde_json::Value {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while let Some(left) = deadline.checked_duration_since(std::time::Instant::now()) {
            match received.recv_timeout(left) {
                Ok(message) if matches!(message["type"].as_str(), Some("close" | "detach")) => {
                    return message;
                }
                Ok(_) | Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        panic!("the tab sent neither close nor detach");
    }

    /// A `close` of a session no tab follows: whatever was sent before it
    /// on `machine`'s connection came first.
    fn mark(machine: &str, cx: &mut gpui_kit::VisualTestContext) -> serde_json::Value {
        cx.update(|_, cx| remote::close_session(machine, "mark", None, cx))
            .unwrap();
        serde_json::json!({"type": "close", "session": "mark"})
    }

    /// Closing a tab ends its agent in this machine's server, which keeps it
    /// running hidden for a while: no detached row, and reopening the tab
    /// follows the same session. "Leave running in background" only
    /// detaches: that session lists as detached.
    #[gpui_kit::test]
    fn closing_a_served_tab_ends_it_undoably_and_leaving_it_running_detaches_it(
        cx: &mut TestAppContext,
    ) {
        let scratch = Scratch(std::env::temp_dir().join(format!(
            "gentle-undo-close-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        )));
        let root = scratch.0.join("app");
        std::fs::create_dir_all(&root).unwrap();
        let mut space = Space::new("app".into(), root.clone());
        space.tabs.push(served_tab(1, "closed", &root));
        space.tabs.push(served_tab(2, "kept", &root));
        // The tabs keep their session views without starting an agent.
        cx.update(|cx| {
            cx.set_global(crate::features::session::InertTestBackend(
                Default::default(),
            ))
        });
        let (workspace, mut cx) = drawn_workspace(cx, space, 1280., 1.);
        let (store, dir) = (scratch.0.join("settings.json"), scratch.0.join("remote"));
        cx.update(|_, cx| remote::load(Some(store), Some(dir), false, cx));
        let (connection, received) = recorded();
        let sessions = vec![listed("closed", &root), listed("kept", &root)];
        cx.update(|_, cx| remote::serve_this_machine(connection, sessions, cx));
        cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| {
                ws.ensure_tab_built(0, 0, window, cx);
                ws.ensure_tab_built(0, 1, window, cx);
                // Both run in the server: both offer to be left running.
                let tabs = &ws.spaces[0].tabs;
                assert!(tabs.iter().all(|tab| ws.tab_runs_on_server(tab, cx)));
            })
        });
        let detached = |cx: &mut gpui_kit::VisualTestContext| {
            workspace.update(cx, |ws, cx| {
                ws.detached_sessions(cx)
                    .into_iter()
                    .map(|d| (d.at.session, d.placement))
                    .collect::<Vec<_>>()
            })
        };
        // ×: the agent ends with an undo window, and lists nowhere.
        cx.update(|window, cx| workspace.update(cx, |ws, cx| ws.close_tab(0, window, cx)));
        assert_eq!(
            let_go(&received),
            serde_json::json!({"type": "close", "session": "closed", "undo": 300})
        );
        assert_eq!(detached(&mut cx), []);

        // ⇧⌘T: the tab comes back on the same session.
        let reopened = cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| {
                ws.reopen_closed(window, cx);
                let pane = ws.focused_pane().unwrap();
                let session = ws.panes[&pane].session.clone().unwrap();
                session.read(cx).served().map(str::to_string)
            })
        });
        assert_eq!(reopened.as_deref(), Some("closed"));

        // Left running: nothing ends, and it lists detached in its workspace.
        cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| {
                let id = ws.spaces[0]
                    .tabs
                    .iter()
                    .find(|tab| {
                        tab.leaves().into_iter().any(|pane| {
                            ws.pane_agent(pane, cx)
                                .is_some_and(|agent| agent.read(cx).served() == Some("kept"))
                        })
                    })
                    .unwrap()
                    .id;
                ws.leave_tab_running(0, id, window, cx);
            })
        });
        let mark = mark(gentle_core::remote_machines::THIS_MACHINE, &mut cx);
        assert_eq!(let_go(&received), mark);
        assert_eq!(
            detached(&mut cx),
            [("kept".to_string(), Placement::Workspace(0))]
        );
    }

    /// Another machine's server keeps a closed tab's session the same way:
    /// it ends with an undo window, and reopening follows it again.
    #[gpui_kit::test]
    fn closing_another_servers_tab_ends_it_undoably_and_reopening_follows_it(
        cx: &mut TestAppContext,
    ) {
        let scratch = Scratch(std::env::temp_dir().join(format!(
            "gentle-undo-remote-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        )));
        let root = scratch.0.join("app");
        std::fs::create_dir_all(&root).unwrap();
        cx.update(|cx| {
            cx.set_global(crate::features::session::InertTestBackend(
                Default::default(),
            ))
        });
        let (workspace, mut cx) = drawn_workspace(cx, Space::new("app".into(), root), 1280., 1.);
        let (store, dir) = (scratch.0.join("settings.json"), scratch.0.join("remote"));
        cx.update(|_, cx| remote::load(Some(store), Some(dir), false, cx));
        let saved = SavedMachine::over_ssh(&SshAddress::parse("ssh://me@box").unwrap());
        let at = SessionRef {
            machine: saved.fingerprint.clone(),
            machine_name: saved.name.clone(),
            session: "far".into(),
            title: "far".into(),
        };
        let (connection, received) = recorded();
        let sessions = vec![SessionInfo::named("far", "far")];
        let hello = serde_json::json!({"type": "hello", "version": 1, "closeUndo": true});
        cx.update(|_, cx| remote::serve_machine(saved, connection, &hello, sessions, cx));
        cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| {
                ws.on_open_remote_session(&remote::OpenSession(at.clone()), window, cx);
                let index = ws.spaces[0].active;
                ws.close_tab(index, window, cx);
            })
        });
        assert!(
            !cx.update(|window, cx| window.has_active_dialog(cx)),
            "a server that offers undo is never asked about"
        );
        assert_eq!(
            let_go(&received),
            serde_json::json!({"type": "close", "session": "far", "undo": 300})
        );
        let reopened = cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| {
                ws.reopen_closed(window, cx);
                let pane = ws.focused_pane().unwrap();
                let session = ws.panes[&pane].session.clone().unwrap();
                session.read(cx).remote_session().cloned()
            })
        });
        assert_eq!(reopened, Some(at));
    }

    /// A server from before the undo window stops an agent on any `close`:
    /// closing its tab asks first, and "End it" sends the plain close.
    #[gpui_kit::test]
    fn closing_a_tab_of_a_server_without_undo_asks_and_ends_it_plainly(cx: &mut TestAppContext) {
        let scratch = Scratch(std::env::temp_dir().join(format!(
            "gentle-no-undo-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        )));
        let root = scratch.0.join("app");
        std::fs::create_dir_all(&root).unwrap();
        // No inert backend: the tab follows the session (`attach`), as a
        // remote tab starts no agent here.
        let (workspace, mut cx) = drawn_workspace(cx, Space::new("app".into(), root), 1280., 1.);
        let (store, dir) = (scratch.0.join("settings.json"), scratch.0.join("remote"));
        cx.update(|_, cx| remote::load(Some(store), Some(dir), false, cx));
        let saved = SavedMachine::over_ssh(&SshAddress::parse("ssh://me@old").unwrap());
        let fingerprint = saved.fingerprint.clone();
        let at = SessionRef {
            machine: saved.fingerprint.clone(),
            machine_name: saved.name.clone(),
            session: "far".into(),
            title: "far".into(),
        };
        let (connection, received) = recorded();
        let sessions = vec![SessionInfo::named("far", "far")];
        // Its hello says nothing about closing with undo.
        let hello = pi_rpc::remote::plain::hello();
        cx.update(|_, cx| remote::serve_machine(saved, connection, &hello, sessions, cx));
        cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| {
                ws.on_open_remote_session(&remote::OpenSession(at), window, cx);
                let index = ws.spaces[0].active;
                ws.close_tab(index, window, cx);
            })
        });
        assert!(
            cx.update(|window, cx| window.has_active_dialog(cx)),
            "a server without undo asks before closing"
        );
        answer_close(&workspace, &mut cx, RemoteTabClose::End, false);
        assert_eq!(
            let_go(&received),
            serde_json::json!({"type": "close", "session": "far"})
        );
        let listed = cx.update(|_, cx| {
            remote::get(cx)
                .unwrap()
                .machines()
                .iter()
                .find(|machine| machine.saved.fingerprint == fingerprint)
                .map(|machine| machine.sessions.len())
        });
        assert_eq!(listed, Some(1));
    }

    /// Another machine's server, which closes with undo, and its session
    /// `far` in a workspace rooted in `root`, with nothing to start here.
    fn far_session(
        cx: &mut TestAppContext,
        scratch: &Scratch,
    ) -> (
        gpui::Entity<super::super::super::Workspace>,
        gpui_kit::VisualTestContext,
        SessionRef,
        std::sync::mpsc::Receiver<serde_json::Value>,
    ) {
        let root = scratch.0.join("app");
        std::fs::create_dir_all(&root).unwrap();
        // No inert backend: the tab follows the session (`attach`), as a
        // remote tab starts no agent here.
        let (workspace, mut cx) = drawn_workspace(cx, Space::new("app".into(), root), 1280., 1.);
        let (store, dir) = (scratch.0.join("settings.json"), scratch.0.join("remote"));
        cx.update(|_, cx| remote::load(Some(store), Some(dir), false, cx));
        let saved = SavedMachine::over_ssh(&SshAddress::parse("ssh://me@box").unwrap());
        let at = SessionRef {
            machine: saved.fingerprint.clone(),
            machine_name: saved.name.clone(),
            session: "far".into(),
            title: "far".into(),
        };
        let (connection, received) = recorded();
        let sessions = vec![SessionInfo::named("far", "far")];
        let hello = serde_json::json!({"type": "hello", "version": 1, "closeUndo": true});
        cx.update(|_, cx| remote::serve_machine(saved, connection, &hello, sessions, cx));
        (workspace, cx, at, received)
    }

    /// Answer the question with `answer` for the workspace's first tab.
    fn answer_close(
        workspace: &gpui::Entity<super::super::super::Workspace>,
        cx: &mut gpui_kit::VisualTestContext,
        answer: RemoteTabClose,
        remember: bool,
    ) {
        cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| {
                let id = ws.spaces[0].tabs[0].id;
                ws.answer_remote_tab_close(0, id, answer, remember, window, cx);
            })
        });
    }

    /// "End it": a paired machine that doesn't offer undo gets a plain
    /// close, the same one a detached row's × sends.
    #[gpui_kit::test]
    fn ending_a_paired_machines_tab_sends_its_close_without_undo(cx: &mut TestAppContext) {
        let scratch = Scratch(std::env::temp_dir().join(format!(
            "gentle-paired-end-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        )));
        let hello = serde_json::json!({"type": "hello", "version": 1});
        let (workspace, mut cx, at, received) = paired_session(cx, &scratch, &hello);
        cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| {
                ws.on_open_remote_session(&remote::OpenSession(at), window, cx);
                let index = ws.spaces[0].active;
                ws.close_tab(index, window, cx);
            })
        });
        assert!(cx.update(|window, cx| window.has_active_dialog(cx)));
        answer_close(&workspace, &mut cx, RemoteTabClose::End, false);
        assert_eq!(
            let_go(&received),
            serde_json::json!({"type": "close", "session": "far"})
        );
        assert_eq!(
            cx.update(|_, cx| workspace.read(cx).spaces[0].tabs.len()),
            0,
            "the tab closes once the agent is told"
        );
    }

    /// "End it": a paired machine that offers the undo window gets the same
    /// undoable close a server tab does.
    #[gpui_kit::test]
    fn ending_a_paired_machines_tab_sends_its_close_with_undo_when_offered(
        cx: &mut TestAppContext,
    ) {
        let scratch = Scratch(std::env::temp_dir().join(format!(
            "gentle-paired-undo-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        )));
        let hello = serde_json::json!({"type": "hello", "version": 1, "closeUndo": true});
        let (workspace, mut cx, at, received) = paired_session(cx, &scratch, &hello);
        cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| {
                ws.on_open_remote_session(&remote::OpenSession(at), window, cx);
                let index = ws.spaces[0].active;
                ws.close_tab(index, window, cx);
            })
        });
        assert!(cx.update(|window, cx| window.has_active_dialog(cx)));
        answer_close(&workspace, &mut cx, RemoteTabClose::End, false);
        assert_eq!(
            let_go(&received),
            serde_json::json!({"type": "close", "session": "far", "undo": 300})
        );
    }

    /// "Leave it running": nothing is sent to the machine, and the tab
    /// closes leaving its session detached.
    #[gpui_kit::test]
    fn leaving_a_paired_machines_tab_sends_no_close(cx: &mut TestAppContext) {
        let scratch = Scratch(std::env::temp_dir().join(format!(
            "gentle-paired-leave-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        )));
        let hello = serde_json::json!({"type": "hello", "version": 1});
        let (workspace, mut cx, at, received) = paired_session(cx, &scratch, &hello);
        cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| {
                ws.on_open_remote_session(&remote::OpenSession(at), window, cx);
                let index = ws.spaces[0].active;
                ws.close_tab(index, window, cx);
            })
        });
        assert!(cx.update(|window, cx| window.has_active_dialog(cx)));
        answer_close(&workspace, &mut cx, RemoteTabClose::Leave, false);
        assert_eq!(
            let_go(&received),
            serde_json::json!({"type": "detach", "session": "far"})
        );
        assert_eq!(
            cx.update(|_, cx| workspace.read(cx).spaces[0].tabs.len()),
            0,
            "the tab still closes"
        );
    }

    /// A remembered answer skips the question and does what it says, for
    /// both ending and leaving.
    #[gpui_kit::test]
    fn a_remembered_answer_skips_the_question(cx: &mut TestAppContext) {
        let scratch = Scratch(std::env::temp_dir().join(format!(
            "gentle-paired-remember-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        )));
        let hello = serde_json::json!({"type": "hello", "version": 1});
        let (workspace, mut cx, at, received) = paired_session(cx, &scratch, &hello);
        cx.update(|_, cx| {
            cx.set_global(remote_close::Choice(RemoteTabClose::End));
        });
        cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| {
                ws.on_open_remote_session(&remote::OpenSession(at.clone()), window, cx);
                let index = ws.spaces[0].active;
                ws.close_tab(index, window, cx);
            })
        });
        assert!(
            !cx.update(|window, cx| window.has_active_dialog(cx)),
            "a remembered answer asks nothing"
        );
        assert_eq!(
            let_go(&received),
            serde_json::json!({"type": "close", "session": "far"})
        );
        // Its detach follows the close; consume it before the next tab.
        assert_eq!(
            let_go(&received),
            serde_json::json!({"type": "detach", "session": "far"})
        );

        cx.update(|_, cx| {
            cx.set_global(remote_close::Choice(RemoteTabClose::Leave));
        });
        cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| {
                ws.on_open_remote_session(&remote::OpenSession(at), window, cx);
                let index = ws.spaces[0].active;
                ws.close_tab(index, window, cx);
            })
        });
        assert!(!cx.update(|window, cx| window.has_active_dialog(cx)));
        assert_eq!(
            let_go(&received),
            serde_json::json!({"type": "detach", "session": "far"})
        );
    }

    /// Cancel (also Escape) keeps the tab and sends nothing.
    #[gpui_kit::test]
    fn cancelling_the_question_keeps_the_tab(cx: &mut TestAppContext) {
        let scratch = Scratch(std::env::temp_dir().join(format!(
            "gentle-paired-cancel-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        )));
        let hello = serde_json::json!({"type": "hello", "version": 1});
        let (workspace, mut cx, at, received) = paired_session(cx, &scratch, &hello);
        cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| {
                ws.on_open_remote_session(&remote::OpenSession(at), window, cx);
                let index = ws.spaces[0].active;
                ws.close_tab(index, window, cx);
            })
        });
        assert!(cx.update(|window, cx| window.has_active_dialog(cx)));
        cx.update(|window, cx| window.close_dialog(cx));
        assert!(!cx.update(|window, cx| window.has_active_dialog(cx)));
        assert_eq!(
            cx.update(|_, cx| workspace.read(cx).spaces[0].tabs.len()),
            1,
            "the tab stays"
        );
        lets_go_nothing(&received);
    }

    /// A tab of this app's own server keeps its undoable close and is never
    /// asked about.
    #[gpui_kit::test]
    fn closing_a_served_tabs_tab_never_asks(cx: &mut TestAppContext) {
        let scratch = Scratch(std::env::temp_dir().join(format!(
            "gentle-served-no-ask-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        )));
        let root = scratch.0.join("app");
        std::fs::create_dir_all(&root).unwrap();
        let mut space = Space::new("app".into(), root.clone());
        space.tabs.push(served_tab(1, "closed", &root));
        cx.update(|cx| {
            cx.set_global(crate::features::session::InertTestBackend(
                Default::default(),
            ))
        });
        let (workspace, mut cx) = drawn_workspace(cx, space, 1280., 1.);
        let (store, dir) = (scratch.0.join("settings.json"), scratch.0.join("remote"));
        cx.update(|_, cx| remote::load(Some(store), Some(dir), false, cx));
        let (connection, received) = recorded();
        let sessions = vec![listed("closed", &root)];
        cx.update(|_, cx| remote::serve_this_machine(connection, sessions, cx));
        cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| {
                ws.ensure_tab_built(0, 0, window, cx);
                ws.close_tab(0, window, cx);
            })
        });
        assert!(!cx.update(|window, cx| window.has_active_dialog(cx)));
        assert_eq!(
            let_go(&received),
            serde_json::json!({"type": "close", "session": "closed", "undo": 300})
        );
    }

    /// A paired machine (reached neither over SSH nor the tailnet), which
    /// answers `hello` as its pairing host does, and its session `far` in a
    /// workspace rooted in `root`.
    fn paired_session(
        cx: &mut TestAppContext,
        scratch: &Scratch,
        hello: &serde_json::Value,
    ) -> (
        gpui::Entity<super::super::super::Workspace>,
        gpui_kit::VisualTestContext,
        SessionRef,
        std::sync::mpsc::Receiver<serde_json::Value>,
    ) {
        let root = scratch.0.join("app");
        std::fs::create_dir_all(&root).unwrap();
        let (workspace, mut cx) = drawn_workspace(cx, Space::new("app".into(), root), 1280., 1.);
        let (store, dir) = (scratch.0.join("settings.json"), scratch.0.join("remote"));
        cx.update(|_, cx| remote::load(Some(store), Some(dir), false, cx));
        let saved = SavedMachine {
            name: "mac".into(),
            host: "127.0.0.1".into(),
            port: 1,
            fingerprint: "SHA256:mac".into(),
        };
        let at = SessionRef {
            machine: saved.fingerprint.clone(),
            machine_name: saved.name.clone(),
            session: "far".into(),
            title: "far".into(),
        };
        let (connection, received) = recorded();
        let sessions = vec![SessionInfo::named("far", "far")];
        cx.update(|_, cx| remote::serve_machine(saved, connection, hello, sessions, cx));
        (workspace, cx, at, received)
    }

    /// A paired machine's tab asks before closing: nothing is sent today, so
    /// the person chooses to end the agent there or leave it running.
    #[gpui_kit::test]
    fn closing_a_paired_machines_tab_asks_before_ending_or_leaving_it(cx: &mut TestAppContext) {
        let scratch = Scratch(std::env::temp_dir().join(format!(
            "gentle-paired-ask-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        )));
        let hello = serde_json::json!({"type": "hello", "version": 1});
        let (workspace, mut cx, at, received) = paired_session(cx, &scratch, &hello);
        cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| {
                ws.on_open_remote_session(&remote::OpenSession(at), window, cx);
                let index = ws.spaces[0].active;
                ws.close_tab(index, window, cx);
            })
        });
        assert!(
            cx.update(|window, cx| window.has_active_dialog(cx)),
            "the tab asks before closing"
        );
        lets_go_nothing(&received);
        assert_eq!(
            cx.update(|_, cx| workspace.read(cx).spaces[0].tabs.len()),
            1,
            "the tab waits for the answer"
        );
    }

    /// Removing a workspace leaves the agents its servers run running,
    /// detached, as "Leave running in background" does: a built tab's and
    /// one not built yet. Nothing is closed.
    #[gpui_kit::test]
    fn removing_a_workspace_detaches_its_served_agents(cx: &mut TestAppContext) {
        let scratch = Scratch(std::env::temp_dir().join(format!(
            "gentle-remove-space-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        )));
        let (workspace, mut cx, at, from_far) = far_session(cx, &scratch);
        let other = scratch.0.join("other");
        std::fs::create_dir_all(&other).unwrap();
        let (here, from_here) = recorded();
        let idle = vec![listed("idle", &other)];
        cx.update(|_, cx| remote::serve_this_machine(here, idle, cx));
        cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| {
                let index = ws.push_space(Some("other".into()), other.clone());
                ws.switch_workspace(index, window, cx);
                ws.on_open_remote_session(&remote::OpenSession(at), window, cx);
                ws.spaces[index].tabs.push(served_tab(99, "idle", &other));
                ws.delete_workspace(index, window, cx);
            })
        });
        assert_eq!(
            let_go(&from_far),
            serde_json::json!({"type": "detach", "session": "far"})
        );
        let mark = mark(gentle_core::remote_machines::THIS_MACHINE, &mut cx);
        assert_eq!(let_go(&from_here), mark);
    }

    /// Moving a served tab to another workspace, and quitting (the window's
    /// close quits too), never close its agent: the tab keeps following it,
    /// and quitting only lets go of it, which runs on.
    #[gpui_kit::test]
    fn moving_or_quitting_never_closes_a_served_tab(cx: &mut TestAppContext) {
        let scratch = Scratch(std::env::temp_dir().join(format!(
            "gentle-quit-served-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        )));
        let (workspace, mut cx, at, received) = far_session(cx, &scratch);
        let other = scratch.0.join("other");
        std::fs::create_dir_all(&other).unwrap();
        cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| {
                let index = ws.push_space(Some("other".into()), other.clone());
                ws.on_open_remote_session(&remote::OpenSession(at.clone()), window, cx);
                let pane = ws.focused_pane().unwrap();
                let agent = ws.pane_agent(pane, cx).unwrap();
                let id = ws.spaces[0].tabs[ws.spaces[0].active].id;
                ws.move_tab_to_workspace(id, index, window, cx);
                // The same agent, still following the session.
                let moved = ws.spaces[index].tabs[0].leaves();
                assert_eq!(ws.pane_agent(moved[0], cx), Some(agent.clone()));
                assert_eq!(agent.read(cx).remote_session(), Some(&at));
            })
        });
        drop(workspace);
        cx.quit();
        assert_eq!(
            let_go(&received),
            serde_json::json!({"type": "detach", "session": "far"})
        );
    }

    #[gpui_kit::test]
    fn this_machine_s_sessions_list_once_under_workspaces_and_machines_hides(
        cx: &mut TestAppContext,
    ) {
        let scratch = Scratch(std::env::temp_dir().join(format!(
            "gentle-detached-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        )));
        let root = scratch.0.join("app");
        std::fs::create_dir_all(&root).unwrap();
        // A tab not built yet follows `held`.
        let mut space = Space::new("app".into(), root.clone());
        space.tabs.push(Tab {
            id: 1,
            pinned: false,
            state: TabState::Unbuilt(SavedTab {
                layout: PaneTree::Leaf(SavedPane {
                    kind: PaneKind::Agent,
                    cwd: root.clone(),
                    path: None,
                    session: None,
                    title: Some("held".into()),
                    served: Some("held".into()),
                }),
                pinned: false,
                focused: 0,
                stamps: Default::default(),
            }),
        });
        let (workspace, mut cx) = drawn_workspace(cx, space, 1280., 1.);
        let (store, dir) = (scratch.0.join("settings.json"), scratch.0.join("remote"));
        cx.update(|_, cx| remote::load(Some(store), Some(dir), false, cx));
        let (ours, _theirs) = std::os::unix::net::UnixStream::pair().unwrap();
        let connection =
            pi_rpc::remote::Connection::plain(pi_rpc::remote::Stream::Unix(ours), "here".into())
                .unwrap();
        let sessions = vec![
            listed("held", &root),
            listed("loose", &root.join("src")),
            listed("stray", &scratch.0.join("elsewhere")),
        ];
        cx.update(|_, cx| remote::serve_this_machine(connection, sessions, cx));

        workspace.update(&mut cx, |ws, cx| {
            // Only this machine: no Machines section.
            assert!(ws.machines_section(cx).is_none());
            let detached: Vec<_> = ws
                .detached_sessions(cx)
                .into_iter()
                .map(|d| (d.at.session, d.placement))
                .collect();
            assert_eq!(
                detached,
                [
                    ("loose".to_string(), Placement::Workspace(0)),
                    ("stray".to_string(), Placement::Elsewhere),
                ]
            );
            // Each session once among the tabs and the detached ones.
            let mut titles: Vec<_> = ws
                .palette_tabs(cx)
                .into_iter()
                .map(|tab| (tab.title, tab.detached.is_some()))
                .collect();
            titles.sort();
            assert_eq!(
                titles,
                [
                    ("held".to_string(), false),
                    ("loose".to_string(), true),
                    ("stray".to_string(), true),
                ]
            );
        });
    }

    /// A diff of another machine's repository (a remote tab's change or
    /// commit file) opens as a read-only pane whose content came through
    /// that machine's execs. No path of this computer's keys it, so it never
    /// stands for a file here: it isn't saved (to come back as one), and
    /// splitting it opens nothing. While it is focused, the sidebar's Git
    /// stays on that machine (one in the list).
    #[gpui_kit::test]
    fn a_remote_diff_opens_as_a_pane_of_that_machines_repository(cx: &mut TestAppContext) {
        use super::super::super::SplitAxis;
        use crate::features::files::FileView;
        use crate::features::git;

        let Some(repo) = git::tests::stat_dirty_repo("remote-diff-pane") else {
            return;
        };
        cx.executor().allow_parking();
        let scratch = Scratch(std::env::temp_dir().join(format!(
            "gentle-remote-diff-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        )));
        let root = scratch.0.join("app");
        std::fs::create_dir_all(&root).unwrap();
        let (workspace, mut cx) =
            drawn_workspace(cx, Space::new("app".into(), root.clone()), 1280., 1.);
        let there =
            std::path::PathBuf::from(format!("/gs-pane-nowhere-{}/app", std::process::id()));
        let (store, dir) = (scratch.0.join("settings.json"), scratch.0.join("remote"));
        let saved = SavedMachine::over_ssh(&SshAddress::parse("me@far").unwrap());
        let at = SessionRef {
            machine: saved.fingerprint.clone(),
            machine_name: saved.name.clone(),
            session: "far".into(),
            title: "far".into(),
        };
        let (connection, _) = recorded();
        let (played, heard) = git::tests::connection_at(&there, repo.path());
        let hello = serde_json::json!({"type": "hello", "version": 1, "exec": true});
        let folder = cx.update(|window, cx| {
            crate::features::files::init(cx);
            remote::load(Some(store), Some(dir), false, cx);
            remote::serve_machine(saved, connection, &hello, vec![listed("far", &there)], cx);
            remote::run_over(&at.machine, played, cx);
            let tree = gpui_kit::AppContext::new(cx, |cx| {
                crate::features::files::FileTreeView::new(root.clone(), window, cx)
            });
            workspace.update(cx, |ws, cx| ws.set_sidebar(tree, window, cx));
            remote::session_folder(&at, cx).unwrap()
        });
        let before = workspace.read_with(&cx, |ws, _| ws.panes.len());

        let open = remote::OpenDiff {
            root: folder.clone(),
            path: "edit.txt".into(),
            commit: None,
        };
        cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| ws.on_open_machine_diff(&open, window, cx))
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        cx.run_until_parked();
        let pane = workspace.read_with(&cx, |ws, cx| {
            assert_eq!(ws.panes.len(), before + 1);
            let id = ws.focused_pane().unwrap();
            let pane = &ws.panes[&id];
            assert_eq!(pane.item.kind, PaneKind::File);
            assert_eq!(pane.path, None, "keyed by a path of this computer's");
            let view = pane.item.view.clone().downcast::<FileView>().unwrap();
            assert_eq!(view.read(cx).machine_folder(), Some(&folder));
            assert_eq!(ws.pane_title(id), "edit.txt · diff");
            assert!(ws.saved_pane(id, cx).is_none(), "saved to reopen here");
            assert_eq!(ws.focused_remote_git(cx), Some(Ok(folder.clone())));
            let tree = ws.sidebar.clone().unwrap();
            assert_eq!(tree.read(cx).remote_git(), Some(&folder));
            id
        });
        let asked: Vec<_> = heard
            .lock()
            .unwrap()
            .iter()
            .map(|e| e["argv"].clone())
            .collect();
        assert!(
            asked.contains(&serde_json::json!([
                "git",
                "-c",
                "core.fsmonitor=false",
                "diff",
                "--no-color",
                "--no-ext-diff",
                "HEAD",
                "--",
                "edit.txt"
            ])),
            "{asked:?}"
        );

        cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| {
                ws.split(SplitAxis::Horizontal, None, false, window, cx)
            })
        });
        workspace.read_with(&cx, |ws, _| {
            assert_eq!(ws.panes.len(), before + 1, "split into a pane here");
            assert_eq!(ws.focused_pane(), Some(pane));
        });
        let _ = std::fs::remove_dir_all(repo.path());
    }

    /// A tab following a session of a machine whose server reads its files
    /// lists that machine's folder in the sidebar's Files, every listing
    /// asked there, with no reason in its place. A file opened from the
    /// sidebar (its action dispatched from there) reaches the workspace as
    /// a read-only pane of that machine's folder, as a change's diff from
    /// Changes does; while one is focused, Files and Git stay on that
    /// machine, and once the machine is removed nothing points at it.
    #[gpui_kit::test]
    fn a_remote_tabs_files_list_its_machines_folder_and_open_read_only(cx: &mut TestAppContext) {
        use crate::features::files::FileView;
        use crate::features::git;
        use std::path::{Path, PathBuf};

        let Some(repo) = git::tests::stat_dirty_repo("remote-files-pane") else {
            return;
        };
        cx.executor().allow_parking();
        let scratch = Scratch(std::env::temp_dir().join(format!(
            "gentle-remote-files-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        )));
        let root = scratch.0.join("app");
        std::fs::create_dir_all(&root).unwrap();
        let (workspace, mut cx) =
            drawn_workspace(cx, Space::new("app".into(), root.clone()), 1280., 1.);
        let (store, dir) = (scratch.0.join("settings.json"), scratch.0.join("remote"));
        let there = PathBuf::from(format!("/gs-files-nowhere-{}/app", std::process::id()));
        let saved = SavedMachine::over_ssh(&SshAddress::parse("me@far").unwrap());
        let fingerprint = saved.fingerprint.clone();
        let at = SessionRef {
            machine: saved.fingerprint.clone(),
            machine_name: saved.name.clone(),
            session: "far".into(),
            title: "far".into(),
        };
        let (connection, _) = recorded();
        let (played, heard) = git::tests::connection_at(&there, repo.path());
        let hello = serde_json::json!({"type": "hello", "version": 1,
            "exec": true, "engram": true, "files": true});
        let tree = cx.update(|window, cx| {
            crate::features::files::init(cx);
            remote::load(Some(store), Some(dir), false, cx);
            remote::serve_machine(saved, connection, &hello, vec![listed("far", &there)], cx);
            remote::run_over(&fingerprint, played, cx);
            let tree = gpui_kit::AppContext::new(cx, |cx| {
                crate::features::files::FileTreeView::new(root.clone(), window, cx)
            });
            workspace.update(cx, |ws, cx| {
                ws.set_sidebar(tree.clone(), window, cx);
                ws.sidebar_visible = true;
                ws.on_open_remote_session(&remote::OpenSession(at), window, cx)
            });
            let _ = window.draw(cx);
            tree
        });
        cx.run_until_parked();
        let folder = cx.update(|_, cx| {
            let tree = tree.read(cx);
            assert_eq!(tree.unavailable(), None);
            let folder = tree.files_there().cloned().expect("lists there");
            assert_eq!(folder.path(), there.as_path());
            folder
        });
        let asked = |kind: &str| -> Vec<serde_json::Value> {
            heard
                .lock()
                .unwrap()
                .iter()
                .filter(|m| m["type"] == kind)
                .map(|m| m["path"].clone())
                .collect()
        };
        assert!(
            asked("fs_list").contains(&serde_json::json!(there.to_string_lossy())),
            "{:?}",
            asked("fs_list")
        );

        // Opened from the sidebar: the action goes up from its Files.
        let before = workspace.read_with(&cx, |ws, _| ws.panes.len());
        let open = |cx: &mut gpui_kit::VisualTestContext, action: Box<dyn gpui_kit::Action>| {
            cx.update(|window, cx| {
                tree.update(cx, |tree, cx| tree.focus_files(window, cx));
                window.dispatch_action(action, cx);
            });
            cx.run_until_parked();
            cx.update(|window, cx| {
                let _ = window.draw(cx);
            });
            cx.run_until_parked();
        };
        let file = remote::OpenFile {
            root: folder.clone(),
            path: there.join("edit.txt"),
        };
        open(&mut cx, Box::new(file));
        let pane = workspace.read_with(&cx, |ws, cx| {
            assert_eq!(ws.panes.len(), before + 1);
            let id = ws.focused_pane().unwrap();
            let pane = &ws.panes[&id];
            assert_eq!(pane.item.kind, PaneKind::File);
            assert_eq!(pane.path, None, "keyed by a path of this computer's");
            let view = pane.item.view.clone().downcast::<FileView>().unwrap();
            assert_eq!(view.read(cx).machine_folder(), Some(&folder));
            assert!(!view.read(cx).has_unsaved());
            assert_eq!(ws.pane_title(id), "edit.txt");
            assert!(ws.saved_pane(id, cx).is_none(), "saved to reopen here");
            assert_eq!(ws.focused_remote_files(cx), Some(folder.clone()));
            assert_eq!(ws.focused_remote_git(cx), Some(Ok(folder.clone())));
            id
        });
        assert!(
            asked("fs_read").contains(&serde_json::json!(there.join("edit.txt").to_string_lossy()))
        );
        assert!(!Path::new(&there).exists());

        // A change's diff, from Changes, reaches the workspace the same way.
        let diff = remote::OpenDiff {
            root: folder.clone(),
            path: "edit.txt".into(),
            commit: None,
        };
        cx.update(|window, cx| tree.update(cx, |tree, cx| tree.focus_changes(window, cx)));
        cx.update(|window, cx| window.dispatch_action(Box::new(diff), cx));
        cx.run_until_parked();
        workspace.read_with(&cx, |ws, cx| {
            let id = ws.focused_pane().unwrap();
            assert_eq!(id, pane, "the preview pane shows it instead");
            assert_eq!(ws.pane_title(id), "edit.txt · diff");
            assert_eq!(ws.panes[&id].machine_folder(cx), Some(folder.clone()));
        });

        // The machine removed: its pane no longer keeps anything on it.
        cx.update(|_, cx| remote::remove_machine(&fingerprint, cx));
        workspace.read_with(&cx, |ws, cx| {
            assert_eq!(ws.focused_remote_git(cx), None);
            assert_eq!(ws.focused_remote_files(cx), None);
        });
        let _ = std::fs::remove_dir_all(repo.path());
    }

    /// A remote tab with the sidebar on `root`, following session "far" of
    /// a machine whose server says `hello`, listed in `session` there and
    /// played over `here` for `there`; with the tree and the machine's key.
    fn remote_files_tab(
        cx: &mut TestAppContext,
        scratch: &Scratch,
        hello: serde_json::Value,
        (there, here, session): (&std::path::Path, &std::path::Path, &std::path::Path),
    ) -> (
        gpui_kit::Entity<super::super::super::Workspace>,
        gpui_kit::VisualTestContext,
        gpui_kit::Entity<crate::features::files::FileTreeView>,
        SessionRef,
    ) {
        use crate::features::git;
        let root = scratch.0.join("app");
        std::fs::create_dir_all(&root).unwrap();
        cx.executor().allow_parking();
        let (workspace, mut cx) =
            drawn_workspace(cx, Space::new("app".into(), root.clone()), 1280., 1.);
        let (store, dir) = (scratch.0.join("settings.json"), scratch.0.join("remote"));
        let saved = SavedMachine::over_ssh(&SshAddress::parse("me@far").unwrap());
        let at = SessionRef {
            machine: saved.fingerprint.clone(),
            machine_name: saved.name.clone(),
            session: "far".into(),
            title: "far".into(),
        };
        let (connection, _) = recorded();
        let (played, _) = git::tests::connection_at(there, here);
        let tree = cx.update(|window, cx| {
            crate::features::files::init(cx);
            remote::load(Some(store), Some(dir), false, cx);
            let fingerprint = saved.fingerprint.clone();
            remote::serve_machine(saved, connection, &hello, vec![listed("far", session)], cx);
            remote::run_over(&fingerprint, played, cx);
            let tree = gpui_kit::AppContext::new(cx, |cx| {
                crate::features::files::FileTreeView::new(root.clone(), window, cx)
            });
            workspace.update(cx, |ws, cx| {
                ws.set_sidebar(tree.clone(), window, cx);
                ws.sidebar_visible = true;
                ws.on_open_remote_session(&remote::OpenSession(at.clone()), window, cx)
            });
            let _ = window.draw(cx);
            tree
        });
        cx.run_until_parked();
        (workspace, cx, tree, at)
    }

    /// Whether the window draws `selector` now.
    fn drawn(cx: &mut gpui_kit::VisualTestContext, selector: &'static str) -> bool {
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        cx.debug_bounds(selector).is_some()
    }

    /// A tab following a session of a machine whose server reads its files
    /// but runs no git for this app lists that machine's folder in Files,
    /// with no reason over it; Git (Changes, Branches) says why it shows
    /// nothing, in words that don't say Files aren't available.
    #[gpui_kit::test]
    fn files_without_git_list_there_and_only_git_says_why(cx: &mut TestAppContext) {
        let scratch = Scratch(std::env::temp_dir().join(format!(
            "gentle-remote-files-only-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        )));
        let here = scratch.0.join("there");
        std::fs::create_dir_all(&here).unwrap();
        std::fs::write(here.join("main.rs"), "x").unwrap();
        let there = std::path::PathBuf::from(format!("/gs-files-only-{}/app", std::process::id()));
        let hello = serde_json::json!({"type": "hello", "version": 1, "files": true});
        let (_workspace, mut cx, tree, at) =
            remote_files_tab(cx, &scratch, hello, (&there, &here, &there));
        cx.update(|_, cx| {
            let tree = tree.read(cx);
            assert_eq!(
                tree.files_there().map(|folder| folder.to_path_buf()),
                Some(there.clone())
            );
            assert_eq!(tree.remote_git(), None);
            assert_eq!(
                tree.unavailable(),
                Some(remote::files_only(&at.machine_name, cx).as_str())
            );
        });
        assert!(drawn(&mut cx, "file-tree-row-main.rs"), "Files list there");
        assert!(
            !drawn(&mut cx, "file-tree-unavailable"),
            "no reason over them"
        );
        cx.update(|window, cx| {
            tree.update(cx, |tree, cx| tree.select_sidebar_tool(true, window, cx))
        });
        assert!(drawn(&mut cx, "file-tree-unavailable"), "Git says why");
    }

    /// With a pane of another machine focused, the Files header and ⌘O open
    /// that machine's explorer, from the folder the tab shows there; a
    /// folder picked in it shows in that tab's Files and Git (Changes,
    /// Branches, history), on that machine. A tab of this computer opens
    /// this computer's explorer; back on the remote tab, the folder picked
    /// holds, and a new tab of the same session shows its own folder again.
    #[gpui_kit::test]
    fn browsing_a_remote_tab_shows_the_folder_picked_in_its_files_and_git(cx: &mut TestAppContext) {
        use crate::features::git;
        use pi_rpc::remote::relay::FolderEntry;
        use std::path::{Path, PathBuf};
        use std::sync::{Arc, Mutex};

        let scratch = Scratch(std::env::temp_dir().join(format!(
            "gentle-remote-browse-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        )));
        let here = scratch.0.join("there");
        std::fs::create_dir_all(here.join("sub")).unwrap();
        std::fs::write(here.join("main.rs"), "x").unwrap();
        std::fs::write(here.join("sub/picked.rs"), "x").unwrap();
        let there = PathBuf::from(format!("/gs-browse-{}/app", std::process::id()));
        let picked = there.join("sub");
        let hello = serde_json::json!({"type": "hello", "version": 1,
            "exec": true, "files": true});
        let (workspace, mut cx, tree, at) =
            remote_files_tab(cx, &scratch, hello.clone(), (&there, &here, &there));
        let remote_tab = workspace.read_with(&cx, |ws, _| ws.tab().unwrap().id);

        // The machine answers `browse`: `sub` in the tab's folder, nothing
        // further down; every folder asked is heard.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let ours = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (theirs, _) = listener.accept().unwrap();
        let ours =
            pi_rpc::remote::Connection::plain(pi_rpc::remote::Stream::Tcp(ours), "far".into())
                .unwrap();
        let theirs =
            pi_rpc::remote::Connection::plain(pi_rpc::remote::Stream::Tcp(theirs), "app".into())
                .unwrap();
        let browsed: Arc<Mutex<Vec<String>>> = Arc::default();
        {
            let (browsed, there) = (browsed.clone(), there.clone());
            std::thread::spawn(move || {
                let incoming = theirs.incoming();
                while let Ok(message) = incoming.recv_blocking() {
                    if message["type"] != "browse" {
                        continue;
                    }
                    let path = message["path"].as_str().unwrap_or_default().to_string();
                    let entries = match Path::new(&path) == there {
                        true => vec![FolderEntry {
                            name: "sub".into(),
                            dir: true,
                            repo: false,
                        }],
                        false => Vec::new(),
                    };
                    browsed.lock().unwrap().push(path.clone());
                    let id = message["id"].as_str().unwrap_or_default();
                    let _ = theirs.send(&pi_rpc::remote::relay::folder(id, &path, &entries));
                }
            });
        }
        cx.update(|_, cx| {
            remote::reconnect(&at.machine, Some(ours), &hello, cx);
            remote::run_over(&at.machine, git::tests::connection_at(&there, &here).0, cx);
        });
        let until = |cx: &mut gpui_kit::VisualTestContext,
                     what: &str,
                     ready: &dyn Fn(&mut gpui_kit::VisualTestContext) -> bool| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while !ready(cx) {
                assert!(std::time::Instant::now() < deadline, "{what}");
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        };
        let click = |cx: &mut gpui_kit::VisualTestContext, selector: &'static str| {
            assert!(drawn(cx, selector), "{selector}");
            let at = cx.debug_bounds(selector).unwrap().center();
            cx.simulate_click(at, gpui_kit::Modifiers::none());
            cx.run_until_parked();
        };
        let explorer = |cx: &mut gpui_kit::VisualTestContext| {
            workspace.read_with(cx, |ws, _| {
                matches!(
                    ws.overlay,
                    Some((super::super::super::Overlay::Explorer(_), _))
                )
            })
        };
        let close = |cx: &mut gpui_kit::VisualTestContext| {
            cx.update(|window, cx| workspace.update(cx, |ws, cx| ws.close_overlay(window, cx)));
            cx.run_until_parked();
        };
        // ⌘O's handler, whatever pane holds the keyboard.
        let cmd_o = |cx: &mut gpui_kit::VisualTestContext| {
            cx.update(|window, cx| {
                workspace.update(cx, |ws, cx| {
                    ws.on_open_explorer(&super::super::super::OpenExplorer, window, cx)
                })
            });
            cx.run_until_parked();
        };
        let there_text = there.to_string_lossy().into_owned();
        // The header asks the app for a folder, as `app::integration` wires it.
        let _choose = cx.update(|window, cx| {
            let target = workspace.downgrade();
            window.subscribe(
                &tree,
                cx,
                move |_, event: &crate::features::files::FileTreeEvent, window, cx| {
                    if let crate::features::files::FileTreeEvent::ChooseFolder = event {
                        let _ = target.update(cx, |ws, cx| ws.choose_root(window, cx));
                    }
                },
            )
        });

        // The Files header: that machine's explorer, from the tab's folder.
        click(&mut cx, "file-tree-change-folder");
        assert!(explorer(&mut cx), "the header opens an explorer");
        assert!(drawn(&mut cx, "explorer-machine"), "of that machine");
        assert!(drawn(&mut cx, "explorer-show-in-tab"), "for this tab");
        until(&mut cx, "the header's explorer browses there", &|_| {
            browsed.lock().unwrap().first() == Some(&there_text)
        });
        close(&mut cx);

        // ⌘O: the same; a folder picked there shows in the tab.
        cmd_o(&mut cx);
        assert!(explorer(&mut cx), "⌘O opens an explorer");
        assert!(drawn(&mut cx, "explorer-machine"), "of that machine");
        until(&mut cx, "⌘O's explorer lists the tab's folder", &|cx| {
            browsed.lock().unwrap().len() == 2 && drawn(cx, "explorer-row-0")
        });
        assert_eq!(
            browsed.lock().unwrap()[1],
            there_text,
            "from the tab's folder"
        );
        cx.simulate_keystrokes("enter");
        let picked_text = picked.to_string_lossy().into_owned();
        until(&mut cx, "the explorer goes into sub", &|cx| {
            browsed.lock().unwrap().last() == Some(&picked_text) && !drawn(cx, "explorer-row-0")
        });
        click(&mut cx, "explorer-show-in-tab");
        assert!(!explorer(&mut cx), "picking closes the explorer");
        until(&mut cx, "Files list the folder picked", &|cx| {
            drawn(cx, "file-tree-row-picked.rs")
        });
        let shown = |cx: &mut gpui_kit::VisualTestContext| {
            cx.update(|_, cx| {
                let tree = tree.read(cx);
                let files = tree.files_there().cloned();
                let machine = files
                    .as_ref()
                    .and_then(|folder| folder.machine().map(|m| m.fingerprint().to_string()));
                (files.map(|folder| folder.to_path_buf()), machine)
            })
        };
        assert_eq!(
            shown(&mut cx),
            (Some(picked.clone()), Some(at.machine.clone())),
            "Files: the folder picked, on that machine"
        );
        cx.update(|_, cx| {
            let tree = tree.read(cx);
            assert_eq!(
                tree.remote_git(),
                tree.files_there(),
                "Changes and Branches too"
            );
            assert_eq!(tree.unavailable(), None);
            let history = workspace.read(cx).history_folder(cx);
            assert_eq!(history.path(), picked.as_path(), "and the history");
            assert!(history.is_remote());
        });

        // A tab of this computer: this computer's explorer and Files.
        cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| {
                ws.open_tab(PaneKind::Terminal, here.clone(), None, None, window, cx)
            })
        });
        cmd_o(&mut cx);
        assert!(explorer(&mut cx), "⌘O opens an explorer");
        assert!(!drawn(&mut cx, "explorer-machine"), "this computer's");
        assert!(!drawn(&mut cx, "explorer-show-in-tab"));
        close(&mut cx);
        assert_eq!(shown(&mut cx), (None, None), "Files list this computer");

        // Back on the remote tab: the folder picked holds.
        cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| {
                let index = ws
                    .space()
                    .unwrap()
                    .tabs
                    .iter()
                    .position(|t| t.id == remote_tab);
                ws.activate(index.unwrap(), window, cx)
            })
        });
        until(&mut cx, "back on the folder picked", &|cx| {
            drawn(cx, "file-tree-row-picked.rs")
        });
        assert_eq!(shown(&mut cx).0, Some(picked.clone()));

        // Closed, the session opened again: its own folder. Leaving it
        // running keeps it listed there, as this test needs to reopen it.
        cx.update(|_, cx| {
            cx.set_global(remote_close::Choice(RemoteTabClose::Leave));
        });
        cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| {
                ws.close_tab_by_id(remote_tab, window, cx);
                ws.on_open_remote_session(&remote::OpenSession(at.clone()), window, cx)
            })
        });
        until(&mut cx, "a new tab lists its own folder", &|cx| {
            drawn(cx, "file-tree-row-main.rs")
        });
        assert_eq!(shown(&mut cx).0, Some(there.clone()));
    }

    /// A diff of the repository a remote tab's session works in, focused,
    /// keeps Files on the session's folder there, as the tab shows it: the
    /// repository's root, above it, doesn't re-root them.
    #[gpui_kit::test]
    fn a_remote_diff_keeps_files_on_the_tabs_folder(cx: &mut TestAppContext) {
        use crate::features::git;
        let Some(repo) = git::tests::stat_dirty_repo("remote-diff-files") else {
            return;
        };
        let scratch = Scratch(std::env::temp_dir().join(format!(
            "gentle-remote-diff-files-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        )));
        std::fs::create_dir_all(repo.path().join("sub/inner")).unwrap();
        let there = std::path::PathBuf::from(format!("/gs-diff-files-{}/app", std::process::id()));
        let sub = there.join("sub");
        let hello = serde_json::json!({"type": "hello", "version": 1, "exec": true, "files": true});
        let (workspace, mut cx, tree, _) =
            remote_files_tab(cx, &scratch, hello, (&there, repo.path(), &sub));
        let folder = cx.update(|_, cx| tree.read(cx).files_there().cloned().expect("lists there"));
        assert_eq!(folder.path(), sub.as_path());

        let diff = remote::OpenDiff {
            root: folder.at(&there),
            path: "edit.txt".into(),
            commit: None,
        };
        cx.update(|window, cx| tree.update(cx, |tree, cx| tree.focus_changes(window, cx)));
        cx.update(|window, cx| window.dispatch_action(Box::new(diff), cx));
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        cx.run_until_parked();
        workspace.read_with(&cx, |ws, cx| {
            let id = ws.focused_pane().unwrap();
            assert_eq!(ws.pane_title(id), "edit.txt · diff");
            assert_eq!(ws.focused_remote_files(cx), Some(folder.clone()));
        });
        cx.update(|_, cx| assert_eq!(tree.read(cx).files_there(), Some(&folder)));
        let _ = std::fs::remove_dir_all(repo.path());
    }

    /// A diff or a file of a remote tab's machine, focused, keeps the docked
    /// Memory and the Memory screen on that machine's Engram for the tab's
    /// session folder there, as its agent's pane does, with no reason over
    /// it; a tab here still reads this computer's.
    #[gpui_kit::test]
    fn a_remote_diff_or_file_keeps_memory_on_its_machine(cx: &mut TestAppContext) {
        use super::super::super::Overlay;
        use crate::features::git::Folder;
        let scratch = Scratch(std::env::temp_dir().join(format!(
            "gentle-remote-diff-memory-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        )));
        let root = scratch.0.join("app");
        std::fs::create_dir_all(&root).unwrap();
        let mut space = Space::new("app".into(), root.clone());
        space.tabs.push(Tab {
            id: 1,
            pinned: false,
            state: TabState::Unbuilt(SavedTab {
                layout: PaneTree::Leaf(SavedPane {
                    kind: PaneKind::Agent,
                    cwd: root.clone(),
                    path: None,
                    session: None,
                    title: Some("here".into()),
                    served: None,
                }),
                pinned: false,
                focused: 0,
                stamps: Default::default(),
            }),
        });
        cx.update(|cx| {
            cx.set_global(crate::features::session::InertTestBackend(
                Default::default(),
            ))
        });
        let (workspace, mut cx) = drawn_workspace(cx, space, 1280., 1.);
        let (store, dir) = (scratch.0.join("settings.json"), scratch.0.join("remote"));
        let there = std::path::PathBuf::from(format!("/gs-diff-memory-{}/app", std::process::id()));
        let saved = SavedMachine::over_ssh(&SshAddress::parse("me@far").unwrap());
        let at = SessionRef {
            machine: saved.fingerprint.clone(),
            machine_name: saved.name.clone(),
            session: "far".into(),
            title: "far".into(),
        };
        let (connection, _) = recorded();
        let hello = serde_json::json!({"type": "hello", "version": 1,
            "exec": true, "engram": true, "files": true});
        let (engram, files) = cx.update(|window, cx| {
            crate::features::files::init(cx);
            remote::load(Some(store), Some(dir), false, cx);
            remote::serve_machine(saved, connection, &hello, vec![listed("far", &there)], cx);
            let tree = gpui_kit::AppContext::new(cx, |cx| {
                crate::features::files::FileTreeView::new(root.clone(), window, cx)
            });
            workspace.update(cx, |ws, cx| {
                ws.set_sidebar(tree, window, cx);
                ws.activate(0, window, cx);
                ws.ensure_sidebar_memory(window, cx);
                let memory = ws.sidebar_memory.as_ref().unwrap().0.clone();
                memory.update(cx, |memory, _| memory.without_engram());
                ws.on_open_remote_session(&remote::OpenSession(at.clone()), window, cx);
            });
            (
                remote::engram_folder(&at, cx).unwrap(),
                remote::files_folder(&at, cx).unwrap(),
            )
        });
        let shown = |cx: &mut gpui_kit::VisualTestContext| {
            cx.update(|window, cx| {
                let _ = window.draw(cx);
            });
            cx.run_until_parked();
            cx.update(|window, cx| {
                workspace.update(cx, |ws, cx| {
                    let memory = ws.sidebar_memory.as_ref().unwrap().0.read(cx);
                    let docked = (
                        memory.folder().clone(),
                        memory.unavailable().map(str::to_string),
                    );
                    ws.open_memory(None, Default::default(), window, cx);
                    let screen = match &ws.overlay {
                        Some((Overlay::Memory(view), _)) => Some(view.read(cx).folder().clone()),
                        _ => None,
                    };
                    ws.close_overlay(window, cx);
                    (docked, screen)
                })
            })
        };
        let on_machine = ((engram.clone(), None), Some(engram.clone()));
        assert_eq!(shown(&mut cx), on_machine, "its agent focused");

        let diff = remote::OpenDiff {
            root: engram.clone(),
            path: "edit.txt".into(),
            commit: None,
        };
        cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| ws.on_open_machine_diff(&diff, window, cx))
        });
        cx.run_until_parked();
        workspace.read_with(&cx, |ws, cx| {
            let id = ws.focused_pane().unwrap();
            assert_eq!(ws.pane_title(id), "edit.txt · diff");
            assert_eq!(ws.panes[&id].machine_folder(cx), Some(engram.clone()));
        });
        assert_eq!(shown(&mut cx), on_machine, "a diff focused");

        let file = remote::OpenFile {
            root: files.clone(),
            path: there.join("edit.txt"),
        };
        cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| ws.on_open_machine_file(&file, window, cx))
        });
        cx.run_until_parked();
        workspace.read_with(&cx, |ws, cx| {
            let id = ws.focused_pane().unwrap();
            assert_eq!(ws.pane_title(id), "edit.txt");
            assert_eq!(ws.panes[&id].machine_folder(cx), Some(files.clone()));
        });
        assert_eq!(shown(&mut cx), on_machine, "a file focused");

        cx.update(|window, cx| workspace.update(cx, |ws, cx| ws.activate(0, window, cx)));
        let here = Folder::here(&root);
        assert_eq!(
            shown(&mut cx),
            ((here.clone(), None), Some(here)),
            "a tab here"
        );
    }

    /// A diff of a machine's repository focused with no session of that
    /// machine in its tab: Memory reads that machine's Engram for the
    /// repository when its server reads it; when it doesn't, the docked
    /// Memory says why and the Memory screen is refused, never this
    /// computer's memories instead.
    #[gpui_kit::test]
    fn a_machine_diff_alone_reads_its_engram_or_says_why(cx: &mut TestAppContext) {
        use super::super::super::Overlay;
        let scratch = Scratch(std::env::temp_dir().join(format!(
            "gentle-machine-diff-memory-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        )));
        let root = scratch.0.join("app");
        std::fs::create_dir_all(&root).unwrap();
        let (workspace, mut cx) =
            drawn_workspace(cx, Space::new("app".into(), root.clone()), 1280., 1.);
        let (store, dir) = (scratch.0.join("settings.json"), scratch.0.join("remote"));
        let machine = |host: &str| {
            let saved = SavedMachine::over_ssh(&SshAddress::parse(host).unwrap());
            let at = SessionRef {
                machine: saved.fingerprint.clone(),
                machine_name: saved.name.clone(),
                session: "s".into(),
                title: "s".into(),
            };
            (saved, at)
        };
        let ((far, far_at), (old, old_at)) = (machine("me@far"), machine("me@old"));
        let old_name = old.name.clone();
        let (far_repo, old_repo) = cx.update(|window, cx| {
            crate::features::files::init(cx);
            remote::load(Some(store), Some(dir), false, cx);
            for (saved, hello) in [
                (
                    far,
                    serde_json::json!({"type": "hello", "version": 1, "exec": true,
                        "engram": true}),
                ),
                (
                    old,
                    serde_json::json!({"type": "hello", "version": 1, "exec": true}),
                ),
            ] {
                let sessions = vec![listed("s", std::path::Path::new("/home/me/app"))];
                remote::serve_machine(saved, recorded().0, &hello, sessions, cx);
            }
            workspace.update(cx, |ws, cx| {
                ws.ensure_sidebar_memory(window, cx);
                let memory = ws.sidebar_memory.as_ref().unwrap().0.clone();
                memory.update(cx, |memory, _| memory.without_engram());
            });
            (
                remote::session_folder(&far_at, cx).unwrap(),
                remote::session_folder(&old_at, cx).unwrap(),
            )
        });
        let focus_diff = |root: &crate::features::git::Folder,
                          cx: &mut gpui_kit::VisualTestContext| {
            let diff = remote::OpenDiff {
                root: root.clone(),
                path: "edit.txt".into(),
                commit: None,
            };
            cx.update(|window, cx| {
                workspace.update(cx, |ws, cx| ws.on_open_machine_diff(&diff, window, cx));
                let _ = window.draw(cx);
            });
            cx.run_until_parked();
            cx.update(|window, cx| {
                workspace.update(cx, |ws, cx| {
                    let memory = ws.sidebar_memory.as_ref().unwrap().0.read(cx);
                    let docked = (
                        memory.folder().clone(),
                        memory.unavailable().map(str::to_string),
                    );
                    ws.open_memory(None, Default::default(), window, cx);
                    let screen = match &ws.overlay {
                        Some((Overlay::Memory(view), _)) => Some(view.read(cx).folder().clone()),
                        _ => None,
                    };
                    ws.close_overlay(window, cx);
                    (docked, screen)
                })
            })
        };

        let ((folder, reason), screen) = focus_diff(&far_repo, &mut cx);
        assert_eq!((&folder, reason), (&far_repo, None));
        assert_eq!(screen, Some(far_repo.clone()));

        let ((_, reason), screen) = focus_diff(&old_repo, &mut cx);
        let expected = cx.update(|_, cx| remote::git_only(&old_name, false, cx));
        assert_eq!(reason, Some(expected));
        assert_eq!(screen, None, "refused, not this computer's memories");
    }

    /// A tab following a session of a machine whose server runs exec shows
    /// that machine's Git in the sidebar (its Files say why they don't);
    /// one whose server doesn't keeps the whole sidebar conversation-only,
    /// as before, and a tab here shows this computer's again.
    #[gpui_kit::test]
    fn the_sidebar_shows_a_remote_tabs_git_only_when_its_machine_runs_it(cx: &mut TestAppContext) {
        let scratch = Scratch(std::env::temp_dir().join(format!(
            "gentle-remote-git-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        )));
        let root = scratch.0.join("app");
        std::fs::create_dir_all(&root).unwrap();
        let (workspace, mut cx) =
            drawn_workspace(cx, Space::new("app".into(), root.clone()), 1280., 1.);
        let (store, dir) = (scratch.0.join("settings.json"), scratch.0.join("remote"));
        cx.update(|window, cx| {
            crate::features::files::init(cx);
            remote::load(Some(store), Some(dir), false, cx);
            let tree = gpui_kit::AppContext::new(cx, |cx| {
                crate::features::files::FileTreeView::new(root, window, cx)
            });
            workspace.update(cx, |ws, cx| ws.set_sidebar(tree, window, cx));
        });
        let mut open = |host: &str, hello: serde_json::Value| {
            let saved = SavedMachine::over_ssh(&SshAddress::parse(&format!("me@{host}")).unwrap());
            let at = SessionRef {
                machine: saved.fingerprint.clone(),
                machine_name: saved.name.clone(),
                session: "far".into(),
                title: "far".into(),
            };
            let (connection, _) = recorded();
            let sessions = vec![listed("far", std::path::Path::new("/home/me/app"))];
            cx.update(|window, cx| {
                remote::serve_machine(saved, connection, &hello, sessions, cx);
                workspace.update(cx, |ws, cx| {
                    ws.on_open_remote_session(&remote::OpenSession(at.clone()), window, cx)
                });
                let _ = window.draw(cx);
            });
            cx.run_until_parked();
            cx.update(|_, cx| {
                let ws = workspace.read(cx);
                let refused = ws.remote_refusal(None, cx);
                let tree = ws.sidebar.clone().unwrap();
                let tree = tree.read(cx);
                (
                    tree.unavailable().map(str::to_string),
                    tree.remote_git().map(|folder| folder.to_path_buf()),
                    refused,
                    at.machine_name,
                )
            })
        };
        let (reason, git, refused, name) = open(
            "new",
            serde_json::json!({"type": "hello", "version": 1, "exec": true}),
        );
        assert_eq!(git.as_deref(), Some(std::path::Path::new("/home/me/app")));
        let reason = reason.unwrap();
        assert!(
            reason.contains(&name)
                && reason.contains("Git (Changes, Branches, history) runs there"),
            "{reason}"
        );
        // What its screens refuse reads this computer: its Git isn't refused.
        let refused = refused.unwrap();
        assert!(
            refused.contains(&name)
                && refused.contains("This reads this computer")
                && !refused.contains("runs there"),
            "{refused}"
        );
        // One that reads its Engram too: its Files say Memory reads there.
        let (reason, _, _, name) = open(
            "both",
            serde_json::json!({"type": "hello", "version": 1, "exec": true, "engram": true}),
        );
        let reason = reason.unwrap();
        assert!(
            reason.contains(&name) && reason.contains("its Memory reads there"),
            "{reason}"
        );
        let (reason, git, refused, name) =
            open("old", serde_json::json!({"type": "hello", "version": 1}));
        assert_eq!(git, None);
        assert_eq!(reason, Some(remote::conversation_only(&name)));
        assert_eq!(refused, reason);
    }

    /// A tab following a session of a machine whose server reads its Engram
    /// shows that machine's memory, docked and on the Memory screen, for the
    /// session's folder there; what goes wrong there shows in the panel,
    /// naming the machine.
    #[gpui_kit::test]
    fn a_remote_tabs_memory_reads_its_machines_engram(cx: &mut TestAppContext) {
        use super::super::super::Overlay;
        let scratch = Scratch(std::env::temp_dir().join(format!(
            "gentle-remote-engram-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        )));
        let root = scratch.0.join("app");
        std::fs::create_dir_all(&root).unwrap();
        let (workspace, mut cx) =
            drawn_workspace(cx, Space::new("app".into(), root.clone()), 1280., 1.);
        let (store, dir) = (scratch.0.join("settings.json"), scratch.0.join("remote"));
        let saved = SavedMachine::over_ssh(&SshAddress::parse("me@far").unwrap());
        let name = saved.name.clone();
        let at = SessionRef {
            machine: saved.fingerprint.clone(),
            machine_name: saved.name.clone(),
            session: "far".into(),
            title: "far".into(),
        };
        let (connection, _) = recorded();
        let sessions = vec![listed("far", std::path::Path::new("/home/me/app"))];
        let hello =
            serde_json::json!({"type": "hello", "version": 1, "exec": true, "engram": true});
        cx.update(|window, cx| {
            remote::load(Some(store), Some(dir), false, cx);
            remote::serve_machine(saved, connection, &hello, sessions, cx);
            workspace.update(cx, |ws, cx| {
                ws.ensure_sidebar_memory(window, cx);
                let memory = ws.sidebar_memory.as_ref().unwrap().0.clone();
                memory.update(cx, |memory, _| memory.without_engram());
                ws.on_open_remote_session(&remote::OpenSession(at), window, cx);
            });
            let _ = window.draw(cx);
        });
        cx.run_until_parked();
        let docked = cx.update(|_, cx| {
            let ws = workspace.read(cx);
            let memory = ws.sidebar_memory.as_ref().unwrap().0.read(cx);
            (
                memory.unavailable().map(str::to_string),
                memory.folder().clone(),
                memory.error().map(str::to_string),
            )
        });
        assert_eq!(docked.0, None);
        assert!(docked.1.is_remote(), "{:?}", docked.1);
        assert_eq!(docked.1.path(), std::path::Path::new("/home/me/app"));
        assert_eq!(docked.2, Some(format!("{name} isn't connected")));

        // The Memory screen reads there too, instead of refusing.
        cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| {
                assert!(
                    ws.remote_refusal(None, cx).is_some(),
                    "other screens still refuse"
                );
                ws.open_memory(None, Default::default(), window, cx)
            })
        });
        cx.run_until_parked();
        let screen = cx.update(|_, cx| match &workspace.read(cx).overlay {
            Some((Overlay::Memory(view), _)) => view.read(cx).folder().clone(),
            _ => panic!("no Memory screen"),
        });
        assert_eq!(screen, docked.1);
    }

    /// The docked Memory follows the focused tab: a machine that reads its
    /// Engram, then one whose server doesn't (its reason instead, never the
    /// first machine's memories), then a tab here (this computer's Engram
    /// again, for the root).
    #[gpui_kit::test]
    fn the_docked_memory_follows_the_focused_tabs_machine(cx: &mut TestAppContext) {
        use crate::features::git::Folder;
        let scratch = Scratch(std::env::temp_dir().join(format!(
            "gentle-docked-memory-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        )));
        let root = scratch.0.join("app");
        std::fs::create_dir_all(&root).unwrap();
        let mut space = Space::new("app".into(), root.clone());
        space.tabs.push(Tab {
            id: 1,
            pinned: false,
            state: TabState::Unbuilt(SavedTab {
                layout: PaneTree::Leaf(SavedPane {
                    kind: PaneKind::Agent,
                    cwd: root.clone(),
                    path: None,
                    session: None,
                    title: Some("here".into()),
                    served: None,
                }),
                pinned: false,
                focused: 0,
                stamps: Default::default(),
            }),
        });
        cx.update(|cx| {
            cx.set_global(crate::features::session::InertTestBackend(
                Default::default(),
            ))
        });
        let (workspace, mut cx) = drawn_workspace(cx, space, 1280., 1.);
        let (store, dir) = (scratch.0.join("settings.json"), scratch.0.join("remote"));
        let machine = |host: &str| {
            let saved = SavedMachine::over_ssh(&SshAddress::parse(host).unwrap());
            let at = SessionRef {
                machine: saved.fingerprint.clone(),
                machine_name: saved.name.clone(),
                session: "s".into(),
                title: "s".into(),
            };
            (saved, at)
        };
        let ((far, far_at), (old, old_at)) = (machine("me@far"), machine("me@old"));
        let old_name = old.name.clone();
        cx.update(|window, cx| {
            remote::load(Some(store), Some(dir), false, cx);
            for (saved, hello) in [
                (
                    far,
                    serde_json::json!({"type": "hello", "version": 1, "exec": true,
                        "engram": true}),
                ),
                (
                    old,
                    serde_json::json!({"type": "hello", "version": 1, "exec": true}),
                ),
            ] {
                let sessions = vec![listed("s", std::path::Path::new("/home/me/app"))];
                remote::serve_machine(saved, recorded().0, &hello, sessions, cx);
            }
            workspace.update(cx, |ws, cx| {
                ws.activate(0, window, cx);
                ws.ensure_sidebar_memory(window, cx);
                let memory = ws.sidebar_memory.as_ref().unwrap().0.clone();
                memory.update(cx, |memory, _| memory.without_engram());
            });
        });
        let docked = |cx: &mut gpui_kit::VisualTestContext| {
            cx.update(|window, cx| {
                let _ = window.draw(cx);
            });
            cx.run_until_parked();
            cx.update(|_, cx| {
                let ws = workspace.read(cx);
                let memory = ws.sidebar_memory.as_ref().unwrap().0.read(cx);
                (
                    memory.folder().clone(),
                    memory.unavailable().map(str::to_string),
                )
            })
        };
        let open = |at: SessionRef, cx: &mut gpui_kit::VisualTestContext| {
            cx.update(|window, cx| {
                workspace.update(cx, |ws, cx| {
                    ws.on_open_remote_session(&remote::OpenSession(at), window, cx)
                })
            })
        };
        assert_eq!(docked(&mut cx), (Folder::here(&root), None));

        open(far_at, &mut cx);
        let (folder, reason) = docked(&mut cx);
        assert!(folder.is_remote(), "{folder:?}");
        assert_eq!(folder.path(), std::path::Path::new("/home/me/app"));
        assert_eq!(reason, None);

        open(old_at, &mut cx);
        let (_, reason) = docked(&mut cx);
        let reason = reason.expect("the reason, not the other machine's memories");
        assert!(reason.contains(&old_name), "{reason}");

        cx.update(|window, cx| workspace.update(cx, |ws, cx| ws.activate(0, window, cx)));
        assert_eq!(docked(&mut cx), (Folder::here(&root), None));
    }

    /// A workspace whose tab 0 holds two agents here side by side and tab 1
    /// one, the docked Memory shown (without asking Engram), and the
    /// machine list loaded with no machine in it.
    fn picker_workspace(
        cx: &mut TestAppContext,
        scratch: &Scratch,
    ) -> (
        gpui_kit::Entity<super::super::super::Workspace>,
        gpui_kit::VisualTestContext,
        std::path::PathBuf,
    ) {
        use crate::shared::pane::SplitAxis;
        let root = scratch.0.join("app");
        std::fs::create_dir_all(&root).unwrap();
        let agent = || {
            PaneTree::Leaf(SavedPane {
                kind: PaneKind::Agent,
                cwd: root.clone(),
                path: None,
                session: None,
                title: Some("here".into()),
                served: None,
            })
        };
        let mut space = Space::new("app".into(), root.clone());
        for (id, layout) in [
            (
                1,
                PaneTree::Split {
                    axis: SplitAxis::Horizontal,
                    ratio: 0.5,
                    first: Box::new(agent()),
                    second: Box::new(agent()),
                },
            ),
            (2, agent()),
        ] {
            space.tabs.push(Tab {
                id,
                pinned: false,
                state: TabState::Unbuilt(SavedTab {
                    layout,
                    pinned: false,
                    focused: 0,
                    stamps: Default::default(),
                }),
            });
        }
        cx.update(|cx| {
            cx.set_global(crate::features::session::InertTestBackend(
                Default::default(),
            ))
        });
        let (workspace, mut cx) = drawn_workspace(cx, space, 1280., 1.);
        let (store, dir) = (scratch.0.join("settings.json"), scratch.0.join("remote"));
        cx.update(|window, cx| {
            remote::load(Some(store), Some(dir), false, cx);
            workspace.update(cx, |ws, cx| {
                ws.activate(0, window, cx);
                ws.ensure_sidebar_memory(window, cx);
                let memory = ws.sidebar_memory.as_ref().unwrap().0.clone();
                memory.update(cx, |memory, _| memory.without_engram());
                ws.select_right_tool(crate::features::workspaces::LayoutTool::Engram, window, cx);
            });
        });
        (workspace, cx, root)
    }

    /// `saved`, served over a connection nothing answers, with `sessions`
    /// listed (id and folder) and its `hello` offering Engram when `engram`.
    fn served(
        saved: &SavedMachine,
        engram: bool,
        sessions: &[(&str, &str)],
        cx: &mut gpui_kit::VisualTestContext,
    ) {
        let hello =
            serde_json::json!({"type": "hello", "version": 1, "exec": true, "engram": engram});
        let sessions = sessions
            .iter()
            .map(|(id, cwd)| listed(id, std::path::Path::new(cwd)))
            .collect();
        cx.update(|_, cx| remote::serve_machine(saved.clone(), recorded().0, &hello, sessions, cx));
    }

    /// The docked Memory's folder (its machine's key and path) after a draw,
    /// whether it lists every project, and its machine picker's choices.
    #[allow(clippy::type_complexity)]
    fn docked_memory(
        workspace: &gpui_kit::Entity<super::super::super::Workspace>,
        cx: &mut gpui_kit::VisualTestContext,
    ) -> (
        (Option<String>, std::path::PathBuf),
        bool,
        Vec<(Option<String>, String, bool)>,
    ) {
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            let ws = workspace.read(cx);
            let memory = ws.sidebar_memory.as_ref().unwrap().0.read(cx);
            let folder = memory.folder();
            (
                (
                    folder.machine().map(|r| r.fingerprint().to_string()),
                    folder.path().to_path_buf(),
                ),
                memory.shows_all_projects(),
                memory.machine_choices(cx),
            )
        })
    }

    /// Choose `machine` (its key; `None`: this computer) in the docked
    /// Memory's machine picker, as its menu does.
    fn pick(
        workspace: &gpui_kit::Entity<super::super::super::Workspace>,
        machine: Option<&str>,
        cx: &mut gpui_kit::VisualTestContext,
    ) {
        cx.update(|_, cx| {
            let memory = workspace
                .read(cx)
                .sidebar_memory
                .as_ref()
                .unwrap()
                .0
                .clone();
            let picked = crate::features::memory::PickMachine(machine.map(str::to_string));
            memory.update(cx, |_, cx| cx.emit(picked));
        });
    }

    /// The docked Memory's machine picker shows only while another machine
    /// in the list reads its Engram, and offers this computer, marked while
    /// it is read, then those machines only.
    #[gpui_kit::test]
    fn the_memory_machine_picker_offers_this_computer_and_engram_machines(cx: &mut TestAppContext) {
        let scratch = Scratch(std::env::temp_dir().join(format!(
            "gentle-memory-picker-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        )));
        let (workspace, mut cx, _) = picker_workspace(cx, &scratch);
        let shown =
            |cx: &mut gpui_kit::VisualTestContext| cx.debug_bounds("memory-machines").is_some();
        let (_, _, choices) = docked_memory(&workspace, &mut cx);
        assert!(choices.is_empty() && !shown(&mut cx), "{choices:?}");

        let old = SavedMachine::over_ssh(&SshAddress::parse("me@old").unwrap());
        served(&old, false, &[("s", "/home/me/old")], &mut cx);
        let (_, _, choices) = docked_memory(&workspace, &mut cx);
        assert!(choices.is_empty() && !shown(&mut cx), "{choices:?}");

        let far = SavedMachine::over_ssh(&SshAddress::parse("me@far").unwrap());
        let near = SavedMachine::over_ssh(&SshAddress::parse("me@near").unwrap());
        served(&far, true, &[("s", "/home/me/app")], &mut cx);
        served(&near, true, &[], &mut cx);
        let (_, _, choices) = docked_memory(&workspace, &mut cx);
        assert_eq!(
            choices,
            [
                (None, "This computer".to_string(), true),
                (Some(far.fingerprint.clone()), far.name.clone(), false),
                (Some(near.fingerprint.clone()), near.name.clone(), false),
            ]
        );
        assert!(shown(&mut cx));

        pick(&workspace, Some(&far.fingerprint), &mut cx);
        let (_, _, choices) = docked_memory(&workspace, &mut cx);
        let current: Vec<_> = choices.iter().map(|(_, _, current)| *current).collect();
        assert_eq!(current, [false, true, false]);
    }

    /// A machine picked in the docked Memory holds while the focus moves
    /// within the tab, and goes once another tab is shown, the focus rule
    /// then applying again. A picked machine reads the shown tab's session
    /// folder when the tab follows one of its sessions, else the first
    /// folder it listed, else every project there; this computer reads the
    /// root here.
    #[gpui_kit::test]
    fn a_picked_machine_holds_until_the_tab_changes(cx: &mut TestAppContext) {
        let scratch = Scratch(std::env::temp_dir().join(format!(
            "gentle-memory-pick-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        )));
        let (workspace, mut cx, root) = picker_workspace(cx, &scratch);
        let far = SavedMachine::over_ssh(&SshAddress::parse("me@far").unwrap());
        let bare = SavedMachine::over_ssh(&SshAddress::parse("me@bare").unwrap());
        served(
            &far,
            true,
            &[("first", "/home/me/first"), ("s", "/home/me/app")],
            &mut cx,
        );
        served(&bare, true, &[], &mut cx);
        let here = (None, root.clone());
        let on = |saved: &SavedMachine, path: &str| {
            (
                Some(saved.fingerprint.clone()),
                std::path::PathBuf::from(path),
            )
        };
        assert_eq!(docked_memory(&workspace, &mut cx).0, here);

        pick(&workspace, Some(&far.fingerprint), &mut cx);
        assert_eq!(
            docked_memory(&workspace, &mut cx).0,
            on(&far, "/home/me/first")
        );

        // The other agent of the same tab: the pick holds.
        cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| {
                let focused = ws.tab().unwrap().focused().unwrap();
                let other = ws
                    .tab()
                    .unwrap()
                    .leaves()
                    .into_iter()
                    .find(|id| *id != focused);
                ws.focus_pane(other.unwrap(), window, cx);
            })
        });
        assert_eq!(
            docked_memory(&workspace, &mut cx).0,
            on(&far, "/home/me/first")
        );

        // Another tab: the focus rule again, and back on the first tab too.
        cx.update(|window, cx| workspace.update(cx, |ws, cx| ws.activate(1, window, cx)));
        assert_eq!(docked_memory(&workspace, &mut cx).0, here);
        cx.update(|window, cx| workspace.update(cx, |ws, cx| ws.activate(0, window, cx)));
        assert_eq!(docked_memory(&workspace, &mut cx).0, here);

        // A machine with no folder listed: every project there, until this
        // computer is picked again.
        pick(&workspace, Some(&bare.fingerprint), &mut cx);
        let (folder, all, _) = docked_memory(&workspace, &mut cx);
        assert_eq!(folder, on(&bare, "~"));
        assert!(all, "All projects for a machine with no folder");
        pick(&workspace, None, &mut cx);
        let (folder, all, _) = docked_memory(&workspace, &mut cx);
        assert_eq!((folder, all), (here.clone(), false));

        // A tab following one of far's sessions: picking far reads that
        // session's folder, not the first listed; this computer, here.
        let at = SessionRef {
            machine: far.fingerprint.clone(),
            machine_name: far.name.clone(),
            session: "s".into(),
            title: "s".into(),
        };
        cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| {
                ws.on_open_remote_session(&remote::OpenSession(at), window, cx)
            })
        });
        assert_eq!(
            docked_memory(&workspace, &mut cx).0,
            on(&far, "/home/me/app")
        );
        pick(&workspace, None, &mut cx);
        assert_eq!(docked_memory(&workspace, &mut cx).0, here);
        pick(&workspace, Some(&far.fingerprint), &mut cx);
        assert_eq!(
            docked_memory(&workspace, &mut cx).0,
            on(&far, "/home/me/app")
        );
    }

    /// What the sidebar's Git and the docked screens read: whether Files say
    /// why not, the folder on another machine its Git follows, the work
    /// trees Changes and Branches show, the docked history's folder and why
    /// Memory shows nothing.
    type Shown = (
        Option<String>,
        Option<crate::features::git::Folder>,
        (
            Option<crate::features::git::Folder>,
            Option<crate::features::git::Folder>,
        ),
        Option<crate::features::git::Folder>,
        Option<String>,
    );

    /// A tab here after a remote tab whose machine runs git: Changes,
    /// Branches and the docked history read this computer's repository again
    /// (`toplevel`, the root's; the root itself when it is in none), and
    /// Memory reads this computer's Engram, never staying on that machine.
    fn back_on_a_local_tab(cx: &mut TestAppContext, repository: bool) {
        use crate::features::git::Folder;
        if repository && pi_rpc::command("git").arg("--version").output().is_err() {
            return;
        }
        let scratch = Scratch(std::env::temp_dir().join(format!(
            "gentle-back-here-{repository}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        )));
        let root = scratch.0.join("app");
        std::fs::create_dir_all(&root).unwrap();
        if repository {
            crate::features::git::run(&Folder::here(&root), &["init", "-q"]).unwrap();
        }
        let here = match crate::features::git::toplevel(&Folder::here(&root)) {
            Some(toplevel) => toplevel,
            None => Folder::here(&root),
        };
        // A tab here, its agent not started.
        let mut space = Space::new("app".into(), root.clone());
        space.tabs.push(Tab {
            id: 1,
            pinned: false,
            state: TabState::Unbuilt(SavedTab {
                layout: PaneTree::Leaf(SavedPane {
                    kind: PaneKind::Agent,
                    cwd: root.clone(),
                    path: None,
                    session: None,
                    title: Some("here".into()),
                    served: None,
                }),
                pinned: false,
                focused: 0,
                stamps: Default::default(),
            }),
        });
        cx.update(|cx| {
            cx.set_global(crate::features::session::InertTestBackend(
                Default::default(),
            ))
        });
        let (workspace, mut cx) = drawn_workspace(cx, space, 1280., 1.);
        let (store, dir) = (scratch.0.join("settings.json"), scratch.0.join("remote"));
        let saved = SavedMachine::over_ssh(&SshAddress::parse("me@far").unwrap());
        let at = SessionRef {
            machine: saved.fingerprint.clone(),
            machine_name: saved.name.clone(),
            session: "far".into(),
            title: "far".into(),
        };
        let (connection, _) = recorded();
        let sessions = vec![listed("far", std::path::Path::new("/home/me/app"))];
        let hello = serde_json::json!({"type": "hello", "version": 1, "exec": true});
        cx.update(|window, cx| {
            crate::features::files::init(cx);
            remote::load(Some(store), Some(dir), false, cx);
            remote::serve_machine(saved, connection, &hello, sessions, cx);
            let tree = gpui_kit::AppContext::new(cx, |cx| {
                crate::features::files::FileTreeView::new(root.clone(), window, cx)
            });
            workspace.update(cx, |ws, cx| {
                ws.set_sidebar(tree, window, cx);
                ws.activate(0, window, cx);
                ws.ensure_sidebar_memory(window, cx);
                let memory = ws.sidebar_memory.as_ref().unwrap().0.clone();
                memory.update(cx, |memory, _| memory.without_engram());
                ws.show_git_history(Folder::here(&root), window, cx);
            });
        });
        let shown = |cx: &mut gpui_kit::VisualTestContext| -> Shown {
            cx.update(|window, cx| {
                let _ = window.draw(cx);
            });
            cx.run_until_parked();
            cx.update(|_, cx| {
                let ws = workspace.read(cx);
                let tree = ws.sidebar.clone().unwrap();
                let tree = tree.read(cx);
                let memory = ws.sidebar_memory.as_ref().unwrap().0.read(cx);
                (
                    tree.unavailable().map(str::to_string),
                    tree.remote_git().cloned(),
                    tree.git_worktrees(cx),
                    ws.sidebar_history
                        .as_ref()
                        .map(|(folder, _)| folder.clone()),
                    memory.unavailable().map(str::to_string),
                )
            })
        };
        let local = shown(&mut cx);
        assert_eq!(local.1, None);

        // The remote tab: its machine's repository.
        cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| {
                ws.on_open_remote_session(&remote::OpenSession(at), window, cx)
            })
        });
        let (files, git, (changes, branches), history, memory) = shown(&mut cx);
        let there = git.expect("its machine's Git");
        assert_eq!(there.path(), std::path::Path::new("/home/me/app"));
        assert!(there.is_remote() && files.is_some() && memory.is_some());
        assert_eq!(changes.as_ref(), Some(&there));
        assert_eq!(branches.as_ref(), Some(&there));
        assert_eq!(history.as_ref(), Some(&there));

        // Back on the tab here: this computer's.
        cx.update(|window, cx| workspace.update(cx, |ws, cx| ws.activate(0, window, cx)));
        let (files, git, worktrees, history, memory) = shown(&mut cx);
        assert_eq!((files, git, memory), (None, None, None));
        assert_eq!(worktrees, (Some(here.clone()), Some(here)));
        assert_eq!(history, Some(Folder::here(&root)));
    }

    #[gpui_kit::test]
    fn back_on_a_local_tab_its_git_reads_this_computers_repository(cx: &mut TestAppContext) {
        back_on_a_local_tab(cx, true);
    }

    #[gpui_kit::test]
    fn back_on_a_local_tab_outside_any_repository_its_git_leaves_the_remote_one(
        cx: &mut TestAppContext,
    ) {
        back_on_a_local_tab(cx, false);
    }
}
