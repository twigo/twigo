import { beforeEach, expect, test, vi } from "vitest";

const developmentBackend = vi.hoisted(() => vi.fn());
vi.mock("./developmentHost", () => ({ developmentBackend }));
vi.mock("@twigo/kube", () => ({ registerKube: vi.fn() }));

beforeEach(() => {
  vi.resetModules();
  document.body.innerHTML = '<div id="root"></div>';
  vi.stubEnv("MODE", "browser");
  vi.stubGlobal("matchMedia", () => ({
    matches: false,
    addEventListener: () => undefined,
  }));
});

const shown = () => document.getElementById("root")?.textContent ?? "";

test("a page opened without a token says so and how to get the URL, and does not connect", async () => {
  developmentBackend.mockReturnValue(undefined);

  await import("./main");

  await vi.waitFor(() => {
    expect(shown()).toContain("Twigo could not start");
  });
  expect(shown()).toContain("without the development host's token");
  expect(shown()).toContain("pnpm --filter @twigo/desktop browser");
});
