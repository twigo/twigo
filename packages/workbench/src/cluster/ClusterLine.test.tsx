import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@testing-library/react";
import { useState, type ReactNode } from "react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { IpcError, type ContextAuth } from "@twigo/protocol";
import { wire, type FakeBackend } from "@twigo/protocol/testing";
import { Changes } from "../changes";
import {
  AWS,
  AZURE,
  cancelled,
  credentialed,
  DEVICE_CODE,
  exited,
  ready,
  running,
  trusted,
  untrusted,
  using,
} from "../credentials.fake";
import { testWorkbench, threeSpaces } from "../fake";
import { Announcer } from "../parts/Announcer";
import { SideFoot } from "../parts/SideFoot";
import { EditorShownContext } from "../react";
import type { SpaceConnection } from "../spaces/status";
import { inWorkbench } from "../testing";
import { ClusterLine } from "./ClusterLine";
import { useClusterLine, type Holds } from "./line";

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

function View({ holds }: { holds: Holds }) {
  const says = useClusterLine(holds);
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
  holds = "nothing",
  opens = true,
  answers = true,
}: {
  auth?: ContextAuth;
  connection?: SpaceConnection;
  holds?: Holds;
  opens?: boolean;
  /** Whether Rust answers the watch of the context's credentials. */
  answers?: boolean;
} = {}) {
  const fake = threeSpaces();
  const push = credentialed(fake, {
    ...trusted(),
    ...(auth && { "prod-eu": auth }),
  });
  fake.reply("context_sign_in", null);
  fake.reply("context_sign_in_cancel", null);
  fake.reply("url_open", null);
  if (!answers)
    fake.reply("context_auth_watch", () => new Promise(() => undefined));
  const workbench = await testWorkbench(fake);
  await act(() => workbench.credentials.start());
  const changes = new Changes();
  let now = connection;
  workbench.spaceStatus.register({ changes, status: () => now });
  const view = render(
    <ClusterLine uri={URI}>
      <View holds={holds} />
    </ClusterLine>,
    { wrapper: inWorkbench(workbench) },
  );
  if (opens) await settles();
  const reaches = (next: SpaceConnection) => {
    now = next;
    act(() => {
      changes.emit();
    });
  };
  const rereads = (next: Holds) => {
    view.rerender(
      <ClusterLine uri={URI}>
        <View holds={next} />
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
  lostAt: Date.now(),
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
const settles = () => wait(200);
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
  await wait(199);
  expect(line()).toBeNull();
  expect(screen.getByText("said above")).toBeTruthy();
  expect(workbench.spaceStatus.line).toBeDefined();
  rereads("kept");
  await wait(1);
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
  await settles();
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
  await settles();
  expect(named("The cluster does not accept your credentials.")).toBeTruthy();
  rereads("kept");
  await settles();
  expect(
    named("Not signed in. Nothing here is newer than 21:58."),
  ).toBeTruthy();
});

test("over rows that stay a connection that fails is said once it has lasted 5 s", async () => {
  const { reaches } = await lined({ holds: "kept" });
  reaches(lost(UNREACHED));
  await wait(4_900);
  expect(line()).toBeNull();
  expect(screen.getByText("said here")).toBeTruthy();
  await wait(100);
  await settles();
  expect(
    named("The cluster does not answer. Nothing here is newer than 21:58."),
  ).toBeTruthy();
});

test.each<[string, typeof REFUSED, Holds]>([
  [
    "a connection that fails over a view that has read nothing",
    UNREACHED,
    "nothing",
  ],
  ["a refused credential over rows", REFUSED, "kept"],
])("%s is said at once", async (_, failure, holds) => {
  const { reaches } = await lined({ holds });
  reaches(lost(failure));
  await settles();
  expect(line()).not.toBeNull();
});

test("the line comes and goes by itself, and the view under it stays as it was", async () => {
  const { reaches } = await lined();
  const filter = screen.getByRole("textbox", { name: "Filter" });
  fireEvent.change(filter, { target: { value: "api" } });
  reaches(lost(REFUSED));
  await settles();
  expect(line()).not.toBeNull();
  expect(screen.getByRole("textbox", { name: "Filter" })).toBe(filter);
  reaches({ tone: "ok", label: "Connected" });
  await settles();
  expect(line()).toBeNull();
  expect(screen.getByRole("textbox", { name: "Filter" })).toBe(filter);
  expect(filter).toHaveProperty("value", "api");
});

test("Try again asks the cluster at once, and says when it tried once the answer changed nothing", async () => {
  const { fake, reaches } = await lined();
  const answer = held(fake);
  reaches(lost(UNREACHED));
  await settles();
  fireEvent.click(button("Try again"));
  expect(fake.requests("context_retry")).toEqual(["prod-eu"]);
  await wait(2_000);
  const told = () => screen.getByRole("status").textContent;
  expect(told()).toBe("");
  answer(UNREACHED);
  await wait(0);
  expect(told()).toBe("Tried at 21:58:02, no change.");
  reaches({ tone: "ok", label: "Connected" });
  await settles();
  reaches(lost(UNREACHED));
  await settles();
  expect(told()).toBe("");
});

test("a try the cluster takes says nothing of no change while the views catch up", async () => {
  const { fake, reaches } = await lined();
  const answer = held(fake);
  reaches(lost(UNREACHED));
  await settles();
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
  await settles();
  fireEvent.click(button("Try again"));
  reaches({ tone: "warn", label: "Connecting" });
  await wait(5_000);
  expect(line()).not.toBeNull();
  answer();
  await wait(0);
  await settles();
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

test("the line says nothing that lasts less than 200 ms", async () => {
  const { push, reaches, workbench } = await lined({
    auth: using(AZURE, running(DEVICE_CODE)),
  });
  const says = "Finish signing in in your browser.";
  act(() => {
    push("prod-eu", using(AZURE, ready()));
  });
  await wait(50);
  reaches(lost(REFUSED));
  await wait(50);
  act(() => {
    push("prod-eu", using(AZURE, running(DEVICE_CODE)));
  });
  await wait(1_000);
  expect(named(says)).toBeTruthy();
  act(() => {
    push("prod-eu", using(AZURE, ready()));
  });
  await wait(199);
  expect(workbench.spaceStatus.line).toBe(says);
  await wait(1);
  expect(workbench.spaceStatus.line).toBe(
    "The cluster does not accept what kubelogin gave.",
  );
});

test("a plugin that signs nobody in has a line with Cancel once it has run 5 s", async () => {
  const { fake } = await lined({ auth: using(AWS, running()), opens: false });
  await wait(5_199);
  expect(line()).toBeNull();
  await wait(1);
  expect(named("aws has not answered yet.")?.textContent).toContain(
    "Twigo connects once it gives credentials.",
  );
  fireEvent.click(button("Cancel"));
  expect(fake.requests("context_sign_in_cancel")).toEqual(["prod-eu"]);
});

test("while Try again is busy with such a plugin the line turns into that one after 5 s", async () => {
  const { push, reaches } = await lined({ auth: using(AWS, exited) });
  reaches(lost(wire("credentials.plugin-failed", "aws exited with 255")));
  await settles();
  fireEvent.click(button("Try again"));
  act(() => {
    push("prod-eu", using(AWS, running()));
  });
  await wait(5_199);
  expect(named("aws gave no credentials.")).toBeTruthy();
  await wait(1);
  expect(named("aws has not answered yet.")).toBeTruthy();
  expect(button("Cancel")).toBeTruthy();
});

test("Sign in says when it tried once the plugin failed as before", async () => {
  const { fake } = await lined({ auth: using(AZURE, cancelled(AZURE)) });
  await settles();
  fireEvent.click(button("Sign in"));
  expect(fake.requests("context_sign_in")).toEqual(["prod-eu"]);
  expect(button("Sign in").getAttribute("aria-disabled")).toBe("true");
  await wait(400);
  expect(button("Sign in").getAttribute("aria-disabled")).toBeNull();
  expect(screen.getByRole("status").textContent).toMatch(
    /^Tried at .*, no change\.$/,
  );
});

test("a button of the line that goes hands on the focus it held, and the whole line does so once", async () => {
  const { push } = await lined({ auth: using(AZURE, cancelled(AZURE)) });
  const left = vi.fn();
  document.addEventListener("focusout", left);
  button("Sign in").focus();
  act(() => {
    push("prod-eu", using(AZURE, running(DEVICE_CODE)));
  });
  await settles();
  expect(left).toHaveBeenCalledTimes(1);
  button("Cancel").focus();
  act(() => {
    push("prod-eu", using(AZURE, ready()));
  });
  await settles();
  expect(line()).toBeNull();
  expect(left).toHaveBeenCalledTimes(2);
  document.removeEventListener("focusout", left);
});

test("there is no line in a hidden editor, and none over a view that reads no cluster", async () => {
  const { workbench, reaches } = await lined({ holds: "kept" });
  cleanup();
  reaches(lost(REFUSED));
  for (const [shown, child] of [
    [false, <View holds="kept" />],
    [true, <p>a diff</p>],
  ] as const) {
    render(
      <EditorShownContext.Provider value={shown}>
        <ClusterLine uri={URI}>{child}</ClusterLine>
      </EditorShownContext.Provider>,
      { wrapper: inWorkbench(workbench) },
    );
    await settles();
    expect(line()).toBeNull();
    expect(workbench.spaceStatus.line).toBeUndefined();
    cleanup();
  }
});

test("the Announcer says the line's title while one is on screen", async () => {
  const { workbench, reaches } = await lined({ auth: { state: "none" } });
  render(<Announcer />, { wrapper: inWorkbench(workbench) });
  reaches(lost(REFUSED));
  expect(
    screen.getByText("prod-eu: The cluster does not accept your credentials."),
  ).toBeTruthy();
});

test("a refusal before Rust has told the context's credentials gives no line", async () => {
  const { reaches } = await lined({ answers: false });
  reaches(lost(REFUSED));
  await wait(10_000);
  expect(line()).toBeNull();
});

test("what changes in the moment the line changes is said a moment later", async () => {
  const { push, reaches } = await lined({ auth: using(AZURE, ready()) });
  await act(async () => {
    reaches(lost(REFUSED));
    await vi.advanceTimersByTimeAsync(200);
    push("prod-eu", using(AZURE, running(DEVICE_CODE)));
  });
  await settles();
  expect(named("Finish signing in in your browser.")).toBeTruthy();
});

test("a sign-in over rows that stay never says it without the time they are from", async () => {
  const { push, reaches, rereads } = await lined({
    auth: using(AZURE, running(DEVICE_CODE)),
    connection: lost(REFUSED),
    holds: "kept",
  });
  const says = "Not signed in. Nothing here is newer than 21:58.";
  expect(named(says)).toBeTruthy();
  act(() => {
    push("prod-eu", using(AZURE, ready()));
  });
  reaches({ tone: "ok", label: "Connected" });
  rereads("live");
  await wait(199);
  expect(named(says)).toBeTruthy();
  expect(screen.getByText("said above")).toBeTruthy();
  await wait(1);
  expect(line()).toBeNull();
  expect(screen.getByText("said here")).toBeTruthy();
});

const TRIED = "The cluster does not accept what aws gave.";

test.each([30, 300, 1_500])(
  "a try whose refusal goes for %i ms and comes back leaves the line, and says that nothing changed",
  async (gap) => {
    const { push, reaches } = await lined({
      auth: using(AWS, ready()),
      connection: lost(REFUSED),
    });
    const told = () => screen.getByRole("status").textContent;
    fireEvent.click(button("Try again"));
    act(() => {
      push("prod-eu", using(AWS, running()));
    });
    await wait(600);
    act(() => {
      push("prod-eu", using(AWS, ready()));
    });
    reaches({ tone: "warn", label: "Connecting", since: Date.now() });
    for (let at = 0; at < gap; at += 10) {
      await wait(10);
      expect(named(TRIED)).toBeTruthy();
      expect(button("Try again").getAttribute("aria-busy")).toBe("true");
      expect(told()).toBe("");
    }
    reaches(lost(REFUSED));
    await wait(0);
    expect(told()).toMatch(/no change\.$/);
    expect(button("Try again").getAttribute("aria-busy")).toBeNull();
  },
);

test("a line with nothing to say goes 2 s on where nothing was read since, and 200 ms after something was", async () => {
  const connection = lost(REFUSED);
  const { reaches } = await lined({ connection });
  const unread = { tone: "warn", label: "Connecting", since: 1 } as const;
  reaches(unread);
  await wait(1_999);
  expect(line()).not.toBeNull();
  await wait(1);
  expect(line()).toBeNull();

  reaches(connection);
  await settles();
  reaches(unread);
  await wait(1_000);
  reaches({ tone: "ok", label: "Connected" });
  await wait(199);
  expect(line()).not.toBeNull();
  await wait(1);
  expect(line()).toBeNull();
});

test("a view that hid and comes again is under the line at once", async () => {
  const { workbench } = await lined({ connection: lost(REFUSED) });
  cleanup();
  const under = (child: ReactNode) => (
    <ClusterLine uri={URI}>{child}</ClusterLine>
  );
  const view = render(under(<View holds="kept" />), {
    wrapper: inWorkbench(workbench),
  });
  await settles();
  view.rerender(under(null));
  await wait(10_000);
  view.rerender(under(<View holds="nothing" />));
  expect(line()).not.toBeNull();
});

test("rows from before today are said with their day", async () => {
  const { rereads } = await lined({
    connection: lost(REFUSED, { since: Date.now() - 86_400_000 }),
  });
  rereads("kept");
  await settles();
  expect(
    named("Not signed in. Nothing here is newer than 24 Dec, 21:58."),
  ).toBeTruthy();
});

test("the focus inside Details goes to the editor as the line goes", async () => {
  const { push, workbench } = await lined({
    auth: using(AZURE, running(DEVICE_CODE)),
  });
  const editor = vi.spyOn(workbench.editors, "returnFocus");
  button("Details").focus();
  fireEvent.click(button("Details"));
  await wait(0);
  expect(screen.getByRole("dialog").contains(document.activeElement)).toBe(
    true,
  );
  act(() => {
    push("prod-eu", using(AZURE, ready()));
  });
  await settles();
  await wait(0);
  expect(line()).toBeNull();
  expect(editor).toHaveBeenCalled();
});

test("a connection that goes on failing is said 5 s after it first did, however late the last rows came, and the next one waits anew", async () => {
  const { reaches } = await lined({ holds: "kept" });
  const lostAt = Date.now();
  for (let second = 0; second < 5; second += 1) {
    reaches(lost(UNREACHED, { lostAt }));
    await wait(second === 4 ? 999 : 1_000);
    expect(line()).toBeNull();
  }
  await wait(1);
  await settles();
  expect(line()).not.toBeNull();
  reaches(lost(UNREACHED, { lostAt }));
  await wait(1_000);
  expect(line()).not.toBeNull();

  reaches({ tone: "ok", label: "Connected" });
  await settles();
  expect(line()).toBeNull();
  reaches(lost(UNREACHED));
  await wait(4_900);
  expect(line()).toBeNull();
});

test("what is no refusal goes 200 ms after it ends, though nothing was read since", async () => {
  const since = Date.now();
  const unread = { tone: "warn", label: "Connecting", since } as const;
  const { push, reaches, rereads } = await lined({
    auth: untrusted(AWS),
    connection: unread,
  });
  const goes = async () => {
    expect(line()).not.toBeNull();
    await wait(199);
    expect(line()).not.toBeNull();
    await wait(1);
    expect(line()).toBeNull();
  };
  expect(named("Let aws sign you in?")).toBeTruthy();
  act(() => {
    push("prod-eu", using(AWS, running()));
  });
  await goes();

  act(() => {
    push("prod-eu", using(AZURE, running(DEVICE_CODE)));
  });
  await settles();
  act(() => {
    push("prod-eu", using(AZURE, ready()));
  });
  await goes();

  reaches(lost(REFUSED));
  rereads("kept");
  await settles();
  reaches(unread);
  rereads("live");
  await goes();
});
