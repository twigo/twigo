import { useState } from "react";
import { cleanup, render } from "@testing-library/react";
import { afterEach, expect, test } from "vitest";
import { createFake } from "@twigo/protocol/testing";
import { testWorkbench } from "./fake";
import { useScopeKeys } from "./react";
import { inWorkbench } from "./testing";

afterEach(cleanup);

function Scoped({ values }: { values: Record<string, boolean> }) {
  const [element, setElement] = useState<HTMLDivElement | null>(null);
  useScopeKeys(element, values);
  return <div ref={setElement} data-testid="root" />;
}

test("an element's scope holds the keys of the latest render, writes nothing for keys that stay, and lets go of one that goes and of all with the element", async () => {
  const workbench = await testWorkbench(createFake());
  const Wrapper = inWorkbench(workbench);
  const draw = (values: Record<string, boolean>) => (
    <Wrapper>
      <Scoped values={values} />
    </Wrapper>
  );
  const { rerender, getByTestId } = render(
    draw({ listFocus: true, pageFocus: true }),
  );
  const root = getByTestId("root");
  const read = (key: string) => workbench.keys.lookup(root)(key);
  expect([read("listFocus"), read("pageFocus")]).toEqual([true, true]);

  let emitted = 0;
  workbench.keys.changes.subscribe(() => {
    emitted++;
  });
  rerender(draw({ listFocus: true, pageFocus: true }));
  expect(emitted).toBe(0);

  rerender(draw({ listFocus: true }));
  expect([read("listFocus"), read("pageFocus")]).toEqual([true, undefined]);

  cleanup();
  expect(workbench.keys.lookup(root)("listFocus")).toBeUndefined();
});
