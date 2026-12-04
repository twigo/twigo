import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { ViewState } from "@twigo/protocol";
import {
  context,
  createFake,
  logBatch,
  objectBatch,
  OBJECTS,
  REPORT,
  type FakeBackend,
} from "@twigo/protocol/testing";
import { carriesCode, inWorkbench } from "@twigo/workbench/testing";
import { testWorkbench } from "@twigo/workbench/fake";
import { mountKube } from "../test/fake";
import { settle } from "../test/workbench";
import { withScreenSize } from "@twigo/ui/testing";
import { ViewStatus } from "./ViewStatus";
import { ending } from "./xterm/words";

vi.mock("./edit/YamlEditor", () => ({
  default: ({
    text,
    onChange,
  }: {
    text: string;
    onChange: (text: string) => void;
  }) => (
    <textarea
      aria-label="YAML"
      value={text}
      onChange={(event) => {
        onChange(event.target.value);
      }}
    />
  ),
}));

withScreenSize(1000);

beforeEach(() => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
});

afterEach(() => {
  cleanup();
  vi.clearAllTimers();
  vi.useRealTimers();
});

const PANICKED = {
  code: "internal.panic",
  kind: "internal",
  message: "Twigo stopped this list on an internal error",
} as const;

const STOPPED: ViewState = { state: "error", error: PANICKED };

test("a list that Twigo's own code stopped says so in one wording, offers Reopen where it can open again, and Report… opens the report", async () => {
  const fake = createFake();
  fake.reply("report_problem", REPORT);
  const workbench = await testWorkbench(fake);
  const reopen = vi.fn();
  render(<ViewStatus status={STOPPED} what="pods" onRetry={reopen} />, {
    wrapper: inWorkbench(workbench),
  });
  expect(screen.getByText("Twigo hit an internal error")).toBeTruthy();
  expect(screen.getByText("This view stopped.")).toBeTruthy();
  expect(screen.queryByText("Could not load pods")).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Reopen" }));
  expect(reopen).toHaveBeenCalledOnce();
  await act(async () => {
    fireEvent.click(screen.getByRole("button", { name: "Report…" }));
    await Promise.resolve();
  });
  expect(workbench.problemReport.report).toBeDefined();
});

test("a view that failed for any other reason keeps its words, its Retry and no Report…", async () => {
  const workbench = await testWorkbench();
  render(
    <ViewStatus
      status={{
        state: "error",
        error: { ...PANICKED, code: "server.invalid", kind: "invalidInput" },
      }}
      what="pods"
      onRetry={() => undefined}
    />,
    { wrapper: inWorkbench(workbench) },
  );
  expect(screen.getByText("Could not load pods")).toBeTruthy();
  expect(screen.getByRole("button", { name: "Retry" })).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Report…" })).toBeNull();
});

const DEPLOYMENT =
  "twigo://prod-eu/object/apps/v1/deployments/payments/payments-api";

function showDeployment(fake: FakeBackend) {
  act(() => {
    fake.stream("object_open").push(
      objectBatch({
        overview: OBJECTS.deployment.overview,
        manifest: OBJECTS.deployment.manifest,
      }),
    );
  });
}

function stopObject(fake: FakeBackend) {
  act(() => {
    fake.stream("object_open").push(objectBatch({ status: STOPPED }));
  });
}

test("an object page that Twigo stopped is opened again by Reopen, which subscribes anew", async () => {
  const fake = createFake();
  const workbench = await mountKube(fake);
  act(() => {
    workbench.editors.open(DEPLOYMENT);
  });
  await settle(2);
  stopObject(fake);
  await settle(2);
  expect(screen.getByText("Twigo hit an internal error")).toBeTruthy();
  const before = fake.streams("object_open").length;
  fireEvent.click(screen.getByRole("button", { name: "Reopen" }));
  await settle(2);
  expect(fake.streams("object_open").length).toBeGreaterThan(before);
  stopObject(fake);
  await settle(2);
  expect(screen.getByText("Twigo hit an internal error")).toBeTruthy();
});

test("an object that Twigo stopped after its manifest came keeps the edit under its code, Report… and Reopen, and Reopen subscribes anew", async () => {
  const fake = createFake();
  fake.reply("schema_get", "{}");
  const workbench = await mountKube(fake);
  act(() => {
    workbench.editors.open(DEPLOYMENT);
  });
  await settle(2);
  showDeployment(fake);
  await settle(4);
  fireEvent.click(screen.getByRole("tab", { name: /^YAML/ }));
  await settle(4);
  const field = screen.getByRole<HTMLTextAreaElement>("textbox", {
    name: "YAML",
  });
  fireEvent.change(field, { target: { value: "kind: Deployment\n# mine\n" } });
  expect(screen.queryByText("Twigo hit an internal error.")).toBeNull();

  stopObject(fake);
  await settle(2);
  const banner = screen
    .getByText("Twigo hit an internal error.")
    .closest<HTMLElement>("[data-tone]");
  if (!banner) throw new Error("no banner");
  expect(banner.textContent).toContain("Your edit is kept");
  expect(carriesCode(banner, "internal.panic")).toBe(true);
  expect(screen.getByRole("button", { name: "Report…" })).toBeTruthy();

  const before = fake.streams("object_open").length;
  fireEvent.click(screen.getByRole("button", { name: "Reopen" }));
  await settle(4);
  expect(fake.streams("object_open").length).toBeGreaterThan(before);
  showDeployment(fake);
  await settle(4);
  expect(
    screen.getByRole<HTMLTextAreaElement>("textbox", { name: "YAML" }).value,
  ).toBe("kind: Deployment\n# mine\n");
});

test("a session that Twigo stopped ends in the scrollback with the one wording", () => {
  const { title } = ending({
    reason: "failed",
    error: {
      code: "internal.panic",
      kind: "internal",
      message: "Twigo stopped this shell on an internal error",
    },
  });
  expect(title).toBe("Twigo hit an internal error and this shell stopped.");
});

test("the logs of a container that Twigo stopped say so over the lines, with Report… and Reopen, which opens the session anew", async () => {
  const fake = createFake();
  fake.contexts(context("qa"));
  const workbench = await mountKube(fake);
  await act(() => workbench.spaces.open("qa"));
  act(() => {
    workbench.spaces.select("qa");
  });
  await act(() =>
    workbench.commands.execute("k8s.logs.open", workbench.keys.lookup(null), {
      space: "qa",
      gvr: { group: "", version: "v1", resource: "pods" },
      namespace: "auth",
      name: "auth-api-1p2si70-e9vxn",
    }),
  );
  await settle(2);
  const stopLogs = () => {
    act(() => {
      fake.stream("logs_open").push(
        logBatch({
          pods: [
            {
              name: "auth-api-1p2si70-e9vxn",
              generated: 17,
              status: "Running",
              tone: "success",
              containers: [
                {
                  name: "api",
                  stream: {
                    state: "error",
                    error: {
                      ...PANICKED,
                      message:
                        "Twigo stopped this log stream on an internal error",
                    },
                  },
                },
              ],
            },
          ],
        }),
      );
    });
  };
  stopLogs();
  await settle(2);
  expect(screen.getByText("Twigo hit an internal error.")).toBeTruthy();
  expect(document.body.textContent).toContain("The logs of e9vxn/api stopped.");
  expect(screen.getByRole("button", { name: "Report…" })).toBeTruthy();
  const before = fake.streams("logs_open").length;
  fireEvent.click(screen.getByRole("button", { name: "Reopen" }));
  await settle(2);
  expect(fake.streams("logs_open").length).toBeGreaterThan(before);
});
