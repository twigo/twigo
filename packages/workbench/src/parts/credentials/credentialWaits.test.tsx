import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";
import type { ContextAuth, PluginStatus } from "@twigo/protocol";
import { wire, type FakeBackend } from "@twigo/protocol/testing";
import {
  AWS,
  AZURE,
  cancelled,
  credentialed,
  DEVICE_CODE,
  exited,
  OIDC,
  review,
  running,
  trusted,
  TSH,
  untrusted,
  using,
} from "../../credentials.fake";
import { testWorkbench, threeSpaces } from "../../fake";
import { inWorkbench } from "../../testing";
import { SideFoot } from "../SideFoot";
import { SignInBody } from "./SignIn";
import { ReviewDialog, TrustDialog } from "./TrustDialog";

afterEach(cleanup);

function scripted(overrides: Record<string, ContextAuth> = {}) {
  const fake = threeSpaces();
  const auths = { ...trusted(), ...overrides };
  const push = credentialed(fake, auths);
  return { fake, auths, push };
}

const DEVICE = { "prod-eu": using(AZURE, running(DEVICE_CODE)) };

async function show(fake: FakeBackend) {
  const workbench = await testWorkbench(fake);
  workbench.editors.register({
    kind: "home",
    title: () => "Home",
    permanent: (space) => `twigo://${space}/home`,
    component: () => null,
  });
  await act(() => workbench.credentials.start());
  render(
    <>
      <SideFoot />
      <TrustDialog />
    </>,
    { wrapper: inWorkbench(workbench) },
  );
  return workbench;
}

test("ready credentials show nothing", async () => {
  await show(scripted().fake);
  await act(() => new Promise((resolve) => setTimeout(resolve, 10)));
  expect(document.body.textContent).toBe("");
});

test("a run under way is said in the foot, whose words open the cluster's home", async () => {
  const workbench = await show(scripted(DEVICE).fake);
  const open = vi.spyOn(workbench.editors, "open");
  fireEvent.click(await screen.findByRole("button", { name: "Signing in…" }));
  expect(open).toHaveBeenCalledExactlyOnceWith("twigo://prod-eu/home");
});

test("the foot says nothing of the credentials while a line is on screen", async () => {
  const workbench = await show(scripted(DEVICE).fake);
  const words = () => screen.queryByRole("button", { name: "Signing in…" });
  expect(words()).not.toBeNull();
  let off: (() => void) | undefined;
  act(() => {
    off = workbench.spaceStatus.lineShown("Finish signing in.");
  });
  expect(words()).toBeNull();
  act(() => {
    off?.();
  });
  expect(words()).not.toBeNull();
});

test("the trust prompt shows the whole command before anything runs", async () => {
  await show(scripted({ "prod-eu": untrusted(AZURE) }).fake);
  expect(await screen.findByText("Run this command for prod-eu?")).toBeTruthy();
  expect(document.body.textContent).toContain(
    "--server-id 6dae42f8-4368-4678-94ff-3960e28e3630",
  );
  fireEvent.click(screen.getByRole("button", { name: "Not now" }));
  expect(screen.queryByText("Run this command for prod-eu?")).toBeNull();
  expect(screen.getByRole("button", { name: "Trust kubelogin?" })).toBeTruthy();
});

test("the trust prompt names the program a bare command runs", async () => {
  await show(scripted({ "prod-eu": untrusted(AWS) }).fake);
  expect(await screen.findByText("runs /opt/homebrew/bin/aws")).toBeTruthy();
});

const DENY_ALL = wire(
  "credentials.plugin-denied",
  '/home/kuberc: plugin "aws" not allowed: policy set to "DenyAll"',
);

const MISSING: ContextAuth = {
  state: "missing",
  command: "aws",
  error: wire("credentials.plugin-missing", "exec: executable aws not found"),
  installHint: "brew install awscli",
};

test.each<[string, ContextAuth, string]>([
  ["a command that is not found", MISSING, "aws not found"],
  [
    "a plugin kuberc denies",
    { state: "denied", command: "aws", error: DENY_ALL },
    "aws denied by kuberc",
  ],
  ["a plugin that failed", using(AWS, exited), "No credentials"],
])(
  "%s is said in the foot by name and asks no trust",
  async (_, auth, name) => {
    await show(scripted({ "prod-eu": auth }).fake);
    expect(await screen.findByRole("button", { name })).toBeTruthy();
    expect(screen.queryByText("Run this command for prod-eu?")).toBeNull();
  },
);

async function reviewing(plugins: boolean) {
  const fake = threeSpaces();
  credentialed(fake, { "prod-eu": untrusted(AZURE) });
  review(fake, plugins ? [{ plugin: AZURE, contexts: ["prod-eu"] }] : [], [
    {
      command: "aws",
      args: ["eks", "get-token"],
      contexts: ["dev"],
      error: DENY_ALL,
    },
  ]);
  fake.reply("exec_trust", null);
  fake.reply("context_sign_in", null);
  const workbench = await testWorkbench(fake);
  await act(() => workbench.credentials.start());
  render(<ReviewDialog />, { wrapper: inWorkbench(workbench) });
  return fake;
}

test("the review shows a plugin kuberc denies apart, with its reason and nothing to choose", async () => {
  const fake = await reviewing(true);
  expect(
    await screen.findByText(
      `Your kuberc does not let it run: ${DENY_ALL.message}`,
    ),
  ).toBeTruthy();
  expect(document.body.textContent).toContain("aws eks get-token");
  expect(screen.getAllByRole("checkbox")).toHaveLength(1);
  fireEvent.click(screen.getByRole("button", { name: "Trust all" }));
  await vi.waitFor(() => {
    expect(fake.requests("exec_trust")).toEqual([[AZURE.digest]]);
  });
});

test("a review of denied plugins alone has nothing to trust", async () => {
  const fake = await reviewing(false);
  await screen.findByText(
    `Your kuberc does not let it run: ${DENY_ALL.message}`,
  );
  expect(screen.queryByRole("checkbox")).toBeNull();
  expect(screen.queryByRole("button", { name: /Trust/ })).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Close" }));
  await vi.waitFor(() => {
    expect(fake.requests("exec_trust")).toEqual([[]]);
  });
  expect(
    screen.queryByText(`Your kuberc does not let it run: ${DENY_ALL.message}`),
  ).toBeNull();
});

test("a plugin that waits is named by its command's name, not its path", async () => {
  const auths = {
    "prod-eu": untrusted(AZURE),
    staging: untrusted(OIDC),
    dev: untrusted(AWS),
    qa: untrusted(TSH),
  };
  const fake = threeSpaces();
  credentialed(fake, auths);
  review(fake, [
    { plugin: AZURE, contexts: ["prod-eu"] },
    { plugin: OIDC, contexts: ["staging"] },
    { plugin: AWS, contexts: ["dev"] },
    { plugin: TSH, contexts: ["qa"] },
  ]);
  fake.reply("exec_trust", null);
  const workbench = await show(fake);
  await act(() => workbench.credentials.answerReview([]));
  await act(() => workbench.spaces.open("qa"));
  fireEvent.click(await screen.findByRole("button", { name: "Not now" }));
  expect(
    await screen.findByRole("button", { name: "Trust tsh?" }),
  ).toBeTruthy();
});

async function details(
  status: Extract<PluginStatus, { state: "running" | "failed" }>,
  plugin = AZURE,
) {
  const { fake } = scripted();
  fake.reply("url_open", null);
  const workbench = await testWorkbench(fake);
  const view = render(<SignInBody plugin={plugin} status={status} />, {
    wrapper: inWorkbench(workbench),
  });
  return { fake, workbench, view };
}

const RUN = running(DEVICE_CODE) as Extract<PluginStatus, { state: "running" }>;

test("Details shows the whole command, and its link opens through Rust and is no anchor the webview could follow", async () => {
  const { fake } = await details(RUN);
  expect(document.body.textContent).toContain(
    "--server-id 6dae42f8-4368-4678-94ff-3960e28e3630",
  );
  const link = screen.getByRole("button", {
    name: "https://microsoft.com/devicelogin",
  });
  expect(document.querySelector("a[href]")).toBeNull();
  fireEvent.click(link);
  expect(fake.requests("url_open")).toEqual([
    "https://microsoft.com/devicelogin",
  ]);
});

test("the elapsed time counts from the run's start", async () => {
  await details({
    ...RUN,
    since: new Date(Date.now() - 65_000).toISOString(),
  });
  expect(await screen.findByText("1:05")).toBeTruthy();
});

test("the output opens when the run fails after it printed", async () => {
  const { view } = await details(RUN);
  expect(screen.getByRole("button", { name: "Show output" })).toBeTruthy();
  view.rerender(
    <SignInBody
      plugin={AZURE}
      status={
        cancelled(AZURE, DEVICE_CODE) as Extract<
          PluginStatus,
          { state: "failed" }
        >
      }
    />,
  );
  expect(screen.getByRole("button", { name: "Hide output" })).toBeTruthy();
});

test("Details of a failed run say why it failed and its install hint", async () => {
  await details(
    {
      ...(exited as Extract<PluginStatus, { state: "failed" }>),
      installHint: "brew install awscli",
    },
    AWS,
  );
  expect(
    screen.getByText("exec: executable aws failed with exit code 255"),
  ).toBeTruthy();
  expect(screen.getByText("brew install awscli")).toBeTruthy();
});

test("a copy the clipboard refuses is reported", async () => {
  const writeText = vi.fn(() => Promise.reject(new Error("denied")));
  Object.defineProperty(navigator, "clipboard", {
    configurable: true,
    value: { writeText },
  });
  const { workbench } = await details(RUN);
  const report = vi.spyOn(workbench, "report");
  fireEvent.click(screen.getByRole("button", { name: "Copy link" }));
  await vi.waitFor(() => {
    expect(report).toHaveBeenCalledWith(new Error("denied"));
  });
  expect(writeText).toHaveBeenCalledWith("https://microsoft.com/devicelogin");
});
