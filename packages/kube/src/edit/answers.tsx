import { lazy, Suspense, useMemo, type ReactNode } from "react";
import { CircleAlert, GitCompare, Info, Lock } from "lucide-react";
import type { ApplyPreviewed } from "@twigo/protocol";
import { Banner, Callout, EmptyState, Skeleton, Table } from "@twigo/ui";
import {
  accessOfSpace,
  chipLabel,
  describeAccess,
  ErrorBanner,
  unchangeable,
  useChanges,
  useWorkbench,
} from "@twigo/workbench";
import { parseDraftUri } from "../uri";
import { yamlOfObject } from "./object";
import type { Failure, Preview } from "./previews";
import type { EditServices } from "./services";
import { EditActions } from "./actions";

const DiffView = lazy(() => import("./DiffView"));

export function AnswerView({
  edits,
  uri,
  answer,
  dropped,
  space,
  outdated,
}: {
  edits: EditServices;
  uri: string;
  answer: ApplyPreviewed;
  dropped: readonly string[];
  space: string;
  /** The text changed since the preview, so its plan would send the old one. */
  outdated: boolean;
}) {
  switch (answer.state) {
    case "unchanged":
      return (
        <Unchanged
          edits={edits}
          uri={uri}
          ignored={answer.ignored}
          dropped={dropped}
        />
      );
    case "ready":
      return (
        <Ready
          edits={edits}
          uri={uri}
          answer={answer}
          space={space}
          outdated={outdated}
        />
      );
    case "conflicts":
      return <Conflicts edits={edits} uri={uri} answer={answer} />;
    case "stale":
      return (
        <Stale
          edits={edits}
          uri={uri}
          message={answer.message}
          keepable={answer.keepable}
        />
      );
    case "immutable":
      return (
        <Immutable
          edits={edits}
          uri={uri}
          message={answer.message}
          recreates={answer.recreate !== null}
          space={space}
        />
      );
  }
}

export function FailedBar({ failure }: { failure: Failure }) {
  const title = failure.at
    ? `Line ${String(failure.at.line)}, column ${String(failure.at.column)}`
    : "Cannot apply";
  return failure.error ? (
    <ErrorBanner
      tone="error"
      icon={CircleAlert}
      title={title}
      error={failure.error}
    />
  ) : (
    <Banner tone="error" icon={CircleAlert} title={title}>
      {failure.message}
    </Banner>
  );
}

function Panel({ children }: { children: ReactNode }) {
  return (
    <div className="flex-none border-b border-border-subtle p-2">
      {children}
    </div>
  );
}

function Unchanged({
  edits,
  uri,
  ignored,
  dropped,
}: {
  edits: EditServices;
  uri: string;
  ignored: readonly string[];
  dropped: readonly string[];
}) {
  return (
    <Banner
      tone="info"
      icon={Info}
      title="Nothing to apply"
      action={<EditActions edits={edits} uri={uri} menus={["edit/answer"]} />}
    >
      {dropped.length > 0
        ? `Nothing is left to send once ${dropped.join(", ")} ${dropped.length === 1 ? "is" : "are"} out of it. Your YAML still holds your ${dropped.length === 1 ? "value" : "values"}.${ignored.length > 0 ? ` Left out: ${ignored.join(", ")}.` : ""}`
        : ignored.length > 0
          ? `Nothing is left to apply: ${ignored.join(", ")} ${ignored.length === 1 ? "is" : "are"} left out of what is sent. Your YAML still holds ${ignored.length === 1 ? "it" : "them"}.`
          : "The YAML says what the object has now."}
    </Banner>
  );
}

function Conflicts({
  edits,
  uri,
  answer,
}: {
  edits: EditServices;
  uri: string;
  answer: Extract<ApplyPreviewed, { state: "conflicts" }>;
}) {
  const count = answer.conflicts.length;
  return (
    <Panel>
      <Callout
        tone="warn"
        title={`Other managers own ${String(count)} of the fields you changed`}
      >
        <Table
          label="Conflicting fields"
          columns={["Field", "Owned by"]}
          rows={answer.conflicts.map(({ path, manager }) => [
            <code key={path}>{path}</code>,
            manager,
          ])}
        />
        <p className="text-xs text-support">
          Force takes the fields from their owners. Drop my change leaves them
          out of what is sent: your YAML keeps your values until the apply
          lands, and then shows what the server holds.
        </p>
        <EditActions
          edits={edits}
          uri={uri}
          menus={["edit/conflicts", "edit/answer"]}
        />
      </Callout>
    </Panel>
  );
}

function Stale({
  edits,
  uri,
  message,
  keepable,
}: {
  edits: EditServices;
  uri: string;
  message: string;
  keepable: boolean;
}) {
  const draft = parseDraftUri(uri) !== undefined;
  return (
    <Panel>
      <Callout
        tone="warn"
        title={`Changed on the server since ${draft ? "the agent read it" : "you opened it"}`}
      >
        <p>{message}</p>
        <p className="text-xs text-support">
          {keepable &&
            `Keep mine applies ${draft ? "the proposal" : "your changes"} on top of the new version. `}
          {draft
            ? "Dismiss Proposal and ask the agent again to start from the server's version."
            : "Reload takes the server's and drops yours."}
        </p>
        <EditActions
          edits={edits}
          uri={uri}
          menus={draft ? ["edit/changed"] : ["edit/changed", "edit/answer"]}
        />
      </Callout>
    </Panel>
  );
}

function Immutable({
  edits,
  uri,
  message,
  recreates,
  space,
}: {
  edits: EditServices;
  uri: string;
  message: string;
  recreates: boolean;
  space: string;
}) {
  const workbench = useWorkbench();
  useChanges(workbench.catalog.changes);
  useChanges(workbench.spaces.changes);
  const found = workbench.spaces.list.find(({ id }) => id === space);
  const access = found && accessOfSpace(workbench.catalog, found);
  const policed =
    access?.mode === "read-only" && unchangeable(access.source)
      ? access
      : undefined;
  return (
    <Panel>
      <Callout tone="error" title="The server refuses to change that field">
        <p>{message}</p>
        {recreates &&
          (policed ? (
            <p className="text-xs text-support">
              <span className="font-medium">{chipLabel(policed)}:</span> Delete
              and recreate is not offered. {describeAccess(policed)}
            </p>
          ) : (
            <p className="text-xs text-support">
              Delete and recreate deletes the object and creates it from your
              YAML. Twigo asks before it does.
            </p>
          ))}
        <EditActions
          edits={edits}
          uri={uri}
          menus={["edit/immutable", "edit/answer"]}
        />
      </Callout>
    </Panel>
  );
}

function Ready({
  edits,
  uri,
  answer,
  space,
  outdated,
}: {
  edits: EditServices;
  uri: string;
  answer: Extract<ApplyPreviewed, { state: "ready" }>;
  space: string;
  outdated: boolean;
}) {
  const workbench = useWorkbench();
  useChanges(workbench.catalog.changes);
  useChanges(workbench.spaces.changes);
  const found = workbench.spaces.list.find(({ id }) => id === space);
  const access = found && accessOfSpace(workbench.catalog, found);
  const lock = access?.mode === "read-only" ? chipLabel(access) : undefined;
  const live = useMemo(
    () => (answer.live === null ? "" : yamlOfObject(answer.live)),
    [answer.live],
  );
  const result = useMemo(() => yamlOfObject(answer.result), [answer.result]);
  const { warnings, removals, ignored, strategy } = answer;
  const liveWords = answer.live === null ? "Not on the cluster yet" : "Live";
  return (
    <div className="flex h-full min-h-0 flex-col">
      {lock !== undefined && access && (
        <Banner tone="info" icon={Lock} title={lock}>
          {unchangeable(access.source)
            ? `The dry run and this diff work, and Apply is not offered. ${describeAccess(access)}`
            : "The dry run and this diff work. Apply is refused until the context is unlocked."}
        </Banner>
      )}
      {outdated && (
        <Banner
          tone="warn"
          icon={CircleAlert}
          title="The YAML changed after this preview"
        >
          Apply again to see the diff of the text as it is now.
        </Banner>
      )}
      <div className="flex flex-none flex-wrap items-center gap-x-3 gap-y-1 border-b border-border-subtle px-3 py-1.5 text-xs">
        <span className="font-medium">{liveWords}</span>
        <span className="text-support">against</span>
        <span className="font-medium">the result of the dry run</span>
        <span className="text-support">on</span>
        <span className="font-medium">{found?.name ?? space}</span>
        <span className="flex-1" />
        <EditActions edits={edits} uri={uri} menus={["edit/diff"]} />
      </div>
      {(warnings.length > 0 ||
        removals.length > 0 ||
        ignored.length > 0 ||
        strategy === "mergePatch") && (
        <div className="flex flex-none flex-col gap-1.5 border-b border-border-subtle px-3 py-2 text-xs">
          {warnings.length > 0 && (
            <Callout tone="warn" title="The server warns">
              <ul className="list-disc pl-4">
                {warnings.map((warning) => (
                  <li key={warning}>{warning}</li>
                ))}
              </ul>
            </Callout>
          )}
          {strategy === "mergePatch" && (
            <p>
              <span className="font-medium">One merge patch.</span> A
              server-side apply cannot express this edit without owning fields
              you did not change, so it goes as a single JSON merge patch under
              the field manager twigo-edit, as kubectl edit sends it.
            </p>
          )}
          {removals.length > 0 && (
            <p>
              <span className="font-medium">
                {strategy === "mergePatch"
                  ? "Removed by the patch: "
                  : "A separate step removes: "}
              </span>
              {removals.map((field, index) => (
                <span key={field}>
                  {index > 0 && ", "}
                  <code>{field}</code>
                </span>
              ))}
              {strategy === "serverSideApply" &&
                ". Fields no one else owns go with the apply; these stay after one, so a merge patch with null follows it."}
            </p>
          )}
          {ignored.length > 0 && (
            <p className="text-support">
              Left out of what is sent:{" "}
              {ignored.map((field, index) => (
                <span key={field}>
                  {index > 0 && ", "}
                  <code>{field}</code>
                </span>
              ))}
              .
            </p>
          )}
        </div>
      )}
      <div className="min-h-0 flex-1">
        <Suspense fallback={<Skeleton className="m-3 h-4 w-1/2" />}>
          <DiffView
            original={live}
            modified={result}
            originalLabel={liveWords}
            modifiedLabel="Result of the dry run"
          />
        </Suspense>
      </div>
    </div>
  );
}

export function PreviewPage({
  edits,
  uri,
  preview,
  current,
}: {
  edits: EditServices;
  uri: string;
  preview: Preview | undefined;
  current: string;
}) {
  if (preview === undefined) {
    return (
      <EmptyState icon={GitCompare} title="Nothing is being previewed">
        Apply the edit to see its diff.
      </EmptyState>
    );
  }
  switch (preview.state) {
    case "running":
      return <Skeleton className="m-3 h-4 w-1/2" />;
    case "failed":
      return <FailedBar failure={preview} />;
    case "answered":
      return (
        <AnswerView
          edits={edits}
          uri={uri}
          answer={preview.answer}
          dropped={preview.dropped}
          space={preview.subject.space}
          outdated={preview.subject.text !== current}
        />
      );
  }
}
