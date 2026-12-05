//! The trading desk on the mini as a trading service: "Trading desk".
//!
//! The desk (`sandtner/trading-desk`, `desk serve` on the mini) reads Bitget
//! and IBKR and answers over the tailnet. A login here is where the desk
//! is, `https://miniwien-3.tailccd4fe.ts.net:8817`; its accounts are the
//! desk's brokers, "Bitget (live)", "IBKR (paper)".
//!
//! **Orders, IBKR only**, each through the desk's risk guard over ssh (`desk
//! order|close|cancel … --yes` on the mini, see `ibkr_trade.rs` there): an
//! entry goes only as a bracket with a stop (pick an order template with a
//! stop), ✕ closes the whole position after taking off the desk's own exits,
//! and a working order the desk sent can be cancelled. Exit 2 is a refusal,
//! 3 an outcome not known (never sent again). Bitget is read-only here: its
//! orders go through its own `bitget` CLI.
//!
//! The session asks the desk for its snapshot every [`EVERY`] and tells the
//! window when what is held, working or owned has moved. Sizes are counted in
//! each symbol's size step ([`super::lots`]), so upstream's arithmetic holds.
//! A position's liquidation price is kept here for [`super::marks`].

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use serde::Deserialize;

use crate::trading::*;
use crate::trading::brackets;

/// The id logins name it by. Stored, so never changed.
pub const ID: &str = "desk";
pub const LABEL: &str = "Trading desk";
/// The login value the desk's address is kept under.
pub const URL: &str = "url";
pub const DEFAULT_URL: &str = "https://miniwien-3.tailccd4fe.ts.net:8817";
/// What every contract the desk trades is said to be traded on.
pub const EXCHANGE: &str = "DESK";
/// How often the session asks the desk.
const EVERY: Duration = Duration::from_secs(2);
/// How long one ask may take.
const PATIENCE: Duration = Duration::from_secs(6);

// ---------------------------------------------------------------- the desk's words

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Snapshot {
    pub ts: i64,
    pub accounts: Vec<DeskAccount>,
    pub positions: Vec<DeskPosition>,
    pub orders: Vec<DeskOrder>,
    pub instruments: Vec<DeskInstrument>,
    pub errors: Vec<DeskTrouble>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct DeskAccount {
    pub broker: String,
    pub mode: String,
    pub trading_allowed: bool,
    pub halted: bool,
    pub connected: bool,
    pub currency: String,
    pub equity: Option<f64>,
    pub unrealised_pnl: Option<f64>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct DeskPosition {
    pub broker: String,
    pub symbol: String,
    pub side: String,
    pub size: f64,
    pub entry: f64,
    pub mark: Option<f64>,
    pub liquidation: Option<f64>,
    pub unrealised_pnl: f64,
    /// One unit of the position's currency in the account's (a USD share
    /// in IBKR's CHF account); none when the two are the same.
    pub fx: Option<f64>,
    /// IBKR's `STK` or `CFD`; Bitget's product type.
    pub category: String,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct DeskOrder {
    pub broker: String,
    pub id: String,
    pub symbol: String,
    pub side: String,
    pub kind: String,
    pub qty: f64,
    pub price: Option<f64>,
    pub filled: f64,
    pub status: String,
    pub created: Option<i64>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct DeskInstrument {
    pub broker: String,
    pub symbol: String,
    pub size_step: f64,
    pub price_step: f64,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct DeskTrouble {
    pub broker: String,
    pub what: String,
    pub error: String,
}

impl Snapshot {
    fn steps(&self, symbol: &str) -> Option<&DeskInstrument> {
        self.instruments.iter().find(|i| i.symbol == symbol && i.size_step > 0.0)
    }

    /// The same, but for the time it was taken: nothing a chart shows moved.
    fn same_as(&self, other: &Snapshot) -> bool {
        (&self.accounts, &self.positions, &self.orders, &self.errors)
            == (&other.accounts, &other.positions, &other.orders, &other.errors)
    }
}

/// What a broker's account is called: "Bitget (live)", "IBKR (paper)".
fn account_name(account: &DeskAccount) -> String {
    let broker = match account.broker.as_str() {
        "ibkr" => "IBKR".to_string(),
        other => {
            let mut name = other.to_string();
            if let Some(first) = name.get_mut(0..1) {
                first.make_ascii_uppercase();
            }
            name
        }
    };
    match account.mode.as_str() {
        "" => broker,
        mode => format!("{broker} ({mode})"),
    }
}

/// The contract an instrument trades as at the desk: a coin as its USDT
/// perpetual, BTC → BTCUSDT; a Bitget perpetual as itself; a share or an
/// ETF as Yahoo writes it, which is how the desk writes IBKR's: AAPL,
/// NESN.SW (a share CFD is held under its share's symbol).
pub fn contract_of(instrument: &omacharts_engine::Instrument) -> Option<String> {
    use omacharts_engine::InstrumentKind;
    let symbol = instrument.symbol.to_ascii_uppercase();
    match instrument.kind {
        InstrumentKind::Crypto if symbol.ends_with("USDT") => Some(symbol),
        InstrumentKind::Crypto => {
            let coin = symbol.split(['-', '/']).next().unwrap_or(&symbol);
            Some(format!("{coin}USDT"))
        }
        InstrumentKind::Equity | InstrumentKind::Etf => Some(match &instrument.suffix {
            Some(suffix) if !suffix.is_empty() && !symbol.contains('.') => format!("{symbol}.{}", suffix.to_ascii_uppercase()),
            _ => symbol,
        }),
        _ => None,
    }
}

fn side_of(word: &str) -> Side {
    match word {
        "buy" => Side::Buy,
        _ => Side::Sell,
    }
}

/// A desk order's kind as upstream draws it: a take profit rests like a
/// limit, a stop loss or another trigger like a stop.
fn kind_of(word: &str) -> OrderKind {
    match word {
        "limit" | "take_profit" => OrderKind::Limit,
        "market" => OrderKind::Market,
        _ => OrderKind::Stop,
    }
}

/// The desk's snapshot in upstream's words, for the login `login`; each
/// contract's size step registered for the words as it goes.
pub fn book_of(snap: &Snapshot) -> Book {
    let mut book = Book { refreshed: true, ..Book::default() };
    for account in &snap.accounts {
        book.accounts.push(Money {
            key: account.broker.clone(),
            balance: account.equity,
            unrealized: account.unrealised_pnl,
            day_pnl: None,
            limits: None,
        });
    }
    for held in &snap.positions {
        let Some(steps) = snap.steps(&held.symbol) else { continue };
        super::lots::register(&held.symbol, steps.size_step);
        let count = super::lots::count(held.size, steps.size_step);
        let net = if held.side == "short" { -count } else { count };
        // Upstream counts P&L in the account's currency: a USD share's in CHF.
        let fx = held.fx.filter(|r| *r > 0.0).unwrap_or(1.0);
        book.positions.push(Position {
            account: held.broker.clone(),
            contract: held.symbol.clone(),
            exchange: EXCHANGE.into(),
            net: net.clamp(i32::MIN as i64, i32::MAX as i64) as i32,
            avg: Some(held.entry),
            open_pnl: Some(held.unrealised_pnl * fx),
            tick: Some(steps.price_step),
            point: Some(steps.size_step * fx),
        });
    }
    for order in &snap.orders {
        let Some(steps) = snap.steps(&order.symbol) else { continue };
        super::lots::register(&order.symbol, steps.size_step);
        let qty = super::lots::count(order.qty, steps.size_step).clamp(0, u32::MAX as i64) as u32;
        let filled = super::lots::count(order.filled, steps.size_step).clamp(0, u32::MAX as i64) as u32;
        book.orders.push(Order {
            account: order.broker.clone(),
            basket_id: order.id.clone(),
            contract: order.symbol.clone(),
            exchange: EXCHANGE.into(),
            side: side_of(&order.side),
            qty,
            filled,
            kind: kind_of(&order.kind),
            price: order.price,
            status: Status::said(
                if filled > 0 { Stage::PartiallyFilled } else { Stage::Working },
                order.status.clone(),
            ),
            fill_price: None,
            fills: Vec::new(),
            // IBKR says no time: 0, which the panel leaves blank.
            at: order.created.unwrap_or(0) / 1000,
            tag: None,
            tick: Some(steps.price_step),
        });
    }
    book.orders.sort_by(|a, b| b.at.cmp(&a.at));
    book
}

// ---------------------------------------------------------------- liquidation prices

/// Each position's liquidation price, by account number and contract, as
/// the desk last said.
static LIQUIDATION: RwLock<Option<HashMap<(String, String), f64>>> = RwLock::new(None);

fn keep_liquidations(snap: &Snapshot) {
    // Only the brokers this snapshot speaks for are replaced: a position
    // closed there loses its price, another desk's stay.
    let brokers: Vec<&str> =
        snap.accounts.iter().map(|a| a.broker.as_str()).chain(snap.positions.iter().map(|p| p.broker.as_str())).collect();
    let mut kept = LIQUIDATION.write().unwrap_or_else(|e| e.into_inner());
    let map = kept.get_or_insert_with(HashMap::new);
    map.retain(|(broker, _), _| !brokers.contains(&broker.as_str()));
    for held in &snap.positions {
        if let Some(at) = held.liquidation {
            map.insert((held.broker.clone(), held.symbol.clone()), at);
        }
    }
}

/// Keep `snap`'s liquidation prices, as a sign-in or a refresh does.
#[cfg(test)]
pub fn remember(snap: &Snapshot) {
    keep_liquidations(snap);
}

/// The liquidation price of what `account` (its number) holds of `contract`.
pub fn liquidation(account: &str, contract: &str) -> Option<f64> {
    LIQUIDATION
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()?
        .get(&(account.to_string(), contract.to_string()))
        .copied()
}

// ---------------------------------------------------------------- asking the desk

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder().timeout_global(Some(PATIENCE)).build().new_agent()
}

fn url_of(login: &Login) -> String {
    login.value(URL).map(str::trim).filter(|u| !u.is_empty()).unwrap_or(DEFAULT_URL).trim_end_matches('/').to_string()
}

/// The desk's snapshot, or why not, in a few words.
pub fn fetch(agent: &ureq::Agent, url: &str) -> Result<Snapshot, String> {
    let mut reply = agent.get(&format!("{url}/v1/snapshot")).call().map_err(|e| format!("the desk at {url}: {e}"))?;
    let text = reply.body_mut().read_to_string().map_err(|e| format!("the desk at {url}: {e}"))?;
    serde_json::from_str(&text).map_err(|e| format!("the desk at {url} answered something else: {e}"))
}

// ---------------------------------------------------------------- the service

pub struct DeskService;

impl TradingService for DeskService {
    fn id(&self) -> &'static str {
        ID
    }

    fn label(&self) -> &'static str {
        LABEL
    }

    fn signs_in_to(&self, login: &Login) -> Option<String> {
        Some(url_of(login))
    }

    /// No password: the desk answers the tailnet alone, and only reads.
    fn keep_password(&self, _: &dyn Secrets, _: &Login, _: &str) -> Result<(), String> {
        Ok(())
    }

    fn forget_password(&self, _: &dyn Secrets, _: &Login, _: bool) -> Result<(), String> {
        Ok(())
    }

    fn sign_in(&self, login: &Login, changed: Box<dyn Fn(Change) + Send + Sync>) -> Result<Arc<dyn Session>, String> {
        let url = url_of(login);
        let agent = agent();
        let first = fetch(&agent, &url)?;
        keep_liquidations(&first);
        if let Ok(alerts) = super::alerts::fetch(&agent, &url) {
            super::alerts::keep(alerts);
        }
        if let Ok(overview) = super::desk_overview::fetch(&agent, &url) {
            super::desk_overview::keep(overview);
        }
        let session = Arc::new(DeskSession {
            login: login.id.clone(),
            url,
            snapshot: Mutex::new(first),
            reachable: Mutex::new(None),
            stop: AtomicBool::new(false),
        });
        let watched = Arc::downgrade(&session);
        std::thread::Builder::new()
            .name("cockpit desk".into())
            .spawn(move || watch(watched, agent, changed))
            .map_err(|e| e.to_string())?;
        Ok(session)
    }

    fn signs_in_saved(&self, _: &Login) -> bool {
        true
    }
}

/// Ask the desk every [`EVERY`] while the session lives, telling the window
/// when what it shows moved, when the desk stopped answering and when it is
/// back.
fn watch(session: std::sync::Weak<DeskSession>, agent: ureq::Agent, changed: Box<dyn Fn(Change) + Send + Sync>) {
    loop {
        std::thread::sleep(EVERY);
        let Some(session) = session.upgrade() else { return };
        if session.stop.load(Ordering::Relaxed) {
            return;
        }
        match fetch(&agent, &session.url) {
            Ok(fresh) => {
                let was_down = session.reachable.lock().unwrap().take().is_some();
                let moved = {
                    let mut held = session.snapshot.lock().unwrap();
                    let moved = !held.same_as(&fresh);
                    *held = fresh.clone();
                    moved
                };
                keep_liquidations(&fresh);
                // The alerts' lines move with them: set or taken off from
                // the chart's menu, from the bar or by Minerva.
                let alerts_moved = super::alerts::fetch(&agent, &session.url).is_ok_and(super::alerts::keep);
                let overview_moved = super::desk_overview::due() && super::desk_overview::fetch(&agent, &session.url).is_ok_and(super::desk_overview::keep);
                let moved = moved || alerts_moved || overview_moved;
                if was_down {
                    changed(Change::Back);
                } else if moved {
                    changed(Change::Moved);
                }
            }
            Err(why) => {
                let mut down = session.reachable.lock().unwrap();
                if down.is_none() {
                    *down = Some(why);
                    drop(down);
                    changed(Change::Moved);
                }
            }
        }
    }
}

struct DeskSession {
    login: String,
    url: String,
    snapshot: Mutex<Snapshot>,
    /// Why the desk is not answering, while it is not.
    reachable: Mutex<Option<String>>,
    stop: AtomicBool,
}

const READ_ONLY: &str = "Bitget is read-only in the cockpit: trade it through the desk's bitget CLI";
const NEEDS_STOP: &str =
    "every IBKR entry needs a stop (the desk's risk guard): pick an order template with a stop, then send again";

fn refused() -> Failure {
    Failure::Refused(READ_ONLY.into())
}

/// The broker the desk trades from the chart.
const TRADES: &str = "ibkr";

/// Ask the desk's API to do something: its answer, or what became of it.
fn desk(url: &str, path: &str, body: serde_json::Value) -> Result<serde_json::Value, Failure> {
    match super::desk_api::call(url, "POST", path, Some(body)) {
        super::desk_api::Answer::Done(said) => Ok(said),
        super::desk_api::Answer::Refused(why) => Err(Failure::Refused(why)),
        super::desk_api::Answer::Unknown(why) => Err(Failure::Unanswered(why)),
    }
}

/// The desk's order for an entry and its exits, or why the desk cannot
/// place it: one stop for the whole order, at most one target.
fn order_body(order: &OrderRequest, exits: &brackets::Exits, tick: f64) -> Result<serde_json::Value, String> {
    let [stop] = exits.stops.as_slice() else {
        return Err(if exits.stops.is_empty() { NEEDS_STOP.into() } else { "the desk places one stop for the whole order".into() });
    };
    if stop.qty != order.qty || exits.targets.len() > 1 || exits.targets.iter().any(|t| t.qty != order.qty) {
        return Err("the desk places one stop and at most one target, each for the whole order".into());
    }
    let size = super::lots::step_of(&order.contract).unwrap_or(1.0) * f64::from(order.qty);
    let mut body = serde_json::json!({
        "symbol": order.contract,
        "side": match order.side { Side::Buy => "buy", Side::Sell => "sell" },
        "qty": size,
        "stop_off": f64::from(stop.ticks) * tick,
        "yes": true,
    });
    match (order.kind, order.price) {
        (OrderKind::Market, _) => {}
        (OrderKind::Limit, Some(price)) => body["limit"] = serde_json::json!(price),
        _ => return Err("the desk enters at the market or at a limit".into()),
    }
    if let Some(target) = exits.targets.first() {
        body["target_off"] = serde_json::json!(f64::from(target.ticks) * tick);
    }
    Ok(body)
}

impl Session for DeskSession {
    fn accounts(&self) -> Vec<Account> {
        self.snapshot
            .lock()
            .unwrap()
            .accounts
            .iter()
            .map(|account| Account {
                login: self.login.clone(),
                id: account.broker.clone(),
                name: Some(account_name(account)),
                currency: Some(account.currency.clone()).filter(|c| !c.is_empty()),
                balance: account.equity,
            })
            .collect()
    }

    /// Entries at the market or a limit, each as a bracket with its stop
    /// (IBKR's, through the desk); ✕ closes; the desk's own orders cancel.
    /// Bitget's account is offered the same and refused: it trades
    /// through its own CLI.
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            kinds: vec![OrderKind::Market, OrderKind::Limit],
            flatten: true,
            // `desk close` takes off the desk's stop and target first.
            flatten_cancels: true,
            cancel_all: false,
            modify: false,
            link: Linking::None,
            history: false,
            snapshot: true,
            brackets: true,
            // IBKR holds the bracket whether or not the app runs.
            bracket_holder: crate::trading::Holder::TradingService,
        }
    }

    /// Simulated only when every broker the desk reads is a demo account.
    fn is_simulated(&self) -> bool {
        let snap = self.snapshot.lock().unwrap();
        !snap.accounts.is_empty() && snap.accounts.iter().all(|a| a.mode == "demo" || a.mode == "paper")
    }

    fn contract_for(&self, instrument: &omacharts_engine::Instrument) -> Result<Contract, Refusal> {
        let symbol = contract_of(instrument).ok_or(Refusal::NotTradable)?;
        // A share not yet held or ordered has no step from the desk: a cent,
        // which the desk puts on IBKR's own tick before sending.
        let share = matches!(instrument.kind, omacharts_engine::InstrumentKind::Equity | omacharts_engine::InstrumentKind::Etf);
        let tick = self.snapshot.lock().unwrap().steps(&symbol).map(|i| i.price_step).or(share.then_some(0.01));
        Ok(Contract { symbol, exchange: EXCHANGE.into(), tick })
    }

    /// The broker's own mark, which is what its P&L is worked out at.
    fn price_of(&self, contract: &str, _exchange: &str) -> Option<f64> {
        self.snapshot.lock().unwrap().positions.iter().find(|held| held.symbol == contract)?.mark
    }

    fn book(&self) -> Book {
        book_of(&self.snapshot.lock().unwrap())
    }

    fn refresh(&self) -> Result<(), String> {
        let fresh = fetch(&agent(), &self.url)?;
        keep_liquidations(&fresh);
        *self.snapshot.lock().unwrap() = fresh;
        Ok(())
    }

    fn history(&self, _account: &str, _from: i64, _to: i64) -> Result<Vec<Order>, Failure> {
        Err(refused())
    }

    /// A plain order: an entry without a stop, which the guard refuses.
    fn place(&self, order: &OrderRequest) -> Result<String, Failure> {
        match order.account == TRADES {
            true => Err(Failure::Refused(NEEDS_STOP.into())),
            false => Err(refused()),
        }
    }

    fn place_bracket(&self, order: &OrderRequest, exits: &brackets::Exits) -> Result<String, Failure> {
        if order.account != TRADES {
            return Err(refused());
        }
        let tick = self.snapshot.lock().unwrap().steps(&order.contract).map_or(0.01, |i| i.price_step);
        let body = order_body(order, exits, tick).map_err(Failure::Refused)?;
        let said = desk(&self.url, "/v1/orders", body)?;
        Ok(said["ids"]["entry"].as_i64().map_or_else(String::new, |id| id.to_string()))
    }

    fn cancel(&self, account: &str, basket: &str) -> Result<(), Failure> {
        if account != TRADES {
            return Err(refused());
        }
        desk(&self.url, "/v1/cancel", serde_json::json!({"id": basket, "yes": true})).map(|_| ())
    }

    fn modify(&self, _account: &str, _basket: &str, _price: f64) -> Result<(), Failure> {
        Err(refused())
    }

    fn link(&self, _account: &str, _baskets: &[String]) -> Result<(), Failure> {
        Err(refused())
    }

    fn cancel_all(&self, _account: &str) -> Result<(), Failure> {
        Err(refused())
    }

    /// The whole position at the market; says how many of the desk's own
    /// orders on it were taken off first.
    fn flatten(&self, account: &str, contract: &str, _exchange: &str) -> Result<usize, Failure> {
        if account != TRADES {
            return Err(refused());
        }
        let cfd = self.snapshot.lock().unwrap().positions.iter().any(|p| p.broker == TRADES && p.symbol == contract && p.category == "CFD");
        let said = desk(&self.url, "/v1/close", serde_json::json!({"symbol": contract, "cfd": cfd, "yes": true}))?;
        Ok(said["cancels_first"].as_array().map_or(0, Vec::len))
    }

    /// Never ends by itself: while the desk does not answer, the book stays
    /// as it last was and the session keeps asking.
    fn trouble(&self) -> Option<String> {
        None
    }

    fn sign_out(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot() -> Snapshot {
        serde_json::from_str(
            r#"{"ts": 1, "accounts": [{"broker": "bitget", "mode": "live", "trading_allowed": false, "halted": false,
                 "connected": true, "currency": "USDT", "equity": 6945.9, "unrealised_pnl": -11565.79, "hold_mode": "hedge_mode"}],
                "positions": [{"broker": "bitget", "symbol": "BTCUSDT", "side": "long", "size": 0.8707, "entry": 78150.1,
                 "mark": 64866.8, "liquidation": 56788.1, "unrealised_pnl": -11565.79, "return_pct": -84.73}],
                "orders": [{"broker": "bitget", "id": "7:sl", "symbol": "BTCUSDT", "side": "sell", "kind": "stop_loss",
                 "qty": 0.8707, "price": 57000, "filled": 0, "status": "pending", "created": 1795100000000},
                           {"broker": "bitget", "id": "7:tp", "symbol": "BTCUSDT", "side": "sell", "kind": "take_profit",
                 "qty": 0.8707, "price": 90000, "filled": 0, "status": "pending", "created": 1795100000000}],
                "instruments": [{"broker": "bitget", "symbol": "BTCUSDT", "size_step": 0.0001, "price_step": 0.1}],
                "errors": []}"#,
        )
        .unwrap()
    }

    /// The desk's snapshot in upstream's words: the position in size steps,
    /// worth a step a point, so upstream's P&L is the broker's; its exits as
    /// a stop and a limit closing it.
    #[test]
    fn the_desks_book_in_upstreams_words() {
        let book = book_of(&snapshot());
        let held = book.position("bitget", "BTCUSDT").unwrap();
        assert_eq!((held.net, held.avg, held.point, held.tick), (8707, Some(78150.1), Some(0.0001), Some(0.1)));
        assert!((held.open_pnl_at(64866.8).unwrap() - (-11565.77)).abs() < 0.05);
        assert_eq!(held_tag(held.net, &held.contract), "▲ 0.8707");
        let working: Vec<(OrderKind, Side, u32, Option<f64>)> =
            book.working("bitget", "BTCUSDT").map(|o| (o.kind, o.side, o.qty, o.price)).collect();
        assert!(working.contains(&(OrderKind::Stop, Side::Sell, 8707, Some(57000.0))), "{working:?}");
        assert!(working.contains(&(OrderKind::Limit, Side::Sell, 8707, Some(90000.0))), "{working:?}");
        assert_eq!(book.money("bitget").and_then(|m| m.balance), Some(6945.9));
    }

    /// A USD share in a CHF account: its P&L, and what a point is worth, in CHF.
    #[test]
    fn a_foreign_shares_pnl_is_in_the_accounts_currency() {
        let mut snap = snapshot();
        snap.positions.push(DeskPosition { broker: "ibkr".into(), symbol: "AAPL".into(), side: "long".into(), size: 100.0, entry: 350.0, unrealised_pnl: 200.0, fx: Some(0.85), ..Default::default() });
        snap.instruments.push(DeskInstrument { broker: "ibkr".into(), symbol: "AAPL".into(), size_step: 1.0, price_step: 0.01 });
        let book = book_of(&snap);
        let held = book.position("ibkr", "AAPL").unwrap();
        assert_eq!((held.open_pnl, held.point), (Some(170.0), Some(0.85)));
        assert!((held.open_pnl_at(352.0).unwrap() - 170.0).abs() < 1e-9);
    }

    #[test]
    fn a_coin_trades_as_its_perpetual_and_a_share_as_yahoo_writes_it() {
        let coin = crate::trading::fake::tests::instrument;
        use omacharts_engine::InstrumentKind::*;
        assert_eq!(contract_of(&coin("BTC", Crypto)).as_deref(), Some("BTCUSDT"));
        assert_eq!(contract_of(&coin("BTCUSDT", Crypto)).as_deref(), Some("BTCUSDT"));
        assert_eq!(contract_of(&coin("SPY", Etf)).as_deref(), Some("SPY"));
        assert_eq!(contract_of(&coin("aapl", Equity)).as_deref(), Some("AAPL"));
        let mut nestle = coin("NESN", Equity);
        nestle.suffix = Some("SW".into());
        assert_eq!(contract_of(&nestle).as_deref(), Some("NESN.SW"), "a Swiss share as the desk writes IBKR's");
        assert_eq!(contract_of(&coin("EURUSD", Fx)), None);
    }

    #[test]
    fn the_liquidation_price_is_kept_by_account_and_contract() {
        keep_liquidations(&snapshot());
        assert_eq!(liquidation("bitget", "BTCUSDT"), Some(56788.1));
        assert_eq!(liquidation("bitget", "ETHUSDT"), None);
    }

    #[test]
    fn accounts_are_named_by_broker_and_mode() {
        assert_eq!(account_name(&snapshot().accounts[0]), "Bitget (live)");
        let ibkr = DeskAccount { broker: "ibkr".into(), mode: "paper".into(), ..Default::default() };
        assert_eq!(account_name(&ibkr), "IBKR (paper)");
    }

    /// Everything that would send is refused, in words that say why.
    #[test]
    fn bitget_stays_read_only_and_an_ibkr_entry_needs_its_stop() {
        let session = DeskSession {
            login: "l".into(),
            url: DEFAULT_URL.into(),
            snapshot: Mutex::new(snapshot()),
            reachable: Mutex::new(None),
            stop: AtomicBool::new(false),
        };
        assert_eq!(session.capabilities().kinds, [OrderKind::Market, OrderKind::Limit]);
        assert!(session.capabilities().brackets);
        assert_eq!(session.flatten("bitget", "BTCUSDT", EXCHANGE), Err(refused()));
        let mut bitget_buy = ibkr_buy(OrderKind::Market, None);
        bitget_buy.account = "bitget".into();
        assert_eq!(session.place(&bitget_buy), Err(refused()));
        assert_eq!(session.place(&ibkr_buy(OrderKind::Market, None)), Err(Failure::Refused(NEEDS_STOP.into())));
        assert_eq!(session.cancel("bitget", "7:sl"), Err(refused()));
        assert_eq!(session.modify("bitget", "7:sl", 58000.0), Err(refused()));
        assert!(!session.is_simulated(), "live is live");
    }

    fn ibkr_buy(kind: OrderKind, price: Option<f64>) -> OrderRequest {
        OrderRequest {
            account: "ibkr".into(),
            contract: "AAPL".into(),
            exchange: EXCHANGE.into(),
            side: Side::Buy,
            qty: 10,
            kind,
            price,
            tag: "t".into(),
        }
    }

    #[test]
    fn an_ibkr_bracket_becomes_a_desk_order_with_its_stop_and_target() {
        let exits = brackets::Exits::single(10, Some(1000), Some(500));
        let body = order_body(&ibkr_buy(OrderKind::Limit, Some(300.0)), &exits, 0.01).unwrap();
        assert_eq!(body, serde_json::json!({"symbol": "AAPL", "side": "buy", "qty": 10.0, "limit": 300.0, "stop_off": 5.0, "target_off": 10.0, "yes": true}));
        let market = order_body(&ibkr_buy(OrderKind::Market, None), &brackets::Exits::single(10, None, Some(200)), 0.01).unwrap();
        assert_eq!(market, serde_json::json!({"symbol": "AAPL", "side": "buy", "qty": 10.0, "stop_off": 2.0, "yes": true}));
    }

    #[test]
    fn the_desk_refuses_what_its_guard_would() {
        let no_stop = brackets::Exits::single(10, Some(1000), None);
        assert!(order_body(&ibkr_buy(OrderKind::Market, None), &no_stop, 0.01).unwrap_err().contains("needs a stop"));
        let half = brackets::Exits::single(5, None, Some(500));
        assert!(order_body(&ibkr_buy(OrderKind::Market, None), &half, 0.01).is_err(), "a stop for part of the order");
        assert!(order_body(&ibkr_buy(OrderKind::Stop, Some(360.0)), &brackets::Exits::single(10, None, Some(500)), 0.01).is_err());
    }

}
