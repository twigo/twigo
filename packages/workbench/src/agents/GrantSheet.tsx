import { useEffect, useState } from "react";
import { ShieldCheck } from "lucide-react";
import { toIpcError, type Namespaces } from "@twigo/protocol";
import { ConfirmDialog, SearchField, Segmented } from "@twigo/ui";
import { ContextBadge } from "../operations/ContextBadge";
import { filtered } from "../quickaccess/providers";
import { useChanges, useReturnFocus, useWorkbench } from "../react";
import { NAMESPACE, scopeNames } from "../spaces/scope";
import type { Sheet } from "./service";
import { grantLine } from "./words";

type Scope = "all" | "only";

/** Enter in the filter would submit the sheet, granting what is checked and dropping the name typed. */
const KEEP_SHEET = () => undefined;

type Listing =
  | { readonly state: "loading" }
  | { readonly state: "listed"; readonly names: readonly string[] }
  | { readonly state: "unlisted"; readonly why: string };

function useNamespaces(context: string): Listing {
  const { spaces, backend } = useWorkbench();
  const space = spaces.ofContext(context)?.id;
  const [listing, setListing] = useState<Listing>({ state: "loading" });
  useEffect(() => {
    if (space === undefined) return;
    let current = true;
    backend.invoke("namespaces_list", space).then(
      (names) => {
        if (current) setListing({ state: "listed", names });
      },
      (error: unknown) => {
        const ipc = toIpcError(error);
        if (current) {
          setListing({
            state: "unlisted",
            why:
              ipc.code === "server.forbidden"
                ? `You may not list the namespaces of ${context}, so type the names`
                : ipc.message,
          });
        }
      },
    );
    return () => {
      current = false;
    };
  }, [backend, space, context]);
  return space === undefined
    ? {
        state: "unlisted",
        why: `No cluster of yours is open on ${context}, so type the names`,
      }
    : listing;
}

export function GrantSheet() {
  const { agents } = useWorkbench();
  useChanges(agents.changes);
  const { sheet } = agents;
  return (
    sheet && <Grant key={`${sheet.client}\n${sheet.context}`} sheet={sheet} />
  );
}

function Grant({ sheet }: { sheet: Sheet }) {
  const { agents, catalog } = useWorkbench();
  const returnFocus = useReturnFocus(true);
  const { current } = sheet;
  const held = current?.namespaces;
  const [scope, setScope] = useState<Scope>(
    held === undefined || held === "all" ? "all" : "only",
  );
  const [chosen, setChosen] = useState<readonly string[]>(
    held === undefined || held === "all" ? [] : held.only,
  );
  const [logs, setLogs] = useState(current?.logs ?? false);
  const [refused, setRefused] = useState(false);
  const access = catalog.find(sheet.context)?.access;
  const namespaces: Namespaces =
    scope === "all" ? "all" : { only: scopeNames(chosen) };
  return (
    <ConfirmDialog
      {...(access && {
        badge: (
          <ContextBadge
            context={sheet.context}
            environment={access.environment}
            mode={access.mode}
            unmarked={access.source.kind === "unmarked"}
          />
        ),
      })}
      question={`Let ${sheet.label} read ${sheet.context}?`}
      consequences={[grantLine(sheet.label, sheet.context, namespaces, logs)]}
      {...(refused && {
        error: "Choose a namespace, or every namespace.",
      })}
      choices={[
        {
          label: "Grant",
          icon: ShieldCheck,
          onSelect: () => {
            if (scope === "only" && chosen.length === 0) {
              setRefused(true);
              return;
            }
            void agents.grant(namespaces, logs);
          },
        },
      ]}
      onCancel={() => {
        agents.closeSheet();
      }}
      onCloseAutoFocus={returnFocus}
    >
      <div className="grid gap-2">
        <Segmented<Scope>
          label="Namespaces"
          value={scope}
          onChange={(next) => {
            setScope(next);
            setRefused(false);
          }}
          items={[
            { value: "all", label: "Every namespace" },
            { value: "only", label: "These namespaces" },
          ]}
        />
        {scope === "only" && (
          <NamespacePicker
            context={sheet.context}
            chosen={chosen}
            onChange={(next) => {
              setChosen(next);
              setRefused(false);
            }}
          />
        )}
        <label className="flex cursor-pointer items-center gap-2">
          <input
            type="checkbox"
            className="accent-brand-fill"
            checked={logs}
            onChange={(event) => {
              setLogs(event.target.checked);
            }}
          />
          Read the pods&apos; logs
        </label>
      </div>
    </ConfirmDialog>
  );
}

function NamespacePicker({
  context,
  chosen,
  onChange,
}: {
  context: string;
  chosen: readonly string[];
  onChange: (chosen: readonly string[]) => void;
}) {
  const listing = useNamespaces(context);
  const [filter, setFilter] = useState("");
  const search = filter.trim();
  const names = scopeNames([
    ...(listing.state === "listed" ? listing.names : []),
    ...chosen,
  ]);
  const typed =
    listing.state === "unlisted" &&
    NAMESPACE.test(search) &&
    !names.includes(search)
      ? [search]
      : [];
  const shown = [
    ...typed,
    ...filtered(
      names.map((name) => ({ id: name, label: name })),
      search,
    ).map(({ label }) => label),
  ];
  const toggle = (name: string, on: boolean) => {
    onChange(on ? [...chosen, name] : chosen.filter((each) => each !== name));
  };
  return (
    <div role="group" aria-label="Namespaces to read" className="grid gap-1.5">
      <SearchField
        label="Filter namespaces"
        placeholder={
          listing.state === "unlisted" ? "Type a namespace" : "Filter"
        }
        value={filter}
        onChange={setFilter}
        onEnter={KEEP_SHEET}
      />
      {listing.state === "loading" && (
        <p role="status" className="text-support">
          Loading the namespaces…
        </p>
      )}
      {listing.state === "unlisted" && (
        <p className="text-support">{listing.why}</p>
      )}
      <ul className="max-h-[132px] overflow-y-auto rounded-lg py-1 shadow-[inset_0_0_0_1px_var(--border)]">
        {shown.map((name) => (
          <li key={name}>
            <label className="flex h-[22px] cursor-pointer items-center gap-2 px-2 hover:bg-row-hover">
              <input
                type="checkbox"
                className="accent-brand-fill"
                checked={chosen.includes(name)}
                onChange={(event) => {
                  toggle(name, event.target.checked);
                }}
              />
              {name}
            </label>
          </li>
        ))}
      </ul>
    </div>
  );
}
