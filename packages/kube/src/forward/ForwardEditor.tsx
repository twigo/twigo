import { useEffect, useMemo, useState, type ReactNode } from "react";
import { Hourglass, Info, Unplug } from "lucide-react";
import { CLUSTER_SESSIONS, type Forward } from "@twigo/protocol";
import {
  Banner,
  Callout,
  EmptyState,
  LinkButton,
  PropertyList,
  Skeleton,
  StatusLabel,
  type Property,
} from "@twigo/ui";
import { formatBytes } from "@twigo/utils";
import {
  ErrorMessage,
  INTERNAL_ERROR,
  isInternalError,
  ReportLink,
  useChanges,
  useWorkbench,
  type EditorProps,
} from "@twigo/workbench";
import { objectUri, parseForwardUri } from "../uri";
import { isPod } from "./kinds";
import { forwardKeys } from "./keys";
import type { Forwards } from "./service";
import {
  addressOf,
  forwardTitle,
  listensOn,
  noPodWords,
  portWords,
  stateOf,
} from "./words";

const PODS = { group: "", version: "v1", resource: "pods" };

/**
 * A `forward` editor (ARCHITECTURE 4.3): one forward as the core has it, live:
 * its state in words with the reason, what it reaches and where, and how it
 * is used. It keeps nothing, since the service has the forward by id.
 */
export function ForwardEditor({
  uri,
  forwards,
}: EditorProps & { forwards: Forwards }) {
  const { editors } = useWorkbench();
  useChanges(forwards.changes);
  const input = useMemo(() => parseForwardUri(uri), [uri]);
  const forward = input && forwards.find(input);
  const title = forward && forwardTitle(forward);
  useEffect(() => {
    if (title) editors.setTitle(uri, title);
  }, [editors, uri, title]);

  if (!input) {
    return (
      <EmptyState title="Not a port-forward" className="h-full">
        {uri}
      </EmptyState>
    );
  }
  if (!forward) {
    return forwards.loaded ? (
      <EmptyState
        icon={Unplug}
        title="Port-forward not found"
        action={{
          label: "Close",
          onClick: () => {
            editors.dismiss(uri);
          },
        }}
        className="h-full"
      >
        <p>It was not found, so there is nothing to show.</p>
      </EmptyState>
    ) : (
      <div aria-busy className="flex flex-col gap-3 p-4">
        <Skeleton className="h-4 w-1/3" />
        <Skeleton className="h-3 w-1/2" />
        <Skeleton className="h-3 w-2/5" />
      </div>
    );
  }
  return <Loaded uri={uri} forward={forward} />;
}

function Loaded({ uri, forward }: { uri: string; forward: Forward }) {
  const { editors, keys } = useWorkbench();
  const [root, setRoot] = useState<HTMLDivElement | null>(null);
  const scoped = JSON.stringify(forwardKeys(forward));
  useEffect(() => {
    if (!root) return;
    const scope = keys.scope(root);
    for (const [key, value] of Object.entries(
      JSON.parse(scoped) as Record<string, boolean | number>,
    ))
      scope.set(key, value);
    return () => {
      scope.dispose();
    };
  }, [root, keys, scoped]);
  useEffect(
    () => (root ? editors.focus.register(uri, root) : undefined),
    [root, editors, uri],
  );
  const shown = stateOf(forward);
  const listens = listensOn(forward);
  const { target, pod, podPort, queued } = forward;
  const onPod = isPod(target.gvr);
  const open = (name: string, pods: boolean) => {
    editors.pin(uri);
    editors.open(
      objectUri({
        space: target.space,
        gvr: pods ? PODS : target.gvr,
        namespace: target.namespace,
        name,
      }),
    );
  };
  const items: Property[] = [
    {
      key: "state",
      label: "State",
      value: (
        <StatusLabel
          tone={shown.tone}
          {...(shown.pulse && { pulse: true })}
          {...(shown.hollow && { hollow: true })}
        >
          {shown.label}
        </StatusLabel>
      ),
    },
    {
      key: "target",
      label: forward.kind,
      value: (
        <>
          <LinkButton
            onClick={() => {
              open(target.name, false);
            }}
          >
            {target.namespace}/{target.name}
          </LinkButton>
          {onPod && podPort !== null && <Quiet> port {String(podPort)}</Quiet>}
        </>
      ),
    },
    { key: "port", label: "Port", value: portWords(forward) },
    ...(onPod
      ? []
      : [
          {
            key: "pod",
            label: "Pod",
            value:
              pod === null ? (
                <Quiet>{noPodWords(forward)}</Quiet>
              ) : (
                <>
                  <LinkButton
                    onClick={() => {
                      open(pod, true);
                    }}
                  >
                    {pod}
                  </LinkButton>
                  {podPort !== null && <Quiet> port {String(podPort)}</Quiet>}
                </>
              ),
          },
        ]),
    {
      key: "address",
      label: "Local address",
      value: (
        <>
          <code className="font-mono text-xs">{addressOf(forward)}</code>
          <Quiet>
            {listens.length > 0
              ? ` on ${listens.join(" and ")}`
              : " not listening"}
          </Quiet>
        </>
      ),
    },
    {
      key: "connections",
      numeric: true,
      label: "Connections",
      value:
        queued > 0
          ? `${String(forward.connections)}, ${String(queued)} waiting`
          : String(forward.connections),
    },
    {
      key: "sent",
      numeric: true,
      label: "Sent",
      value: (
        <>
          {formatBytes(forward.sent)}
          <Quiet> since Twigo started</Quiet>
        </>
      ),
    },
    {
      key: "received",
      numeric: true,
      label: "Received",
      value: (
        <>
          {formatBytes(forward.received)}
          <Quiet> since Twigo started</Quiet>
        </>
      ),
    },
    {
      key: "failure",
      label: "Last failure",
      value: forward.failure ? (
        <ErrorMessage error={forward.failure} />
      ) : (
        <Quiet>None</Quiet>
      ),
    },
  ];
  return (
    <div
      ref={setRoot}
      tabIndex={-1}
      className="flex h-full min-h-0 flex-col bg-editor outline-none"
    >
      <Notices forward={forward} />
      <div className="min-h-0 flex-1 overflow-auto">
        <div className="flex max-w-3xl flex-col gap-4 px-3.5 pt-3 pb-4 text-body">
          <h2 className="truncate text-sm font-semibold">
            {forwardTitle(forward)}
          </h2>
          <Problem forward={forward} />
          <PropertyList items={items} />
        </div>
      </div>
    </div>
  );
}

function Quiet({ children }: { children: ReactNode }) {
  return <span className="text-support">{children}</span>;
}

/** The bars over the tab, for what holds of the forward as a whole. */
function Notices({ forward }: { forward: Forward }) {
  const { state, queued } = forward;
  return (
    <>
      {state.state === "restored" && (
        <Banner tone="info" icon={Info} title="Restored.">
          It listens on {addressOf(forward)} and asks its cluster at the first
          connection, or when its space connects.
        </Banner>
      )}
      {state.state === "stopped" && (
        <Banner tone="info" icon={Info} title="Stopped.">
          Nothing listens on {addressOf(forward)}; Start brings it back.
        </Banner>
      )}
      {queued > 0 && (
        <Banner
          tone="warn"
          icon={Hourglass}
          title={`Waiting for a place among the context's ${String(CLUSTER_SESSIONS)} sessions.`}
        >
          Close a shell or another connection to free one.
        </Banner>
      )}
    </>
  );
}

/** What went wrong, in the core's words. */
function Problem({ forward }: { forward: Forward }) {
  const { state } = forward;
  if (state.state === "reconnecting") {
    return (
      <Callout tone="warn" title="Reconnecting">
        <p>
          <ErrorMessage error={state.reason} />
        </p>
        <p className="text-support">
          It looks again while it has connections, and at its next one.
        </p>
      </Callout>
    );
  }
  if (state.state !== "failed") return null;
  const { error } = state;
  const where = addressOf(forward);
  const internal = isInternalError(error);
  const [title, tone] = error.blocked
    ? [`${error.blocked.context} is ${error.blocked.mode}`, "warn" as const]
    : [internal ? INTERNAL_ERROR.title : "Failed", "error" as const];
  const listens = listensOn(forward).length > 0;
  return (
    <Callout tone={tone} title={title}>
      <p className="break-words">
        <ErrorMessage
          error={error}
          {...(internal && { message: INTERNAL_ERROR.stopped("This forward") })}
        />
      </p>
      <p className="text-support">
        {!listens
          ? `Nothing listens on ${where}. Change Local Port… moves it to another port, and Start tries this one again.`
          : error.blocked
            ? `It still listens on ${where} and closes every connection at once, until the mode lets forwards through.`
            : `It still listens on ${where}. Start tries it again.`}
      </p>
      {internal && <ReportLink />}
    </Callout>
  );
}
