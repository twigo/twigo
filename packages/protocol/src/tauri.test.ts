import { beforeEach, expect, test, vi } from "vitest";
import { PAGE_HEADER, SEND_HEADER } from "./generated";

const tauri = vi.hoisted(() => ({
  invoke:
    vi.fn<
      (
        command: string,
        args?: unknown,
        options?: { headers?: unknown },
      ) => Promise<unknown>
    >(),
}));

vi.mock("@tauri-apps/api/core", () => ({
  Channel: vi.fn(),
  invoke: tauri.invoke,
}));

async function newDocument() {
  vi.resetModules();
  const { createTauriBackend } = await import("./tauri");
  return createTauriBackend();
}

beforeEach(() => {
  tauri.invoke.mockReset();
  tauri.invoke.mockImplementation((command) =>
    Promise.resolve(command === "page_id" ? 7 : null),
  );
});

test("the page's id is asked once, before any other command, and every command names it in a plain header", async () => {
  const backend = await newDocument();
  await Promise.all([
    backend.invoke("spaces_list", null),
    backend.subscribe("contexts_watch", null, () => undefined),
  ]);
  await backend.invoke("state_load", null);

  const calls = tauri.invoke.mock.calls;
  expect(calls.map(([command]) => command)).toEqual([
    "page_id",
    "spaces_list",
    "contexts_watch",
    "state_load",
  ]);
  expect(calls[0]?.[2]).toBeUndefined();
  for (const [, , options] of calls.slice(1)) {
    expect(options?.headers).toMatchObject({ [PAGE_HEADER]: "7" });
  }
});

test("each command of a document names the next number, and a reload's new document starts again from 1", async () => {
  const before = await newDocument();
  await Promise.all([
    before.invoke("spaces_list", null),
    before.subscribe("contexts_watch", null, () => undefined),
  ]);
  await before.invoke("state_load", null);
  const reloaded = await newDocument();
  await reloaded.invoke("state_load", null);

  expect(
    tauri.invoke.mock.calls
      .filter(([command]) => command !== "page_id")
      .map(([command, , options]) => [command, options?.headers]),
  ).toStrictEqual([
    ["spaces_list", { [PAGE_HEADER]: "7", [SEND_HEADER]: "1" }],
    ["contexts_watch", { [PAGE_HEADER]: "7", [SEND_HEADER]: "2" }],
    ["state_load", { [PAGE_HEADER]: "7", [SEND_HEADER]: "3" }],
    ["state_load", { [PAGE_HEADER]: "7", [SEND_HEADER]: "1" }],
  ]);
});

test("a page_id that failed answers its command with why, and the next command asks again", async () => {
  tauri.invoke.mockRejectedValueOnce({
    kind: "unavailable",
    code: "window.gone",
    message: "the window main shows no page",
  });
  const backend = await newDocument();
  await expect(backend.invoke("spaces_list", null)).rejects.toMatchObject({
    code: "window.gone",
  });
  await backend.invoke("state_load", null);

  const calls = tauri.invoke.mock.calls;
  expect(calls.map(([command]) => command)).toEqual([
    "page_id",
    "page_id",
    "state_load",
  ]);
  expect(calls[2]?.[2]?.headers).toStrictEqual({
    [PAGE_HEADER]: "7",
    [SEND_HEADER]: "1",
  });
});
