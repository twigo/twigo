import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";
import type {
  Container,
  Overview as Document,
  ShownUsage,
  Usage,
} from "@twigo/protocol";
import {
  createFake,
  objectBatch,
  type FakeBackend,
} from "@twigo/protocol/testing";
import { withScreenSize } from "@twigo/ui/testing";
import { opened, serving } from "../../test/cluster";
import { mountKube, openList } from "../../test/fake";
import { settle } from "../../test/workbench";
import { DWELL_MS } from "../Details";
import { PODS } from "../kinds";
import { presetKey } from "../presets";
import { Overview } from "./Overview";
import { OverviewStates } from "./overviewStates";
import { measure, NO_HEADER, PAGE } from "../../test/object";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

const MI = 1024 * 1024;

const NOTHING = measure({});

const POD: ShownUsage = {
  state: "ready",
  waiting: false,
  sampled: "2026-11-13T10:00:00Z",
  cpu: measure({ used: 120_000_000, request: 100_000_000 }),
  memory: measure({ used: 90 * MI, request: 64 * MI, limit: 128 * MI }),
  containers: [
    {
      name: "api",
      cpu: measure({
        used: 100_000_000,
        request: 100_000_000,
        limit: 400_000_000,
      }),
      memory: measure({ used: 60 * MI, request: 64 * MI, limit: 128 * MI }),
    },
    {
      name: "proxy",
      cpu: measure({ used: 20_000_000, request: 16_000_000 }),
      memory: measure({ used: 30 * MI, limit: 32 * MI }),
    },
  ],
};

const NODE: ShownUsage = {
  state: "ready",
  waiting: false,
  sampled: "2026-11-13T10:00:00Z",
  cpu: measure({ used: 7_421_000_000, allocatable: 16_000_000_000 }),
  memory: measure({ used: 15_000 * MI, allocatable: 16_000 * MI }),
  containers: [],
};

const WAITING_POD: ShownUsage = {
  state: "ready",
  waiting: true,
  sampled: null,
  cpu: NOTHING,
  memory: NOTHING,
  containers: [
    {
      name: "api",
      cpu: measure({ request: 100_000_000, limit: 400_000_000 }),
      memory: measure({ request: 64 * MI, limit: 128 * MI }),
    },
  ],
};

const WAITING_NODE: ShownUsage = {
  ...NODE,
  waiting: true,
  sampled: null,
  cpu: measure({ allocatable: 16_000_000_000 }),
  memory: measure({ allocatable: 16_000 * MI }),
};

const TITLES: Readonly<Record<string, string>> = {
  "core.diagnostics": "Diagnostics",
  "core.pod": "Pod",
  "core.node": "Node",
  "core.metadata": "Metadata",
};

const SECTION = (id: string): Document["sections"][number] => ({
  id,
  title: TITLES[id] ?? id,
  summary: [],
  tone: null,
  fold: "open",
  blocks: [],
});

const CONTAINER = (name: string): Container => ({
  name,
  role: "regular",
  image: "registry/app:1",
  state: null,
  ports: [],
  fields: [],
  details: [],
  env: [],
  mounts: [],
});

const RUNNING = (name: string): Container => ({
  ...CONTAINER(name),
  state: {
    text: "Running",
    tone: "success",
    ready: true,
    running: true,
    restarts: 0,
  },
});

const POD_OF = (...containers: Container[]): Document => ({
  header: NO_HEADER,
  sections: [
    SECTION("core.pod"),
    {
      id: "core.containers",
      title: "Containers",
      summary: [],
      tone: null,
      fold: "open",
      blocks: [{ type: "containers", containers }],
    },
    SECTION("core.metadata"),
  ],
});

const LISTED = POD_OF(
  { ...RUNNING("init-config"), role: "init" },
  RUNNING("api"),
  RUNNING("proxy"),
);

function shown(
  usage: ShownUsage | undefined,
  kind = "/pods",
  first = "core.pod",
) {
  const states = new OverviewStates();
  render(
    <Overview
      {...PAGE}
      overview={{
        header: NO_HEADER,
        sections: [SECTION(first), SECTION("core.metadata")],
      }}
      space="prod-eu"
      states={states}
      kind={kind}
      onOpen={() => undefined}
      usage={usage}
    />,
  );
  return states;
}

function listed(
  usage: ShownUsage | undefined,
  kind = "/pods",
  overview: Document = LISTED,
) {
  const states = new OverviewStates();
  const view = (usage: ShownUsage | undefined) => (
    <Overview
      {...PAGE}
      overview={overview}
      space="prod-eu"
      states={states}
      kind={kind}
      onOpen={() => undefined}
      usage={usage}
    />
  );
  const { rerender } = render(view(usage));
  return (next: ShownUsage | undefined) => {
    rerender(view(next));
  };
}

const usageSection = () => screen.getByRole("region", { name: "Usage" });
const containersSection = () =>
  screen.getByRole("region", { name: "Containers" });
const labels = () =>
  within(containersSection()).getAllByText(/^(CPU|Memory)$/).length;
const rowsOf = (scope: HTMLElement) =>
  [...scope.querySelectorAll("dd")].filter((value) =>
    /^(CPU|Memory)$/.test(value.previousElementSibling?.textContent ?? ""),
  );
const lines = (scope: HTMLElement) =>
  rowsOf(scope).map((value) =>
    [...(value.firstElementChild?.children ?? [])]
      .filter((part) => part.getAttribute("aria-hidden") !== "true")
      .filter(
        (part) =>
          !["meter", "progressbar"].includes(part.getAttribute("role") ?? ""),
      )
      .map((part) => part.textContent.replace(/\u200b/g, "")),
  );
const meterNames = (scope: HTMLElement) =>
  within(scope)
    .getAllByRole("meter")
    .map((meter) => meter.getAttribute("aria-label"));

test("each container draws its own CPU and Memory against request and limit, and a pod has no usage section", () => {
  listed(POD);
  expect(screen.queryByRole("region", { name: "Usage" })).toBeNull();
  const section = containersSection();
  expect(meterNames(section)).toEqual([
    "CPU of api",
    "Memory of api",
    "CPU of proxy",
    "Memory of proxy",
  ]);
  expect(within(section).queryByText("Pod")).toBeNull();
  expect(lines(section)).toEqual([
    ["No data yet"],
    ["No data yet"],
    ["100m", "25%"],
    ["60Mi", "46%"],
    ["20m", "125%"],
    ["30Mi", "93%"],
  ]);
  expect(
    within(section)
      .getByRole("meter", { name: "CPU of proxy" })
      .getAttribute("aria-valuemax"),
  ).toBe("25000000");
});

test("a node's usage is held against what it can allocate, with kubectl's percent", () => {
  shown(NODE, "/nodes", "core.node");
  const section = usageSection();
  expect(within(section).queryByText("Pod")).toBeNull();
  expect(section.textContent).toContain("7421m of 16000m");
  expect(section.textContent).toContain("46%");
  expect(section.textContent).toContain("15000Mi of 16000Mi");
  expect(section.textContent).toContain("93%");
});

const NEAR = {
  name: "near",
  cpu: measure({ used: 10_000_000, limit: 100_000_000 }),
  memory: measure({ used: 92 * MI, limit: 100 * MI }),
};

const NEAR_AND_OVER: ShownUsage = {
  ...POD,
  containers: [
    NEAR,
    {
      name: "over",
      cpu: measure({ used: 130_000_000, limit: 100_000_000 }),
      memory: measure({ used: 10 * MI, limit: 100 * MI }),
    },
  ],
};

test("what nears its limit or passes it is a warning or an error in its meter and its words", () => {
  listed(NEAR_AND_OVER, "/pods", POD_OF(RUNNING("near"), RUNNING("over")));
  const fill = (name: string) =>
    screen.getByRole("meter", { name }).querySelector("span > span")?.className;
  expect(fill("Memory of near")).toContain("bg-warn");
  expect(fill("CPU of over")).toContain("bg-error");
  expect(fill("CPU of near")).not.toMatch(/bg-(warn|error)/);
  expect(containersSection().textContent).toContain("92%");
  expect(containersSection().textContent).toContain("130%");
});

test("a meter says its figures in the printed units against what it is held to, and the tone in words", () => {
  listed(
    {
      ...NEAR_AND_OVER,
      containers: [
        NEAR,
        {
          name: "over",
          cpu: measure({ used: 130_000_000, limit: 100_000_000 }),
          memory: measure({ used: 10 * MI, request: 64 * MI }),
        },
      ],
    },
    "/pods",
    POD_OF(RUNNING("near"), RUNNING("over")),
  );
  const spoken = (name: string) =>
    screen.getByRole("meter", { name }).getAttribute("aria-valuetext");
  expect(spoken("CPU of near")).toBe("10m of 100m limit, 10%");
  expect(spoken("Memory of near")).toBe("92Mi of 100Mi limit, 92%, warning");
  expect(spoken("CPU of over")).toBe("130m of 100m limit, 130%, error");
  expect(spoken("Memory of over")).toBe("10Mi of 64Mi request, 15%");
  const section = containersSection();
  expect(within(section).getAllByRole("img", { name: "Warning" })).toHaveLength(
    1,
  );
  expect(within(section).getAllByRole("img", { name: "Error" })).toHaveLength(
    1,
  );
});

test("a node's meter says what it can allocate", () => {
  shown(NODE, "/nodes", "core.node");
  expect(
    screen
      .getByRole("meter", { name: "Memory" })
      .getAttribute("aria-valuetext"),
  ).toBe("15000Mi of 16000Mi allocatable, 93%, warning");
});

test("a container without a sample says no data yet, never zero", () => {
  listed(
    {
      ...POD,
      containers: [{ name: "api", cpu: NOTHING, memory: NOTHING }],
    },
    "/pods",
    POD_OF(RUNNING("api")),
  );
  const section = containersSection();
  expect(within(section).getAllByText("No data yet")).toHaveLength(2);
  expect(within(section).queryAllByRole("meter")).toHaveLength(0);
  expect(section.textContent).not.toMatch(/\b0(m|Mi)\b/);
});

test("a running container that a ready answer does not name says no data yet, as does one that a partial answer leaves out, and a container that does not run draws nothing", () => {
  const answer = listed(
    { ...POD, sampled: null, cpu: NOTHING, memory: NOTHING, containers: [] },
    "/pods",
    POD_OF(RUNNING("api"), CONTAINER("done"), RUNNING("proxy")),
  );
  expect(within(containersSection()).getAllByText("No data yet")).toHaveLength(
    4,
  );
  expect(within(containersSection()).queryAllByRole("meter")).toHaveLength(0);
  expect(labels()).toBe(4);

  answer({ ...POD, containers: POD.containers.slice(0, 1) });
  expect(meterNames(containersSection())).toEqual([
    "CPU of api",
    "Memory of api",
  ]);
  expect(within(containersSection()).getAllByText("No data yet")).toHaveLength(
    2,
  );
  expect(labels()).toBe(4);
});

test.each([
  ["unavailable", /metrics-server does not answer/],
  ["forbidden", /may not read metrics/],
] as const)(
  "a Metrics API that is %s says so once in the containers' section and draws no figure",
  (state, words) => {
    listed(
      {
        ...POD,
        state,
        sampled: null,
        cpu: NOTHING,
        memory: NOTHING,
        containers: [],
      },
      "/pods",
      POD_OF(RUNNING("api"), RUNNING("proxy")),
    );
    const section = containersSection();
    expect(section.textContent.match(words)).toHaveLength(1);
    expect(within(section).queryAllByRole("meter")).toHaveLength(0);
    expect(within(section).queryByText("No data yet")).toBeNull();
  },
);

test("a pod whose containers run none says nothing of a Metrics API that does not answer", () => {
  listed(
    { ...POD, state: "unavailable", containers: [] },
    "/pods",
    POD_OF(CONTAINER("api")),
  );
  expect(containersSection().textContent).not.toMatch(/metrics-server/);
});

test("a node's Metrics API that is unavailable says so in its section", () => {
  shown(
    { ...NODE, state: "unavailable", containers: [] },
    "/nodes",
    "core.node",
  );
  expect(usageSection().textContent).toMatch(/metrics-server does not answer/);
  expect(within(usageSection()).queryAllByRole("meter")).toHaveLength(0);
});

test("a usage that waits draws the rows of every running container, with an empty meter where it carries a request or a limit and none where it carries neither, and the answer fills the same rows", () => {
  const answer = listed(WAITING_POD, "/pods");
  const section = containersSection();
  const empty = within(section).getAllByRole("progressbar");
  expect(empty.map((meter) => meter.getAttribute("aria-label"))).toEqual([
    "CPU of api",
    "Memory of api",
  ]);
  for (const meter of empty) {
    expect(meter.getAttribute("aria-valuetext")).toBe("Loading");
  }
  expect(within(section).queryAllByRole("meter")).toHaveLength(0);
  expect(lines(section)).toEqual(Array.from({ length: 6 }, () => [""]));
  expect(labels()).toBe(6);

  answer({ ...POD, containers: POD.containers.slice(0, 1) });
  expect(labels()).toBe(6);
  expect(within(containersSection()).getAllByRole("meter")).toHaveLength(2);
  expect(
    within(containersSection()).queryAllByRole("progressbar"),
  ).toHaveLength(0);
  expect(within(containersSection()).getAllByText("No data yet")).toHaveLength(
    4,
  );
});

const REQUESTED = measure({ used: 20_000_000, request: 16_000_000 });
const BARE = measure({ used: 20_000_000 });

test.each<[string, ShownUsage, string[], string]>([
  ["waits with a limit", WAITING_POD, [""], "progressbar"],
  [
    "waits with neither request nor limit",
    {
      ...WAITING_POD,
      containers: [{ name: "api", cpu: NOTHING, memory: NOTHING }],
    },
    [""],
    "none",
  ],
  ["has a limit and a request", POD, ["100m", "25%"], "meter"],
  [
    "has a request only",
    {
      ...POD,
      containers: [{ name: "api", cpu: REQUESTED, memory: REQUESTED }],
    },
    ["20m", "125%"],
    "meter",
  ],
  [
    "has neither",
    { ...POD, containers: [{ name: "api", cpu: BARE, memory: BARE }] },
    ["20m"],
    "none",
  ],
  [
    "has no sample",
    {
      ...POD,
      containers: [{ name: "api", cpu: NOTHING, memory: NOTHING }],
    },
    ["No data yet"],
    "none",
  ],
])(
  "a container's row is one line whatever it says, led by text so that its label keeps its place: it %s",
  (_, usage, cpu, meter) => {
    listed(usage, "/pods", POD_OF(RUNNING("api")));
    const section = containersSection();
    const rows = rowsOf(section);
    expect(rows).toHaveLength(2);
    for (const row of rows) {
      expect(row.children).toHaveLength(1);
      const first = row.firstElementChild?.firstElementChild;
      expect(first?.textContent).toBe("\u200b");
      expect(first?.getAttribute("aria-hidden")).toBe("true");
    }
    expect(lines(section)[0]).toEqual(cpu);
    expect(
      within(section).queryAllByRole(meter === "none" ? "meter" : meter),
    ).toHaveLength(meter === "none" ? 0 : 2);
    if (meter === "none") {
      expect(within(section).queryAllByRole("progressbar")).toHaveLength(0);
    }
  },
);

const CAPPED: ShownUsage = {
  ...POD,
  containers: [
    {
      name: "api",
      cpu: measure({ used: 9_999_000_000, request: 100_000_000 }),
      memory: measure({ used: 1023 * MI, request: MI }),
    },
  ],
};

test("a share of 10,000 % or more reads >9999% with the exact share in its tooltip, and 9,999 % is drawn whole", () => {
  listed(CAPPED, "/pods", POD_OF(RUNNING("api")));
  const section = containersSection();
  expect(lines(section)).toEqual([
    ["9999m", "9999%"],
    ["1023Mi", ">9999%"],
  ]);
  expect(
    rowsOf(section).map((row) =>
      row.querySelector("[title]")?.getAttribute("title"),
    ),
  ).toEqual(["of request", "102300% of request"]);
});

const sized = (room: number, widest: number) =>
  vi
    .spyOn(HTMLElement.prototype, "clientWidth", "get")
    .mockImplementation(function (this: HTMLElement) {
      return this.classList.contains("w-max") ? widest : room;
    });

test("a capped share still holds its exact share in its tooltip where the part has room to say its base in words", () => {
  sized(300, 230);
  listed(CAPPED, "/pods", POD_OF(RUNNING("api")));
  const section = containersSection();
  expect(lines(section)).toEqual([
    ["9999m", "9999%of request"],
    ["1023Mi", ">9999%of request"],
  ]);
  expect(
    rowsOf(section).map((row) =>
      row.querySelector("[title]")?.getAttribute("title"),
    ),
  ).toEqual([undefined, "102300% of request"]);
});

test("a share says its base in words where the part has room for its widest row with 16 px to spare, once for every row, and by its tooltip where it has not", () => {
  const share = () => lines(containersSection())[2]?.[1];
  const tip = () =>
    rowsOf(containersSection())[2]
      ?.querySelector("[title]")
      ?.getAttribute("title");
  const width = sized(300, 230);
  const answer = listed(POD, "/pods");
  expect(share()).toBe("25%of limit");
  expect(tip()).toBeUndefined();
  for (const [room, said] of [
    [245, true],
    [231, true],
    [229, false],
    [245, false],
    [246, true],
  ] as const) {
    width.mockRestore();
    sized(room, 230);
    answer({ ...POD });
    expect(share(), String(room)).toBe(said ? "25%of limit" : "25%");
    expect(tip(), String(room)).toBe(said ? undefined : "of limit");
  }
  vi.restoreAllMocks();
});

test("a node's usage that waits is its pair of empty meters", () => {
  listed(WAITING_NODE, "/nodes", {
    header: NO_HEADER,
    sections: [SECTION("core.node"), SECTION("core.metadata")],
  });
  const section = usageSection();
  expect(
    within(section)
      .getAllByRole("progressbar")
      .map((meter) => meter.getAttribute("aria-label")),
  ).toEqual(["CPU", "Memory"]);
  expect(within(section).queryByText("Pod")).toBeNull();
});

test("a node's section follows the Diagnostics, else comes first, a pod has none, and without a usage there is none", () => {
  const order = () =>
    screen
      .getAllByRole("region")
      .map((region) => region.getAttribute("aria-label"));
  shown(NODE, "/nodes", "core.diagnostics");
  expect(order()).toEqual(["Diagnostics", "Usage", "Metadata"]);
  cleanup();
  shown(NODE, "/nodes", "core.node");
  expect(order()).toEqual(["Usage", "Node", "Metadata"]);
  cleanup();
  shown(POD, "/pods", "core.diagnostics");
  expect(order()).toEqual(["Diagnostics", "Metadata"]);
  cleanup();
  shown(undefined, "/nodes", "core.node");
  expect(order()).toEqual(["Node", "Metadata"]);
});

test("a node's section folds, and the kind remembers it", () => {
  const states = shown(NODE, "/nodes", "core.node");
  const open = () => states.section("/nodes", "", "core.usage", "open");
  expect(open()).toBe(true);
  fireEvent.click(
    within(usageSection()).getByRole("button", { name: /Usage/ }),
  );
  expect(open()).toBe(false);
  expect(within(usageSection()).queryAllByRole("meter")).toHaveLength(0);
});

describe("an open object", () => {
  withScreenSize(1000);

  beforeEach(() => {
    vi.useFakeTimers();
  });

  afterEach(() => {
    vi.clearAllTimers();
    vi.useRealTimers();
  });

  const ABSENT: Usage = {
    state: "absent",
    waiting: false,
    sampled: null,
    cpu: NOTHING,
    memory: NOTHING,
    containers: [],
  };
  const refusing = (state: Usage["state"]): Usage => ({ ...ABSENT, state });

  const emptied = (usage: ShownUsage): ShownUsage => ({
    ...usage,
    waiting: true,
    sampled: null,
    cpu: measure({
      request: usage.cpu.request,
      limit: usage.cpu.limit,
      allocatable: usage.cpu.allocatable,
    }),
    memory: measure({
      request: usage.memory.request,
      limit: usage.memory.limit,
      allocatable: usage.memory.allocatable,
    }),
    containers: usage.containers.map(({ name, cpu, memory }) => ({
      name,
      cpu: measure({ request: cpu.request, limit: cpu.limit }),
      memory: measure({ request: memory.request, limit: memory.limit }),
    })),
  });

  const WAITING = emptied(POD);

  const FINISHED_INIT: Container = {
    ...CONTAINER("init-config"),
    role: "init",
    state: {
      text: "Completed",
      tone: "success",
      ready: false,
      running: false,
      restarts: 0,
    },
  };

  const podUri = (namespace: string, name: string) =>
    `twigo://prod-eu/object//v1/pods/${namespace}/${name}`;
  const FIRST = podUri("auth", "auth-api-5d8f7c9b6-x2k4p");
  const NODE_URI = "twigo://prod-eu/object//v1/nodes/prod-eu-node-1";

  const overviewOf = (resource: string, containers: readonly Container[]) =>
    resource === "pods" ? POD_OF(...containers) : null;

  function metered(
    first: (resource: string) => Usage | null = (resource) =>
      resource === "pods"
        ? WAITING
        : resource === "nodes"
          ? WAITING_NODE
          : null,
    containers: readonly Container[] = [RUNNING("api"), RUNNING("proxy")],
  ): FakeBackend {
    const fake = serving(createFake());
    fake.reply("object_open", (open, stream) => {
      const resource = open.object.gvr.resource;
      const batch = opened(open);
      queueMicrotask(() => {
        stream.push({
          ...batch,
          overview: open.parts.overview
            ? (overviewOf(resource, containers) ?? batch.overview)
            : null,
          usage: open.parts.usage ? first(resource) : null,
        });
      });
      return fake.streams("object_open").length;
    });
    return fake;
  }

  const answer = (fake: FakeBackend, usage: Usage) => {
    const opens = fake.streams("object_open");
    const latest = opens[opens.length - 1];
    if (!latest) throw new Error("no object is open");
    act(() => {
      latest.push(objectBatch({ usage }));
    });
  };

  function asked(fake: FakeBackend) {
    return () => {
      const sent = fake.requests("object_set_parts");
      const last = sent[sent.length - 1];
      if (last) return last.parts.usage;
      const opens = fake.requests("object_open");
      const open = opens[opens.length - 1];
      if (!open) throw new Error("no object opened");
      return open.parts.usage;
    };
  }

  const region = (name: string) =>
    document.querySelector(`section[aria-label="${name}"]`);

  const usageArea = () => region("Usage") ?? region("Containers");

  const drawnMeters = (
    scope: Element | null | undefined,
    role: "meter" | "progressbar",
  ) =>
    [...(scope?.querySelectorAll(`[role="${role}"]`) ?? [])].filter(
      (meter) => meter.closest("[aria-hidden]") === null,
    );

  const drawn = () => {
    const usage = usageArea();
    if (!usage) return "none";
    if (drawnMeters(usage, "progressbar").length > 0) return "empty";
    if (drawnMeters(usage, "meter").length > 0) return "figures";
    return /metrics-server does not answer|may not read metrics/.test(
      usage.textContent,
    )
      ? "sentence"
      : "none";
  };

  const frame = () => ({
    overview: region("Metadata") !== null,
    state: drawn(),
    rows: [
      ...drawnMeters(usageArea(), "progressbar"),
      ...drawnMeters(usageArea(), "meter"),
    ]
      .sort((a, b) =>
        a.compareDocumentPosition(b) & Node.DOCUMENT_POSITION_FOLLOWING
          ? -1
          : 1,
      )
      .map((meter) => meter.getAttribute("aria-label")),
  });

  async function frames(ms = 100, step = 10, ...answers: (() => void)[]) {
    const seen = [frame()];
    const watch = async () => {
      for (let at = 0; at < ms; at += step) {
        await act(() => vi.advanceTimersByTimeAsync(step));
        const now = frame();
        const last = seen[seen.length - 1];
        if (
          last?.state !== now.state ||
          last.overview !== now.overview ||
          last.rows.join() !== now.rows.join()
        ) {
          seen.push(now);
        }
      }
    };
    await watch();
    for (const next of answers) {
      next();
      await watch();
    }
    return seen;
  }

  async function trail(ms = 100, step = 10, ...answers: (() => void)[]) {
    const states: string[] = [];
    for (const { state } of await frames(ms, step, ...answers)) {
      if (states[states.length - 1] !== state) states.push(state);
    }
    return states;
  }

  const shownStates = (seen: ReturnType<typeof frame>[]) =>
    seen.filter(({ overview }) => overview).map(({ state }) => state);

  const drawing = async (fake: FakeBackend, ...answers: Usage[]) =>
    (
      await trail(
        100,
        10,
        ...answers.map((usage) => () => {
          answer(fake, usage);
        }),
      )
    ).filter((state) => state !== "none");

  test("an open pod's Overview shows its usage while the document is visible, and no other view asks for it", async () => {
    const fake = metered();
    const usage = asked(fake);
    const workbench = await mountKube(fake);
    act(() => {
      workbench.editors.open(FIRST);
    });
    await settle();
    answer(fake, POD);
    await settle();
    expect(usage()).toBe(true);
    expect(meterNames(containersSection())).toHaveLength(4);

    const hidden = vi.spyOn(document, "hidden", "get").mockReturnValue(true);
    act(() => {
      document.dispatchEvent(new Event("visibilitychange"));
    });
    await settle(1);
    expect(usage()).toBe(false);
    hidden.mockReturnValue(false);
    act(() => {
      document.dispatchEvent(new Event("visibilitychange"));
    });
    await settle(1);
    expect(usage()).toBe(true);

    fireEvent.click(screen.getByRole("tab", { name: "YAML" }));
    await settle();
    expect(usage()).toBe(false);
    fireEvent.click(screen.getByRole("tab", { name: "Overview" }));
    await settle();
    expect(usage()).toBe(true);
  });

  test("an open pod behind another tab asks for no usage, and asks again once shown", async () => {
    const fake = metered();
    const usage = asked(fake);
    const workbench = await mountKube(fake);
    act(() => {
      workbench.editors.open(FIRST);
    });
    await settle();
    expect(usage()).toBe(true);
    act(() => {
      workbench.editors.open("twigo://prod-eu/list/apps/v1/deployments");
    });
    await settle();
    expect(usage()).toBe(false);
    act(() => {
      workbench.editors.activate(FIRST);
    });
    await settle();
    expect(usage()).toBe(true);
  });

  test("the details beside a list show a pod's usage in their Overview", async () => {
    await openList(metered());
    fireEvent.click(screen.getAllByRole("row")[1] ?? document.body);
    await settle();
    const aside = screen.getByRole("complementary", { name: "Pod details" });
    expect(within(aside).queryByRole("region", { name: "Usage" })).toBeNull();
    expect(
      aside.querySelector(
        'section[aria-label="Containers"] [role="meter"], section[aria-label="Containers"] [role="progressbar"]',
      ),
    ).not.toBeNull();
  });

  test("an object that has no usage never asks for one", async () => {
    const fake = metered();
    const usage = asked(fake);
    const workbench = await mountKube(fake);
    act(() => {
      workbench.editors.open(
        "twigo://prod-eu/object//v1/configmaps/auth/settings",
      );
    });
    await settle();
    expect(usage()).toBe(false);
  });

  test("a pod's containers lose their meters, as if none had come, once the context stops serving the Metrics API", async () => {
    const fake = metered();
    const workbench = await mountKube(fake);
    act(() => {
      workbench.editors.open(FIRST);
    });
    await settle();
    answer(fake, POD);
    await settle();
    expect(meterNames(containersSection())).toHaveLength(4);
    answer(fake, ABSENT);
    await settle();
    expect(within(containersSection()).queryAllByRole("meter")).toHaveLength(0);
    expect(containersSection().textContent).not.toMatch(/metrics-server/);
  });

  test("a context without the Metrics API draws no meters", async () => {
    const workbench = await mountKube(metered(() => null));
    act(() => {
      workbench.editors.open(FIRST);
    });
    await settle(30);
    expect(screen.queryByRole("region", { name: "Usage" })).toBeNull();
    expect(within(containersSection()).queryAllByRole("meter")).toHaveLength(0);
  });

  test("a pod's containers have their empty meters in the Overview's first paint, and the figures fill them", async () => {
    const fake = metered();
    const workbench = await mountKube(fake);
    act(() => {
      workbench.editors.open(FIRST);
    });
    const seen = await frames(100, 10, () => {
      answer(fake, POD);
    });
    expect(seen.find(({ overview }) => overview)?.state).toBe("empty");
    expect(shownStates(seen)).toEqual(["empty", "figures"]);
    expect(meterNames(containersSection())).toHaveLength(4);
  });

  test.each([
    [
      "a pod with a finished init container",
      [FINISHED_INIT, RUNNING("api"), RUNNING("proxy")],
      ["api", "proxy"],
      ["api", "proxy"],
      2,
    ],
    [
      "a crash-looping pod at Ready 1/2, whose second container runs and its usage does not name",
      [RUNNING("api"), RUNNING("proxy")],
      ["api"],
      ["api"],
      2,
    ],
  ])(
    "%s: a container's rows stand for it from the first paint, with an empty meter where the usage names it, and the answer moves no row",
    async (_, containers, waiting, answered, alive) => {
      const named = (names: string[], usage: ShownUsage): ShownUsage => ({
        ...usage,
        containers: usage.containers.filter(({ name }) => names.includes(name)),
      });
      const fake = metered(() => named(waiting, WAITING), containers);
      const workbench = await mountKube(fake);
      act(() => {
        workbench.editors.open(FIRST);
      });
      const seen = (
        await frames(100, 10, () => {
          answer(fake, named(answered, POD));
        })
      ).filter(({ overview }) => overview);
      expect(seen.map(({ state }) => state)).toEqual(["empty", "figures"]);
      const meters = (names: string[]) =>
        names.flatMap((name) => [`CPU of ${name}`, `Memory of ${name}`]);
      expect(seen.map((one) => one.rows)).toEqual([
        meters(waiting),
        meters(answered),
      ]);
      expect(labels()).toBe(alive * 2);
      expect(
        within(containersSection()).queryAllByText("No data yet"),
      ).toHaveLength((alive - answered.length) * 2);
    },
  );

  test("the details beside a list draw the waiting section too, when no list reads the pod's namespace", async () => {
    const fake = metered();
    const workbench = await mountKube(fake);
    workbench.state.set(null, presetKey(PODS), {
      columns: { CPU: false, Memory: false },
      widths: {},
    });
    act(() => {
      workbench.editors.open("twigo://prod-eu/list/v1/pods");
    });
    await settle();
    const running = screen
      .getAllByRole("row")
      .slice(1)
      .find(
        (row) =>
          row.querySelector('[data-column="Status"]')?.textContent ===
          "Running",
      );
    fireEvent.click(running ?? document.body);
    const seen = await frames(DWELL_MS + 100, 10, () => {
      answer(fake, POD);
    });
    expect(shownStates(seen)).toEqual(["empty", "figures"]);
  });

  test("a node's Usage section is in the Overview's first paint with its pair of empty meters", async () => {
    const fake = metered();
    const workbench = await mountKube(fake);
    act(() => {
      workbench.editors.open(NODE_URI);
    });
    const seen = (
      await frames(100, 10, () => {
        answer(fake, NODE);
      })
    ).filter(({ overview }) => overview);
    expect(seen.map(({ state }) => state)).toEqual(["empty", "figures"]);
    expect(seen[0]?.rows).toEqual(["CPU", "Memory"]);
    expect(within(usageSection()).getAllByRole("meter")).toHaveLength(2);
  });

  test.each([
    ["a pod", FIRST, POD],
    ["a node", NODE_URI, NODE],
  ])(
    "%s's figures stay while its tab returns and while the document shows again, until the answer replaces them",
    async (_, open, figures) => {
      const fake = metered();
      const workbench = await mountKube(fake);
      act(() => {
        workbench.editors.open(open);
      });
      await settle();
      answer(fake, figures);
      await trail();
      expect(drawn()).toBe("figures");
      act(() => {
        workbench.editors.open("twigo://prod-eu/list/apps/v1/deployments");
      });
      await settle();
      act(() => {
        workbench.editors.activate(open);
      });
      expect((await trail()).filter((state) => state !== "none")).toEqual([
        "figures",
      ]);

      const hidden = vi.spyOn(document, "hidden", "get").mockReturnValue(true);
      act(() => {
        document.dispatchEvent(new Event("visibilitychange"));
      });
      await settle(2);
      hidden.mockReturnValue(false);
      act(() => {
        document.dispatchEvent(new Event("visibilitychange"));
      });
      expect((await trail()).filter((state) => state !== "none")).toEqual([
        "figures",
      ]);
    },
  );

  test("where the API refuses, a section waits with empty meters until the batch says so, and one whose first batch says it draws the sentence at once", async () => {
    const forbidden = refusing("forbidden");
    let first: Usage | null = WAITING;
    const fake = metered(() => first);
    const workbench = await mountKube(fake);
    act(() => {
      workbench.editors.open(FIRST);
    });
    expect(await drawing(fake, forbidden)).toEqual(["empty", "sentence"]);

    first = forbidden;
    act(() => {
      workbench.editors.open(podUri("auth", "auth-worker-6c7d8e9f0-q1w2e"));
    });
    expect(await drawing(fake)).toEqual(["sentence"]);
  });

  test("a node the person may not read the metrics of says nothing of a pod whose metrics they may", async () => {
    const fake = metered();
    const workbench = await mountKube(fake);
    act(() => {
      workbench.editors.open(NODE_URI);
    });
    expect(await drawing(fake, refusing("forbidden"))).toEqual([
      "empty",
      "sentence",
    ]);
    act(() => {
      workbench.editors.open(FIRST);
    });
    expect(await drawing(fake, POD)).toEqual(["empty", "figures"]);
  });

  test("where the API is stale, every pod's Overview has the sentence in its first paint, and no empty meters stand for it", async () => {
    const fake = metered(() => refusing("unavailable"));
    const workbench = await mountKube(fake);
    for (const uri of [
      FIRST,
      podUri("payments", "payments-api-5d8f7c9b6-m3n4b"),
    ]) {
      act(() => {
        workbench.editors.open(uri);
      });
      expect(shownStates(await frames())).toEqual(["sentence"]);
    }
  });

  test("a context that serves no Metrics API stands nothing in place", async () => {
    const workbench = await mountKube(metered(() => null));
    act(() => {
      workbench.editors.open(FIRST);
    });
    expect(await trail()).toEqual(["none"]);
  });

  test("once the API is gone, no section stands in place for the open pod or for the next", async () => {
    let first: Usage | null = WAITING;
    const fake = metered(() => first);
    const workbench = await mountKube(fake);
    act(() => {
      workbench.editors.open(FIRST);
    });
    await settle();
    answer(fake, POD);
    await trail();
    expect(drawn()).toBe("figures");
    expect(
      await trail(100, 10, () => {
        answer(fake, ABSENT);
      }),
    ).toEqual(["figures", "none"]);
    first = null;
    act(() => {
      workbench.editors.open(
        podUri("payments", "payments-api-5d8f7c9b6-m3n4b"),
      );
    });
    expect(await trail()).toEqual(["none"]);
  });
});
