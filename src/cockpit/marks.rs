//! What the cockpit lays over a chart beside upstream's trading marks: a
//! position's liquidation price, as a dashed line in the loss colour, and the
//! desk's alerts, as dotted ones (`alerts.rs`).
//! Called from upstream's `apply_marks_to` (one line, `// cockpit:`).

use omacharts_chart::{AxisChip, PriceMark};
use omacharts_engine::indicators::LineStyle;

/// The marks' ids start with this, so nothing of upstream's takes them for its own.
pub const ID: &str = "cockpit:";

/// `marks` with the cockpit's added, for the account with the desk key
/// `account` (`login/number`) in `contract`; `colour` is the theme's loss
/// colour, `price` writes a price as the chart does.
pub fn with_marks(
    mut marks: Vec<PriceMark>,
    account: &str,
    contract: &str,
    colour: &str,
    price: &dyn Fn(f64) -> String,
) -> Vec<PriceMark> {
    let number = account.split_once('/').map_or(account, |(_, number)| number);
    if let Some(at) = super::desk::liquidation(number, contract) {
        // In the position's own label too, so it is there whatever the
        // chart's price range: "-12,992.17 USDT · Liq 56,788.1". Upstream
        // calls the chart's own position "position".
        if let Some(held) = marks.iter_mut().find(|mark| mark.id == "position") {
            let liq = format!("Liq {}", price(at));
            held.body = Some(match held.body.take() {
                Some(body) => format!("{body} · {liq}"),
                None => liq,
            });
        }
        let mut mark = PriceMark::new(format!("{ID}liquidation:{contract}"), at, "Liq", colour);
        mark.style = LineStyle::Dashed;
        mark.line = Some(1.0);
        mark.chip = Some(AxisChip { text: price(at), filled: false });
        marks.push(mark);
    }
    // The desk's alerts on this contract, as dotted lines.
    marks.extend(super::alerts::marks(contract, price));
    marks
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The liquidation price is a dashed line of its own, and in the
    /// position's label, where it shows whatever the price range.
    #[test]
    fn the_liquidation_price_is_a_line_and_in_the_positions_label() {
        let snap: super::super::desk::Snapshot = serde_json::from_str(
            r#"{"positions": [{"broker": "liqtest", "symbol": "BTCUSDT", "side": "long", "size": 0.8707,
                "entry": 78150.1, "liquidation": 56788.1, "unrealised_pnl": -12992.17}]}"#,
        )
        .unwrap();
        super::super::desk::remember(&snap);
        let mut held = PriceMark::new("position", 78150.1, "▲ 0.8707", "red");
        held.body = Some("-12,992.17 USDT".into());
        let price = |at: f64| format!("{at:.1}");
        let marks = with_marks(vec![held], "login/liqtest", "BTCUSDT", "red", &price);
        assert_eq!(marks[0].body.as_deref(), Some("-12,992.17 USDT · Liq 56788.1"));
        let line = marks.iter().find(|m| m.id.starts_with(ID)).expect("the line");
        assert_eq!((line.price, line.style, line.draggable), (56788.1, LineStyle::Dashed, false));
        // Another account's chart gets nothing.
        assert_eq!(with_marks(Vec::new(), "login/other", "BTCUSDT", "red", &price).len(), 0);
    }
}
