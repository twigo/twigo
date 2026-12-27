import type { CommandName, SubscriptionCommand, ResponseOf } from "../backend";
import type { Context, Space } from "../generated";
import {
  ACCESS,
  context,
  extensions,
  keybindingsFile,
  settings,
  space,
} from "./builders";
import type { Reply } from "./fake";
import { RESOURCES } from "./recorded";

export type Replies = { [C in CommandName]?: Reply<C> };

export const DEFAULT_CONTEXT = context("prod-eu", {
  color: "red",
  access: ACCESS.production,
});

type Null = {
  [C in CommandName]: ResponseOf<C> extends null ? C : never;
}[CommandName];

/** What tells an open stream something, opens a terminal, or gives up a plan: it answers null where the test scripts nothing, and the fake keeps what the stream is told. */
export const PLUMBING = [
  "command_cancel",
  "attention_ack",
  "attention_close",
  "list_set_window",
  "list_set_view",
  "list_ack",
  "list_unsubscribe",
  "object_set_parts",
  "object_ack",
  "object_close",
  "helm_release_set_view",
  "helm_release_ack",
  "helm_release_close",
  "logs_set_source",
  "logs_set_view",
  "logs_set_window",
  "logs_ack",
  "logs_close",
  "shell_input",
  "shell_resize",
  "shell_ack",
  "shell_close",
  "shell_open",
] as const satisfies readonly Null[];

type IdOpen = {
  [C in SubscriptionCommand]: ResponseOf<C> extends number ? C : never;
}[SubscriptionCommand];

export const ID_OPENS = [
  "attention_open",
  "list_subscribe",
  "helm_list_subscribe",
  "object_open",
  "helm_release_open",
  "logs_open",
] as const satisfies readonly IdOpen[];

/** What the fake's core lists. */
export interface Listed {
  readonly contexts: Context[];
  /** The open spaces, once the test or a space opened or closed has said which: one for each context till then. */
  spaces?: readonly Space[];
}

/**
 * What a workbench and the kube package start with, so that a test scripts
 * only what it is about: one space of one context, nothing stored, nothing
 * forwarded or offered, nothing wrong, and what `createWorkbench` watches
 * quiet.
 */
export function startup(listed: Listed): Replies {
  const open = () =>
    listed.spaces ?? listed.contexts.map(({ name }) => space(name));
  return {
    state_load: { app: {}, spaces: {} },
    state_set: null,
    spaces_list: () => [...open()],
    space_open: (id) => {
      if (!listed.contexts.some(({ name }) => name === id)) {
        throw new Error(`no context ${id} is in the catalog the test gave`);
      }
      const opened = space(id);
      if (!open().some((each) => each.id === id))
        listed.spaces = [...open(), opened];
      return opened;
    },
    space_close: (id) => {
      listed.spaces = open().filter((each) => each.id !== id);
      return null;
    },
    contexts_watch: () => ({ contexts: [...listed.contexts], failures: [] }),
    resources_watch: (id, stream) => {
      stream.push({
        state: "ready",
        cluster: `https://${id}.example:6443`,
        resources: [...RESOURCES],
      });
      return null;
    },
    trouble_watch: null,
    kubeconfig_offers_watch: [],
    forwards_watch: [],
    cluster_version: { gitVersion: "v1.37.0" },
    keyboard_layout_watch: { id: "us", keys: {} },
    shell_environment_watch: { state: "resolved" },
    problems_watch: [],
    settings_watch: settings(),
    keybindings_watch: keybindingsFile(),
    extensions_watch: extensions(),
    extensions_refresh: null,
    approvals_watch: null,
    agents_watch: null,
    mcp_clients: [],
    exec_review: { reviewed: true, plugins: [], denied: [] },
    context_auth_watch: { state: "none" },
    access_review: ({ checks }) => checks.map(() => true),
    kinds_count: ({ kinds }) => kinds.map(() => ({ state: "unknown" })),
  };
}
