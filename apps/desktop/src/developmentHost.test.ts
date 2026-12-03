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

test("the page connects with the token its URL's fragment carries, and leaves the fragment where it is", () => {
  location.hash = "#token=abc123";

  expect(developmentBackend(() => undefined)).toBeDefined();

  expect(FakeSocket.all).toHaveLength(1);
  expect(FakeSocket.all[0]).toMatchObject({
    url: "ws://127.0.0.1:4000",
    protocols: ["twigo", "token.abc123"],
  });
  expect(location.hash).toBe("#token=abc123");
});

test("a page whose URL has no token makes no backend and opens no socket", () => {
  for (const hash of ["", "#", "#token=", "#secret"]) {
    location.hash = hash;
    expect(developmentBackend(() => undefined)).toBeUndefined();
  }
  expect(FakeSocket.all).toEqual([]);
});
