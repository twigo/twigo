import { flagKey, type ContextKeyDescriptor } from "@twigo/workbench";
import { MARK_KEYS } from "./rollout/keys";

const internal = (
  key: string,
  type: ContextKeyDescriptor["type"],
  description: string,
): ContextKeyDescriptor => ({ key, type, description, internal: true });

/** The context keys of kube's lists, pages and capabilities (ARCHITECTURE 5.1). */
export const KUBE_KEYS: readonly ContextKeyDescriptor[] = [
  flagKey("treeFocus", "The focus is in the explorer's tree."),
  flagKey("detailsOpen", "The details of the list's selected row are open."),
  flagKey("listMarked", "The list has marked rows."),
  flagKey("resource.selected", "The list has a selected row."),
  flagKey("resource.logs", "The list's resource has logs."),
  flagKey("resource.shell", "The list's resource can open a shell."),
  flagKey("resource.forward", "The list's resource can be forwarded."),
  {
    key: "resource.group",
    type: "string",
    description:
      "The API group of the list's resource; empty for the core group.",
  },
  {
    key: "resource.kind",
    type: "string",
    description: "The kind of the list's resource: `Pod`, `Deployment`.",
  },
  flagKey("resource.namespaced", "The list's resource lives in namespaces."),
  flagKey("resource.scalable", "The list's resource has a scale subresource."),
  flagKey("resource.noContainerRuns", "None of the object's containers runs."),
  flagKey("resource.cordoned", "The node is cordoned."),
  flagKey("resource.suspended", "The CronJob is suspended."),
  flagKey("resource.ended", "The Job has ended."),
  internal(
    "list.uri",
    "string",
    "The address of the list a command was run from.",
  ),
  internal(
    "object.uri",
    "string",
    "The address of the object page a command was run from.",
  ),
  internal(
    "object.subject",
    "string",
    "The object an editor shows, as JSON of `resource/details`.",
  ),
  flagKey("object.filtered", "The object page's filter holds text."),
  internal(
    "resource.capability.*",
    "boolean",
    "What the person may do with the list's resource, by verb and subresource: `resource.capability.patch/scale`.",
  ),
  internal(
    "capability.*",
    "boolean",
    "What the person may do with any resource, by kubectl's name: `capability.create.jobs.batch`.",
  ),
  internal(
    "marked.capability.delete",
    "boolean",
    "The person may delete the list's marked rows.",
  ),
  ...MARK_KEYS,
];
