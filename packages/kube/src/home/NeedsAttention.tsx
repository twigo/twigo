import { useId, type ReactNode } from "react";
import { CircleX, Clock } from "lucide-react";
import {
  isRefused,
  showsRows,
  type Attention,
  type ObjectRef,
  type ValueCount,
} from "@twigo/protocol";
import { Button, cn, Count, TonedText, type Tone } from "@twigo/ui";
import { ErrorMessage } from "@twigo/workbench";
import { viewProblem } from "../viewProblem";
import { TONE } from "../object/tone";
import { Sentence } from "../object/values";
import {
  NOT_LISTED_YET,
  podsUnread,
  STILL_LISTING,
  unit,
  unreadLead,
} from "./attention";

/** What the nodes add to what needs attention, which the home counts itself. */
interface NodesNotReady {
  readonly count: number;
  readonly show: () => void;
}

/**
 * What the pods that only wait add to what needs attention, which the home
 * counts itself: the pods the Pods tile counts as pending, and the Statuses
 * it counts them by.
 */
interface PodsWaiting {
  readonly count: number;
  readonly statuses: readonly ValueCount[];
  readonly show: () => void;
}

/**
 * What needs attention in a space (ARCHITECTURE 4.1): one row for each cause
 * Rust folded from the pods and the Deployments, then the nodes that are not
 * ready and the pods that only wait. Before the item has listed it says so,
 * and it says that nothing needs attention only once it has, the pods were
 * read, and the nodes and the pods are counted.
 */
export function NeedsAttention({
  attention,
  nodes,
  waiting,
  onShow,
}: {
  attention: Attention;
  /** None until the nodes are counted. */
  nodes: NodesNotReady | undefined;
  /** None until the pods are counted. */
  waiting: PodsWaiting | undefined;
  onShow: (workload: ObjectRef) => void;
}) {
  const { causes, replaced } = attention;
  const rows =
    causes.length +
    (nodes && nodes.count > 0 ? 1 : 0) +
    (waiting && waiting.count > 0 ? 1 : 0);
  const unread = podsUnread(attention);
  const note = noteOf(
    attention,
    rows,
    nodes !== undefined && waiting !== undefined,
  );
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
          {nodes && nodes.count > 0 && (
            <Row
              tone="error"
              head="Not ready"
              tail={
                <>
                  <Count value={nodes.count} />{" "}
                  {unit(nodes.count, "node", "nodes")}
                </>
              }
              onShow={nodes.show}
            >
              <span className="truncate text-xs text-support">
                Their kubelet reports them not ready, or stopped reporting.
              </span>
            </Row>
          )}
          {waiting && waiting.count > 0 && (
            <Row
              tone="warn"
              head="Waiting"
              tail={
                <>
                  <Count value={waiting.count} />{" "}
                  {unit(waiting.count, "pod", "pods")}
                </>
              }
              onShow={waiting.show}
            >
              <span className="truncate text-xs text-support">
                {`They print ${statusesOf(waiting.statuses)}.`}
              </span>
            </Row>
          )}
        </ul>
      )}
      {attention.total > causes.length && (
        <p className="text-xs text-support">
          {`The first ${String(causes.length)} of ${attention.total.toLocaleString("en")} are shown.`}
        </p>
      )}
      {unread && (
        <p className="text-xs text-support">
          {unread.state === "pastShare" ? (
            unreadLead(unread)
          ) : (
            <ErrorMessage error={unread.error} lead={unreadLead(unread)} />
          )}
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
 * or still lists, or, once it has, the pods were read and the nodes and the
 * pods are counted, and no failed pod was replaced, that nothing needs
 * attention.
 */
function noteOf(
  { joined, status, replaced }: Attention,
  rows: number,
  counted: boolean,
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
  return rows === 0 && replaced === 0 && counted && joined.state === "read"
    ? "Nothing needs attention."
    : undefined;
}

function CauseRow({
  cause,
  onShow,
}: {
  cause: Attention["causes"][number];
  onShow: (workload: ObjectRef) => void;
}) {
  const { finding, workload } = cause;
  return (
    <Row
      tone={TONE[finding.tone]}
      head={finding.title}
      onShow={() => {
        onShow(workload);
      }}
    >
      <span className="text-xs text-support">
        {workload.namespace && `${workload.namespace} · `}
        <Sentence spans={finding.detail} />
      </span>
      {finding.logs?.lastLine && (
        <span className="truncate font-mono text-xs text-support">
          {finding.logs.lastLine}
        </span>
      )}
    </Row>
  );
}

function Row({
  tone,
  head,
  tail,
  onShow,
  children,
}: {
  tone: Tone;
  head: string;
  /** What follows the head in the support colour, after a `·`. */
  tail?: ReactNode;
  onShow: () => void;
  children: ReactNode;
}) {
  const id = useId();
  const Icon = tone === "error" ? CircleX : Clock;
  return (
    <li className="flex items-center gap-3 border-b border-border-subtle py-[9px]">
      <Icon
        aria-hidden
        className={cn(
          "size-4 shrink-0",
          tone === "error" ? "text-error" : "text-warn-foreground",
        )}
      />
      <div className="grid min-w-0 flex-1 gap-0.5">
        <span id={id} className="truncate">
          <TonedText tone={tone} className="font-semibold">
            {head}
          </TonedText>
          {tail && (
            <>
              {" "}
              <span className="text-support">· {tail}</span>
            </>
          )}
        </span>
        {children}
      </div>
      <Button
        variant="outline"
        size="sm"
        aria-describedby={id}
        onClick={onShow}
      >
        Show
      </Button>
    </li>
  );
}

/** At most this many of the Statuses the waiting pods print are named. */
const NAMED_STATUSES = 3;

/** `Pending, ContainerCreating or Terminating`, the commonest first, then how many more there are. */
function statusesOf(statuses: readonly ValueCount[]): string {
  const named = [...statuses]
    .sort((a, b) => b.count - a.count || a.value.localeCompare(b.value))
    .map(({ value }) => value);
  const more = named.length - NAMED_STATUSES;
  const words = named.slice(0, NAMED_STATUSES);
  if (more > 0)
    words.push(`${String(more)} other ${unit(more, "Status", "Statuses")}`);
  const last = words.pop();
  return words.length > 0
    ? `${words.join(", ")} or ${last ?? ""}`
    : (last ?? "");
}
