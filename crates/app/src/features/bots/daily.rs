//! A bot's scheduled work in its sheet: what it does, when it runs (a time
//! and weekdays on the machine's clock, where its server takes them), the
//! plain sentence of when that is, Save and Turn off. Its server keeps the
//! rule and runs it.

use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::*;
use pi_rpc::remote::relay::{BotDailyActivation, MachineClock, minute_of_day};

use super::settings::BotSheet;
use crate::features::remote;
use crate::shared::{button::ActionButton, language, ui};

/// Weekdays as the server numbers them (0 is Sunday), shown Monday first.
pub(super) const WEEK: [u8; 7] = [1, 2, 3, 4, 5, 6, 0];

const DAY_NAMES: [&str; 7] = [
    "bots.daily.day.0",
    "bots.daily.day.1",
    "bots.daily.day.2",
    "bots.daily.day.3",
    "bots.daily.day.4",
    "bots.daily.day.5",
    "bots.daily.day.6",
];

/// The time and weekdays being chosen, and the rule they were filled from.
pub(super) struct Schedule {
    from: Option<BotDailyActivation>,
    pub(super) time: Entity<InputState>,
    /// Indexed by weekday, 0 being Sunday.
    days: [bool; 7],
    _subscription: Subscription,
}

/// `days` in words: every day, or Monday-first names with runs of three or
/// more as ranges ("Mon–Fri", "Mon, Wed").
fn days_text(days: Option<&[u8]>, every: String, name: impl Fn(u8) -> String) -> String {
    let Some(days) = days.filter(|days| days.len() < 7) else {
        return every;
    };
    let mut runs: Vec<Vec<u8>> = Vec::new();
    for (at, day) in WEEK.iter().enumerate().filter(|(_, d)| days.contains(d)) {
        match runs.last_mut() {
            Some(run) if WEEK.get(at.wrapping_sub(1)) == run.last() => run.push(*day),
            _ => runs.push(vec![*day]),
        }
    }
    runs.iter()
        .flat_map(|run| match run.as_slice() {
            [first, .., last] if run.len() >= 3 => {
                vec![format!("{}–{}", name(*first), name(*last))]
            }
            run => run.iter().map(|day| name(*day)).collect(),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn offset_text(minutes: i32) -> String {
    let sign = if minutes < 0 { '-' } else { '+' };
    let minutes = minutes.unsigned_abs();
    format!("{sign}{:02}:{:02}", minutes / 60, minutes % 60)
}

impl BotSheet {
    /// Read the rule (`set` is `None`), save `Some(rule)` (its work key is
    /// the one read) or turn it off.
    pub(super) fn request(
        &mut self,
        set: Option<Option<BotDailyActivation>>,
        cx: &mut Context<Self>,
    ) {
        self.send_error = remote::request_bot_daily(&self.target, &self.bot, set, cx).err();
        cx.notify();
    }

    pub(super) fn save(&mut self, cx: &mut Context<Self>) {
        if self.pending(cx) {
            return;
        }
        if let Some((_, editor)) = &self.editor {
            let text = editor.read(cx).value().to_string();
            let Ok(schedule) = self.chosen(cx) else {
                return;
            };
            let (time, days) = schedule.unzip();
            let daily = BotDailyActivation {
                work_key: String::new(),
                text,
                time,
                days,
            };
            self.request(Some(Some(daily)), cx);
        }
    }

    /// The time and days to send: none where the server takes none, or for
    /// a rule at 00:00 UTC whose time and days are left as shown; an error
    /// while they can't be saved.
    fn chosen(&self, cx: &App) -> Result<Option<(String, Vec<u8>)>, ()> {
        let Some(schedule) = &self.schedule else {
            return Ok(None);
        };
        if self.clock(cx).is_none() {
            return Ok(None);
        }
        let time = schedule.time.read(cx).value().to_string();
        let days: Vec<u8> = (0..7).filter(|day| schedule.days[*day as usize]).collect();
        if minute_of_day(&time).is_none() || days.is_empty() {
            return Err(());
        }
        let utc = schedule
            .from
            .as_ref()
            .is_some_and(|rule| rule.time.is_none());
        if utc && time == "00:00" && days.len() == 7 {
            return Ok(None);
        }
        Ok(Some((time, days)))
    }

    pub(super) fn toggle_day(&mut self, day: u8, cx: &mut Context<Self>) {
        if let Some(schedule) = &mut self.schedule {
            schedule.days[day as usize] ^= true;
            cx.notify();
        }
    }

    pub(super) fn turn_off(&mut self, cx: &mut Context<Self>) {
        if !self.pending(cx) && self.daily_text(cx).is_some() {
            self.request(Some(None), cx);
        }
    }

    pub(super) fn pending(&self, cx: &App) -> bool {
        super::machine(&self.target, cx)
            .and_then(|m| m.bot_daily(&self.bot))
            .is_some_and(|daily| daily.is_pending())
    }

    /// The machine's clock, where its server takes a time and days.
    pub(super) fn clock(&self, cx: &App) -> Option<MachineClock> {
        super::machine(&self.target, cx)?
            .bot_daily(&self.bot)?
            .clock
            .clone()
    }

    /// The daily work's text while it is on, once read.
    pub(super) fn daily_text(&self, cx: &App) -> Option<String> {
        super::machine(&self.target, cx)?
            .bot_daily(&self.bot)?
            .rule
            .clone()?
            .map(|rule| rule.text)
    }

    /// The time field and day toggles, filled again when the rule read
    /// changes.
    fn fill_schedule(
        &mut self,
        rule: &Option<BotDailyActivation>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.schedule.as_ref().is_some_and(|s| s.from == *rule) {
            return;
        }
        // A new rule starts at 09:00 every day; one at 00:00 UTC shows 00:00.
        let shown = match rule {
            Some(rule) => rule.time.clone().unwrap_or_else(|| "00:00".into()),
            None => "09:00".into(),
        };
        let time = cx.new(|cx| InputState::new(window, cx).default_value(shown));
        let mut days = [true; 7];
        if let Some(chosen) = rule.as_ref().and_then(|rule| rule.days.as_ref()) {
            days = [false; 7];
            for day in chosen {
                days[*day as usize] = true;
            }
        }
        let subscription = cx.subscribe(&time, |_, _, event: &InputEvent, cx| {
            if let InputEvent::Change = event {
                cx.notify();
            }
        });
        self.schedule = Some(Schedule {
            from: rule.clone(),
            time,
            days,
            _subscription: subscription,
        });
    }

    /// The daily work's part: what it does each day, when it runs, and Save
    /// and Turn off; `None` where the machine has no daily work.
    pub(super) fn daily(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(Div, Div)> {
        let machine = super::machine(&self.target, cx).filter(|m| m.daily_online())?;
        let state = machine.bot_daily(&self.bot);
        let pending = state.is_some_and(|state| state.is_pending());
        let refused = state.and_then(|state| state.refused.clone());
        let rule = state.and_then(|state| state.rule.clone());
        let clock = self.clock(cx);
        let label = |tag: &'static str, text: String| {
            div()
                .text_xs()
                .text_color(ui::muted())
                .whitespace_normal()
                .debug_selector(move || format!("bot-daily-{tag}"))
                .child(text)
        };
        // When it runs, in words, from the rule itself; the fixed 00:00 UTC
        // for a server without chosen times and for a rule without one.
        let when = match (&clock, rule.as_ref().and_then(Option::as_ref)) {
            (Some(_), Some(rule)) if rule.time.is_some() => Some(label(
                "when",
                language::text(cx, "bots.daily.when")
                    .replace(
                        "{days}",
                        &days_text(
                            rule.days.as_deref(),
                            language::text(cx, "bots.daily.every_day"),
                            |day| language::text(cx, DAY_NAMES[day as usize]),
                        ),
                    )
                    .replace("{time}", rule.time.as_deref().unwrap_or_default()),
            )),
            (Some(_), None) if rule.is_some() => None,
            _ => Some(label("hint", language::text(cx, "bots.daily.hint"))),
        };
        let mut section = v_flex()
            .min_w_0()
            .gap_1()
            .pt_2()
            .child(ui::section_label(language::text(cx, "bots.daily.title")))
            .children(when);
        let error = refused
            .map(|why| language::text(cx, "bots.daily.refused").replace("{}", &why))
            .or_else(|| self.send_error.map(|key| language::text(cx, key)))
            .map(|message| {
                div()
                    .text_xs()
                    .text_color(ui::warning())
                    .whitespace_normal()
                    .debug_selector(|| "bot-daily-error".into())
                    .child(message)
            });
        let Some(rule) = rule else {
            let loading =
                pending.then(|| label("loading", language::text(cx, "bots.daily.loading")));
            return Some((section.children(loading).children(error), h_flex()));
        };
        self.fill_schedule(&rule, window, cx);
        let text = rule.map(|rule| rule.text);
        if self.editor.as_ref().is_none_or(|(from, _)| *from != text) {
            let editor = cx.new(|cx| {
                let field = TextareaState::new(window, cx)
                    .auto_grow(2, 5)
                    .placeholder(language::text(cx, "bots.daily.placeholder"));
                match &text {
                    Some(text) => field.default_value(text.clone()),
                    None => field,
                }
            });
            // The first editor takes the keyboard, and one refilled after a
            // change keeps it, or takes it from Turn off, which goes.
            let had = self.off_focus.is_focused(window)
                || self.editor.as_ref().is_some_and(|(_, old)| {
                    old.read(cx).focus_handle(cx).contains_focused(window, cx)
                });
            if self.editor.is_none() || had {
                editor.update(cx, |input, cx| input.focus(window, cx));
            }
            self._subscription = Some(cx.subscribe(&editor, |_, _, event: &InputEvent, cx| {
                if let InputEvent::Change = event {
                    cx.notify();
                }
            }));
            self.editor = Some((text.clone(), editor));
        }
        let editor = &self.editor.as_ref().unwrap().1;
        section = section
            .child(if text.is_some() {
                label("on", language::text(cx, "bots.daily.on"))
            } else {
                label("none", language::text(cx, "bots.daily.off"))
            })
            .child(
                div()
                    .rounded_lg()
                    .bg(ui::well())
                    .border_1()
                    .border_color(ui::input())
                    .debug_selector(|| "bot-daily-editor".into())
                    .child(Textarea::new(editor).appearance(false)),
            );
        let ring = |focus: &FocusHandle| {
            div()
                .flex_none()
                .track_focus(focus)
                .rounded_lg()
                .border_1()
                .border_color(transparent_black())
                .focus_visible(|s| s.border_color(ui::petal()))
        };
        if let (Some(clock), Some(schedule)) = (&clock, &self.schedule) {
            let caption = |key| {
                div()
                    .text_xs()
                    .text_color(ui::muted())
                    .child(language::text(cx, key))
            };
            let now = language::text(cx, "bots.daily.clock")
                .replace("{time}", &clock.time)
                .replace("{offset}", &offset_text(clock.utc_offset_minutes));
            let days = WEEK.iter().zip(&self.day_focus).map(|(&day, focus)| {
                let on = schedule.days[day as usize];
                div()
                    .id(("bot-daily-day", day as usize))
                    .flex_none()
                    .track_focus(focus)
                    .rounded_md()
                    .border_1()
                    .border_color(transparent_black())
                    .focus_visible(|s| s.border_color(ui::petal()))
                    .cursor_pointer()
                    .debug_selector(move || format!("bot-daily-day-{day}"))
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_day(day, cx)))
                    .child(ui::chip(
                        language::text(cx, DAY_NAMES[day as usize]),
                        if on { ui::accent() } else { ui::muted() },
                    ))
            });
            section = section
                .child(caption("bots.daily.time"))
                .child(
                    h_flex()
                        .min_w_0()
                        .gap_2()
                        .child(
                            ui::field()
                                .flex_none()
                                .w(rems(72. / 16.))
                                .debug_selector(|| "bot-daily-time".into())
                                .child(Input::new(&schedule.time).appearance(false).small()),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .text_xs()
                                .text_color(ui::muted())
                                .whitespace_normal()
                                .debug_selector(|| "bot-daily-clock".into())
                                .child(now),
                        ),
                )
                .child(caption("bots.daily.days"))
                .child(h_flex().flex_wrap().gap_1().children(days));
        }
        section = section
            .children(
                pending.then(|| label("pending", language::text(cx, "bots.assignments.pending"))),
            )
            .children(error);
        let turn_off = text.is_some().then(|| {
            ring(&self.off_focus).child(
                ActionButton::new("bot-daily-turn-off")
                    .secondary()
                    .small()
                    .label(language::text(cx, "bots.daily.turn_off"))
                    .disabled(pending)
                    .debug_selector(|| "bot-daily-turn-off".into())
                    .on_click(cx.listener(|this, _, _, cx| this.turn_off(cx))),
            )
        });
        let empty = editor.read(cx).value().trim().is_empty();
        let unsaveable = empty || self.chosen(cx).is_err();
        let save = ring(&self.save_focus).child(
            ActionButton::new("bot-daily-save")
                .primary()
                .small()
                .label(language::text(cx, "bots.daily.save"))
                .disabled(pending || unsaveable)
                .loading(pending)
                .debug_selector(|| "bot-daily-save".into())
                .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
        );
        Some((section, h_flex().gap_2().children(turn_off).child(save)))
    }
}

#[cfg(test)]
mod tests {
    use super::{days_text, offset_text};

    #[test]
    fn days_read_as_every_day_ranges_or_names_monday_first() {
        let names = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
        let text = |days: Option<&[u8]>| {
            days_text(days, "every day".into(), |day| names[day as usize].into())
        };
        assert_eq!(text(None), "every day");
        assert_eq!(text(Some(&[0, 1, 2, 3, 4, 5, 6])), "every day");
        assert_eq!(text(Some(&[1, 2, 3, 4, 5])), "Mon–Fri");
        assert_eq!(text(Some(&[1, 3])), "Mon, Wed");
        assert_eq!(text(Some(&[1, 2, 4, 5, 6])), "Mon, Tue, Thu–Sat");
        assert_eq!(text(Some(&[0, 5, 6])), "Fri–Sun");
        assert_eq!(text(Some(&[0, 1])), "Mon, Sun");
        assert_eq!(offset_text(-300), "-05:00");
        assert_eq!(offset_text(330), "+05:30");
        assert_eq!(offset_text(0), "+00:00");
    }
}
