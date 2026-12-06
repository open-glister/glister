// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The devices photos are imported from, as GIO's volume monitor sees
//! them: phones (MTP, and iPhones through AFC), cameras (PTP, through
//! gphoto2), and memory cards and USB drives in a removable drive.
//!
//! Listing them only asks the volume monitors, which GVfs runs: no file
//! of a device is read here. GIO wants its monitor on the main thread; it
//! is made at the first listing, which the window asks for once it is up.

use std::{
    cell::{Cell, OnceCell, RefCell},
    rc::Rc,
};

use glister_ui_gtk::{
    device_source::{Device, DeviceId, DeviceKind, DeviceSource},
    source::LocalFuture,
};
use gtk::{gio, prelude::*};

/// What a volume is, from the scheme of its location (`mtp`…) and whether
/// it lies on a removable drive; `None` if it is nothing to import from.
fn device_kind(scheme: Option<&str>, removable_drive: bool) -> Option<DeviceKind> {
    match scheme {
        Some("mtp" | "afc") => Some(DeviceKind::Phone),
        Some("gphoto2") => Some(DeviceKind::Camera),
        _ if removable_drive => Some(DeviceKind::Drive),
        _ => None,
    }
}

fn kind_of(volume: &gio::Volume) -> Option<DeviceKind> {
    let scheme = volume.activation_root().and_then(|root| root.uri_scheme());
    let removable = volume
        .drive()
        .is_some_and(|drive| drive.is_removable() || drive.is_media_removable());
    device_kind(scheme.as_deref(), removable)
}

/// What is told when the devices change.
type Listeners = Rc<RefCell<Vec<Box<dyn Fn()>>>>;

/// The devices GIO's volume monitor finds.
#[derive(Default)]
pub struct VolumeDevices {
    monitor: OnceCell<gio::VolumeMonitor>,
    /// The volumes listed, each with the id it was given when first seen.
    known: RefCell<Vec<(DeviceId, gio::Volume)>>,
    next: Cell<u64>,
    /// Told each time a volume comes, goes or changes.
    changed: Listeners,
}

impl VolumeDevices {
    fn monitor(&self) -> &gio::VolumeMonitor {
        self.monitor.get_or_init(|| {
            let monitor = gio::VolumeMonitor::get();
            let tell = |changed: &Listeners| {
                let changed = Rc::clone(changed);
                move |_: &gio::VolumeMonitor, _: &gio::Volume| {
                    for changed in changed.borrow().iter() {
                        changed();
                    }
                }
            };
            monitor.connect_volume_added(tell(&self.changed));
            monitor.connect_volume_removed(tell(&self.changed));
            monitor.connect_volume_changed(tell(&self.changed));
            monitor
        })
    }
}

impl DeviceSource for VolumeDevices {
    fn devices(&self) -> Vec<Device> {
        let volumes = self.monitor().volumes();
        let mut known = self.known.borrow_mut();
        known.retain(|(_, volume)| volumes.contains(volume));
        let mut devices = Vec::new();
        for volume in volumes {
            let Some(kind) = kind_of(&volume) else {
                continue;
            };
            let id = match known.iter().find(|(_, known)| *known == volume) {
                Some((id, _)) => *id,
                None => {
                    let id = DeviceId(self.next.get());
                    self.next.set(id.0 + 1);
                    known.push((id, volume.clone()));
                    id
                }
            };
            devices.push(Device {
                id,
                name: volume.name().into(),
                kind,
            });
        }
        devices
    }

    fn connect_changed(&self, changed: Box<dyn Fn()>) {
        self.monitor();
        self.changed.borrow_mut().push(changed);
    }

    fn open(&self, device: DeviceId) -> LocalFuture<Result<String, String>> {
        let volume = self
            .known
            .borrow()
            .iter()
            .find(|(id, _)| *id == device)
            .map(|(_, volume)| volume.clone());
        Box::pin(async move {
            let volume = volume.ok_or("The device is no longer connected.")?;
            if volume.get_mount().is_none() {
                // Asks for a passphrase, if any, in a window of its own.
                let operation = gtk::MountOperation::new(None::<&gtk::Window>);
                volume
                    .mount_future(gio::MountMountFlags::NONE, Some(&operation))
                    .await
                    .map_err(|error| format!("Cannot open {}: {error}", volume.name()))?;
            }
            let mount = volume
                .get_mount()
                .ok_or_else(|| format!("Cannot open {}.", volume.name()))?;
            Ok(mount.root().uri().into())
        })
    }

    fn eject(&self, device: DeviceId) -> LocalFuture<Result<(), String>> {
        let volume = self
            .known
            .borrow()
            .iter()
            .find(|(id, _)| *id == device)
            .map(|(_, volume)| volume.clone());
        Box::pin(async move {
            let volume = volume.ok_or("The device is no longer connected.")?;
            let failed =
                |error: gtk::glib::Error| format!("Cannot eject {}: {error}", volume.name());
            // Says which application holds the device, if one does.
            let operation = gtk::MountOperation::new(None::<&gtk::Window>);
            let mount = volume.get_mount();
            let drive = volume.drive();
            // The whole drive, with each of its volumes, where it can be.
            if let Some(drive) = drive.as_ref().filter(|drive| drive.can_eject()) {
                drive
                    .eject_with_operation_future(gio::MountUnmountFlags::NONE, Some(&operation))
                    .await
                    .map_err(failed)
            } else if volume.can_eject() {
                volume
                    .eject_with_operation_future(gio::MountUnmountFlags::NONE, Some(&operation))
                    .await
                    .map_err(failed)
            } else if let Some(mount) = mount.filter(|mount| mount.can_unmount()) {
                mount
                    .unmount_with_operation_future(gio::MountUnmountFlags::NONE, Some(&operation))
                    .await
                    .map_err(failed)?;
                // Another volume of the drive may still be written to.
                let others = drive.is_some_and(|drive| {
                    drive
                        .volumes()
                        .iter()
                        .any(|other| other != &volume && other.get_mount().is_some())
                });
                if others {
                    return Err(format!(
                        "{} is unmounted, but another volume of its drive is still in use: do \
                         not unplug it yet.",
                        volume.name()
                    ));
                }
                Ok(())
            } else if volume.get_mount().is_none() {
                // Nothing of it is in use.
                Ok(())
            } else {
                Err(format!("{} cannot be ejected.", volume.name()))
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phones_cameras_and_removable_drives_are_devices() {
        assert_eq!(device_kind(Some("mtp"), false), Some(DeviceKind::Phone));
        assert_eq!(device_kind(Some("afc"), false), Some(DeviceKind::Phone));
        assert_eq!(
            device_kind(Some("gphoto2"), false),
            Some(DeviceKind::Camera)
        );
        assert_eq!(device_kind(None, true), Some(DeviceKind::Drive));
        // A disk inside the computer, or a network share, is not one.
        assert_eq!(device_kind(None, false), None);
        assert_eq!(device_kind(Some("smb"), false), None);
    }
}
