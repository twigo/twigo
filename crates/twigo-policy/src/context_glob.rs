//! The glob that names contexts, in the admin's policy file and in the
//! `[context:<glob>]` sections of the person's `settings.json`, so that the
//! two never match a context differently.

use glob::{MatchOptions, Pattern};

/// Case-sensitive, and its `*` crosses `/`: a context's name may hold
/// slashes, as an EKS ARN's does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextGlob(Pattern);

/// Where a glob stops being one: its character, from 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotAGlob {
    pub at: usize,
}

impl ContextGlob {
    pub fn new(glob: &str) -> Result<Self, NotAGlob> {
        Pattern::new(glob)
            .map(Self)
            .map_err(|error| NotAGlob { at: error.pos })
    }

    pub fn matches(&self, context: &str) -> bool {
        let options = MatchOptions {
            case_sensitive: true,
            require_literal_separator: false,
            require_literal_leading_dot: false,
        };
        self.0.matches_with(context, options)
    }

    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_glob_matches_by_case_and_across_slashes_and_says_where_it_breaks() {
        let eks = ContextGlob::new("arn:aws:eks:*:cluster/prod-*").unwrap();
        assert!(eks.matches("arn:aws:eks:eu-west-1:123:cluster/prod-a"));
        assert!(!eks.matches("arn:aws:eks:eu-west-1:123:cluster/Prod-a"));
        assert!(ContextGlob::new("*").unwrap().matches(".hidden/x"));
        assert_eq!(ContextGlob::new("prod-[a"), Err(NotAGlob { at: 5 }));
    }
}
