//! What the trading desk on the mini is doing beyond the book: the month at
//! IBKR in R against the −6R stop, the strategy runners (trading-desk
//! Phase 8) and the month's trades. Shown in the sidebar's Portfolio
//! (`portfolio.rs`).
//!
//! Read with the desk session's poll, every [`EVERY`] (`/v1/trades`,
//! `/v1/runners`); a change asks the window to redraw like any other.

use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::RwLock;

use serde_json::Value;

/// How often the desk is asked: the runners act once a bar.
const EVERY: i64 = 30;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Overview {
    /// `/v1/trades`: `{trades, month}`.
    pub trades: Value,
    /// `/v1/runners`: `{runners}`.
    pub runners: Value,
}

static OVERVIEW: RwLock<Option<Overview>> = RwLock::new(None);
/// Moves on with every change kept, so the tab is drawn only then.
static KEPT: AtomicU64 = AtomicU64::new(0);
static ASKED: AtomicI64 = AtomicI64::new(0);

/// Whether it is time to ask the desk again.
pub fn due() -> bool {
    let now = chrono::Utc::now().timestamp();
    let last = ASKED.load(Ordering::Relaxed);
    now - last >= EVERY && ASKED.compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed).is_ok()
}

fn get(agent: &ureq::Agent, url: &str, path: &str) -> Result<Value, String> {
    let mut reply = agent.get(&format!("{url}{path}")).call().map_err(|e| format!("the desk's {path}: {e}"))?;
    let text = reply.body_mut().read_to_string().map_err(|e| format!("the desk's {path}: {e}"))?;
    serde_json::from_str(&text).map_err(|e| format!("the desk's {path}: {e}"))
}

/// The month, its trades and the runners, or why not.
pub fn fetch(agent: &ureq::Agent, url: &str) -> Result<Overview, String> {
    Ok(Overview { trades: get(agent, url, "/v1/trades")?, runners: get(agent, url, "/v1/runners")? })
}

/// What the desk last said, if it has.
pub fn latest() -> Option<Overview> {
    OVERVIEW.read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Keep `fresh`; true when it changed.
pub fn keep(fresh: Overview) -> bool {
    let mut held = OVERVIEW.write().unwrap_or_else(|e| e.into_inner());
    if held.as_ref() == Some(&fresh) {
        return false;
    }
    *held = Some(fresh);
    KEPT.fetch_add(1, Ordering::Relaxed);
    true
}

// ---------------------------------------------------------------- words

pub fn money(value: f64) -> String {
    let sign = if value < 0.0 { "−" } else if value > 0.0 { "+" } else { "" };
    format!("{sign}{}", omacharts_engine::grouped_decimals(value.abs(), 2))
}

pub fn r_text(r: f64) -> String {
    let sign = if r < 0.0 { "−" } else if r > 0.0 { "+" } else { "" };
    format!("{sign}{:.2}R", r.abs())
}

/// "December 2026: 4 trades, −8.59 CHF, −0.00R of the −6R stop (1R = 9,997 CHF)".
pub fn month_line(month: &Value) -> Option<String> {
    let name = month["month"].as_str()?;
    let shown = chrono::NaiveDate::parse_from_str(&format!("{name}-01"), "%Y-%m-%d").map(|d| d.format("%B %Y").to_string()).unwrap_or(name.to_string());
    let currency = month["currency"].as_str().unwrap_or("");
    let trades = month["trades"].as_u64().unwrap_or(0);
    let r = month["r"].as_f64().unwrap_or(0.0);
    let unit = month["r_unit"].as_f64().unwrap_or(0.0);
    let mut line = format!(
        "{shown}: {trades} trade{}, {} {currency}, {} of the −6R stop (1R = {} {currency})",
        if trades == 1 { "" } else { "s" },
        money(month["result"].as_f64().unwrap_or(0.0)),
        r_text(r),
        omacharts_engine::grouped_decimals(unit.round(), 0),
    );
    if month["stopped"].as_bool() == Some(true) {
        line.push_str(". Stopped: no new entries until next month");
    }
    Some(line)
}

pub fn local(ms: i64, format: &str) -> String {
    gtk::glib::DateTime::from_unix_local(ms / 1000)
        .and_then(|time| time.format(format))
        .map(|text| text.to_string())
        .unwrap_or_default()
}

/// What a runner holds: "flat", "held 12", "ordered 12".
pub fn holding_text(runner: &Value) -> String {
    match &runner["holding"] {
        Value::Object(h) => {
            let qty = h.get("qty").and_then(Value::as_f64).unwrap_or(0.0);
            format!("{} {}", h.get("state").and_then(Value::as_str).unwrap_or("held"), omacharts_engine::grouped_decimals(qty, 0))
        }
        _ => "flat".into(),
    }
}

/// A runner's last signal, "02.12. 22:10 enter: …", or "—".
pub fn last_signal(runner: &Value) -> String {
    let Some(last) = runner["signals"].as_array().and_then(|s| s.last()) else { return "—".into() };
    let when = last["ts"].as_i64().map(|ts| local(ts, "%d.%m. %H:%M")).unwrap_or_default();
    let what = last["text"].as_str().filter(|t| !t.is_empty()).or(last["kind"].as_str()).unwrap_or("");
    format!("{when} {what}").trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_month_says_where_it_stands_against_the_stop() {
        let month = json!({"month": "2026-12", "trades": 4, "result": -8.587, "currency": "CHF", "r_unit": 9996.5, "r": -0.00086, "stopped": false});
        assert_eq!(month_line(&month).unwrap(), "December 2026: 4 trades, −8.59 CHF, −0.00R of the −6R stop (1R = 9,997 CHF)");
        let stopped = json!({"month": "2026-12", "trades": 1, "result": -60000.0, "currency": "CHF", "r_unit": 10000.0, "r": -6.0, "stopped": true});
        assert!(month_line(&stopped).unwrap().ends_with("Stopped: no new entries until next month"));
    }

    #[test]
    fn a_runner_says_what_it_holds() {
        assert_eq!(holding_text(&json!({"holding": null})), "flat");
        assert_eq!(holding_text(&json!({"holding": {"state": "held", "qty": 12.0}})), "held 12");
        assert_eq!(last_signal(&json!({"signals": []})), "—");
    }

    #[test]
    fn a_change_is_kept_once() {
        let o = Overview { trades: json!({"trades": []}), runners: json!({"runners": []}) };
        keep(o.clone());
        assert!(!keep(o.clone()));
        let mut moved = o;
        moved.runners = json!({"runners": [{"id": 1}]});
        assert!(keep(moved));
    }
}
