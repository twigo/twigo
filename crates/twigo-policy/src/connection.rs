/// What a context connects to (ARCHITECTURE 6.4), made from the fingerprint
/// of what its clients are built from: it changes when the context's name
/// moves to another cluster, or its kubeconfig says something else of it.
/// Clients keep to the connection they were built for.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Connection(u64);

impl Connection {
    pub const fn new(fingerprint: u64) -> Self {
        Self(fingerprint)
    }

    /// Its bytes, for a digest that tells connections apart.
    pub fn to_be_bytes(self) -> [u8; 8] {
        self.0.to_be_bytes()
    }
}
