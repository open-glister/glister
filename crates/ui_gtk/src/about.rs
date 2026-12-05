// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The About window: Glister's version and licence, and the credit the
//! licences of the data it ships ask for (`docs/places.md`).

use gtk::prelude::*;

use crate::APPLICATION_ID;

/// Glister's licence, then the place names' attribution, which CC BY 4.0
/// asks for wherever the place index is distributed. The links stand on
/// lines of their own, so that no punctuation ends up in one.
const LICENCE: &str = "\
Glister is free software: you can redistribute it and/or modify it under the \
terms of the GNU General Public License as published by the Free Software \
Foundation, either version 3 of the License, or (at your option) any later \
version. It is distributed in the hope that it will be useful, but WITHOUT ANY \
WARRANTY; without even the implied warranty of MERCHANTABILITY or FITNESS FOR A \
PARTICULAR PURPOSE.
https://www.gnu.org/licenses/gpl-3.0.html

Place names: GeoNames, licensed under CC BY 4.0. Reduced to names, regions and \
countries and converted to Glister's index.
https://www.geonames.org/
https://creativecommons.org/licenses/by/4.0/";

/// Shows the About window over `parent`.
pub fn show(parent: &gtk::Window) {
    gtk::AboutDialog::builder()
        .transient_for(parent)
        .modal(true)
        .destroy_with_parent(true)
        .program_name("Glister")
        .logo_icon_name(APPLICATION_ID)
        .version(env!("CARGO_PKG_VERSION"))
        .comments("A photo and video library for Linux.")
        .website("https://github.com/open-glister/glister")
        .license(LICENCE)
        .wrap_license(true)
        .build()
        .present();
}
