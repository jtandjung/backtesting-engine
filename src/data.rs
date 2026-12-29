//! `Bar` data structure (ts, open, high, low, close, volume), the CSV loader, and
//! `align`/`load_tickers` to combine several tickers into one timeline.

use chrono::DateTime;
use chrono::Utc;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::fs::read_dir;
use std::path::Path;
use std::sync::Arc;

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

#[derive(Debug)]
pub struct AlignedData {
    pub tickers: Vec<String>,
    pub dated_data: BTreeMap<DateTime<Utc>, BTreeMap<String, Bar>>,
}

pub fn align(data: BTreeMap<String, Vec<Bar>>) -> AlignedData {
    let mut dated_data: BTreeMap<DateTime<Utc>, BTreeMap<String, Bar>> = BTreeMap::new();
    let mut tickers = Vec::new();
    for (ticker, bars) in data {
        for bar in bars {
            dated_data
                .entry(bar.ts)
                .or_default()
                .insert(ticker.clone(), bar);
        }
        tickers.push(ticker);
    }
    AlignedData {
        tickers,
        dated_data,
    }
}

pub fn load_tickers(
    dir: impl AsRef<Path>,
    tickers: &[&str],
) -> Result<Arc<AlignedData>, Box<dyn std::error::Error>> {
    let dir = dir.as_ref();
    let mut data = BTreeMap::new();
    for ticker in tickers {
        let path = dir.join(format!("{ticker}.csv"));
        let bars = load_csv(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        data.insert(ticker.to_string(), bars);
    }
    Ok(Arc::new(align(data)))
}

pub fn list_tickers(dir: impl AsRef<Path>) -> Result<Vec<String>, Box<dyn std::error::Error>> {
    let dir = dir.as_ref();
    let mut tickers = Vec::new();
    for file in read_dir(dir)? {
        let file = file?;
        let path = file.path();
        if path.extension().is_some_and(|ext| ext == "csv")
            && let Some(name) = path.file_stem().and_then(|s| s.to_str())
        {
            tickers.push(name.to_string());
        }
    }
    if tickers.is_empty() {
        return Err(format!("no CSV files in {}", dir.display()).into());
    }
    tickers.sort();
    Ok(tickers)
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

    // ---- align ----

    const JAN_2: i64 = 1_704_205_800; // 2024-01-02 14:30 UTC
    const JAN_3: i64 = 1_704_292_200;
    const JAN_4: i64 = 1_704_378_600;

    fn ts(secs: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(secs, 0).unwrap()
    }

    /// A bar whose close identifies it, so tests can check the right bar landed
    /// under the right ticker and timestamp.
    fn bar(secs: i64, close: f64) -> Bar {
        Bar {
            ts: ts(secs),
            open: close,
            high: close,
            low: close,
            close,
            volume: 1000.0,
        }
    }

    #[test]
    fn align_groups_bars_by_timestamp() {
        // MSFT has no bar on Jan 3.
        let data = BTreeMap::from([
            (
                "AAPL".to_string(),
                vec![bar(JAN_2, 100.0), bar(JAN_3, 101.0), bar(JAN_4, 102.0)],
            ),
            (
                "MSFT".to_string(),
                vec![bar(JAN_2, 200.0), bar(JAN_4, 202.0)],
            ),
        ]);
        let aligned = align(data);

        let days: Vec<DateTime<Utc>> = aligned.dated_data.keys().copied().collect();
        assert_eq!(days, vec![ts(JAN_2), ts(JAN_3), ts(JAN_4)]);

        assert_eq!(aligned.dated_data[&ts(JAN_2)].len(), 2);
        assert_eq!(aligned.dated_data[&ts(JAN_4)].len(), 2);

        let jan_3 = &aligned.dated_data[&ts(JAN_3)];
        assert_eq!(jan_3.len(), 1);
        assert!(jan_3.contains_key("AAPL"));
        assert!(!jan_3.contains_key("MSFT"));
    }

    #[test]
    fn align_keeps_each_bar_under_its_ticker() {
        let data = BTreeMap::from([
            (
                "AAPL".to_string(),
                vec![bar(JAN_2, 100.0), bar(JAN_3, 101.0)],
            ),
            (
                "MSFT".to_string(),
                vec![bar(JAN_2, 200.0), bar(JAN_3, 201.0)],
            ),
        ]);
        let aligned = align(data);

        assert_eq!(aligned.dated_data[&ts(JAN_2)]["AAPL"].close, 100.0);
        assert_eq!(aligned.dated_data[&ts(JAN_2)]["MSFT"].close, 200.0);
        assert_eq!(aligned.dated_data[&ts(JAN_3)]["AAPL"].close, 101.0);
        assert_eq!(aligned.dated_data[&ts(JAN_3)]["MSFT"].close, 201.0);
    }

    #[test]
    fn align_covers_tickers_with_different_date_ranges() {
        // MSFT starts trading a day after AAPL; AAPL stops a day before MSFT.
        let data = BTreeMap::from([
            (
                "AAPL".to_string(),
                vec![bar(JAN_2, 100.0), bar(JAN_3, 101.0)],
            ),
            (
                "MSFT".to_string(),
                vec![bar(JAN_3, 201.0), bar(JAN_4, 202.0)],
            ),
        ]);
        let aligned = align(data);

        assert_eq!(aligned.dated_data.len(), 3);
        assert!(aligned.dated_data[&ts(JAN_2)].keys().eq(["AAPL"].iter()));
        assert!(
            aligned.dated_data[&ts(JAN_3)]
                .keys()
                .eq(["AAPL", "MSFT"].iter())
        );
        assert!(aligned.dated_data[&ts(JAN_4)].keys().eq(["MSFT"].iter()));
    }

    #[test]
    fn align_single_ticker_keeps_every_bar() {
        let data = BTreeMap::from([(
            "AAPL".to_string(),
            vec![bar(JAN_2, 100.0), bar(JAN_3, 101.0), bar(JAN_4, 102.0)],
        )]);
        let aligned = align(data);

        assert_eq!(aligned.dated_data.len(), 3);
        assert!(aligned.dated_data.values().all(|bars| bars.len() == 1));
    }

    #[test]
    fn align_empty_input_gives_empty_output() {
        let aligned = align(BTreeMap::new());
        assert!(aligned.dated_data.is_empty());
        assert!(aligned.tickers.is_empty());
    }

    #[test]
    fn align_lists_every_ticker_sorted() {
        // MSFT only has bars on later dates but is still listed.
        let data = BTreeMap::from([
            ("MSFT".to_string(), vec![bar(JAN_4, 200.0)]),
            ("AAPL".to_string(), vec![bar(JAN_2, 100.0)]),
        ]);
        assert_eq!(align(data).tickers, ["AAPL", "MSFT"]);
    }

    #[test]
    fn load_tickers_aligns_fixture_files() {
        let data = load_tickers("tests/fixtures/two_tickers", &["A", "B"]).unwrap();
        assert_eq!(data.dated_data.len(), 13);
        let both = data
            .dated_data
            .values()
            .filter(|bars| bars.len() == 2)
            .count();
        assert_eq!(both, 12, "B is missing one bar");
        assert_eq!(data.tickers, ["A", "B"]);
    }

    #[test]
    fn load_tickers_error_names_the_file() {
        let err = load_tickers("tests/fixtures/two_tickers", &["A", "MISSING"]).unwrap_err();
        assert!(
            err.to_string()
                .contains("tests/fixtures/two_tickers/MISSING.csv"),
            "unexpected error: {err}"
        );
    }

    /// A fresh, empty folder under the system temp dir, unique per test.
    fn temp_dir(name: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("backtest_engine_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn list_tickers_returns_csv_names_sorted() {
        assert_eq!(
            list_tickers("tests/fixtures/two_tickers").unwrap(),
            ["A", "B"]
        );
    }

    #[test]
    fn list_tickers_skips_folders_and_other_files() {
        let dir = temp_dir("skips");
        for file in ["MSFT.csv", "AAPL.csv", "notes.txt", "README"] {
            std::fs::write(dir.join(file), "").unwrap();
        }
        std::fs::create_dir(dir.join("sub")).unwrap();

        let tickers = list_tickers(&dir).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(tickers, ["AAPL", "MSFT"]);
    }

    #[test]
    fn list_tickers_empty_folder_is_an_error() {
        let dir = temp_dir("empty");
        let err = list_tickers(&dir).unwrap_err();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(
            err.to_string().contains("no CSV files"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn list_tickers_missing_folder_is_an_error() {
        assert!(list_tickers("tests/fixtures/does_not_exist").is_err());
    }

    #[test]
    fn listed_tickers_load() {
        let tickers = list_tickers("tests/fixtures/two_tickers").unwrap();
        let names: Vec<&str> = tickers.iter().map(String::as_str).collect();
        let data = load_tickers("tests/fixtures/two_tickers", &names).unwrap();
        assert_eq!(data.dated_data.len(), 13);
    }
}
