import { IpcError, type Backend } from "@twigo/protocol";
import type { SocketClose } from "@twigo/protocol/socket";
import { beforeEach, expect, test, vi } from "vitest";

const developmentBackend = vi.hoisted(() => vi.fn());
const createWorkbench = vi.hoisted(() => vi.fn());
vi.mock("./developmentHost", () => ({ developmentBackend }));
vi.mock("@twigo/kube", () => ({ registerKube: vi.fn() }));
vi.mock("./zoom", () => ({ installZoom: vi.fn() }));
vi.mock("@twigo/workbench", async (original) => ({
  ...(await original<typeof import("@twigo/workbench")>()),
  createWorkbench,
  WorkbenchView: () => <p>the workbench</p>,
}));

const backend = {
  invoke: () => Promise.resolve(undefined),
  subscribe: () => Promise.resolve(undefined),
} as unknown as Backend;

let close: (closed: SocketClose) => void;

beforeEach(() => {
  vi.resetModules();
  document.body.innerHTML = '<div id="root"></div>';
  vi.stubEnv("MODE", "browser");
  vi.stubGlobal("matchMedia", () => ({
    matches: false,
    addEventListener: () => undefined,
  }));
  createWorkbench.mockReset();
  developmentBackend.mockReset();
  developmentBackend.mockImplementation(
    (onClose: (closed: SocketClose) => void) => {
      close = onClose;
      return backend;
    },
  );
});

const shown = () => document.getElementById("root")?.textContent ?? "";

const showing = (text: string) =>
  vi.waitFor(() => {
    expect(shown()).toContain(text);
  });

test("a page opened without a token says so and how to get the URL, and does not connect", async () => {
  developmentBackend.mockReturnValue(undefined);

  await import("./main");

  await showing("Twigo could not start");
  expect(shown()).toContain("without the development host's token");
  expect(shown()).toContain("pnpm --filter @twigo/desktop browser");
});

test("a host that closed a page on purpose gives its reason and says to reload the page", async () => {
  createWorkbench.mockResolvedValue({ platform: "linux" });
  await import("./main");
  await showing("the workbench");

  close({ code: 1008, reason: "the page fell behind", opened: true });

  await showing("the page fell behind");
  expect(shown()).toContain("Reload the page");
  expect(shown()).not.toContain("Start it again");
});

test("a host that went away says to start the command again and open the URL it prints", async () => {
  createWorkbench.mockResolvedValue({ platform: "linux" });
  await import("./main");
  await showing("the workbench");

  close({ code: 1006, reason: "", opened: true });

  await showing("Start it again with");
  expect(shown()).toContain("pnpm --filter @twigo/desktop browser");
  expect(shown()).toContain("open the URL it prints");
  expect(shown()).not.toContain("Reload the page");
});

test("a host that refused the page's token says so and to open the URL the command prints, and its failed calls do not replace that", async () => {
  let fail: (error: IpcError) => void = () => undefined;
  createWorkbench.mockReturnValue(
    new Promise((_, reject: (error: IpcError) => void) => {
      fail = reject;
    }),
  );
  const loaded = import("./main");
  await vi.waitFor(() => {
    expect(createWorkbench).toHaveBeenCalled();
  });

  close({ code: 1006, reason: "", opened: false });
  await showing("The development host refused this page");
  fail(new IpcError("internal.ipc", "The development host is not reachable."));
  await loaded;
  await new Promise((resolve) => setTimeout(resolve, 50));

  expect(shown()).toContain("The development host refused this page");
  expect(shown()).toContain("Open the URL the command prints");
  expect(shown()).not.toContain("not reachable");
  expect(shown()).not.toContain("Reload the page");
});

test("a close while the page starts keeps its screen and does not give way to the failure of the calls it cancelled", async () => {
  let fail: (error: IpcError) => void = () => undefined;
  createWorkbench.mockReturnValue(
    new Promise((_, reject: (error: IpcError) => void) => {
      fail = reject;
    }),
  );
  const loaded = import("./main");
  await vi.waitFor(() => {
    expect(createWorkbench).toHaveBeenCalled();
  });

  close({
    code: 1008,
    reason: "a message is larger than 4 MiB",
    opened: true,
  });
  await showing("a message is larger than 4 MiB");
  fail(new IpcError("window.gone", "The development host closed."));
  await loaded;
  await new Promise((resolve) => setTimeout(resolve, 50));

  expect(shown()).toContain("a message is larger than 4 MiB");
  expect(shown()).toContain("Reload the page");
});
