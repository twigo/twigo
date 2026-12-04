import { Bot } from "lucide-react";
import type { McpClient, McpGrant } from "@twigo/protocol";
import {
  Callout,
  Card,
  EmptyState,
  FullActionRow,
  StatusDot,
  Table,
} from "@twigo/ui";
import { useChanges, useWorkbench } from "../react";
import { grantState, namespacesCell, unreadableLine, when } from "./words";

export function AgentsPage() {
  const workbench = useWorkbench();
  const { agents, menus, keys, commands } = workbench;
  useChanges(agents.changes);
  useChanges(menus.changes);
  useChanges(commands.changes);
  useChanges(keys.changes);
  const { clients, unreadable } = agents;
  return (
    <div className="h-full overflow-y-auto bg-editor">
      <div className="mx-auto grid max-w-[880px] gap-4 px-6 py-5">
        <div className="flex items-center justify-between gap-3">
          <h1 className="text-title font-semibold text-strong">Agents</h1>
          <FullActionRow
            label="Agents"
            actions={workbench.actions("agents/page", keys.lookup(null))}
          />
        </div>
        {unreadable ? (
          <Callout tone="error" title="Twigo cannot read the agents' grants">
            <p className="text-content">{unreadableLine(unreadable.message)}</p>
          </Callout>
        ) : clients.length === 0 ? (
          <EmptyState icon={Bot} title="No agent is connected">
            <p>
              Connect an agent, then give it the contexts it may read. It never
              changes anything.
            </p>
          </EmptyState>
        ) : (
          clients.map((client) => (
            <ClientCard key={client.id} client={client} />
          ))
        )}
      </div>
    </div>
  );
}

function ClientCard({ client }: { client: McpClient }) {
  const workbench = useWorkbench();
  const lookup = workbench.keys.lookup(null);
  const { id, label, made, grants } = client;
  return (
    <Card>
      <div className="flex items-center justify-between gap-3">
        <div className="flex min-w-0 items-baseline gap-2">
          <h2 className="truncate text-body font-semibold text-strong">
            {label}
          </h2>
          <span className="text-quiet">Made {when(made)}</span>
        </div>
        <FullActionRow
          label={label}
          actions={workbench.actions("agents/client", lookup, { client: id })}
        />
      </div>
      {grants.length === 0 ? (
        <p className="text-support">{label} reads nothing yet.</p>
      ) : (
        <Table
          label={`${label}'s grants`}
          columns={[
            "Context",
            "Namespaces",
            "Logs",
            "Last used",
            "State",
            "Actions",
          ]}
          rows={grants.map((grant) => [
            <span key="context" className="text-strong">
              {grant.context}
            </span>,
            <span key="namespaces" className="text-content">
              {namespacesCell(grant.namespaces)}
            </span>,
            <span key="logs" className="text-content">
              {grant.logs ? "Yes" : "No"}
            </span>,
            <span key="used" className="text-support">
              {grant.used === null ? "Never" : when(grant.used)}
            </span>,
            <GrantState key="state" grant={grant} />,
            <FullActionRow
              key="actions"
              label={`${label} on ${grant.context}`}
              actions={workbench.actions("agents/grant", lookup, {
                client: id,
                context: grant.context,
              })}
            />,
          ])}
        />
      )}
    </Card>
  );
}

function GrantState({ grant }: { grant: McpGrant }) {
  const problem = grantState(grant.holds);
  return (
    <span className="inline-flex items-center gap-1.5 text-content">
      <StatusDot tone={problem === undefined ? "ok" : "warn"} />
      {problem ?? "Holds"}
    </span>
  );
}
