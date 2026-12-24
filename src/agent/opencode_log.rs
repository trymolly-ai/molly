//! What OpenCode 1 says only in its log: why a model turned the request down. It keeps trying by
//! itself, for hours once a free limit is used up, and its protocol has no word for that. Molly
//! starts it with its log on stderr and reads it here. OpenCode 2 ends the turn and says why.

use super::conn::Logged;

/// What puts OpenCode's log on stderr. Its level stays as it is: the two versions spell it
/// differently, and each won't start with the other's word.
pub const ARGS: [&str; 1] = ["--print-logs"];

pub fn read(line: &str) -> Logged {
    if !line.starts_with("timestamp=") || !line.contains(" level=") {
        return Logged::Other;
    }
    refusal(line).map_or(Logged::Routine, Logged::Refused)
}

/// Why the chat's own request failed, as a sentence. OpenCode's small requests on the side
/// (naming the chat) don't hold a turn up.
fn refusal(line: &str) -> Option<String> {
    if !line.contains(" level=ERROR ") || !line.contains(" message=\"stream error\" ") || line.contains(" small=true ")
    {
        return None;
    }
    let (_, said) = line.split_once(" error.error=\"")?;
    let said = unquote(said);
    // "AI_APICallError: …" names the class, which says nothing to a person.
    let said = match said.split_once(": ") {
        Some((class, rest)) if class.ends_with("Error") && !class.contains(' ') => rest,
        _ => &said,
    };
    // What follows the first sentence is about OpenCode's own app and plans.
    let said = said.lines().next().unwrap_or_default();
    let said = said.split_once(". ").map_or(said, |(first, _)| first).trim().trim_end_matches('.');
    (!said.is_empty()).then(|| said.to_owned())
}

/// A quoted value up to its closing quote, or to the end of a line that was cut short.
fn unquote(value: &str) -> String {
    let mut out = String::new();
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => break,
            '\\' => match chars.next() {
                Some('n') => out.push('\n'),
                Some(c) => out.push(c),
                None => break,
            },
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As OpenCode 1.19.6 printed it.
    const LIMIT: &str = r#"timestamp=2026-12-24T00:23:28.370Z level=ERROR run=8db580f4 message="stream error" providerID=opencode modelID=big-pickle session.id=ses_1 small=false agent=build mode=primary error.error="AI_APICallError: Free usage limit reached. Free models work in OpenCode (https://opencode.ai); subscribe to OpenCode Go to keep going: https://opencode.ai/go?utm_source=gateway""#;

    #[test]
    fn a_refused_request_says_why_in_one_sentence() {
        assert_eq!(refusal(LIMIT).as_deref(), Some("Free usage limit reached"));
        assert!(crate::limits::says_limit(&refusal(LIMIT).unwrap()));
        let busy = LIMIT
            .replace("Free usage limit reached. Free models", r#"The model \"big-pickle\" is overloaded. Free models"#);
        assert_eq!(refusal(&busy).as_deref(), Some("The model \"big-pickle\" is overloaded"));
        let plain = LIMIT.replace("AI_APICallError: Free usage limit reached. ", "Unable to connect: ");
        assert!(
            refusal(&plain).unwrap().starts_with("Unable to connect: Free models work"),
            "only an error's class goes"
        );
    }

    #[test]
    fn only_the_turns_own_refusals_count_and_the_rest_of_the_log_is_routine() {
        assert_eq!(read(LIMIT), Logged::Refused("Free usage limit reached".into()));
        assert_eq!(
            read(&LIMIT.replace("small=false", "small=true")),
            Logged::Routine,
            "naming the chat isn't the turn"
        );
        assert_eq!(read(&LIMIT.replace("level=ERROR", "level=INFO")), Logged::Routine);
        assert_eq!(read(r#"timestamp=1 level=ERROR run=1 message="stream error" error.error="""#), Logged::Routine);
        assert_eq!(
            read("Error: Cannot find module 'node:sqlite'"),
            Logged::Other,
            "what it says as it crashes is kept"
        );
    }
}
