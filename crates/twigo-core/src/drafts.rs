//! The drafts that agents' `diff` calls keep for the person (ARCHITECTURE
//! 6.6): each a change the server's dry run took, which the person sees and
//! applies in Twigo as their own edit. They live in memory only, one for each
//! client and object and at most [`MOST`] for each client, until the person
//! applies or dismisses one, its client makes another of the same object or
//! one past the most, or its client is forgotten, its grant on the context
//! withdrawn, the context reaches another cluster or the kubeconfig no
//! longer names it; none waits for the person.

use std::collections::BTreeSet;

use serde_json::{Map, Value};
use twigo_ipc::mcp::PatchOperation;
use twigo_ipc::{
    AgentEvent, Draft, DraftId, DraftOpened, ErrorCode, IpcError, OpenDraft, OpenedEdit,
};
use twigo_policy::{ClientId, ClusterDigest};

use crate::Core;

/// The most drafts one client keeps; a new one past them ends its oldest.
pub(crate) const MOST: usize = 20;

/// A draft as Twigo keeps it.
#[derive(Debug, Clone, PartialEq)]
pub struct Kept {
    /// What the pages hear of it.
    pub draft: Draft,
    pub client: ClientId,
    /// The agent's connection that made it.
    pub session: u64,
    /// The cluster its context reached when the agent made it.
    pub cluster: ClusterDigest,
    pub proposed: Proposed,
    /// The object as the agent read it, as the window shows it, and its
    /// `resourceVersion`; none for a new object.
    pub opened: Option<OpenedEdit>,
    /// The object as the change leaves it, as the window shows it.
    pub edited: Value,
}

/// What the agent sent.
#[derive(Debug, Clone, PartialEq)]
pub enum Proposed {
    /// JSON Patch operations on the object as it read it.
    Patch(Vec<PatchOperation>),
    /// A new object, whole.
    Manifest(Map<String, Value>),
}

impl Kept {
    /// Whether `other` is a draft of the same client and object.
    fn same(&self, other: &Kept) -> bool {
        let (mine, theirs) = (&self.draft, &other.draft);
        self.client == other.client
            && mine.context == theirs.context
            && mine.gvr.group == theirs.gvr.group
            && mine.gvr.resource == theirs.gvr.resource
            && mine.namespace == theirs.namespace
            && mine.name == theirs.name
    }
}

/// The drafts kept, oldest first.
#[derive(Default)]
pub(crate) struct Drafts {
    kept: Vec<Kept>,
}

impl Drafts {
    /// Keeps `kept`, ending first its client's draft of the same object and,
    /// past [`MOST`] of its client's, the oldest; the ids that ended.
    pub(crate) fn keep(&mut self, kept: Kept) -> Vec<DraftId> {
        let mut ended = self.end_where(|draft| draft.same(&kept));
        let client = kept.client;
        let own = self.kept.iter().filter(|draft| draft.client == client);
        if let Some(oldest) = own.clone().next().filter(|_| own.count() >= MOST) {
            let id = oldest.draft.id;
            ended.extend(self.end_where(|draft| draft.draft.id == id));
        }
        self.kept.push(kept);
        ended
    }

    /// Ends the drafts `ends` says end; their ids, oldest first.
    pub(crate) fn end_where(&mut self, ends: impl Fn(&Kept) -> bool) -> Vec<DraftId> {
        let mut ended = Vec::new();
        self.kept.retain(|draft| {
            let end = ends(draft);
            if end {
                ended.push(draft.draft.id);
            }
            !end
        });
        ended
    }

    pub(crate) fn get(&self, id: DraftId) -> Option<&Kept> {
        self.kept.iter().find(|draft| draft.draft.id == id)
    }

    /// The contexts the drafts were made on.
    pub(crate) fn contexts(&self) -> BTreeSet<String> {
        self.kept
            .iter()
            .map(|draft| draft.draft.context.clone())
            .collect()
    }

    /// What a page that starts following hears of the drafts, oldest first.
    pub(crate) fn told(&self) -> Vec<AgentEvent> {
        self.kept
            .iter()
            .map(|draft| AgentEvent::Drafted {
                draft: draft.draft.clone(),
            })
            .collect()
    }
}

impl Core {
    /// The draft `id`, while Twigo keeps it.
    pub fn draft(&self, id: DraftId) -> Option<Kept> {
        self.agents.draft(id)
    }

    /// What a page opens of the draft `request` names, of any client's, in
    /// the space of its context, which it opens if the person has none, as an
    /// agent's open does; the same each time it is asked, `draft.gone` once
    /// the draft has ended.
    pub async fn draft_open(&self, request: OpenDraft) -> Result<DraftOpened, IpcError> {
        let Kept {
            draft,
            opened,
            edited,
            ..
        } = self.draft(request.id).ok_or_else(gone)?;
        let space = self.space_open(&draft.context).await?;
        Ok(DraftOpened {
            space: space.id,
            opened,
            edited,
            label: draft.label,
        })
    }

    /// Ends the draft `id`, which the person dismissed: every page puts it
    /// away.
    pub fn end_draft(&self, id: DraftId) {
        self.agents.end_draft(id);
    }
}

/// What the person hears of a draft that is no longer kept.
pub(crate) fn gone() -> IpcError {
    IpcError::new(
        ErrorCode::DraftGone,
        "the agent's draft has ended: it was applied or dismissed, the agent replaced it, its grant went, or its context reaches another cluster or left the kubeconfig",
    )
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use twigo_ipc::Gvr;
    use twigo_ipc::mcp::DiffAction;

    use super::*;

    fn kept(client: u8, id: u8, name: &str) -> Kept {
        Kept {
            draft: Draft {
                id: DraftId::new([id; 16]),
                client: String::new(),
                label: "mine".to_owned(),
                context: "kind-a".to_owned(),
                action: DiffAction::Update,
                gvr: Gvr {
                    group: "apps".to_owned(),
                    version: "v1".to_owned(),
                    resource: "deployments".to_owned(),
                },
                namespace: Some("a".to_owned()),
                name: name.to_owned(),
                at: 0,
            },
            client: format!("{client:02x}").repeat(16).parse().unwrap(),
            session: 1,
            cluster: ClusterDigest::of("https://127.0.0.1:6443"),
            proposed: Proposed::Patch(Vec::new()),
            opened: None,
            edited: json!({}),
        }
    }

    fn ids(drafts: &Drafts) -> Vec<DraftId> {
        drafts.kept.iter().map(|draft| draft.draft.id).collect()
    }

    #[test]
    fn a_draft_of_the_same_object_ends_the_one_before() {
        let mut drafts = Drafts::default();
        assert_eq!(drafts.keep(kept(1, 1, "web")), []);
        assert_eq!(drafts.keep(kept(2, 2, "web")), []);
        assert_eq!(drafts.keep(kept(1, 3, "api")), []);
        assert_eq!(drafts.keep(kept(1, 4, "web")), [DraftId::new([1; 16])]);
        assert_eq!(
            ids(&drafts),
            [2, 3, 4].map(|id| DraftId::new([id; 16])).to_vec()
        );
    }

    #[test]
    fn a_client_s_draft_past_the_most_ends_its_oldest() {
        let mut drafts = Drafts::default();
        drafts.keep(kept(2, 100, "web"));
        for index in 0..MOST {
            let id = u8::try_from(index).unwrap();
            assert_eq!(drafts.keep(kept(1, id, &format!("n{index}"))), []);
        }
        assert_eq!(drafts.keep(kept(1, 50, "past")), [DraftId::new([0; 16])]);
        assert_eq!(ids(&drafts).len(), MOST + 1);
        assert!(drafts.get(DraftId::new([100; 16])).is_some());
    }
}
