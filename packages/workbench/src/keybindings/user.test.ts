import { act } from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";
import type { KeybindingsFile, TextRange, UserRule } from "@twigo/protocol";
import { createFake } from "@twigo/protocol/testing";
import { notify } from "@twigo/ui";
import { testWorkbench } from "../fake";

afterEach(() => {
  vi.restoreAllMocks();
});

const span = (start: number, end: number): TextRange => ({ start, end });

function rule(
  command: string,
  key: string | null,
  rest: { when?: string; args?: unknown } = {},
): UserRule {
  return {
    span: span(0, 50),
    key: key === null ? null : { value: key, span: span(2, 10) },
    command: { value: command, span: span(12, 30) },
    when:
      rest.when === undefined ? null : { value: rest.when, span: span(32, 45) },
    args: rest.args ?? null,
  };
}

function file(
  version: string,
  rules: readonly UserRule[],
  problems: KeybindingsFile["problems"] = [],
  leftOut = 0,
): KeybindingsFile {
  return { version, rules: [...rules], problems: [...problems], leftOut };
}

const UNREADABLE: KeybindingsFile["problems"] = [
  {
    span: span(4, 5),
    code: "keybindings.unreadable",
    message: "keybindings.json does not parse here.",
  },
];

async function setup() {
  const fake = createFake();
  const workbench = await testWorkbench(fake);
  workbench.commands.register({
    id: "test.run",
    title: "Run",
    category: "Test",
    run: () => undefined,
  });
  const send = (next: KeybindingsFile) => {
    act(() => {
      fake.stream("keybindings_watch").push(next);
    });
  };
  return { fake, workbench, send };
}

test("a rule of the file binds at the user's weight, with its args, and a removal with no key drops the built-in bindings of its command", async () => {
  const { workbench, send } = await setup();
  const { keybindings } = workbench;
  keybindings.register("core", [{ key: "mod+j", command: "test.run" }]);
  expect(keybindings.primary("test.run")?.weight).toBe("core");

  send(file("v1", [rule("test.run", "mod+k", { args: { n: 1 } })]));
  const bound = keybindings.primary("test.run");
  expect(bound?.weight).toBe("user");
  expect(bound?.args).toEqual({ n: 1 });

  send(file("v2", [rule("-test.run", null)]));
  expect(keybindings.primary("test.run")).toBeUndefined();

  send(file("v3", []));
  expect(keybindings.primary("test.run")?.weight).toBe("core");
});

test("a read publishes once, whether the file can be read or not", async () => {
  const { workbench, send } = await setup();
  const published = vi.fn();
  workbench.userKeybindings.changes.subscribe(published);
  send(file("v1", [rule("test.run", "mod+k")]));
  expect(published).toHaveBeenCalledTimes(1);
  send(file("v2", [], UNREADABLE));
  expect(published).toHaveBeenCalledTimes(2);
});

test("a removal that names a key drops that binding of the command and no other", async () => {
  const { workbench, send } = await setup();
  const { keybindings } = workbench;
  keybindings.register("core", [
    { key: "mod+alt+j", command: "test.run" },
    { key: "mod+alt+n", command: "test.run" },
  ]);
  const runs = (code: string) =>
    keybindings.softDispatch(
      new KeyboardEvent("keydown", {
        code,
        metaKey: true,
        altKey: true,
        cancelable: true,
      }),
    )?.resolution;

  send(file("v1", [rule("-test.run", "mod+alt+j")]));
  expect(runs("KeyJ")).toEqual({ kind: "none" });
  expect(runs("KeyN")).toMatchObject({
    kind: "command",
    binding: { command: "test.run" },
  });
});

test("what the service cannot take is told by place and as one problem of the file, for the version it is about only", async () => {
  const { workbench, send } = await setup();
  const warning = vi.spyOn(notify, "warning");
  send(
    file("v1", [
      rule("test.run", "mod+k", { when: "no.such.key" }),
      rule("test.nothing", "mod+l"),
      rule("test.run", "mod+++", {}),
      rule("test.run", "mod+m", { when: "a ==" }),
    ]),
  );
  const found = workbench.userKeybindings.located("v1");
  expect(found.map(({ span, code }) => [code, span.start, span.end])).toEqual([
    ["keybindings.key-invalid", 2, 10],
    ["keybindings.when-invalid", 32, 45],
    ["keybindings.unknown-command", 12, 30],
    ["keybindings.unknown-context-key", 32, 45],
  ]);
  expect(workbench.userKeybindings.located("v0")).toEqual([]);
  expect(workbench.userKeybindings.located(null)).toEqual([]);
  expect(warning).toHaveBeenCalledTimes(1);
  expect(workbench.problems.list.map(({ code }) => code)).toEqual([
    "keybindings.invalid",
  ]);
});

test("a command that arrives after the file takes its problem away", async () => {
  const { workbench, send } = await setup();
  send(file("v1", [rule("later.run", "mod+k")]));
  expect(workbench.userKeybindings.located("v1")).toHaveLength(1);
  expect(workbench.problems.list).toHaveLength(1);

  workbench.commands.register({
    id: "later.run",
    title: "Later",
    category: "Test",
    run: () => undefined,
  });
  expect(workbench.userKeybindings.located("v1")).toEqual([]);
  expect(workbench.problems.list).toEqual([]);
});

test("a file that cannot be read leaves the rules last read in force and says so, and a file that reads again takes it back", async () => {
  const { workbench, send } = await setup();
  send(file("v1", [rule("test.run", "mod+k")]));
  const dismiss = vi.spyOn(notify, "dismiss");

  send(file("v2", [], UNREADABLE));
  expect(workbench.keybindings.primary("test.run")?.weight).toBe("user");
  expect(workbench.userKeybindings.located("v2")).toEqual(UNREADABLE);
  expect(workbench.userKeybindings.located("v1")).toEqual([]);
  expect(workbench.problems.list.map(({ code }) => code)).toEqual([
    "keybindings.unreadable",
  ]);

  send(file("v3", [rule("test.run", "mod+l")]));
  expect(workbench.problems.list).toEqual([]);
  expect(dismiss).toHaveBeenCalledWith("problem:keybindings.unreadable");
  expect(
    workbench.keybindings.label(
      workbench.keybindings.primary("test.run")?.presses ?? [],
    ),
  ).toBe("⌘L");
});

test("the rules Rust finds wrong in their shape stay Rust's, with the rest of the file read", async () => {
  const { workbench, send } = await setup();
  const shape: KeybindingsFile["problems"] = [
    {
      span: span(60, 80),
      code: "keybindings.invalid",
      message: "A rule needs a command.",
    },
  ];
  send(file("v1", [rule("test.run", "mod+k")], shape, 1));
  expect(workbench.keybindings.primary("test.run")?.weight).toBe("user");
  expect(workbench.userKeybindings.located("v1")).toEqual(shape);
  expect(workbench.problems.list.map(({ code }) => code)).toEqual([
    "keybindings.invalid",
  ]);
});

const SHAPE: KeybindingsFile["problems"] = [
  {
    span: span(60, 68),
    code: "keybindings.invalid",
    message: "A rule takes only key, command, when and args.",
  },
  {
    span: span(52, 80),
    code: "keybindings.invalid",
    message: "A rule needs a command.",
  },
];

test.each([
  [
    "a rule of two problems Rust leaves out is one rule left out",
    file("v1", [rule("test.run", "mod+k")], SHAPE, 1),
    "keybindings.json has 1 rule that Twigo leaves out: the others apply.",
  ],
  [
    "a rule kept for a late command, with a context key nobody registered, is one rule kept and none left out",
    file("v1", [rule("test.later", "mod+k", { when: "nope.one && nope.two" })]),
    "keybindings.json has 1 rule that names a command or a context key Twigo does not have, or a key the keyboard layout cannot type: Twigo keeps it to apply once what it names is there, and the others apply.",
  ],
  [
    "the rules Rust and the service leave out are counted apart from those the service keeps",
    file(
      "v1",
      [
        rule("test.later", "mod+k", { when: "nope.one" }),
        rule("test.run", "mod+++"),
        rule("test.nothing", "mod+l"),
        rule("test.run", "mod+j"),
      ],
      [
        ...SHAPE,
        {
          span: span(90, 99),
          code: "keybindings.invalid",
          message: "A rule needs a command.",
        },
      ],
      2,
    ),
    "keybindings.json has 3 rules that Twigo leaves out, and 2 that name a command or a context key Twigo does not have, or a key the keyboard layout cannot type, which it keeps to apply once what they name is there: the others apply.",
  ],
])("the notice counts rules: %s", async (_, sent, message) => {
  const { workbench, send } = await setup();
  send(sent);
  expect(workbench.problems.list).toEqual([
    { code: "keybindings.invalid", message },
  ]);
});

test("the first rules reach a window with the watch's answer", async () => {
  const fake = createFake();
  fake.reply("keybindings_watch", file("v1", [rule("test.run", "mod+k")]));
  const workbench = await testWorkbench(fake);
  workbench.commands.register({
    id: "test.run",
    title: "Run",
    category: "Test",
    run: () => undefined,
  });
  expect(workbench.keybindings.primary("test.run")?.weight).toBe("user");
});
