//! The dialog a trading desk login is added in: where the desk is, asked
//! as it is typed whether it answers. No password: the desk answers the
//! tailnet alone, and only reads.

use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;

use super::desk::{self, DEFAULT_URL, URL};
use crate::trading::{self, Login, Typed};

const SIGN_IN: &str = "sign-in";
/// What a desk login's user is: there is none, but it must not be empty.
pub const USER: &str = "desk";
const CANCEL: &str = "cancel";

/// Ask for a login over `parent`, a new one or `known` again, and hand what
/// was typed to `signed` on Sign in. A new one is called "Trading desk",
/// numbered apart from the names `taken`.
pub fn ask(parent: &gtk::Widget, known: Option<&Login>, taken: &[String], signed: Box<dyn Fn(Typed)>) {
    let name = known.map_or_else(|| trading::numbered(desk::LABEL, taken), |login| login.name.clone());
    let dialog = adw::AlertDialog::new(
        Some("Connect the trading desk"),
        Some("Positions and orders from the desk on the mini, read-only."),
    );
    let list = gtk::ListBox::new();
    list.add_css_class("boxed-list");
    list.set_selection_mode(gtk::SelectionMode::None);

    let url = adw::EntryRow::new();
    url.set_title("Desk address");
    url.set_text(known.and_then(|login| login.value(URL)).unwrap_or(DEFAULT_URL));
    list.append(&url);

    let answer = adw::ActionRow::new();
    answer.set_use_markup(false);
    answer.add_css_class("property");
    list.append(&answer);

    dialog.set_extra_child(Some(&list));
    dialog.add_responses(&[(CANCEL, "Cancel"), (SIGN_IN, "Connect")]);
    dialog.set_response_appearance(SIGN_IN, adw::ResponseAppearance::Suggested);
    dialog.set_default_response(Some(SIGN_IN));
    dialog.set_close_response(CANCEL);

    // Asked on a thread whenever the address changes; only the latest
    // answer counts, and Connect waits for one that is a desk.
    let asked = Rc::new(Cell::new(0u64));
    let probe = {
        let (dialog, url, answer) = (dialog.clone(), url.clone(), answer.clone());
        move || {
            dialog.set_response_enabled(SIGN_IN, false);
            let address = url.text().trim().trim_end_matches('/').to_string();
            let ask = asked.get() + 1;
            asked.set(ask);
            answer.remove_css_class("error");
            answer.set_title("Asking…");
            let (tell, heard) = async_channel::bounded(1);
            std::thread::Builder::new()
                .name("cockpit desk probe".into())
                .spawn(move || {
                    let agent = ureq::Agent::config_builder()
                        .timeout_global(Some(std::time::Duration::from_secs(4)))
                        .build()
                        .new_agent();
                    let _ = tell.send_blocking(desk::fetch(&agent, &address));
                })
                .ok();
            let (dialog, answer, asked) = (dialog.clone(), answer.clone(), asked.clone());
            glib::spawn_future_local(async move {
                let Ok(found) = heard.recv().await else { return };
                if asked.get() != ask {
                    return;
                }
                match found {
                    Ok(snap) => {
                        let brokers: Vec<String> = snap.accounts.iter().map(|a| format!("{} {}", a.broker, a.mode)).collect();
                        answer.set_title(&format!(
                            "Desk answers: {} · {} position(s)",
                            if brokers.is_empty() { "no brokers".to_string() } else { brokers.join(", ") },
                            snap.positions.len()
                        ));
                        dialog.set_response_enabled(SIGN_IN, true);
                    }
                    Err(why) => {
                        answer.set_title(&why);
                        answer.add_css_class("error");
                    }
                }
            });
        }
    };
    probe();
    let again = Rc::new(probe);
    url.connect_changed(move |_| again());

    dialog.connect_response(None, move |_, response| {
        if response == SIGN_IN {
            signed(typed(&name, &url.text()));
        }
    });
    dialog.present(Some(parent));
}

/// What was typed, for a login called `name`.
fn typed(name: &str, url: &str) -> Typed {
    let url = match url.trim() {
        "" => DEFAULT_URL.to_string(),
        typed => typed.trim_end_matches('/').to_string(),
    };
    Typed {
        service: desk::ID.to_string(),
        name: name.to_string(),
        // Not a user anybody signs in as: upstream reads an empty user as
        // "no password kept" and would ask again after every Connect.
        user: USER.into(),
        password: String::new(),
        values: vec![(URL.into(), url)],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn left_empty_a_login_is_the_mini() {
        let t = typed("Trading desk", "  ");
        assert_eq!((t.service.as_str(), t.password.as_str(), t.user.as_str()), ("desk", "", USER), "a user, or it is asked for again and again");
        assert_eq!(t.values, vec![(URL.to_string(), DEFAULT_URL.to_string())]);
        assert_eq!(typed("x", "https://desk.example/").values[0].1, "https://desk.example");
    }
}
