//! The languages a page is asked for.

/// The language itself, or English when there's none that reads as one.
pub fn usual(language: &str) -> &str {
    // RFC 5646 (4.4.1) has programs take 35 letters.
    let reads = !language.is_empty()
        && language.len() <= 35
        && language.split('-').all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_alphanumeric()));
    if reads { language } else { "en-US" }
}

/// It, then without its region, then English, which sites have most often.
pub fn accepted(language: &str) -> String {
    let language = usual(language);
    let mut all: Vec<&str> = Vec::new();
    for one in [language, language.split('-').next().unwrap_or(language), "en-US", "en"] {
        if !all.contains(&one) {
            all.push(one);
        }
    }
    all.join(",")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn english_comes_last() {
        for (language, expected) in [
            ("de-DE", "de-DE,de,en-US,en"),
            ("fr", "fr,en-US,en"),
            ("en-US", "en-US,en"),
            ("en-GB", "en-GB,en,en-US"),
            ("", "en-US,en"),
            ("x;q=1,y", "en-US,en"),
        ] {
            assert_eq!(accepted(language), expected);
        }
    }
}
