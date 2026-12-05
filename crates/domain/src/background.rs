// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! How much of the machine background work may use: the face and theme
//! scan, shrinking heavy pictures and re-encoding heavy videos. Every
//! setting runs at idle CPU and I/O priority; only the number of threads
//! changes. The mapping is Sustain's.

/// "Settings → Background work".
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BackgroundUsage {
    /// One thread.
    Innocuous,
    /// Half the processors, less two for the foreground.
    #[default]
    Balanced,
    /// Every processor, less two for the foreground.
    Aggressive,
}

/// Processors left to the foreground by Balanced and Aggressive.
const HEADROOM: usize = 2;

impl BackgroundUsage {
    /// Threads on a machine of `processors` logical processors: at least
    /// one.
    pub fn threads(self, processors: usize) -> usize {
        let processors = processors.max(1);
        match self {
            Self::Innocuous => 1,
            Self::Balanced => (processors / 2).saturating_sub(HEADROOM).max(1),
            Self::Aggressive => processors.saturating_sub(HEADROOM).max(1),
        }
    }

    /// Threads on this machine.
    pub fn threads_here(self) -> usize {
        self.threads(processors_here())
    }
}

/// Logical processors this process may run on; one if unknown.
pub fn processors_here() -> usize {
    std::thread::available_parallelism().map_or(1, usize::from)
}

#[cfg(test)]
mod tests {
    use super::BackgroundUsage::{Aggressive, Balanced, Innocuous};

    #[test]
    fn each_setting_keeps_the_foreground_its_share() {
        assert_eq!(
            [Innocuous, Balanced, Aggressive].map(|usage| usage.threads(32)),
            [1, 14, 30]
        );
        assert_eq!(
            [Innocuous, Balanced, Aggressive].map(|usage| usage.threads(8)),
            [1, 2, 6]
        );
        assert_eq!(
            [Innocuous, Balanced, Aggressive].map(|usage| usage.threads(2)),
            [1, 1, 1]
        );
        assert_eq!(Aggressive.threads(0), 1);
    }
}
