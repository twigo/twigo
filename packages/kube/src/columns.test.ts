import { expect, test } from "vitest";
import { HELM_RELEASES, type Column } from "@twigo/protocol";
import {
  byHealth,
  cellFinished,
  cellTone,
  columnRule,
  hasHealth,
  IN_FLIGHT,
  JOINING,
  problemColumn,
  problemOf,
  rowFinished,
  rowTone,
  summaryColumn,
  wordColumn,
} from "./columns";
import JOINED from "../../protocol/src/joined-kinds-cases.json";
import CASES from "../../protocol/src/pod-status-cases.json";
import { PODS } from "./kinds";

const column = (name: string, kind: Column["kind"] = "string"): Column => ({
  name,
  kind,
  priority: 0,
});

test("a pod's Status takes the tone the shared cases say", () => {
  const tones = { neutral: undefined, warning: "warn", danger: "error" };
  expect(
    CASES.cases.filter(
      ({ status, tone }) =>
        cellTone(PODS, "Status", status) !== tones[tone as keyof typeof tones],
    ),
  ).toEqual([]);
});

test("a column's rule comes from its kind, then its name, then its resource", () => {
  expect(columnRule(PODS, column("Age", "age"))).toMatchObject({
    cell: "age",
    align: "end",
    secondary: true,
  });
  expect(columnRule(PODS, column("Name"))).toMatchObject({
    cell: "name",
    primary: true,
  });
  expect(columnRule(PODS, column("Namespace"))).toMatchObject({
    secondary: true,
    groups: true,
  });
  expect(columnRule(PODS, column("Ready"))).toMatchObject({
    cell: "ratio",
    align: "end",
  });
  expect(
    columnRule(
      { ...PODS, group: "apps", resource: "statefulsets" },
      column("Ready"),
    ),
  ).toMatchObject({ cell: "text", align: "start" });
  expect(columnRule(PODS, column("Restarts", "integer"))).toMatchObject({
    cell: "restarts",
    align: "end",
  });
});

test("CPU and Memory are numbers of their own kind: end-aligned, sorted largest first, read only while shown, and never flashed", () => {
  for (const [kind, cell] of [
    ["cpu", "cpu"],
    ["memory", "memory"],
  ] as const) {
    expect(columnRule(PODS, column("Any", kind))).toMatchObject({
      cell,
      align: "end",
      descendFirst: true,
      metric: true,
      flash: false,
    });
  }
  expect(columnRule(PODS, column("Restarts", "integer"))).toMatchObject({
    descendFirst: false,
    metric: false,
    flash: true,
  });
});

test("a pod's status column is Status, and its abnormal values have tones", () => {
  expect(wordColumn(PODS)).toBe("Status");
  expect(wordColumn({ ...PODS, resource: "services" })).toBeUndefined();
  expect(cellTone(PODS, "Status", "CrashLoopBackOff")).toBe("error");
  expect(cellTone(PODS, "Status", "ContainerCreating")).toBe("warn");
  expect(cellTone(PODS, "Status", "Running")).toBeUndefined();
  expect(cellTone(PODS, "Ready", "1/2")).toBe("warn");
  expect(cellTone(PODS, "Ready", "2/2")).toBeUndefined();
});

test("every status the pod printer writes has its tone, and a reason it does not know fails", () => {
  const healthy = ["Running", "Completed", "Succeeded", "ExitCode:0"];
  const waiting = [
    "Pending",
    "ContainerCreating",
    "PodInitializing",
    "SchedulingGated",
    "NotReady",
    "Terminating",
    "RestartingAllContainers",
    "Init:0/1",
    "Init:2/3",
    "Init:RestartingAllContainers",
  ];
  const failing = [
    "Failed",
    "Unknown",
    "ExitCode:1",
    "ExitCode:137",
    "Signal:9",
    "CrashLoopBackOff",
    "ErrImagePull",
    "ImagePullBackOff",
    "ImageInspectError",
    "ErrImageNeverPull",
    "InvalidImageName",
    "CreateContainerConfigError",
    "PreCreateHookError",
    "CreateContainerError",
    "PreStartHookError",
    "PostStartHookError",
    "RunContainerError",
    "Error",
    "OOMKilled",
    "ContainerCannotRun",
    "ContainerStatusUnknown",
    "DeadlineExceeded",
    "Evicted",
    "NodeLost",
    "Preempting",
    "Terminated",
    "NodeShutdown",
    "OutOfcpu",
    "OutOfmemory",
    "OutOfephemeral-storage",
    "OutOfpods",
    "OutOfnvidia.com/gpu",
    "NodeAffinity",
    "NodeName",
    "NodePorts",
    "TaintToleration",
    "UnexpectedAdmissionError",
    "UnknownReason",
    "InvalidNodeInfo",
    "PodOSNotSupported",
    "PodOSSelectorNodeLabelDoesNotMatch",
    "SysctlForbidden",
    "AppArmor",
    "SMTAlignmentError",
    "TopologyAffinityError",
    "SomeFutureReason",
    "Init:CrashLoopBackOff",
    "Init:ImagePullBackOff",
    "Init:ErrImagePull",
    "Init:CreateContainerConfigError",
    "Init:Error",
    "Init:OOMKilled",
    "Init:ContainerCannotRun",
    "Init:DeadlineExceeded",
    "Init:ExitCode:1",
    "Init:Signal:9",
  ];
  const tones = (statuses: readonly string[]) =>
    statuses.map((status) => [status, cellTone(PODS, "Status", status)]);
  expect(tones(healthy)).toEqual(healthy.map((status) => [status, undefined]));
  expect(tones(waiting)).toEqual(waiting.map((status) => [status, "warn"]));
  expect(tones(failing)).toEqual(failing.map((status) => [status, "error"]));
  expect(
    [...healthy, ...waiting, ...failing].filter((status) =>
      IN_FLIGHT.test(status),
    ),
  ).toEqual([
    "ContainerCreating",
    "PodInitializing",
    "Terminating",
    "RestartingAllContainers",
    "Init:0/1",
    "Init:2/3",
  ]);
});

test("a node's Status takes its tones, and a Deployment's Ready, which its page names it by", () => {
  const nodes = { ...PODS, resource: "nodes" };
  const deployments = { group: "apps", version: "v1", resource: "deployments" };
  expect(wordColumn(nodes)).toBe("Status");
  expect(cellTone(nodes, "Status", "NotReady")).toBe("error");
  expect(cellTone(nodes, "Status", "NotReady,SchedulingDisabled")).toBe(
    "error",
  );
  expect(cellTone(nodes, "Status", "Unknown")).toBe("error");
  expect(cellTone(nodes, "Status", "Ready")).toBeUndefined();
  expect(cellTone(nodes, "Status", "Ready,SchedulingDisabled")).toBeUndefined();
  expect(wordColumn(deployments)).toBe("Ready");
  expect(cellTone(deployments, "Ready", "0/1")).toBe("warn");
  expect(cellTone(deployments, "Ready", "2/2")).toBeUndefined();
});

test("an embedded list counts by the Health column where the shared cases say a list joins its rows' pods, else by the status word", () => {
  expect(
    JOINED.cases.filter(
      ({ group, resource, joins }) =>
        (summaryColumn({ group, version: "v1", resource }) === "Health") !==
        joins,
    ),
  ).toEqual([]);
  expect(summaryColumn(PODS)).toBe("Status");
  expect(
    summaryColumn({ group: "batch", version: "v1", resource: "cronjobs" }),
  ).toBeUndefined();
});

test("the kinds the webview counts by Health are exactly the ones the shared cases say a list joins", () => {
  expect([...JOINING].sort()).toEqual(
    JOINED.cases
      .filter(({ joins }) => joins)
      .map(({ group, resource }) => `${group}/${resource}`)
      .sort(),
  );
});

test("the core's Health and Workload columns are drawn nowhere, and Health's words take their tones", () => {
  for (const [name, kind] of [
    ["Health", "health"],
    ["Workload", "workload"],
  ] as const)
    expect(columnRule(PODS, column(name, kind)).internal).toBe(true);
  expect(columnRule(PODS, column("Status")).internal).toBe(false);
  expect(
    ["failing", "pending", "healthy", "finished", ""].map((word) =>
      cellTone(PODS, "Health", word),
    ),
  ).toEqual(["error", "warn", undefined, undefined, undefined]);
});

test("a health takes in its words of the Health column, and a row with none is in none", () => {
  expect(
    byHealth(
      ["healthy", "finished", "pending", "failing", ""].map((value, at) => ({
        value,
        count: at + 1,
      })),
    ),
  ).toEqual({ ok: 3, warn: 3, error: 4 });
});

test("a row's tone and end are its Health's, whatever its Status says", () => {
  const columns = [
    column("Name"),
    column("Status"),
    column("Health", "health"),
  ];
  const row = (status: string, health: string) => ({
    id: "r",
    created: null,
    received: "2026-11-16T12:00:00.000Z",
    generated: null,
    pods: null,
    why: null,
    cells: ["api", status, health],
  });
  expect(
    [
      row("Error", "healthy"),
      row("Running", "failing"),
      row("Running", "pending"),
      row("Running", ""),
    ].map((each) => rowTone(columns, each)),
  ).toEqual([undefined, "error", "warn", undefined]);
  expect(rowFinished(columns, row("Running", "finished"))).toBe(true);
  expect(rowFinished(columns, row("Completed", "healthy"))).toBe(false);
  expect(hasHealth(columns)).toBe(true);
  expect(hasHealth([column("Health")])).toBe(false);
  expect(rowTone([column("Health")], row("Error", "failing"))).toBeUndefined();
});

test("an object is finished by the words kubectl prints for a pod that ran to completion, and by no other status", () => {
  const finished = (statuses: readonly string[]) =>
    statuses.map((status) => [status, cellFinished(PODS, "Status", status)]);
  const ended = ["Completed", "Succeeded", "ExitCode:0"];
  const other = [
    "Running",
    "Pending",
    "ContainerCreating",
    "PodInitializing",
    "NotReady",
    "Terminating",
    "Unknown",
    "Error",
    "OOMKilled",
    "ContainerCannotRun",
    "DeadlineExceeded",
    "Evicted",
    "ExitCode:1",
    "Signal:9",
    "CrashLoopBackOff",
    "ImagePullBackOff",
    "Init:Error",
    "Init:ExitCode:1",
    "Init:0/2",
  ];
  expect(finished(ended)).toEqual(ended.map((status) => [status, true]));
  expect(finished(other)).toEqual(other.map((status) => [status, false]));
});

test("only a pod's Status can finish an object: a node's and a Deployment's words never do", () => {
  const nodes = { ...PODS, resource: "nodes" };
  const deployments = { group: "apps", version: "v1", resource: "deployments" };
  const jobs = { group: "batch", version: "v1", resource: "jobs" };
  expect(cellFinished(nodes, "Status", "Completed")).toBe(false);
  expect(cellFinished(deployments, "Ready", "0/1")).toBe(false);
  expect(cellFinished(jobs, "Status", "Complete")).toBe(false);
  expect(columnRule(deployments, column("Ready")).tone?.("0/1")).toBe("warn");
  expect(
    columnRule({ ...deployments, resource: "statefulsets" }, column("Ready"))
      .tone,
  ).toBeUndefined();
  expect(columnRule(jobs, column("Completions")).tone).toBeUndefined();
});

test("a column's cells are figures by their cell kind, or by a numeric column kind", () => {
  const figures = (name: string, kind: Column["kind"] = "string") =>
    columnRule(PODS, column(name, kind)).figures;
  expect(figures("Ready")).toBe(true);
  expect(figures("Restarts")).toBe(true);
  expect(figures("Age", "age")).toBe(true);
  expect(figures("CPU", "cpu")).toBe(true);
  expect(figures("Memory", "memory")).toBe(true);
  expect(figures("Priority", "integer")).toBe(true);
  expect(figures("Name")).toBe(false);
  expect(figures("Status")).toBe(false);
  expect(figures("Node")).toBe(false);
});

test("a hovered row's icons may lie over any column but a Name, a Ready or a Status, whatever their cells", () => {
  const statefulSets = {
    group: "apps",
    version: "v1",
    resource: "statefulsets",
  };
  const jobs = { group: "batch", version: "v1", resource: "jobs" };
  const coverable = (gvr: typeof PODS, name: string, kind?: Column["kind"]) =>
    columnRule(gvr, column(name, kind)).coverable;
  expect(coverable(PODS, "Name")).toBe(false);
  expect(coverable(PODS, "Ready")).toBe(false);
  expect(coverable(PODS, "Status")).toBe(false);
  expect(columnRule(statefulSets, column("Ready")).cell).toBe("text");
  expect(coverable(statefulSets, "Ready")).toBe(false);
  expect(coverable(jobs, "Status")).toBe(false);
  expect(coverable(PODS, "Restarts")).toBe(true);
  expect(coverable(PODS, "Age", "age")).toBe(true);
  expect(coverable(PODS, "CPU", "cpu")).toBe(true);
  expect(coverable(PODS, "Node")).toBe(true);
  expect(coverable(statefulSets, "Containers")).toBe(true);
});

test("a resource's Problem column is where its columns say, and a row has a problem only where that cell holds a code", () => {
  const columns = [column("Name"), column("Status"), column("Problem")];
  const row = (cell: string | null) => ({
    id: "r",
    created: null,
    received: "2026-11-16T12:00:00.000Z",
    generated: null,
    pods: null,
    why: null,
    cells: ["alpha", "unreadable", cell],
  });
  const at = problemColumn(HELM_RELEASES, columns);
  expect(at).toBe(2);
  expect(problemOf(at, row("helm.truncated"))).toBe("helm.truncated");
  expect(problemOf(at, row(""))).toBeUndefined();
  expect(problemOf(at, row(null))).toBeUndefined();
  expect(problemColumn(PODS, columns)).toBe(-1);
  expect(problemOf(-1, row("helm.truncated"))).toBeUndefined();
});
