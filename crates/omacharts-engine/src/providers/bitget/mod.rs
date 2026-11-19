//! Bitget's USDT perpetual futures, from its public market data.
//!
//! cockpit: this folder is the cockpit's (Oliver's trading cockpit, a branch
//! of omacharts), not upstream's. It charts what Oliver's Bitget positions
//! are in, so the chart's price is the market his P&L is worked out in.
//!
//! A coin charts as its USDT perpetual: BTC as BTCUSDT. Public endpoints,
//! no account: `GET /api/v3/market/candles` for the latest bars (up to 1,000,
//! and never more than 90 days at a time) and `history-candles` (100 at a
//! time) to scroll back. Days are UTC days (`1Dutc`), not Bitget's default
//! days that close at 16:00 UTC. The rate limit is 20 requests a second.

use std::time::Duration;

use crate::bars::{Bar, Timeframe, Unit};
use crate::provider::{Capability, Pacing, Provider, ProviderError};
use crate::symbols::{Instrument, InstrumentKind};

const BASE: &str = "https://api.bitget.com/api/v3/market";
const CATEGORY: &str = "USDT-FUTURES";
/// The longest span one request covers, whatever the limit.
const WINDOW_DAYS: i64 = 90;
/// The most bars one `history-candles` answers with.
const PAGE: i64 = 100;
const TIMEOUT: Duration = Duration::from_secs(15);
const RETRIES: u32 = 2;

pub const LISTED: crate::providers::Listed = crate::providers::Listed {
    id: "bitget",
    label: "Bitget",
    serves: "Bitget USDT perpetual futures, as Bitget trades them",
    covers: "Crypto perpetuals",
    build: |_| Box::new(Bitget),
    setup: None,
    experimental: false,
    gate: None,
    login: None,
};

/// History is there for years, read 90 days at a time.
const CAPABILITIES: &[Capability] = &[
    Capability { timeframe: Timeframe::minutes(1), history_days: None, max_request_days: Some(1) },
    Capability { timeframe: Timeframe::minutes(5), history_days: None, max_request_days: Some(3) },
    Capability { timeframe: Timeframe::minutes(15), history_days: None, max_request_days: Some(10) },
    Capability { timeframe: Timeframe::minutes(30), history_days: None, max_request_days: Some(20) },
    Capability { timeframe: Timeframe::hours(1), history_days: None, max_request_days: Some(41) },
    Capability { timeframe: Timeframe::hours(4), history_days: None, max_request_days: Some(90) },
    Capability { timeframe: Timeframe::days(1), history_days: None, max_request_days: Some(90) },
];

/// Gaps that keep well under 20 requests a second.
const PACING: Pacing =
    Pacing { min_gap: Duration::from_millis(100), min_gap_speculative: Duration::from_millis(500) };

pub struct Bitget;

/// Bitget's word for a timeframe it serves.
fn interval(timeframe: Timeframe) -> Option<&'static str> {
    Some(match (timeframe.unit, timeframe.count) {
        (Unit::Minute, 1) => "1m",
        (Unit::Minute, 5) => "5m",
        (Unit::Minute, 15) => "15m",
        (Unit::Minute, 30) => "30m",
        (Unit::Hour, 1) => "1H",
        (Unit::Hour, 4) => "4H",
        (Unit::Day, 1) => "1Dutc",
        _ => return None,
    })
}

/// A coin as the USDT perpetual it trades as.
pub fn perpetual(instrument: &Instrument) -> Option<String> {
    if instrument.kind != InstrumentKind::Crypto {
        return None;
    }
    let symbol = instrument.symbol.to_ascii_uppercase();
    if symbol.ends_with("USDT") {
        return Some(symbol);
    }
    let coin = symbol.split(['-', '/']).next().filter(|c| !c.is_empty())?;
    Some(format!("{coin}USDT"))
}

fn could_not_reach(error: ureq::Error) -> ProviderError {
    match &error {
        ureq::Error::HostNotFound => ProviderError::Offline(error.to_string()),
        ureq::Error::Io(io)
            if matches!(
                io.kind(),
                std::io::ErrorKind::NetworkUnreachable
                    | std::io::ErrorKind::HostUnreachable
                    | std::io::ErrorKind::NetworkDown
                    | std::io::ErrorKind::AddrNotAvailable
            ) =>
        {
            ProviderError::Offline(error.to_string())
        }
        _ => ProviderError::Network(error.to_string()),
    }
}

/// Bars out of an answer: `data` is rows of strings, `[ts ms, open, high,
/// low, close, volume, turnover]`, newest last. A row missing a price is
/// left out rather than made up.
pub fn parse(body: &serde_json::Value) -> Result<Vec<Bar>, ProviderError> {
    match body["code"].as_str() {
        Some("00000") => {}
        // 40034: the symbol does not exist.
        Some("40034") => return Err(ProviderError::NotFound),
        Some("429") => return Err(ProviderError::RateLimited),
        _ => return Err(ProviderError::Malformed(format!("bitget: {}", body["msg"].as_str().unwrap_or("no data")))),
    }
    let rows = body["data"].as_array().ok_or_else(|| ProviderError::Malformed("bitget: no data".into()))?;
    let num = |v: &serde_json::Value| v.as_str().and_then(|s| s.parse::<f64>().ok()).or_else(|| v.as_f64());
    let mut bars: Vec<Bar> = rows
        .iter()
        .filter_map(|row| {
            let row = row.as_array()?;
            Some(Bar {
                ts: num(row.first()?)? as i64 / 1000,
                open: num(row.get(1)?)?,
                high: num(row.get(2)?)?,
                low: num(row.get(3)?)?,
                close: num(row.get(4)?)?,
                volume: row.get(5).and_then(num).unwrap_or(0.0),
            })
        })
        .collect();
    bars.sort_by_key(|bar| bar.ts);
    bars.dedup_by_key(|bar| bar.ts);
    Ok(bars)
}

impl Bitget {
    fn ask(&self, url: &str) -> Result<Vec<Bar>, ProviderError> {
        let request = ureq::get(url).config().timeout_global(Some(TIMEOUT)).build();
        let mut response = match request.call() {
            Ok(response) => response,
            Err(ureq::Error::StatusCode(429)) => return Err(ProviderError::RateLimited),
            Err(ureq::Error::StatusCode(code)) => {
                return Err(ProviderError::Malformed(format!("bitget answered HTTP {code}")));
            }
            Err(error) => return Err(could_not_reach(error)),
        };
        let body: serde_json::Value =
            response.body_mut().read_json().map_err(|e| ProviderError::Malformed(e.to_string()))?;
        parse(&body)
    }
}

impl Provider for Bitget {
    fn id(&self) -> &'static str {
        LISTED.id
    }

    fn label(&self) -> &'static str {
        LISTED.label
    }

    fn delay_minutes(&self, _kind: InstrumentKind) -> u32 {
        0
    }

    fn native_symbol(&self, instrument: &Instrument) -> Option<String> {
        perpetual(instrument)
    }

    fn capabilities(&self) -> &'static [Capability] {
        CAPABILITIES
    }

    /// The latest bars, or those from `since`: one request, at most 1,000
    /// bars and 90 days.
    fn bars(&self, symbol: &str, timeframe: Timeframe, since: Option<i64>) -> Result<Vec<Bar>, ProviderError> {
        let interval = interval(timeframe).ok_or_else(|| ProviderError::Unsupported(format!("bitget has no {timeframe:?} bars")))?;
        let mut url = format!("{BASE}/candles?category={CATEGORY}&symbol={symbol}&interval={interval}&limit=1000");
        if let Some(since) = since {
            // Never further back than one request reaches; scrolling back
            // reads the rest, a page at a time.
            let earliest = chrono::Utc::now().timestamp() - (WINDOW_DAYS - 1) * 86_400;
            url.push_str(&format!("&startTime={}", since.max(earliest) * 1000));
        }
        let mut bars = self.ask(&url)?;
        if let Some(since) = since {
            bars.retain(|bar| bar.ts >= since);
        }
        Ok(bars)
    }

    /// One page of history ending before `until`.
    fn bars_between(&self, symbol: &str, timeframe: Timeframe, since: i64, until: i64) -> Result<Vec<Bar>, ProviderError> {
        let interval = interval(timeframe).ok_or_else(|| ProviderError::Unsupported(format!("bitget has no {timeframe:?} bars")))?;
        let url = format!(
            "{BASE}/history-candles?category={CATEGORY}&symbol={symbol}&interval={interval}&limit={PAGE}&endTime={}",
            (until - 1) * 1000
        );
        let mut bars = self.ask(&url)?;
        bars.retain(|bar| bar.ts >= since && bar.ts < until);
        Ok(bars)
    }

    /// A page back at a time: 100 bars, and never more than 90 days.
    fn reaches_back(&self, _symbol: &str, timeframe: Timeframe) -> Option<i64> {
        interval(timeframe)?;
        Some((PAGE * timeframe.seconds()).min(WINDOW_DAYS * 86_400))
    }

    fn pacing(&self) -> Pacing {
        PACING
    }

    fn retry_after(&self, error: &ProviderError, attempt: u32) -> Option<Duration> {
        let transient = matches!(error, ProviderError::Network(_) | ProviderError::Malformed(_));
        (transient && attempt < RETRIES).then(|| Duration::from_millis(500) * (1 << attempt))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn coin(symbol: &str, kind: InstrumentKind) -> Instrument {
        let mut found = crate::symbols::seed().into_iter().find(|i| i.symbol == "BTC").expect("BTC is in the seed");
        found.symbol = symbol.into();
        found.kind = kind;
        found
    }

    #[test]
    fn a_coin_charts_as_its_usdt_perpetual() {
        assert_eq!(perpetual(&coin("BTC", InstrumentKind::Crypto)).as_deref(), Some("BTCUSDT"));
        assert_eq!(perpetual(&coin("ETHUSDT", InstrumentKind::Crypto)).as_deref(), Some("ETHUSDT"));
        assert_eq!(perpetual(&coin("SPY", InstrumentKind::Etf)), None, "stocks are Yahoo's");
    }

    #[test]
    fn an_answer_reads_as_bars_oldest_first() {
        let body = serde_json::json!({"code": "00000", "msg": "success", "data": [
            ["1795089600000", "63920.2", "64051", "62744", "63073.9", "9523.0657", "604551534.4"],
            ["1795075200000", "63708", "64055.8", "63525.8", "63920.2", "3699.7565", "236093866.1"],
            ["1795104000000", "63073.9", null, "62195.6", "62998.3", "8710.8826", "546915926.8"]
        ]});
        let bars = parse(&body).unwrap();
        assert_eq!(bars.len(), 2, "the row missing its high is left out");
        assert_eq!((bars[0].ts, bars[0].open, bars[1].close), (1795075200, 63708.0, 63073.9));
        assert!(matches!(parse(&serde_json::json!({"code": "40034", "msg": "Parameter does not exist"})), Err(ProviderError::NotFound)));
    }

    #[test]
    fn days_are_utc_days_and_other_timeframes_are_folded() {
        assert_eq!(interval(Timeframe::days(1)), Some("1Dutc"));
        assert_eq!(interval(Timeframe::hours(4)), Some("4H"));
        assert_eq!(interval(Timeframe::hours(2)), None);
        assert_eq!(Bitget.reaches_back("BTCUSDT", Timeframe::hours(4)), Some(100 * 4 * 3600));
        assert_eq!(Bitget.reaches_back("BTCUSDT", Timeframe::days(1)), Some(90 * 86_400));
    }
}
