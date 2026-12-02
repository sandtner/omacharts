//! Writing to the trading desk: its HTTP API on the mini (`desk serve`,
//! trading-desk `api.rs`), the same commands as its CLI behind a token.
//!
//! The token is the desk's `api-token`, copied once to
//! `~/.config/omacharts-cockpit/desk-token`. The answer is the desk's own
//! JSON; its HTTP status says what became of the request: 200 done, 504 the
//! outcome is not known (check, never send again), any other refused, with
//! the desk's `error`.

use serde_json::Value;
use std::time::Duration;

/// What became of a request.
#[derive(Debug)]
pub enum Answer {
    Done(Value),
    /// Refused, or not sent at all: nothing changed.
    Refused(String),
    /// Sent, but what became of it is not known.
    Unknown(String),
}

/// An order may wait on IBKR for its fill and its stop: long enough for that.
const PATIENCE: Duration = Duration::from_secs(120);

fn token() -> Option<String> {
    let dir = std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".config")))?;
    std::fs::read_to_string(dir.join("omacharts-cockpit/desk-token")).ok().map(|t| t.trim().to_string()).filter(|t| !t.is_empty())
}

/// What an HTTP status and the desk's answer mean.
pub fn answer_of(status: u16, said: Value) -> Answer {
    let why = || said["error"].as_str().map(String::from).unwrap_or_else(|| format!("the desk answered {status}"));
    match status {
        200 => Answer::Done(said),
        504 => Answer::Unknown(why()),
        _ => Answer::Refused(why()),
    }
}

/// `METHOD url+path` with `body`, the token on it. Blocking.
pub fn call(url: &str, method: &str, path: &str, body: Option<Value>) -> Answer {
    let Some(token) = token() else {
        return Answer::Refused("no desk token: copy the mini's ~/.local/share/trading-desk/api-token to ~/.config/omacharts-cockpit/desk-token".into());
    };
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(PATIENCE)).http_status_as_error(false).build().into();
    let address = format!("{}{path}", url.trim_end_matches('/'));
    let bearer = format!("Bearer {token}");
    let reply = match method {
        "GET" => agent.get(&address).header("Authorization", &bearer).call(),
        "DELETE" => agent.delete(&address).header("Authorization", &bearer).call(),
        _ => agent.post(&address).header("Authorization", &bearer).send_json(body.unwrap_or(Value::Null)),
    };
    match reply {
        Ok(mut reply) => {
            let status = reply.status().as_u16();
            let text = reply.body_mut().read_to_string().unwrap_or_default();
            answer_of(status, serde_json::from_str(&text).unwrap_or(Value::Null))
        }
        // Never reached the desk: nothing was sent.
        Err(e @ (ureq::Error::HostNotFound | ureq::Error::ConnectionFailed)) => Answer::Refused(format!("the desk at {url} did not answer: {e}")),
        // Reached it, then lost it: it may have been done.
        Err(e) => Answer::Unknown(format!("the desk at {url}: {e}; check before trying again")),
    }
}

/// The same, at the desk's usual address.
pub fn ask(method: &str, path: &str, body: Option<Value>) -> Answer {
    call(super::desk::DEFAULT_URL, method, path, body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_status_says_what_became_of_it() {
        assert!(matches!(answer_of(200, json!({"ids": {}})), Answer::Done(_)));
        assert!(matches!(answer_of(422, json!({"error": "no stop"})), Answer::Refused(w) if w == "no stop"));
        assert!(matches!(answer_of(504, json!({"error": "no answer"})), Answer::Unknown(_)));
        assert!(matches!(answer_of(401, Value::Null), Answer::Refused(w) if w.contains("401")));
    }
}
