//! What the host needs before it starts: the kubeconfig, the token, the
//! page's origin and, if any, the seed and the address of the store's index,
//! from its environment, and the keyboard layout from its arguments.

use std::ffi::OsString;
use std::path::PathBuf;

use twigo_ipc::KeyboardLayout;

use crate::Gate;

/// The layouts `twigo-keyboard` recorded from macOS's installed ones, by the
/// name `--layout` takes.
const LAYOUTS: [(&str, &str); 5] = [
    (
        "us",
        include_str!("../../../crates/twigo-keyboard/layouts/us.json"),
    ),
    (
        "ukrainian",
        include_str!("../../../crates/twigo-keyboard/layouts/ukrainian.json"),
    ),
    (
        "german",
        include_str!("../../../crates/twigo-keyboard/layouts/german.json"),
    ),
    (
        "french",
        include_str!("../../../crates/twigo-keyboard/layouts/french.json"),
    ),
    (
        "dvorak",
        include_str!("../../../crates/twigo-keyboard/layouts/dvorak.json"),
    ),
];

/// The explicit mode's kubeconfig (ARCHITECTURE 5.5): its `kind-*` and
/// `kwok-*` contexts are the only ones the host serves.
const KUBECONFIG: &str = "TWIGO_KUBECONFIG";
/// What the page offers as the protocol `token.<token>`, made by whoever
/// starts the host.
const TOKEN: &str = "TWIGO_DEVHOST_TOKEN";
/// The exact origin of the page.
const ORIGIN: &str = "TWIGO_DEVHOST_ORIGIN";
/// A directory whose tree the host copies into its own before the core reads
/// the files there.
pub(crate) const SEED: &str = "TWIGO_DEVHOST_SEED";
/// The address of the store's index in place of its own, as the app's debug
/// and bench builds take it.
const INDEX: &str = "TWIGO_EXTENSIONS_INDEX";
/// The path of the MCP socket in place of the one `IDENTIFIER` gives, for the
/// host and for its `mcp` mode alike.
const MCP: &str = "TWIGO_DEVHOST_MCP";

/// What the host's MCP socket's place goes by, as an app's Tauri identifier
/// names its own: the snippets the host gives run `twigo-devhost mcp`, which
/// has no variable of the host's to read.
pub const IDENTIFIER: &str = "io.twigo.devhost";

/// The path `TWIGO_DEVHOST_MCP` names, when it is set and not empty.
pub fn mcp_socket(var: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    var(MCP).filter(|path| !path.is_empty()).map(PathBuf::from)
}

/// How the host starts. Without `Debug`, which would print the token.
pub struct Config {
    pub kubeconfig: PathBuf,
    pub layout: KeyboardLayout,
    pub seed: Option<PathBuf>,
    pub mcp: Option<PathBuf>,
    pub extensions_index: Option<String>,
    token: String,
    origin: String,
}

impl Config {
    /// Reads `args`, the arguments after the program's name, and the
    /// variables `var` gives, or says what is missing or wrong.
    pub fn read(
        args: impl IntoIterator<Item = OsString>,
        var: impl Fn(&str) -> Option<OsString>,
    ) -> Result<Self, String> {
        let layout = layout(args)?;
        let read = |name: &str| var(name).filter(|value| !value.is_empty());
        let (kubeconfig, token, origin) = (read(KUBECONFIG), read(TOKEN), read(ORIGIN));
        let seed = read(SEED).map(PathBuf::from);
        let mcp = mcp_socket(&var);
        let extensions_index = read(INDEX)
            .map(|url| url.into_string())
            .transpose()
            .map_err(|_| format!("{INDEX} is not text"))?;
        let missing: Vec<&str> = [
            (KUBECONFIG, kubeconfig.is_none()),
            (TOKEN, token.is_none()),
            (ORIGIN, origin.is_none()),
        ]
        .into_iter()
        .filter_map(|(name, missing)| missing.then_some(name))
        .collect();
        let (Some(kubeconfig), Some(token), Some(origin)) = (kubeconfig, token, origin) else {
            return Err(format!(
                "twigo-devhost cannot start without {}: {KUBECONFIG} names a kubeconfig whose \
                 kind-* and kwok-* contexts it serves, {TOKEN} is 64 hex characters the page \
                 offers, and {ORIGIN} the page's origin",
                missing.join(", ")
            ));
        };
        let token = token
            .into_string()
            .ok()
            .filter(|token| token.len() == 64 && token.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .ok_or_else(|| format!("{TOKEN} is not 64 hex characters"))?;
        let origin = origin
            .into_string()
            .map_err(|_| format!("{ORIGIN} is not text"))?;
        Ok(Self {
            kubeconfig: kubeconfig.into(),
            layout,
            seed,
            mcp,
            extensions_index,
            token,
            origin,
        })
    }

    /// The gate of a listener on `port`.
    pub fn gate(&self, port: u16) -> Gate {
        Gate::new(self.token.clone(), self.origin.clone(), port)
    }
}

/// The layout `--layout <name>` names, `us` without it.
fn layout(args: impl IntoIterator<Item = OsString>) -> Result<KeyboardLayout, String> {
    let names: Vec<&str> = LAYOUTS.iter().map(|(name, _)| *name).collect();
    let usage = || format!("twigo-devhost takes only --layout <{}>", names.join("|"));
    let mut args = args.into_iter();
    let mut name = OsString::from("us");
    while let Some(arg) = args.next() {
        if arg != "--layout" {
            return Err(usage());
        }
        name = args.next().ok_or_else(usage)?;
    }
    let (name, json) = LAYOUTS
        .iter()
        .find(|(known, _)| name == *known)
        .ok_or_else(usage)?;
    serde_json::from_str(json).map_err(|error| format!("the layout {name} does not parse: {error}"))
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    const GOOD: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789ABCDEF";

    fn read(args: &[&str], vars: &[(&str, &str)]) -> Result<Config, String> {
        let vars: HashMap<String, OsString> = vars
            .iter()
            .map(|(name, value)| ((*name).to_owned(), OsString::from(value)))
            .collect();
        Config::read(args.iter().map(OsString::from), |name| {
            vars.get(name).cloned()
        })
    }

    fn all() -> Vec<(&'static str, &'static str)> {
        vec![
            (KUBECONFIG, "/tmp/kind.yaml"),
            (TOKEN, GOOD),
            (ORIGIN, "http://127.0.0.1:1431"),
        ]
    }

    fn refusal(args: &[&str], vars: &[(&str, &str)]) -> String {
        read(args, vars).err().expect("refused")
    }

    #[test]
    fn it_starts_with_the_three_variables_and_the_us_layout_unless_told_another() {
        let config = read(&[], &all()).unwrap();
        assert_eq!(config.kubeconfig, PathBuf::from("/tmp/kind.yaml"));
        assert_eq!(config.layout.id, "com.apple.keylayout.US");
        assert_eq!(config.token, GOOD);
        assert_eq!(config.origin, "http://127.0.0.1:1431");
        let dvorak = read(&["--layout", "dvorak"], &all()).unwrap();
        assert_eq!(dvorak.layout.id, "com.apple.keylayout.Dvorak");
    }

    #[test]
    fn it_takes_a_seed_only_when_the_variable_is_set_and_not_empty() {
        assert_eq!(read(&[], &all()).unwrap().seed, None);
        let mut vars = all();
        vars.push((SEED, ""));
        assert_eq!(read(&[], &vars).unwrap().seed, None);
        vars.pop();
        vars.push((SEED, "/tmp/seed"));
        assert_eq!(
            read(&[], &vars).unwrap().seed,
            Some(PathBuf::from("/tmp/seed"))
        );
    }

    #[test]
    fn it_takes_an_mcp_socket_only_when_the_variable_is_set_and_not_empty() {
        assert_eq!(read(&[], &all()).unwrap().mcp, None);
        let mut vars = all();
        vars.push((MCP, ""));
        assert_eq!(read(&[], &vars).unwrap().mcp, None);
        vars.pop();
        vars.push((MCP, "/tmp/mcp.sock"));
        assert_eq!(
            read(&[], &vars).unwrap().mcp,
            Some(PathBuf::from("/tmp/mcp.sock"))
        );
    }

    #[test]
    fn it_takes_the_index_s_address_only_when_the_variable_is_set_and_not_empty() {
        assert_eq!(read(&[], &all()).unwrap().extensions_index, None);
        let mut vars = all();
        vars.push((INDEX, ""));
        assert_eq!(read(&[], &vars).unwrap().extensions_index, None);
        vars.pop();
        vars.push((INDEX, "http://127.0.0.1:8080/index.json"));
        assert_eq!(
            read(&[], &vars).unwrap().extensions_index.as_deref(),
            Some("http://127.0.0.1:8080/index.json")
        );
    }

    #[test]
    fn it_refuses_to_start_naming_each_variable_that_is_missing_or_empty() {
        for (name, _) in all() {
            let without: Vec<_> = all().into_iter().filter(|(n, _)| *n != name).collect();
            assert!(refusal(&[], &without).contains(name), "{name}");
            let mut empty = without.clone();
            empty.push((name, ""));
            assert!(refusal(&[], &empty).contains(name), "{name} empty");
        }
        let none = refusal(&[], &[]);
        assert!(
            none.contains(&format!("{KUBECONFIG}, {TOKEN}, {ORIGIN}")),
            "{none}"
        );
    }

    #[test]
    fn it_refuses_a_token_that_is_not_64_hex_characters_without_quoting_it() {
        for token in [&GOOD[1..], &format!("{GOOD}0"), &GOOD.replace('a', "g")] {
            let mut vars = all();
            vars[1] = (TOKEN, token);
            let refused = refusal(&[], &vars);
            assert!(refused.contains(TOKEN), "{refused}");
            assert!(!refused.contains(token), "{refused}");
        }
    }

    #[test]
    fn it_refuses_an_unknown_layout_and_any_other_argument() {
        for args in [&["--layout", "qwertz"][..], &["--layout"], &["--port", "1"]] {
            let refused = refusal(args, &all());
            assert!(
                refused.contains("--layout <us|ukrainian|german|french|dvorak>"),
                "{refused}"
            );
        }
    }

    #[test]
    fn every_recorded_layout_parses() {
        for (name, _) in LAYOUTS {
            assert!(read(&["--layout", name], &all()).is_ok(), "{name}");
        }
    }
}
