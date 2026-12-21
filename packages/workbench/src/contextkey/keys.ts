import type { ContextKeyDescriptor } from "./registry";

/** The keys the workbench sets and its own `when`s read (ARCHITECTURE 5.1). */
export const WORKBENCH_KEYS: readonly ContextKeyDescriptor[] = [
  {
    key: "platform",
    description: "The operating system: `mac`, `linux` or `win`.",
  },
  {
    key: "space.id",
    description: "The id of the active cluster.",
  },
  {
    key: "space.contexts",
    description: "The contexts of the active cluster.",
  },
  {
    key: "space.multiContext",
    description: "The active cluster has more than one context.",
  },
  {
    key: "space.count",
    description: "How many clusters are open.",
  },
  {
    key: "context.name",
    description: "The context of the active cluster, when it has just one.",
  },
  {
    key: "context.mode",
    description:
      "The mode of that context: `read-only`, `guarded` or `read-write`.",
  },
  {
    key: "context.readOnly",
    description: "That context is read-only.",
  },
  {
    key: "context.unlocked",
    description: "That context is unlocked for now.",
  },
  {
    key: "editor.open",
    description: "An editor is open in the editor area.",
  },
  {
    key: "editor.permanent",
    description:
      "The active editor is its cluster's permanent one, which never closes or moves.",
  },
  {
    key: "editor.type",
    description:
      "The kind of the active editor's address: `list`, `object`, `diff`, `logs`.",
  },
  {
    key: "panelVisible",
    description: "The panel is shown.",
  },
  {
    key: "panelMaximized",
    description: "The panel covers the editor area.",
  },
  {
    key: "panelHasEditor",
    description: "An editor is open in the panel.",
  },
  {
    key: "shellEnvironment",
    description:
      "How reading the login shell's environment stands: `resolving`, `resolved` or `failed`.",
  },
  {
    key: "operationCountingDown",
    description: "An operation is counting down before it runs.",
  },
  {
    key: "operationUndo",
    internal: true,
    description: "The clusters that have an operation to undo.",
  },
  {
    key: "inputFocus",
    description: "The focus is in a text field.",
  },
  {
    key: "listFocus",
    description: "The focus is in a list.",
  },
  {
    key: "editorFocus",
    description: "The focus is in an editor.",
  },
  {
    key: "panelFocus",
    description: "The focus is in the panel.",
  },
  {
    key: "pageFocus",
    description: "The focus is in a page: details, an object or a release.",
  },
  {
    key: "inQuickOpen",
    description: "Quick access is open.",
  },
  {
    key: "quickOpenToSide",
    description: "Quick access can open to the side.",
  },
  {
    key: "quickOpenCanPickMany",
    description: "Quick access takes ticked rows.",
  },
  {
    key: "view",
    internal: true,
    description: "The id of the view whose title menu is built.",
  },
];
