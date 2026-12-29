//! Metrics from the equity curve, and the CSV writers for results.

use chrono::{DateTime, Utc};

use crate::broker::Trade;
use serde::Serialize;
use std::collections::BTreeMap;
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

/// Per-bar returns: e[t] / e[t-1] - 1 (one fewer than equity points).
pub fn returns(equity: &[f64]) -> Vec<f64> {
    equity.windows(2).map(|w| w[1] / w[0] - 1.0).collect()
}

/// Last equity / first equity - 1.
pub fn total_return(equity: &[f64]) -> f64 {
    equity[equity.len() - 1] / equity[0] - 1.0
}

/// Growth per year: (last / first)^(1 / years) - 1, years = returns / periods_per_year.
pub fn cagr(equity: &[f64], periods_per_year: f64) -> f64 {
    let years = (equity.len() - 1) as f64 / periods_per_year;
    (equity[equity.len() - 1] / equity[0]).powf(1.0 / years) - 1.0
}

/// Mean and sample standard deviation (divides by n - 1).
fn mean_and_std(values: &[f64]) -> (f64, f64) {
    let n = values.len() as f64;
    let mean = values.iter().sum::<f64>() / n;
    let variance = values.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / (n - 1.0);
    (mean, variance.sqrt())
}

/// Sample standard deviation of returns, annualized.
pub fn volatility(returns: &[f64], periods_per_year: f64) -> f64 {
    let (_, std) = mean_and_std(returns);
    std * periods_per_year.sqrt()
}

/// mean(returns) / std(returns), annualized; risk-free rate 0. NaN if std is 0.
pub fn sharpe(returns: &[f64], periods_per_year: f64) -> f64 {
    let (mean, std) = mean_and_std(returns);
    mean / std * periods_per_year.sqrt()
}

/// Largest fall from a running peak, as a positive fraction (0.25 = -25%).
pub fn max_drawdown(equity: &[f64]) -> f64 {
    let mut peak = f64::MIN;
    let mut worst = 0.0;
    for &e in equity {
        peak = peak.max(e);
        worst = f64::max(worst, 1.0 - e / peak);
    }
    worst
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Metrics {
    pub total_return: f64,
    pub cagr: f64,
    pub volatility: f64,
    pub sharpe: f64,
    pub max_drawdown: f64,
}

impl Metrics {
    /// None below 2 points; with exactly 2, volatility and Sharpe are NaN.
    pub fn from_curve(curve: &[(DateTime<Utc>, f64)], periods_per_year: f64) -> Option<Self> {
        if curve.len() < 2 {
            return None;
        }
        let equity: Vec<f64> = curve.iter().map(|(_, e)| *e).collect();
        let r = returns(&equity);
        Some(Metrics {
            total_return: total_return(&equity),
            cagr: cagr(&equity, periods_per_year),
            volatility: volatility(&r, periods_per_year),
            sharpe: sharpe(&r, periods_per_year),
            max_drawdown: max_drawdown(&equity),
        })
    }
}

/// Header plus one row.
pub fn write_metrics<W: Write>(
    out: W,
    metrics: &Metrics,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut writer = csv::Writer::from_writer(out);
    writer.serialize(metrics)?;
    writer.flush()?;
    Ok(())
}

/// The set's value for each swept key, in key order.
pub fn swept_values(
    sweep: &BTreeMap<String, Vec<toml::Value>>,
    params: &toml::Table,
) -> Vec<String> {
    sweep.keys().map(|k| params[k].to_string()).collect()
}

/// One row per set: swept values, then metrics.
pub fn write_summary<W: Write>(
    out: W,
    sweep: &BTreeMap<String, Vec<toml::Value>>,
    rows: &[(&toml::Table, Metrics)],
) -> Result<(), Box<dyn std::error::Error>> {
    let mut writer = csv::Writer::from_writer(out);
    let mut header: Vec<String> = sweep.keys().cloned().collect();
    header.extend(
        [
            "total_return",
            "cagr",
            "volatility",
            "sharpe",
            "max_drawdown",
        ]
        .map(String::from),
    );
    writer.write_record(&header)?;
    for (params, m) in rows {
        let mut record = swept_values(sweep, params);
        record.extend(
            [
                m.total_return,
                m.cagr,
                m.volatility,
                m.sharpe,
                m.max_drawdown,
            ]
            .map(|v| v.to_string()),
        );
        writer.write_record(&record)?;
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

    // ---- metrics ----

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn returns_are_per_bar_changes() {
        let r = returns(&[100.0, 110.0, 99.0]);
        assert_eq!(r.len(), 2);
        assert!(close(r[0], 0.1) && close(r[1], -0.1), "{r:?}");
    }

    #[test]
    fn total_return_uses_first_and_last() {
        assert!(close(total_return(&[100.0, 80.0, 150.0]), 0.5));
    }

    #[test]
    fn cagr_one_and_two_years() {
        // 2 bars per year: 2 returns = 1 year, 4 returns = 2 years.
        assert!(close(cagr(&[100.0, 105.0, 121.0], 2.0), 0.21));
        assert!(close(cagr(&[100.0, 90.0, 110.0, 100.0, 121.0], 2.0), 0.1));
    }

    #[test]
    fn volatility_is_annualized_sample_std() {
        // Mean 0, sample variance (0.01 + 0.01) / 1 = 0.02.
        assert!(close(volatility(&[0.1, -0.1], 4.0), 0.02_f64.sqrt() * 2.0));
    }

    #[test]
    fn sharpe_is_mean_over_std_annualized() {
        // Mean 0.03, std sqrt(0.0002).
        let expected = 0.03 / 0.0002_f64.sqrt() * 2.0;
        assert!(close(sharpe(&[0.02, 0.04], 4.0), expected));
    }

    #[test]
    fn flat_returns_give_zero_volatility_and_nan_sharpe() {
        assert_eq!(volatility(&[0.0, 0.0, 0.0], 252.0), 0.0);
        assert!(sharpe(&[0.0, 0.0, 0.0], 252.0).is_nan());
    }

    #[test]
    fn max_drawdown_is_the_largest_fall_from_a_peak() {
        // 120 -> 90 is -25%; the later 130 -> 117 is only -10%.
        assert!(close(
            max_drawdown(&[100.0, 120.0, 90.0, 130.0, 117.0]),
            0.25
        ));
    }

    #[test]
    fn max_drawdown_from_the_first_bar_and_none() {
        assert!(close(max_drawdown(&[100.0, 80.0]), 0.2));
        assert_eq!(max_drawdown(&[100.0, 110.0, 120.0]), 0.0);
    }

    fn curve(equity: &[f64]) -> Vec<(DateTime<Utc>, f64)> {
        equity
            .iter()
            .enumerate()
            .map(|(i, &e)| (DateTime::from_timestamp(i as i64 * 86_400, 0).unwrap(), e))
            .collect()
    }

    #[test]
    fn from_curve_needs_two_points() {
        assert_eq!(Metrics::from_curve(&curve(&[]), 252.0), None);
        assert_eq!(Metrics::from_curve(&curve(&[100.0]), 252.0), None);
    }

    #[test]
    fn from_curve_two_points_has_no_spread() {
        let m = Metrics::from_curve(&curve(&[100.0, 110.0]), 252.0).unwrap();
        assert!(close(m.total_return, 0.1));
        assert!(m.volatility.is_nan() && m.sharpe.is_nan(), "{m:?}");
    }

    #[test]
    fn from_curve_combines_the_functions() {
        let equity = [100.0, 120.0, 90.0, 130.0, 117.0];
        let m = Metrics::from_curve(&curve(&equity), 4.0).unwrap();
        let r = returns(&equity);
        assert_eq!(
            m,
            Metrics {
                total_return: total_return(&equity),
                cagr: cagr(&equity, 4.0),
                volatility: volatility(&r, 4.0),
                sharpe: sharpe(&r, 4.0),
                max_drawdown: max_drawdown(&equity),
            }
        );
        assert!(close(m.total_return, 0.17));
        assert!(close(m.cagr, 0.17)); // 4 returns at 4 per year = 1 year
        assert!(close(m.max_drawdown, 0.25));
    }

    #[test]
    fn write_metrics_outputs_header_and_one_row() {
        let m = Metrics {
            total_return: 0.5,
            cagr: 0.1,
            volatility: 0.2,
            sharpe: 1.5,
            max_drawdown: 0.25,
        };
        let mut out = Vec::new();
        write_metrics(&mut out, &m).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "total_return,cagr,volatility,sharpe,max_drawdown\n0.5,0.1,0.2,1.5,0.25\n"
        );
    }

    #[test]
    fn write_summary_has_swept_keys_then_metrics() {
        let sweep: BTreeMap<String, Vec<toml::Value>> =
            toml::from_str("slow = [50]\nfast = [5, 10]").unwrap();
        let a: toml::Table = toml::from_str("fast = 5\nslow = 50\nweights = 1").unwrap();
        let b: toml::Table = toml::from_str("fast = 10\nslow = 50\nweights = 1").unwrap();
        let m = Metrics {
            total_return: 0.5,
            cagr: 0.1,
            volatility: 0.2,
            sharpe: f64::NAN,
            max_drawdown: 0.25,
        };
        let mut out = Vec::new();
        write_summary(&mut out, &sweep, &[(&a, m), (&b, m)]).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "fast,slow,total_return,cagr,volatility,sharpe,max_drawdown\n\
             5,50,0.5,0.1,0.2,NaN,0.25\n\
             10,50,0.5,0.1,0.2,NaN,0.25\n"
        );
    }

    #[test]
    fn swept_values_follow_key_order_and_skip_fixed_params() {
        let sweep: BTreeMap<String, Vec<toml::Value>> =
            toml::from_str("slow = [50]\nfast = [5]").unwrap();
        let set: toml::Table = toml::from_str("slow = 50\nfast = 5\nweights = 1").unwrap();
        assert_eq!(swept_values(&sweep, &set), ["5", "50"]);
    }
}
