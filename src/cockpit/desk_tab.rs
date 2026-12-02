//! The trading panel's Desk tab: what the trading desk on the mini is doing
//! beyond the book. The month at IBKR in R against the −6R stop, the
//! strategy runners (trading-desk Phase 8) and the month's trades.
//!
//! Read with the desk session's poll, every [`EVERY`] (`/v1/trades`,
//! `/v1/runners`); a change asks the window to redraw like any other. The
//! tab is there only while a desk login is.

use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::RwLock;

use adw::prelude::*;
use serde_json::Value;

use crate::trading::View;

/// How often the desk is asked: the runners act once a bar.
const EVERY: i64 = 30;
const PAGE: &str = "desk";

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

/// Keep `fresh` for the tab; true when it changed.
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

fn money(value: f64) -> String {
    let sign = if value < 0.0 { "−" } else if value > 0.0 { "+" } else { "" };
    format!("{sign}{}", omacharts_engine::grouped_decimals(value.abs(), 2))
}

fn r_text(r: f64) -> String {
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

fn local(ms: i64, format: &str) -> String {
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

// ---------------------------------------------------------------- the tab

thread_local! {
    static TAB: RefCell<Option<(gtk::Stack, gtk::Box)>> = const { RefCell::new(None) };
    static DRAWN: Cell<u64> = const { Cell::new(u64::MAX) };
}

/// Put the Desk tab in the panel's `stack`, hidden until a desk login shows.
pub fn add_page(stack: &gtk::Stack) {
    let page = gtk::Box::new(gtk::Orientation::Vertical, 8);
    page.add_css_class("trading-page");
    stack.add_titled(&page, Some(PAGE), "Desk");
    stack.page(&page).set_visible(false);
    TAB.with(|tab| *tab.borrow_mut() = Some((stack.clone(), page)));
}

fn cell(text: &str, numeric: bool) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.set_xalign(if numeric { 1.0 } else { 0.0 });
    if numeric {
        label.add_css_class("numeric");
    }
    label
}

fn signed(text: &str, value: f64) -> gtk::Label {
    let label = cell(text, true);
    if value > 0.0 {
        label.add_css_class("pnl-gain");
    } else if value < 0.0 {
        label.add_css_class("pnl-loss");
    }
    label
}

fn grid(headings: &[(&str, bool)], rows: Vec<Vec<gtk::Label>>) -> gtk::Grid {
    let grid = gtk::Grid::new();
    grid.set_column_spacing(18);
    grid.set_row_spacing(4);
    grid.add_css_class("trading-table");
    for (column, (text, numeric)) in headings.iter().enumerate() {
        let label = cell(text, *numeric);
        label.add_css_class("trading-heading");
        grid.attach(&label, column as i32, 0, 1, 1);
    }
    for (row, cells) in rows.into_iter().enumerate() {
        for (column, label) in cells.into_iter().enumerate() {
            grid.attach(&label, column as i32, row as i32 + 1, 1, 1);
        }
    }
    grid
}

fn note(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.set_xalign(0.0);
    label.add_css_class("dim-label");
    label
}

fn runner_rows(runners: &Value) -> Vec<Vec<gtk::Label>> {
    runners["runners"]
        .as_array()
        .map(|list| {
            list.iter()
                .map(|r| {
                    let text = |k: &str| r[k].as_str().unwrap_or("").to_string();
                    let last_bar = r["last_bar"].as_i64().map(|s| local(s * 1000, "%d.%m.%Y")).unwrap_or_default();
                    let state = match text("state").as_str() {
                        "on" => "on".to_string(),
                        other => format!("{other} {}", text("note")).trim().to_string(),
                    };
                    vec![
                        cell(&r["id"].as_i64().map(|i| i.to_string()).unwrap_or_default(), true),
                        cell(&text("strategy"), false),
                        cell(&text("symbol"), false),
                        cell(&text("timeframe"), false),
                        cell(&state, false),
                        cell(&holding_text(r), false),
                        cell(&last_bar, true),
                        cell(&last_signal(r), false),
                    ]
                })
                .collect()
        })
        .unwrap_or_default()
}

fn trade_rows(trades: &Value) -> Vec<Vec<gtk::Label>> {
    let month = trades["month"]["month"].as_str().unwrap_or("");
    let mut rows: Vec<Vec<gtk::Label>> = trades["trades"]
        .as_array()
        .map(|list| {
            list.iter()
                // This month's: closed in it, or still open.
                .filter(|t| t["closed"].as_i64().is_none_or(|c| local(c, "%Y-%m") == month))
                .map(|t| {
                    let price = |k: &str| t[k].as_f64().map(|p| omacharts_engine::grouped_decimals(p, 2)).unwrap_or("—".into());
                    let result = t["result"].as_f64();
                    let r = t["r"].as_f64();
                    vec![
                        cell(&t["opened"].as_i64().map(|ts| local(ts, "%d.%m. %H:%M")).unwrap_or_default(), true),
                        cell(&t["closed"].as_i64().map(|ts| local(ts, "%d.%m. %H:%M")).unwrap_or("open".into()), true),
                        cell(t["symbol"].as_str().unwrap_or(""), false),
                        cell(t["side"].as_str().unwrap_or(""), false),
                        cell(&omacharts_engine::grouped_decimals(t["qty"].as_f64().unwrap_or(0.0), 0), true),
                        cell(&price("entry"), true),
                        cell(&price("exit"), true),
                        result.map_or_else(|| cell("—", true), |v| signed(&format!("{} {}", money(v), t["currency"].as_str().unwrap_or("")), v)),
                        r.map_or_else(|| cell("—", true), |v| signed(&r_text(v), v)),
                    ]
                })
                .collect()
        })
        .unwrap_or_default();
    rows.reverse();
    rows
}

/// Draw the tab again when what the desk said changed; show it only while
/// a desk login is listed.
pub fn redraw(view: &View) {
    TAB.with(|tab| {
        let tab = tab.borrow();
        let Some((stack, page)) = tab.as_ref() else { return };
        let listed = view.logins.iter().any(|login| login.service == super::desk::ID);
        stack.page(page).set_visible(listed);
        let kept = KEPT.load(Ordering::Relaxed);
        if !listed || DRAWN.with(|d| d.get()) == kept {
            return;
        }
        DRAWN.with(|d| d.set(kept));
        while let Some(child) = page.first_child() {
            page.remove(&child);
        }
        let Some(overview) = OVERVIEW.read().unwrap_or_else(|e| e.into_inner()).clone() else {
            page.append(&note("The desk has not answered yet"));
            return;
        };
        let content = gtk::Box::new(gtk::Orientation::Vertical, 10);
        content.set_margin_top(6);
        let month = gtk::Label::new(Some(&month_line(&overview.trades["month"]).unwrap_or("The month at IBKR: not known".into())));
        month.set_xalign(0.0);
        if overview.trades["month"]["stopped"].as_bool() == Some(true) {
            month.add_css_class("pnl-loss");
        }
        content.append(&month);
        let runners = runner_rows(&overview.runners);
        match runners.is_empty() {
            true => content.append(&note("No strategy runners")),
            false => content.append(&grid(
                &[("#", true), ("Strategy", false), ("Symbol", false), ("Bars", false), ("State", false), ("Holds", false), ("Last bar", true), ("Last signal", false)],
                runners,
            )),
        }
        let trades = trade_rows(&overview.trades);
        match trades.is_empty() {
            true => content.append(&note("No trades this month")),
            false => content.append(&grid(
                &[("Opened", true), ("Closed", true), ("Contract", false), ("Side", false), ("Qty", true), ("Entry", true), ("Exit", true), ("Result", true), ("R", true)],
                trades,
            )),
        }
        let scrolled = gtk::ScrolledWindow::new();
        scrolled.set_child(Some(&content));
        scrolled.set_vexpand(true);
        page.append(&scrolled);
    });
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
