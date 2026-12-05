//! The cluster a context's clients reach, as a grant names it (ARCHITECTURE
//! 6.4): a SHA-256 of what tells it apart, its URL, the name its certificate
//! is checked against and the certificates it is trusted with, which
//! `twigo_kube`'s `Cluster` says when the clients are built. It outlives a
//! restart, as a context's `Connection` does not.

use aws_lc_rs::digest::{SHA256, digest};

use crate::hex;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct ClusterDigest([u8; 32]);

impl ClusterDigest {
    /// The digest of the text a cluster is told apart by.
    pub fn of(cluster: &str) -> Self {
        let digest = digest(&SHA256, cluster.as_bytes());
        Self(digest.as_ref().try_into().expect("SHA-256 is 32 bytes"))
    }
}

hex::text!(ClusterDigest);
