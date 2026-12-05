use std::ffi::OsString;
use std::fmt;
use std::str::FromStr;

/// The first argument that makes Twigo's binary pipe an agent's stdio to the
/// running app; `main()` checks for it before anything else starts.
pub const MODE: &str = "mcp";

pub(crate) const CLIENT_FLAG: &str = "--client";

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

/// The client of `twigo mcp --client <id>`, from the arguments after `mcp`;
/// `None` for any other arguments.
pub fn client_argument(args: &[OsString]) -> Option<ClientText> {
    match args {
        [flag, id] if flag == CLIENT_FLAG => id.to_str()?.parse().ok(),
        _ => None,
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

    fn args(args: &[&str]) -> Vec<OsString> {
        args.iter().map(OsString::from).collect()
    }

    #[test]
    fn the_client_is_the_one_value_of_the_flag() {
        let client = client_argument(&args(&["--client", "k3j9x"])).unwrap();
        assert_eq!(client.as_str(), "k3j9x");
    }

    #[test]
    fn any_other_arguments_name_no_client() {
        for given in [
            &[][..],
            &["--client"],
            &["k3j9x"],
            &["--client", "K3"],
            &["--client", ""],
            &["--client=k3j9x"],
            &["--client", "k3j9x", "extra"],
            &["extra", "--client", "k3j9x"],
            &["--clients", "k3j9x"],
        ] {
            assert!(client_argument(&args(given)).is_none(), "{given:?}");
        }
    }
}
