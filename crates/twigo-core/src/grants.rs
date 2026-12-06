//! The MCP clients a person connected and their grants, as the window lists
//! and changes them (ARCHITECTURE 6.4): making a client, forgetting one and
//! withdrawing a grant act at once, as none of them lets an agent read more;
//! a grant is given only by a plan the person confirms.

use std::collections::BTreeSet;

use twigo_ipc::{ErrorCode, GrantHolds, IpcError, McpClient, McpClientContext, McpGrant};
use twigo_policy::{ClientId, Grant, GrantRefused};

use crate::Core;

#[cfg(test)]
mod tests;

impl Core {
    /// Every MCP client with its grants, and whether each holds: whether the
    /// context's clients reach the cluster it was given on, which their
    /// digest says where they are built, else the context's kubeconfig
    /// entries, read without connecting.
    pub async fn mcp_clients(&self) -> Result<Vec<McpClient>, IpcError> {
        let clients = self.policy.clients().map_err(|error| refused(&error))?;
        let contexts = self.catalog.contexts().await;
        let granted: BTreeSet<&str> = clients
            .values()
            .flat_map(|client| client.contexts().keys())
            .map(String::as_str)
            .collect();
        let env = self.proxy_env.borrow().clone();
        let listed = granted.iter().filter_map(|context| contexts.find(context));
        let reached = self.connections.reached(listed, env.as_ref()).await;
        let holds = |context: &str, grant: &Grant| match reached.get(context) {
            None => GrantHolds::Gone,
            Some(cluster) if *cluster == Some(grant.cluster()) => GrantHolds::Holds,
            Some(_) => GrantHolds::Moved,
        };
        let listed = clients
            .into_iter()
            .map(|(id, client)| McpClient {
                id: id.to_string(),
                label: client.label().to_owned(),
                made: client.made().as_millisecond(),
                grants: client
                    .contexts()
                    .iter()
                    .map(|(context, grant)| McpGrant {
                        context: context.clone(),
                        namespaces: grant.namespaces().clone(),
                        logs: grant.logs(),
                        used: grant.used().map(|used| used.as_millisecond()),
                        holds: holds(context, grant),
                    })
                    .collect(),
            })
            .collect();
        Ok(listed)
    }

    /// Makes an MCP client the person named `label`, with no grant; answers
    /// its id.
    pub fn mcp_client_make(&self, label: &str) -> Result<String, IpcError> {
        let made = self.bus.steward().make_client(label);
        let made = made.map_err(|error| refused(&error))?;
        Ok(made.to_string())
    }

    /// Forgets the MCP client `client`, its grants, its asks and its drafts
    /// at once, whatever the save of the grants' file does.
    pub fn mcp_client_forget(&self, client: &str) -> Result<(), IpcError> {
        let client = client_id(client)?;
        let forgotten = self.bus.steward().forget_client(client);
        self.agents.forgot(client);
        forgotten.map_err(|error| refused(&error))
    }

    /// Withdraws an MCP client's grant on a context at once, whatever the
    /// save of the grants' file does, and ends its drafts there.
    pub fn mcp_grant_withdraw(&self, request: McpClientContext) -> Result<(), IpcError> {
        let client = client_id(&request.client)?;
        let withdrawn = self.bus.steward().withdraw(client, &request.context);
        self.agents.withdrawn(client, &request.context);
        withdrawn.map_err(|error| refused(&error))
    }

    /// The person's Not now to an MCP client's ask for a context: every page
    /// puts it away, and no page that follows later hears it.
    pub fn mcp_ask_dismiss(&self, request: McpClientContext) -> Result<(), IpcError> {
        let client = client_id(&request.client)?;
        self.agents.dismissed(client, &request.context);
        Ok(())
    }
}

/// The client a command names by its id.
pub(crate) fn client_id(text: &str) -> Result<ClientId, IpcError> {
    text.parse().map_err(|_| {
        IpcError::new(
            ErrorCode::GrantsNoClient,
            format!("Twigo made no MCP client {text:?}"),
        )
    })
}

/// What the window is told of a change of the grants the steward refused.
pub(crate) fn refused(error: &GrantRefused) -> IpcError {
    let code = match error {
        GrantRefused::Unreadable(_) => ErrorCode::GrantsUnreadable,
        GrantRefused::Unsaved(..) => ErrorCode::GrantsUnsaved,
        GrantRefused::NoClient(_) => ErrorCode::GrantsNoClient,
    };
    IpcError::new(code, error.to_string())
}
