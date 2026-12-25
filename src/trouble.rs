//! What Molly says when an agent runs into trouble: what happened in plain words. The chat keeps
//! the agent's own words, which the notice shows behind Details.

use crate::thread::{Item, NoticeAction, Thread};

const OFFLINE: &str = "Couldn’t connect. Check your internet connection.";
/// While the agent, or Molly for it, keeps trying.
pub const WAITING: &str = "Waiting for a connection";
const BUSY: &str = "The service is busy right now.";
const BROKE: &str = "The service had a problem.";
/// How the notice of a turn begins that a crash or a kill of Molly cut short.
pub const CLOSED: &str = "Molly closed before this finished.";
const NO_COPY: &str = "Couldn’t open this chat’s copy.";

/// Whether a notice says that something went wrong or was stopped. A usage limit is on the chat box.
pub fn is(item: &Item) -> bool {
    let Item::Notice { text, error, action } = item else { return false };
    let ended = || {
        text == "Stopped"
            || text == crate::thread::NOT_SENT_YET
            || says(text, &["Molly closed before", "when Molly closed.", "when Molly quit.", "Not sent because"])
    };
    !crate::limits::is_notice(item) && (*error || action.is_some() || ended())
}

/// The sentence for the working line.
pub fn line(item: &Item) -> &str {
    let Item::Notice { text, error, action } = item else { return "" };
    let said = plainly(text, *error, *action);
    // One sentence is a label, like the work it takes the place of.
    said.strip_suffix('.').filter(|one| !one.contains(". ")).unwrap_or(said)
}

fn says(said: &str, any: &[&str]) -> bool {
    any.iter().any(|s| said.contains(s))
}

/// Whether an agent says it can't reach its service, in the code of the failed call or the words of
/// the library that made it. One that names this computer (a model or a proxy that runs here) has
/// nothing to do with the internet.
fn unreachable(said: &str) -> bool {
    says(
        said,
        &[
            "econnrefused",
            "econnreset",
            "enotfound",
            "etimedout",
            "eai_again",
            "enetunreach",
            "ehostunreach",
            "und_err_connect",
            "fetch failed",
            "connection reset",
            "unable to connect",
            "cannot connect to api",
            "connection error",
            "error sending request",
            "could not resolve host",
            "dns error",
            "network is unreachable",
            // Claude Code's own words. A request that timed out or a stream that ended can be the
            // service's doing, and each new try of those would cost its person something.
            "connection lost while your computer was asleep",
            "connection lost mid-response",
            "connection closed before the response finished",
            "reach the api server",
            "a firewall or proxy may be blocking it",
            "socket connection was closed unexpectedly",
        ],
    ) && !says(said, &["localhost", "127.0.0.1", "[::1]", "0.0.0.0"])
}

/// Whether a failure's words say that the agent couldn't reach its service.
pub fn is_offline(text: &str) -> bool {
    unreachable(&text.to_lowercase())
}

fn busy(said: &str) -> bool {
    says(
        said,
        &[
            "overloaded",
            "at capacity",
            "high demand",
            "too many requests",
            "rate limit",
            "error: 429",
            "error: 503",
            "error: 529",
        ],
    )
}

fn broke(said: &str) -> bool {
    says(said, &["internal server error", "bad gateway", "gateway timeout", "error: 500", "error: 502", "error: 504"])
}

/// Whether an agent says it can't work because nobody is signed in to it. A key set outside it is
/// not something signing in mends.
pub fn signed_out(said: &str) -> bool {
    let said = said.to_lowercase();
    says(
        &said,
        &[
            "not logged in",
            "run /login",
            "please sign in again",
            "log out and sign in again",
            "missing bearer",
            "oauth token has expired",
            "oauth token revoked",
            "oauth token has been revoked",
            "oauth session expired",
        ],
    ) && !says(&said, &["unset "])
}

/// What the notice of a failure says to people: Molly's words, or the part of the agent's that
/// says something.
pub fn plainly(text: &str, error: bool, action: Option<NoticeAction>) -> &str {
    if action == Some(NoticeAction::WorktreeFailed) {
        return NO_COPY;
    }
    // The button goes on from there. What to look at before sending the message again is said beside that.
    if text.starts_with(CLOSED) {
        return CLOSED;
    }
    if !error || !matches!(action, None | Some(NoticeAction::SendAgain)) || crate::limits::says_limit(text) {
        return text;
    }
    let said = text.to_lowercase();
    if unreachable(&said) {
        return OFFLINE;
    }
    if busy(&said) {
        return BUSY;
    }
    if broke(&said) {
        return BROKE;
    }
    const STOPPED: &str = " stopped unexpectedly.";
    if let Some(at) = text.find(STOPPED) {
        return &text[..at + STOPPED.len()];
    }
    message(text).unwrap_or(text).trim().lines().next().unwrap_or(text)
}

/// The words in a reply meant for programs, `{"error":{"message":"…"}}`.
fn message(text: &str) -> Option<&str> {
    let (_, rest) = text[text.find('{')?..].split_once("\"message\"")?;
    let rest = rest.trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?;
    let words = &rest[..rest.find('"')?];
    (!words.is_empty() && !words.contains('\\')).then_some(words)
}

/// What an agent that keeps trying by itself is waiting for. Anything else it says it's doing
/// stands as it is.
pub fn trying(name: &str, line: String) -> String {
    let said = line.to_lowercase();
    if unreachable(&said) || says(&said, &["connection failed", "stream disconnected"]) {
        return WAITING.into();
    }
    if !says(&said, &["retrying", "will retry", "retry attempt", "reconnecting"]) {
        return line;
    }
    if busy(&said) { format!("{name} is busy. Trying again") } else { format!("{name} had a problem. Trying again") }
}

/// The agent says `line` about what it's doing: Molly's words for it stand on the line.
pub fn status(t: &mut Thread, name: &str, line: Option<String>) {
    let line = line.filter(|l| !l.trim().is_empty());
    t.agent_status = line.clone().map(|l| trying(name, l));
    t.trying = t.agent_status.clone().zip(line).filter(|(said, own)| said != own);
}

/// The agent's own words, while Molly's stand on the line for them.
pub fn retry(t: &Thread) -> Option<&str> {
    let (said, own) = t.trying.as_ref()?;
    (t.agent_status.as_ref() == Some(said)).then_some(own)
}

/// Whether the notice at `at` ended a turn that had begun its work. Then the agent can go on from
/// there, rather than hear the same request twice.
pub fn cut_short(t: &Thread, at: usize) -> bool {
    matches!(t.items.get(at), Some(Item::Notice { action: Some(NoticeAction::SendAgain), .. }))
        && t.items[..at]
            .iter()
            .rev()
            .take_while(|i| !matches!(i, Item::User { .. }))
            .any(|i| matches!(i, Item::Assistant { .. } | Item::Tool { .. }))
}

/// Whether the chat's latest turn waits, cut short, for someone to carry it on.
pub fn waits(t: &Thread) -> bool {
    t.reconnect.is_none() && t.items.len().checked_sub(1).is_some_and(|last| cut_short(t, last))
}

#[cfg(test)]
mod tests {
    use super::*;

    const AGAIN: Option<NoticeAction> = Some(NoticeAction::SendAgain);

    #[test]
    fn no_connection_reads_in_plain_words_wherever_a_chat_says_it() {
        for said in [
            "Internal error: ECONNREFUSED: Unable to connect. Is the computer able to access the url?",
            "API Error: Connection error.",
            "request to https://api.example.com failed, reason: getaddrinfo ENOTFOUND api.example.com",
            "stream disconnected before completion: error sending request for url (https://api.example.com/responses)",
            "TypeError: fetch failed",
            "Internal error: connection reset by peer",
        ] {
            assert_eq!(plainly(said, true, AGAIN), OFFLINE, "{said}");
            let mut t = Thread::new(1, "Tea".into(), None);
            t.push(Item::Notice { text: said.into(), error: true, action: AGAIN });
            assert_eq!(t.activity_detail(false), OFFLINE);
            assert!(
                matches!(&t.items[0], Item::Notice { text, .. } if text == said),
                "the chat keeps the agent's own words"
            );
        }
        for said in ["connect ECONNREFUSED 127.0.0.1:11434", "Unable to connect to http://localhost:1234/v1"] {
            assert_eq!(plainly(said, true, AGAIN), said, "not about the internet");
        }
        assert_eq!(plainly("fetch failed", true, None), OFFLINE, "sent again since");
    }

    #[test]
    fn a_failure_says_what_happened_and_never_hides_one_it_does_not_know() {
        for (said, plain) in [
            (r#"API Error: 529 {"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"#, BUSY),
            ("API Error: 500 Internal server error", BROKE),
            (
                r#"API Error: 400 {"type":"error","error":{"type":"invalid_request_error","message":"The prompt is too long."}}"#,
                "The prompt is too long.",
            ),
            (r#"API Error: 400 {"message":"He said \"no\""}"#, r#"API Error: 400 {"message":"He said \"no\""}"#),
            (
                "Claude Code stopped unexpectedly. thread 'main' panicked (exit 101)",
                "Claude Code stopped unexpectedly.",
            ),
            ("The model said no.\n  at run (cli.js:1)", "The model said no."),
            ("Something new", "Something new"),
            ("Usage limit reached. Resets at 5 PM.", "Usage limit reached. Resets at 5 PM."),
        ] {
            assert_eq!(plainly(said, true, AGAIN), plain, "{said}");
        }
    }

    #[test]
    fn being_signed_out_is_told_from_a_key_that_signing_in_would_not_mend() {
        for said in [
            "Not logged in · Please run /login",
            "Your access token could not be refreshed because your refresh token was revoked. Please log out and sign in again.",
            "unexpected status 401 Unauthorized: Missing bearer or basic authentication in header",
            "Failed to authenticate. API Error: 401 OAuth token has expired. Please obtain a new token or refresh your existing token.",
            "Failed to authenticate. API Error: 401 OAuth token has been revoked. Please obtain a new token.",
            "Failed to authenticate: OAuth session expired and could not be refreshed",
            "Login expired · Please run /login",
        ] {
            assert!(signed_out(said), "{said}");
        }
        for said in [
            "Your organization has disabled API key authentication · Unset ANTHROPIC_API_KEY and run /login to sign in",
            "Failed to authenticate: OAuth token revoked. Set CLAUDE_CODE_OAUTH_TOKEN to a new token from `claude setup-token`, or unset it and run `claude auth login`.",
            "API Error: 500 Internal server error",
        ] {
            assert!(!signed_out(said), "{said}");
        }
    }

    #[test]
    fn an_agent_that_keeps_trying_says_what_it_waits_for() {
        for (line, plain) in [
            ("Claude Code is retrying (attempt 2 of 10): the API is overloaded", "Codex is busy. Trying again"),
            ("Claude Code is retrying (attempt 2 of 10): the connection failed", "Waiting for a connection"),
            (
                "Codex is retrying: Reconnecting... 2/5 (stream disconnected before completion)",
                "Waiting for a connection",
            ),
            ("Pi is retrying · attempt 2", "Codex had a problem. Trying again"),
            ("Compacting conversation", "Compacting conversation"),
        ] {
            assert_eq!(trying("Codex", line.into()), plain);
        }
    }

    /// Claude Code 2.1.357's own words. Not known, the turn just ends with an error
    /// and nothing goes on once the connection is back.
    #[test]
    fn a_connection_lost_in_an_agents_own_words_is_known() {
        for said in [
            "API Error: Connection lost while your computer was asleep",
            "API Error: Connection lost mid-response. The response above may be incomplete.",
            "API Error: Connection closed before the response finished",
            "API Error: Can't reach the API server \u{2014} check your internet or DNS (FailedToOpenSocket)",
            "API Error: The socket connection was closed unexpectedly. For more information, pass `verbose: true` in the second argument to fetch()",
            "API Error: Connection refused \u{2014} a firewall or proxy may be blocking it (ConnectionRefused)",
        ] {
            assert!(is_offline(said), "{said}");
        }
        for other in [
            "stream disconnected before completion: Incomplete response returned, reason: content_filter",
            "stream disconnected before completion: stream closed before response.completed",
            "API Error: Request timed out",
            "MCP error -32000: Connection closed",
            "The database connection was lost",
            "The socket connection was closed unexpectedly (http://localhost:4000)",
        ] {
            assert!(!is_offline(other), "{other}");
        }
    }
}
