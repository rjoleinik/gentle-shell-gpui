//! The machine's power state, so animated theme backdrops can do less when
//! it matters: on battery, and in Low Power Mode or battery saver.

/// How the machine is powered now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Power {
    /// Plugged in, or unknown.
    #[default]
    Plugged,
    /// Running on its battery.
    Battery,
    /// The person asked to save power: Low Power Mode (macOS), battery saver
    /// (Windows) or the power-saver profile (Linux).
    Saving,
}

/// The power state now. Cheap enough to poll every few seconds.
pub fn current() -> Power {
    imp::current()
}

#[cfg(target_os = "macos")]
mod imp {
    use super::Power;

    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        /// Seconds of battery left, -2 (`kIOPSTimeRemainingUnlimited`) on
        /// external power, -1 while it's still estimating.
        fn IOPSGetTimeRemainingEstimate() -> f64;
    }

    pub fn current() -> Power {
        if objc2_foundation::NSProcessInfo::processInfo().isLowPowerModeEnabled() {
            return Power::Saving;
        }
        // SAFETY: a plain IOKit query with no arguments or ownership.
        let remaining = unsafe { IOPSGetTimeRemainingEstimate() };
        if remaining == -2. {
            Power::Plugged
        } else {
            Power::Battery
        }
    }
}

#[cfg(windows)]
mod imp {
    use super::Power;
    use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};

    pub fn current() -> Power {
        let mut status = SYSTEM_POWER_STATUS::default();
        // SAFETY: `status` is a valid, writable SYSTEM_POWER_STATUS.
        if unsafe { GetSystemPowerStatus(&mut status) }.is_err() {
            return Power::Plugged;
        }
        match (status.SystemStatusFlag, status.ACLineStatus) {
            (1, _) => Power::Saving,
            (_, 0) => Power::Battery,
            _ => Power::Plugged,
        }
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
mod imp {
    use super::Power;

    /// The firmware's power-saver profile (what GNOME and KDE's power
    /// profiles set) means saving power; a system battery that's
    /// discharging means no mains power.
    pub fn current() -> Power {
        let profile = std::fs::read_to_string("/sys/firmware/acpi/platform_profile");
        if profile.is_ok_and(|p| p.trim() == "low-power") {
            return Power::Saving;
        }
        if discharging(std::path::Path::new("/sys/class/power_supply")) {
            Power::Battery
        } else {
            Power::Plugged
        }
    }

    /// Whether a battery that powers the machine is discharging, among the
    /// supplies in `dir`. A wireless mouse's or keyboard's battery (scope
    /// `Device`) is always discharging and says nothing about mains power:
    /// counting it slowed every scene on a desktop with one.
    fn discharging(dir: &std::path::Path) -> bool {
        let Ok(supplies) = std::fs::read_dir(dir) else {
            return false;
        };
        let read = |dir: &std::path::Path, file: &str| {
            std::fs::read_to_string(dir.join(file)).map(|s| s.trim().to_string())
        };
        supplies.flatten().any(|supply| {
            let dir = supply.path();
            read(&dir, "type").is_ok_and(|t| t == "Battery")
                && !read(&dir, "scope").is_ok_and(|s| s == "Device")
                && read(&dir, "status").is_ok_and(|s| s == "Discharging")
        })
    }

    #[cfg(test)]
    mod tests {
        use super::discharging;

        fn supply(root: &std::path::Path, name: &str, files: &[(&str, &str)]) {
            let dir = root.join(name);
            std::fs::create_dir_all(&dir).unwrap();
            for (file, value) in files {
                std::fs::write(dir.join(file), format!("{value}\n")).unwrap();
            }
        }

        #[test]
        fn a_peripheral_battery_is_not_the_machine_running_on_battery() {
            let root = std::env::temp_dir().join(format!(
                "gentle-power-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            // A desktop: mains, and a wireless mouse running on its battery.
            supply(&root, "AC", &[("type", "Mains"), ("online", "1")]);
            let mouse = [
                ("type", "Battery"),
                ("scope", "Device"),
                ("status", "Discharging"),
            ];
            supply(&root, "hidpp_battery_0", &mouse);
            assert!(!discharging(&root));
            // A laptop's own battery (no scope file) charging, then unplugged.
            supply(
                &root,
                "BAT0",
                &[("type", "Battery"), ("status", "Charging")],
            );
            assert!(!discharging(&root));
            supply(
                &root,
                "BAT0",
                &[("type", "Battery"), ("status", "Discharging")],
            );
            assert!(discharging(&root));
            let _ = std::fs::remove_dir_all(root);
        }
    }
}
