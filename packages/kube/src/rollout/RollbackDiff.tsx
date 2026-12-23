import { lazy, Suspense, useEffect, useMemo } from "react";
import { CircleAlert, Info, Lock } from "lucide-react";
import type { RollbackPreviewed } from "@twigo/protocol";
import { ActionBar, Banner, Button, Callout, Skeleton } from "@twigo/ui";
import {
  accessOfSpace,
  chipLabel,
  describeAccess,
  ErrorBanner,
  unchangeable,
  useChanges,
  useWorkbench,
} from "@twigo/workbench";
import { yamlOfObject } from "../edit/object";
import type { EditServices } from "../edit/services";
import { rolloutLookup } from "./keys";
import { workloadOf } from "./workload";

const DiffView = lazy(() => import("../edit/DiffView"));

/** The refusals that a new preview may lift: the cluster or the context moved on, another preview took this one's place, or a pause that a resume lifts. */
const RETRYABLE = [
  "action.object-changed",
  "action.revision-gone",
  "action.paused",
  "bus.preview-replaced",
  "credentials.replaced",
];

/**
 * A workload's rollback to a revision (ARCHITECTURE 4.3): the live workload
 * against the server's dry run of the exact rollback, asked as the tab opens,
 * with Roll Back in its bar, whose plan sends what this showed.
 */
export function RollbackDiff({
  uri,
  editor,
  revision,
  edits,
}: {
  uri: string;
  editor: string;
  revision: string;
  edits: EditServices;
}) {
  const { rollbacks } = edits;
  useChanges(rollbacks.changes);
  const workload = useMemo(() => workloadOf(editor), [editor]);
  const request = useMemo(
    () => workload && { ...workload, revision },
    [workload, revision],
  );
  useEffect(() => {
    if (request && rollbacks.get(uri) === undefined) {
      void rollbacks.ask(uri, request);
    }
  }, [rollbacks, uri, request]);
  const preview = rollbacks.get(uri);
  if (!workload || !request || !preview || preview.state === "running") {
    return <Skeleton className="m-3 h-4 w-1/2" />;
  }
  const again = () => {
    void rollbacks.ask(uri, request);
  };
  const retry = (
    <Button size="sm" variant="outline" onClick={again}>
      Preview Again
    </Button>
  );
  switch (preview.state) {
    case "failed":
      return (
        <ErrorBanner
          tone="error"
          icon={CircleAlert}
          title="Cannot roll back"
          error={preview.error}
          {...(RETRYABLE.includes(preview.error.code) && { action: retry })}
        />
      );
    case "replaced":
      return (
        <Banner
          tone="info"
          icon={Info}
          title="A newer preview took this one's place"
          action={retry}
        >
          The dry run of this rollback is gone with it, so it cannot be rolled
          back as shown.
        </Banner>
      );
    case "answered":
      return (
        <Answer
          edits={edits}
          uri={uri}
          space={workload.space}
          answer={preview.answer}
        />
      );
  }
}

function Answer({
  edits,
  uri,
  space,
  answer,
}: {
  edits: EditServices;
  uri: string;
  space: string;
  answer: RollbackPreviewed;
}) {
  const workbench = useWorkbench();
  useChanges(workbench.catalog.changes);
  useChanges(workbench.spaces.changes);
  const found = workbench.spaces.list.find(({ id }) => id === space);
  const access = found && accessOfSpace(workbench.catalog, found);
  const locked = access?.mode === "read-only";
  const policyLocked = locked && unchangeable(access.source);
  const live = useMemo(
    () => (answer.state === "ready" ? yamlOfObject(answer.live) : ""),
    [answer],
  );
  const result = useMemo(
    () => (answer.state === "ready" ? yamlOfObject(answer.result) : ""),
    [answer],
  );
  if (answer.state === "unchanged") {
    return (
      <Banner tone="info" icon={Info} title="Nothing to roll back">
        The workload already runs the template of revision {answer.number}.
      </Banner>
    );
  }
  return (
    <div className="flex h-full min-h-0 flex-col bg-editor">
      {locked && (
        <Banner tone="info" icon={Lock} title={chipLabel(access)}>
          {policyLocked
            ? `The dry run and this diff work, and Roll Back is not offered. ${describeAccess(access)}`
            : "The dry run and this diff work. Roll Back is refused until the context is unlocked."}
        </Banner>
      )}
      <div className="flex flex-none items-center gap-3 border-b border-border-subtle px-3 py-1.5 text-xs">
        <p className="min-w-0 flex-1">
          <span className="font-medium">Live</span>{" "}
          <span className="text-support">against</span>{" "}
          <span className="font-medium">
            rolling back to revision {answer.number}
          </span>
          <span className="text-support">, the result of the dry run on</span>{" "}
          <span className="font-medium">{found?.name ?? space}</span>
        </p>
        <RollbackActions edits={edits} uri={uri} />
      </div>
      {answer.warnings.length > 0 && (
        <div className="flex flex-none flex-col gap-1.5 border-b border-border-subtle px-3 py-2 text-xs">
          <Callout tone="warn" title="The server warns">
            <ul className="list-disc pl-4">
              {answer.warnings.map((warning) => (
                <li key={warning}>{warning}</li>
              ))}
            </ul>
          </Callout>
        </div>
      )}
      <div className="min-h-0 flex-1">
        <Suspense fallback={<Skeleton className="m-3 h-4 w-1/2" />}>
          <DiffView
            original={live}
            modified={result}
            originalLabel="Live"
            modifiedLabel={`Rolled back to revision ${String(answer.number)}`}
            collapseUnchanged
          />
        </Suspense>
      </div>
    </div>
  );
}

function RollbackActions({ edits, uri }: { edits: EditServices; uri: string }) {
  const workbench = useWorkbench();
  useChanges(workbench.menus.changes);
  useChanges(workbench.commands.changes);
  useChanges(workbench.keybindings.changes);
  useChanges(edits.rollbacks.changes);
  const lookup = rolloutLookup(workbench.keys, edits, uri);
  return (
    <ActionBar
      inline
      actions={workbench.actions("rollout/diff", lookup, { uri })}
    />
  );
}
