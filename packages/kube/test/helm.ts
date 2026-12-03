import {
  IpcError,
  type Cell,
  type Column,
  type ComparedPart,
  type ComparedRevisions,
  type HelmPart,
  type RequestOf,
  type ReleaseRef,
  type Row,
  type ViewState,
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
];

export function releaseRow(
  { namespace, name, latest }: RecordedRelease,
  problem: string | null = latest.problem,
): Row {
  const cells: Cell[] = [
    name,
    namespace,
    latest.revision,
    latest.problem === null ? latest.status : "unreadable",
    latest.chart,
    latest.appVersion,
    null,
    problem,
  ];
  return row(`prod-eu/${namespace}/${name}`, cells, {
    created: latest.lastDeployed,
  });
}

export function releaseList(
  rows: readonly Row[] = RELEASES.map((release) => releaseRow(release)),
): Pushed<"helm_list_subscribe"> {
  const status = HELM_COLUMNS.findIndex(({ name }) => name === "Status");
  const counts = new Map<string, number>();
  for (const { cells } of rows) {
    const value = String(cells[status]);
    counts.set(value, (counts.get(value) ?? 0) + 1);
  }
  return firstBatch(HELM_COLUMNS, rows, {
    counts: [...counts].map(([value, count]) => ({ value, count })),
  });
}

type ReleaseParts = RequestOf<"helm_release_open">["parts"];

const recorded = ({ namespace, name }: ReleaseRef) =>
  RELEASES.find(
    (release) => release.namespace === namespace && release.name === name,
  );

const gone = (revision: number) =>
  `revision ${String(revision)} is no longer kept`;

export function releaseOf(
  ref: ReleaseRef,
  asked: number | null,
  parts: Partial<ReleaseParts>,
): Pushed<"helm_release_open"> {
  const release = recorded(ref);
  const shown = asked ?? release?.latest.revision ?? null;
  const revision = release?.revisions.find((each) => each.revision === shown);
  const below = (release?.revisions ?? [])
    .map((each) => each.revision)
    .filter((each) => revision && shown !== null && each < shown);
  return releaseBatch({
    exists: release !== undefined,
    revision: release === undefined ? null : shown,
    latest: release?.latest.revision ?? null,
    previous: below.length === 0 ? null : Math.max(...below),
    problem:
      release && shown !== null && !revision
        ? new IpcError("helm.revision-gone", gone(shown))
        : (revision?.problem ?? null),
    overview: parts.overview ? (revision?.overview ?? null) : null,
    notes: parts.overview ? (revision?.notes ?? null) : null,
    description: parts.overview ? (revision?.description ?? null) : null,
    values: parts.values ? (revision?.values ?? null) : null,
    manifest: parts.manifest ? (revision?.manifest ?? null) : null,
    history:
      release && parts.history
        ? [...release.revisions]
            .sort((a, b) => b.revision - a.revision)
            .map((each) => each.line)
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

const WORDS: Readonly<Record<HelmPart["kind"], string>> = {
  notes: "the notes",
  description: "the description",
  manifest: "all of the manifest's Secrets",
  values: "the values",
  secret: "a key of a Secret in the manifest",
  document: "a document in the manifest",
};

interface Open {
  readonly ref: ReleaseRef;
  readonly stream: Opened<"helm_release_open">;
  revision: number | null;
  parts: ReleaseParts;
}

/**
 * What the core does for the releases of `RELEASES`: it opens one at the
 * revision asked for, sends the parts of the views a person turns to, answers
 * a comparison and a Reveal from the recorded releases, and holds one batch
 * unacknowledged as Rust does. `status` says the state of the Secrets of a
 * release's namespace, which sends no part where it shows no rows, and
 * `shape` changes each batch that does. The batches it sent are returned, in
 * order.
 */
export function releasing(
  fake: FakeBackend,
  {
    status = () => ({ state: "ready" }),
    shape = (batch) => batch,
  }: {
    status?: (ref: ReleaseRef) => ViewState;
    shape?: (batch: Pushed<"helm_release_open">) => Pushed<"helm_release_open">;
  } = {},
) {
  const sent: Pushed<"helm_release_open">[] = [];
  const opened = new Map<number, Open>();
  let ids = 0;
  const push = (own: Open, batch: Pushed<"helm_release_open">) => {
    const shown = status(own.ref);
    const whole =
      shown.state === "ready"
        ? shape(batch)
        : releaseBatch({ status: shown, exists: false });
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
    const moved = revision !== own.revision;
    const before = own.parts;
    own.revision = revision;
    own.parts = parts;
    const changed: ReleaseParts = moved
      ? parts
      : {
          overview: parts.overview && !before.overview,
          values: parts.values && !before.values,
          manifest: parts.manifest && !before.manifest,
          history: parts.history && !before.history,
        };
    if (Object.values(changed).some(Boolean)) {
      push(own, releaseOf(own.ref, revision, changed));
    }
    return null;
  });
  fake.reply(
    "helm_compare",
    ({ release, from, to, part }): ComparedRevisions => {
      const found = recorded(release);
      for (const number of [from, to]) {
        const revision = found?.revisions.find(
          (each) => each.revision === number,
        );
        if (!revision) throw new IpcError("helm.revision-gone", gone(number));
        if (revision.problem) {
          throw new IpcError(revision.problem.code, revision.problem.message);
        }
      }
      const pair = found?.compared.find(
        (each) =>
          (each.from === from && each.to === to) ||
          (each.from === to && each.to === from),
      );
      if (!pair) throw new IpcError("helm.revision-gone", gone(to));
      const sides = pair[part satisfies ComparedPart];
      return pair.from === from ? sides : { from: sides.to, to: sides.from };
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
    const own = opened.get(request.release);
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
      question: `Reveal ${WORDS[request.part.kind]} of release ${own?.ref.name ?? ""} (revision ${String(request.revision)}) in ${own?.ref.namespace ?? ""} from prod-eu?`,
      confirm: "Reveal",
      destructive: false,
      doing: `Revealing ${WORDS[request.part.kind]}`,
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
      stream.push({
        state: "failed",
        error: new IpcError(
          "helm.no-value",
          `revision ${String(request.revision)} of ${own.ref.name} holds nothing there`,
        ),
      });
      return null;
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
