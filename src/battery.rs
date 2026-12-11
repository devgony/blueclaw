//! Turns the percentage ZMK reports into the charge that is actually left.
//!
//! ZMK derives its percentage from the cell voltage with a straight line
//! (`mv * 2 / 15 - 459`, clamped to 0..=100). A LiPo cell spends most of its
//! discharge near 3.7 V, so that line reads high towards empty: ZMK's 40% is
//! about 3.74 V, which is roughly 20% of the charge.

use std::fmt;
use std::str::FromStr;

/// Which part of the keyboard a battery level belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Source {
    /// The half (or dongle) the host is connected to.
    Central,
    /// A half the central relays, numbered as ZMK numbers its peripherals.
    Peripheral(u8),
}

impl fmt::Display for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Source::Central => f.write_str("central"),
            Source::Peripheral(index) => write!(f, "peripheral{index}"),
        }
    }
}

impl FromStr for Source {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        if text == "central" {
            return Ok(Source::Central);
        }
        text.strip_prefix("peripheral")
            .and_then(|index| index.parse().ok())
            .map(Source::Peripheral)
            .ok_or_else(|| format!("expected `central` or `peripheralN`, got `{text}`"))
    }
}

impl serde::Serialize for Source {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> serde::Deserialize<'de> for Source {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

/// One reading as ZMK reported it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sample {
    /// Unix seconds.
    pub at: u64,
    /// 0..=100, straight from the Battery Level characteristic.
    pub raw: u8,
}

/// Open-circuit voltage (mV) against state of charge (%) of a typical
/// Li-polymer cell after 60 minutes of rest: Maxim/ADI Application Note 4189,
/// table 1.
const LIPO_CURVE: [(u16, u8); 21] = [
    (3306, 0),
    (3675, 5),
    (3687, 10),
    (3710, 15),
    (3741, 20),
    (3762, 25),
    (3775, 30),
    (3784, 35),
    (3793, 40),
    (3806, 45),
    (3821, 50),
    (3841, 55),
    (3884, 60),
    (3918, 65),
    (3945, 70),
    (3975, 75),
    (4008, 80),
    (4045, 85),
    (4086, 90),
    (4129, 95),
    (4177, 100),
];

/// Voltage below which a board stops working reliably, used as 0%.
pub const DEFAULT_CUTOFF_MV: u16 = 3600;
/// Bounds for a configured cutoff: above the curve's own empty point and far
/// enough below full that the rescaled range stays meaningful.
pub const CUTOFF_RANGE_MV: std::ops::RangeInclusive<u16> = 3306..=3900;

/// The voltage ZMK measured for a reported percentage: the middle of the
/// 7.5 mV band that maps to it. `None` at the clamped ends (0 and 100), where
/// the voltage cannot be recovered.
fn millivolts(raw: u8) -> Option<u16> {
    (1..100)
        .contains(&raw)
        .then(|| (u16::from(raw) + 459) * 15 / 2 + 4)
}

fn curve_charge(mv: u16) -> f32 {
    let above = LIPO_CURVE.partition_point(|&(point, _)| point <= mv);
    match (
        above.checked_sub(1).map(|below| LIPO_CURVE[below]),
        LIPO_CURVE.get(above),
    ) {
        (None, _) => 0.0,
        (Some((_, charge)), None) => f32::from(charge),
        (Some((low_mv, low)), Some(&(high_mv, high))) => {
            let along = f32::from(mv - low_mv) / f32::from(high_mv - low_mv);
            f32::from(low) + along * f32::from(high - low)
        }
    }
}

/// Charge left in percent for a ZMK reading, with `cutoff_mv` as empty.
/// `cutoff_mv` must lie in [`CUTOFF_RANGE_MV`].
pub fn corrected(raw: u8, cutoff_mv: u16) -> u8 {
    let Some(mv) = millivolts(raw) else {
        return raw.min(100);
    };
    let empty = curve_charge(cutoff_mv);
    let charge = (curve_charge(mv) - empty) / (100.0 - empty) * 100.0;
    charge.clamp(0.0, 100.0).round() as u8
}

/// A rise this far above the lowest reading since the last charge, held by
/// the next reading too, means the half is on a charger. A single reading can
/// jump this far on its own when the load lets go of the cell.
const RISE_TO_CHARGING: u8 = 3;
/// A fall this far below the highest reading while charging means the charger
/// was removed: the voltage drops as soon as it is.
const FALL_TO_DISCHARGING: u8 = 2;
/// A charge only starts a new discharge to measure once the reading climbed
/// this far above where it began. Less than that is noise that held twice.
const MIN_CHARGE: u8 = 10;
const DAY: u64 = 24 * 60 * 60;
/// An estimate needs at least this much of a discharge to go on.
const MIN_SPAN: u64 = DAY;
const MIN_DROP: u8 = 3;

/// What one half's history says about its battery.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Outlook {
    pub charging: bool,
    /// When the last charge ended, in unix seconds.
    pub charged_at: Option<u64>,
    /// Days until empty at the average drain since the last charge.
    pub days_left: Option<f32>,
}

/// Reads charging state, the end of the last charge and the remaining days
/// out of one half's samples (oldest first). `percent` maps a raw reading to
/// the charge it stands for.
pub fn outlook(samples: &[Sample], percent: impl Fn(u8) -> u8) -> Outlook {
    enum Phase {
        Discharging,
        /// One reading rose far enough; the next one decides. Holds that reading.
        Rising(u8),
        /// Holds the highest reading of this charge.
        Charging(u8),
    }

    let Some((first, rest)) = samples.split_first() else {
        return Outlook::default();
    };

    let mut phase = Phase::Discharging;
    // Lowest reading of the discharge under way.
    let mut low = first.raw;
    let mut discharge_start = *first;
    let mut charged_at = None;
    for sample in rest {
        let risen = sample.raw >= low + RISE_TO_CHARGING;
        phase = match phase {
            Phase::Discharging | Phase::Rising(_) if !risen => {
                low = low.min(sample.raw);
                Phase::Discharging
            }
            Phase::Discharging => Phase::Rising(sample.raw),
            Phase::Rising(before) => Phase::Charging(before.max(sample.raw)),
            Phase::Charging(high) if sample.raw + FALL_TO_DISCHARGING <= high => {
                if high >= low + MIN_CHARGE {
                    discharge_start = *sample;
                    charged_at = Some(sample.at);
                    low = sample.raw;
                } else {
                    low = low.min(sample.raw);
                }
                Phase::Discharging
            }
            Phase::Charging(high) => Phase::Charging(high.max(sample.raw)),
        };
    }
    let charging = matches!(phase, Phase::Charging(_));

    let last = samples[samples.len() - 1];
    let span = last.at.saturating_sub(discharge_start.at);
    let now = percent(last.raw);
    let drop = percent(discharge_start.raw).saturating_sub(now);
    let days_left = (!charging && span >= MIN_SPAN && drop >= MIN_DROP)
        .then(|| f32::from(now) * (span as f32 / DAY as f32) / f32::from(drop));

    Outlook {
        charging,
        charged_at,
        days_left,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: u64 = 60 * 60;

    fn samples(readings: &[(u64, u8)]) -> Vec<Sample> {
        readings
            .iter()
            .map(|&(hours, raw)| Sample {
                at: hours * HOUR,
                raw,
            })
            .collect()
    }

    #[test]
    fn zmk_reads_high_towards_empty() {
        // ZMK's 40% is ~3.75 V: a fifth of the curve, less once 3.6 V counts as empty.
        assert_eq!(corrected(40, DEFAULT_CUTOFF_MV), 18);
        // ~3.67 V is where the cell falls off the cliff.
        assert_eq!(corrected(30, DEFAULT_CUTOFF_MV), 1);
        assert_eq!(corrected(20, DEFAULT_CUTOFF_MV), 0);
    }

    #[test]
    fn clamped_ends_pass_through() {
        assert_eq!(corrected(0, DEFAULT_CUTOFF_MV), 0);
        assert_eq!(corrected(100, DEFAULT_CUTOFF_MV), 100);
    }

    #[test]
    fn correction_never_reorders_readings() {
        for cutoff in [
            *CUTOFF_RANGE_MV.start(),
            DEFAULT_CUTOFF_MV,
            *CUTOFF_RANGE_MV.end(),
        ] {
            let mut previous = 0;
            for raw in 0..=100 {
                let charge = corrected(raw, cutoff);
                assert!(charge >= previous, "raw {raw} at cutoff {cutoff}");
                previous = charge;
            }
        }
    }

    #[test]
    fn higher_cutoff_leaves_less_charge() {
        assert!(corrected(45, 3700) < corrected(45, 3600));
        assert!(corrected(45, 3600) < corrected(45, 3306));
    }

    #[test]
    fn sources_round_trip_through_text() {
        for source in [
            Source::Central,
            Source::Peripheral(0),
            Source::Peripheral(12),
        ] {
            assert_eq!(source.to_string().parse(), Ok(source));
        }
        assert!("left".parse::<Source>().is_err());
        assert!("peripheral".parse::<Source>().is_err());
    }

    #[test]
    fn steady_drain_gives_days_left() {
        // 10 points of charge in two days, 50 left: ten more days.
        let history = samples(&[(0, 60), (24, 55), (48, 50)]);
        let outlook = outlook(&history, |raw| raw);
        assert!(!outlook.charging);
        assert_eq!(outlook.charged_at, None);
        assert_eq!(outlook.days_left, Some(10.0));
    }

    #[test]
    fn no_estimate_from_too_little_history() {
        assert_eq!(
            outlook(&samples(&[(0, 60), (23, 50)]), |raw| raw).days_left,
            None
        );
        assert_eq!(
            outlook(&samples(&[(0, 60), (72, 58)]), |raw| raw).days_left,
            None
        );
        assert_eq!(outlook(&[], |raw| raw), Outlook::default());
    }

    #[test]
    fn a_rise_that_holds_is_a_charge_and_a_wobble_is_not() {
        assert!(outlook(&samples(&[(0, 50), (1, 49), (2, 52), (3, 53)]), |raw| raw).charging);
        // Not yet: one reading can jump on its own.
        assert!(!outlook(&samples(&[(0, 50), (1, 49), (2, 52)]), |raw| raw).charging);
        assert!(!outlook(&samples(&[(0, 50), (1, 49), (2, 51)]), |raw| raw).charging);
    }

    #[test]
    fn noise_does_not_restart_the_estimate() {
        // The cell sags under load and recovers: 48 -> 51 -> 52 holds twice
        // but climbs nowhere near a charge.
        let history = samples(&[
            (0, 60),
            (30, 50),
            (31, 48),
            (32, 51),
            (33, 52),
            (34, 50),
            (48, 50),
            (49, 49),
        ]);
        let outlook = outlook(&history, |raw| raw);
        assert!(!outlook.charging);
        assert_eq!(outlook.charged_at, None);
        // Still measured from the start: 11 points in 49 hours.
        assert!(
            outlook
                .days_left
                .is_some_and(|days| (days - 49.0 * 49.0 / 24.0 / 11.0).abs() < 0.01)
        );
    }

    #[test]
    fn estimate_restarts_after_a_charge() {
        // Drained to 40, charged to 100, unplugged at hour 12, then 6 points in 3 days.
        let history = samples(&[
            (0, 45),
            (5, 40),
            (6, 70),
            (10, 100),
            (12, 96),
            (48, 93),
            (84, 90),
        ]);
        let outlook = outlook(&history, |raw| raw);
        assert!(!outlook.charging);
        assert_eq!(outlook.charged_at, Some(12 * HOUR));
        assert_eq!(outlook.days_left, Some(45.0));
    }

    #[test]
    fn estimate_uses_the_mapped_charge() {
        // ZMK 50 -> 40 over two days looks like 8 days left on ZMK's scale; on
        // the curve those ten points were most of what the cell had.
        let history = samples(&[(0, 50), (48, 40)]);
        let raw = outlook(&history, |raw| raw).days_left.unwrap();
        let real = outlook(&history, |raw| corrected(raw, DEFAULT_CUTOFF_MV))
            .days_left
            .unwrap();
        assert_eq!(raw, 8.0);
        assert!(real < raw / 4.0, "{real}");
    }
}
