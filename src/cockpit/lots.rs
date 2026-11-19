//! Bitget sizes in upstream's whole contracts.
//!
//! Upstream's trading types count whole contracts (`qty: u32`, `net: i32`),
//! as futures do. Bitget sizes are fractional (0.8707 BTC). The cockpit
//! counts Bitget's size step as one contract (0.0001 BTC for BTCUSDT) and
//! sets `point` to the step, so upstream's own P&L and R arithmetic comes out
//! right unchanged; only the words change, through [`size_text`], which
//! upstream's `trading/words.rs` calls (lines marked `// cockpit:`).
//!
//! The desk session registers each contract's step as it reads the desk
//! ([`register`]); a contract nobody registered (ESZ6 on Rithmic) reads as
//! the whole number it is.
//!
//! Found by the Phase 0 spike, 2026-11-19.

use std::collections::HashMap;
use std::sync::RwLock;

static STEPS: RwLock<Option<HashMap<String, f64>>> = RwLock::new(None);

/// Count sizes in `contract` in steps of `step`: 0.0001 for BTCUSDT.
pub fn register(contract: &str, step: f64) {
    if !(step.is_finite() && step > 0.0) {
        return;
    }
    let mut steps = STEPS.write().unwrap_or_else(|e| e.into_inner());
    steps.get_or_insert_with(HashMap::new).insert(contract.to_string(), step);
}

/// The step sizes in `contract` are counted in, if it is counted in steps.
pub fn step_of(contract: &str) -> Option<f64> {
    STEPS.read().unwrap_or_else(|e| e.into_inner()).as_ref()?.get(contract).copied()
}

/// How many steps `size` is: 0.8707 BTC in 0.0001 steps is 8707.
pub fn count(size: f64, step: f64) -> i64 {
    (size / step).round() as i64
}

/// The decimals a step is written with: 0.0001 → 4, 1 → 0.
fn places(step: f64) -> usize {
    let mut places = 0;
    let mut scaled = step;
    while places < 10 && (scaled - scaled.round()).abs() > 1e-9 {
        scaled *= 10.0;
        places += 1;
    }
    places
}

/// `count` contracts of `contract` as a person reads them: "0.8707" for
/// 8707 BTCUSDT steps, "2" for two ESZ6. No sign.
pub fn size_text(count: i64, contract: &str) -> String {
    match step_of(contract) {
        Some(step) => {
            let text = format!("{:.*}", places(step), count.unsigned_abs() as f64 * step);
            match text.contains('.') {
                true => text.trim_end_matches('0').trim_end_matches('.').to_string(),
                false => text,
            }
        }
        None => count.unsigned_abs().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::trading::{held_tag, net_text, Position};

    /// The position in Oliver's Bitget screenshot: 0.8707 BTC long from
    /// 78,150.1, last 64,866.8, which Bitget shows as −11,565.79 USDT.
    fn screenshot() -> Position {
        Position {
            account: "bitget".into(),
            contract: "BTCUSDT".into(),
            exchange: "BITGET".into(),
            net: 8707,
            avg: Some(78150.1),
            open_pnl: None,
            tick: Some(0.1),
            point: Some(0.0001),
        }
    }

    #[test]
    fn upstreams_pnl_is_right_for_a_position_counted_in_size_steps() {
        let pnl = screenshot().open_pnl_at(64866.8).unwrap();
        assert!((pnl - (-11565.77)).abs() < 0.05, "{pnl}");
    }

    /// Through the display hook, a contract counted in steps reads in its
    /// own unit; one that is not reads as upstream always wrote it.
    #[test]
    fn sizes_read_in_the_instruments_unit() {
        register("BTCUSDT", 0.0001);
        register("ETHUSDT", 0.01);
        assert_eq!(count(0.8707, 0.0001), 8707);
        assert_eq!(held_tag(screenshot().net, "BTCUSDT"), "▲ 0.8707");
        assert_eq!(held_tag(-150, "ETHUSDT"), "▼ 1.5");
        assert_eq!(net_text(8707, "BTCUSDT"), "+0.8707");
        assert_eq!(net_text(-2, "ESZ6"), "-2", "upstream's contracts are untouched");
        assert_eq!(held_tag(5, "ESZ6"), "▲ 5");
        assert_eq!(size_text(10000, "BTCUSDT"), "1");
    }
}
