use backtest_engine::data::load_csv;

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
