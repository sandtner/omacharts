//! The right-hand sidebar, two pages in one place: upstream's watchlist and
//! the cockpit's Portfolio (`portfolio.rs`), one at a time, switched at the
//! sidebar's foot.
//!
//! Upstream mounts [`around`] where it mounted the watchlist, so the
//! sidebar still opens, closes and keeps its width as before: the window
//! shows and hides whatever its split's end child is. The watchlist itself
//! is untouched, only put on a page.
//!
//! Which page was in front is kept in the cockpit's settings, so the
//! sidebar opens as it was left.

use std::rc::Rc;

use adw::prelude::*;

use crate::store::Store;

/// The setting: whether Portfolio was in front.
pub const SHOW_PORTFOLIO: &str = "cockpit_sidebar_portfolio";
const WATCHLIST: &str = "watchlist";
const PORTFOLIO: &str = "portfolio";

/// Room the foot leaves on its right for the trading panel's toggle,
/// which sits over the window's bottom-right corner.
const CLEAR_OF_TOGGLE: i32 = 44;

/// The sidebar: `watchlist` and the Portfolio, with the switch under them.
/// `chart` puts a symbol (and its exchange suffix) on the charts as a
/// click on the watchlist would, and says whether it found it.
pub fn around(watchlist: &gtk::Box, store: Rc<Store>, chart: impl Fn(&str, Option<&str>) -> bool + 'static) -> gtk::Box {
    let portfolio = super::portfolio::Portfolio::new(Rc::new(chart));

    let pages = gtk::Stack::new();
    pages.set_vexpand(true);
    pages.set_hhomogeneous(true);
    pages.add_named(watchlist, Some(WATCHLIST));
    pages.add_named(&portfolio.widget, Some(PORTFOLIO));

    let to_watchlist = gtk::ToggleButton::with_label("Watchlist");
    let to_portfolio = gtk::ToggleButton::with_label("Portfolio");
    to_portfolio.set_group(Some(&to_watchlist));
    let switch = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    switch.add_css_class("linked");
    switch.add_css_class("cockpit-sidebar-switch");
    for button in [&to_watchlist, &to_portfolio] {
        button.add_css_class("flat");
        button.set_focus_on_click(false);
        switch.append(button);
    }
    switch.set_halign(gtk::Align::Start);
    let foot = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    foot.add_css_class("cockpit-sidebar-foot");
    foot.set_margin_start(6);
    foot.set_margin_end(CLEAR_OF_TOGGLE);
    foot.set_margin_top(4);
    foot.set_margin_bottom(4);
    foot.append(&switch);

    let shown = store.setting_bool(SHOW_PORTFOLIO, false);
    pages.set_visible_child_name(if shown { PORTFOLIO } else { WATCHLIST });
    to_portfolio.set_active(shown);
    to_watchlist.set_active(!shown);
    {
        let (pages, store) = (pages.clone(), store.clone());
        to_portfolio.connect_toggled(move |button| {
            let shown = button.is_active();
            pages.set_visible_child_name(if shown { PORTFOLIO } else { WATCHLIST });
            store.set_setting_bool(SHOW_PORTFOLIO, shown);
        });
    }

    let sidebar = gtk::Box::new(gtk::Orientation::Vertical, 0);
    sidebar.add_css_class("cockpit-sidebar");
    sidebar.append(&pages);
    sidebar.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    sidebar.append(&foot);
    // The page lives as long as the sidebar: the list `portfolio::redraw`
    // draws only holds it weakly.
    sidebar.connect_destroy(move |_| {
        let _ = &portfolio;
    });
    sidebar
}

/// Which page is in front: "watchlist" or "portfolio".
#[cfg(test)]
pub fn page_of(sidebar: &gtk::Box) -> Option<String> {
    sidebar.first_child()?.downcast::<gtk::Stack>().ok()?.visible_child_name().map(|n| n.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The watchlist stays itself on its page, and the page in front is
    /// the one left there last time.
    #[test]
    fn the_sidebar_opens_on_the_page_it_was_left_on() {
        crate::ui::on_gtk(|| {
            let store = Rc::new(Store::memory().expect("a store"));
            let watchlist = gtk::Box::new(gtk::Orientation::Vertical, 0);
            let sidebar = around(&watchlist, store.clone(), |_, _| true);
            assert_eq!(page_of(&sidebar).as_deref(), Some(WATCHLIST), "the watchlist first");
            assert!(watchlist.is_ancestor(&sidebar));
            assert_eq!(super::super::portfolio::open_pages(), 1, "the page outlives its building");
            store.set_setting_bool(SHOW_PORTFOLIO, true);
            let again = around(&gtk::Box::new(gtk::Orientation::Vertical, 0), store, |_, _| true);
            assert_eq!(page_of(&again).as_deref(), Some(PORTFOLIO));
        });
    }
}
