import { expect, test, vi } from "vitest";
import type { Backend, IpcError } from "@twigo/protocol";
import { Problems } from "./service";

const problem = (code: IpcError["code"]): IpcError =>
  ({ code, kind: "internal", message: code }) as unknown as IpcError;

test("a problem is announced when its code is new to the list, and cleared when the list drops it", async () => {
  let send: (next: IpcError[]) => void = () => undefined;
  const backend = {
    invoke: vi.fn(),
    subscribe: vi.fn((_command: string, _request: unknown, on: typeof send) => {
      send = on;
      return Promise.resolve([problem("audit.off")]);
    }),
  } as unknown as Backend;
  const announce = vi.fn();
  const cleared = vi.fn();
  const problems = new Problems(backend, announce, cleared);
  await problems.watch();
  expect(announce.mock.calls).toEqual([[problem("audit.off")]]);

  send([problem("audit.off"), problem("state.set-aside")]);
  expect(announce).toHaveBeenCalledTimes(2);
  expect(announce).toHaveBeenLastCalledWith(problem("state.set-aside"));

  send([problem("state.set-aside")]);
  expect(cleared.mock.calls).toEqual([["audit.off"]]);
  expect(problems.list.map(({ code }) => code)).toEqual(["state.set-aside"]);
});

test("a change that arrives before the answer is the newer list", async () => {
  const backend = {
    invoke: vi.fn(),
    subscribe: vi.fn(
      (_command: string, _request: unknown, on: (next: unknown) => void) => {
        on([problem("audit.off")]);
        return Promise.resolve([problem("state.set-aside")]);
      },
    ),
  } as unknown as Backend;
  const problems = new Problems(
    backend,
    () => undefined,
    () => undefined,
  );
  await problems.watch();
  expect(problems.list.map(({ code }) => code)).toEqual(["audit.off"]);
});

test("the webview's own list sits beside Rust's, its code announced as it comes and cleared as it goes", async () => {
  let send: (next: IpcError[]) => void = () => undefined;
  const backend = {
    invoke: vi.fn(),
    subscribe: vi.fn((_command: string, _request: unknown, on: typeof send) => {
      send = on;
      return Promise.resolve([problem("audit.off")]);
    }),
  } as unknown as Backend;
  const announce = vi.fn();
  const cleared = vi.fn();
  const problems = new Problems(backend, announce, cleared);
  await problems.watch();

  problems.setLocal([problem("keybindings.invalid")]);
  expect(announce.mock.calls).toEqual([
    [problem("audit.off")],
    [problem("keybindings.invalid")],
  ]);
  expect(problems.list.map(({ code }) => code)).toEqual([
    "audit.off",
    "keybindings.invalid",
  ]);

  send([]);
  expect(cleared.mock.calls).toEqual([["audit.off"]]);

  problems.setLocal([]);
  expect(cleared.mock.calls).toEqual([["audit.off"], ["keybindings.invalid"]]);
  expect(problems.list).toEqual([]);
});
