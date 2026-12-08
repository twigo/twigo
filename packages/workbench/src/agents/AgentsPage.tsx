import { useEffect, useState, type ReactNode } from "react";
import { Bot } from "lucide-react";
import type { McpClient, McpGrant } from "@twigo/protocol";
import {
  Callout,
  Card,
  cn,
  EmptyState,
  FullActionRow,
  StatusDot,
  Table,
  useWidth,
} from "@twigo/ui";
import type { EditorProps } from "../editors/registry";
import { useChanges, useWorkbench } from "../react";
import {
  columnsIn,
  LEAST_ROOM,
  template,
  type Column,
  type GrantColumn,
} from "./columns";
import { grantState, namespacesCell, unreadableLine, when } from "./words";

/** What a card's own padding takes of its width, in px (`px-3`). */
const CARD_PADDING = 24;

export function AgentsPage({ uri }: EditorProps) {
  const workbench = useWorkbench();
  const { agents, menus, keys, commands, editors } = workbench;
  useChanges(agents.changes);
  useChanges(menus.changes);
  useChanges(commands.changes);
  useChanges(keys.changes);
  const { clients, unreadable } = agents;
  const [root, setRoot] = useState<HTMLDivElement | null>(null);
  useEffect(
    () => (root ? editors.focus.register(uri, root) : undefined),
    [root, editors, uri],
  );
  const [cards, setCards] = useState<HTMLElement | null>(null);
  const width = useWidth(cards);
  const columns = columnsIn(width > 0 ? width - CARD_PADDING : Infinity);
  return (
    <div
      ref={setRoot}
      tabIndex={-1}
      className="h-full overflow-y-auto bg-editor outline-none"
    >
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
          <div
            ref={setCards}
            style={{ minWidth: LEAST_ROOM + CARD_PADDING }}
            className="grid gap-4"
          >
            {clients.map((client) => (
              <ClientCard key={client.id} client={client} columns={columns} />
            ))}
          </div>
        )}
      </div>
    </div>
  );
}

function ClientCard({
  client,
  columns,
}: {
  client: McpClient;
  columns: readonly Column[];
}) {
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
        <GrantsTable client={client} columns={columns} />
      )}
    </Card>
  );
}

const WRAPS = "whitespace-normal break-words";

function GrantsTable({
  client,
  columns,
}: {
  client: McpClient;
  columns: readonly Column[];
}) {
  const workbench = useWorkbench();
  const lookup = workbench.keys.lookup(null);
  const { id, label, grants } = client;
  const cells: Record<GrantColumn, (grant: McpGrant) => ReactNode> = {
    Context: (grant) => (
      <span className={cn("text-strong", WRAPS)}>{grant.context}</span>
    ),
    Namespaces: (grant) => (
      <span className={cn("text-content", WRAPS)}>
        {namespacesCell(grant.namespaces)}
      </span>
    ),
    Logs: (grant) => (
      <span className="text-content">{grant.logs ? "Yes" : "No"}</span>
    ),
    "Last used": (grant) => (
      <span className="text-support">
        {grant.used === null ? "Never" : when(grant.used)}
      </span>
    ),
    State: (grant) => <GrantState grant={grant} />,
    Actions: (grant) => (
      <FullActionRow
        label={`${label} on ${grant.context}`}
        actions={workbench.actions("agents/grant", lookup, {
          client: id,
          context: grant.context,
        })}
      />
    ),
  };
  return (
    <Table
      label={`${label}'s grants`}
      columns={columns.map(({ name }) => name)}
      template={template(columns)}
      rows={grants.map((grant) =>
        columns.map(({ name }) => cells[name](grant)),
      )}
    />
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
