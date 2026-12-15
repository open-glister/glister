// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The application's CSS, its own icons, and the desktop's accent colour.
//!
//! The icons the theme lacks (the favourite's heart) are bundled into the
//! binary (`resources/`, built by `build.rs`) and join the icon theme, so
//! they are recoloured as the theme's symbolic icons are.
//!
//! The stylesheet takes every colour from the theme, so it works in light
//! and dark alike; GTK follows the desktop's colour scheme itself. GTK's
//! own theme does not follow the desktop's accent colour, so this module
//! reads it from GNOME's interface settings and defines it as
//! `@glister_accent_bg_color` and `@glister_accent_fg_color` for the
//! stylesheet, and redefines it when the setting changes. Without that
//! setting, they are the theme's selection colours.

use std::cell::RefCell;

use gtk::{gdk, gio, prelude::*};

/// Where the bundled resources' icons are, as hicolor subfolders.
const ICONS_PATH: &str = "/io/github/open_glister/glister/icons";

const INTERFACE_SCHEMA: &str = "org.gnome.desktop.interface";
const ACCENT_COLOR_KEY: &str = "accent-color";

thread_local! {
    /// The accent's settings and stylesheet, kept alive for the process.
    static ACCENT: RefCell<Option<(gio::Settings, gtk::CssProvider)>> = const { RefCell::new(None) };
}

/// Install the stylesheet, the icons and the accent colour on the default
/// display.
pub fn install() {
    let Some(display) = gdk::Display::default() else {
        return;
    };
    // Once per process: tests install the style for each window, and a
    // provider added stays on the display, which would then resolve every
    // style through each copy.
    static INSTALLED: std::sync::Once = std::sync::Once::new();
    INSTALLED.call_once(|| install_on(&display));
}

fn install_on(display: &gdk::Display) {
    gio::resources_register_include!("glister.gresource").expect("the bundled resources are valid");
    gtk::IconTheme::for_display(display).add_resource_path(ICONS_PATH);
    let accent = gtk::CssProvider::new();
    let settings = accent_settings();
    accent.load_from_string(&accent_css(
        settings
            .as_ref()
            .map(|settings| settings.string(ACCENT_COLOR_KEY)),
    ));
    gtk::style_context_add_provider_for_display(
        display,
        &accent,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
    let stylesheet = gtk::CssProvider::new();
    stylesheet.load_from_string(include_str!("style.css"));
    gtk::style_context_add_provider_for_display(
        display,
        &stylesheet,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );

    let Some(settings) = settings else {
        return;
    };
    let provider = accent.clone();
    settings.connect_changed(Some(ACCENT_COLOR_KEY), move |settings, _| {
        provider.load_from_string(&accent_css(Some(settings.string(ACCENT_COLOR_KEY))));
    });
    ACCENT.with(|cell| cell.replace(Some((settings, accent))));
}

/// The interface settings holding the accent colour, if installed. The
/// key arrived in gsettings-desktop-schemas 47; reading it from an older
/// schema aborts, so such a schema counts as absent.
fn accent_settings() -> Option<gio::Settings> {
    let schema = gio::SettingsSchemaSource::default()?
        .lookup(INTERFACE_SCHEMA, true)
        .filter(|schema| schema.has_key(ACCENT_COLOR_KEY))?;
    Some(gio::Settings::new_full(
        &schema,
        gio::SettingsBackend::NONE,
        None,
    ))
}

/// GNOME's accent colours, as libadwaita draws them: background, then
/// the text drawn over it.
fn accent_colors(name: &str) -> (&'static str, &'static str) {
    match name {
        "teal" => ("#2190a4", "#ffffff"),
        "green" => ("#3a944a", "#ffffff"),
        "yellow" => ("#c88800", "#000000"),
        "orange" => ("#ed5b00", "#ffffff"),
        "red" => ("#e62d42", "#ffffff"),
        "pink" => ("#d56199", "#ffffff"),
        "purple" => ("#9141ac", "#ffffff"),
        "slate" => ("#6f8396", "#ffffff"),
        _ => ("#3584e4", "#ffffff"),
    }
}

/// The accent's colour definitions, from the desktop's accent name or
/// the theme's selection colours without one.
fn accent_css(name: Option<impl AsRef<str>>) -> String {
    let (background, foreground) = match &name {
        Some(name) => accent_colors(name.as_ref()),
        None => ("@theme_selected_bg_color", "@theme_selected_fg_color"),
    };
    format!(
        "@define-color glister_accent_bg_color {background};\n\
         @define-color glister_accent_fg_color {foreground};\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_desktop_accent_defines_the_accent_colours() {
        let css = accent_css(Some("green"));
        assert!(css.contains("@define-color glister_accent_bg_color #3a944a;"));
        assert!(css.contains("@define-color glister_accent_fg_color #ffffff;"));
        assert!(accent_css(Some("unknown")).contains("#3584e4"));
    }

    #[test]
    fn without_a_desktop_accent_the_theme_selection_is_used() {
        let css = accent_css(None::<&str>);
        assert!(css.contains("@theme_selected_bg_color"));
        assert!(!css.contains('#'), "no hard-coded colour: {css}");
    }

    /// Every colour in the stylesheet comes from the theme or the accent,
    /// or is black or white over a photo, which reads the same in both
    /// themes.
    #[test]
    fn the_stylesheet_hard_codes_no_palette() {
        let css = include_str!("style.css");
        assert!(!css.contains('#'), "hex colour in the stylesheet");
        for function in ["rgb(", "rgba(", "hsl("] {
            assert!(!css.contains(function), "{function} in the stylesheet");
        }
    }
}
