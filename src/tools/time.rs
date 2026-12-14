//! Timestamps are stored as Unix seconds in `BIGINT` columns.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// `time` as Unix seconds. A time before the epoch (never produced by the
/// clock) is stored as 0.
pub fn to_unix_secs(time: SystemTime) -> i64 {
    time.duration_since(UNIX_EPOCH)
        .map(|elapsed| i64::try_from(elapsed.as_secs()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

/// A stored Unix-seconds value back as a [`SystemTime`]. Negative values
/// (never stored) read as the epoch.
pub fn from_unix_secs(secs: i64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(u64::try_from(secs).unwrap_or(0))
}

/// `time` as a UTC `YYYY-MM-DD` date.
pub fn date(time: std::time::SystemTime) -> String {
    // Howard Hinnant's days-to-civil algorithm: no date crate needed for
    // just this.
    let days = to_unix_secs(time).div_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_whole_seconds() {
        let time = UNIX_EPOCH + Duration::from_secs(1_700_000_000);

        assert_eq!(from_unix_secs(to_unix_secs(time)), time);
    }

    #[test]
    fn formats_dates_in_utc() {
        let at = |secs| UNIX_EPOCH + Duration::from_secs(secs);
        assert_eq!(date(at(0)), "1970-01-01");
        assert_eq!(date(at(951_782_400)), "2000-02-29");
        assert_eq!(date(at(1_765_670_400)), "2025-12-14");
    }

    #[test]
    fn drops_sub_second_precision() {
        let time = UNIX_EPOCH + Duration::from_millis(1_500);

        assert_eq!(to_unix_secs(time), 1);
    }
}
