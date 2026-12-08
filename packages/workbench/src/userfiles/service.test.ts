import { act } from "@testing-library/react";
import { createFake, type FakeBackend } from "@twigo/protocol/testing";
import { IpcError, type ErrorCode } from "@twigo/protocol";
import { afterEach, expect, test, vi } from "vitest";
import { stored, testWorkbench } from "../fake";
import { StateStore } from "../state/store";
import { UserFiles } from "./service";

const A = "version-a";
const B = "version-b";
const C = "version-c";

afterEach(() => {
  vi.useRealTimers();
});

/** The files of a window whose state is what `before`, the last window's backend, stored. */
async function setup(
  fake: FakeBackend = createFake(),
  before: FakeBackend = fake,
) {
  fake.reply("state_load", () => stored(before));
  const state = await StateStore.load(fake, () => undefined);
  const dirty: boolean[] = [];
  const files = new UserFiles(
    fake,
    state,
    { setDirty: (_uri, now) => dirty.push(now) },
    (file) => `twigo:///${file}`,
  );
  const read = (text: string | null, version: string | null) =>
    act(() => {
      fake.stream("user_file_watch").push({ file: "settings", text, version });
    });
  return { fake, state, files, dirty, read };
}

function watching(
  text: string | null,
  version: string,
  fake: FakeBackend = createFake(),
) {
  fake.reply("user_file_watch", (_request, stream) => {
    stream.push({
      file: "settings",
      text,
      version: text === null ? null : version,
    });
    return null;
  });
  return fake;
}

async function followed(
  text: string | null = '{"a": 1}',
  version = A,
  fake: FakeBackend = createFake(),
) {
  const made = await setup(watching(text, version, fake));
  await act(() => made.files.follow("settings"));
  return made;
}

test("the text is the file's, which comes over the channel before the watch answers, and a file that does not exist is empty", async () => {
  const { files } = await followed('{"a": 1}');
  expect(files.loaded("settings")).toBe(true);
  expect(files.text("settings")).toBe('{"a": 1}');
  expect(files.versionOfText("settings")).toBe(A);

  const missing = await followed(null);
  expect(missing.files.text("settings")).toBe("");
  expect(missing.files.versionOfText("settings")).toBeNull();
});

test("a file is read before its first text arrives as nothing, and followed once however often it is asked", async () => {
  const fake = createFake();
  const { files } = await setup(fake);
  expect(files.loaded("settings")).toBe(false);
  fake.reply("user_file_watch", null);
  await act(() => files.follow("settings"));
  await act(() => files.follow("settings"));
  expect(fake.requests("user_file_watch")).toEqual(["settings"]);
});

test("a change on disk with no text of the person's is taken at once", async () => {
  const { files, read } = await followed();
  read('{"a": 2}', B);
  expect(files.text("settings")).toBe('{"a": 2}');
  expect(files.dirty("settings")).toBe(false);
  expect(files.changed("settings")).toBe(false);
});

test("a text of the person's is a copy that marks the tab dirty, and the file's own text ends it", async () => {
  const { files, dirty } = await followed();
  files.edit("settings", '{"a": 5}');
  expect(files.dirty("settings")).toBe(true);
  expect(files.text("settings")).toBe('{"a": 5}');
  expect(files.versionOfText("settings")).toBeUndefined();
  expect(dirty).toEqual([false, true]);

  files.edit("settings", '{"a": 1}');
  expect(files.dirty("settings")).toBe(false);
  expect(dirty).toEqual([false, true, false]);
});

test("a change on disk under a copy leaves the copy as it is and says the file changed; Keep mine takes the file as the base, and Reload takes its text", async () => {
  const { files, read } = await followed();
  files.edit("settings", '{"a": 5}');
  read('{"a": 2}', B);
  expect(files.text("settings")).toBe('{"a": 5}');
  expect(files.changed("settings")).toBe(true);

  files.edit("settings", '{"a": 6}');
  expect(files.changed("settings")).toBe(true);
  files.edit("settings", '{"a": 5}');

  files.keepMine("settings");
  expect(files.changed("settings")).toBe(false);
  expect(files.text("settings")).toBe('{"a": 5}');

  read('{"a": 3}', C);
  expect(files.changed("settings")).toBe(true);
  files.reload("settings");
  expect(files.text("settings")).toBe('{"a": 3}');
  expect(files.dirty("settings")).toBe(false);
});

test("the file taking the person's own text ends the copy", async () => {
  const { files, read } = await followed();
  files.edit("settings", '{"a": 5}');
  read('{"a": 5}', B);
  expect(files.dirty("settings")).toBe(false);
  expect(files.changed("settings")).toBe(false);
});

test("a save sends the text with the version it was edited from, and what was written is the file at once", async () => {
  const { files, fake, dirty } = await followed();
  fake.reply("user_file_save", { version: B });
  files.edit("settings", '{"a": 5}');
  await act(() => files.save("settings"));
  expect(fake.requests("user_file_save")).toEqual([
    { file: "settings", text: '{"a": 5}', base: A },
  ]);
  expect(files.dirty("settings")).toBe(false);
  expect(files.versionOfText("settings")).toBe(B);
  expect(dirty).toEqual([false, true, false]);
});

test("text typed while a save is on its way stays a copy of its own, made of the file as it was saved", async () => {
  const { files, fake } = await followed();
  const held = fake.hold("user_file_save");
  files.edit("settings", '{"a": 5}');
  const saving = files.save("settings");
  expect(files.saving("settings")).toBe(true);
  files.edit("settings", '{"a": 6}');
  held.release({ version: B });
  await act(() => saving);
  expect(files.dirty("settings")).toBe(true);
  expect(files.text("settings")).toBe('{"a": 6}');
  expect(files.changed("settings")).toBe(false);
  expect(files.saving("settings")).toBe(false);
  fake.reply("user_file_save", { version: C });
  await act(() => files.save("settings"));
  expect(fake.requests("user_file_save")[1]).toEqual({
    file: "settings",
    text: '{"a": 6}',
    base: B,
  });
});

test.each([
  ["answered", true],
  ["refused", false],
])(
  "a save asked for while one is on its way runs once that one is %s, with the text of then, and those asked for meanwhile join it",
  async (_, answered) => {
    const { files, fake } = await followed();
    const held = fake.hold("user_file_save");
    files.edit("settings", '{"a": 5}');
    const first = files.save("settings");
    files.edit("settings", '{"a": 6}');
    const next = files.save("settings");
    files.edit("settings", '{"a": 7}');
    const joined = files.save("settings");
    expect(fake.requests("user_file_save")).toHaveLength(1);

    if (answered) held.release({ version: B });
    else held.refuse("user-file.changed", "changed on disk");
    await act(() => first.catch(() => undefined));
    expect(fake.requests("user_file_save")).toEqual([
      { file: "settings", text: '{"a": 5}', base: A },
      { file: "settings", text: '{"a": 7}', base: answered ? B : A },
    ]);
    expect(files.saving("settings")).toBe(true);
    files.edit("settings", '{"a": 8}');
    held.release({ version: C });
    await act(() => Promise.all([next, joined]));
    expect(fake.requests("user_file_save")).toHaveLength(2);
    expect(files.text("settings")).toBe('{"a": 8}');
    expect(files.dirty("settings")).toBe(true);
    expect(files.changed("settings")).toBe(false);
  },
);

test.each([
  ["answered", true],
  ["refused", false],
])(
  "a save asked for with the text already on its way joins that save and sends nothing, whether it is %s",
  async (_, answered) => {
    const { files, fake } = await followed();
    const held = fake.hold("user_file_save");
    files.edit("settings", '{"a": 5}');
    const first = files.save("settings");
    const joined = files.save("settings");
    expect(fake.requests("user_file_save")).toHaveLength(1);

    if (answered) held.release({ version: B });
    else held.refuse("user-file.changed", "changed on disk");
    const ends: PromiseSettledResult<void>[] = [];
    await act(async () => {
      ends.push(...(await Promise.allSettled([first])));
    });
    expect(fake.requests("user_file_save")).toHaveLength(1);
    await act(async () => {
      ends.push(...(await Promise.allSettled([joined])));
    });
    expect(ends.map(({ status }) => status)).toEqual(
      answered ? ["fulfilled", "fulfilled"] : ["rejected", "rejected"],
    );
    expect(files.saving("settings")).toBe(false);
  },
);

test.each([
  ["the watch's newer version comes before the save's answer", true],
  ["the save's answer comes before the watch's newer version", false],
])(
  "a version written from outside after a save is what the file holds, %s",
  async (_, watchFirst) => {
    const { files, fake, read } = await followed('{"a": 1}');
    const held = fake.hold("user_file_save");
    files.edit("settings", '{"a": 5}');
    const saving = files.save("settings");
    if (watchFirst) read('{"outside": 1}', C);
    held.release({ version: B });
    await act(() => saving);
    if (!watchFirst) read('{"outside": 1}', C);
    expect(files.text("settings")).toBe('{"outside": 1}');
    expect(files.versionOfText("settings")).toBe(C);
    expect(files.dirty("settings")).toBe(false);
    expect(files.changed("settings")).toBe(false);
  },
);

test.each([
  ["the watch's newer version comes before the save's answer", true],
  ["the save's answer comes before the watch's newer version", false],
])(
  "text typed while a save is on its way is a copy of the saved version, which a version written from outside after it changes under, %s",
  async (_, watchFirst) => {
    const { files, fake, read } = await followed('{"a": 1}');
    const held = fake.hold("user_file_save");
    files.edit("settings", '{"a": 5}');
    const saving = files.save("settings");
    files.edit("settings", '{"a": 6}');
    if (watchFirst) read('{"outside": 1}', C);
    held.release({ version: B });
    await act(() => saving);
    if (!watchFirst) read('{"outside": 1}', C);
    expect(files.text("settings")).toBe('{"a": 6}');
    expect(files.changed("settings")).toBe(true);
    files.reload("settings");
    expect(files.text("settings")).toBe('{"outside": 1}');
    expect(files.versionOfText("settings")).toBe(C);
  },
);

test("the saved version the watch brings before the save's answer makes text typed meanwhile a copy of it at once", async () => {
  const { files, fake, read } = await followed('{"a": 1}');
  const held = fake.hold("user_file_save");
  files.edit("settings", '{"a": 5}');
  const saving = files.save("settings");
  files.edit("settings", '{"a": 6}');
  read('{"a": 5}', B);
  expect(files.text("settings")).toBe('{"a": 6}');
  expect(files.dirty("settings")).toBe(true);
  expect(files.changed("settings")).toBe(false);
  held.release({ version: B });
  await act(() => saving);
  expect(files.text("settings")).toBe('{"a": 6}');
  expect(files.changed("settings")).toBe(false);
});

test.each([
  ["the watch brings the saved version before the save's answer", true],
  ["the save's answer comes before the watch brings the saved version", false],
])(
  "text typed back to what the file was while a save is on its way stays a copy, made of the version written, %s",
  async (_, watchFirst) => {
    const { files, fake, read } = await followed('{"a": 1}');
    const held = fake.hold("user_file_save");
    files.edit("settings", '{"a": 5}');
    const saving = files.save("settings");
    files.edit("settings", '{"a": 1}');
    expect(files.dirty("settings")).toBe(true);
    if (watchFirst) {
      read('{"a": 5}', B);
      expect(files.text("settings")).toBe('{"a": 1}');
      expect(files.dirty("settings")).toBe(true);
      expect(files.changed("settings")).toBe(false);
    }
    held.release({ version: B });
    await act(() => saving);
    if (!watchFirst) read('{"a": 5}', B);
    expect(files.text("settings")).toBe('{"a": 1}');
    expect(files.dirty("settings")).toBe(true);
    expect(files.changed("settings")).toBe(false);

    fake.reply("user_file_save", { version: C });
    await act(() => files.save("settings"));
    expect(fake.requests("user_file_save")[1]).toEqual({
      file: "settings",
      text: '{"a": 1}',
      base: B,
    });
  },
);

const ENDS: readonly {
  name: string;
  typed: string | undefined;
  watch: readonly [string, string] | undefined;
  refused: ErrorCode | undefined;
  text: string;
  version: string;
}[] = [
  {
    name: "text typed back to the file's, then the core refuses",
    typed: '{"a": 1}',
    watch: undefined,
    refused: "user-file.unsaved",
    text: '{"a": 1}',
    version: A,
  },
  {
    name: "the watch bringing the text typed, then the core refuses",
    typed: '{"x": 9}',
    watch: ['{"x": 9}', C],
    refused: "user-file.unsaved",
    text: '{"x": 9}',
    version: C,
  },
  {
    name: "the watch bringing the text typed, then the save is answered",
    typed: '{"x": 9}',
    watch: ['{"x": 9}', C],
    refused: undefined,
    text: '{"x": 9}',
    version: C,
  },
  {
    name: "the watch bringing the save's own write, then the save fails",
    typed: undefined,
    watch: ['{"a": 5}', B],
    refused: "user-file.unsaved",
    text: '{"a": 5}',
    version: B,
  },
  {
    name: "the watch bringing the text typed, written from outside, then the core refuses it as changed on disk",
    typed: '{"x": 9}',
    watch: ['{"x": 9}', C],
    refused: "user-file.changed",
    text: '{"x": 9}',
    version: C,
  },
  {
    name: "the watch bringing the text sent, written from outside, then the core refuses it as changed on disk",
    typed: undefined,
    watch: ['{"a": 5}', C],
    refused: "user-file.changed",
    text: '{"a": 5}',
    version: C,
  },
];

test.each(ENDS)(
  "a copy whose text is the file's when a save ends is no copy: $name",
  async ({ typed, watch, refused, text, version }) => {
    const { files, fake, read } = await followed('{"a": 1}');
    const held = fake.hold("user_file_save");
    files.edit("settings", '{"a": 5}');
    const saving = files.save("settings");
    if (typed !== undefined) files.edit("settings", typed);
    if (watch) read(...watch);
    if (refused) held.refuse(refused, "not saved");
    else held.release({ version: B });
    await act(() => saving.catch(() => undefined));
    expect(files.text("settings")).toBe(text);
    expect(files.versionOfText("settings")).toBe(version);
    expect(files.dirty("settings")).toBe(false);
    expect(files.changed("settings")).toBe(false);
  },
);

test.each([
  ["the refusal comes before the watch brings the file's new text", false],
  ["the watch brings the file's new text before the refusal", true],
])(
  "text typed back to the file's while a save is on its way stays the person's when the core refuses the save as changed on disk, and the file's new text is a change under it: %s",
  async (_, watchFirst) => {
    const { files, fake, read } = await followed('{"a": 1}');
    const held = fake.hold("user_file_save");
    files.edit("settings", '{"a": 5}');
    const saving = files.save("settings");
    files.edit("settings", '{"a": 1}');
    if (watchFirst) read('{"c": 3}', C);
    held.refuse("user-file.changed", "changed on disk");
    await act(() => saving.catch(() => undefined));
    if (!watchFirst) {
      expect(files.text("settings")).toBe('{"a": 1}');
      expect(files.dirty("settings")).toBe(true);
      read('{"c": 3}', C);
    }
    expect(files.text("settings")).toBe('{"a": 1}');
    expect(files.dirty("settings")).toBe(true);
    expect(files.changed("settings")).toBe(true);
  },
);

test("a save made of an older version while the file's change shows, refused as changed on disk, ends a copy typed to the file's text", async () => {
  const { files, fake, read } = await followed('{"a": 1}');
  files.edit("settings", '{"a": 5}');
  read('{"c": 3}', C);
  expect(files.changed("settings")).toBe(true);
  const held = fake.hold("user_file_save");
  const saving = files.save("settings");
  files.edit("settings", '{"c": 3}');
  held.refuse("user-file.changed", "changed on disk");
  await act(() => saving.catch(() => undefined));
  expect(fake.requests("user_file_save")[0]).toMatchObject({ base: A });
  expect(files.text("settings")).toBe('{"c": 3}');
  expect(files.versionOfText("settings")).toBe(C);
  expect(files.dirty("settings")).toBe(false);
  expect(files.changed("settings")).toBe(false);
});

test("a save's answer is not the file once the watch brings the text sent at other bytes, as a byte order mark put on it from outside gives", async () => {
  const { files, fake, read } = await followed('{"a": 1}');
  const held = fake.hold("user_file_save");
  files.edit("settings", '{"a": 5}');
  const saving = files.save("settings");
  read('{"a": 5}', B);
  read('{"a": 5}', "version-b-with-a-byte-order-mark");
  held.release({ version: B });
  await act(() => saving);
  expect(files.text("settings")).toBe('{"a": 5}');
  expect(files.versionOfText("settings")).toBe(
    "version-b-with-a-byte-order-mark",
  );
  expect(files.dirty("settings")).toBe(false);
});

test("while a save is on its way the text stays the person's though the watch brings the save's own write and then a version written from outside, which the answer leaves the file's", async () => {
  const { files, fake, read } = await followed('{"a": 1}');
  const held = fake.hold("user_file_save");
  files.edit("settings", '{"a": 5}');
  const saving = files.save("settings");
  read('{"a": 5}', B);
  expect(files.dirty("settings")).toBe(true);
  read('{"outside": 1}', C);
  expect(files.text("settings")).toBe('{"a": 5}');
  expect(files.changed("settings")).toBe(true);
  held.release({ version: B });
  await act(() => saving);
  expect(files.text("settings")).toBe('{"outside": 1}');
  expect(files.versionOfText("settings")).toBe(C);
  expect(files.dirty("settings")).toBe(false);
});

test.each([
  [
    "the save's own write and then the old bytes",
    [
      ['{"a": 5}', B],
      ['{"a": 1}', A],
    ] as const,
  ],
  ["the old bytes alone", [['{"a": 1}', A]] as const],
])(
  "a save's answer is not the file once the watch brings back the bytes it replaced, whose version is the one the save was made of: %s",
  async (_, brought) => {
    const { files, fake, read } = await followed('{"a": 1}');
    const held = fake.hold("user_file_save");
    files.edit("settings", '{"a": 5}');
    const saving = files.save("settings");
    for (const [text, version] of brought) read(text, version);
    held.release({ version: B });
    await act(() => saving);
    expect(files.text("settings")).toBe('{"a": 1}');
    expect(files.versionOfText("settings")).toBe(A);
    expect(files.dirty("settings")).toBe(false);
    expect(files.changed("settings")).toBe(false);

    fake.reply("user_file_save", { version: C });
    files.edit("settings", '{"a": 6}');
    await act(() => files.save("settings"));
    expect(fake.requests("user_file_save")[1]).toEqual({
      file: "settings",
      text: '{"a": 6}',
      base: A,
    });
  },
);

test("a save of a file that did not exist is made of no version", async () => {
  const { files, fake } = await followed(null);
  fake.reply("user_file_save", { version: A });
  files.edit("settings", "{}");
  await act(() => files.save("settings"));
  expect(fake.requests("user_file_save")).toEqual([
    { file: "settings", text: "{}", base: null },
  ]);
});

test("a copy made while the file did not exist stays a copy of no file: one created from outside is a change under it until the person chooses, however much is typed", async () => {
  const { files, fake, read } = await followed(null);
  fake.reply("user_file_save", { version: C });
  files.edit("settings", "{ ");
  read('{"outside": 1}', B);
  expect(files.changed("settings")).toBe(true);
  files.edit("settings", '{ "a"');
  expect(files.changed("settings")).toBe(true);
  await act(() => files.save("settings"));
  expect(fake.requests("user_file_save")).toEqual([
    { file: "settings", text: '{ "a"', base: null },
  ]);
});

test("a save that the core refuses leaves the copy, and a change that arrives after it says the file changed", async () => {
  const { files, fake, read } = await followed();
  fake.reply("user_file_save", () => {
    throw new IpcError("user-file.changed", "changed on disk");
  });
  files.edit("settings", '{"a": 5}');
  await expect(act(() => files.save("settings"))).rejects.toMatchObject({
    code: "user-file.changed",
  });
  expect(files.dirty("settings")).toBe(true);
  expect(files.saving("settings")).toBe(false);
  expect(files.changed("settings")).toBe(false);
  read('{"a": 2}', B);
  expect(files.changed("settings")).toBe(true);
});

async function backedUp(state: StateStore) {
  await vi.advanceTimersByTimeAsync(300);
  await state.settled();
}

/** What the window last sent for the backup: undefined for nothing, null for taking it away. */
function backupOf(fake: FakeBackend): string | null | undefined {
  const sent = fake
    .requests("state_set")
    .flat()
    .filter(({ key }) => key === "edits/twigo:///settings");
  return sent[sent.length - 1]?.value;
}

test("a copy is backed up a pause after its last change, and a quit keeps it: the next window holds it unsaved on the version it was made of until the file is its text again", async () => {
  vi.useFakeTimers();
  const { fake, state, files } = await followed('{"a": 1}');
  files.edit("settings", '{"a": 5}');
  await vi.advanceTimersByTimeAsync(299);
  files.edit("settings", '{"a": 6}');
  await vi.advanceTimersByTimeAsync(299);
  expect(backupOf(fake)).toBeUndefined();
  await backedUp(state);
  expect(JSON.parse(backupOf(fake) ?? "null")).toEqual({
    version: 1,
    value: { base: A, text: '{"a": 6}' },
  });

  const restarted = await setup(watching('{"a": 2}', B), fake);
  expect(restarted.files.dirty("settings")).toBe(true);
  expect(restarted.dirty).toEqual([true]);
  await act(() => restarted.files.follow("settings"));
  expect(restarted.files.text("settings")).toBe('{"a": 6}');
  expect(restarted.files.changed("settings")).toBe(true);

  restarted.files.reload("settings");
  await backedUp(restarted.state);
  expect(backupOf(restarted.fake)).toBeNull();
});

test("a backed-up copy of no file stays one, and a copy the file's own text ends leaves no backup", async () => {
  vi.useFakeTimers();
  const { fake, state, files, read } = await followed(null);
  files.edit("settings", "{}");
  await backedUp(state);
  expect(JSON.parse(backupOf(fake) ?? "null")).toMatchObject({
    value: { base: null, text: "{}" },
  });
  const restarted = await setup(watching("{}", B), fake);
  await act(() => restarted.files.follow("settings"));
  expect(restarted.files.dirty("settings")).toBe(false);
  await backedUp(restarted.state);
  expect(backupOf(restarted.fake)).toBeNull();

  read("{}", C);
  await backedUp(state);
  expect(backupOf(fake)).toBeNull();
});

test("a watch that fails is reported to the caller, and the next follow asks again", async () => {
  const fake = createFake();
  fake.reply("user_file_watch", () => {
    throw new IpcError("internal.request", "no watch");
  });
  const { files } = await setup(fake);
  await expect(files.follow("settings")).rejects.toMatchObject({
    code: "internal.request",
  });
  fake.reply("user_file_watch", null);
  await act(() => files.follow("settings"));
  expect(fake.requests("user_file_watch")).toEqual(["settings", "settings"]);
});

test("a workbench has the two files", async () => {
  const workbench = await testWorkbench();
  expect(workbench.userFiles.loaded("keybindings")).toBe(false);
});
