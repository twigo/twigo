import {
  type Cell,
  type Column,
  type ComparedPart,
  type ComparedRevisions,
  type HelmPart,
  type RequestOf,
  type ReleaseRef,
  type Row,
  type RowHealth,
  type ValueCount,
} from "@twigo/protocol";
import {
  HELM,
  HELM_REVEALED,
  firstBatch,
  plan,
  releaseBatch,
  row,
  type FakeBackend,
  type Opened,
  type Pushed,
  type RecordedRelease,
} from "@twigo/protocol/testing";

const NAMESPACES: Readonly<Record<string, string>> = {
  "fmt-a": "payments",
  "fmt-b": "default",
  "fmt-d": "auth",
};

function renamed<T>(value: T): T {
  return JSON.parse(
    JSON.stringify(value).replace(
      /\bfmt-[abd]\b/g,
      (found) => NAMESPACES[found] ?? found,
    ),
  ) as T;
}

/** The recorded releases in the namespaces `payments`, `default` and `auth`: `alpha` and `epsilon` (failed) in payments, `alpha` and `beta` in default, `stuck` (pending-upgrade) and `trunc` (unreadable) in auth. */
export const RELEASES: readonly RecordedRelease[] = renamed(HELM);

const REVEALS = renamed(HELM_REVEALED);

export const HELM_COLUMNS: readonly Column[] = [
  { name: "Name", kind: "string", priority: 0 },
  { name: "Namespace", kind: "string", priority: 0 },
  { name: "Revision", kind: "integer", priority: 0 },
  { name: "Status", kind: "string", priority: 0 },
  { name: "Chart", kind: "string", priority: 0 },
  { name: "App Version", kind: "string", priority: 0 },
  { name: "Updated", kind: "age", priority: 0 },
  { name: "Problem", kind: "string", priority: 0 },
  { name: "Health", kind: "health", priority: 1 },
];

/** The health the core says of a release's status. */
function releaseHealth(status: string): RowHealth {
  if (status === "deployed") return "healthy";
  if (status === "failed" || status === "unreadable") return "failing";
  return status === "uninstalled" ? "finished" : "pending";
}

export function releaseRow(
  { namespace, name, latest }: RecordedRelease,
  problem: string | null = latest.problem,
): Row {
  const cells: Cell[] = [
    name,
    namespace,
    latest.revision,
    latest.status,
    latest.chart,
    latest.appVersion,
    null,
    problem,
    releaseHealth(latest.status),
  ];
  return row(`prod-eu/${namespace}/${name}`, cells, {
    created: latest.lastDeployed,
  });
}

export const RELEASE_COUNTS: readonly ValueCount[] = [
  { value: "healthy", count: 2 },
  { value: "failing", count: 2 },
  { value: "finished", count: 1 },
  { value: "pending", count: 1 },
];

export function releaseList(
  rows: readonly Row[] = RELEASES.map((release) => releaseRow(release)),
  counts: readonly ValueCount[] = RELEASE_COUNTS,
): Pushed<"helm_list_subscribe"> {
  return firstBatch(HELM_COLUMNS, rows, { counts: [...counts] });
}

type ReleaseParts = RequestOf<"helm_release_open">["parts"];

const recorded = ({ namespace, name }: ReleaseRef) =>
  RELEASES.find(
    (release) => release.namespace === namespace && release.name === name,
  );

const KEPT: Readonly<
  Record<
    string,
    readonly (readonly [revision: number, previous: number | null])[]
  >
> = {
  "payments/alpha": [
    [2, 1],
    [1, null],
  ],
  "payments/epsilon": [
    [2, 1],
    [1, null],
  ],
  "default/alpha": [[1, null]],
  "default/beta": [
    [2, 1],
    [1, null],
  ],
  "auth/stuck": [
    [2, 1],
    [1, null],
  ],
  "auth/trunc": [[1, null]],
};

export function releaseOf(
  ref: ReleaseRef,
  asked: number | null,
  parts: Partial<ReleaseParts>,
): Pushed<"helm_release_open"> {
  const key = `${ref.namespace}/${ref.name}`;
  const release = recorded(ref);
  const kept = KEPT[key];
  if (!release || !kept) throw new Error(`no release ${key} is recorded`);
  const shown = asked ?? release.latest.revision;
  const revision = release.revisions.find((each) => each.revision === shown);
  const entry = kept.find(([each]) => each === shown);
  if (!revision || !entry) {
    throw new Error(`no revision ${String(shown)} of ${key} is recorded`);
  }
  return releaseBatch({
    revision: shown,
    latest: release.latest.revision,
    previous: entry[1],
    problem: revision.problem,
    overview: parts.overview ? revision.overview : null,
    notes: parts.overview ? revision.notes : null,
    description: parts.overview ? revision.description : null,
    values: parts.values ? revision.values : null,
    manifest: parts.manifest ? revision.manifest : null,
    history: parts.history
      ? kept.map(([number]) => {
          const found = release.revisions.find(
            (each) => each.revision === number,
          );
          if (!found)
            throw new Error(`no revision ${String(number)} of ${key}`);
          return found.line;
        })
      : null,
  });
}

function canonical(value: unknown): string {
  if (Array.isArray(value)) return `[${value.map(canonical).join(",")}]`;
  if (typeof value === "object" && value !== null) {
    return `{${Object.entries(value)
      .sort(([a], [b]) => (a < b ? -1 : 1))
      .map(([key, each]) => `${JSON.stringify(key)}:${canonical(each)}`)
      .join(",")}}`;
  }
  return JSON.stringify(value);
}

export const REVEAL_QUESTION = "Reveal this part of the release from prod-eu?";

interface Open {
  readonly ref: ReleaseRef;
  readonly stream: Opened<"helm_release_open">;
  revision: number | null;
  parts: ReleaseParts;
}

/**
 * What the core answers for the releases of `RELEASES`: it opens one at the
 * revision asked for, sends the parts of the views a person turns to, answers
 * a comparison and a Reveal from the recorded releases, and holds one batch
 * unacknowledged as Rust does. `shape` changes each batch, given the release
 * it is of. The batches it sent are returned, in order.
 */
export function releasing(
  fake: FakeBackend,
  {
    shape = (batch) => batch,
  }: {
    shape?: (
      batch: Pushed<"helm_release_open">,
      ref: ReleaseRef,
    ) => Pushed<"helm_release_open">;
  } = {},
) {
  const sent: Pushed<"helm_release_open">[] = [];
  const opened = new Map<number, Open>();
  let ids = 0;
  const push = (own: Open, batch: Pushed<"helm_release_open">) => {
    const whole = shape(batch, own.ref);
    sent.push(whole);
    own.stream.push(whole);
  };
  fake.reply("helm_release_open", (open, stream) => {
    const id = ++ids;
    const own: Open = {
      ref: open.release,
      stream,
      revision: open.revision,
      parts: open.parts,
    };
    opened.set(id, own);
    stream.holdUnacked();
    queueMicrotask(() => {
      push(own, releaseOf(own.ref, own.revision, own.parts));
    });
    return id;
  });
  fake.reply("helm_release_set_view", ({ id, revision, parts }) => {
    const own = opened.get(id);
    if (!own) return null;
    own.revision = revision;
    own.parts = parts;
    push(own, releaseOf(own.ref, revision, parts));
    return null;
  });
  fake.reply(
    "helm_compare",
    ({ release, from, to, part }): ComparedRevisions => {
      const pair = recorded(release)?.compared.find(
        (each) => each.from === from && each.to === to,
      );
      if (!pair) {
        throw new Error(
          `no comparison of ${release.name} from ${String(from)} to ${String(to)} is recorded`,
        );
      }
      return pair[part satisfies ComparedPart];
    },
  );
  let plans = 0;
  const asked = new Map<
    number,
    { release: number; revision: number; part: HelmPart }
  >();
  fake.reply("command_plan", (request) => {
    if (request.action !== "revealHelm") {
      throw new Error(`no action is scripted for a ${request.action} plan`);
    }
    const id = ++plans;
    asked.set(id, request);
    return plan({
      id,
      context: {
        name: "prod-eu",
        environment: "production",
        mode: "read-write",
      },
      friction: { kind: "confirm" },
      question: REVEAL_QUESTION,
      confirm: "Reveal",
      destructive: false,
      doing: "Revealing",
    });
  });
  fake.reply("command_execute", ({ plan: id }, stream) => {
    const request = asked.get(id);
    const own = request && opened.get(request.release);
    if (!request || !own) throw new Error(`no plan ${String(id)} was made`);
    const found = REVEALS[`${own.ref.namespace}/${own.ref.name}`]?.[
      String(request.revision)
    ]?.find((each) => canonical(each.part) === canonical(request.part));
    if (!found) {
      throw new Error(
        `no reveal of ${canonical(request.part)} of revision ${String(request.revision)} of ${own.ref.name} is recorded`,
      );
    }
    stream.push({
      state: "revealed",
      value: found.value,
      binary: found.binary,
    });
    return null;
  });
  return sent;
}
