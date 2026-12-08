import type { ContextKeyDescriptor } from "./registry";

/** The keys the workbench sets and its own `when`s read (ARCHITECTURE 5.1). */
export const WORKBENCH_KEYS: readonly ContextKeyDescriptor[] = [
  {
    key: "platform",
    type: "string",
    description: "The operating system: `mac`, `linux` or `win`.",
  },
  {
    key: "space.id",
    type: "string",
    description: "The id of the active space.",
  },
  {
    key: "space.contexts",
    type: "string[]",
    description: "The contexts of the active space.",
  },
  {
    key: "space.multiContext",
    type: "boolean",
    description: "The active space has more than one context.",
  },
  {
    key: "space.count",
    type: "number",
    description: "How many spaces are open.",
  },
  {
    key: "context.name",
    type: "string",
    description: "The context of the active space, when it has just one.",
  },
  {
    key: "context.mode",
    type: "string",
    description:
      "The mode of that context: `read-only`, `guarded` or `read-write`.",
  },
  {
    key: "context.readOnly",
    type: "boolean",
    description: "That context is read-only.",
  },
  {
    key: "context.unlocked",
    type: "boolean",
    description: "That context is unlocked for now.",
  },
  {
    key: "editor.open",
    type: "boolean",
    description: "An editor is open in the editor area.",
  },
  {
    key: "editor.type",
    type: "string",
    description:
      "The kind of the active editor's address: `list`, `object`, `diff`, `logs`.",
  },
  {
    key: "panelVisible",
    type: "boolean",
    description: "The panel is shown.",
  },
  {
    key: "panelMaximized",
    type: "boolean",
    description: "The panel covers the editor area.",
  },
  {
    key: "panelHasEditor",
    type: "boolean",
    description: "An editor is open in the panel.",
  },
  {
    key: "shellEnvironment",
    type: "string",
    description:
      "How reading the login shell's environment stands: `resolving`, `resolved` or `failed`.",
  },
  {
    key: "operationCountingDown",
    type: "boolean",
    description: "An operation is counting down before it runs.",
  },
  {
    key: "operationUndo",
    type: "string[]",
    internal: true,
    description: "The spaces that have an operation to undo.",
  },
  {
    key: "inputFocus",
    type: "boolean",
    description: "The focus is in a text field.",
  },
  {
    key: "listFocus",
    type: "boolean",
    description: "The focus is in a list.",
  },
  {
    key: "editorFocus",
    type: "boolean",
    description: "The focus is in an editor.",
  },
  {
    key: "panelFocus",
    type: "boolean",
    description: "The focus is in the panel.",
  },
  {
    key: "pageFocus",
    type: "boolean",
    description: "The focus is in a page: details, an object or a release.",
  },
  {
    key: "inQuickOpen",
    type: "boolean",
    description: "Quick access is open.",
  },
  {
    key: "quickOpenToSide",
    type: "boolean",
    description: "Quick access can open to the side.",
  },
  {
    key: "quickOpenCanPickMany",
    type: "boolean",
    description: "Quick access takes ticked rows.",
  },
  {
    key: "view",
    type: "string",
    internal: true,
    description: "The id of the view whose title menu is built.",
  },
];
