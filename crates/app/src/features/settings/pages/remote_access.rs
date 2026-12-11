//! Remote access: the machines this computer reaches first; then, under
//! Share this machine, this machine as a host, pairing a device and the
//! devices paired with it, whether it is reachable from the tailnet and,
//! while it is the host, its notifications.

use gpui_kit::component::v_flex;
use gpui_kit::*;

use super::super::SettingsView;
use crate::shared::{language, ui};

pub(super) fn render(view: &SettingsView, cx: &mut Context<SettingsView>) -> Div {
    v_flex()
        .gap_3()
        .child(view.remote_close_section(cx))
        .child(view.remote_machines_section(cx))
        .child(div().pt_3().child(ui::section_label(language::text(
            cx,
            "settings.remote.share",
        ))))
        .child(view.remote_host_section(cx))
        .child(view.remote_pairing_section(cx))
        .child(view.remote_devices_section(cx))
        .child(view.remote_tailnet_section(cx))
        .child(view.remote_notify_section(cx))
}
