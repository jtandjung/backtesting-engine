//! Performance metrics (take `periods_per_year`, never hardcode 252) and
//! writing results (equity curve, trade log, indicator values) to files.

use chrono::{DateTime, Utc};

use crate::broker::Trade;
use std::io::Write;

pub fn write_equity<W: Write>(
    out: W,
    result: &[(DateTime<Utc>, f64)],
) -> Result<(), Box<dyn std::error::Error>> {
    let mut writer = csv::Writer::from_writer(out);
    writer.write_record(["ts", "equity"])?;
    for (ts, equity) in result {
        writer.write_record([ts.timestamp().to_string(), equity.to_string()])?;
    }
    writer.flush()?;
    Ok(())
}

pub fn write_trades<W: Write>(out: W, trades: &[Trade]) -> Result<(), Box<dyn std::error::Error>> {
    let mut writer = csv::Writer::from_writer(out);
    for t in trades {
        writer.serialize(t)?;
    }
    writer.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::broker::Side;

    #[test]
    fn write_equity_outputs_header_and_unix_seconds() {
        let curve = [
            (DateTime::from_timestamp(1704205800, 0).unwrap(), 1000.0),
            (DateTime::from_timestamp(1704292200, 0).unwrap(), 1142.5),
        ];
        let mut out = Vec::new();
        write_equity(&mut out, &curve).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "ts,equity\n1704205800,1000\n1704292200,1142.5\n"
        );
    }

    #[test]
    fn write_equity_empty_curve_writes_only_header() {
        let curve = [];
        let mut out = Vec::new();
        write_equity(&mut out, &curve).unwrap();
        assert_eq!(String::from_utf8(out).unwrap(), "ts,equity\n");
    }

    #[test]
    fn write_trades_outputs_header_from_field_names() {
        let trades = [
            Trade {
                ts: DateTime::from_timestamp(1704205800, 0).unwrap(),
                ticker: "A".to_string(),
                side: Side::Buy,
                shares: 95,
                price_per_share: 10.5,
                commission: 0.0,
            },
            Trade {
                ts: DateTime::from_timestamp(1704292200, 0).unwrap(),
                ticker: "A".to_string(),
                side: Side::Sell,
                shares: 95,
                price_per_share: 8.5,
                commission: 0.8075,
            },
        ];
        let mut out = Vec::new();
        write_trades(&mut out, &trades).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "ts,ticker,side,shares,price_per_share,commission\n\
             1704205800,A,Buy,95,10.5,0.0\n\
             1704292200,A,Sell,95,8.5,0.8075\n"
        );
    }

    #[test]
    fn write_trades_with_no_trades_writes_nothing() {
        let mut out = Vec::new();
        write_trades(&mut out, &[]).unwrap();
        assert!(out.is_empty());
    }
}
