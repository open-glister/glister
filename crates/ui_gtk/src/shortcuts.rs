// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Every keyboard shortcut, in one table, [`SECTIONS`]: it registers the
//! keys ([`controller`]) and lists them in the "Keyboard Shortcuts" window
//! ([`show`]), so the list cannot drift from the keys.
//!
//! A shortcut runs a [`Command`]; where the command works (the window, a
//! timeline, the viewer) decides which widget its controller is on. To add
//! a shortcut: a command, its row in the table, then what it does where
//! that scope's controller is made.
//!
//! The keys follow GNOME's conventions: Ctrl+? lists them, Ctrl+, opens
//! the settings, Ctrl+F searches, F9 shows or hides the sidebar, F10 opens
//! the main menu.
//! The date's, the export's and Ctrl+T to tag are Shotwell's, as are Ctrl+I to import
//! and Ctrl+R and Shift+Ctrl+R to rotate.
//!
//! The table holds keys only. The wheel's gestures (Shift + scroll to
//! straighten in the crop mode, Alt + scroll to turn under the Edit card)
//! and the fingers' (two turning on the viewer's picture turn it) are told
//! by the tooltips of their controls.

use std::rc::Rc;

use gtk::{glib, prelude::*};

use crate::layout::Step;

/// What a shortcut does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    ShowShortcuts,
    MainMenu,
    Settings,
    ImportFolder,
    Paste,
    ToggleSidebar,
    Search,
    Back,
    Undo,
    Redo,
    Quit,
    Open,
    ContextMenu,
    /// Shift with a key that moves: the selection grows or shrinks to
    /// where the step lands.
    Extend(Step),
    SelectAll,
    SelectNone,
    Copy,
    ChangeDate,
    SetPlace,
    Export,
    Print,
    Favourite,
    AddTag,
    Edit,
    AutoCrop,
    RotateLeft,
    RotateRight,
    Delete,
    Previous,
    Next,
    First,
    Last,
    Slideshow,
    PlayPause,
}

/// Where a command works, which decides the widget its controller is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    /// Anywhere in the main window, before the widget with the focus (the
    /// sidebar's list would take Ctrl+A), except in a text field, which
    /// keeps its keys.
    Window,
    /// Anywhere in the main window, after the widget with the focus: an
    /// open menu or popover takes Esc first, to close itself.
    WindowAfterFocus,
    /// A timeline, on the picture with the focus or under the pointer.
    Timeline,
    /// Where a menu opens: a timeline, as [`Scope::Timeline`], or the
    /// sidebar's row with the focus.
    Menu,
    /// The viewer.
    Viewer,
}

impl Command {
    pub fn scope(self) -> Scope {
        match self {
            Command::Back => Scope::WindowAfterFocus,
            Command::Open | Command::Extend(_) => Scope::Timeline,
            Command::ContextMenu => Scope::Menu,
            Command::Previous
            | Command::Next
            | Command::First
            | Command::Last
            | Command::PlayPause => Scope::Viewer,
            _ => Scope::Window,
        }
    }
}

/// One row of the table.
pub struct Shortcut {
    pub command: Command,
    /// What the window lists it as.
    pub title: &'static str,
    /// The keys, as GTK accelerators: any of them runs the command.
    pub keys: &'static [&'static str],
}

/// A titled group of rows, as the window lists them.
pub struct Section {
    pub title: &'static str,
    pub shortcuts: &'static [Shortcut],
}

const fn row(command: Command, title: &'static str, keys: &'static [&'static str]) -> Shortcut {
    Shortcut {
        command,
        title,
        keys,
    }
}

/// Every shortcut, in the order the window lists them.
pub const SECTIONS: &[Section] = &[
    Section {
        title: "General",
        shortcuts: &[
            row(
                Command::ShowShortcuts,
                "Keyboard shortcuts",
                &["<Control>question"],
            ),
            row(Command::MainMenu, "Main menu", &["F10"]),
            row(Command::Settings, "Settings", &["<Control>comma"]),
            row(
                Command::ImportFolder,
                "Import from a folder",
                &["<Control>i"],
            ),
            row(
                Command::Paste,
                "Import the files copied in another application",
                &["<Control>v"],
            ),
            row(Command::ToggleSidebar, "Show or hide the sidebar", &["F9"]),
            row(Command::Search, "Search", &["<Control>f"]),
            row(
                Command::Back,
                "Clear the selection, else go back",
                &["Escape"],
            ),
            row(Command::Undo, "Undo", &["<Control>z"]),
            row(Command::Redo, "Redo", &["<Shift><Control>z"]),
            row(Command::Quit, "Quit", &["<Control>q"]),
        ],
    },
    Section {
        title: "Pictures",
        shortcuts: &[
            row(Command::Open, "Open the picture", &["Return", "KP_Enter"]),
            row(
                Command::ContextMenu,
                "The menu of the picture, or of the sidebar's row",
                &["Menu", "<Shift>F10"],
            ),
            row(
                Command::Extend(Step::Left),
                "Extend the selection to the picture before",
                &["<Shift>Left"],
            ),
            row(
                Command::Extend(Step::Right),
                "Extend the selection to the picture after",
                &["<Shift>Right"],
            ),
            row(
                Command::Extend(Step::Up),
                "Extend the selection by a row, upwards",
                &["<Shift>Up"],
            ),
            row(
                Command::Extend(Step::Down),
                "Extend the selection by a row, downwards",
                &["<Shift>Down"],
            ),
            row(
                Command::Extend(Step::PageUp),
                "Extend the selection by a page, upwards",
                &["<Shift>Page_Up"],
            ),
            row(
                Command::Extend(Step::PageDown),
                "Extend the selection by a page, downwards",
                &["<Shift>Page_Down"],
            ),
            row(
                Command::Extend(Step::First),
                "Extend the selection to the first picture",
                &["<Shift>Home"],
            ),
            row(
                Command::Extend(Step::Last),
                "Extend the selection to the last picture",
                &["<Shift>End"],
            ),
            row(Command::SelectAll, "Select all", &["<Control>a"]),
            row(Command::SelectNone, "Select none", &["<Shift><Control>a"]),
            row(Command::Copy, "Copy the original files", &["<Control>c"]),
            row(Command::ChangeDate, "Change date", &["<Shift><Control>d"]),
            row(Command::SetPlace, "Set place", &["<Shift><Control>p"]),
            row(Command::Export, "Export", &["<Shift><Control>e"]),
            row(Command::Print, "Print", &["<Control>p"]),
            row(
                Command::Favourite,
                "Add to or remove from favourites",
                &["<Control>d"],
            ),
            // Shotwell's, for its "Add Tags…".
            row(Command::AddTag, "Add a tag", &["<Control>t"]),
            row(
                Command::Edit,
                "Edit the photo, or trim the video",
                &["<Control>e"],
            ),
            row(
                Command::AutoCrop,
                "Crop and straighten the photo automatically",
                &["<Shift><Control>c"],
            ),
            // Shotwell's too.
            row(Command::RotateRight, "Rotate right", &["<Control>r"]),
            row(Command::RotateLeft, "Rotate left", &["<Shift><Control>r"]),
            row(
                Command::Delete,
                "Move to Trash; in the Trash, delete permanently; on an album or a tag in \
                 the sidebar, delete it",
                &["Delete"],
            ),
        ],
    },
    Section {
        title: "Viewer",
        shortcuts: &[
            row(Command::Previous, "Previous picture", &["Left", "Page_Up"]),
            row(Command::Next, "Next picture", &["Right", "Page_Down"]),
            row(Command::First, "First picture", &["Home"]),
            row(Command::Last, "Last picture", &["End"]),
            row(
                Command::PlayPause,
                "Play or pause the video or the slideshow, or play a Motion Photo",
                &["space"],
            ),
        ],
    },
    // The viewer's arrows and Esc work in a slideshow too.
    Section {
        title: "Slideshow",
        shortcuts: &[row(Command::Slideshow, "Play a slideshow", &["F5"])],
    },
];

/// Every row of the table.
pub fn all() -> impl Iterator<Item = &'static Shortcut> {
    SECTIONS.iter().flat_map(|section| section.shortcuts)
}

/// The trigger for `keys`: any of them.
pub fn trigger(keys: &[&str]) -> Option<gtk::ShortcutTrigger> {
    gtk::ShortcutTrigger::parse_string(&keys.join("|"))
}

/// The first key of `command`, for a menu entry to show.
pub fn accel(command: Command) -> Option<&'static str> {
    all()
        .find(|shortcut| shortcut.command == command)
        .and_then(|shortcut| shortcut.keys.first().copied())
}

/// `text` followed by the first key of `command`, for a tooltip:
/// "Rotate right (Ctrl+R)".
pub fn with_key(text: &str, command: Command) -> String {
    let label = accel(command)
        .and_then(gtk::accelerator_parse)
        .map(|(keyval, modifiers)| gtk::accelerator_get_label(keyval, modifiers));
    match label {
        Some(label) => format!("{text} ({label})"),
        None => text.to_owned(),
    }
}

/// Whether a text field has the focus in `widget`'s window.
fn typing(widget: &gtk::Widget) -> bool {
    widget
        .root()
        .and_then(|root| root.focus())
        .and_downcast::<gtk::Editable>()
        .is_some_and(|field| field.is_editable())
}

/// A controller with the shortcuts of `scope`, which runs `run` with
/// their command; `run` says whether it took the key, else the key goes
/// on to the other widgets.
pub fn controller(
    scope: Scope,
    run: impl Fn(Command) -> bool + 'static,
) -> gtk::ShortcutController {
    let controller = gtk::ShortcutController::new();
    if scope == Scope::Window {
        controller.set_propagation_phase(gtk::PropagationPhase::Capture);
    }
    let run = Rc::new(run);
    for shortcut in all().filter(|shortcut| shortcut.command.scope() == scope) {
        let (run, command) = (Rc::clone(&run), shortcut.command);
        controller.add_shortcut(gtk::Shortcut::new(
            trigger(shortcut.keys),
            Some(gtk::CallbackAction::new(move |widget, _| {
                if scope == Scope::Window && typing(widget) {
                    return glib::Propagation::Proceed;
                }
                if run(command) {
                    glib::Propagation::Stop
                } else {
                    glib::Propagation::Proceed
                }
            })),
        ));
    }
    controller
}

/// A key as a key cap: "Shift+Ctrl+D".
fn key_cap(key: &str) -> gtk::Label {
    let text = gtk::accelerator_parse(key)
        .map(|(keyval, modifiers)| gtk::accelerator_get_label(keyval, modifiers));
    let label = gtk::Label::new(text.as_deref());
    label.add_css_class("keycap");
    label
}

/// Opens the "Keyboard Shortcuts" window over `parent`, listing
/// [`SECTIONS`]. Esc closes it.
pub fn show(parent: &gtk::Window) {
    let window = gtk::Window::builder()
        .title("Keyboard Shortcuts")
        .modal(true)
        .transient_for(parent)
        .destroy_with_parent(true)
        .resizable(false)
        .build();
    window.set_titlebar(Some(&gtk::HeaderBar::new()));

    let content = gtk::Box::new(gtk::Orientation::Vertical, 18);
    content.set_margin_top(18);
    content.set_margin_bottom(18);
    content.set_margin_start(18);
    content.set_margin_end(18);
    for section in SECTIONS {
        let title = gtk::Label::new(Some(section.title));
        title.add_css_class("settings-title");
        title.set_xalign(0.0);
        let rows = gtk::Grid::new();
        rows.set_row_spacing(8);
        rows.set_column_spacing(24);
        for (position, shortcut) in section.shortcuts.iter().enumerate() {
            let name = gtk::Label::new(Some(shortcut.title));
            name.set_xalign(0.0);
            name.set_hexpand(true);
            let keys = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            keys.set_halign(gtk::Align::End);
            for key in shortcut.keys {
                keys.append(&key_cap(key));
            }
            rows.attach(&name, 0, position as i32, 1, 1);
            rows.attach(&keys, 1, position as i32, 1, 1);
        }
        let group = gtk::Box::new(gtk::Orientation::Vertical, 8);
        group.append(&title);
        group.append(&rows);
        content.append(&group);
    }
    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_width(true)
        .propagate_natural_height(true)
        .max_content_height(600)
        .child(&content)
        .build();
    window.set_child(Some(&scroller));

    let escape = gtk::ShortcutController::new();
    escape.add_shortcut(gtk::Shortcut::new(
        gtk::ShortcutTrigger::parse_string("Escape"),
        Some(gtk::NamedAction::new("window.close")),
    ));
    window.add_controller(escape);
    window.present();
}
