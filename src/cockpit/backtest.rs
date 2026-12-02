//! Backtests from the chart, on the desk's engine, with the trades drawn on
//! the chart (trading-desk Phase 5).
//!
//! The chart's menu opens a small window for the chart's symbol and
//! timeframe: a saved strategy (`desk strategy list`) or rules typed in,
//! run as `ssh mini desk backtest … --json`. The desk does the work, on the
//! same bars and code as `desk backtest`, so the window's figures are the
//! desk's. Each trade is drawn as the program's annotations (upstream's
//! `ChartView::set_annotations`: never selected, moved or saved): a box from
//! entry to exit, an arrow, the stop as a level, and its R. Closing the
//! window takes them off.
//!
//! The desk reads Yahoo's bars (BTC is BTC-USD), so on a Bitget chart the
//! boxes sit a few dollars off its candles.

use omacharts_chart::ChartView;
use omacharts_engine::drawings::{Anchor, Drawing, Kind, Preset, Style, Text};
use omacharts_engine::indicators::LineStyle;
use serde::Deserialize;
use serde_json::Value;
use std::cell::RefCell;
use std::rc::{Rc, Weak};

/// One trade of a desk backtest, as `desk backtest --json` writes it.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Trade {
    pub entry_ts: i64,
    pub exit_ts: i64,
    pub entry: f64,
    pub exit: f64,
    #[serde(default)]
    pub stop: Option<f64>,
    #[serde(default)]
    pub target: Option<f64>,
    #[serde(default)]
    pub pnl: f64,
    #[serde(default)]
    pub r: Option<f64>,
    #[serde(default)]
    pub reason: String,
}

/// What a backtest said.
#[derive(Clone, Debug, Deserialize)]
pub struct Report {
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub timeframe: String,
    #[serde(default)]
    pub strategy: String,
    #[serde(default)]
    pub from: String,
    #[serde(default)]
    pub to: String,
    #[serde(default)]
    pub bars: usize,
    #[serde(default)]
    pub stats: Value,
    #[serde(default)]
    pub trades: Vec<Trade>,
}

/// What to ask the desk.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ask {
    pub symbol: String,
    /// A saved strategy's name; the rules below change it for this run.
    pub strategy: Option<String>,
    pub entry: String,
    pub exit: String,
    pub stop: String,
    pub target: String,
    pub timeframe: String,
    pub from: String,
}

impl Ask {
    /// `desk backtest …` as words, for ssh.
    pub fn args(&self) -> Vec<String> {
        let mut args = vec!["backtest".to_string(), self.symbol.clone()];
        if let Some(name) = &self.strategy {
            args.extend(["--strategy".into(), quote(name)]);
        }
        for (flag, value) in [
            ("--entry", &self.entry),
            ("--exit", &self.exit),
            ("--stop", &self.stop),
            ("--target", &self.target),
            ("--timeframe", &self.timeframe),
            ("--from", &self.from),
        ] {
            if !value.trim().is_empty() {
                args.extend([flag.to_string(), quote(value.trim())]);
            }
        }
        args.extend(["--trades".into(), "100000".into()]);
        args
    }
}

/// One word for the remote shell ssh hands the command to.
fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

/// Ask the desk; the report, or what it said went wrong. Blocking.
pub fn run(ask: &Ask) -> Result<Report, String> {
    let all = super::alerts::command(&ask.args());
    let out = std::process::Command::new(&all[0])
        .args(&all[1..])
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("ssh: {e}"))?;
    let said = String::from_utf8_lossy(&out.stdout);
    if !out.status.success() {
        let why = serde_json::from_str::<Value>(&said).ok().and_then(|v| v["error"].as_str().map(String::from));
        return Err(why.unwrap_or_else(|| String::from_utf8_lossy(&out.stderr).trim().to_string()));
    }
    serde_json::from_str(&said).map_err(|e| format!("the desk answered something else: {e}"))
}

/// The saved strategies' names. Blocking.
pub fn strategies() -> Vec<String> {
    let all = super::alerts::command(&["strategy".into(), "list".into()]);
    let Ok(out) = std::process::Command::new(&all[0]).args(&all[1..]).stdin(std::process::Stdio::null()).output() else {
        return Vec::new();
    };
    serde_json::from_slice::<Value>(&out.stdout)
        .ok()
        .and_then(|v| v["strategies"].as_array().map(|l| l.iter().filter_map(|s| s["name"].as_str().map(String::from)).collect()))
        .unwrap_or_default()
}

/// A trade's R, or its P&L when it had no stop: "+1.4R", "−1.0R", "+320".
pub fn r_text(trade: &Trade) -> String {
    let sign = |x: f64| if x < 0.0 { "\u{2212}" } else { "+" };
    match trade.r {
        Some(r) => format!("{}{:.1}R", sign(r), r.abs()),
        None => format!("{}{:.0}", sign(trade.pnl), trade.pnl.abs()),
    }
}

fn styled(kind: Kind, from: Anchor, to: Anchor, style: Style) -> Drawing {
    let mut drawing = Drawing::new(kind, from, to);
    drawing.config = None;
    drawing.style = Some(style);
    drawing
}

/// The trades as drawings: per trade a box from entry to exit in the
/// winning or losing colour, an arrow from fill to fill, the stop as a
/// dotted level, and the R at the exit.
pub fn drawings(trades: &[Trade]) -> Vec<Drawing> {
    let mut out = Vec::new();
    for t in trades {
        let won = t.pnl >= 0.0;
        let preset = if won { Preset::Up } else { Preset::Down };
        let (from, to) = (Anchor::new(t.entry_ts, t.entry), Anchor::new(t.exit_ts, t.exit));
        out.push(styled(Kind::Rect, from, to, Style::rect(preset)));
        out.push(styled(Kind::Arrow, from, to, Style::arrow(Preset::Ink)));
        if let Some(stop) = t.stop {
            let mut style = Style::horizontal(Preset::Down);
            style.line_style = LineStyle::Dotted;
            out.push(styled(Kind::Horizontal, Anchor::new(t.entry_ts, stop), Anchor::new(t.exit_ts, stop), style));
        }
        let mut label = styled(Kind::Text, to, to, Style::text(preset));
        let open = if t.reason == "open" { " (open)" } else { "" };
        label.text = Text::plain(&format!("{}{open}", r_text(t)));
        out.push(label);
    }
    out
}

/// The figures, in a few lines.
pub fn summary(report: &Report) -> String {
    let s = &report.stats;
    let num = |key: &str| s[key].as_f64().unwrap_or(f64::NAN);
    format!(
        "{} trades · {:.0} % won · {:+.2}R average · PF {:.2}\n{:+.1} % return · drawdown {:.1} % · buy & hold {:+.1} %\n{} · {} {} bars, {} to {}",
        s["trades"].as_u64().unwrap_or(0),
        num("win_rate"),
        num("average_r"),
        num("profit_factor"),
        num("return_pct"),
        num("max_drawdown_pct"),
        num("buy_hold_pct"),
        report.source,
        report.bars,
        report.timeframe,
        report.from,
        report.to,
    )
}

/// The trades, one a line, newest first.
pub fn trade_lines(report: &Report) -> String {
    let day = |ts: i64| chrono::DateTime::from_timestamp(ts, 0).map(|t| t.format("%Y-%m-%d").to_string()).unwrap_or_default();
    report
        .trades
        .iter()
        .rev()
        .map(|t| {
            format!(
                "{}  {:>12}  →  {}  {:>12}  {:>7}  {}",
                day(t.entry_ts),
                omacharts_engine::grouped_decimals(t.entry, 2),
                day(t.exit_ts),
                omacharts_engine::grouped_decimals(t.exit, 2),
                r_text(t),
                t.reason
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

// ---------------------------------------------------------------- the window

thread_local! {
    /// The chart the menu was last opened on, and its symbol: what
    /// "Backtest…" is for.
    static ASKED_ON: RefCell<Option<(Weak<ChartView>, String)>> = const { RefCell::new(None) };
}

/// Remember which chart the menu is open on.
pub fn menu_opened(view: &Rc<ChartView>, symbol: &str) {
    ASKED_ON.with(|a| *a.borrow_mut() = Some((Rc::downgrade(view), symbol.to_string())));
}

/// Open the window for the chart the menu was opened on.
pub fn open(parent: &gtk::Widget) {
    let Some((view, symbol)) = ASKED_ON.with(|a| a.borrow().clone()) else { return };
    let Some(view) = view.upgrade() else { return };
    window(parent, view, symbol);
}

fn window(parent: &gtk::Widget, view: Rc<ChartView>, symbol: String) {
    use adw::prelude::*;
    let win = adw::Window::builder()
        .title(format!("Backtest · {symbol}"))
        .default_width(780)
        .default_height(640)
        .build();
    if let Some(top) = parent.root().and_downcast::<gtk::Window>() {
        win.set_transient_for(Some(&top));
    }
    let header = adw::HeaderBar::new();
    let run_button = gtk::Button::with_label("Run");
    run_button.add_css_class("suggested-action");
    header.pack_end(&run_button);
    let clear = gtk::Button::with_label("Clear chart");
    header.pack_start(&clear);

    let page = gtk::Box::new(gtk::Orientation::Vertical, 12);
    page.set_margin_top(12);
    page.set_margin_bottom(12);
    page.set_margin_start(12);
    page.set_margin_end(12);

    let group = adw::PreferencesGroup::new();
    group.set_description(Some("Runs on the trading desk (`desk backtest`); rules as in `desk backtest --help`."));
    let strategy = adw::ComboRow::new();
    strategy.set_title("Strategy");
    let names = gtk::StringList::new(&["Rules below"]);
    strategy.set_model(Some(&names));
    group.add(&strategy);
    let row = |title: &str, text: &str| {
        let r = adw::EntryRow::new();
        r.set_title(title);
        r.set_text(text);
        group.add(&r);
        r
    };
    let entry = row("Entry", "sma(20) crosses_above sma(50)");
    let exit = row("Exit", "sma(20) crosses_below sma(50)");
    let stop = row("Stop", "2*atr(14)");
    let target = row("Target", "");
    let timeframe = row("Timeframe", &view.timeframe().key());
    let from = row("From (YYYY-MM-DD)", "");
    page.append(&group);

    let status = gtk::Label::new(Some("Ready."));
    status.set_xalign(0.0);
    status.set_wrap(true);
    status.set_selectable(true);
    page.append(&status);

    let trades = gtk::Label::new(None);
    trades.set_xalign(0.0);
    trades.set_yalign(0.0);
    trades.set_selectable(true);
    trades.add_css_class("monospace");
    let scroller = gtk::ScrolledWindow::builder().child(&trades).vexpand(true).build();
    page.append(&scroller);

    let body = gtk::Box::new(gtk::Orientation::Vertical, 0);
    body.append(&header);
    body.append(&page);
    win.set_content(Some(&body));

    // The saved strategies, asked once the window is up.
    {
        let names = names.clone();
        gtk::glib::spawn_future_local(async move {
            if let Ok(list) = gtk::gio::spawn_blocking(strategies).await {
                for name in list {
                    names.append(&name);
                }
            }
        });
    }
    // A saved strategy brings its own rules: the boxes are then only
    // changes to it, for this run, so they start empty.
    {
        let rows = [entry.clone(), exit.clone(), stop.clone(), target.clone()];
        strategy.connect_selected_notify(move |combo| {
            if combo.selected() > 0 {
                for r in &rows {
                    r.set_text("");
                }
            }
        });
    }

    let drawn_on = Rc::downgrade(&view);
    {
        let view = drawn_on.clone();
        clear.connect_clicked(move |_| {
            if let Some(view) = view.upgrade() {
                view.set_annotations(Vec::new());
            }
        });
    }
    {
        let view = drawn_on.clone();
        win.connect_close_request(move |_| {
            if let Some(view) = view.upgrade() {
                view.set_annotations(Vec::new());
            }
            gtk::glib::Propagation::Proceed
        });
    }
    run_button.connect_clicked(move |button| {
        let chosen = strategy.selected();
        let ask = Ask {
            symbol: symbol.clone(),
            strategy: (chosen > 0).then(|| names.string(chosen).map(|s| s.to_string())).flatten(),
            entry: entry.text().to_string(),
            exit: exit.text().to_string(),
            stop: stop.text().to_string(),
            target: target.text().to_string(),
            timeframe: timeframe.text().to_string(),
            from: from.text().to_string(),
        };
        button.set_sensitive(false);
        status.set_text("Running on the desk…");
        let (button, status, trades, view) = (button.clone(), status.clone(), trades.clone(), drawn_on.clone());
        gtk::glib::spawn_future_local(async move {
            let answer = gtk::gio::spawn_blocking(move || run(&ask)).await.unwrap_or_else(|_| Err("the run crashed".into()));
            button.set_sensitive(true);
            match answer {
                Ok(report) => {
                    status.set_text(&format!("{}\n{}", report.strategy, summary(&report)));
                    trades.set_text(&trade_lines(&report));
                    if let Some(view) = view.upgrade() {
                        view.set_annotations(drawings(&report.trades));
                    }
                }
                Err(why) => status.set_text(&why),
            }
        });
    });
    win.present();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The desk's own reply, cut to one trade of each kind.
    const REPLY: &str = r#"{"symbol":"BTC","source":"BTC-USD (Yahoo)","timeframe":"1D","strategy":"long when …",
        "from":"2025-01-01","to":"2026-12-01","bars":700,
        "stats":{"trades":2,"win_rate":50.0,"average_r":0.33,"profit_factor":1.72,"return_pct":2.88,"max_drawdown_pct":-6.77,"buy_hold_pct":-36.85},
        "trades":[
          {"entry_ts":1737504000,"exit_ts":1738454400,"entry":106189.45,"exit":97050.28,"stop":97098.83,"target":null,"units":0.22,"pnl":-2010.68,"r":-1.005,"reason":"stop"},
          {"entry_ts":1740000000,"exit_ts":1741000000,"entry":90000.0,"exit":99000.0,"stop":null,"pnl":1800.0,"r":null,"reason":"open"}
        ]}"#;

    #[test]
    fn a_desk_report_reads_and_draws_each_trade() {
        let report: Report = serde_json::from_str(REPLY).unwrap();
        assert_eq!(report.trades.len(), 2);
        let drawn = drawings(&report.trades);
        let kinds: Vec<Kind> = drawn.iter().map(|d| d.kind).collect();
        assert_eq!(
            kinds,
            [Kind::Rect, Kind::Arrow, Kind::Horizontal, Kind::Text, Kind::Rect, Kind::Arrow, Kind::Text],
            "a box, an arrow, the stop when there is one, and the R"
        );
        assert_eq!((drawn[0].from, drawn[0].to), (Anchor::new(1737504000, 106189.45), Anchor::new(1738454400, 97050.28)));
        assert_eq!(drawn[2].from.price, 97098.83, "the stop's level");
        assert_eq!(drawn[3].text.plain_text(), "\u{2212}1.0R");
        assert_eq!(drawn[6].text.plain_text(), "+1800 (open)", "no stop: the P&L");
        assert!(drawn.iter().all(|d| d.config.is_none() && d.style.is_some()));
        let summary = summary(&report);
        assert!(summary.starts_with("2 trades · 50 % won · +0.33R average · PF 1.72"), "{summary}");
    }

    #[test]
    fn the_ask_is_words_the_remote_shell_keeps_whole() {
        let ask = Ask {
            symbol: "BTC".into(),
            strategy: Some("Oliver's cross".into()),
            entry: "sma(20) crosses_above sma(50)".into(),
            timeframe: "4h".into(),
            ..Ask::default()
        };
        assert_eq!(
            ask.args(),
            [
                "backtest",
                "BTC",
                "--strategy",
                "'Oliver'\\''s cross'",
                "--entry",
                "'sma(20) crosses_above sma(50)'",
                "--timeframe",
                "'4h'",
                "--trades",
                "100000"
            ]
        );
    }
}
