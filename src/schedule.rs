//! Time slots: windows of the day in which the filter is on.

use crate::color::{Look, MAX_BRIGHTNESS, MAX_TEMP, MIN_BRIGHTNESS, MIN_TEMP};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;

/// Minutes since midnight, written as "HH:MM" in the config.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TimeOfDay(pub u16);

impl TimeOfDay {
    pub fn parse(s: &str) -> Result<TimeOfDay> {
        let (h, m) = s
            .trim()
            .split_once(':')
            .with_context(|| format!("invalid time '{s}', expected HH:MM"))?;
        let h: u16 = h
            .parse()
            .with_context(|| format!("invalid hour in '{s}'"))?;
        let m: u16 = m
            .parse()
            .with_context(|| format!("invalid minute in '{s}'"))?;
        if h > 23 || m > 59 {
            bail!("time '{s}' out of range (00:00-23:59)");
        }
        Ok(TimeOfDay(h * 60 + m))
    }
}

impl fmt::Display for TimeOfDay {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:02}:{:02}", self.0 / 60, self.0 % 60)
    }
}

impl Serialize for TimeOfDay {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for TimeOfDay {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        TimeOfDay::parse(&s).map_err(serde::de::Error::custom)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Slot {
    pub start: TimeOfDay,
    pub end: TimeOfDay,
    pub temperature: u32,
    pub brightness: u8,
}

impl Slot {
    /// `[start, end)`; a slot whose end is before its start wraps past midnight.
    pub fn contains(&self, minute: u16) -> bool {
        let (s, e) = (self.start.0, self.end.0);
        if s < e {
            minute >= s && minute < e
        } else {
            minute >= s || minute < e
        }
    }

    pub fn look(&self) -> Look {
        Look::new(self.temperature as i64, self.brightness as i64)
    }

    pub fn validate(&self) -> Result<()> {
        if self.start == self.end {
            bail!(
                "slot {}-{} is empty: start and end must differ",
                self.start,
                self.end
            );
        }
        if !(MIN_TEMP..=MAX_TEMP).contains(&self.temperature) {
            bail!(
                "temperature {}K out of range ({MIN_TEMP}-{MAX_TEMP})",
                self.temperature
            );
        }
        if !(MIN_BRIGHTNESS..=MAX_BRIGHTNESS).contains(&self.brightness) {
            bail!(
                "brightness {}% out of range ({MIN_BRIGHTNESS}-{MAX_BRIGHTNESS})",
                self.brightness
            );
        }
        Ok(())
    }

    pub fn label(&self) -> String {
        format!("{}-{}", self.start, self.end)
    }
}

/// First slot containing `minute` wins.
pub fn active_slot(slots: &[Slot], minute: u16) -> Option<&Slot> {
    slots.iter().find(|s| s.contains(minute))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slot(s: &str, e: &str) -> Slot {
        Slot {
            start: TimeOfDay::parse(s).unwrap(),
            end: TimeOfDay::parse(e).unwrap(),
            temperature: 4000,
            brightness: 80,
        }
    }

    #[test]
    fn parses_and_prints_times() {
        assert_eq!(TimeOfDay::parse("07:05").unwrap().0, 425);
        assert_eq!(TimeOfDay(425).to_string(), "07:05");
        assert_eq!(TimeOfDay::parse("7:5").unwrap().0, 425);
    }

    #[test]
    fn rejects_bad_times() {
        for bad in ["24:00", "12:60", "noon", "12", "-1:00", ""] {
            assert!(TimeOfDay::parse(bad).is_err(), "{bad} should fail");
        }
    }

    #[test]
    fn same_day_slot_is_half_open() {
        let s = slot("09:00", "17:00");
        assert!(!s.contains(8 * 60 + 59));
        assert!(s.contains(9 * 60));
        assert!(s.contains(16 * 60 + 59));
        assert!(!s.contains(17 * 60));
    }

    #[test]
    fn slot_wraps_past_midnight() {
        let s = slot("20:00", "07:00");
        assert!(s.contains(23 * 60));
        assert!(s.contains(0));
        assert!(s.contains(6 * 60 + 59));
        assert!(!s.contains(7 * 60));
        assert!(!s.contains(12 * 60));
        assert!(s.contains(20 * 60));
    }

    #[test]
    fn first_matching_slot_wins() {
        let mut a = slot("20:00", "23:00");
        a.brightness = 70;
        let b = slot("21:00", "07:00");
        let slots = [a, b];
        assert_eq!(active_slot(&slots, 21 * 60 + 30).unwrap().brightness, 70);
        assert_eq!(active_slot(&slots, 23 * 60 + 30).unwrap().brightness, 80);
        assert!(active_slot(&slots, 12 * 60).is_none());
    }

    #[test]
    fn validation_rules() {
        assert!(slot("10:00", "10:00").validate().is_err());
        let mut s = slot("10:00", "11:00");
        s.temperature = 500;
        assert!(s.validate().is_err());
        s.temperature = 4000;
        s.brightness = 5;
        assert!(s.validate().is_err());
        s.brightness = 50;
        assert!(s.validate().is_ok());
    }
}
