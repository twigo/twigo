import { expect, test, vi } from "vitest";
import { PAGE_HEADER } from "./generated";
import { createTauriBackend } from "./tauri";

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

test("the page's id is asked once, before any other command, and every command names it in a plain header", async () => {
  tauri.invoke.mockImplementation((command) =>
    Promise.resolve(command === "page_id" ? 7 : null),
  );
  const backend = createTauriBackend();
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
  for (const [, , options] of calls.slice(1)) {
    expect(options?.headers).toStrictEqual({ [PAGE_HEADER]: "7" });
  }
});

test("a page_id that failed answers its command with why, and the next command asks again", async () => {
  tauri.invoke.mockReset();
  tauri.invoke.mockRejectedValueOnce({
    kind: "unavailable",
    code: "window.gone",
    message: "the window main shows no page",
  });
  tauri.invoke.mockImplementation((command) =>
    Promise.resolve(command === "page_id" ? 7 : null),
  );
  const backend = createTauriBackend();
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
  expect(calls[2]?.[2]?.headers).toStrictEqual({ [PAGE_HEADER]: "7" });
});
