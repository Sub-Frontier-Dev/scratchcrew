//! The time now, in seconds since 1970. This module owns the reading of the clock.

use std::time::{SystemTime, UNIX_EPOCH};

pub fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64())
}

/// The time of day of `secs` since 1970, as `HH:MM:SS UTC`.
pub fn utc_time(secs: u64) -> String {
    let day = secs % 86_400;
    format!("{:02}:{:02}:{:02} UTC", day / 3600, day % 3600 / 60, day % 60)
}

pub fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_time_of_day_is_in_utc() {
        assert_eq!(super::utc_time(1_796_888_291), "07:38:11 UTC");
    }
}
