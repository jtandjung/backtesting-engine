//! Performance metrics (take `periods_per_year`, never hardcode 252) and
//! writing results (equity curve, trade log, indicator values) to files.

use crate::engine::BacktestResult;
use std::io::Write;

pub fn write_equity<W: Write>(
    out: W,
    result: &BacktestResult,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut writer = csv::Writer::from_writer(out);
    writer.write_record(["ts", "equity"])?;
    for (ts, equity) in &result.equity_curve {
        writer.write_record([ts.timestamp().to_string(), equity.to_string()])?;
    }
    writer.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::DateTime;

    #[test]
    fn write_equity_outputs_header_and_unix_seconds() {
        let result = BacktestResult {
            equity_curve: vec![
                (DateTime::from_timestamp(1704205800, 0).unwrap(), 1000.0),
                (DateTime::from_timestamp(1704292200, 0).unwrap(), 1142.5),
            ],
        };
        let mut out = Vec::new();
        write_equity(&mut out, &result).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "ts,equity\n1704205800,1000\n1704292200,1142.5\n"
        );
    }

    #[test]
    fn write_equity_empty_curve_writes_only_header() {
        let result = BacktestResult {
            equity_curve: Vec::new(),
        };
        let mut out = Vec::new();
        write_equity(&mut out, &result).unwrap();
        assert_eq!(String::from_utf8(out).unwrap(), "ts,equity\n");
    }
}
