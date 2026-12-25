import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@testing-library/react";
import { useState } from "react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { IpcError, type ContextAuth } from "@twigo/protocol";
import { wire, type FakeBackend } from "@twigo/protocol/testing";
import { Changes } from "../changes";
import {
  AWS,
  AZURE,
  credentialed,
  DEVICE_CODE,
  exited,
  running,
  trusted,
  untrusted,
  using,
} from "../credentials.fake";
import { testWorkbench, threeSpaces } from "../fake";
import { SideFoot } from "../parts/SideFoot";
import type { SpaceConnection } from "../spaces/status";
import { inWorkbench } from "../testing";
import { ClusterLine } from "./ClusterLine";
import { useClusterLine } from "./line";

const URI = "twigo://prod-eu/list/v1/pods";
const REFUSED = wire(
  "server.unauthorized",
  "The cluster does not accept the credentials.",
);
const UNREACHED = wire("connect.refused", "Connection refused");

beforeEach(() => {
  vi.useFakeTimers();
  vi.setSystemTime(new Date(2026, 11, 25, 21, 58));
});

afterEach(() => {
  cleanup();
  vi.clearAllTimers();
  vi.useRealTimers();
});

function View({ read }: { read: boolean }) {
  const says = useClusterLine(read);
  const [typed, setTyped] = useState("");
  return (
    <>
      <p>{says ? "said above" : "said here"}</p>
      <input
        aria-label="Filter"
        value={typed}
        onChange={(event) => {
          setTyped(event.target.value);
        }}
      />
    </>
  );
}

async function lined({
  auth,
  connection = { tone: "ok", label: "Connected" },
  read = false,
  opens = true,
}: {
  auth?: ContextAuth;
  connection?: SpaceConnection;
  read?: boolean;
  opens?: boolean;
} = {}) {
  const fake = threeSpaces();
  const push = credentialed(fake, {
    ...trusted(),
    ...(auth && { "prod-eu": auth }),
  });
  fake.reply("context_sign_in", null);
  fake.reply("context_sign_in_cancel", null);
  fake.reply("url_open", null);
  const workbench = await testWorkbench(fake);
  await act(() => workbench.credentials.start());
  const changes = new Changes();
  let now = connection;
  workbench.spaceStatus.register({ changes, status: () => now });
  const view = render(
    <ClusterLine uri={URI}>
      <View read={read} />
    </ClusterLine>,
    { wrapper: inWorkbench(workbench) },
  );
  if (opens) await wait(150);
  const reaches = (next: SpaceConnection) => {
    now = next;
    act(() => {
      changes.emit();
    });
  };
  const rereads = (next: boolean) => {
    view.rerender(
      <ClusterLine uri={URI}>
        <View read={next} />
      </ClusterLine>,
    );
  };
  return { fake, push, workbench, reaches, rereads };
}

const lost = (
  failure: typeof REFUSED,
  more: Partial<SpaceConnection> = {},
): SpaceConnection => ({
  tone: "error",
  label: failure.message,
  failure,
  since: Date.now(),
  ...more,
});

/** Holds the answer of a try until the test gives it, a failure or none. */
function held(fake: FakeBackend) {
  let answer!: (failure?: typeof REFUSED) => void;
  fake.reply(
    "context_retry",
    () =>
      new Promise<null>((resolve, reject) => {
        answer = (failure) => {
          if (failure) reject(new IpcError(failure.code, failure.message));
          else resolve(null);
        };
      }),
  );
  return (failure?: typeof REFUSED) => {
    answer(failure);
  };
}

const wait = (ms: number) => act(() => vi.advanceTimersByTimeAsync(ms));
const line = () => screen.queryByRole("region");
const named = (name: string) => screen.queryByRole("region", { name });
const button = (name: string) => screen.getByRole("button", { name });

function clipboard() {
  const writeText = vi.fn(() => Promise.resolve());
  Object.defineProperty(navigator, "clipboard", {
    configurable: true,
    value: { writeText },
  });
  return writeText;
}

test("a failed plugin's line is a region named by why, with its fix, which Copy command copies and Try again runs", async () => {
  const writeText = clipboard();
  const { fake, workbench } = await lined({ auth: using(AWS, exited) });
  const said = named("aws gave no credentials.");
  expect(said?.textContent).toContain(
    "Run aws sso login --profile dev-admin in a terminal, then try again.",
  );
  expect(said?.textContent).toContain("credentials.plugin-failed");
  expect(screen.getByText("said above")).toBeTruthy();
  expect(workbench.spaceStatus.line).toBe("aws gave no credentials.");
  fireEvent.click(button("Copy command"));
  await wait(0);
  expect(writeText).toHaveBeenCalledWith("aws sso login --profile dev-admin");
  expect(button("Copied")).toBeTruthy();
  fireEvent.click(button("Try again"));
  expect(fake.requests("context_sign_in")).toEqual(["prod-eu"]);
});

test("a view that opens says what it holds before the line says that it holds nothing", async () => {
  const connection = lost(REFUSED);
  const { workbench, rereads } = await lined({ connection, opens: false });
  await wait(149);
  expect(line()).toBeNull();
  expect(screen.getByText("said above")).toBeTruthy();
  expect(workbench.spaceStatus.line).toBeDefined();
  rereads(true);
  expect(
    named("Not signed in. Nothing here is newer than 21:58."),
  ).toBeTruthy();
});

test("a plugin asked again leaves the line as it was until its run ends", async () => {
  const { push, reaches } = await lined({ auth: using(AWS, exited) });
  const failure = wire("credentials.plugin-failed", "aws exited with 255");
  reaches(lost(failure));
  fireEvent.click(button("Try again"));
  act(() => {
    push("prod-eu", using(AWS, running()));
  });
  await wait(3_000);
  expect(named("aws gave no credentials.")).toBeTruthy();
  expect(screen.getByRole("status").textContent).toBe("");
  act(() => {
    push("prod-eu", using(AWS, exited));
  });
  expect(named("aws gave no credentials.")).toBeTruthy();
  expect(screen.getByRole("status").textContent).toMatch(/no change\.$/);
});

test("a run that needs the person says its code with a button that copies it, and opens the sign-in page or cancels", async () => {
  const writeText = clipboard();
  const { fake } = await lined({ auth: using(AZURE, running(DEVICE_CODE)) });
  expect(named("Finish signing in in your browser.")?.textContent).toContain(
    "Enter the code F3JQ7K9PL on the sign-in page.",
  );
  fireEvent.click(button("Copy code"));
  await wait(0);
  expect(writeText).toHaveBeenCalledWith("F3JQ7K9PL");
  fireEvent.click(button("Open the sign-in page"));
  expect(fake.requests("url_open")).toEqual([
    "https://microsoft.com/devicelogin",
  ]);
  fireEvent.click(button("Cancel"));
  expect(fake.requests("context_sign_in_cancel")).toEqual(["prod-eu"]);
});

test("Details opens the plugin's command and what it printed", async () => {
  await lined({ auth: using(AWS, exited) });
  fireEvent.click(button("Details"));
  const details = screen.getByRole("dialog", { name: "Sign-in details" });
  expect(details.textContent).toContain("eks get-token --cluster-name dev");
  expect(
    within(details).getByRole("button", { name: "Hide output" }),
  ).toBeTruthy();
});

test("Review… opens the trust prompt", async () => {
  const { workbench } = await lined({ auth: untrusted(AZURE) });
  const trust = vi.spyOn(workbench.credentials, "setTrustOpen");
  fireEvent.click(button("Review…"));
  expect(trust).toHaveBeenCalledWith(true);
});

test("over rows that stay the title says how old they are", async () => {
  const { reaches, rereads } = await lined({ auth: { state: "none" } });
  expect(line()).toBeNull();
  reaches(lost(REFUSED));
  expect(named("The cluster does not accept your credentials.")).toBeTruthy();
  rereads(true);
  expect(
    named("Not signed in. Nothing here is newer than 21:58."),
  ).toBeTruthy();
});

test("over rows that stay a connection that fails is said once it has lasted 5 s", async () => {
  const { reaches } = await lined({ read: true });
  reaches(lost(UNREACHED));
  await wait(4_900);
  expect(line()).toBeNull();
  expect(screen.getByText("said here")).toBeTruthy();
  await wait(200);
  expect(
    named("The cluster does not answer. Nothing here is newer than 21:58."),
  ).toBeTruthy();
});

test.each([
  [
    "a connection that fails over a view that has read nothing",
    UNREACHED,
    false,
  ],
  ["a refused credential over rows", REFUSED, true],
])("%s is said at once", async (_, failure, read) => {
  const { reaches } = await lined({ read });
  reaches(lost(failure));
  expect(line()).not.toBeNull();
});

test("the line comes and goes by itself, and the view under it stays as it was", async () => {
  const { reaches } = await lined();
  const filter = screen.getByRole("textbox", { name: "Filter" });
  fireEvent.change(filter, { target: { value: "api" } });
  reaches(lost(REFUSED));
  expect(screen.getByRole("textbox", { name: "Filter" })).toBe(filter);
  reaches({ tone: "ok", label: "Connected" });
  expect(line()).toBeNull();
  expect(screen.getByRole("textbox", { name: "Filter" })).toBe(filter);
  expect(filter).toHaveProperty("value", "api");
});

test("Try again asks the cluster at once, and says when it tried once the answer changed nothing", async () => {
  const { fake, reaches } = await lined();
  const answer = held(fake);
  reaches(lost(UNREACHED));
  fireEvent.click(button("Try again"));
  expect(fake.requests("context_retry")).toEqual(["prod-eu"]);
  await wait(2_000);
  const told = () => screen.getByRole("status").textContent;
  expect(told()).toBe("");
  answer(UNREACHED);
  await wait(0);
  expect(told()).toBe("Tried at 21:58:02, no change.");
  reaches({ tone: "ok", label: "Connected" });
  reaches(lost(UNREACHED));
  expect(told()).toBe("");
});

test("a try the cluster takes says nothing of no change while the views catch up", async () => {
  const { fake, reaches } = await lined();
  const answer = held(fake);
  reaches(lost(UNREACHED));
  fireEvent.click(button("Try again"));
  answer();
  await wait(1_000);
  expect(line()).not.toBeNull();
  expect(screen.getByRole("status").textContent).toBe("");
});

test("the line stays while a try is out, though nothing fails for that moment", async () => {
  const { fake, reaches } = await lined();
  const answer = held(fake);
  reaches(lost(UNREACHED));
  fireEvent.click(button("Try again"));
  reaches({ tone: "warn", label: "Connecting" });
  await wait(5_000);
  expect(line()).not.toBeNull();
  answer();
  await wait(0);
  expect(line()).toBeNull();
});

test("the foot says nothing of the credentials while the line does", async () => {
  const { workbench } = await lined({
    auth: using(AZURE, running(DEVICE_CODE)),
  });
  render(<SideFoot />, { wrapper: inWorkbench(workbench) });
  expect(screen.queryByText("Signing in…")).toBeNull();
  cleanup();
  render(<SideFoot />, { wrapper: inWorkbench(workbench) });
  expect(screen.getByText("Signing in…")).toBeTruthy();
});
