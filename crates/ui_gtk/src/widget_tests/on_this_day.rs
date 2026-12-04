// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! On this day: what was captured on today's month and day in earlier
//! years, newest first, a section per year, without the Trash, undated
//! items or this year's; the sidebar's row shows only while there are
//! some, and both follow the timeline.

use std::{rc::Rc, time::Duration};

use gtk::prelude::*;

use super::{
    NONE, SmallLibrary, choose_in_sidebar, click, descendants, generate_items, header_title,
    ids_of, label_shown, press_shortcut, run_for, section_titles, shown_timeline, sidebar_count,
    small_window,
};
use crate::{
    days,
    source::{CivilDateTime, LocalDateTime, TimelineItem},
};

/// Today's date `years` years ago at `hour`. Whole leap cycles back keep
/// 29 February a day of its own when the tests run on one.
fn years_ago(years: i32, hour: u32) -> LocalDateTime {
    let today = days::today().civil();
    LocalDateTime::from_civil(CivilDateTime {
        year: today.year - years,
        hour,
        ..today
    })
}

/// `items`, captured at `times` (`None`: undated), newest first as the
/// timeline orders them.
fn captured_at(mut items: Vec<TimelineItem>, times: &[Option<LocalDateTime>]) -> Vec<TimelineItem> {
    for (item, time) in items.iter_mut().zip(times) {
        item.dated = time.is_some();
        // An undated item sits at its import time: the same day, here.
        item.captured_at = time.unwrap_or(years_ago(4, 15));
    }
    items.sort_by_key(|item| std::cmp::Reverse((item.captured_at, item.id)));
    items
}

/// Whether the sidebar shows the row named `name`.
pub(super) fn row_shown(root: &gtk::Widget, name: &str) -> bool {
    descendants::<gtk::ListBoxRow>(root).into_iter().any(|row| {
        row.is_visible()
            && row.has_css_class("sidebar-row")
            && descendants::<gtk::Label>(row.upcast_ref())
                .iter()
                .any(|label| label.label() == name)
    })
}

#[gtk::test]
fn on_this_day_shows_earlier_years_newest_first_without_the_trash() {
    let day_after = LocalDateTime(years_ago(4, 12).0 + 86_400);
    let items = captured_at(
        generate_items(7, 7),
        &[
            Some(years_ago(4, 20)),
            Some(years_ago(4, 8)),
            Some(years_ago(8, 12)),
            // This year's, the next day's, and an undated one.
            Some(years_ago(0, 0)),
            Some(day_after),
            None,
            Some(years_ago(12, 23)),
        ],
    );
    let id = |time: LocalDateTime| {
        items
            .iter()
            .find(|item| item.dated && item.captured_at == time)
            .expect("the item")
            .id
    };
    let (latest, morning, older, oldest) = (
        id(years_ago(4, 20)),
        id(years_ago(4, 8)),
        id(years_ago(8, 12)),
        id(years_ago(12, 23)),
    );
    let library = Rc::new(SmallLibrary::new(items));
    let (window, root) = small_window(Rc::clone(&library));
    assert_eq!(library.days_asked.borrow().last(), Some(&days::today()));
    assert_eq!(sidebar_count(&root, "On this day"), "4");

    choose_in_sidebar(&root, "On this day");

    assert_eq!(header_title(&root), "On this day");
    let view = shown_timeline(&root);
    assert_eq!(ids_of(&view), [latest, morning, older, oldest]);
    let month = years_ago(0, 0).civil().month;
    assert_eq!(
        section_titles(&view),
        [4, 8, 12].map(|years| crate::format::month_title(years_ago(years, 0).civil().year, month))
    );
    // Deleted, it leaves the page and the count.
    click(&view, 0, NONE);
    assert!(press_shortcut(&window, "Delete"));
    run_for(Duration::from_millis(50));
    assert_eq!(ids_of(&view), [morning, older, oldest]);
    assert_eq!(sidebar_count(&root, "On this day"), "3");
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn on_this_day_shows_only_while_the_timeline_has_some() {
    let others = generate_items(3, 7);
    let away = |items: &[TimelineItem]| {
        let day_before = LocalDateTime(years_ago(2, 12).0 - 86_400);
        captured_at(
            items.to_vec(),
            &[Some(day_before), None, Some(years_ago(0, 1))],
        )
    };
    let library = Rc::new(SmallLibrary::new(away(&others)));
    let (window, root) = small_window(Rc::clone(&library));
    assert!(!row_shown(&root, "On this day"));

    // A date set to the day, two years back: the row comes.
    library.reload(captured_at(
        others.clone(),
        &[Some(years_ago(2, 12)), None, Some(years_ago(0, 1))],
    ));
    run_for(Duration::from_millis(50));
    assert!(row_shown(&root, "On this day"));
    assert_eq!(sidebar_count(&root, "On this day"), "1");
    choose_in_sidebar(&root, "On this day");
    assert_eq!(ids_of(&shown_timeline(&root)), [others[0].id]);

    // Set back: the page says so, and the row goes.
    library.reload(away(&others));
    run_for(Duration::from_millis(50));
    assert!(label_shown(&root, "Nothing from this day"));
    assert!(!row_shown(&root, "On this day"));
    window.close();
    run_for(Duration::from_millis(50));
}
