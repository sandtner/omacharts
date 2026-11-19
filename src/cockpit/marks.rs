//! What the cockpit lays over a chart beside upstream's trading marks: a
//! position's liquidation price, as a dashed line in the loss colour.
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
        let mut mark = PriceMark::new(format!("{ID}liquidation:{contract}"), at, "Liq", colour);
        mark.style = LineStyle::Dashed;
        mark.line = Some(1.0);
        mark.chip = Some(AxisChip { text: price(at), filled: false });
        marks.push(mark);
    }
    marks
}
