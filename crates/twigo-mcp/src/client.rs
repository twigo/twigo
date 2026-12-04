use std::fmt;
use std::str::FromStr;

/// The most characters a client id has.
const MAX_LEN: usize = 64;

/// The id of the agent a `twigo mcp` process serves, as `--client <id>` and
/// the preamble carry it: opaque text here, 1 to 64 characters of `a-z` and
/// `0-9`, which the policy parses as its own `ClientId`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ClientText(String);

#[derive(Debug, thiserror::Error)]
#[error("a client id is 1 to {MAX_LEN} characters of a-z and 0-9")]
pub struct InvalidClient;

impl ClientText {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl FromStr for ClientText {
    type Err = InvalidClient;

    fn from_str(text: &str) -> Result<Self, InvalidClient> {
        let fits = (1..=MAX_LEN).contains(&text.len());
        if fits
            && text
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        {
            Ok(Self(text.to_owned()))
        } else {
            Err(InvalidClient)
        }
    }
}

impl fmt::Display for ClientText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lowercase_letters_and_digits_of_1_to_64_characters_pass() {
        for text in ["a", "0", "k3j9x", &"a1".repeat(32)] {
            assert_eq!(text.parse::<ClientText>().unwrap().as_str(), text);
        }
    }

    #[test]
    fn anything_else_is_refused() {
        let long = "a".repeat(65);
        for text in [
            "", &long, "A", "a-b", "a_b", "a b", "a\n", "a\"", "é", "../x", "a\0",
        ] {
            assert!(text.parse::<ClientText>().is_err(), "{text:?}");
        }
    }
}
