import { useId } from "react";
import { CircleX, Clock } from "lucide-react";
import {
  isRefused,
  showsRows,
  type Attention,
  type ObjectRef,
} from "@twigo/protocol";
import { Button, Count } from "@twigo/ui";
import { ErrorMessage } from "@twigo/workbench";
import { viewProblem } from "../viewProblem";
import { Sentence } from "../object/values";
import {
  NOT_LISTED_YET,
  PAST_SHARE,
  PODS_NOT_LISTED,
  podsNotListedIn,
  podsUnread,
  STILL_LISTING,
  unit,
  type PodsUnread,
} from "./attention";

/** What the nodes add to what needs attention, which the home counts itself. */
export interface NodesNotReady {
  readonly count: number;
  readonly show: () => void;
}

/**
 * What needs attention in a space (ARCHITECTURE 4.1): one row for each cause
 * Rust folded from the pods and the Deployments, then the nodes that are not
 * ready. Before the item has listed it says so, and it says that nothing
 * needs attention only once it has, and the pods were read.
 */
export function NeedsAttention({
  attention,
  nodes,
  onShow,
}: {
  attention: Attention;
  /** None until the nodes are counted. */
  nodes: NodesNotReady | undefined;
  onShow: (workload: ObjectRef) => void;
}) {
  const { causes, replaced } = attention;
  const rows = causes.length + (nodes && nodes.count > 0 ? 1 : 0);
  const unread = podsUnread(attention);
  const note = noteOf(attention, rows, nodes !== undefined);
  return (
    <section aria-label="Needs attention" className="grid gap-2">
      <h2 className="text-2xs font-semibold text-support">Needs attention</h2>
      {rows > 0 && (
        <ul className="grid">
          {causes.map((cause) => (
            <CauseRow
              key={`${cause.workload.kind}/${cause.workload.namespace ?? ""}/${cause.workload.name}`}
              cause={cause}
              onShow={onShow}
            />
          ))}
          {nodes && nodes.count > 0 && <NodesRow nodes={nodes} />}
        </ul>
      )}
      {attention.total > causes.length && (
        <p className="text-xs text-support">
          {`The first ${String(causes.length)} of ${attention.total.toLocaleString("en")} are shown.`}
        </p>
      )}
      {unread && (
        <p className="text-xs text-support">
          <Unread joined={unread} />
        </p>
      )}
      {replaced > 0 && (
        <p className="text-xs text-support">
          {`${replaced.toLocaleString("en")} failed ${unit(replaced, "pod was", "pods were")} replaced by ${unit(replaced, "its ReplicaSet", "their ReplicaSets")}.`}
        </p>
      )}
      {note && <p className="text-xs text-support">{note}</p>}
    </section>
  );
}

/**
 * What the section says beside its rows and beside why the pods are not read,
 * if anything: why the item's own reads were refused, that it has not listed
 * or still lists, or, once it has, the pods were read and the nodes are
 * counted, and no failed pod was replaced, that nothing needs attention.
 */
function noteOf(
  { joined, status, replaced }: Attention,
  rows: number,
  nodesCounted: boolean,
) {
  if (isRefused(status)) {
    const problem = viewProblem(status, "what needs attention");
    return (
      problem && <ErrorMessage error={problem.error} message={problem.body} />
    );
  }
  if (!showsRows(status)) {
    return rows > 0 ? STILL_LISTING : NOT_LISTED_YET;
  }
  return rows === 0 && replaced === 0 && nodesCounted && joined.state === "read"
    ? "Nothing needs attention."
    : undefined;
}

function Unread({ joined }: { joined: PodsUnread }) {
  switch (joined.state) {
    case "pastShare":
      return `${PODS_NOT_LISTED}${PAST_SHARE}`;
    case "refused":
      return <ErrorMessage error={joined.error} lead={PODS_NOT_LISTED} />;
    case "refusedIn":
      return (
        <ErrorMessage
          error={joined.error}
          lead={podsNotListedIn(joined.namespaces)}
        />
      );
  }
}

function CauseRow({
  cause,
  onShow,
}: {
  cause: Attention["causes"][number];
  onShow: (workload: ObjectRef) => void;
}) {
  const { finding, workload } = cause;
  const failing = finding.tone === "danger";
  const title = useId();
  return (
    <li className="flex items-center gap-3 border-b border-border-subtle py-[9px]">
      {failing ? (
        <CircleX aria-hidden className="size-4 shrink-0 text-error" />
      ) : (
        <Clock aria-hidden className="size-4 shrink-0 text-warn-foreground" />
      )}
      <div className="grid min-w-0 flex-1 gap-0.5">
        <span
          id={title}
          className={
            failing
              ? "truncate font-semibold text-error"
              : "truncate font-semibold text-warn-foreground"
          }
        >
          {finding.title}
        </span>
        <span className="text-xs text-support">
          {workload.namespace && `${workload.namespace} · `}
          <Sentence spans={finding.detail} />
        </span>
        {finding.logs?.lastLine && (
          <span className="truncate font-mono text-xs text-support">
            {finding.logs.lastLine}
          </span>
        )}
      </div>
      <Button
        variant="outline"
        size="sm"
        aria-describedby={title}
        onClick={() => {
          onShow(workload);
        }}
      >
        Show
      </Button>
    </li>
  );
}

function NodesRow({ nodes }: { nodes: NodesNotReady }) {
  const title = useId();
  return (
    <li className="flex items-center gap-3 border-b border-border-subtle py-[9px]">
      <CircleX aria-hidden className="size-4 shrink-0 text-error" />
      <div className="grid min-w-0 flex-1 gap-0.5">
        <span id={title} className="truncate">
          <span className="font-semibold text-error">Not ready</span>{" "}
          <span className="text-support">
            · <Count value={nodes.count} /> {unit(nodes.count, "node", "nodes")}
          </span>
        </span>
        <span className="truncate text-xs text-support">
          Their kubelet reports them not ready, or stopped reporting.
        </span>
      </div>
      <Button
        variant="outline"
        size="sm"
        aria-describedby={title}
        onClick={nodes.show}
      >
        Show
      </Button>
    </li>
  );
}
