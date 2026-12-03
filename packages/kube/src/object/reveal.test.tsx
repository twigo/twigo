import { act, cleanup, fireEvent, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { ACCESS, context, createFake, plan } from "@twigo/protocol/testing";
import { withScreenSize } from "@twigo/ui/testing";
import { serving } from "../../test/cluster";
import { mountKube } from "../../test/fake";
import { settle } from "../../test/workbench";
import { objectUri } from "../uri";

withScreenSize(1400);

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  cleanup();
  vi.clearAllTimers();
  vi.useRealTimers();
});

test("a Reveal in guarded asks first, and its value is never stored and leaves with Hide", async () => {
  const fake = serving(createFake());
  fake.contexts(context("staging", { access: ACCESS.staging }));
  fake.action(
    plan({
      context: { name: "staging", environment: "staging", mode: "guarded" },
      friction: { kind: "confirm" },
      question:
        "Reveal password of secret credentials in overview from staging?",
      confirm: "Reveal value",
      destructive: false,
    }),
    [{ state: "revealed", value: "test-password", binary: false }],
  );
  const workbench = await mountKube(fake);
  act(() => {
    workbench.spaces.select("staging");
  });
  await settle(2);
  act(() => {
    workbench.editors.open(
      objectUri({
        space: "staging",
        gvr: { group: "", version: "v1", resource: "secrets" },
        namespace: "overview",
        name: "credentials",
      }),
    );
  });
  await settle();
  expect(document.body.textContent).not.toContain("test-password");

  fireEvent.click(screen.getByRole("button", { name: "Reveal password" }));
  await settle(2);
  const dialog = screen.getByRole("dialog");
  expect(dialog.textContent).toContain(
    "Reveal password of secret credentials in overview from staging?",
  );
  expect(document.body.textContent).not.toContain("test-password");
  fireEvent.click(screen.getByRole("button", { name: "Reveal value" }));
  await settle(2);
  expect(document.body.textContent).toContain("test-password");

  fireEvent.click(screen.getByRole("button", { name: "Hide password" }));
  await settle(4);
  expect(document.body.textContent).not.toContain("test-password");
  const stored = fake.requests("state_set").flat();
  expect(stored.length).toBeGreaterThan(0);
  expect(JSON.stringify(stored)).not.toContain("test-password");
});
