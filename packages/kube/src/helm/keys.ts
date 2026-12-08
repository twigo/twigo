import type { ContextKeyDescriptor } from "@twigo/workbench";

/** The context keys a release's page sets, which its commands read. */

/** The view the page shows: one of its tabs, or `defaults` for the chart's defaults. */
export const HELM_TAB = "helm.tab";
export const HELM_REVISION = "helm.revision";
/** The highest revision Helm keeps below the one shown, empty where it keeps none. */
export const HELM_PREVIOUS = "helm.previous";
/** Set where no CLI command prints the view the page shows. */
export const HELM_NO_COMMAND = "helm.noCommand";

export const HELM_KEYS: readonly ContextKeyDescriptor[] = [
  {
    key: "helm.page",
    internal: true,
    description: "The address of the release page a command was run from.",
  },
  {
    key: HELM_TAB,
    description:
      "The view a release page shows: one of its tabs, or `defaults`.",
  },
  {
    key: HELM_REVISION,
    internal: true,
    description: "The revision of the release page, empty where it has none.",
  },
  {
    key: HELM_PREVIOUS,
    internal: true,
    description:
      "The highest revision below it that Helm keeps, empty where none.",
  },
  {
    key: HELM_NO_COMMAND,
    description: "No CLI command prints the view the release page shows.",
  },
  {
    key: "helm.canReveal",
    description: "A masked value of the page can be revealed.",
  },
  {
    key: "helm.canHide",
    description: "A revealed value of the page can be hidden.",
  },
  {
    key: "helm.canRevealAll",
    description: "The page's text has masked values to reveal.",
  },
  {
    key: "helm.canHideAll",
    description: "The page's text has revealed values to hide.",
  },
  {
    key: "helm.marked",
    description: "The release's revisions have marked rows.",
  },
];
