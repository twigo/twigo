//! The cluster a context's clients reach, as a grant names it (ARCHITECTURE
//! 6.4): a SHA-256 of what tells it apart, its URL, the name its certificate
//! is checked against and the certificates it is trusted with, which
//! `twigo_kube`'s `Cluster` says when the clients are built. It outlives a
//! restart, as a context's `Connection` does not.

use std::fmt;
use std::str::FromStr;

use ring::digest::{SHA256, digest};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::hex::{self, NotHex};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct ClusterDigest([u8; 32]);

impl ClusterDigest {
    /// The digest of the text a cluster is told apart by.
    pub fn of(cluster: &str) -> Self {
        let digest = digest(&SHA256, cluster.as_bytes());
        Self(digest.as_ref().try_into().expect("SHA-256 is 32 bytes"))
    }
}

impl fmt::Display for ClusterDigest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&hex::encode(&self.0))
    }
}

impl fmt::Debug for ClusterDigest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ClusterDigest({self})")
    }
}

impl FromStr for ClusterDigest {
    type Err = NotHex;

    fn from_str(text: &str) -> Result<Self, NotHex> {
        hex::decode(text).map(Self)
    }
}

impl Serialize for ClusterDigest {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for ClusterDigest {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}
