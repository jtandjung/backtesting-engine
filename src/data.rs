//! `Bar` data structure (ts, open, high, low, close, volume) and the CSV loader function.

use chrono::DateTime;
use chrono::Utc;
use serde::Deserialize;
use std::path::Path;

#[derive(Debug, Clone, Deserialize)]
pub struct Bar {
    #[serde(with = "chrono::serde::ts_seconds")]
    pub ts: DateTime<Utc>,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub close: f64,
    pub volume: f64,
}

pub fn load_csv(path: impl AsRef<Path>) -> Result<Vec<Bar>, Box<dyn std::error::Error>> {
    let mut data: Vec<Bar> = Vec::new();
    let mut rdr = csv::Reader::from_path(path)?;

    for data_points in rdr.deserialize() {
        let candle: Bar = data_points?;
        data.push(candle);
    }

    let (Some(first), Some(last)) = (data.first(), data.last()) else {
        return Err("No bars in file".into());
    };

    for window in data.windows(2) {
        if window[0].ts >= window[1].ts {
            return Err("Bars not sorted in chronological order".into());
        }
    }

    if first.ts < DateTime::UNIX_EPOCH || last.ts > Utc::now() + chrono::TimeDelta::days(365) {
        return Err("Timestamps of data out of range (expected in Unix seconds)".into());
    }

    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_valid_file() {
        let bars = load_csv("tests/fixtures/three_bars.csv").unwrap();
        assert_eq!(bars.len(), 3);
    }

    #[test]
    fn empty_file() {
        let err = load_csv("tests/fixtures/empty.csv").unwrap_err();
        assert!(
            err.to_string().contains("No bars"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn millis_ts_file() {
        let err = load_csv("tests/fixtures/millis.csv").unwrap_err();
        assert!(
            err.to_string().contains("out of range"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn unsorted_file() {
        let err = load_csv("tests/fixtures/unsorted.csv").unwrap_err();
        assert!(
            err.to_string().contains("not sorted"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn dup_ts_file() {
        let err = load_csv("tests/fixtures/duplicate_ts.csv").unwrap_err();
        assert!(
            err.to_string().contains("not sorted"),
            "unexpected error: {err}"
        );
    }
}
