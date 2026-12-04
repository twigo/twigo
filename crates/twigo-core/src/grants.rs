//! The MCP clients a person connected and their grants, as the window lists
//! and changes them (ARCHITECTURE 6.4): making a client, forgetting one and
//! withdrawing a grant act at once, as none of them lets an agent read more;
//! a grant is given only by a plan the person confirms.

use std::collections::HashMap;

use twigo_ipc::{
    DismissMcpAsk, ErrorCode, GrantHolds, IpcError, McpClient, McpGrant, WithdrawMcpGrant,
};
use twigo_kube::client::Cluster;
use twigo_policy::{ClientId, ClusterDigest, GrantRefused};

use crate::{Core, connections};

#[cfg(test)]
mod tests;

impl Core {
    /// Every MCP client with its grants, and whether each holds: whether the
    /// context's clients reach the cluster it was given on, read from the
    /// context's kubeconfig entries without connecting.
    pub async fn mcp_clients(&self) -> Result<Vec<McpClient>, IpcError> {
        let clients = self.policy.clients().map_err(|error| refused(&error))?;
        let contexts = self.catalog.contexts().await;
        let mut reached: HashMap<String, Option<ClusterDigest>> = HashMap::new();
        let mut listed = Vec::with_capacity(clients.len());
        for (id, client) in clients {
            let mut grants = Vec::with_capacity(client.contexts().len());
            for (context, grant) in client.contexts() {
                let holds = match contexts.find(context) {
                    None => GrantHolds::Gone,
                    Some(found) => {
                        if !reached.contains_key(context) {
                            let cluster = connections::config(found)
                                .await
                                .ok()
                                .map(|config| Cluster::of(&config).digest());
                            reached.insert(context.clone(), cluster);
                        }
                        if reached[context] == Some(grant.cluster()) {
                            GrantHolds::Holds
                        } else {
                            GrantHolds::Moved
                        }
                    }
                };
                grants.push(McpGrant {
                    context: context.clone(),
                    namespaces: grant.namespaces().clone(),
                    logs: grant.logs(),
                    used: grant.used().map(|used| used.as_millisecond()),
                    holds,
                });
            }
            listed.push(McpClient {
                id: id.to_string(),
                label: client.label().to_owned(),
                made: client.made().as_millisecond(),
                grants,
            });
        }
        Ok(listed)
    }

    /// Makes an MCP client the person named `label`, with no grant; answers
    /// its id.
    pub fn mcp_client_make(&self, label: &str) -> Result<String, IpcError> {
        let made = self.bus.steward().make_client(label);
        let made = made.map_err(|error| refused(&error))?;
        self.agents.changed();
        Ok(made.to_string())
    }

    /// Forgets the MCP client `client`, its grants and its asks at once,
    /// whatever the save of the grants' file does.
    pub fn mcp_client_forget(&self, client: &str) -> Result<(), IpcError> {
        let client = client_id(client)?;
        let forgotten = self.bus.steward().forget_client(client);
        self.agents.forgot(client);
        self.agents.changed();
        forgotten.map_err(|error| refused(&error))
    }

    /// Withdraws an MCP client's grant on a context at once, whatever the
    /// save of the grants' file does.
    pub fn mcp_grant_withdraw(&self, request: WithdrawMcpGrant) -> Result<(), IpcError> {
        let client = client_id(&request.client)?;
        let withdrawn = self.bus.steward().withdraw(client, &request.context);
        self.agents.changed();
        withdrawn.map_err(|error| refused(&error))
    }

    /// The person's Not now to an MCP client's ask for a context: no page
    /// that follows later hears it.
    pub fn mcp_ask_dismiss(&self, request: DismissMcpAsk) -> Result<(), IpcError> {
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
