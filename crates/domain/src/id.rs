// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Row identifiers. Each is a positive SQLite rowid, typed so an event id
//! can never be passed where an item id is expected.

macro_rules! row_id {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
        pub struct $name(i64);

        impl $name {
            /// `None` unless `value` is positive, as SQLite rowids are.
            pub const fn new(value: i64) -> Option<Self> {
                if value > 0 { Some(Self(value)) } else { None }
            }

            pub const fn get(self) -> i64 {
                self.0
            }
        }
    };
}

row_id!(
    /// A photo or video in the library.
    MediaItemId
);
row_id!(
    /// An event: a run of items taken close together.
    EventId
);
row_id!(
    /// A user-made album.
    AlbumId
);
row_id!(
    /// A tag.
    TagId
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_positive() {
        assert_eq!(MediaItemId::new(0), None);
        assert_eq!(EventId::new(-1), None);
        assert_eq!(TagId::new(7).map(TagId::get), Some(7));
    }
}
