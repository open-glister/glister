// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The devices photos are imported from, as the sidebar lists them: the
//! phones, cameras, memory cards and USB drives connected. The application
//! implements [`DeviceSource`] over GIO's volume monitor; tests give a
//! list of their own, as no real device may be touched there.

use crate::source::LocalFuture;

/// A device, as long as it stays connected.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DeviceId(pub u64);

/// What a device is, for its icon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceKind {
    Phone,
    Camera,
    /// A memory card or a USB drive.
    Drive,
}

/// A device connected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    pub id: DeviceId,
    pub name: String,
    pub kind: DeviceKind,
}

/// The devices connected, followed as they come and go. Listing them only
/// asks the system which are there: their files are read by an import,
/// off the main thread.
pub trait DeviceSource {
    /// The devices connected now, in the order to list them.
    fn devices(&self) -> Vec<Device>;

    /// Calls `changed` each time a device is connected, removed or changed.
    fn connect_changed(&self, changed: Box<dyn Fn()>);

    /// Where the files of `device` lie, as a URI, once it is mounted: a
    /// device not mounted yet is mounted first.
    fn open(&self, device: DeviceId) -> LocalFuture<Result<String, String>>;

    /// Ejects `device`, or unmounts it where it cannot be ejected, for it
    /// to be unplugged; or says why not.
    fn eject(&self, device: DeviceId) -> LocalFuture<Result<(), String>>;
}
