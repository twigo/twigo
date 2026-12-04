import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { developmentBackend } from "./developmentHost";

class FakeSocket {
  static all: FakeSocket[] = [];

  constructor(
    readonly url: string,
    readonly protocols: string[],
  ) {
    FakeSocket.all.push(this);
  }
}

beforeEach(() => {
  FakeSocket.all = [];
  vi.stubGlobal("WebSocket", FakeSocket);
});

afterEach(() => {
  vi.unstubAllGlobals();
  location.hash = "";
});

const TOKEN =
  "0123456789abcdef0123456789abcdef0123456789abcdef0123456789ABCDEF";

test("the page connects with the token its URL's fragment carries, and leaves the fragment where it is", () => {
  location.hash = `#token=${TOKEN}`;

  expect(developmentBackend(() => undefined)).toBeDefined();

  expect(FakeSocket.all).toHaveLength(1);
  expect(FakeSocket.all[0]).toMatchObject({
    url: "ws://127.0.0.1:4000",
    protocols: ["twigo", `token.${TOKEN}`],
  });
  expect(location.hash).toBe(`#token=${TOKEN}`);
});

test("a page whose URL has no token, or one that is not 64 hex characters, makes no backend and opens no socket", () => {
  const short = TOKEN.slice(1);
  for (const hash of [
    "",
    "#",
    "#token=",
    "#secret",
    `#token=${short}`,
    `#token=${TOKEN}0`,
    `#token=${short}g`,
    `#token=${short}+`,
    `#token=${short}%20`,
    `#token=${short},`,
  ]) {
    location.hash = hash;
    expect(developmentBackend(() => undefined)).toBeUndefined();
  }
  expect(FakeSocket.all).toEqual([]);
});
