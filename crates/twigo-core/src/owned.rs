//! Which kinds the objects of a kind may own: those Twigo's table says its
//! controller makes, and those an extension says (ARCHITECTURE 5.3) of what
//! the context serves.

use twigo_extension::Extensions;
use twigo_kinds::Resource;
use twigo_policy::built_in;

/// A kind that objects of another may own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OwnedKind {
    pub resource: Resource,
    pub kind: String,
}

impl OwnedKind {
    pub(crate) fn is(&self, group: &str, kind: &str) -> bool {
        self.resource.group == group && self.kind == kind
    }
}

/// Whether what a kind owns is known: its extensions say it, or it is Kubernetes' own, whose
/// controllers Twigo's table knows.
pub(crate) fn is_known(set: &Extensions, group: &str, kind: &str) -> bool {
    built_in(group) || set.owns(group, kind).is_some()
}

/// `made`, as Twigo's table has them, then each kind of `said` that is among
/// `served`, each once. A `namespaced` owner owns only in its namespace, so no
/// cluster-scoped kind.
pub(crate) fn owned_kinds(
    made: impl IntoIterator<Item = &'static twigo_kinds::Kind>,
    said: &[&twigo_extension::Owned],
    served: &[twigo_ipc::Resource],
    namespaced: bool,
) -> Vec<OwnedKind> {
    let made = made.into_iter().map(|made| OwnedKind {
        resource: made.resource(),
        kind: made.kind.to_owned(),
    });
    let said = said.iter().filter_map(|said| {
        let found = served
            .iter()
            .find(|served| served.gvr.group == said.group && served.kind == said.kind)?;
        Some(OwnedKind {
            resource: Resource::new(found.gvr.clone(), found.namespaced),
            kind: found.kind.clone(),
        })
    });
    let mut owned: Vec<OwnedKind> = Vec::new();
    for next in made.chain(said) {
        if (next.resource.namespaced || !namespaced)
            && !owned
                .iter()
                .any(|one| one.is(&next.resource.group, &next.kind))
        {
            owned.push(next);
        }
    }
    owned
}
