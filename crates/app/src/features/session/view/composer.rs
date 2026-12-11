//! The composer: attachments, text area and its bottom bar.

use std::time::{Duration, Instant};

/// The focus pulse's length.
const PULSE: Duration = Duration::from_millis(460);
/// A typed kiss's flight, the least time between two, and how many fly.
const KISS_LIFE: Duration = Duration::from_millis(900);
const KISS_GAP: Duration = Duration::from_millis(90);
const KISSES_MAX: usize = 10;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{InputToken, Textarea};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Disableable as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::activity::{ChipPopoverOptions, chip_popover};
use super::dialogs::checkbox_box;
use super::session_details::{DetailsText, context_metrics, render_session_details};
use super::{COMPOSER_MAX, FileStrip, NARROW, TINY, file_tile, image_tile, number_badge};
use crate::features::session::attachments::{self, PastedText};
use crate::features::session::submit::{IMAGE_TOKEN_ID, SKILL_TOKEN_ID};
use crate::features::session::{CONTEXT, SessionView, Stop};
use crate::shared::kisses::{HEART, LIPS, noise, paint_sprite};
use crate::shared::language;
use crate::shared::ui;
use gentle_core::input_style::InputStyle;
use gentle_core::transcript::format_tokens;

impl SessionView {
    /// While the agent works a light runs round the composer's action
    /// button (stop, or send while you steer), just outside it, on the live
    /// overlay. Round buttons get a round lap (the orbit's corner radius
    /// clamps to a circle); Bar's framed Stop follows its corners; Prompt's
    /// words get none.
    fn action_ring(&self, style: InputStyle) -> Option<Div> {
        /// How far outside the button the light runs.
        const GAP: f32 = 3.;
        let radius = match style {
            InputStyle::Prompt => return None,
            InputStyle::Bar => rems((6. + GAP) / 16.),
            _ => rems(99.),
        };
        self.busy().then(|| {
            self.live_slots
                .slot("action-ring", move || {
                    ui::orbit(ui::petal(), radius).into_any_element()
                })
                .absolute()
                .top(px(-GAP))
                .left(px(-GAP))
                .right(px(-GAP))
                .bottom(px(-GAP))
        })
    }

    /// Prefer the session feed's window, falling back to the current model.
    pub(super) fn context_window(&self) -> Option<u64> {
        self.usage.context_window.or_else(|| {
            self.models
                .current
                .as_ref()
                .map(|model| model.context_window)
                .filter(|window| *window > 0)
        })
    }

    /// /session opens the same popover as the context ring, with its
    /// conversation statistics section expanded.
    pub(crate) fn open_session_info(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.usage.compacting || (!self.backend.is_ready() && !self.usage.context_visible(false))
        {
            let unavailable = language::text(cx, "session.composer.session_info_unavailable");
            self.note(unavailable, cx);
            return;
        }
        self.set_model_picker(false, window, cx);
        self.live.effort_picker = false;
        self.focus_composer(window, cx);
        self.usage.context_details_open = true;
        self.usage.session_details_expanded = true;
        self.refresh_stats(cx);
        cx.notify();
    }

    fn render_context_control(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let compacting = self.usage.compacting;
        let auto = self.usage.auto_compaction;
        let ready = self.backend.is_ready();
        let prefix = if self.usage.context_estimated {
            "~"
        } else {
            ""
        };
        let used = match self.usage.context_percent {
            Some(p) => format!("{prefix}{p:.0}%"),
            None => "–".into(),
        };
        let label = if compacting {
            language::text(cx, "session.composer.compacting")
        } else {
            used.clone()
        };
        let ring_rows = [
            (
                "used-tokens",
                language::text(cx, "session.details.used_tokens"),
                self.usage
                    .context_tokens
                    .map(|tokens| format!("{prefix}{}", format_tokens(tokens))),
            ),
            (
                "context-window",
                language::text(cx, "session.details.context_window"),
                self.context_window().map(format_tokens),
            ),
            (
                "usage",
                language::text(cx, "session.details.usage"),
                self.usage
                    .context_percent
                    .map(|p| format!("{prefix}{p:.0}%")),
            ),
        ];
        let percent = self.usage.context_percent.unwrap_or(0.);
        let color = if percent >= 90. {
            ui::danger()
        } else if percent >= 70. {
            ui::warning()
        } else {
            ui::success()
        };
        let expanded = self.usage.session_details_expanded;
        let stats = if expanded {
            self.usage.session_stats.clone()
        } else {
            None
        };
        let stats_failed = self.usage.session_stats_failed;
        // The popover's body is drawn again on every frame, so its text is
        // read here, while the context is still in hand.
        let details = expanded.then(|| {
            let mut names: Vec<(&'static str, String)> = Vec::new();
            for &(key, _) in stats.iter().flatten() {
                names.push((key, language::text(cx, key)));
            }
            let texts = DetailsText {
                conversation: language::text(cx, "session.details.conversation"),
                project: language::text(cx, "session.details.project"),
                backend: language::text(cx, "session.details.backend"),
                model: language::text(cx, "session.details.model"),
                reasoning_effort: language::text(cx, "session.details.reasoning_effort"),
                copy: language::text(cx, "session.details.copy"),
                unavailable: language::text(cx, "session.details.unavailable"),
                none_reported: language::text(cx, "session.details.none_reported"),
                loading: language::text(cx, "session.details.loading"),
                totals: language::text(cx, "session.details.session_totals"),
                token_breakdown: language::text(cx, "session.details.token_breakdown"),
                message_breakdown: language::text(cx, "session.details.message_breakdown"),
                names,
            };
            let mut rows = vec![
                (texts.conversation.clone(), self.title()),
                (texts.project.clone(), self.cwd().display().to_string()),
                (
                    texts.backend.clone(),
                    self.credential_backend()
                        .label_text(&|key| language::text(cx, key)),
                ),
            ];
            if let Some(model) = &self.models.current {
                rows.push((
                    texts.model.clone(),
                    format!("{} / {}", model.provider, model.name),
                ));
                if model.reasoning {
                    rows.push((texts.reasoning_effort.clone(), self.models.thinking.clone()));
                }
            }
            (texts, rows)
        });
        let weak = cx.entity().downgrade();
        let options = ChipPopoverOptions::new("context-ring", IconName::Gauge, color, label)
            .title(language::text(cx, "session.composer.context_title"))
            .ring(
                percent as f32,
                cx.entity(),
                self.usage.context_details_open,
                self.usage.context_ring_hovered,
                compacting,
                cx,
            );
        let advice = if percent >= 90. {
            language::text(cx, "session.composer.advice_full")
        } else if percent >= 70. {
            language::text(cx, "session.composer.advice_high")
        } else {
            language::text(cx, "session.composer.advice_hint")
        };
        let instruction = language::text(cx, "session.composer.advice_instruction");
        let compact_now = if compacting {
            language::text(cx, "session.composer.compacting_button")
        } else {
            language::text(cx, "session.composer.compact_now")
        };
        let auto_compact = language::text(cx, "session.composer.auto_compact");
        let session_info = language::text(cx, "session.composer.session_info");
        chip_popover(options, move || {
            let compact = weak.clone();
            let toggle = weak.clone();
            let advice = advice.clone();
            let instruction = instruction.clone();
            let compact_now = compact_now.clone();
            let auto_compact = auto_compact.clone();
            let session_info = session_info.clone();
            let advice_selector = advice.clone();
            let instruction_selector = instruction.clone();
            let mut rows = Vec::new();
            rows.push(context_metrics(&ring_rows, color).into_any_element());
            rows.push(
                div()
                    .debug_selector(|| "context-ring-progress".into())
                    .w_full()
                    .h(px(5.))
                    .rounded_full()
                    .overflow_hidden()
                    .bg(ui::border_strong())
                    .when(percent > 0. && percent.is_finite(), |track| {
                        let tone = if percent >= 90. {
                            "context-progress-danger"
                        } else if percent >= 70. {
                            "context-progress-warning"
                        } else {
                            "context-progress-success"
                        };
                        track.child(
                            div()
                                .debug_selector(move || tone.into())
                                .h_full()
                                .w(relative(percent.clamp(0., 100.) as f32 / 100.))
                                .rounded_full()
                                .bg(color)
                                .child(
                                    div()
                                        .debug_selector(|| "context-progress-fill".into())
                                        .size_full(),
                                ),
                        )
                    })
                    .into_any_element(),
            );
            rows.push(
                v_flex()
                    .text_size(rems(12. / 16.))
                    .text_color(ui::muted())
                    .whitespace_normal()
                    .child(
                        div()
                            .debug_selector(move || advice_selector.clone())
                            .child(advice),
                    )
                    .child(
                        div()
                            .debug_selector(move || instruction_selector.clone())
                            .child(instruction),
                    )
                    .into_any_element(),
            );
            rows.extend(vec![
                h_flex()
                    .id("context-compact-control")
                    .debug_selector(|| "context-compact-control".into())
                    .pt_1()
                    .child(
                        Button::new("context-compact")
                            .small()
                            .primary()
                            .cursor(CursorStyle::Arrow)
                            .icon(Icon::new(IconName::ChevronsDownUp))
                            .label(compact_now)
                            .loading(compacting)
                            .disabled(compacting || !ready)
                            .on_click(move |_, _, cx| {
                                let _ = compact.update(cx, |this, cx| this.compact(None, cx));
                            }),
                    )
                    .into_any_element(),
                h_flex()
                    .id("context-auto-compaction")
                    .debug_selector(|| "context-auto-compaction".into())
                    .gap_2()
                    .pt_1()
                    .cursor(CursorStyle::Arrow)
                    .text_size(rems(12. / 16.))
                    .text_color(ui::fg())
                    .when(auto.is_none() || !ready, |d| d.opacity(0.5))
                    .child(checkbox_box(auto.unwrap_or(false)))
                    .child(auto_compact)
                    .when_some(auto.filter(|_| ready), |d, enabled| {
                        d.on_click(move |_, _, cx| {
                            let _ = toggle
                                .update(cx, |this, cx| this.set_auto_compaction(!enabled, cx));
                        })
                    })
                    .into_any_element(),
            ]);
            let toggle_details = weak.clone();
            rows.push(
                Button::new("context-session-details-toggle")
                    .debug_selector(|| "context-session-details-toggle".into())
                    .ghost()
                    .small()
                    .icon(Icon::new(if expanded {
                        IconName::ChevronDown
                    } else {
                        IconName::ChevronRight
                    }))
                    .label(session_info)
                    .on_click(move |_, _, cx| {
                        let _ = toggle_details.update(cx, |this, cx| {
                            this.usage.session_details_expanded = !expanded;
                            if !expanded {
                                this.refresh_stats(cx);
                            }
                            cx.notify();
                        });
                    })
                    .into_any_element(),
            );
            if let Some((texts, details)) = &details {
                rows.push(render_session_details(
                    details,
                    stats.as_deref(),
                    stats_failed,
                    texts,
                ));
            }
            rows
        })
    }

    /// The strip's tiles: numbered image thumbnails, then the files in the
    /// same tile, each with its ×.
    fn render_attachments(&self, cx: &mut Context<Self>) -> Option<Div> {
        if self.attachments.is_empty() && self.files.is_empty() && self.pasted.is_empty() {
            return None;
        }
        let images: Vec<_> = self
            .attachments
            .iter()
            .enumerate()
            .map(|(ix, attachment)| {
                image_tile(
                    Some(attachment.image.clone()),
                    rems(64. / 16.),
                    rems(64. / 16.),
                )
                .debug_selector(move || format!("composer-image-{ix}"))
                .child(number_badge(ix + 1))
                .child(
                    remove_button(
                        ("attachment-remove", ix),
                        cx.listener(move |this, _, window, cx| {
                            this.remove_attachment(ix, window, cx)
                        }),
                    )
                    .debug_selector(move || format!("attachment-remove-{ix}")),
                )
            })
            .collect();
        let files = self.files.iter().enumerate().map(|(ix, file)| {
            let tip: SharedString = format!(
                "{} ({})",
                file.path.display(),
                attachments::human_size(file.bytes)
            )
            .into();
            file_tile(("file-tile", ix), &file.name, tip, FileStrip::Composer)
                .debug_selector(move || format!("composer-file-{ix}"))
                .child(
                    remove_button(
                        ("file-remove", ix),
                        cx.listener(move |this, _, _, cx| this.remove_file(ix, cx)),
                    )
                    .debug_selector(move || format!("file-remove-{ix}")),
                )
        });
        let pastes = self.pasted.iter().enumerate().map(|(ix, paste)| {
            let unit = if paste.lines == 1 {
                language::text(cx, "session.composer.pasted_lines.one")
            } else {
                language::text(cx, "session.composer.pasted_lines.other")
            };
            pasted_card(ix + 1, paste, &unit).child(remove_button(
                ("pasted-remove", ix),
                cx.listener(move |this, _, window, cx| this.remove_pasted(ix, window, cx)),
            ))
        });
        Some(
            h_flex()
                .w_full()
                .flex_wrap()
                .gap_2()
                .children(images)
                .children(files)
                .children(pastes),
        )
    }

    /// The text field; a click anywhere in it focuses the text area.
    fn render_text_field(&self, ready: bool, cx: &mut Context<Self>) -> Div {
        let weak = cx.entity().downgrade();
        div()
            .min_w_0()
            .text_size(rems(14. / 16.))
            .cursor_text()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.composer
                        .update(cx, |state, cx| state.focus(window, cx));
                }),
            )
            .child(
                Textarea::new(&self.composer)
                    .appearance(false)
                    .disabled(!ready)
                    // A pasted text's or an image's `#N` chip, or — in the
                    // theme's own accent — the `/skill:name` the prompt
                    // invokes.
                    .token(|token, _, _| {
                        let (tint, icon) = match token.token().id().as_ref() {
                            SKILL_TOKEN_ID => (ui::accent(), IconName::Zap),
                            IMAGE_TOKEN_ID => (ui::info(), IconName::Image),
                            _ => (ui::info(), IconName::FileText),
                        };
                        let chip = InputToken::new(token).icon(icon).text_color(tint);
                        if token.is_selected() {
                            chip
                        } else {
                            chip.bg(tint.opacity(0.12)).border_color(tint.opacity(0.22))
                        }
                    })
                    .on_paste(move |item, window, cx| {
                        weak.update(cx, |this, cx| this.paste_clipboard(item, window, cx))
                            .unwrap_or(false)
                    }),
            )
    }

    /// The text grew (you typed): blow a small kiss from the caret. At most
    /// one every `KISS_GAP` and `KISSES_MAX` alive, so it stays a sprinkle.
    /// None when Configuration turned them off, or with reduced motion.
    pub(in crate::features::session) fn blow_kiss(&mut self, cx: &mut Context<Self>) {
        let len = self.composer.read(cx).value().len();
        let typed = len > self.composer_len;
        self.composer_len = len;
        if !typed || !crate::shared::kisses::typing(cx).plays(cx.reduce_motion()) {
            return;
        }
        self.kisses.retain(|(at, _, _)| at.elapsed() < KISS_LIFE);
        let recent = self
            .kisses
            .last()
            .is_some_and(|(at, _, _)| at.elapsed() < KISS_GAP);
        if recent || self.kisses.len() >= KISSES_MAX {
            return;
        }
        let Some(caret) = self.composer.read(cx).prepaint_caret_geometry() else {
            return;
        };
        let bounds = caret.cursor_bounds();
        let at = point(bounds.origin.x, bounds.origin.y);
        self.kisses.push((Instant::now(), at, self.kisses_blown));
        self.kisses_blown += 1;
    }

    /// Drop the kisses that landed and end a finished focus pulse; whether
    /// the pulse still plays (the view then asks for the next frame; the
    /// kisses ask for the live layer's).
    pub(super) fn composer_animating(&mut self) -> bool {
        self.kisses.retain(|(at, _, _)| at.elapsed() < KISS_LIFE);
        if self.composer_pulse.is_some_and(|at| at.elapsed() >= PULSE) {
            self.composer_pulse = None;
        }
        self.composer_pulse.is_some()
    }

    /// The kisses in the air: each rises from where it was blown, swaying,
    /// pops in small, and fades. Every fourth one is a heart. Painted in
    /// window coordinates, over the composer, on the live layer: while one
    /// flies it asks for the layer's next frame, and the conversation is
    /// reused from its cache.
    fn render_kisses(&self) -> Option<Div> {
        if self.kisses.is_empty() {
            return None;
        }
        let kisses = self.kisses.clone();
        let build = move || {
            let kisses = kisses.clone();
            canvas(
                |_, _, _| {},
                move |_, _, window, _| {
                    let mut flying = false;
                    for (born, from, i) in &kisses {
                        let age = born.elapsed().as_secs_f32() / KISS_LIFE.as_secs_f32();
                        if age >= 1. {
                            continue;
                        }
                        flying = true;
                        let i = *i;
                        let travel = 1. - (1. - age).powi(3);
                        let rise = 26. + 18. * noise(i, 2);
                        let drift = (noise(i, 1) * 2. - 1.) * 12.;
                        let sway = (age * 9. + i as f32).sin() * 4.;
                        let at = point(
                            from.x + px(drift * travel + sway),
                            from.y - px(rise * travel),
                        );
                        let grow = ui::spring((age * 3.).min(1.));
                        let dot = (1.1 + 0.4 * noise(i, 3)) * (0.5 + 0.5 * grow);
                        let alpha = if age > 0.55 { (1. - age) / 0.45 } else { 1. };
                        let heart = i % 4 == 3;
                        let (body, line) = if heart {
                            (ui::petal(), ui::petal())
                        } else {
                            (
                                hsla(340. / 360., 0.85, 0.62, 1.),
                                hsla(340. / 360., 0.70, 0.30, 1.),
                            )
                        };
                        paint_sprite(
                            window,
                            if heart { &HEART } else { &LIPS },
                            at,
                            dot,
                            body.opacity(alpha),
                            line.opacity(alpha),
                        );
                    }
                    // Only the layer's copy paints: the slot's is invisible.
                    if flying {
                        ui::request_animation_frame(window);
                    }
                },
            )
            .absolute()
            .size_0()
            .into_any_element()
        };
        Some(self.live_slots.slot("kisses", build).absolute().size_0())
    }

    /// Play the focus pulse (none with reduced motion): frames are asked
    /// for until it's over ([`Self::composer_animating`]). Timed from
    /// `composer_pulse` rather than `with_animation`, whose progress is
    /// lost when the session view is reused from cache, which would replay
    /// the pulse on every later redraw.
    pub(in crate::features::session) fn start_composer_pulse(&mut self, cx: &mut Context<Self>) {
        if !cx.reduce_motion() {
            self.composer_pulse = Some(Instant::now());
        }
    }

    /// The composer's box (background, border, shadow), drawn as a layer
    /// behind its content. During the focus pulse it swells outward on
    /// every side and settles back along one smooth arc. Only this layer
    /// moves (it's absolute), so the text, the buttons and everything
    /// around stay put, and nothing stays bigger.
    fn composer_shell(&self) -> Div {
        /// How far the pulse reaches past the box, on every side.
        const REACH: f32 = 6.;
        let t = self
            .composer_pulse
            .map(|at| (at.elapsed().as_secs_f32() / PULSE.as_secs_f32()).min(1.))
            .unwrap_or(1.);
        let out = px(-REACH * (std::f32::consts::PI * ease_in_out(t)).sin());
        div()
            .absolute()
            .top(out)
            .bottom(out)
            .left(out)
            .right(out)
            .rounded_2xl()
            .border_1()
            .border_color(if self.composer_focused {
                ui::petal().opacity(0.45)
            } else {
                ui::border()
            })
            .bg(ui::surface())
            .shadow_lg()
    }

    /// The composer in the chosen input style, and for Prompt the status
    /// strip the pane draws along its bottom edge, edge to edge.
    pub(super) fn render_composer(
        &self,
        rem_size: Pixels,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (AnyElement, Option<AnyElement>) {
        let empty = self.composer.read(cx).value().trim().is_empty()
            && self.attachments.is_empty()
            && self.files.is_empty();
        let busy = self.busy();
        let ready = self.backend.is_ready();
        let style = crate::features::session::input_style::style(cx);
        let stop_now = self.stoppable() && empty;
        let send_tip: SharedString = if busy {
            language::text(cx, "session.composer.steer").into()
        } else {
            language::text(cx, "session.composer.send").into()
        };

        let action_button = match style {
            InputStyle::Bar => self.bar_action(stop_now, empty || !ready, send_tip, cx),
            InputStyle::Prompt => self.console_action(stop_now, empty || !ready, send_tip, cx),
            InputStyle::Soft => self.soft_action(stop_now, empty || !ready, send_tip, cx),
            _ if stop_now => Button::new("stop")
                .small()
                .danger()
                .rounded(px(999.))
                .child(div().size(rems(9. / 16.)).rounded_sm().bg(ui::well()))
                .tooltip(stop_tip(cx))
                .on_click(cx.listener(|this, _, _, cx| this.stop(cx)))
                .into_any_element(),
            _ => Button::new("send")
                .small()
                .primary()
                .rounded(px(999.))
                .icon(Icon::new(IconName::ArrowUp))
                .tooltip(send_tip)
                .disabled(empty || !ready)
                .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx)))
                .into_any_element(),
        };

        let width = self.pane_width.get();
        let narrow = width < f32::from(rems(NARROW / 16.).to_pixels(rem_size));
        // The activity line folds every extension status (and the legacy
        // limit chips) into one chip below `TINY`.
        let collapse = width < f32::from(rems(TINY / 16.).to_pixels(rem_size));
        // When the legacy limit chips are on the activity line, the plan
        // chip has nothing to add: one number, never the same percent twice.
        let legacy_chips_shown = !collapse && !self.extension.rate_limits.is_empty();
        let attach = Button::new("attach")
            .ghost()
            .xsmall()
            .text_color(ui::muted())
            // Soft opens with a +, as its round controls do.
            .icon(Icon::new(if style == InputStyle::Soft {
                IconName::Plus
            } else {
                IconName::Paperclip
            }))
            .tooltip(language::text(cx, "session.composer.attach_tooltip"))
            .disabled(!ready)
            .on_click(cx.listener(|this, _, window, cx| this.pick_attachments(window, cx)));
        // The model, effort and plan chips every style keeps together.
        let controls = h_flex()
            .min_w_0()
            .flex_shrink(1.)
            .gap_1p5()
            .items_center()
            .child(
                div()
                    .min_w_0()
                    .flex_shrink(1.)
                    .overflow_hidden()
                    .child(self.render_model_picker(narrow, cx)),
            )
            .when(
                self.models.current.as_ref().is_some_and(|m| m.reasoning),
                |this| this.child(self.render_effort_picker(collapse, cx)),
            )
            .when(
                crate::features::session::todo_style::style(cx)
                    == gentle_core::todo_view::TodoStyle::Chip,
                |this| this.children(self.render_todo_chip(collapse, cx)),
            )
            // The plan-limits chip keeps its width; the model picker before
            // it is the one that shrinks in a narrow pane, where the chip
            // drops its "+N more providers".
            .when_some(
                self.render_plan_limits_chip(legacy_chips_shown, narrow, cx),
                |this, chip| this.child(div().flex_shrink_0().child(chip)),
            );

        // What the session spent, quiet beside the send; a narrow pane
        // leaves it out.
        let usage = (!narrow)
            .then(|| self.render_usage_chip(cx))
            .flatten()
            .map(|chip| {
                div()
                    .debug_selector(|| "context-usage-chip".into())
                    .flex_shrink_0()
                    .child(chip)
            });
        let ring = (self.usage.context_visible(ready)
            || (ready && self.usage.context_details_open))
            .then(|| {
                div()
                    .id("context-ring")
                    .debug_selector(|| "context-ring".into())
                    .relative()
                    .flex_shrink_0()
                    .child(self.render_context_control(cx))
                    .when(self.usage.compacting, |ring| {
                        ring.child(
                            self.live_slots
                                .slot("context-compaction-orbit", || {
                                    ui::paused_orbit(ui::info(), rems(99.)).into_any_element()
                                })
                                .debug_selector(|| "context-compaction-orbit".into())
                                .absolute()
                                .top(px(-2.))
                                .left(px(-2.))
                                .right(px(-2.))
                                .bottom(px(-2.)),
                        )
                    })
            });
        let action = div()
            .relative()
            .flex_shrink_0()
            .child(action_button)
            .children(self.action_ring(style));
        let spacer = || div().flex_1().min_w_0();
        let row = || h_flex().w_full().min_w_0().gap_1p5().items_center();
        // The line or frame a focused composer lights up.
        let edge = |rest: Hsla| {
            if self.composer_focused {
                ui::petal().opacity(0.45)
            } else {
                rest
            }
        };
        let attachments = self.render_attachments(cx);
        let text = self.render_text_field(ready, cx);
        let pad = |d: Div| if narrow { d.px_3() } else { d.px_4() };

        let mut strip = None;
        let composer = match style {
            // A floating card, its controls inside.
            InputStyle::Card => v_flex().w_full().min_w_0().gap_1p5().child(
                div()
                    .relative()
                    .w_full()
                    .min_w_0()
                    .child(self.composer_shell())
                    .child(
                        pad(v_flex())
                            .relative()
                            .w_full()
                            .min_w_0()
                            .overflow_hidden()
                            .gap_2()
                            .pt_4()
                            .pb_2p5()
                            .children(attachments)
                            .child(text)
                            .child(
                                row()
                                    .child(attach)
                                    .child(controls)
                                    .child(spacer())
                                    .children(ring)
                                    .children(usage)
                                    .child(action),
                            ),
                    ),
            ),
            // Spine: the pane's dock draws the strip and its hairline (see
            // `Render for SessionView`); here the plain text, then one row:
            // flat model and effort chips, a divider, attach, and a
            // keycap send or a Stop · esc button at the end.
            InputStyle::Bar => v_flex()
                .w_full()
                .min_w_0()
                .gap_2()
                .children(attachments)
                .child(div().px_1().min_h(rems(28. / 16.)).child(text))
                .child(
                    row()
                        .gap_1()
                        .child(controls)
                        .child(
                            div()
                                .flex_none()
                                .w(px(1.))
                                .h(rems(14. / 16.))
                                .mx_1()
                                .bg(ui::border()),
                        )
                        .child(attach)
                        .child(spacer())
                        .children(ring)
                        .children(usage)
                        .child(action),
                ),
            // Console: a framed `❯` line in the code font; the model,
            // spend and keys move to a status strip along the pane's
            // bottom edge, as a terminal's status line.
            InputStyle::Prompt => {
                let segment = |d: Div| {
                    d.h_full()
                        .flex()
                        .items_center()
                        .flex_none()
                        .px_2p5()
                        .border_r_1()
                        .border_color(ui::border())
                };
                strip = Some(
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .h(rems(26. / 16.))
                        .flex_none()
                        .border_t_1()
                        .border_color(ui::border())
                        .bg(ui::well())
                        // Its bottom corners follow the pane's.
                        .rounded_b_xl()
                        .font_family(ui::mono())
                        .text_size(ui::code_rems(12.))
                        .text_color(ui::faint())
                        .overflow_hidden()
                        .child(
                            segment(div())
                                .rounded_bl_xl()
                                .bg(ui::accent().opacity(0.16))
                                .text_color(ui::accent())
                                .child("❀"),
                        )
                        .child(segment(div()).min_w_0().flex_shrink(1.).child(controls))
                        .child(segment(div()).px_1().child(attach))
                        .child(spacer())
                        .children(ring)
                        .children(usage.map(|usage| {
                            segment(div()).px_1().border_r_0().border_l_1().child(usage)
                        }))
                        .child(segment(div()).border_r_0().border_l_1().child(action))
                        .into_any_element(),
                );
                h_flex()
                    .w_full()
                    .min_w_0()
                    .items_start()
                    .pl_3()
                    .pr_1()
                    .py(rems(2. / 16.))
                    .relative()
                    .rounded_md()
                    .border_1()
                    .border_color(edge(ui::border_strong()))
                    .bg(ui::well())
                    .font_family(ui::mono())
                    // On the text's first line: the text area's own top
                    // padding, then a line as tall as its lines.
                    .child(
                        div()
                            .flex_none()
                            .pt(TEXT_PAD)
                            .text_size(rems(14. / 16.))
                            .line_height(relative(TEXT_LINE))
                            .text_color(ui::accent())
                            .child("❯"),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_2()
                            .children(attachments)
                            .child(text),
                    )
            }
            // One rounded pill: attach, text and send on a line; the
            // model and spend in a quiet row below.
            InputStyle::Pill => v_flex()
                .w_full()
                .min_w_0()
                .gap_1p5()
                .child(
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .items_end()
                        .gap_1()
                        .px_1p5()
                        .relative()
                        .rounded(rems(22. / 16.))
                        .border_1()
                        .border_color(edge(ui::border()))
                        .bg(ui::surface())
                        // Attach and send sit centered on the last line of
                        // text: each in a box as tall as one line with the
                        // text area's padding.
                        .child(on_text_line(attach))
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap_2()
                                .children(attachments.map(|a| div().pt_2().child(a)))
                                .child(text),
                        )
                        .child(on_text_line(action)),
                )
                .child(
                    row()
                        .px_2()
                        .child(controls)
                        .child(spacer())
                        .children(ring)
                        .children(usage),
                ),
            // Soft (after Devin's): a rounded box, the text on top and a
            // row of quiet round controls under it, the spend, the model
            // and a filled send at its end.
            InputStyle::Soft => v_flex().w_full().min_w_0().gap_1p5().child(
                v_flex()
                    .w_full()
                    .min_w_0()
                    .px_2()
                    .pt_1p5()
                    .pb_2()
                    .gap_1()
                    .relative()
                    .rounded(rems(20. / 16.))
                    .border_1()
                    .border_color(edge(ui::border()))
                    .bg(ui::surface())
                    .children(attachments.map(|a| div().px_2p5().pt_2().child(a)))
                    .child(div().min_h(rems(56. / 16.)).child(text))
                    .child(
                        row()
                            .px_0p5()
                            .child(attach)
                            .child(spacer())
                            .children(ring)
                            .children(usage)
                            .child(controls)
                            .child(action),
                    ),
            ),
        };

        let main = v_flex()
            .w_full()
            .min_w_0()
            .when(!self.extension.dialogs.is_empty(), |d| d.min_h_0())
            .when_some(super::super::chat_width::cap(COMPOSER_MAX, cx), |d, max| {
                d.max_w(max)
            })
            .gap_1p5()
            .children(self.render_history_picker(cx))
            .children(self.render_slash_menu(cx))
            .children(self.render_dialog(cx))
            .children(self.render_review_confirm(cx))
            .child(self.render_activity(rem_size, window, cx))
            // Drawer: the task list rises from behind the input box, so the
            // sheet goes first and the box paints over its tucked-in edge.
            .child(
                div()
                    .debug_selector(|| "composer-box".into())
                    .relative()
                    .w_full()
                    .min_w_0()
                    .when(
                        crate::features::session::todo_style::style(cx)
                            == gentle_core::todo_view::TodoStyle::Drawer,
                        |d| d.children(self.render_todo_drawer(cx)),
                    )
                    .child(composer),
            )
            .children(self.render_kisses());
        (main.into_any_element(), strip)
    }

    /// Spine's keys: Stop as a framed button that names its key, send as a
    /// small ↵ keycap.
    fn bar_action(
        &self,
        stop: bool,
        blocked: bool,
        send_tip: SharedString,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if stop {
            let stop_word = language::text(cx, "session.composer.stop");
            return h_flex()
                .id("stop")
                .h(rems(28. / 16.))
                .px_2p5()
                .gap_1p5()
                .rounded_md()
                .bg(ui::surface())
                .border_1()
                .border_color(ui::border_strong())
                .cursor_pointer()
                .hover(|s| s.bg(ui::surface_hover()))
                .tooltip(move |window, cx| {
                    let keys = ui::action_keys(&Stop, Some(CONTEXT), cx);
                    let keys = keys.map_or("esc esc".into(), |keys| format!("esc esc · {keys}"));
                    let stop = language::text(cx, "session.composer.stop");
                    Tooltip::new(format!("{stop} ({keys})")).build(window, cx)
                })
                .on_click(cx.listener(|this, _, _, cx| this.stop(cx)))
                .child(div().size(rems(8. / 16.)).rounded_sm().bg(ui::fg()))
                .child(
                    div()
                        .text_size(rems(12. / 16.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(ui::fg())
                        .child(stop_word),
                )
                .child(
                    div()
                        .font_family(ui::mono())
                        .text_size(ui::code_rems(11.))
                        .text_color(ui::faint())
                        .child("esc"),
                )
                .into_any_element();
        }
        h_flex()
            .id("send")
            .h(rems(26. / 16.))
            .min_w(rems(30. / 16.))
            .px_2()
            .justify_center()
            .rounded_md()
            .bg(ui::surface())
            .border_1()
            .border_color(ui::border_strong())
            .text_size(rems(12. / 16.))
            .tooltip(move |window, cx| Tooltip::new(send_tip.clone()).build(window, cx))
            .map(|d| {
                if blocked {
                    d.text_color(ui::faint())
                } else {
                    d.text_color(ui::muted())
                        .cursor_pointer()
                        .hover(|s| s.bg(ui::surface_hover()).text_color(ui::fg()))
                        .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx)))
                }
            })
            .child("↵")
            .into_any_element()
    }

    /// Console's keys, as a terminal's status line names them: `esc stop`
    /// while the agent runs, else `↵ send`.
    fn console_action(
        &self,
        stop: bool,
        blocked: bool,
        send_tip: SharedString,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (key, word) = if stop {
            ("esc", language::text(cx, "session.composer.stop"))
        } else {
            ("↵", language::text(cx, "session.composer.send"))
        };
        let stop_agent = language::text(cx, "session.composer.stop_agent");
        h_flex()
            .id(if stop { "stop" } else { "send" })
            .gap_1()
            .child(div().text_color(ui::muted()).child(key))
            .child(word)
            .map(|d| {
                if stop {
                    d.cursor_pointer()
                        .hover(|s| s.text_color(ui::danger()))
                        .tooltip(move |window, cx| {
                            Tooltip::new(stop_agent.clone()).build(window, cx)
                        })
                        .on_click(cx.listener(|this, _, _, cx| this.stop(cx)))
                } else if blocked {
                    d.opacity(0.6)
                } else {
                    d.cursor_pointer()
                        .hover(|s| s.text_color(ui::fg()))
                        .tooltip(move |window, cx| Tooltip::new(send_tip.clone()).build(window, cx))
                        .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx)))
                }
            })
            .into_any_element()
    }

    /// Soft's send: a filled round button in the text color (the page
    /// color for its arrow), dimmed until there's something to send; a
    /// square while the agent runs stops it.
    fn soft_action(
        &self,
        stop: bool,
        blocked: bool,
        send_tip: SharedString,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let button = h_flex()
            .id(if stop { "stop" } else { "send" })
            .size(rems(28. / 16.))
            .flex_none()
            .justify_center()
            .rounded_full()
            .bg(ui::fg());
        if stop {
            return button
                .cursor_pointer()
                .hover(|s| s.opacity(0.85))
                .tooltip(move |window, cx| Tooltip::new(stop_tip(cx)).build(window, cx))
                .on_click(cx.listener(|this, _, _, cx| this.stop(cx)))
                .child(div().size(rems(9. / 16.)).rounded_sm().bg(ui::screen_bg()))
                .into_any_element();
        }
        button
            .tooltip(move |window, cx| Tooltip::new(send_tip.clone()).build(window, cx))
            .map(|d| {
                if blocked {
                    d.opacity(0.3)
                } else {
                    d.cursor_pointer()
                        .hover(|s| s.opacity(0.85))
                        .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx)))
                }
            })
            .child(
                Icon::new(IconName::ArrowUp)
                    .small()
                    .text_color(ui::screen_bg()),
            )
            .into_any_element()
    }
}

/// The composer text area's own padding above and below its text
/// (gpui-component's multi-line padding at the default size).
const TEXT_PAD: Pixels = px(8.);
/// The text area's line height, relative to its 14 px text.
const TEXT_LINE: f32 = 1.5;

/// `element` centered on one line of the composer's text, padding
/// included: beside a text area it lines up with its line.
fn on_text_line(element: impl IntoElement) -> Div {
    div().flex_none().py(TEXT_PAD).child(
        div()
            .h(rems(14. * TEXT_LINE / 16.))
            .flex()
            .items_center()
            .child(element),
    )
}

/// The × in an attachment's top-right corner.
fn remove_button(
    id: impl Into<ElementId>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    h_flex()
        .id(id)
        .absolute()
        .top(rems(3. / 16.))
        .right(rems(3. / 16.))
        .size(rems(18. / 16.))
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(ui::well())
        .cursor_pointer()
        .hover(|s| s.bg(ui::danger()))
        .tooltip(|window, cx| {
            Tooltip::new(language::text(cx, "session.composer.remove")).build(window, cx)
        })
        .on_click(on_click)
        .child(Icon::new(IconName::X).xsmall().text_color(ui::fg()))
}

/// Pasted text `n` waiting to be sent: a page with its first lines in tiny
/// type, then `#N` and how many lines it has, in the `unit` the interface
/// language counts lines in.
fn pasted_card(n: usize, paste: &PastedText, unit: &str) -> Div {
    let lines = format!("+{} {unit}", paste.lines);
    h_flex()
        .relative()
        .flex_shrink_0()
        .h(rems(64. / 16.))
        .pl(rems(7. / 16.))
        .pr(rems(30. / 16.))
        .gap_2p5()
        .rounded_lg()
        .border_1()
        .border_color(ui::border_strong())
        .bg(ui::surface())
        .child(
            div()
                .flex_shrink_0()
                .w(rems(38. / 16.))
                .h(rems(48. / 16.))
                .p(rems(4. / 16.))
                .rounded_md()
                .overflow_hidden()
                .border_1()
                .border_color(ui::border())
                .bg(ui::well())
                .font_family(ui::mono())
                .text_size(ui::code_rems(5.))
                .line_height(ui::code_rems(6.))
                .text_color(ui::faint())
                .whitespace_nowrap()
                .child(paste.preview.clone()),
        )
        .child(
            v_flex()
                .gap_0p5()
                .child(
                    h_flex()
                        .gap_1()
                        .child(
                            Icon::new(IconName::FileText)
                                .xsmall()
                                .text_color(ui::muted()),
                        )
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(ui::fg())
                                .child(format!("#{n}")),
                        ),
                )
                .child(
                    div()
                        .text_size(rems(11. / 16.))
                        .text_color(ui::muted())
                        .child(lines),
                ),
        )
}

/// The Stop button's tooltip, with the keys bound to Stop right now.
fn stop_tip(cx: &App) -> SharedString {
    let stop = language::text(cx, "session.composer.stop");
    ui::with_action_keys(&stop, &Stop, Some(CONTEXT), cx)
}
