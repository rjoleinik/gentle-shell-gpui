//! The activity line over the composer: turn timer, phase, current tool and
//! the session's status chips (widgets, usage, helpers, jobs, rate limits).

use crate::shared::button::ActionButton;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariants as _};
use gpui_kit::component::popover::{Popover, PopoverState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Disableable as _, Icon, Selectable, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::{TINY, clock, composer_width};
use crate::features::session::SessionView;
use crate::features::session::agents::now_ms;
use crate::shared::language;
use crate::shared::ui;
use gentle_core::gentle_state::JobOutcome;
use gentle_core::tools;
use gentle_core::transcript::{Item, ToolStatus, format_tokens};

impl SessionView {
    /// Elapsed time, phase and current tool over the composer, with the
    /// session's live chips on the right.
    pub(super) fn render_activity(
        &self,
        rem_size: Pixels,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        // The task panel and the board list the helpers and jobs: their
        // chips step aside.
        let panel = match self.todo_style_now(rem_size, cx) {
            gentle_core::todo_view::TodoStyle::Panel => self.todo_panel_has_content(),
            gentle_core::todo_view::TodoStyle::Board => self.genui.expanded().is_none(),
            _ => false,
        };
        let busy = self.busy();
        let waiting = self.live.pending.as_ref().filter(|p| !p.started);
        let since = self.turn_since();
        // A stop was asked for this very turn: say so until it ends.
        let stopping = since.is_some() && self.live.stopping == since;
        // Only shown while busy; with no tool running there is nothing to find.
        let scan = busy && self.transcript.running_tools() > 0;
        let current_tool = self
            .transcript
            .items
            .get(if scan { 0 } else { self.transcript.items.len() }..)
            .unwrap_or_default()
            .iter()
            .rev()
            .find_map(|item| match item {
                Item::Tool {
                    name,
                    args,
                    details,
                    status: ToolStatus::Running,
                    ..
                } => {
                    let s = tools::summarize(name, args, details);
                    Some(if s.subject.is_empty() {
                        s.title
                    } else {
                        format!(
                            "{} {}",
                            s.title,
                            gentle_core::text::first_line(&s.subject, 60)
                        )
                    })
                }
                _ => None,
            });
        let provider = self.models.current.as_ref().map_or_else(
            || language::text(cx, "session.activity.the_agent"),
            |m| m.provider.clone(),
        );
        let sections = self.desktop.sections();
        // Gentle Shell's own ODD phase (`implementing…`) when its session feed
        // reports one; the phase inferred from tool calls otherwise.
        let feed_phase = sections.phase_label().map(str::to_string);
        // A question the session waits on that the app shows no dialog for
        // (it only works in the terminal, or no dialog came).
        let question = sections
            .pending_question(std::time::Instant::now())
            .filter(|_| self.extension.dialogs.is_empty())
            .map(|question| {
                let text = gentle_core::text::first_line(&question.question, 80);
                if question.terminal_only {
                    format!(
                        "{} {text}",
                        language::text(cx, "session.activity.answer_in_terminal.prefix")
                    )
                } else {
                    format!(
                        "{} {text}",
                        language::text(cx, "session.activity.waiting_answer.prefix")
                    )
                }
            });

        let stopping_word = language::text(cx, "session.activity.stopping");
        let waiting_for = language::text(cx, "session.activity.waiting.prefix");
        let working = language::text(cx, "session.activity.working");
        // A session its server put to sleep says so while it is idle, and
        // that it is waking while its agent starts again (`sleep.rs`): quiet,
        // never an error or a warning.
        let asleep = self
            .sleep()
            .label_key()
            .map(|key| language::text(cx, key))
            .filter(|_| !busy);

        let left = h_flex()
            .flex_1()
            .min_w_0()
            .gap_2()
            .overflow_hidden()
            .whitespace_nowrap()
            .when_some(question, |this, question| {
                this.child(
                    h_flex()
                        .min_w_0()
                        .gap_1()
                        .text_color(ui::warning())
                        .child(Icon::new(IconName::MessageSquare).xsmall())
                        .child(
                            div()
                                .min_w_0()
                                .overflow_hidden()
                                .text_ellipsis()
                                .child(question),
                        ),
                )
            })
            .when(busy, |this| {
                // The turn's clock; the composer's orbit shows it's live.
                this.when_some(since, |this, since| {
                    this.child(
                        div()
                            .font_family(ui::mono())
                            .text_size(ui::code_rems(11.))
                            .text_color(ui::muted())
                            .child(clock(since.elapsed())),
                    )
                    .child(ui::each_second())
                })
                .child(div().h(rems(10. / 16.)).w(px(1.)).bg(ui::border_strong()))
                .map(|this| match (waiting, feed_phase, self.activity.phase) {
                    _ if stopping => this.child(
                        div()
                            .text_color(ui::muted())
                            .child(format!("✿ {stopping_word}")),
                    ),
                    (Some(_), _, _) => this.child(
                        div()
                            .text_color(ui::petal())
                            .child(format!("✿ {waiting_for} {provider}…")),
                    ),
                    (None, Some(label), _) => {
                        this.child(div().text_color(ui::petal()).child(format!("✿ {label}")))
                    }
                    (None, None, Some(phase)) => {
                        this.child(div().text_color(ui::petal()).child(format!("✿ {phase}…")))
                    }
                    (None, None, None) => {
                        this.child(div().text_color(ui::petal()).child(format!("✿ {working}")))
                    }
                })
                .when_some(current_tool, |this, tool| {
                    this.child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .text_ellipsis()
                            .text_color(ui::muted())
                            .child(tool),
                    )
                })
            })
            .when_some(asleep, |this, line| {
                this.child(
                    h_flex()
                        .min_w_0()
                        .gap_1()
                        .text_color(ui::muted())
                        .child(Icon::new(IconName::Moon).xsmall().text_color(ui::faint()))
                        .child(
                            div()
                                .min_w_0()
                                .overflow_hidden()
                                .text_ellipsis()
                                .child(line),
                        ),
                )
            });

        let width = self.pane_width.get();
        // Only what needs you shows by itself; the rest waits one hover away.
        // Extension statuses (a server's state) fold into one quiet chip, as
        // do the plan limits until one runs high; tiny panes fold every
        // limit. Engram's status is the exception: its brain opens the
        // Memory screen on what it names (folded too in tiny panes).
        let collapse = width < f32::from(rems(TINY / 16.).to_pixels(rem_size));
        // The jobs card spans the composer, whatever chips sit right of its
        // own: it hangs off the whole line, and its chip opens it.
        let jobs_open = window.use_keyed_state("jobs-card-open", cx, |_, _| false);
        let jobs = if panel {
            None
        } else {
            let max = super::super::chat_width::cap(super::COMPOSER_MAX, cx);
            self.render_jobs_chip(composer_width(width, rem_size, max), jobs_open.clone(), cx)
        };
        // A chip gone with its jobs (or into the task panel) leaves no card
        // to reopen by itself.
        if jobs.is_none() && *jobs_open.read(cx) {
            jobs_open.update(cx, |open, _| *open = false);
        }
        let (jobs_chip, jobs_card) = jobs.unzip();
        let memory = self
            .extension
            .statuses
            .get("engram")
            .filter(|_| !collapse)
            .and_then(|s| Some((s.clone(), gentle_core::engram::status_target(s)?)));
        let statuses: Vec<(String, String)> = self
            .extension
            .statuses
            .iter()
            .filter(|(k, _)| !matches!(k.as_str(), "gentle:mode" | "gentle:yolo" | "gentle-jobs"))
            .filter(|(k, _)| memory.is_none() || k.as_str() != "engram")
            .map(|(k, s)| {
                let text = if k == "engram" {
                    memory_status_text(s, cx)
                } else {
                    s.clone()
                };
                (k.clone(), text)
            })
            .collect();
        let limit_color = |percent: u32| {
            use gentle_core::usage::subscription::LimitTone;
            match gentle_core::usage::subscription::limit_tone(f64::from(percent)) {
                LimitTone::Danger => Some(ui::danger()),
                LimitTone::Warning => Some(ui::warning()),
                LimitTone::Calm => None,
            }
        };
        let folded: Vec<String> = statuses
            .iter()
            .map(|(_, s)| s.clone())
            .chain(
                self.extension
                    .rate_limits
                    .values()
                    .filter(|l| collapse || limit_color(l.percent).is_none())
                    .map(|l| l.text.clone()),
            )
            .collect();
        let right = h_flex()
            .flex_shrink_0()
            // Each control brings its own 4px inset (an xsmall button's box),
            // so a hairline gap reads as one group: ~10px between glyphs.
            .gap_0p5()
            .when(!folded.is_empty(), |this| {
                let tip = folded.join("\n");
                this.child(
                    div()
                        .id("status-overflow")
                        .flex()
                        .items_center()
                        // The box of an xsmall ghost button, as its neighbours.
                        .h_5()
                        .px_1()
                        .gap_1()
                        .text_color(ui::faint())
                        .hover(|s| s.text_color(ui::muted()))
                        .child(Icon::new(IconName::Info).xsmall())
                        .when(folded.len() > 1, |d| d.child(folded.len().to_string()))
                        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx)),
                )
            })
            // The working tree has changes: `±` and the count; a click
            // opens the review.
            .when(!collapse, |this| {
                this.children(self.render_changes_button(cx))
            })
            // Engram's status: a brain (and the memory it just touched); a
            // click opens Memory on that project and memory.
            .when_some(memory, |this, (status, target)| {
                this.child(render_memory_button(status, target, cx))
            })
            // Drawer: the task list's ring, which raises the list from
            // behind the composer.
            .children(self.render_todo_ring(cx))
            .when(self.activity.queued > 0, |this| {
                let unit = language::text(
                    cx,
                    if self.activity.queued == 1 {
                        "session.activity.queued.one"
                    } else {
                        "session.activity.queued.other"
                    },
                );
                this.child(ui::chip(
                    format!("{} {unit}", self.activity.queued),
                    ui::warning(),
                ))
            })
            // Tern-style: jobs and widgets live in chips here instead of a
            // side panel. The task list floats at the top of the
            // conversation instead (see `render_todo_island`).
            .when(!collapse, |this| this.children(self.render_widget_chips()))
            .when(self.helpers_visible() && !panel, |this| {
                this.child(self.render_helpers_chip(cx))
            })
            // Background jobs right after the helpers: how many run.
            .children(jobs_chip)
            .children(
                self.extension
                    .rate_limits
                    .iter()
                    .filter(|_| !collapse)
                    .filter_map(|(window, limit)| {
                        let color = limit_color(limit.percent)?;
                        let tip = limit.text.clone();
                        Some(
                            div()
                                .id(ElementId::Name(format!("limit-{window}").into()))
                                .child(ui::chip(
                                    format!("{} {}%", limit_label(window), limit.percent),
                                    color,
                                ))
                                .tooltip(move |window, cx| {
                                    Tooltip::new(tip.clone()).build(window, cx)
                                }),
                        )
                    }),
            )
            // The review switch sits with the permission chip: both are this
            // workspace's rules for the agent (Gentle Shell `main`).
            .when(!collapse || self.live.review_picker, |this| {
                this.children(self.render_review_chip(cx))
            })
            .child(self.render_mode_picker(cx));

        h_flex()
            .debug_selector(|| "activity-row".into())
            .relative()
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .h(rems(24. / 16.))
            .px_1()
            .gap_3()
            .text_size(rems(11. / 16.))
            .child(left)
            .child(right)
            .children(jobs_card.map(|card| {
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .h_0()
                    .child(card)
            }))
    }

    // ── Status chips (Tern-style: everything that used to sit in a side
    //    panel lives in small chips over the composer, each opening a card) ──

    /// Whether the jobs chip has anything to show (structured or legacy).
    pub(super) fn jobs_visible(&self) -> bool {
        if self.desktop.jobs_ready() {
            !self.desktop.jobs().is_empty()
        } else {
            !self.activity.jobs.is_empty()
        }
    }

    /// Whether the helpers chip has anything to show (structured or legacy).
    pub(super) fn helpers_visible(&self) -> bool {
        if self.desktop.subagents_ready() {
            !self.desktop.subagents().is_empty()
        } else {
            self.activity
                .agents
                .as_ref()
                .is_some_and(|a| !a.tasks.is_empty())
        }
    }

    /// Background jobs, while the session has any: the running count, in
    /// accent while one runs and muted at rest. The card lists the latest
    /// 20 newest first (label, status, elapsed); a row opens that job's
    /// output in the Agents window's Jobs tab, which lists them all.
    ///
    /// Returns the chip and its card apart: the card is `width` wide (the
    /// composer's) and hangs off the whole activity line, so chips right of
    /// this one cannot push it past the composer's left edge; `open` holds
    /// whether it shows.
    fn render_jobs_chip(
        &self,
        width: Pixels,
        open: Entity<bool>,
        cx: &mut Context<Self>,
    ) -> Option<(AnyElement, AnyElement)> {
        // Counts use the full list, never the truncated display rows, so a
        // >20-job session still reports its real running/total.
        let tally = self.job_tally();
        if !tally.shows() {
            return None;
        }
        let now = now_ms();
        let rows: Vec<(String, String, String, Hsla, Option<String>)> = self
            .job_rows(cx)
            .iter()
            .take(20)
            .map(|row| {
                let color = match row.outcome() {
                    JobOutcome::Running => ui::accent(),
                    JobOutcome::Succeeded => ui::success(),
                    JobOutcome::Failed => ui::danger(),
                };
                (
                    row.id().to_string(),
                    row.label().to_string(),
                    row.status(),
                    color,
                    row.elapsed(now),
                )
            })
            .collect();
        let color = if tally.running > 0 {
            ui::accent()
        } else {
            ui::muted()
        };
        let weak = cx.entity().downgrade();
        let ids: Vec<String> = rows.iter().map(|row| row.0.clone()).collect();
        let label: SharedString = tally.label().into();
        let shown = *open.read(cx);
        let set_open = {
            let open = open.clone();
            move |value: bool, cx: &mut App| {
                open.update(cx, |open, cx| {
                    if *open != value {
                        *open = value;
                        cx.notify();
                    }
                });
            }
        };
        let chip = chip_button(
            &"jobs".into(),
            IconName::Activity,
            color,
            label.clone(),
            false,
        )
        .selected(shown)
        .on_mouse_down(MouseButton::Left, {
            let open = open.clone();
            let set_open = set_open.clone();
            move |_, _, cx| {
                // Pressed while the card was open, the card's own
                // click-outside already closed it: only a chip pressed while
                // closed opens it, as a popover's trigger does.
                if *open.read(cx) == shown {
                    set_open(!shown, cx);
                }
            }
        })
        .on_click({
            let set_open = set_open.clone();
            move |event, _, cx| {
                if event.is_keyboard() {
                    set_open(!shown, cx);
                }
            }
        })
        .into_any_element();
        let card = chip_popover(
            ChipPopoverOptions::new("jobs", IconName::Activity, color, label)
                .title(language::text(cx, "session.activity.background_jobs"))
                .count(format!("{}/{}", tally.running, tally.total))
                // Output reads better long and low, as wide as the input,
                // than tall over the conversation.
                .wide(width, rems(200. / 16.))
                .spanning()
                .row_click(std::rc::Rc::new(move |ix, _, cx| {
                    if let Some(id) = ids.get(ix) {
                        let _ = weak.update(cx, |this, cx| this.show_job(id, cx));
                    }
                })),
            move || {
                rows.iter()
                    .map(|(id, label, status, color, elapsed)| {
                        let selector = format!("jobs-card-row-{id}");
                        v_flex()
                            .debug_selector(move || selector.clone())
                            .gap_0p5()
                            .child(
                                h_flex()
                                    .gap_2()
                                    .min_w_0()
                                    .text_size(rems(12. / 16.))
                                    .child(
                                        div()
                                            .flex_none()
                                            .size(rems(6. / 16.))
                                            .rounded_full()
                                            .bg(*color),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .font_family(ui::mono())
                                            .text_size(ui::code_rems(12.))
                                            .text_color(ui::fg())
                                            .child(label.clone()),
                                    )
                                    .child(
                                        div().flex_none().text_color(*color).child(status.clone()),
                                    ),
                            )
                            .when_some(elapsed.clone(), |d, elapsed| {
                                d.child(
                                    div()
                                        .pl_4()
                                        .min_w_0()
                                        .text_size(ui::code_rems(11.))
                                        .font_family(ui::mono())
                                        .text_color(ui::faint())
                                        .child(elapsed),
                                )
                            })
                            .into_any_element()
                    })
                    .collect()
            },
        )
        .open(shown)
        // Escape, a click outside or a row's click closes it.
        .on_open_change(move |open, _, cx| set_open(*open, cx))
        .into_any_element();
        Some((chip, card))
    }

    /// Extension widgets (`setWidget`): one chip each, its lines on click.
    /// Gentle Shell's YOLO banner (`gentle:yolo`) is left out: the
    /// permission chip already shows the mode.
    fn render_widget_chips(&self) -> Vec<AnyElement> {
        self.extension
            .widgets
            .iter()
            .filter(|(key, _)| key.as_str() != "gentle:yolo")
            .map(|(key, lines)| {
                let lines = lines.clone();
                chip_popover(
                    ChipPopoverOptions::new(
                        SharedString::from(format!("widget-{key}")),
                        IconName::LayoutDashboard,
                        ui::muted(),
                        gentle_core::text::first_line(key, 18),
                    )
                    .title(key),
                    move || {
                        lines
                            .iter()
                            .map(|line| {
                                div()
                                    .min_w_0()
                                    .text_size(ui::code_rems(12.))
                                    .font_family(ui::mono())
                                    .text_color(ui::muted())
                                    .child(line.clone())
                                    .into_any_element()
                            })
                            .collect()
                    },
                )
                .into_any_element()
            })
            .collect()
    }

    /// The helpers (subagents) to list, and how many are active: the
    /// structured list once the channel seeded it, the widget otherwise.
    pub(super) fn helper_rows(&self) -> (usize, Vec<HelperRow>) {
        if self.desktop.subagents_ready() {
            let agents = self.desktop.subagents();
            (
                agents
                    .iter()
                    .filter(|agent| gentle_core::activity::is_active_status(&agent.status))
                    .count(),
                agents
                    .iter()
                    .take(20)
                    .map(|agent| {
                        (
                            agent.id.clone(),
                            agent.agent.clone(),
                            agent.status.clone(),
                            crate::features::session::agents::status_color(&agent.status),
                            gentle_core::activity::model_effort(
                                agent.model.as_deref(),
                                agent.thinking.as_deref(),
                            ),
                            Some(agent.last_step.to_string()),
                        )
                    })
                    .collect::<Vec<_>>(),
            )
        } else {
            match &self.activity.agents {
                Some(activity) => (
                    (activity.summary.running + activity.summary.waiting + activity.summary.queued)
                        as usize,
                    activity
                        .tasks
                        .iter()
                        .take(20)
                        .map(|task| {
                            let s = &task.summary;
                            (
                                s.id.clone(),
                                s.agent.clone(),
                                s.status.clone(),
                                crate::features::session::agents::status_color(&s.status),
                                s.label.clone(),
                                s.last_step
                                    .as_deref()
                                    .map(|step| gentle_core::text::first_line(step, 60)),
                            )
                        })
                        .collect::<Vec<_>>(),
                ),
                None => (0, Vec::new()),
            }
        }
    }

    /// How many helpers there are, past the rows [`Self::helper_rows`] lists.
    fn helper_total(&self) -> usize {
        if self.desktop.subagents_ready() {
            self.desktop.subagents().len()
        } else {
            self.activity
                .agents
                .as_ref()
                .map_or(0, |activity| activity.tasks.len())
        }
    }

    /// Helpers (subagents): "1/3" active of total; the card lists each with
    /// its status, task (or, from the structured list, its model) and last
    /// step, and opens the full Agents window. A row opens that helper's
    /// activity ([`super::super::SessionEvent::OpenAgentActivity`]).
    fn render_helpers_chip(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (active, rows) = self.helper_rows();
        let total = self.helper_total();
        let color = if active > 0 {
            ui::warning()
        } else {
            ui::muted()
        };
        let weak = cx.entity().downgrade();
        let open_agents = weak.clone();
        let ids: Vec<String> = rows.iter().map(|row| row.0.clone()).collect();
        let active_unit = language::text(
            cx,
            if active == 1 {
                "session.activity.active.one"
            } else {
                "session.activity.active.other"
            },
        );
        let total_unit = language::text(cx, "session.activity.total");
        chip_popover(
            ChipPopoverOptions::new(
                "helpers",
                IconName::Users,
                color,
                format!("{active}/{total}"),
            )
            .title(language::text(cx, "session.activity.helpers"))
            .pill(
                format!("{active} {active_unit}"),
                if active > 0 {
                    ui::warning()
                } else {
                    ui::muted()
                },
            )
            .pill(format!("{total} {total_unit}"), ui::muted())
            .row_click(std::rc::Rc::new(move |ix, _, cx| {
                if let Some(id) = ids.get(ix).cloned() {
                    let _ = weak.update(cx, |_, cx| {
                        cx.emit(super::super::SessionEvent::OpenAgentActivity(id));
                    });
                }
            }))
            .footer_action(Box::new(move |_window, cx| {
                h_flex()
                    .child(
                        ActionButton::new("helpers-open-agents")
                            .xsmall()
                            .icon(Icon::new(IconName::Users))
                            .label(ui::with_action_keys(
                                &language::text(cx, "session.activity.open_agents"),
                                &crate::features::session::ToggleAgents,
                                Some(crate::features::session::CONTEXT),
                                cx,
                            ))
                            .on_click(cx.listener({
                                let open_agents = open_agents.clone();
                                move |state: &mut PopoverState, _, window, cx| {
                                    state.dismiss(window, cx);
                                    let _ = open_agents
                                        .update(cx, |this, cx| this.open_agents(None, cx));
                                }
                            })),
                    )
                    .into_any_element()
            })),
            move || {
                rows.iter()
                    .map(|(id, agent, status, color, label, step)| {
                        let selector = format!("helper-row-{id}");
                        v_flex()
                            .debug_selector(move || selector.clone())
                            .gap_0p5()
                            .child(
                                h_flex()
                                    .gap_2()
                                    .min_w_0()
                                    .text_size(rems(12. / 16.))
                                    .child(
                                        div()
                                            .flex_none()
                                            .size(rems(6. / 16.))
                                            .rounded_full()
                                            .bg(*color),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_color(ui::fg())
                                            .child(agent.clone()),
                                    )
                                    .child(
                                        div().flex_none().text_color(*color).child(status.clone()),
                                    ),
                            )
                            .when_some(label.clone(), |d, label| {
                                d.child(
                                    div()
                                        .pl_4()
                                        .min_w_0()
                                        .text_size(rems(11. / 16.))
                                        .text_color(ui::muted())
                                        .child(label),
                                )
                            })
                            .when_some(step.clone(), |d, step| {
                                d.child(
                                    div()
                                        .pl_4()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(ui::code_rems(11.))
                                        .font_family(ui::mono())
                                        .text_color(ui::faint())
                                        .child(step),
                                )
                            })
                            .into_any_element()
                    })
                    .collect()
            },
        )
    }

    /// The working tree's changes: the `±` icon with the file count in
    /// amber, as on the sidebar's Changes tab; a click opens the review.
    fn render_changes_button(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let files = self.git.snapshot.as_ref()?.files.len();
        if files == 0 {
            return None;
        }
        let unit = language::text(
            cx,
            if files == 1 {
                "session.activity.files.one"
            } else {
                "session.activity.files.other"
            },
        );
        let tip = format!(
            "{} {files} {unit}",
            language::text(cx, "session.activity.review_changes.prefix")
        );
        Some(
            h_flex()
                .id("review-changes")
                .debug_selector(|| "review-changes".into())
                .flex_none()
                // The box of an xsmall ghost button, as its neighbours.
                .h_5()
                .px_1()
                .gap_0p5()
                .rounded_md()
                .cursor_pointer()
                .text_color(ui::faint())
                .hover(|s| s.text_color(ui::muted()).bg(ui::surface_hover()))
                .child(Icon::new(IconName::Diff).xsmall())
                .child(
                    div()
                        .font_family(ui::mono())
                        .text_size(ui::code_rems(10.5))
                        .text_color(ui::warning())
                        .child(files.to_string()),
                )
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .on_click(cx.listener(|_, _, _, cx| {
                    cx.emit(crate::features::session::SessionEvent::OpenScreen(
                        gentle_core::commands::Screen::Changes,
                    ))
                })),
        )
    }

    /// What the session spent, quietly beside the send: the cost in the
    /// code font after a dollar sign (or the last response's output), the
    /// last response's tokens on click.
    pub(super) fn render_usage_chip(&self, cx: &App) -> Option<impl IntoElement + use<>> {
        let usage = self.transcript.last_usage;
        let cost = self.usage.cost;
        let (icon, label) = if cost > 0.0 {
            (IconName::DollarSign, format!("{cost:.2}"))
        } else {
            (
                IconName::ChartPie,
                format!(
                    "{} {}",
                    language::text(cx, "session.usage.out"),
                    format_tokens(usage?.output)
                ),
            )
        };
        let rows: Vec<(String, String)> = usage
            .map(|usage| {
                vec![
                    (
                        language::text(cx, "session.usage.input"),
                        format_tokens(usage.input),
                    ),
                    (
                        language::text(cx, "session.usage.output"),
                        format_tokens(usage.output),
                    ),
                    (
                        language::text(cx, "session.usage.cache_read"),
                        format_tokens(usage.cache_read),
                    ),
                ]
            })
            .unwrap_or_default()
            .into_iter()
            .chain((cost > 0.0).then(|| {
                (
                    language::text(cx, "session.usage.session_cost"),
                    format!("${cost:.2}"),
                )
            }))
            .collect();
        Some(chip_popover(
            ChipPopoverOptions::new("last-usage", icon, ui::faint(), label)
                .title(language::text(cx, "session.usage.title"))
                .mono(),
            move || {
                rows.iter()
                    .map(|(name, value)| {
                        h_flex()
                            .text_size(rems(12. / 16.))
                            .child(div().flex_1().text_color(ui::muted()).child(name.clone()))
                            .child(
                                div()
                                    .font_family(ui::mono())
                                    .text_size(ui::code_rems(12.))
                                    .text_color(ui::fg())
                                    .child(value.clone()),
                            )
                            .into_any_element()
                    })
                    .collect()
            },
        ))
    }
}

/// gentle-engram's `🧠 <project> · <state>` with the state in the interface
/// language; a status of another shape, or a state this does not know, is
/// shown as sent.
fn memory_status_text(status: &str, cx: &App) -> String {
    let Some((head, state)) = status.split_once(" · ") else {
        return status.to_string();
    };
    match gentle_core::engram::state_text(state) {
        Some((key, part)) => format!("{head} · {}", language::text(cx, key).replace("{}", part)),
        None => status.to_string(),
    }
}

/// gentle-engram's status as a button in the changes button's look: the
/// brain, `#id` once the status names a memory (saved, updated, read,
/// reviewed); the status itself and what opens in the tooltip.
fn render_memory_button(
    status: String,
    target: gentle_core::engram::MemoryTarget,
    cx: &mut Context<SessionView>,
) -> impl IntoElement + use<> {
    let opens = match (target.observation, &target.project) {
        (Some(id), _) => format!(
            "{}{id}",
            language::text(cx, "session.activity.open_memory.prefix")
        ),
        (None, Some(project)) => format!(
            "{} {project}",
            language::text(cx, "session.activity.open_memories.prefix")
        ),
        (None, None) => language::text(cx, "session.activity.open_memory_plain"),
    };
    let tip = format!("{}\n{opens}", memory_status_text(&status, cx));
    h_flex()
        .id("engram-memory")
        .flex_none()
        // The box of an xsmall ghost button, as its neighbours.
        .h_5()
        .px_1()
        .gap_0p5()
        .rounded_md()
        .cursor_pointer()
        .text_color(ui::faint())
        .hover(|s| s.text_color(ui::muted()).bg(ui::surface_hover()))
        .child(Icon::new(IconName::Brain).xsmall())
        .when_some(target.observation, |this, id| {
            this.child(
                div()
                    .font_family(ui::mono())
                    .text_size(ui::code_rems(10.5))
                    .child(format!("#{id}")),
            )
        })
        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
        .on_click(cx.listener(move |_, _, _, cx| {
            cx.emit(crate::features::session::SessionEvent::OpenMemory(
                target.clone(),
            ))
        }))
}

/// An extra control at a chip card header's right side (where the count
/// otherwise sits): it is rebuilt with the card, so it can carry a listener
/// on the popover's own state — `cx.listener` + `state.dismiss` — to act and
/// close in one click.
pub(super) type ChipHeaderAction =
    Box<dyn Fn(&mut Window, &mut Context<PopoverState>) -> AnyElement>;

/// An extra control at the bottom of a chip card's scrollable body. Like
/// [`ChipHeaderAction`], it is rebuilt with the card and can dismiss the
/// popover from its click handler.
pub(super) type ChipFooterAction = ChipHeaderAction;

/// What a click on the card's row at this index does; the card closes first.
pub(super) type ChipRowClick = std::rc::Rc<dyn Fn(usize, &mut Window, &mut App)>;

/// The slots of a chip card's header, shared by every chip popover: the
/// trigger's id, icon and color, its label, the card's title, and either a
/// count in `ui::mono()` or a header action where the count would sit.
pub(super) struct ChipPopoverOptions {
    id: SharedString,
    icon: IconName,
    color: Hsla,
    label: SharedString,
    title: SharedString,
    count: SharedString,
    pills: Vec<(SharedString, Hsla)>,
    action: Option<ChipHeaderAction>,
    footer_action: Option<ChipFooterAction>,
    row_click: Option<ChipRowClick>,
    mono: bool,
    /// The card's width and its list's height when not the default
    /// 360×380 (see [`ChipPopoverOptions::wide`]).
    wide: Option<(Pixels, Rems)>,
    /// Hung off its parent's width, not its chip (see
    /// [`ChipPopoverOptions::spanning`]).
    spanning: bool,
    ring: Option<(
        f32,
        ButtonCustomVariant,
        Entity<SessionView>,
        bool,
        bool,
        bool,
    )>,
}

impl ChipPopoverOptions {
    pub(super) fn new(
        id: impl Into<SharedString>,
        icon: IconName,
        color: Hsla,
        label: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            icon,
            color,
            label: label.into(),
            title: "".into(),
            count: "".into(),
            pills: Vec::new(),
            action: None,
            footer_action: None,
            row_click: None,
            mono: false,
            wide: None,
            spanning: false,
            ring: None,
        }
    }

    /// The card's title, next to the icon.
    pub(super) fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = title.into();
        self
    }

    /// A right-side count in `ui::mono()` ("2/3", "3.4k of 200k").
    pub(super) fn count(mut self, count: impl Into<SharedString>) -> Self {
        self.count = count.into();
        self
    }

    /// A right-side count pill (`ui::chip`); several sit side by side, as
    /// Helpers' active and total.
    pub(super) fn pill(mut self, text: impl Into<SharedString>, color: Hsla) -> Self {
        self.pills.push((text.into(), color));
        self
    }

    /// A right-side control instead of the count (see [`ChipHeaderAction`]).
    pub(super) fn action(mut self, action: ChipHeaderAction) -> Self {
        self.action = Some(action);
        self
    }

    pub(super) fn ring(
        mut self,
        percent: f32,
        session: Entity<SessionView>,
        open: bool,
        hovered: bool,
        compacting: bool,
        cx: &App,
    ) -> Self {
        self.ring = Some((
            percent,
            ButtonCustomVariant::new(cx),
            session,
            open,
            hovered,
            compacting,
        ));
        self
    }

    /// A bottom control under the card's list, kept in view while it scrolls
    /// (see [`ChipFooterAction`]).
    pub(super) fn footer_action(mut self, action: ChipFooterAction) -> Self {
        self.footer_action = Some(action);
        self
    }

    /// Rows that act on click (see [`ChipRowClick`]).
    pub(super) fn row_click(mut self, click: ChipRowClick) -> Self {
        self.row_click = Some(click);
        self
    }

    /// The trigger's label in `ui::mono()`, for figures.
    pub(super) fn mono(mut self) -> Self {
        self.mono = true;
        self
    }

    /// A card `width` wide whose list scrolls past `list_height`: a long,
    /// low card the width of the composer, leaving the chat above in view.
    pub(super) fn wide(mut self, width: Pixels, list_height: Rems) -> Self {
        self.wide = Some((width, list_height));
        self
    }

    /// The card hangs off an invisible anchor as wide as its parent (the
    /// activity line, so the composer) instead of off its chip, and opens
    /// only through `Popover::open`: the chip, drawn apart with
    /// [`chip_button`], may sit anywhere along the line.
    pub(super) fn spanning(mut self) -> Self {
        self.spanning = true;
        self
    }
}

/// A chip's trigger look: a ghost xsmall button with its icon and label.
fn chip_button(
    id: &SharedString,
    icon: IconName,
    color: Hsla,
    label: SharedString,
    mono: bool,
) -> ActionButton {
    let selector = format!("{id}-chip");
    ActionButton::new(SharedString::from(selector.clone()))
        .debug_selector(move || selector.clone())
        .ghost()
        .xsmall()
        .text_color(color)
        .when(mono, |b| b.font_family(ui::mono()))
        .icon(Icon::new(icon))
        .label(label)
}

/// The invisible, zero-height trigger a spanning card hangs off (see
/// [`ChipPopoverOptions::spanning`]): as wide as its parent, never clicked.
#[derive(IntoElement)]
struct CardAnchor {
    open: bool,
}

impl Selectable for CardAnchor {
    fn selected(mut self, selected: bool) -> Self {
        self.open = selected;
        self
    }

    fn is_selected(&self) -> bool {
        self.open
    }
}

impl RenderOnce for CardAnchor {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        div().w_full().h_0()
    }
}

/// A status chip over the composer that opens a card above it: icon, title,
/// optional count or header action, and the rows `body` builds when the card
/// opens. Every chip (todos, jobs, widgets, usage) shares this look.
pub(super) fn chip_popover(
    options: ChipPopoverOptions,
    body: impl Fn() -> Vec<AnyElement> + 'static,
) -> Popover {
    let ChipPopoverOptions {
        id,
        icon,
        color,
        label,
        title,
        count,
        pills,
        action,
        footer_action,
        row_click,
        mono,
        wide,
        spanning,
        ring,
    } = options;
    let (width, list_height): (Length, Rems) = match wide {
        Some((width, height)) => (width.into(), height),
        None => (rems(360. / 16.).into(), rems(380. / 16.)),
    };
    let ring_session = ring
        .as_ref()
        .map(|(_, _, session, open, _, compacting)| (session.downgrade(), *open && !compacting));
    let popover =
        Popover::new(SharedString::from(format!("{id}-popover"))).anchor(Anchor::BottomRight);
    // A spanning card's chip is drawn apart: it builds no trigger here.
    let popover = if spanning {
        popover
            .trigger(CardAnchor { open: false })
            .trigger_style(StyleRefinement::default().w_full())
    } else if let Some((percent, style, session, open, hovered, compacting)) = ring {
        let hover_session = session.downgrade();
        popover.trigger(
            Button::new("context-ring-trigger")
                .custom(style)
                .xsmall()
                .size(rems(25. / 16.))
                .p_0()
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .cursor(CursorStyle::Arrow)
                .disabled(compacting)
                .on_hover(move |hovered, _, cx| {
                    let _ = hover_session.update(cx, |session, cx| {
                        let hovered = *hovered && !session.usage.compacting;
                        if session.usage.context_ring_hovered != hovered {
                            session.usage.context_ring_hovered = hovered;
                            cx.notify();
                        }
                    });
                })
                .child(
                    div()
                        .id("context-ring")
                        .when(!open && !compacting, |ring| {
                            ring.tooltip(|window, cx| {
                                Tooltip::element(|_, cx| {
                                    div()
                                        .debug_selector(|| "context-ring-tooltip".into())
                                        .child(language::text(
                                            cx,
                                            "session.activity.context_tooltip",
                                        ))
                                })
                                .build(window, cx)
                            })
                        })
                        .child(ui::progress_ring(
                            percent / 100.,
                            color,
                            hovered && !compacting,
                            rems(25. / 16.),
                        )),
                ),
        )
    } else {
        popover.trigger(chip_button(&id, icon, color, label, mono))
    };
    popover
        .w(width)
        .appearance(false)
        .when_some(ring_session, |popover, (session, open)| {
            popover.open(open).on_open_change(move |open, _, cx| {
                let _ = session.update(cx, |session, cx| {
                    session.usage.context_details_open = *open && !session.usage.compacting;
                    if !session.usage.context_details_open {
                        session.usage.session_details_expanded = false;
                        session.live.escape_closed = Some(std::time::Instant::now());
                    }
                    cx.notify();
                });
            })
        })
        .content(move |_, window, cx| {
            // The card never outgrows the window: the list yields first,
            // the header and footer stay.
            let card_max = window.viewport_size().height * 0.6;
            let rows = body();
            // Rows that act on click take the keyboard too: ↑/↓ move a
            // highlight, Enter does what a click on it does.
            let keys = row_click.as_ref().map(|click| {
                let keys =
                    ui::PopoverKeys::new(SharedString::from(format!("{id}-keys")), 0, window, cx);
                (keys, click.clone())
            });
            let cursor = keys.as_ref().map(|(keys, _)| keys.cursor(cx));
            let scroll = match &keys {
                Some((keys, _)) => keys.scroll(cx),
                None => window
                    .use_keyed_state(
                        SharedString::from(format!("{id}-popover-scroll")),
                        cx,
                        |_, _| ScrollHandle::new(),
                    )
                    .read(cx)
                    .clone(),
            };
            let len = rows.len();
            let list = v_flex()
                .id(SharedString::from(format!("{id}-popover-list")))
                .min_h_0()
                .flex_shrink(1.)
                .overflow_y_scroll()
                .track_scroll(&scroll)
                .gap_1p5()
                .children(rows.into_iter().enumerate().map(|(ix, row)| {
                    let Some((keys, click)) = keys.as_ref() else {
                        return row;
                    };
                    let click = click.clone();
                    div()
                        .id((SharedString::from(format!("{id}-row")), ix))
                        .px_1()
                        .py_0p5()
                        .rounded(px(ui::ISLAND_ROW))
                        .cursor_pointer()
                        .on_hover(keys.hover(ix))
                        .when(cursor == Some(ix), |d| d.bg(ui::surface_hover()))
                        .on_click(cx.listener(move |state: &mut PopoverState, _, window, cx| {
                            state.dismiss(window, cx);
                            click(ix, window, cx);
                        }))
                        .child(row)
                        .into_any_element()
                }));
            let list = match keys {
                Some((keys, click)) => keys.list(list, len, move |ix, state, window, cx| {
                    state.dismiss(window, cx);
                    click(ix, window, cx);
                }),
                None => list,
            };
            ui::island(cx)
                .debug_selector({
                    let id = id.clone();
                    move || format!("{id}-card")
                })
                .w_full()
                .child(ui::popover_in(
                    ElementId::Name(format!("{id}-content-in").into()),
                    v_flex()
                        .max_h(card_max)
                        .p_3()
                        .gap_2()
                        .child(
                            h_flex()
                                .flex_none()
                                .gap_2()
                                .child(Icon::new(icon).small().text_color(
                                    if id == "context-ring" {
                                        ui::muted()
                                    } else {
                                        color
                                    },
                                ))
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(ui::fg())
                                        .child(title.clone()),
                                )
                                .child(div().flex_1())
                                .when(!count.is_empty(), |d| {
                                    d.child(
                                        div()
                                            .debug_selector({
                                                let id = id.clone();
                                                move || format!("{id}-header-count")
                                            })
                                            .text_size(ui::code_rems(12.))
                                            .font_family(ui::mono())
                                            .text_color(ui::muted())
                                            .child(count.clone()),
                                    )
                                })
                                .when(!pills.is_empty(), |d| {
                                    d.child(h_flex().flex_none().gap_1().children(
                                        pills.iter().map(|(text, color)| {
                                            let selector = format!("{id}-pill-{text}");
                                            ui::chip(text.clone(), *color)
                                                .debug_selector(move || selector.clone())
                                        }),
                                    ))
                                })
                                .when_some(action.as_ref(), |d, build| d.child(build(window, cx))),
                        )
                        .child(
                            v_flex()
                                .relative()
                                .min_h_0()
                                .flex_shrink(1.)
                                .max_h(list_height)
                                .child(list)
                                .child(div().absolute().inset_0().child(ui::scrollbar(&scroll))),
                        )
                        .when_some(footer_action.as_ref(), |d, build| {
                            d.child(div().flex_none().child(build(window, cx)))
                        }),
                ))
                .into_any_element()
        })
}

/// A helper as its rows show it: id, name, status, status color, task or
/// model, last step.
pub(super) type HelperRow = (String, String, String, Hsla, Option<String>, Option<String>);

/// `Claude rate limit warning: 51% used (seven_day)` → (51, `seven_day`).
pub(in crate::features::session) fn parse_rate_limit(message: &str) -> Option<(u32, String)> {
    const MARK: &str = "% used (";
    let at = message.find(MARK)?;
    let before = &message[..at];
    let digits = before.len() - before.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    let percent = before[at - digits..].parse().ok()?;
    let rest = &message[at + MARK.len()..];
    let window = &rest[..rest.find(')')?];
    (!window.is_empty()
        && window
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_'))
    .then(|| (percent, window.to_string()))
}

/// `seven_day` → `7d`, `five_hour` → `5h`.
fn limit_label(window: &str) -> String {
    let short = window
        .replace("seven_day", "7d")
        .replace("five_hour", "5h")
        .replace("one_hour", "1h")
        .replace("one_day", "1d");
    short.replace('_', " ")
}

#[cfg(test)]
mod tests {
    use super::{limit_label, parse_rate_limit};

    #[test]
    fn rate_limit_warnings_parse() {
        assert_eq!(
            parse_rate_limit("Claude rate limit warning: 51% used (seven_day)"),
            Some((51, "seven_day".to_string()))
        );
        assert_eq!(parse_rate_limit("Everything is fine"), None);
        assert_eq!(limit_label("seven_day"), "7d");
        assert_eq!(limit_label("five_hour"), "5h");
        assert_eq!(limit_label("seven_day_opus"), "7d opus");
    }
}
