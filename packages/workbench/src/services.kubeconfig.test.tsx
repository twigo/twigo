import { act } from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";
import { createFake, type FakeBackend } from "@twigo/protocol/testing";
import type { CatalogFailure } from "@twigo/protocol";
import { notify } from "@twigo/ui";
import { BROKEN_FILE, LOCKED_FILE, testWorkbench } from "./fake";

afterEach(() => {
  vi.restoreAllMocks();
});

function failing(...failures: CatalogFailure[]): FakeBackend {
  const fake = createFake();
  fake.reply("contexts_watch", { contexts: [], failures });
  return fake;
}

test("each kubeconfig file that fails raises one warning, led by its name, with its code", async () => {
  const warning = vi.spyOn(notify, "warning");
  await testWorkbench(failing(BROKEN_FILE, LOCKED_FILE));
  await act(() => Promise.resolve());
  expect(warning).toHaveBeenCalledTimes(2);
  const [node, options] = warning.mock.calls[0] ?? [];
  expect(options?.key).toBe("kubeconfig:~/.kube/broken.yaml");
  expect(node).toMatchObject({
    props: {
      lead: "~/.kube/broken.yaml: ",
      error: { code: "kubeconfig.unparsable" },
    },
  });
});

test("a start with no file that fails raises none", async () => {
  const warning = vi.spyOn(notify, "warning");
  await testWorkbench();
  expect(warning).not.toHaveBeenCalled();
});

test("a file that reads well again takes its warning away, and the one still failing keeps its own", async () => {
  const fake = failing(BROKEN_FILE, LOCKED_FILE);
  const dismiss = vi.spyOn(notify, "dismiss");
  await testWorkbench(fake);
  await act(() => Promise.resolve());

  act(() => {
    fake
      .stream("contexts_watch")
      .push({ contexts: [], failures: [LOCKED_FILE] });
  });
  expect(dismiss.mock.calls).toEqual([[`kubeconfig:${BROKEN_FILE.source}`]]);
});
