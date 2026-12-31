import { act, render } from "@testing-library/react";
import { vi } from "vitest";
import type {
  Extension,
  ExtensionAbout,
  ExtensionAction,
  ExtensionKind,
  Extensions,
  OfferedExtension,
} from "@twigo/protocol";
import {
  context,
  createFake,
  extensions,
  type FakeBackend,
  type Opened,
} from "@twigo/protocol/testing";
import { WorkbenchView, type Workbench } from "@twigo/workbench";
import { testWorkbench } from "@twigo/workbench/fake";
import { Discovery } from "../src/discovery";
import { registerEdits } from "../src/edit/commands";
import { createEdits, editLookup } from "../src/edit/services";
import { ObjectTabs } from "../src/object/tabs";
import { registerKube } from "../src/register";
import { base, BARE, EDITED, ready } from "./edits";
import { testSignal } from "./setup";
import { settle } from "./workbench";

export function spoken(
  group: string,
  kind: string,
  resource: string,
  place: ExtensionKind["place"] = null,
): ExtensionKind {
  return { group, kind, resource, place, actions: [] };
}

export function action(
  name: string,
  title: string,
  rest: Partial<ExtensionAction> = {},
): ExtensionAction {
  return {
    name,
    title,
    icon: null,
    pinned: false,
    many: false,
    asks: false,
    writes: { what: "object" },
    ...rest,
  };
}

/** What an action that makes a Job beside its object writes. */
export const JOB = {
  what: "create",
  group: "batch",
  version: "v1",
  kind: "Job",
  elsewhere: false,
} as const;

/** What an extension says of itself. */
interface Said {
  icon?: string;
  homepage?: string;
  title?: string;
  version?: string;
}

const aboutOf = (
  name: string,
  kinds: readonly ExtensionKind[],
  said: Said,
): ExtensionAbout => ({
  title: said.title ?? name,
  version: said.version ?? "0.1.0",
  summary: `What ${name} says.`,
  homepage: said.homepage ?? null,
  kinds: [...kinds],
});

/** An installed extension in use, whose folder and title are `name`, speaking of `kinds`: the store's, or with `own` the person's. */
export function used(
  name: string,
  kinds: readonly ExtensionKind[],
  rest: Said & { own?: boolean } = {},
): Extension {
  return {
    name,
    icon: rest.icon ?? null,
    own: rest.own ?? false,
    file: { state: "used", ...aboutOf(name, kinds, rest) },
  };
}

/** One the store offers. */
export function offered(
  name: string,
  kinds: readonly ExtensionKind[],
  rest: Said = {},
): OfferedExtension {
  return { name, icon: rest.icon ?? null, about: aboutOf(name, kinds, rest) };
}

/** The set the core holds: what is installed and, once the store was read, what it offers. */
export const held = (
  installed: readonly Extension[],
  store: readonly OfferedExtension[] | null = null,
): Extensions => ({
  ...extensions(...installed),
  offered: store && [...store],
});

/** A fake whose core holds that set; a change to it is pushed on `fake.stream("extensions_watch")`. */
export function installing(
  installed: readonly Extension[],
  fake: FakeBackend = createFake(),
  store: readonly OfferedExtension[] | null = null,
): FakeBackend {
  fake.reply("extensions_watch", held(installed, store));
  return fake;
}

/**
 * The workbench of `testWorkbench` with the kube package registered and
 * nothing drawn, on the fake the test scripted.
 */
export async function kubeWorkbench(
  fake: FakeBackend = createFake(),
): Promise<Workbench> {
  const signal = testSignal();
  const pending = testWorkbench(fake);
  await vi.advanceTimersByTimeAsync(10);
  signal?.throwIfAborted();
  const workbench = await pending;
  signal?.throwIfAborted();
  registerKube(workbench);
  await settle();
  return workbench;
}

/**
 * `kubeWorkbench`, drawn with the side bar hidden, so that the lists a test
 * sees are its own: a test of the side bar shows it.
 */
export async function mountKube(
  fake: FakeBackend = createFake(),
): Promise<Workbench> {
  const workbench = await kubeWorkbench(fake);
  workbench.sideBar.show(false);
  render(<WorkbenchView workbench={workbench} />);
  await settle();
  return workbench;
}

/** `mountKube` with the list at `uri` opened, which asks the fake for its stream: `fake.stream("list_subscribe")`. */
export async function openList(
  fake: FakeBackend = createFake(),
  uri = "twigo://prod-eu/list/v1/pods",
): Promise<Workbench> {
  const workbench = await mountKube(fake);
  act(() => {
    workbench.editors.open(uri);
  });
  await settle();
  return workbench;
}

/** A fake that tells `onOpen` of each shell the webview opens, before the open is answered, as Rust may; the shells are `fake.streams("shell_open")`. */
export function fakeShells(
  onOpen?: (shell: Opened<"shell_open">) => void,
): FakeBackend {
  const fake = createFake();
  if (onOpen) {
    fake.reply("shell_open", (_request, shell) => {
      onOpen(shell);
      return null;
    });
  }
  return fake;
}

const READY = ready();

const knowing = (fake: FakeBackend, name: string) => {
  if (!fake.contexts().some((known) => known.name === name)) {
    fake.contexts(context(name));
  }
};

/**
 * A workbench on `fake`, with its edit commands registered and a copy of a
 * ConfigMap edited in `space` (a context of that name is added to the
 * catalog unless it has one), whose dry-run answers that the change is ready:
 * script `apply_preview` after this to say another. `open` and `close` stand
 * in for the editors, and `run` runs a command of the edit.
 */
export async function setupEdit(
  fake: FakeBackend = createFake(),
  space = "dev",
) {
  knowing(fake, space);
  fake.reply("apply_preview", READY);
  const workbench = await testWorkbench(fake);
  workbench.spaces.select(space);
  const edits = createEdits(workbench);
  const discovery = new Discovery(workbench);
  registerEdits(workbench, { discovery, edits, tabs: new ObjectTabs() });
  const open = vi
    .spyOn(workbench.editors, "open")
    .mockImplementation(() => undefined);
  const close = vi
    .spyOn(workbench.editors, "close")
    .mockImplementation(() => undefined);
  const uri = `twigo://${space}/object//v1/configmaps/default/settings`;
  edits.copies.edit(uri, EDITED, {
    space,
    base: JSON.stringify(base),
    lock: "7",
  });
  edits.copies.see(uri, JSON.stringify(base), false);
  const run = (id: string) =>
    workbench.commands.execute(id, editLookup(workbench.keys, edits, uri), {
      uri,
    });
  return {
    fake,
    workbench,
    edits,
    discovery,
    open,
    close,
    uri,
    run,
    ready: READY,
  };
}

/** `setupEdit` of the space `dev`, with a new manifest written in its editor to be applied to `target`, where the namespaces `namespaces` are shown. */
export async function setupManifest(
  fake: FakeBackend,
  namespaces: readonly string[],
  target = "dev",
) {
  knowing(fake, target);
  const setup = await setupEdit(fake, "dev");
  const { workbench, edits, discovery } = setup;
  await discovery.resources("dev");
  workbench.spaces.update(target, (state) => ({ ...state, namespaces }));
  const manifest = "twigo://dev/manifest/1";
  edits.copies.write(manifest, "dev", BARE);
  const pick = vi.spyOn(workbench.quickAccess, "pick");
  pick.mockResolvedValue({ id: target, label: target });
  const execute = (id: string) =>
    workbench.commands.execute(
      id,
      editLookup(workbench.keys, edits, manifest),
      { uri: manifest },
    );
  return { ...setup, manifest, pick, execute };
}
