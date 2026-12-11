//! Remote access: the machines this computer reaches, added from one field
//! (a pairing link, or a server's SSH or tailnet address); then sharing
//! this machine: as a host (on or off, where it listens and the address
//! other machines reach it by), its pairing code, the device asking to pair
//! and its paired devices, and whether it is reachable from the tailnet,
//! with its tailnet address as a QR, and while it is the host, Phone
//! access with the `tailscale serve` command and Notifications (the Web Push
//! phones and ntfy, each with a test). Each machine may be made the host,
//! which keeps the machine list every computer shares. Listening, pairing,
//! revoking, keeping machines connected and the host are
//! `features::remote`'s.

use gentle_core::remote_host::{RemoteHost, parse_listen, parse_port, parse_reach};
use gentle_core::remote_machines::{HostOffer, NewMachine, THIS_MACHINE};
use gentle_core::remote_tab_close::RemoteTabClose;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{Disableable as _, Icon, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pi_rpc::remote::relay::{NotifyChannel, NtfySetting};

use super::SettingsView;
use super::layout::{control, field, section, section_described, setting, stacked};
use crate::features::remote;
use crate::features::workspace::remote_close;
use crate::shared::{button::ActionButton, language, qr, ui};

/// The fields a person types into, in the order shown.
#[derive(Clone, Copy)]
enum Field {
    Address,
    Port,
    Reach,
}

impl Field {
    const ALL: [Field; 3] = [Field::Address, Field::Port, Field::Reach];

    /// Its place in [`Self::ALL`], and in [`RemoteUi`]'s arrays.
    fn index(self) -> usize {
        match self {
            Field::Address => 0,
            Field::Port => 1,
            Field::Reach => 2,
        }
    }

    /// The catalog key of its label.
    fn label(self) -> &'static str {
        match self {
            Field::Address => "settings.remote.field.listen",
            Field::Port => "settings.remote.field.port",
            Field::Reach => "settings.remote.field.reach",
        }
    }

    fn text(self, setting: &RemoteHost) -> String {
        match self {
            Field::Address => setting.listen.to_string(),
            Field::Port => setting.port.to_string(),
            Field::Reach => setting.reach.clone(),
        }
    }

    /// `setting` with this field set to `text`, or why `text` is refused.
    fn apply(self, setting: RemoteHost, text: &str) -> Result<RemoteHost, &'static str> {
        Ok(match self {
            Field::Address => RemoteHost {
                listen: parse_listen(text)?,
                ..setting
            },
            Field::Port => RemoteHost {
                port: parse_port(text)?,
                ..setting
            },
            Field::Reach => RemoteHost {
                reach: parse_reach(text)?,
                ..setting
            },
        })
    }
}

/// The catalog key of a choice's label.
fn close_choice_label(choice: RemoteTabClose) -> &'static str {
    match choice {
        RemoteTabClose::Ask => "settings.remote.close_tab.choice_ask",
        RemoteTabClose::End => "settings.remote.close_tab.choice_end",
        RemoteTabClose::Leave => "settings.remote.close_tab.choice_leave",
    }
}

pub(super) struct RemoteUi {
    /// One input per [`Field`], in its order.
    inputs: [Entity<InputState>; Field::ALL.len()],
    /// Why the text in each field was refused; the setting kept its value.
    refused: [Option<&'static str>; Field::ALL.len()],
    /// Add a machine: a pairing link, or a server's SSH or tailnet address.
    machine_add: Entity<InputState>,
    /// The name this computer goes by on the machines it pairs with; asked
    /// for only while `machine_add` holds a pairing link.
    machine_device: Entity<InputState>,
    /// The new name of the machine being renamed, whose key is `renaming`.
    machine_name: Entity<InputState>,
    renaming: Option<String>,
    /// Why the name typed was refused.
    name_refused: Option<&'static str>,
    /// The add count last seen: a newer one clears `machine_add`.
    seen_adds: u64,
    /// ntfy's topic URL and access token, as typed.
    ntfy_url: Entity<InputState>,
    ntfy_token: Entity<InputState>,
    /// The catalog key of why the ntfy fields were refused.
    ntfy_refused: Option<&'static str>,
    /// ntfy's URL as the server last said it: a new one fills `ntfy_url`.
    seen_ntfy_url: Option<String>,
    _inputs: Vec<Subscription>,
}

impl RemoteUi {
    pub(super) fn new(window: &mut Window, cx: &mut Context<SettingsView>) -> Self {
        let setting = remote::get(cx).map(|remote| remote.setting().clone());
        let inputs = Field::ALL.map(|field| {
            let text = setting.as_ref().map(|s| field.text(s)).unwrap_or_default();
            cx.new(|cx| {
                let mut state = InputState::new(window, cx);
                state.set_value(text, window, cx);
                state
            })
        });
        let mut subscriptions: Vec<Subscription> = Field::ALL
            .iter()
            .zip(&inputs)
            .map(|(field, input)| {
                let field = *field;
                cx.subscribe(input, move |this, _, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                        this.apply_remote_field(field, cx);
                    }
                })
            })
            .collect();
        let machine_add = cx.new(|cx| {
            InputState::new(window, cx).placeholder(language::text(
                cx,
                "settings.remote.machines.add_placeholder",
            ))
        });
        let host_name = sysinfo::System::host_name().unwrap_or_default();
        let machine_device = cx.new(|cx| {
            let mut state = InputState::new(window, cx);
            state.set_value(host_name, window, cx);
            state
        });
        let machine_name = cx.new(|cx| InputState::new(window, cx));
        let ntfy_url = cx.new(|cx| {
            InputState::new(window, cx).placeholder(language::text(
                cx,
                "settings.remote.notify.ntfy.url_placeholder",
            ))
        });
        let ntfy_token = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder(language::text(
                    cx,
                    "settings.remote.notify.ntfy.token_placeholder",
                ))
        });
        for input in [&ntfy_url, &ntfy_token] {
            subscriptions.push(cx.subscribe_in(
                input,
                window,
                |this, _, event: &InputEvent, window, cx| {
                    if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                        this.apply_ntfy(false, window, cx);
                    }
                },
            ));
        }
        subscriptions.push(cx.subscribe(
            &machine_add,
            |this, _, event: &InputEvent, cx| match event {
                InputEvent::PressEnter { .. } => this.add_machine(cx),
                // This computer's name shows while the text is a link.
                InputEvent::Change => cx.notify(),
                _ => {}
            },
        ));
        subscriptions.push(
            cx.subscribe(&machine_name, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                    this.apply_machine_name(cx);
                }
            }),
        );
        subscriptions.push(
            cx.observe_global_in::<remote::Remote>(window, |this, window, cx| {
                this.clear_added_field(window, cx);
                this.show_ntfy_url(window, cx);
            }),
        );
        // How many phones subscribed changes on the phone: asked afresh.
        remote::ask_notify(cx);
        Self {
            inputs,
            refused: [None; Field::ALL.len()],
            machine_add,
            machine_device,
            machine_name,
            renaming: None,
            name_refused: None,
            seen_adds: remote::get(cx).map_or(0, |state| state.adds()),
            ntfy_url,
            ntfy_token,
            ntfy_refused: None,
            seen_ntfy_url: None,
            _inputs: subscriptions,
        }
    }
}

impl SettingsView {
    /// How closing a tab whose agent runs on another machine ends or leaves
    /// it there: ask every time, end it there, or leave it running.
    pub(super) fn remote_close_section(&self, cx: &mut Context<Self>) -> Div {
        let choice = remote_close::choice(cx);
        let labels: Vec<String> = RemoteTabClose::ALL
            .iter()
            .map(|choice| language::text(cx, close_choice_label(*choice)))
            .collect();
        let now = language::text(cx, "settings.remote.close_tab.now")
            .replace("{}", &language::text(cx, close_choice_label(choice)));
        section_described(
            IconName::X,
            language::text(cx, "settings.remote.close_tab.title"),
            language::text(cx, "settings.remote.close_tab.description"),
        )
        .child(div().pt_2().child(ui::segmented(
            "remote-close-tab",
            &labels,
            RemoteTabClose::ALL.iter().position(|each| *each == choice),
            cx.listener(|_, index: &usize, _, cx| {
                remote_close::set_choice(RemoteTabClose::ALL[*index], cx);
                cx.notify();
            }),
        )))
        .child(div().pt_2().text_xs().text_color(ui::muted()).child(now))
    }

    /// Open on Remote access (the title bar's Host chip, the sidebar).
    pub(crate) fn show_remote_access(&mut self, cx: &mut Context<Self>) {
        self.navigate_to(super::navigation::SettingsPage::RemoteAccess, cx);
    }

    /// A machine added: empty Add a machine.
    fn clear_added_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(adds) = remote::get(cx).map(|state| state.adds()) else {
            return;
        };
        if adds == self.remote.seen_adds {
            return;
        }
        self.remote.seen_adds = adds;
        self.remote
            .machine_add
            .update(cx, |state, cx| state.set_value("", window, cx));
        cx.notify();
    }

    /// The server said another ntfy URL: show it.
    fn show_ntfy_url(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let said = remote::get(cx)
            .and_then(|state| state.notify()?.ntfy.as_ref())
            .map(|ntfy| ntfy.url.clone());
        if said.is_none() || said == self.remote.seen_ntfy_url {
            return;
        }
        self.remote.seen_ntfy_url = said.clone();
        self.remote.ntfy_url.update(cx, |state, cx| {
            state.set_value(said.unwrap_or_default(), window, cx)
        });
    }

    /// Send ntfy as typed: when `switch_on`, or while it is on and the
    /// fields changed. A token typed is sent once and cleared; left empty,
    /// the server keeps the one it has for the same URL. What isn't valid
    /// is refused under the fields and changes nothing.
    fn apply_ntfy(&mut self, switch_on: bool, window: &mut Window, cx: &mut Context<Self>) {
        let kept = remote::get(cx).and_then(|state| state.notify()?.ntfy.clone());
        if !switch_on && kept.is_none() {
            return;
        }
        let url = self.remote.ntfy_url.read(cx).value().trim().to_string();
        let token = self.remote.ntfy_token.read(cx).value().trim().to_string();
        if !switch_on && token.is_empty() && kept.is_some_and(|kept| kept.url == url) {
            self.remote.ntfy_refused = None;
            cx.notify();
            return;
        }
        let mut typed = serde_json::json!({"url": url});
        if !token.is_empty() {
            typed["token"] = token.into();
        }
        match NtfySetting::parse(&typed) {
            Ok(setting) => {
                self.remote.ntfy_refused = None;
                remote::set_ntfy(Some(&setting), cx);
                self.remote
                    .ntfy_token
                    .update(cx, |state, cx| state.set_value("", window, cx));
            }
            Err(_) => {
                let url_ok = NtfySetting::parse(&serde_json::json!({"url": url})).is_ok();
                self.remote.ntfy_refused = Some(if url_ok {
                    "settings.remote.notify.ntfy.token_invalid"
                } else {
                    "settings.remote.notify.ntfy.url_invalid"
                });
            }
        }
        cx.notify();
    }

    /// Take what was typed in `field`: a valid value is saved and applied,
    /// an invalid one is refused with the reason and changes nothing.
    fn apply_remote_field(&mut self, field: Field, cx: &mut Context<Self>) {
        let Some(setting) = remote::get(cx).map(|remote| remote.setting().clone()) else {
            return;
        };
        let text = self.remote.inputs[field.index()]
            .read(cx)
            .value()
            .to_string();
        let applied = field.apply(setting, &text);
        self.remote.refused[field.index()] = applied.as_ref().err().copied();
        if let Ok(setting) = applied {
            remote::set(setting, cx);
        }
        cx.notify();
    }

    pub(super) fn remote_host_section(&self, cx: &mut Context<Self>) -> Div {
        let Some(state) = remote::get(cx) else {
            return section(
                IconName::Server,
                language::text(cx, "settings.remote.this_machine"),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(ui::muted())
                    .child(language::text(cx, "settings.remote.unavailable")),
            );
        };
        let setting = state.setting().clone();
        let listening = state.listening();
        let error = state.error().map(str::to_string);
        let unsaved = state.save_error().map(|error| {
            status_line(
                IconName::CircleAlert,
                ui::danger(),
                language::text(cx, "settings.remote.unsaved").replace("{}", error),
            )
        });
        // Switching on with no address to be reached at is refused under
        // that field, as a typed value is.
        let switch = cx.listener(|this, index: &usize, _, cx| {
            if let Some(setting) = remote::get(cx).map(|remote| remote.setting().clone()) {
                match setting.switched(*index == 1) {
                    Ok(setting) => remote::set(setting, cx),
                    Err(reason) => this.remote.refused[Field::Reach.index()] = Some(reason),
                }
            }
            cx.notify();
        });
        let status = match (listening, error) {
            (Some(address), _) => Some(status_line(
                IconName::CircleCheck,
                ui::success(),
                language::text(cx, "settings.remote.listening").replace("{}", &address.to_string()),
            )),
            (None, Some(error)) => Some(status_line(
                IconName::CircleAlert,
                ui::danger(),
                language::text(cx, "settings.remote.not_listening").replace("{}", &error),
            )),
            (None, None) => None,
        };
        section(
            IconName::Server,
            language::text(cx, "settings.remote.this_machine"),
        )
        .child(control(
            language::text(cx, "settings.remote.host"),
            false,
            ui::segmented(
                "remote-host",
                &[
                    language::text(cx, "settings.toggle.off"),
                    language::text(cx, "settings.toggle.on"),
                ],
                Some(usize::from(setting.enabled)),
                switch,
            ),
        ))
        .children(unsaved)
        .children(status)
        .children(Field::ALL.map(|field| self.remote_field(field, cx)))
        .child(
            div()
                .pt_2()
                .text_xs()
                .text_color(ui::faint())
                .child(language::text(cx, "settings.remote.hint")),
        )
    }

    /// A field over the page's width (in a row of its own, an input
    /// shrinks to nothing), its refusal under it.
    fn remote_field(&self, which: Field, cx: &App) -> Div {
        let refused = self.remote.refused[which.index()];
        stacked(
            language::text(cx, which.label()),
            None,
            v_flex()
                .gap_1()
                .child(field(
                    Input::new(&self.remote.inputs[which.index()])
                        .appearance(false)
                        .small(),
                    refused.is_some(),
                ))
                .children(
                    refused.map(|reason| div().text_xs().text_color(ui::danger()).child(reason)),
                ),
        )
    }

    pub(super) fn remote_pairing_section(&self, cx: &mut Context<Self>) -> Div {
        let section = section(
            IconName::Link,
            language::text(cx, "settings.remote.pair.section"),
        );
        let Some(state) = remote::get(cx).filter(|remote| remote.listening().is_some()) else {
            let on = remote::get(cx).is_some_and(|remote| remote.setting().enabled);
            return section.child(
                div()
                    .text_xs()
                    .text_color(ui::muted())
                    .child(language::text(
                        cx,
                        if on {
                            "settings.remote.pair.until_listening"
                        } else {
                            "settings.remote.pair.switch_on"
                        },
                    )),
            );
        };
        let asking = state
            .pairing_request()
            .map(|request| pairing_request(request, cx));
        let shown = state.pairing();
        let code: AnyElement = match shown {
            None => div().into_any_element(),
            Some(Err(error)) => {
                status_line(IconName::CircleAlert, ui::danger(), error.clone()).into_any_element()
            }
            Some(Ok(pairing)) => {
                let link = pairing.link.clone();
                let copied = language::text(cx, "session.view.copied");
                h_flex()
                    .pt_3()
                    .gap_4()
                    .flex_wrap()
                    .items_start()
                    .child(qr::view(pairing.qr.clone(), rems(184. / 16.)))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(rems(200. / 16.))
                            .gap_2()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(ui::muted())
                                    .child(language::text(cx, "settings.remote.pair.scan")),
                            )
                            .child(
                                div()
                                    .id("remote-pairing-link")
                                    .p_2()
                                    .rounded_md()
                                    .bg(ui::well())
                                    .text_size(ui::code_rems(12.))
                                    .font_family(ui::mono())
                                    .text_color(ui::fg())
                                    .child(link.clone()),
                            )
                            .child(
                                h_flex().child(
                                    Button::new("remote-copy-link")
                                        .ghost()
                                        .small()
                                        .icon(Icon::new(IconName::Copy))
                                        .label(language::text(cx, "settings.remote.pair.copy_link"))
                                        .on_click(move |_, window, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                link.clone(),
                                            ));
                                            window.push_notification(
                                                Notification::success(copied.clone()),
                                                cx,
                                            );
                                        }),
                                ),
                            )
                            .child(div().text_xs().text_color(ui::faint()).child(
                                language::text(cx, "settings.remote.pair.valid_for").replace(
                                    "{}",
                                    &(pi_rpc::remote::CODE_LIFETIME.as_secs() / 60).to_string(),
                                ),
                            )),
                    )
                    .into_any_element()
            }
        };
        section
            .children(asking)
            .child(
                h_flex().child(
                    Button::new("remote-new-code")
                        .ghost()
                        .small()
                        .icon(Icon::new(IconName::Link))
                        .label(language::text(
                            cx,
                            if matches!(shown, Some(Ok(_))) {
                                "settings.remote.pair.new_code"
                            } else {
                                "settings.remote.pair.create"
                            },
                        ))
                        .on_click(|_, _, cx| remote::new_pairing(cx)),
                ),
            )
            .child(code)
    }

    /// Reachable from the tailnet: the switch, how the server's tailnet
    /// listener stands under it and, while it listens there with a name,
    /// the address as a QR another of the owner's devices scans.
    pub(super) fn remote_tailnet_section(&self, cx: &mut Context<Self>) -> Div {
        let section = section(
            IconName::Globe,
            language::text(cx, "settings.remote.tailnet.section"),
        );
        let phone = self.remote_phone_rows(cx);
        let section = section.children(phone);
        let Some(state) = remote::get(cx) else {
            return section;
        };
        // Dimmed while this machine's server isn't connected.
        let on = state.tailnet_on();
        let status = match (on, state.tailnet_error()) {
            (Some(true), Some(error)) => Some(status_line(
                IconName::CircleAlert,
                ui::danger(),
                language::text(cx, "settings.remote.tailnet.not_listening").replace("{}", error),
            )),
            (Some(true), None) => Some(status_line(
                IconName::CircleCheck,
                ui::success(),
                language::text(cx, "settings.remote.tailnet.listening"),
            )),
            _ => None,
        };
        let switch = cx.listener(|_, index: &usize, _, cx| {
            remote::set_tailnet(*index == 1, cx);
            cx.notify();
        });
        let section = section
            .child(control(
                language::text(cx, "settings.remote.tailnet.switch"),
                on.is_none(),
                ui::segmented(
                    "remote-tailnet",
                    &[
                        language::text(cx, "settings.toggle.off"),
                        language::text(cx, "settings.toggle.on"),
                    ],
                    on.map(usize::from),
                    switch,
                ),
            ))
            .children(status)
            .child(
                div()
                    .pt_2()
                    .text_xs()
                    .text_color(ui::faint())
                    .child(language::text(cx, "settings.remote.tailnet.switch_hint")),
            );
        let Some(tailnet) = state.tailnet() else {
            return section;
        };
        let address = tailnet.address.clone();
        let copied = language::text(cx, "session.view.copied");
        section.child(
            h_flex()
                .gap_4()
                .flex_wrap()
                .items_start()
                .child(qr::view(tailnet.qr.clone(), rems(184. / 16.)))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w(rems(200. / 16.))
                        .gap_2()
                        .child(
                            div()
                                .text_xs()
                                .text_color(ui::muted())
                                .child(language::text(cx, "settings.remote.tailnet.hint")),
                        )
                        .child(
                            div()
                                .id("remote-tailnet-address")
                                .p_2()
                                .rounded_md()
                                .bg(ui::well())
                                .text_size(ui::code_rems(12.))
                                .font_family(ui::mono())
                                .text_color(ui::fg())
                                .child(address.clone()),
                        )
                        .child(
                            h_flex().child(
                                Button::new("remote-copy-tailnet")
                                    .ghost()
                                    .small()
                                    .icon(Icon::new(IconName::Copy))
                                    .label(language::text(cx, "settings.remote.tailnet.copy"))
                                    .on_click(move |_, window, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            address.clone(),
                                        ));
                                        window.push_notification(
                                            Notification::success(copied.clone()),
                                            cx,
                                        );
                                    }),
                            ),
                        ),
                ),
        )
    }

    /// Phone access, while this machine is the host: the switch, how it
    /// stands and, while it serves, its loopback address and the exact
    /// `tailscale serve` command that puts it on the owner's tailnet.
    /// While another machine (or none) is the host, why the switch isn't
    /// here: only the host serves the phone, and a Windows machine can't be
    /// the host.
    fn remote_phone_rows(&self, cx: &mut Context<Self>) -> Option<Div> {
        let state = remote::get(cx)?;
        if state.host() != Some(THIS_MACHINE) {
            let windows = state.machines().iter().any(|machine| {
                machine.saved.is_this_machine() && machine.host_offer() == HostOffer::Windows
            });
            let why = if windows {
                "settings.remote.web.needs_host_windows"
            } else {
                "settings.remote.web.needs_host"
            };
            return Some(
                v_flex().pb_4().child(stacked(
                    language::text(cx, "settings.remote.web.switch"),
                    None,
                    div()
                        .text_xs()
                        .text_color(ui::muted())
                        .child(language::text(cx, why)),
                )),
            );
        }
        let web = state.web().cloned();
        let on = web.as_ref().map(|web| web.on);
        let status = match &web {
            Some(web) if web.on => Some(match &web.error {
                Some(error) => status_line(
                    IconName::CircleAlert,
                    ui::danger(),
                    language::text(cx, "settings.remote.web.not_serving").replace("{}", error),
                ),
                None => status_line(
                    IconName::CircleCheck,
                    ui::success(),
                    language::text(cx, "settings.remote.web.serving").replace(
                        "{}",
                        &format!("http://127.0.0.1:{}/{}/", web.port, web.prefix),
                    ),
                ),
            }),
            _ => None,
        };
        let switch = cx.listener(|_, index: &usize, _, cx| {
            remote::set_web(*index == 1, cx);
            cx.notify();
        });
        let rows = v_flex()
            .pb_4()
            .child(control(
                language::text(cx, "settings.remote.web.switch"),
                on.is_none(),
                ui::segmented(
                    "remote-web",
                    &[
                        language::text(cx, "settings.toggle.off"),
                        language::text(cx, "settings.toggle.on"),
                    ],
                    on.map(usize::from),
                    switch,
                ),
            ))
            .children(status)
            .child(
                div()
                    .pt_2()
                    .text_xs()
                    .text_color(ui::faint())
                    .child(language::text(cx, "settings.remote.web.switch_hint")),
            );
        let Some(serving) = web.filter(|web| web.on && web.error.is_none()) else {
            return Some(rows);
        };
        let (port, prefix) = (serving.port, &serving.prefix);
        let command = format!("tailscale serve --bg http://127.0.0.1:{port}/{prefix}");
        let copied = language::text(cx, "session.view.copied");
        Some(
            rows.child(
                div()
                    .pt_2()
                    .text_xs()
                    .text_color(ui::muted())
                    .child(language::text(cx, "settings.remote.web.command")),
            )
            .child(
                h_flex()
                    .pt_2()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        div()
                            .id("remote-web-command")
                            .p_2()
                            .rounded_md()
                            .bg(ui::well())
                            .text_size(ui::code_rems(12.))
                            .font_family(ui::mono())
                            .text_color(ui::fg())
                            .child(command.clone()),
                    )
                    .child(
                        Button::new("remote-copy-web-command")
                            .ghost()
                            .small()
                            .icon(Icon::new(IconName::Copy))
                            .label(language::text(cx, "settings.remote.web.copy"))
                            .on_click(move |_, window, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(command.clone()));
                                window.push_notification(Notification::success(copied.clone()), cx);
                            }),
                    ),
            ),
        )
    }

    /// Notifications, while this machine is the host: the phones Web Push
    /// reaches, ntfy (on or off, its topic URL and access token), a test
    /// for each and how the last one went.
    pub(super) fn remote_notify_section(&self, cx: &mut Context<Self>) -> Div {
        let Some(state) = remote::get(cx).filter(|state| state.host() == Some(THIS_MACHINE)) else {
            return div();
        };
        let status = state.notify().cloned();
        let tested = state.notify_test().cloned();
        let outcome = |channel: NotifyChannel, cx: &App| {
            let (tested_channel, outcome) = tested.as_ref()?;
            (*tested_channel == channel).then(|| match outcome {
                None => status_line(
                    IconName::Loader,
                    ui::muted(),
                    language::text(cx, "settings.remote.notify.testing"),
                ),
                Some(Ok(())) => status_line(
                    IconName::CircleCheck,
                    ui::success(),
                    language::text(cx, "settings.remote.notify.tested"),
                ),
                Some(Err(why)) => status_line(
                    IconName::CircleAlert,
                    ui::danger(),
                    language::text(cx, "settings.remote.notify.test_failed").replace("{}", why),
                ),
            })
        };
        let test_button = |id: &'static str, channel: NotifyChannel, enabled: bool, cx: &App| {
            Button::new(id)
                .ghost()
                .small()
                .icon(Icon::new(IconName::Bell))
                .label(language::text(cx, "settings.remote.notify.test"))
                .disabled(!enabled)
                .on_click(move |_, _, cx| remote::test_notify(channel, cx))
        };
        let phones = status.as_ref().map_or(0, |status| status.push_phones);
        let phones_text = match phones {
            0 => language::text(cx, "settings.remote.notify.push.none"),
            1 => language::text(cx, "settings.remote.notify.push.one"),
            n => {
                language::text(cx, "settings.remote.notify.push.many").replace("{}", &n.to_string())
            }
        };
        let ntfy = status.as_ref().map(|status| status.ntfy.clone());
        let ntfy_on = ntfy.as_ref().map(Option::is_some);
        let token_set = ntfy.flatten().is_some_and(|ntfy| ntfy.token_set);
        let switch = cx.listener(|this, index: &usize, window, cx| {
            if *index == 1 {
                this.apply_ntfy(true, window, cx);
            } else {
                remote::set_ntfy(None, cx);
            }
            cx.notify();
        });
        let refused = self.remote.ntfy_refused.map(|key| {
            div()
                .text_xs()
                .text_color(ui::danger())
                .child(language::text(cx, key))
        });
        section(
            IconName::Bell,
            language::text(cx, "settings.remote.notify.section"),
        )
        .child(
            setting(
                language::text(cx, "settings.remote.notify.push"),
                Some(phones_text.into()),
                test_button("remote-test-push", NotifyChannel::Push, phones > 0, cx),
            )
            .when(status.is_none(), |row| row.opacity(0.6)),
        )
        .children(outcome(NotifyChannel::Push, cx))
        .child(control(
            language::text(cx, "settings.remote.notify.ntfy"),
            ntfy_on.is_none(),
            ui::segmented(
                "remote-ntfy",
                &[
                    language::text(cx, "settings.toggle.off"),
                    language::text(cx, "settings.toggle.on"),
                ],
                ntfy_on.map(usize::from),
                switch,
            ),
        ))
        .child(stacked(
            language::text(cx, "settings.remote.notify.ntfy.url"),
            Some(language::text(cx, "settings.remote.notify.ntfy.url_hint").into()),
            field(
                Input::new(&self.remote.ntfy_url).appearance(false).small(),
                self.remote.ntfy_refused == Some("settings.remote.notify.ntfy.url_invalid"),
            ),
        ))
        .child(stacked(
            language::text(cx, "settings.remote.notify.ntfy.token"),
            Some(
                language::text(
                    cx,
                    if token_set {
                        "settings.remote.notify.ntfy.token_saved"
                    } else {
                        "settings.remote.notify.ntfy.token_hint"
                    },
                )
                .into(),
            ),
            v_flex()
                .gap_1()
                .child(field(
                    Input::new(&self.remote.ntfy_token)
                        .appearance(false)
                        .small(),
                    self.remote.ntfy_refused == Some("settings.remote.notify.ntfy.token_invalid"),
                ))
                .children(refused),
        ))
        .child(h_flex().child(test_button(
            "remote-test-ntfy",
            NotifyChannel::Ntfy,
            ntfy_on == Some(true),
            cx,
        )))
        .children(outcome(NotifyChannel::Ntfy, cx))
        .child(
            div()
                .pt_2()
                .text_xs()
                .text_color(ui::faint())
                .child(language::text(cx, "settings.remote.notify.hint")),
        )
    }

    pub(super) fn remote_devices_section(&self, cx: &mut Context<Self>) -> Div {
        let section = section(
            IconName::Smartphone,
            language::text(cx, "settings.remote.devices.section"),
        );
        let Some(state) = remote::get(cx) else {
            return section;
        };
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as i64);
        let rows = state.devices().iter().enumerate().map(|(ix, device)| {
            let key = device.key.clone();
            let short: String = device.key.chars().take(12).collect();
            let added =
                gentle_core::sessions::relative_time(now_ms, device.added as i64 * 1000, &|key| {
                    language::text(cx, key)
                });
            let added = language::text(cx, "settings.remote.devices.added")
                .replace("{added}", &added)
                .replace("{key}", &short);
            h_flex()
                .py_1()
                .gap_2()
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .truncate()
                                .text_sm()
                                .text_color(ui::fg())
                                .child(device.name.clone()),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_xs()
                                .text_color(ui::faint())
                                .child(added),
                        ),
                )
                .child(
                    Button::new(("remote-revoke", ix))
                        .ghost()
                        .xsmall()
                        .icon(Icon::new(IconName::Unlink))
                        .label(language::text(cx, "settings.remote.devices.revoke"))
                        .tooltip(language::text(cx, "settings.remote.devices.revoke_tip"))
                        .on_click(move |_, _, cx| remote::revoke(&key, cx)),
                )
        });
        section
            .children(
                state
                    .devices_error()
                    .map(|error| status_line(IconName::CircleAlert, ui::danger(), error.into())),
            )
            .when(state.devices().is_empty(), |section| {
                section.child(
                    div()
                        .text_xs()
                        .text_color(ui::muted())
                        .child(language::text(cx, "settings.remote.devices.none")),
                )
            })
            .children(rows)
    }
}

impl SettingsView {
    /// Add the machine typed in Add a machine: pair with it from its link,
    /// or reach it at its server's address.
    fn add_machine(&mut self, cx: &mut Context<Self>) {
        let text = self.remote.machine_add.read(cx).value().to_string();
        let device = self.remote.machine_device.read(cx).value().to_string();
        remote::add_machine(&text, &device, cx);
        cx.notify();
    }

    /// Rename the machine being renamed to what was typed; an empty name is
    /// refused and the field stays.
    fn apply_machine_name(&mut self, cx: &mut Context<Self>) {
        let Some(fingerprint) = self.remote.renaming.clone() else {
            return;
        };
        let name = self.remote.machine_name.read(cx).value().to_string();
        self.remote.name_refused = remote::rename_machine(&fingerprint, &name, cx).err();
        if self.remote.name_refused.is_none() {
            self.remote.renaming = None;
        }
        cx.notify();
    }

    pub(super) fn remote_machines_section(&self, cx: &mut Context<Self>) -> Div {
        let section = section(
            IconName::Monitor,
            language::text(cx, "settings.remote.machines.section"),
        );
        let Some(state) = remote::get(cx) else {
            return section;
        };
        let machines: Vec<Listed> = state
            .machines()
            .iter()
            .map(|machine| {
                let sessions = machine
                    .sessions
                    .iter()
                    .map(|info| (info.id.clone(), info.title.clone(), machine.status(info)))
                    .collect();
                let open_error = machine.open_error.clone();
                let host = HostPart {
                    offer: machine.host_offer(),
                    is_host: state.host() == Some(machine.saved.fingerprint.as_str()),
                };
                (
                    machine.saved.clone(),
                    machine.state.clone(),
                    sessions,
                    open_error,
                    host,
                    machine
                        .idle_timeout
                        .as_ref()
                        .map(|timeout| idle_timeout_row(&machine.saved.fingerprint, timeout, cx)),
                )
            })
            .collect();
        let adding = state.adding_machine();
        // While the other machine's owner confirms this computer.
        let confirming = state.confirming().map(|code| {
            status_line(
                IconName::Smartphone,
                ui::muted(),
                language::text(cx, "settings.remote.machines.confirming").replace("{}", code),
            )
        });
        // The last add's outcome, under the field.
        let outcome = state
            .add_machine_error()
            .map(|error| status_line(IconName::CircleAlert, ui::danger(), error.to_string()))
            .or_else(|| {
                state.added_machine().map(|added| {
                    status_line(IconName::CircleCheck, ui::success(), added.to_string())
                })
            });
        let list_error = state.machines_error().map(str::to_string);
        // This machine's sessions list under Workspaces in the sidebar,
        // where new ones start too.
        let rows: Vec<Div> = machines
            .into_iter()
            .enumerate()
            .map(
                |(ix, (saved, connection, sessions, open_error, host, idle_timeout))| {
                    v_flex()
                        .child(self.machine_row(ix, &saved, &connection, host, cx))
                        .children(idle_timeout)
                        .when(!saved.is_this_machine(), |rows| {
                            rows.children(self.new_session_row(
                                ix,
                                &saved,
                                open_error.as_deref(),
                                cx,
                            ))
                            .children(
                                sessions.iter().enumerate().map(|(n, (id, title, status))| {
                                    session_row((ix, n), &saved, id, title, status.as_ref(), cx)
                                }),
                            )
                        })
                },
            )
            .collect();
        // This computer's name there matters only when pairing.
        let pairing = matches!(
            NewMachine::parse(&self.remote.machine_add.read(cx).value()),
            Ok(NewMachine::PairingLink)
        );
        let add = v_flex()
            .gap_2()
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div().flex_1().min_w_0().child(field(
                            Input::new(&self.remote.machine_add)
                                .appearance(false)
                                .small(),
                            false,
                        )),
                    )
                    .child(
                        Button::new("remote-add-machine")
                            .ghost()
                            .small()
                            .flex_none()
                            .icon(Icon::new(IconName::Plus))
                            .label(language::text(cx, "settings.remote.machines.add"))
                            .loading(adding)
                            .disabled(adding)
                            .on_click(cx.listener(|this, _, _, cx| this.add_machine(cx))),
                    ),
            )
            .when(pairing, |add| {
                add.child(
                    v_flex()
                        .gap_1()
                        .child(
                            div()
                                .text_xs()
                                .text_color(ui::muted())
                                .child(language::text(cx, "settings.remote.machines.device")),
                        )
                        .child(field(
                            Input::new(&self.remote.machine_device)
                                .appearance(false)
                                .small(),
                            false,
                        )),
                )
            })
            .children(confirming)
            .children(outcome);
        section
            .child(
                div()
                    .text_xs()
                    .text_color(ui::muted())
                    .child(language::text(cx, "settings.remote.machines.hint")),
            )
            .children(
                list_error.map(|error| status_line(IconName::CircleAlert, ui::danger(), error)),
            )
            .children(rows)
            .child(stacked(
                language::text(cx, "settings.remote.machines.add_title"),
                None,
                add,
            ))
    }

    /// Under a machine: New session, which opens the folder explorer on that
    /// machine, and why the last one didn't start.
    fn new_session_row(
        &self,
        ix: usize,
        saved: &remote::SavedMachine,
        open_error: Option<&str>,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let fingerprint = saved.fingerprint.clone();
        let opening = remote::opening_session(&fingerprint, cx);
        let row = h_flex().pl_4().child(
            Button::new(("remote-new-session", ix))
                .ghost()
                .xsmall()
                .icon(Icon::new(IconName::Plus))
                .label(language::text(cx, "settings.remote.machines.new_session"))
                .loading(opening)
                .disabled(opening)
                .tooltip(language::text(
                    cx,
                    "settings.remote.machines.new_session_tip",
                ))
                .on_click(cx.listener(move |_, _, window, cx| {
                    window.dispatch_action(Box::new(remote::BrowseMachine(fingerprint.clone())), cx)
                })),
        );
        Some(v_flex().py_0p5().child(row).children(open_error.map(|why| {
            div()
                .pl_4()
                .text_xs()
                .text_color(ui::danger())
                .child(why.to_string())
        })))
    }

    /// One machine: its name (or the field renaming it), where it is, how
    /// its connection stands and whether it is the host, then Make host,
    /// Rename and Remove, which never yield. A Windows machine says why it
    /// can't be the host instead.
    fn machine_row(
        &self,
        ix: usize,
        saved: &remote::SavedMachine,
        connection: &remote::MachineState,
        host: HostPart,
        cx: &mut Context<Self>,
    ) -> Div {
        let fingerprint = saved.fingerprint.clone();
        let renaming = self.remote.renaming.as_deref() == Some(fingerprint.as_str());
        let (label, color, reason) = match connection {
            remote::MachineState::Connecting => {
                ("settings.remote.machines.connecting", ui::muted(), None)
            }
            remote::MachineState::Connected => {
                ("settings.remote.machines.connected", ui::success(), None)
            }
            remote::MachineState::Unreachable(why) => (
                "settings.remote.machines.unreachable",
                ui::warning(),
                Some(why),
            ),
            remote::MachineState::Refused(why) => {
                ("settings.remote.machines.refused", ui::danger(), Some(why))
            }
        };
        let label = language::text(cx, label);
        let connected = matches!(connection, remote::MachineState::Connected);
        let make_host = (host.offer == HostOffer::Offered && !host.is_host).then(|| {
            let fingerprint = fingerprint.clone();
            Button::new(("remote-make-host", ix))
                .ghost()
                .xsmall()
                .icon(Icon::new(IconName::Crown))
                .label(language::text(cx, "settings.remote.machines.make_host"))
                .tooltip(language::text(cx, "settings.remote.machines.make_host_tip"))
                .disabled(!connected)
                .on_click(move |_, window, cx| {
                    if let Err(why) = remote::make_host(&fingerprint, cx) {
                        window.push_notification(Notification::warning(why), cx);
                    }
                })
        });
        let windows = (host.offer == HostOffer::Windows).then(|| {
            div()
                .text_xs()
                .text_color(ui::muted())
                .child(language::text(cx, "settings.remote.machines.host_windows"))
        });
        let name: AnyElement = if renaming {
            v_flex()
                .gap_1()
                .child(
                    ui::field().w_full().h(rems(30. / 16.)).child(
                        Input::new(&self.remote.machine_name)
                            .appearance(false)
                            .small(),
                    ),
                )
                .children(
                    self.remote
                        .name_refused
                        .map(|reason| div().text_xs().text_color(ui::danger()).child(reason)),
                )
                .into_any_element()
        } else {
            div()
                .truncate()
                .text_sm()
                .text_color(ui::fg())
                .child(saved.name.clone())
                .into_any_element()
        };
        let rename = {
            let (fingerprint, current) = (fingerprint.clone(), saved.name.clone());
            cx.listener(move |this, _, window, cx| {
                this.remote.renaming = Some(fingerprint.clone());
                this.remote.name_refused = None;
                this.remote.machine_name.update(cx, |state, cx| {
                    state.set_value(current.clone(), window, cx);
                    state.focus(window, cx);
                });
                cx.notify();
            })
        };
        h_flex()
            .py_1()
            .gap_2()
            .items_start()
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(name)
                    .child(
                        div()
                            .truncate()
                            .text_xs()
                            .text_color(ui::faint())
                            .child(saved.address()),
                    )
                    .children(
                        reason
                            .map(|why| div().text_xs().text_color(ui::muted()).child(why.clone())),
                    )
                    .children(windows),
            )
            .child(
                h_flex()
                    .flex_none()
                    .gap_1()
                    .when(host.is_host, |row| {
                        row.child(ui::chip(
                            language::text(cx, "settings.remote.machines.host_chip"),
                            ui::accent(),
                        ))
                    })
                    .child(ui::chip(label, color))
                    .children(make_host)
                    // This machine is always there, under its own name.
                    .when(!saved.is_this_machine(), |row| {
                        row.child(
                            Button::new(("remote-rename-machine", ix))
                                .ghost()
                                .xsmall()
                                .icon(Icon::new(IconName::Pencil))
                                .tooltip(language::text(cx, "settings.remote.machines.rename"))
                                .on_click(rename),
                        )
                        .child(
                            Button::new(("remote-remove-machine", ix))
                                .ghost()
                                .xsmall()
                                .icon(Icon::new(IconName::Trash))
                                .tooltip(language::text(
                                    cx,
                                    if saved.is_server() {
                                        "settings.remote.machines.remove_server_tip"
                                    } else {
                                        "settings.remote.machines.remove_tip"
                                    },
                                ))
                                .on_click(move |_, _, cx| remote::remove_machine(&fingerprint, cx)),
                        )
                    }),
            )
    }
}

/// A saved machine, how its connection stands, its sessions, why the last
/// one it was asked to start didn't, and its part as the host.
type Listed = (
    remote::SavedMachine,
    remote::MachineState,
    Vec<(
        String,
        String,
        Option<gentle_core::remote_machines::SessionStatus>,
    )>,
    Option<String>,
    HostPart,
    Option<Div>,
);

const IDLE_TIMEOUT_CHOICES: [u64; 6] = [0, 300, 900, 1800, 3600, 7200];

fn idle_timeout_label(seconds: u64, cx: &App) -> String {
    match seconds {
        0 => language::text(cx, "settings.remote.idle_timeout.off"),
        300 | 900 | 1800 | 3600 => language::text(cx, "settings.remote.idle_timeout.minutes")
            .replace("{}", &(seconds / 60).to_string()),
        7200 => language::text(cx, "settings.remote.idle_timeout.two_hours"),
        1 => language::text(cx, "settings.remote.idle_timeout.one_second"),
        _ => language::text(cx, "settings.remote.idle_timeout.seconds")
            .replace("{}", &seconds.to_string()),
    }
}

fn idle_timeout_row(fingerprint: &str, timeout: &remote::IdleTimeout, cx: &App) -> Div {
    let id = format!("idle-timeout:{fingerprint}");
    let selected = timeout.seconds;
    let label = match selected {
        Some(seconds) => idle_timeout_label(seconds, cx),
        None if timeout.error.is_some() => {
            language::text(cx, "settings.remote.idle_timeout.unavailable")
        }
        None => language::text(cx, "settings.remote.idle_timeout.reading"),
    };
    let shown = format!("{id}:{label}");
    let picker = ActionButton::new(SharedString::from(id.clone()))
        .ghost()
        .small()
        .dropdown_caret(true)
        .label(label);
    let picker = if selected.is_none() || timeout.reading_or_saving() {
        picker.disabled(true).into_any_element()
    } else {
        let fingerprint = fingerprint.to_string();
        picker
            .dropdown_menu(move |menu, _, cx| {
                IDLE_TIMEOUT_CHOICES
                    .into_iter()
                    .fold(menu, |menu, seconds| {
                        let fingerprint = fingerprint.clone();
                        let label = idle_timeout_label(seconds, cx);
                        menu.item(
                            PopupMenuItem::element(move |_, _| {
                                div()
                                    .debug_selector(|| format!("idle-timeout-choice:{seconds}"))
                                    .child(label.clone())
                            })
                            .checked(selected == Some(seconds))
                            .on_click(move |_, _, cx| {
                                remote::set_idle_timeout(&fingerprint, seconds, cx)
                            }),
                        )
                    })
            })
            .into_any_element()
    };
    v_flex()
        .debug_selector(|| id.clone())
        .child(setting(
            language::text(cx, "settings.remote.idle_timeout.title"),
            Some(language::text(cx, "settings.remote.idle_timeout.hint").into()),
            div().debug_selector(|| shown.clone()).child(picker),
        ))
        .children(timeout.error.as_ref().map(|error| {
            let refused = format!("{id}:error:{error}");
            status_line(IconName::CircleAlert, ui::danger(), error.clone())
                .debug_selector(|| refused.clone())
        }))
}

/// A machine's part as the host: whether its row offers Make host, and
/// whether it is the host.
#[derive(Clone, Copy)]
struct HostPart {
    offer: HostOffer,
    is_host: bool,
}

/// One of a machine's sessions: its title, what it does, and Open, which
/// never yields; it opens as a tab of the shown workspace.
fn session_row(
    ix: (usize, usize),
    machine: &remote::SavedMachine,
    id: &str,
    title: &str,
    status: Option<&gentle_core::remote_machines::SessionStatus>,
    cx: &App,
) -> Div {
    let at = remote::SessionRef {
        machine: machine.fingerprint.clone(),
        machine_name: machine.name.clone(),
        session: id.to_string(),
        title: title.to_string(),
    };
    h_flex()
        .pl_4()
        .py_0p5()
        .gap_2()
        .child(
            Icon::new(IconName::MessageSquare)
                .xsmall()
                .text_color(ui::muted()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_xs()
                .text_color(ui::fg())
                .child(title.to_string()),
        )
        .children(status.map(|status| {
            let detail: SharedString = status.detail.clone().into();
            div()
                .id(SharedString::from(format!(
                    "remote-session-status-{}-{}",
                    ix.0, ix.1
                )))
                .flex_none()
                .text_xs()
                .text_color(remote::status_color(status.tone))
                .tooltip(move |window, cx| {
                    gpui_kit::component::tooltip::Tooltip::new(detail.clone()).build(window, cx)
                })
                .child(status.short.clone())
        }))
        .child(
            Button::new(SharedString::from(format!(
                "remote-open-session-{}-{}",
                ix.0, ix.1
            )))
            .ghost()
            .xsmall()
            .flex_none()
            .icon(Icon::new(IconName::ExternalLink))
            .label(language::text(cx, "settings.remote.machines.open"))
            .tooltip(language::text(cx, "settings.remote.machines.open_tip"))
            .on_click(move |_, window, cx| {
                window.dispatch_action(Box::new(remote::OpenSession(at.clone())), cx)
            }),
        )
}

/// A device asking to pair: its name, the code it shows, and Confirm or
/// Deny, which never yield.
fn pairing_request(request: &pi_rpc::remote::PairingRequest, cx: &App) -> Div {
    let (confirm, deny) = (request.key.clone(), request.key.clone());
    v_flex()
        .mt_3()
        .p_3()
        .gap_2()
        .rounded_lg()
        .bg(ui::well())
        .child(
            div().text_sm().text_color(ui::fg()).child(
                language::text(cx, "settings.remote.pair.asks").replace("{}", &request.name),
            ),
        )
        .child(
            div()
                .font_family(ui::mono())
                .text_size(ui::code_rems(20.))
                .text_color(ui::fg())
                .child(request.code.clone()),
        )
        .child(
            div()
                .text_xs()
                .text_color(ui::muted())
                .child(language::text(cx, "settings.remote.pair.confirm_hint")),
        )
        .child(
            h_flex()
                .gap_2()
                .child(
                    Button::new("remote-confirm-device")
                        .primary()
                        .small()
                        .icon(Icon::new(IconName::Check))
                        .label(language::text(cx, "settings.remote.pair.confirm"))
                        .on_click(move |_, _, cx| remote::decide(&confirm, true, cx)),
                )
                .child(
                    Button::new("remote-deny-device")
                        .ghost()
                        .small()
                        .icon(Icon::new(IconName::X))
                        .label(language::text(cx, "settings.remote.pair.deny"))
                        .on_click(move |_, _, cx| remote::decide(&deny, false, cx)),
                ),
        )
}

/// A status line under a control: an icon and wrapping text in `color`.
fn status_line(icon: IconName, color: Hsla, text: String) -> Div {
    h_flex()
        .pt_2()
        .gap_2()
        .items_start()
        .text_xs()
        .text_color(color)
        .child(Icon::new(icon).xsmall().flex_none())
        .child(div().flex_1().min_w_0().child(text))
}
