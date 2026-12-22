import { Bot } from "lucide-react";
import { expect, test } from "vitest";
import { Changes } from "../changes";
import { Waits, type Wait } from "./service";

const wait = (id: string, over: Partial<Wait> = {}): Wait => ({
  id,
  icon: Bot,
  text: id,
  ...over,
});

const ACTION = { label: "Show", run: () => undefined };

function source(waits: Waits, order: number, ...first: Wait[]) {
  const changes = new Changes();
  let now: readonly Wait[] = first;
  waits.register({ order, changes: [changes], waits: () => now });
  return (...next: Wait[]) => {
    now = next;
    changes.emit();
  };
}

const ids = (waits: Waits) => waits.list.map(({ id }) => id);

const unexpected = (error: unknown) => {
  throw error;
};

test("what waits comes by the order of its sources, whichever registered first", () => {
  const waits = new Waits(unexpected);
  source(waits, 600, wait("deletion"));
  const asks = source(waits, 300);
  source(waits, 100, wait("sign-in"));
  expect(ids(waits)).toEqual(["sign-in", "deletion"]);
  asks(wait("ask"), wait("another"));
  expect(ids(waits)).toEqual(["sign-in", "ask", "another", "deletion"]);
});

test("a source that throws is reported and says nothing until it changes, and the others go on", () => {
  const errors: unknown[] = [];
  const waits = new Waits((error) => errors.push(error));
  source(waits, 100, wait("sign-in"));
  const changes = new Changes();
  const broken = new Error("asks broke");
  let throws = false;
  waits.register({
    order: 300,
    changes: [changes],
    waits: () => {
      if (throws) throw broken;
      return [wait("ask")];
    },
  });
  expect(ids(waits)).toEqual(["sign-in", "ask"]);
  throws = true;
  changes.emit();
  expect(ids(waits)).toEqual(["sign-in"]);
  expect(errors).toEqual([broken]);
  throws = false;
  changes.emit();
  expect(ids(waits)).toEqual(["sign-in", "ask"]);
});

test.each<[string, Wait[], boolean]>([
  ["nothing waits any more", [], false],
  ["what is left has only words", [wait("a")], false],
  ["one act is all there is to do", [wait("a", { action: ACTION })], false],
  ["two things wait", [wait("a"), wait("b")], true],
  ["what waits has more to read", [wait("a", { content: "why" })], true],
  [
    "the act ends what waits",
    [wait("a", { action: { ...ACTION, ends: true } })],
    true,
  ],
])(
  "once %s the open menu stays open only where there is something to open it for",
  (_, left, open) => {
    const waits = new Waits(unexpected);
    const now = source(waits, 1, wait("x"), wait("y"));
    waits.show(true);
    const seen: boolean[] = [];
    waits.changes.subscribe(() => seen.push(waits.open));
    now(...left);
    expect(waits.open).toBe(open);
    expect(seen).toEqual([open]);
  },
);
