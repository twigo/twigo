use std::fmt;

/// What is wrong with an extension, and where.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fault {
    /// `line 12` for what the YAML reader says, a place in the file such as
    /// `kinds[0].overview.vitals[1].value` for what is said after it, none where it is no one
    /// place.
    pub at: Option<String>,
    pub message: String,
}

impl Fault {
    pub(crate) fn new(at: impl Into<String>, message: impl Into<String>) -> Self {
        Fault {
            at: Some(at.into()),
            message: message.into(),
        }
    }
}

impl fmt::Display for Fault {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.at {
            Some(at) => write!(formatter, "{at}: {}", self.message),
            None => formatter.write_str(&self.message),
        }
    }
}
