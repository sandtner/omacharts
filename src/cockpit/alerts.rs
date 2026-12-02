//! The trading desk's alerts on the chart, and the cockpit's section of the
//! chart menu (alerts, and Backtest…, see `backtest.rs`): each armed alert is a dotted line
//! at its price, and the chart's menu sets one at the price under the
//! pointer, or takes one off.
//!
//! The desk keeps the alerts, checks them and sends a firing to Oliver's
//! Telegram (trading-desk Phase 4). Reading them rides on the desk session's
//! poll (`/v1/alerts`, read-only); changing them goes the way the bar widget
//! goes: `ssh mini desk alert add|remove …`, so the desk's service stays
//! GET-only. A change shows on the chart with the next poll.

use omacharts_chart::{AxisChip, PriceMark};
use omacharts_engine::indicators::LineStyle;
use serde::Deserialize;
use std::sync::RwLock;

/// Where `desk` runs: an ssh host, and the command there.
const HOST: &str = "mini";
const DESK: &str = ".local/bin/desk";
/// The lines' colour: amber, apart from the trading marks' green and red.
const COLOUR: &str = "#e5a50a";

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct DeskAlert {
    pub id: i64,
    pub symbol: String,
    #[serde(default)]
    pub condition: String,
    #[serde(default)]
    pub level: f64,
    #[serde(default)]
    pub upper: Option<f64>,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub rule: Option<String>,
    #[serde(default)]
    pub state: String,
}

#[derive(Deserialize)]
struct Reply {
    alerts: Vec<DeskAlert>,
}

static ALERTS: RwLock<Vec<DeskAlert>> = RwLock::new(Vec::new());

/// The desk's alerts, or why not.
pub fn fetch(agent: &ureq::Agent, url: &str) -> Result<Vec<DeskAlert>, String> {
    let mut reply = agent.get(&format!("{url}/v1/alerts")).call().map_err(|e| format!("the desk's alerts: {e}"))?;
    let text = reply.body_mut().read_to_string().map_err(|e| format!("the desk's alerts: {e}"))?;
    serde_json::from_str::<Reply>(&text).map(|r| r.alerts).map_err(|e| format!("the desk's alerts: {e}"))
}

/// Keep `fresh` as the alerts the chart draws; true when they changed.
pub fn keep(fresh: Vec<DeskAlert>) -> bool {
    let mut held = ALERTS.write().unwrap_or_else(|e| e.into_inner());
    let changed = *held != fresh;
    *held = fresh;
    changed
}

/// What a price alert's line says: "Alert cross", or its name.
fn label(alert: &DeskAlert) -> String {
    match alert.name.is_empty() {
        true => format!("Alert #{} {}", alert.id, alert.condition),
        false => format!("Alert #{} {}", alert.id, alert.name),
    }
}

/// A dotted line for every armed or paused price alert on `contract`; a
/// channel is two. Rule alerts have no price to draw.
pub fn marks(contract: &str, price: &dyn Fn(f64) -> String) -> Vec<PriceMark> {
    let held = ALERTS.read().unwrap_or_else(|e| e.into_inner());
    let mut out = Vec::new();
    for alert in held.iter().filter(|a| a.symbol == contract && a.rule.is_none()) {
        if !matches!(alert.state.as_str(), "armed" | "paused") {
            continue;
        }
        let paused = if alert.state == "paused" { " (paused)" } else { "" };
        for (n, at) in std::iter::once(alert.level).chain(alert.upper).enumerate() {
            let mut mark = PriceMark::new(format!("{}alert:{}:{n}", super::marks::ID, alert.id), at, &format!("{}{paused}", label(alert)), COLOUR);
            mark.style = LineStyle::Dotted;
            mark.line = Some(1.0);
            mark.chip = Some(AxisChip { text: price(at), filled: false });
            out.push(mark);
        }
    }
    out
}

/// The symbol the desk keeps an alert on for `instrument`: a coin's USDT
/// perpetual (BTC → BTCUSDT), else the symbol as Yahoo would take it.
pub fn symbol_for(instrument: &omacharts_engine::Instrument) -> String {
    super::desk::contract_of(instrument).unwrap_or_else(|| match &instrument.suffix {
        Some(suffix) if !suffix.is_empty() => format!("{}.{suffix}", instrument.symbol.to_ascii_uppercase()),
        _ => instrument.symbol.to_ascii_uppercase(),
    })
}

/// The chart menu's section: "Alert at 65,000.0" at the price under the
/// pointer (height `y`), a row taking off each alert on this symbol, and
/// "Backtest…". `None` on a chart with no instrument.
pub fn menu_section(
    window: &impl gtk::prelude::IsA<gtk::Widget>,
    view: &std::rc::Rc<omacharts_chart::ChartView>,
    instrument: Option<&omacharts_engine::Instrument>,
    y: f64,
) -> Option<gtk::gio::Menu> {
    use gtk::gio;
    use gtk::prelude::*;
    let instrument = instrument?;
    let symbol = symbol_for(instrument);
    install(window.upcast_ref());
    super::backtest::menu_opened(view, &instrument.symbol);
    let section = gio::Menu::new();
    if let Some(price) = view.price_under(y) {
        let (price, places) = match view.tick() {
            Some(tick) => omacharts_engine::on_tick(price, tick),
            None => (price, 2),
        };
        let text = format!("Alert at {}", omacharts_engine::grouped_decimals(price, places));
        let item = gio::MenuItem::new(Some(&text), None);
        item.set_action_and_target_value(Some("cockpit.alert-add"), Some(&(symbol.clone(), price).to_variant()));
        section.append_item(&item);
    }
    let held = ALERTS.read().unwrap_or_else(|e| e.into_inner());
    for alert in held.iter().filter(|a| a.symbol == symbol && a.state != "expired") {
        let what = match &alert.rule {
            Some(rule) => rule.clone(),
            None => format!("{} {}", alert.condition, omacharts_engine::grouped_decimals(alert.level, 2)),
        };
        let item = gio::MenuItem::new(Some(&format!("Remove alert #{} ({what})", alert.id)), None);
        item.set_action_and_target_value(Some("cockpit.alert-remove"), Some(&alert.id.to_variant()));
        section.append_item(&item);
    }
    section.append(Some("Backtest\u{2026}"), Some("cockpit.backtest"));
    Some(section)
}

/// The `cockpit.` actions on the window, put there (again) each time the
/// menu opens: GTK has no asking whether a group is there already, and
/// putting the same actions back is harmless.
fn install(window: &gtk::Widget) {
    use gtk::gio;
    use gtk::prelude::*;
    let group = gio::SimpleActionGroup::new();
    let add = gio::SimpleAction::new("alert-add", Some(&<(String, f64)>::static_variant_type()));
    add.connect_activate(|_, value| {
        let Some((symbol, price)) = value.and_then(|v| v.get::<(String, f64)>()) else { return };
        run(vec!["alert".into(), "add".into(), symbol, "cross".into(), format!("{price}")], "Alert not set");
    });
    group.add_action(&add);
    let remove = gio::SimpleAction::new("alert-remove", Some(&i64::static_variant_type()));
    remove.connect_activate(|_, value| {
        let Some(id) = value.and_then(|v| v.get::<i64>()) else { return };
        run(vec!["alert".into(), "remove".into(), id.to_string()], "Alert not removed");
    });
    group.add_action(&remove);
    let backtest = gio::SimpleAction::new("backtest", None);
    let parent = window.downgrade();
    backtest.connect_activate(move |_, _| {
        if let Some(parent) = parent.upgrade() {
            super::backtest::open(&parent);
        }
    });
    group.add_action(&backtest);
    window.insert_action_group("cockpit", Some(&group));
}

/// The ssh command that runs `desk ARGS --json` on the mini.
pub fn command(args: &[String]) -> Vec<String> {
    let mut all: Vec<String> = ["ssh", "-o", "BatchMode=yes", "-o", "ConnectTimeout=5", HOST, DESK].map(String::from).to_vec();
    all.extend(args.iter().cloned());
    all.push("--json".into());
    all
}

/// Run `desk ARGS` on the mini off the main thread; say so on the desktop
/// if it failed. What it changed shows with the desk session's next poll.
fn run(args: Vec<String>, failed: &'static str) {
    let all = command(&args);
    std::thread::spawn(move || {
        let out = std::process::Command::new(&all[0]).args(&all[1..]).stdin(std::process::Stdio::null()).output();
        let why = match out {
            Ok(out) if out.status.success() => return,
            Ok(out) => {
                let said = String::from_utf8_lossy(&out.stdout);
                serde_json::from_str::<serde_json::Value>(&said)
                    .ok()
                    .and_then(|v| v["error"].as_str().map(String::from))
                    .unwrap_or_else(|| String::from_utf8_lossy(&out.stderr).trim().to_string())
            }
            Err(e) => e.to_string(),
        };
        let _ = std::process::Command::new("notify-send").args(["-a", "Omacharts cockpit", failed, &why]).status();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alert(id: i64, symbol: &str, state: &str, level: f64, upper: Option<f64>) -> DeskAlert {
        DeskAlert {
            id,
            symbol: symbol.into(),
            condition: if upper.is_some() { "enter" } else { "cross" }.into(),
            level,
            upper,
            name: String::new(),
            rule: None,
            state: state.into(),
        }
    }

    /// Armed and paused price alerts are lines on their own symbol's chart;
    /// a fired one, a rule and another symbol's are not. (One test: the
    /// alerts are one list for the whole app.)
    #[test]
    fn armed_alerts_are_dotted_lines_on_their_symbol() {
        let mut rule = alert(9, "MARKSUSDT", "armed", 0.0, None);
        rule.rule = Some("rsi(14) < 30".into());
        let list = vec![
            alert(1, "MARKSUSDT", "armed", 57000.0, None),
            alert(2, "MARKSUSDT", "fired", 65000.0, None),
            alert(3, "MARKSUSDT", "paused", 60000.0, Some(62000.0)),
            alert(4, "OTHERUSDT", "armed", 1.0, None),
            rule,
        ];
        keep(Vec::new());
        assert!(keep(list.clone()), "a change is news");
        assert!(!keep(list), "the same list again is not");
        let price = |at: f64| format!("{at:.1}");
        let marks = marks("MARKSUSDT", &price);
        let lines: Vec<(f64, &str)> = marks.iter().map(|m| (m.price, m.tag.as_str())).collect();
        assert_eq!(
            lines,
            [(57000.0, "Alert #1 cross"), (60000.0, "Alert #3 enter (paused)"), (62000.0, "Alert #3 enter (paused)")]
        );
        assert!(marks.iter().all(|m| m.style == LineStyle::Dotted && !m.draggable && m.id.starts_with(super::super::marks::ID)));
    }

    #[test]
    fn the_desk_is_asked_over_ssh_and_answers_in_json() {
        assert_eq!(
            command(&["alert".into(), "remove".into(), "3".into()]),
            ["ssh", "-o", "BatchMode=yes", "-o", "ConnectTimeout=5", "mini", ".local/bin/desk", "alert", "remove", "3", "--json"]
        );
    }
}
