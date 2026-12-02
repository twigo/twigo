import { expect, test, vi } from "vitest";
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
    expect(options?.headers).toStrictEqual({ "twigo-page": "7" });
  }
});

test("a page whose window shows another answers every command with why", async () => {
  tauri.invoke.mockReset();
  tauri.invoke.mockRejectedValue({
    kind: "unavailable",
    code: "window.gone",
    message: "the window main shows no page",
  });
  const backend = createTauriBackend();
  await expect(backend.invoke("spaces_list", null)).rejects.toMatchObject({
    code: "window.gone",
  });
  expect(tauri.invoke).toHaveBeenCalledTimes(1);
});
