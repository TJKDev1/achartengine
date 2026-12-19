//! The time zone the windows' charts show times in, which the shell's View names (ADR 0064).

use achart_abi::shell::ZoneLabel;
use achart_core::Timestamp;
use achart_view::{Locale, ZoneOffsets};

use super::Windows;

/// A display time zone: the name a status bar shows, and the UTC offsets the charts' time axes
/// and crosshairs use.
///
/// The engine bundles no zone rules (DESIGN §5), so the app builds the offsets from the OS or a
/// time zone library, for the times its charts show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TimeZone {
    /// Its IANA name, such as `Europe/Berlin`, or `UTC`.
    pub name: String,
    /// Its UTC offsets over time.
    pub offsets: ZoneOffsets,
}

impl TimeZone {
    /// UTC, which the windows show times in until the app sets another zone.
    #[must_use]
    pub fn utc() -> Self {
        Self {
            name: "UTC".into(),
            offsets: ZoneOffsets::UTC,
        }
    }

    /// The zone as a View names it, with its offset at `now`, or its first offset before the
    /// host has stepped.
    pub(super) fn label(&self, now: Option<Timestamp>) -> ZoneLabel {
        let offset = now.map_or(self.offsets.initial_offset_seconds(), |now| {
            self.offsets.offset_seconds_at(now)
        });
        ZoneLabel {
            name: self.name.clone(),
            // The charts write their numbers in the default locale, so the label does too.
            offset: Locale::default().utc_offset(offset),
        }
    }
}

impl Windows {
    /// Shows times in `zone` from now on: every chart's time axis and crosshair on its next
    /// draw, and the zone the shell's next View names, with its offset at the host's last
    /// step. A change of offset, as when clocks go forward, reaches the shell on the first View
    /// after the step it happens in.
    pub fn set_time_zone(&mut self, zone: TimeZone) {
        self.zone = zone;
    }

    /// The zone the windows show times in.
    #[must_use]
    pub fn time_zone(&self) -> &TimeZone {
        &self.zone
    }
}
