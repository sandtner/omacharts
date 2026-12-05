//! The sidebar's Portfolio page: every trading account the window knows,
//! each with its money, what it holds and its working orders; under the
//! trading desk's IBKR account the month against the −6R stop; at the
//! end the desk's strategy runners.
//!
//! Drawn from the window's trading [`View`] (upstream's book, marked to
//! live prices as the charts are) and the desk's overview
//! (`desk_overview.rs`), whenever the window redraws its trading. What is
//! shown is first worked out as plain [`Line`]s, which is what the tests
//! read and what tells whether anything has to be drawn again.
//!
//! A position's row charts its symbol, as a watchlist row does.

use std::cell::RefCell;
use std::rc::{Rc, Weak};

use adw::prelude::*;
use serde_json::Value;

use super::desk_overview::{self as overview, Overview};
use crate::trading::{self, View};

/// One line of the page.
#[derive(Clone, Debug, PartialEq)]
pub enum Line {
    /// An account's name, or a section's.
    Heading(String),
    /// "Balance  999,830 CHF"; `sign` colours a P&L.
    Value { label: String, value: String, sign: i8 },
    /// The month against the −6R stop: how much of it is used, 0 to 1.
    Month { text: String, used: f64, stopped: bool },
    /// A position: charted when clicked.
    Held { contract: String, size: String, long: bool, pnl: String, sign: i8 },
    Working(String),
    Runner { title: String, detail: String, paused: bool },
    Note(String),
}

fn sign_of(value: f64) -> i8 {
    if value > 0.0 {
        1
    } else if value < 0.0 {
        -1
    } else {
        0
    }
}

/// The month line under the desk's IBKR account.
fn month(m: &Value) -> Option<Line> {
    let name = m["month"].as_str()?;
    let shown = chrono::NaiveDate::parse_from_str(&format!("{name}-01"), "%Y-%m-%d").map(|d| d.format("%B").to_string()).unwrap_or(name.into());
    let r = m["r"].as_f64().unwrap_or(0.0);
    let trades = m["trades"].as_u64().unwrap_or(0);
    let stopped = m["stopped"].as_bool() == Some(true);
    let text = match stopped {
        true => format!("{shown}: {} — stopped, no entries until next month", overview::r_text(r)),
        false => format!("{shown}: {} of −6R · {trades} trade{}", overview::r_text(r), if trades == 1 { "" } else { "s" }),
    };
    Some(Line::Month { text, used: (-r / 6.0).clamp(0.0, 1.0), stopped })
}

fn runner(r: &Value) -> Line {
    let text = |k: &str| r[k].as_str().unwrap_or("").to_string();
    let state = text("state");
    let doing = match state.as_str() {
        "on" => overview::holding_text(r),
        other => format!("{other} {}", text("note")).trim().to_string(),
    };
    Line::Runner {
        title: format!("#{} {}", r["id"].as_i64().unwrap_or(0), text("strategy")),
        detail: format!("{} {} · {doing} · last: {}", text("symbol"), text("timeframe"), overview::last_signal(r)),
        paused: state != "on",
    }
}

/// What the page shows for `view` and what the desk last said.
pub fn lines(view: &View, desk: Option<&Overview>) -> Vec<Line> {
    let mut out = Vec::new();
    if view.accounts.is_empty() {
        out.push(Line::Note("No trading account: sign in under Trading".into()));
    }
    for account in &view.accounts {
        let key = account.key();
        let currency = account.currency.as_deref();
        let money = view.book.money(&key);
        out.push(Line::Heading(view.account_name(account)));
        if let Some(balance) = money.and_then(|m| m.balance).or(account.balance) {
            out.push(Line::Value { label: "Balance".into(), value: trading::money_text(balance, currency), sign: 0 });
        }
        if let Some(open) = money.and_then(|m| m.unrealized) {
            out.push(Line::Value { label: "Open P&L".into(), value: trading::pnl_text(open, currency), sign: sign_of(open) });
        }
        let desks = view.logins.iter().any(|l| l.id == account.login && l.service == super::desk::ID);
        if desks && account.id == "ibkr" {
            if let Some(line) = desk.and_then(|d| month(&d.trades["month"])) {
                out.push(line);
            }
        }
        let held: Vec<_> = view.book.positions.iter().filter(|p| p.account == key && p.net != 0).collect();
        for p in &held {
            let pnl = p.open_pnl.unwrap_or(0.0);
            out.push(Line::Held {
                contract: p.contract.clone(),
                size: trading::net_text(p.net, &p.contract),
                long: p.net > 0,
                pnl: p.open_pnl.map_or("—".into(), |v| trading::pnl_text(v, currency)),
                sign: sign_of(pnl),
            });
        }
        let mut working: Vec<_> = view.book.orders.iter().filter(|o| o.account == key && o.status.working()).collect();
        working.sort_by(|a, b| a.contract.cmp(&b.contract));
        for o in working {
            let price = o.price.map(|p| format!(" @ {}", omacharts_engine::grouped_decimals(p, crate::ui::trading_panel::decimals_of(o.tick)))).unwrap_or_default();
            out.push(Line::Working(format!(
                "{} {} {} {}{price}",
                o.contract,
                o.side.key(),
                o.kind.key(),
                super::lots::size_text(i64::from(o.qty), &o.contract)
            )));
        }
        if held.is_empty() && money.is_some() {
            out.push(Line::Note("Nothing held".into()));
        }
    }
    if let Some(runners) = desk.and_then(|d| d.runners["runners"].as_array()).filter(|r| !r.is_empty()) {
        out.push(Line::Heading("Strategy runners".into()));
        out.extend(runners.iter().map(runner));
    }
    out
}

// ---------------------------------------------------------------- the page

pub struct Portfolio {
    pub widget: gtk::Box,
    list: gtk::ListBox,
    drawn: RefCell<Vec<Line>>,
}

thread_local! {
    /// Every Portfolio page open, for [`redraw`].
    static PAGES: RefCell<Vec<Weak<Portfolio>>> = const { RefCell::new(Vec::new()) };
}

/// The contract a chart shows it as: the symbol and its exchange suffix
/// the chart's search knows, most likely first.
pub fn chart_guesses(contract: &str) -> Vec<(String, Option<String>)> {
    if let Some(coin) = contract.strip_suffix("USDT") {
        return vec![(coin.into(), None), (contract.into(), None)];
    }
    match contract.split_once('.') {
        Some((symbol, suffix)) => vec![(symbol.into(), Some(suffix.into())), (contract.into(), None)],
        None => vec![(contract.into(), None)],
    }
}

fn label(text: &str, classes: &[&str]) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.set_xalign(0.0);
    for class in classes {
        label.add_css_class(class);
    }
    label
}

fn signed(label: &gtk::Label, sign: i8) {
    match sign {
        1 => label.add_css_class("pnl-gain"),
        -1 => label.add_css_class("pnl-loss"),
        _ => {}
    }
}

fn row_of(line: &Line) -> gtk::ListBoxRow {
    let row = gtk::ListBoxRow::new();
    row.set_activatable(false);
    row.set_selectable(false);
    let child: gtk::Widget = match line {
        Line::Heading(text) => {
            let l = label(text, &["dim-label", "caption-heading"]);
            l.set_margin_top(10);
            l.set_ellipsize(gtk::pango::EllipsizeMode::End);
            l.upcast()
        }
        Line::Value { label: name, value, sign } => {
            let line = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            let name = label(name, &["dim-label", "caption"]);
            name.set_hexpand(true);
            let value = label(value, &["numeric"]);
            value.set_xalign(1.0);
            signed(&value, *sign);
            line.append(&name);
            line.append(&value);
            line.upcast()
        }
        Line::Month { text, used, stopped } => {
            let column = gtk::Box::new(gtk::Orientation::Vertical, 3);
            let words = label(text, &["caption"]);
            words.set_wrap(true);
            let bar = gtk::LevelBar::for_interval(0.0, 1.0);
            bar.set_value(*used);
            // The theme's own warning colours, as the stop comes nearer.
            bar.add_offset_value(gtk::LEVEL_BAR_OFFSET_LOW, 0.5);
            bar.add_offset_value(gtk::LEVEL_BAR_OFFSET_HIGH, 0.8);
            bar.add_offset_value(gtk::LEVEL_BAR_OFFSET_FULL, 1.0);
            bar.set_tooltip_text(Some("The month's closed trades against the −6R stop"));
            if *stopped {
                words.add_css_class("pnl-loss");
            }
            column.append(&words);
            column.append(&bar);
            column.upcast()
        }
        Line::Held { contract, size, long, pnl, sign } => {
            row.set_activatable(true);
            row.add_css_class("symbol-row");
            row.set_tooltip_text(Some(&format!("Chart {contract}")));
            let line = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            let ticker = label(contract, &["symbol-row-ticker"]);
            ticker.set_hexpand(true);
            ticker.set_ellipsize(gtk::pango::EllipsizeMode::End);
            let size = label(size, &["numeric", "caption", if *long { "trade-long" } else { "trade-short" }]);
            let pnl = label(pnl, &["numeric", "caption"]);
            pnl.set_xalign(1.0);
            pnl.set_width_chars(13);
            signed(&pnl, *sign);
            line.append(&ticker);
            line.append(&size);
            line.append(&pnl);
            line.upcast()
        }
        Line::Working(text) => {
            let l = label(text, &["caption"]);
            l.set_ellipsize(gtk::pango::EllipsizeMode::End);
            l.upcast()
        }
        Line::Runner { title, detail, paused } => {
            let column = gtk::Box::new(gtk::Orientation::Vertical, 1);
            let t = label(title, &[]);
            t.set_ellipsize(gtk::pango::EllipsizeMode::End);
            let d = label(detail, &["dim-label", "caption"]);
            d.set_wrap(true);
            if *paused {
                d.remove_css_class("dim-label");
                d.add_css_class("warning");
            }
            column.append(&t);
            column.append(&d);
            column.upcast()
        }
        Line::Note(text) => label(text, &["dim-label", "caption"]).upcast(),
    };
    row.set_child(Some(&child));
    row
}

impl Portfolio {
    pub fn new(chart: Rc<dyn Fn(&str, Option<&str>) -> bool>) -> Rc<Portfolio> {
        // The band across the top, the watchlist's height and its name's
        // place, clear of the window's corner controls.
        let header = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        header.add_css_class("rail-header");
        let title = gtk::Label::new(Some("Portfolio"));
        title.add_css_class("rail-title");
        title.set_halign(gtk::Align::Start);
        title.set_valign(gtk::Align::Center);
        title.set_margin_start(12);
        title.set_margin_top(7);
        let band = gtk::Overlay::new();
        band.set_child(Some(&header));
        band.add_overlay(&title);

        let list = gtk::ListBox::new();
        list.add_css_class("navigation-sidebar");
        list.set_selection_mode(gtk::SelectionMode::None);
        list.append(&row_of(&Line::Note("Waiting for the trading sessions".into())));
        let scroller = gtk::ScrolledWindow::new();
        scroller.set_child(Some(&list));
        scroller.set_vexpand(true);
        scroller.set_hscrollbar_policy(gtk::PolicyType::Never);

        let widget = gtk::Box::new(gtk::Orientation::Vertical, 0);
        widget.add_css_class("cockpit-portfolio");
        widget.append(&band);
        widget.append(&scroller);

        let page = Rc::new(Portfolio { widget, list: list.clone(), drawn: RefCell::default() });
        let weak = Rc::downgrade(&page);
        list.connect_row_activated(move |_, row| {
            let Some(page) = weak.upgrade() else { return };
            let line = page.drawn.borrow().get(row.index().max(0) as usize).cloned();
            if let Some(Line::Held { contract, .. }) = line {
                let _ = chart_guesses(&contract).iter().any(|(symbol, suffix)| chart(symbol, suffix.as_deref()));
            }
        });
        PAGES.with(|pages| pages.borrow_mut().push(Rc::downgrade(&page)));
        page
    }

    /// Draw `lines`, unless they are what is on the page already.
    fn show(&self, lines: Vec<Line>) {
        if *self.drawn.borrow() == lines {
            return;
        }
        while let Some(row) = self.list.first_child() {
            self.list.remove(&row);
        }
        for line in &lines {
            self.list.append(&row_of(line));
        }
        *self.drawn.borrow_mut() = lines;
    }
}

/// How many Portfolio pages are alive.
#[cfg(test)]
pub fn open_pages() -> usize {
    PAGES.with(|pages| pages.borrow().iter().filter(|p| p.upgrade().is_some()).count())
}

/// Draw every Portfolio page again from `view`: what the window calls when
/// it redraws its trading.
pub fn redraw(view: &View) {
    let desk = overview::latest();
    let lines = lines(view, desk.as_ref());
    PAGES.with(|pages| {
        pages.borrow_mut().retain(|page| match page.upgrade() {
            Some(page) => {
                page.show(lines.clone());
                true
            }
            None => false,
        })
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::trading::{Account, Book, Login, Money, Position};
    use serde_json::json;

    fn view() -> View {
        let login = Login { id: "l1".into(), name: "Desk".into(), service: super::super::desk::ID.into(), user: String::new(), values: Vec::new(), signed_out: false };
        let account = Account { login: "l1".into(), id: "ibkr".into(), name: Some("IBKR (paper)".into()), currency: Some("CHF".into()), balance: Some(999_830.0) };
        let mut book = Book::default();
        book.accounts.push(Money { key: "l1/ibkr".into(), balance: Some(999_830.0), unrealized: Some(462.5), day_pnl: None, limits: None });
        book.positions.push(Position { account: "l1/ibkr".into(), contract: "AAPL".into(), exchange: "DESK".into(), net: 100, avg: Some(350.0), open_pnl: Some(40.4), tick: Some(0.01), point: Some(0.85) });
        View { logins: vec![login], accounts: vec![account], book, ..View::default() }
    }

    #[test]
    fn an_account_shows_its_money_its_month_and_what_it_holds() {
        let desk = Overview {
            trades: json!({"trades": [], "month": {"month": "2026-12", "trades": 4, "result": -8.6, "currency": "CHF", "r_unit": 9996.5, "r": -1.5, "stopped": false}}),
            runners: json!({"runners": [{"id": 1, "strategy": "SMA cross", "symbol": "SPY", "timeframe": "1D", "state": "on", "holding": null, "signals": []}]}),
        };
        let lines = lines(&view(), Some(&desk));
        assert!(matches!(&lines[0], Line::Heading(_)));
        assert!(lines.iter().any(|l| matches!(l, Line::Value { label, sign: 1, .. } if label == "Open P&L")));
        assert!(lines.iter().any(|l| matches!(l, Line::Month { text, used, .. } if text == "December: −1.50R of −6R · 4 trades" && (*used - 0.25).abs() < 1e-9)));
        assert!(lines.iter().any(|l| matches!(l, Line::Held { contract, long: true, .. } if contract == "AAPL")));
        assert_eq!(lines.last(), Some(&Line::Runner { title: "#1 SMA cross".into(), detail: "SPY 1D · flat · last: —".into(), paused: false }));
    }

    #[test]
    fn without_the_desk_the_page_still_shows_the_book() {
        let lines = lines(&view(), None);
        assert!(!lines.iter().any(|l| matches!(l, Line::Month { .. } | Line::Runner { .. })));
        assert!(lines.iter().any(|l| matches!(l, Line::Held { .. })));
        assert_eq!(super::lines(&View::default(), None), [Line::Note("No trading account: sign in under Trading".into())]);
    }

    #[test]
    fn a_contract_is_charted_as_the_watchlist_writes_it() {
        assert_eq!(chart_guesses("BTCUSDT")[0], ("BTC".into(), None));
        assert_eq!(chart_guesses("NESN.SW")[0], ("NESN".into(), Some("SW".into())));
        assert_eq!(chart_guesses("AAPL"), [("AAPL".into(), None)]);
    }
}
