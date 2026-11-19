//! Bitget sizes in upstream's whole contracts.
//!
//! Upstream's trading types count whole contracts (`qty: u32`, `net: i32`),
//! as futures do. Bitget sizes are fractional (0.8707 BTC). The cockpit
//! counts Bitget's size step as one contract (0.0001 BTC for BTCUSDT) and
//! sets `point` to the step, so upstream's own P&L and R arithmetic comes out
//! right unchanged; only the words need a display hook (Phase 3).
//!
//! Found by the Phase 0 spike, 2026-11-19. These tests guard the assumption:
//! if a sync brings an upstream that values positions differently, they fail.

#[cfg(test)]
mod tests {
    use crate::trading::{held_tag, Position};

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

    /// Without the display hook the tag shows the count of steps. When the
    /// hook lands, this test changes to expect "▲ 0.8707".
    #[test]
    fn the_tag_counts_steps_until_the_display_hook_lands() {
        assert_eq!(held_tag(screenshot().net), "▲ 8707");
    }
}
