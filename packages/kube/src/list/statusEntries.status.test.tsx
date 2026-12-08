import { act, cleanup, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { createFake, listBatch, wire } from "@twigo/protocol/testing";
import { openList } from "../../test/fake";
import { settle } from "../../test/workbench";
import { withScreenSize } from "@twigo/ui/testing";
import { statusWord } from "./errorWords";

withScreenSize();

beforeEach(() => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

const entry = (text: string) =>
  within(screen.getByRole("contentinfo")).getByText(text).closest("[title]");

test("the status bar says an error by its code's family", () => {
  expect(
    [
      { code: "connect.refused" },
      { code: "connect.certificate" },
      { code: "kubeconfig.unparsable" },
      { code: "context.missing-user" },
      { code: "credentials.plugin-failed" },
      { code: "credentials.plugin-denied" },
      { code: "answer.undecodable" },
      { code: "server.other" },
      {
        code: "server.invalid",
        server: { reason: "BadRequest", causes: [] },
      },
    ].map((error) => statusWord(error as Parameters<typeof statusWord>[0])),
  ).toEqual([
    "Unreachable",
    "Unreachable",
    "Kubeconfig error",
    "Kubeconfig error",
    "Sign-in failed",
    "Denied by kuberc",
    "Error",
    "Server error",
    "BadRequest",
  ]);
});

test("an error list's cluster entry reads the server's reason, and its tooltip carries the message and the code", async () => {
  const fake = createFake();
  fake.reply("cluster_version", { gitVersion: "v1.33.4" });
  await openList(fake);
  act(() => {
    fake.stream("list_subscribe").push(
      listBatch({
        status: {
          state: "error",
          error: wire(
            "server.invalid",
            "field label not supported: spec.containers",
            { reason: "BadRequest", causes: [] },
          ),
        },
      }),
    );
  });
  await settle(2);
  expect(entry("BadRequest")?.getAttribute("title")).toBe(
    [
      "BadRequest · Kubernetes v1.33.4",
      "field label not supported: spec.containers",
      "server.invalid",
    ].join("\n"),
  );
});
