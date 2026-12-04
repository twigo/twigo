//! Who is asking (ARCHITECTURE 6.4), which the layer knows from the clients
//! the request came through.

use std::fmt;
use std::str::FromStr;

use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use twigo_ipc::{BlockReason, Mode, RequestClass};

use crate::hex::{self, NotHex};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Actor {
    /// The webview's views and commands, the hub and discovery. It writes
    /// only through the clients of a plan a person confirmed.
    Ui,
    /// A terminal, reading Secrets as the user's own shell does.
    Terminal,
    /// An agent that `twigo mcp --client <id>` connects for the client of
    /// that id.
    Mcp(ClientId),
}

/// An MCP client as Twigo made it for a person, whose launch command
/// carries its text: 32 lowercase hexadecimal digits of 128 random bits.
/// Any process of the person's that presents it is that client.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ClientId([u8; 16]);

impl ClientId {
    /// A new id, of 128 bits from the OS's random source.
    pub(crate) fn mint() -> Self {
        let mut bytes = [0; 16];
        SystemRandom::new()
            .fill(&mut bytes)
            .expect("the OS's random source");
        Self(bytes)
    }
}

impl fmt::Display for ClientId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&hex::encode(&self.0))
    }
}

impl fmt::Debug for ClientId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ClientId({self})")
    }
}

impl FromStr for ClientId {
    type Err = NotHex;

    fn from_str(text: &str) -> Result<Self, NotHex> {
        hex::decode(text).map(Self)
    }
}

impl Serialize for ClientId {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for ClientId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

impl Actor {
    /// As the audit log and the User-Agent name it.
    pub fn name(self) -> &'static str {
        match self {
            Actor::Ui => "ui",
            Actor::Terminal => "terminal",
            Actor::Mcp(_) => "mcp",
        }
    }

    /// What the mode does with the class, on a context nobody marked where
    /// `unmarked`. An MCP client only reads, and never a Secret's values, in
    /// every mode: its reads and dry runs pass only where `granted` says a
    /// grant of the person's covers them, a read of Secrets too where
    /// `approved` says the core masks what it answers, and nothing approves
    /// the rest (D15). For the others reads, dry runs and reads of Secrets
    /// always pass, as both read Secrets in any mode, and a write or an exec
    /// passes only where `approved` says the person allowed it: the UI's in
    /// every mode once a plan they confirmed lists it, and then as the mode
    /// lets it; a terminal's in `guarded` by an approval its request asked
    /// for.
    pub(crate) fn decide(
        self,
        class: RequestClass,
        mode: Mode,
        unmarked: bool,
        allow_port_forward: bool,
        approved: impl Fn() -> bool,
        granted: impl Fn(ClientId) -> bool,
    ) -> Result<(), BlockReason> {
        use RequestClass::{DryRun, Exec, Forward, Read, SecretRead, Write};
        let class = match (self, class) {
            (Actor::Mcp(_), SecretRead) if approved() => Read,
            _ => class,
        };
        match (self, class, mode) {
            (Actor::Mcp(client), Read | DryRun, _) if granted(client) => Ok(()),
            (Actor::Mcp(_), Read | DryRun, _) => Err(BlockReason::NoGrant),
            (Actor::Mcp(_), Write | Exec | Forward | SecretRead, _) => Err(BlockReason::Agent),
            (_, Read | DryRun | SecretRead, _) => Ok(()),
            (Actor::Ui, Write | Exec, _) if !approved() => Err(BlockReason::Unplanned),
            (_, Write | Exec, _) if unmarked => Err(BlockReason::Unmarked),
            (_, _, Mode::ReadWrite) | (_, Forward, Mode::Guarded) => Ok(()),
            (_, Forward, Mode::ReadOnly) if allow_port_forward => Ok(()),
            (Actor::Ui, Write | Exec, Mode::Guarded) => Ok(()),
            (Actor::Terminal, Write | Exec, Mode::Guarded) if approved() => Ok(()),
            (Actor::Terminal, Write | Exec, Mode::Guarded) => Err(BlockReason::NoApproval),
            (_, _, Mode::ReadOnly) => Err(BlockReason::Mode),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_client_s_id_reads_back_from_its_text_and_from_no_other() {
        let text = "0123456789abcdef0011223344556677";
        let id: ClientId = text.parse().unwrap();
        assert_eq!(id.to_string(), text);
        for other in [
            "0123456789ABCDEF0011223344556677",
            "0123456789abcdef001122334455667",
            "0123456789abcdef00112233445566778",
            "0123456789abcdef001122334455667g",
            "+123456789abcdef0011223344556677",
            "",
        ] {
            assert!(other.parse::<ClientId>().is_err(), "{other}");
        }
    }
}
