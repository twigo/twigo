//! A grant to an MCP client (ARCHITECTURE 6.4): what the agent will read,
//! said in words, on the cluster the context's clients reach as it is
//! planned. It sends nothing to a cluster, so a plan has no writes and no
//! kubectl command, and it runs only while the context stands on the
//! connection it was planned on, which the cluster is part of.

use twigo_ipc::{ErrorCode, IpcError, Namespaces};
use twigo_policy::GrantRefused;
use twigo_policy::friction::Risk;

use crate::bus::{Acts, Granted, OnContext, PlanCx, Planned, Run};
use crate::terminal::joined;
use crate::{Core, grants};

pub(crate) async fn grant(
    core: &Core,
    cx: &mut PlanCx<'_>,
    client: &str,
    context: String,
    namespaces: Namespaces,
    logs: bool,
) -> Result<Planned, IpcError> {
    let client = grants::client_id(client)?;
    let label = core
        .policy
        .client(client)
        .map_err(|error| grants::refused(&error))?
        .ok_or_else(|| grants::refused(&GrantRefused::NoClient(client)))?
        .label()
        .to_owned();
    let read = match &namespaces {
        Namespaces::All => "every namespace".to_owned(),
        Namespaces::Only(only) if only.is_empty() => {
            return Err(IpcError::new(
                ErrorCode::InternalRequest,
                "a grant on some namespaces names at least one",
            ));
        }
        Namespaces::Only(only) => {
            let names: Vec<String> = only.iter().cloned().collect();
            let plural = if names.len() == 1 { "" } else { "s" };
            format!("the namespace{plural} {}", joined(&names))
        }
    };
    let cluster = cx.clients(&context).await?.cluster().digest();
    let with = if logs {
        "with the pods' logs"
    } else {
        "without logs"
    };
    Ok(Planned {
        command: "grant".into(),
        dry_run: None,
        target: client.to_string(),
        question: format!("Let {label} read {context}?"),
        confirm: "Grant".to_owned(),
        destructive: false,
        consequences: vec![format!(
            "{label} reads {context}: {read}, {with}; it never changes anything, though it may dry-run a change it proposes, which only you apply, and gets Secrets and Helm values masked but everything else as it is."
        )],
        affected: Vec::new(),
        command_line: None,
        doing: format!("Granting {label} {context}"),
        acts: Acts::OnContext(Box::new(OnContext {
            space: None,
            risk: Risk::Grant,
            writes: Vec::new(),
            previewed: None,
            run: Run::Grants {
                grant: Box::new(Granted {
                    client,
                    cluster,
                    namespaces,
                    logs,
                }),
                done: format!("{label} reads {context}"),
            },
            context,
        })),
    })
}
