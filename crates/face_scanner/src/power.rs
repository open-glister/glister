// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Whether the computer runs on battery, so the scanner can pause.
//!
//! UPower's `OnBattery` property is the desktop's own answer: GNOME's
//! battery indicator shows it, and UPower already weighs every supply
//! (mains, USB-C power delivery, UPS). It is read with one synchronous
//! D-Bus call, which needs no GLib main loop on the scanner's thread; the
//! scanner polls it every few seconds. Without UPower (a minimal install,
//! a container), the kernel's power supplies answer instead: on battery
//! when a battery discharges.

use std::fs;
use std::path::Path;

use gio::glib::{Variant, VariantTy};
use gio::prelude::*;

const SYSFS_SUPPLIES: &str = "/sys/class/power_supply";

/// Whether the computer runs on battery now.
pub fn on_battery() -> bool {
    upower_on_battery().unwrap_or_else(|| any_battery_discharging(Path::new(SYSFS_SUPPLIES)))
}

/// UPower's `OnBattery`, or `None` when UPower does not answer.
fn upower_on_battery() -> Option<bool> {
    let bus = gio::bus_get_sync(gio::BusType::System, gio::Cancellable::NONE).ok()?;
    let reply = bus
        .call_sync(
            Some("org.freedesktop.UPower"),
            "/org/freedesktop/UPower",
            "org.freedesktop.DBus.Properties",
            "Get",
            Some(&("org.freedesktop.UPower", "OnBattery").to_variant()),
            Some(VariantTy::new("(v)").expect("valid type string")),
            gio::DBusCallFlags::NONE,
            1000,
            gio::Cancellable::NONE,
        )
        .ok()?;
    reply
        .child_value(0)
        .as_variant()
        .as_ref()
        .and_then(Variant::get)
}

/// Whether a battery among the supplies in `directory` discharges. A
/// computer without a battery never does.
fn any_battery_discharging(directory: &Path) -> bool {
    let Ok(supplies) = fs::read_dir(directory) else {
        return false;
    };
    supplies.flatten().any(|supply| {
        let read = |name: &str| fs::read_to_string(supply.path().join(name)).unwrap_or_default();
        read("type").trim() == "Battery" && read("status").trim() == "Discharging"
    })
}

#[cfg(test)]
mod tests {
    use super::any_battery_discharging;

    #[test]
    fn a_discharging_battery_means_battery_power() {
        let root = tempfile::tempdir().expect("temporary folder");
        let supply = |name: &str, kind: &str, status: Option<&str>| {
            let folder = root.path().join(name);
            std::fs::create_dir(&folder).expect("supply folder");
            std::fs::write(folder.join("type"), format!("{kind}\n")).expect("type");
            if let Some(status) = status {
                std::fs::write(folder.join("status"), format!("{status}\n")).expect("status");
            }
        };
        assert!(!any_battery_discharging(root.path()), "no supply at all");
        supply("AC", "Mains", None);
        supply("BAT0", "Battery", Some("Charging"));
        assert!(!any_battery_discharging(root.path()));
        std::fs::write(root.path().join("BAT0/status"), "Discharging\n").expect("status");
        assert!(any_battery_discharging(root.path()));
        assert!(!any_battery_discharging(&root.path().join("missing")));
    }
}
