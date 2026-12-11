//! A tab whose session its server put to sleep.
//!
//! A sleeping session has no agent of its own: its conversation stays, it
//! stays listed, and any message a client delivers starts the agent again
//! (`docs/integrations.md`, Hibernation). So the tab may not ask it anything
//! on its own — a poll, a pump, a read a screen wanted, a follow-up to an
//! event — and only the person wakes it: writing to it, answering it, or
//! showing its tab. What the tab may send of itself is
//! [`gentle_core::hibernation::Sleep`], and what it says while it sleeps.

use std::time::Duration;

use gpui_kit::*;
use serde_json::json;

use super::SessionView;
use gentle_core::hibernation::Sleep;

impl SessionView {
    /// The server session this tab follows, when it follows one: the machine
    /// whose connection carries it, and its id there. A tab with an agent
    /// process of its own (this computer's, a WSL distro's, a container's)
    /// follows none, and nothing sleeps it.
    fn served_session(&self) -> Option<(&str, &str)> {
        match (&self.remote, &self.served) {
            (Some(at), _) => Some((at.machine.as_str(), at.session.as_str())),
            (None, Some(served)) => {
                Some((gentle_core::remote_machines::THIS_MACHINE, served.as_str()))
            }
            (None, None) => None,
        }
    }

    /// Whether the session is asleep, as its server last listed it: no agent
    /// of its own runs, and a message of this tab would start one.
    pub(crate) fn listed_asleep(&self, cx: &App) -> bool {
        self.served_session()
            .is_some_and(|(machine, session)| crate::features::remote::asleep(machine, session, cx))
    }

    /// Take what the server last listed of the session: asleep, or awake.
    /// Only changes reach the view; a listed wake settles the ask this tab
    /// had on its way.
    pub(crate) fn set_asleep(&mut self, asleep: bool, cx: &mut Context<Self>) {
        if self.asleep == asleep {
            return;
        }
        self.asleep = asleep;
        self.waking = None;
        cx.notify();
    }

    /// How the session stands for what this tab may ask of itself, and for
    /// what it says under the conversation.
    pub(crate) fn sleep(&self) -> Sleep {
        Sleep::listed(self.asleep.then_some(true), self.waking.is_some())
    }

    /// Whether a request the tab makes on its own — a poll, a pump, a read a
    /// screen asked for, a follow-up to what the backend said — may be sent.
    pub(crate) fn asks_on_its_own(&self) -> bool {
        self.sleep().asks_on_its_own()
    }

    /// Once a frame, from the workspace: take what the session's machine last
    /// listed of it, and, while the conversation is on screen, wake it. Only
    /// changes send anything, so a sleeping session is woken once per show
    /// and never asked anything else.
    pub(crate) fn sync_sleep(&mut self, on_screen: bool, cx: &mut Context<Self>) {
        let asleep = self.listed_asleep(cx);
        self.set_asleep(asleep, cx);
        if !asleep || !on_screen {
            self.wake_asked = false;
        }
        if !on_screen {
            return;
        }

        if self.reconnecting {
            // The connection may still be down, or the normal reattach
            // may already be awaiting its snapshot. Only send an attach
            // if the reconnect deliberately left this follower out.
            if let Some((machine, session)) = self.served_session() {
                let attached = crate::features::remote::attach_deferred(machine, session, cx);
                if attached && asleep {
                    self.start_waking(cx);
                }
            }
            return;
        }

        if !self.wake_asked && self.sleep().wakes_on_show() {
            self.ask_to_wake(cx);
        }
    }

    /// Keep a silent relay from leaving the wake indicator on indefinitely.
    /// The last listing and the once-per-show gate still apply after expiry.
    fn start_waking(&mut self, cx: &mut Context<Self>) -> u64 {
        const WAKE_WAIT: Duration = Duration::from_secs(30);

        self.wake_attempt += 1;
        let attempt = self.wake_attempt;
        self.wake_asked = true;
        self.waking = Some(attempt);
        let deadline = cx.background_executor().timer(WAKE_WAIT);
        cx.spawn(async move |this, cx| {
            deadline.await;
            let _ = this.update(cx, |this, cx| {
                if this.waking == Some(attempt) {
                    this.waking = None;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
        attempt
    }

    /// Ask the session to wake: any request the server delivers starts its
    /// agent again, so the cheapest one the app reads — the state it already
    /// knows how to apply — is what asks.
    fn ask_to_wake(&mut self, cx: &mut Context<Self>) {
        if self.link().is_none() {
            return;
        }
        let attempt = self.start_waking(cx);
        self.request(json!({"type": "get_state"}), cx, move |this, result, _| {
            if this.wake_attempt != attempt {
                return;
            }
            this.waking = None;
            // RemoteSession fails pending requests when it loses the link,
            // possibly before the view handles its Reconnecting event.
            if result.as_ref().is_err_and(|error| {
                error.to_string() == "the connection to the other machine was lost"
            }) {
                return;
            }
            if let Some(state) = this.report(result) {
                this.apply_state(&state);
            }
        });
    }
}
