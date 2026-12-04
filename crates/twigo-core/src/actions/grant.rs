//! A grant to an MCP client (ARCHITECTURE 6.4): what the agent will read,
//! said in words, on the cluster the context's clients reach as it is
//! planned. It sends nothing to a cluster, so a plan has no writes and no
//! kubectl command, and it runs only while the context stands on the
//! connection it was planned on, which the cluster is part of.

use twigo_ipc::{ErrorCode, IpcError, Namespaces};
use twigo_policy::GrantRefused;
use twigo_policy::friction::Risk;

use crate::bus::{Acts, Granted, OnContext, PlanCx, Planned, Run};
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
    let clients = core
        .policy
        .clients()
        .map_err(|error| grants::refused(&error))?;
    let label = clients
        .get(&client)
        .ok_or_else(|| grants::refused(&GrantRefused::NoClient(client)))?
        .label()
        .to_owned();
    let read = match &namespaces {
        Namespaces::All => "every namespace".to_owned(),
        Namespaces::Only(only) => {
            let names: Vec<&str> = only.iter().map(String::as_str).collect();
            let Some((last, first)) = names.split_last() else {
                return Err(IpcError::new(
                    ErrorCode::InternalRequest,
                    "a grant on some namespaces names at least one",
                ));
            };
            if first.is_empty() {
                format!("the namespace {last}")
            } else {
                format!("the namespaces {} and {last}", first.join(", "))
            }
        }
    };
    let cluster = cx.clients(&context).await?.cluster().digest();
    let with = if logs {
        "with the pods' logs"
    } else {
        "without logs"
    };
    Ok(Planned {
        command: "grant",
        target: client.to_string(),
        question: format!("Let {label} read {context}?"),
        confirm: "Grant".to_owned(),
        destructive: false,
        consequences: vec![format!(
            "{label} reads {context}: {read}, {with}; it never changes anything, and gets Secrets and Helm values masked but everything else as it is."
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
