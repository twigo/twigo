import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";
import type { ContextAuth } from "@twigo/protocol";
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
import { WaitsButton } from "../WaitsButton";
import { SignInBody } from "./SignIn";
import { SignInPanel } from "./SignInPanel";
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
  await act(() => workbench.credentials.start());
  render(
    <>
      <WaitsButton folded={false} />
      <SignInPanel />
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

test("the panel shows the device code and the link to enter it at", async () => {
  await show(scripted(DEVICE).fake);
  expect(await screen.findByText("F3JQ7K9PL")).toBeTruthy();
  expect(screen.getByText("https://microsoft.com/devicelogin")).toBeTruthy();
  expect(screen.getByText("Sign in to prod-eu")).toBeTruthy();
  expect(screen.getByRole("button", { name: "Signing in…" })).toBeTruthy();
});

test("a failed plugin names its fix and tries again", async () => {
  const { fake, push } = scripted({ "prod-eu": using(AWS, exited) });
  fake.reply("context_sign_in", (context) => {
    push(context, using(AWS, running()));
    return null;
  });
  await show(fake);
  fireEvent.click(
    await screen.findByRole("button", { name: "No credentials" }),
  );
  expect(
    screen.getByText("exec: executable aws failed with exit code 255"),
  ).toBeTruthy();
  expect(screen.getByText("aws sso login --profile dev-admin")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Try again" }));
  expect(
    await screen.findByRole("button", { name: "Running aws…" }),
  ).toBeTruthy();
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

test("a command that is not found says so with its install hint and asks no trust", async () => {
  await show(
    scripted({
      "prod-eu": {
        state: "missing",
        command: "aws",
        error: wire(
          "credentials.plugin-missing",
          "exec: executable aws not found",
        ),
        installHint: "brew install awscli",
      },
    }).fake,
  );
  fireEvent.click(await screen.findByRole("button", { name: "aws not found" }));
  expect(screen.getByRole("dialog", { name: "Waiting" }).textContent).toContain(
    "brew install awscli",
  );
  expect(screen.queryByText("Run this command for prod-eu?")).toBeNull();
});

const DENY_ALL = wire(
  "credentials.plugin-denied",
  '/home/kuberc: plugin "aws" not allowed: policy set to "DenyAll"',
);

test("a plugin kuberc denies says why and asks no trust", async () => {
  await show(
    scripted({
      "prod-eu": { state: "denied", command: "aws", error: DENY_ALL },
    }).fake,
  );
  fireEvent.click(
    await screen.findByRole("button", { name: "aws denied by kuberc" }),
  );
  expect(screen.getByRole("dialog", { name: "Waiting" }).textContent).toContain(
    DENY_ALL.message,
  );
  expect(screen.queryByText("Run this command for prod-eu?")).toBeNull();
});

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

test("the link opens through Rust and is no anchor the webview could follow", async () => {
  const { fake } = scripted(DEVICE);
  fake.reply("url_open", null);
  await show(fake);
  const link = await screen.findByRole("button", {
    name: "https://microsoft.com/devicelogin",
  });
  expect(document.querySelector("a[href]")).toBeNull();
  fireEvent.click(link);
  expect(fake.requests("url_open")).toEqual([
    "https://microsoft.com/devicelogin",
  ]);
});

test("Escape and clicks go to the app and leave the panel, and the focus, where they were", async () => {
  await show(scripted(DEVICE).fake);
  expect(await screen.findByText("F3JQ7K9PL")).toBeTruthy();
  const field = document.createElement("input");
  document.body.append(field);
  fireEvent.pointerDown(field);
  fireEvent.mouseDown(field);
  fireEvent.click(field);
  field.focus();
  expect(screen.getByText("F3JQ7K9PL")).toBeTruthy();
  const escape = new KeyboardEvent("keydown", {
    key: "Escape",
    bubbles: true,
    cancelable: true,
  });
  field.dispatchEvent(escape);
  expect(escape.defaultPrevented).toBe(false);
  expect(screen.getByText("F3JQ7K9PL")).toBeTruthy();
  expect(document.activeElement).toBe(field);
  fireEvent.click(screen.getByRole("button", { name: "Hide" }));
  expect(screen.queryByText("F3JQ7K9PL")).toBeNull();
  expect(document.activeElement).toBe(field);
  field.remove();
});

test("the focus the panel holds goes to the editor as it closes", async () => {
  const workbench = await show(scripted(DEVICE).fake);
  const hide = await screen.findByRole("button", { name: "Hide" });
  const panel = screen.getByRole("region", { name: "Sign in" });
  const release = vi.spyOn(workbench.editors, "releaseFocus");
  hide.focus();
  fireEvent.click(hide);
  expect(release).toHaveBeenCalledExactlyOnceWith(panel);
});

test("the elapsed time counts from the run's start", async () => {
  const workbench = await show(scripted(DEVICE).fake);
  await screen.findByText("F3JQ7K9PL");
  const { auth } = workbench.credentials;
  if (auth.state !== "plugin" || auth.status.state !== "running") {
    throw new Error("a run under way");
  }
  cleanup();
  render(
    <SignInBody
      plugin={auth.plugin}
      context="prod-eu"
      status={{
        ...auth.status,
        since: new Date(Date.now() - 65_000).toISOString(),
      }}
    />,
    { wrapper: inWorkbench(workbench) },
  );
  expect(await screen.findByText("1:05")).toBeTruthy();
});

test("the output opens when the run fails after it printed", async () => {
  const { fake, push } = scripted(DEVICE);
  fake.reply("context_sign_in_cancel", (context) => {
    push(context, using(AZURE, cancelled(AZURE, DEVICE_CODE)));
    return null;
  });
  const workbench = await show(fake);
  expect(
    await screen.findByRole("button", { name: "Show output" }),
  ).toBeTruthy();
  await act(() => workbench.credentials.cancel());
  expect(
    await screen.findByRole("button", { name: "Hide output" }),
  ).toBeTruthy();
});

test("the title bar names a plugin by its command's name, not its path", async () => {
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

test("a copy the clipboard refuses is reported", async () => {
  const writeText = vi.fn(() => Promise.reject(new Error("denied")));
  Object.defineProperty(navigator, "clipboard", {
    configurable: true,
    value: { writeText },
  });
  const workbench = await show(scripted(DEVICE).fake);
  const report = vi.spyOn(workbench, "report");
  fireEvent.click(await screen.findByRole("button", { name: "Copy code" }));
  await vi.waitFor(() => {
    expect(report).toHaveBeenCalledWith(new Error("denied"));
  });
  expect(writeText).toHaveBeenCalledWith("F3JQ7K9PL");
});

test("a click on what the title bar says of a sign-in hides its panel and shows it, and the words say whether it shows", async () => {
  await show(scripted(DEVICE).fake);
  const panel = () => screen.queryByRole("region", { name: "Sign in" });
  const words = await screen.findByRole("button", { name: "Signing in…" });
  const state = () => [words.getAttribute("aria-expanded"), panel() !== null];
  expect(state()).toEqual(["true", true]);
  fireEvent.click(words);
  expect(state()).toEqual(["false", false]);
  fireEvent.click(words);
  expect(state()).toEqual(["true", true]);
});
