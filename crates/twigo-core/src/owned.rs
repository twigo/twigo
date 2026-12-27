//! Which kinds the objects of a kind may own: those Twigo's table says its
//! controller makes, and those an extension says (ARCHITECTURE 5.3) of what
//! the context serves.

use twigo_kinds::Resource;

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
