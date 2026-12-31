import type { ContextKeyDescriptor } from "@twigo/workbench";
import { MARK_KEYS } from "./rollout/keys";

const internal = (key: string, description: string): ContextKeyDescriptor => ({
  key,
  description,
  internal: true,
});

/** The context keys of kube's lists, pages and capabilities (ARCHITECTURE 5.1). */
export const KUBE_KEYS: readonly ContextKeyDescriptor[] = [
  {
    key: "detailsOpen",
    description: "The details of the list's selected row are open.",
  },
  { key: "listMarked", description: "The list has marked rows." },
  { key: "resource.selected", description: "The list has a selected row." },
  {
    key: "resource.logs",
    description: "The list's resource, or the selected workload's, has logs.",
  },
  {
    key: "resource.shell",
    description:
      "The list's resource, or the selected workload's, can open a shell.",
  },
  {
    key: "resource.forward",
    description:
      "The list's resource, or the selected workload's, can be forwarded.",
  },
  {
    key: "resource.group",
    description:
      "The API group of the list's resource, or of the selected workload's; empty for the core group.",
  },
  {
    key: "resource.kind",
    description:
      "The kind of the list's resource, or of the selected workload's: `Pod`, `Deployment`.",
  },
  {
    key: "resource.namespaced",
    description:
      "The list's resource, or the selected workload's, lives in namespaces.",
  },
  {
    key: "resource.scalable",
    description:
      "The list's resource, or the selected workload's, has a scale subresource.",
  },
  {
    key: "resource.statusServed",
    description:
      "The list's resource, or the selected workload's, has a status subresource.",
  },
  {
    key: "resource.noContainerRuns",
    description: "None of the object's containers runs.",
  },
  { key: "resource.cordoned", description: "The node is cordoned." },
  { key: "resource.suspended", description: "The CronJob is suspended." },
  { key: "resource.ended", description: "The Job has ended." },
  internal("list.uri", "The address of the list a command was run from."),
  internal(
    "object.uri",
    "The address of the object page a command was run from.",
  ),
  internal(
    "object.subject",
    "The object an editor shows, as JSON of `resource/details`.",
  ),
  {
    key: "object.filtered",
    description: "The object page's filter holds text.",
  },
  internal(
    "resource.actions",
    "The actions of extensions that an object's page says hold now, as `;extension/name;`.",
  ),
  internal(
    "resource.capability.*",
    "What the person may do with the list's resource, by verb and subresource: `resource.capability.patch/scale`.",
  ),
  internal(
    "capability.*",
    "What the person may do with any resource, by kubectl's name: `capability.create.jobs.batch`.",
  ),
  internal(
    "cluster.streamNeedsCreate",
    "The cluster's release asks create of a shell, an attach and a forward as well as get, as Kubernetes 1.35 and later do.",
  ),
  internal("marked.group", "The API group of the list's marked rows."),
  internal("marked.kind", "The kind of the list's marked rows."),
  internal(
    "marked.statusServed",
    "The kind of the list's marked rows has a status subresource.",
  ),
  internal(
    "marked.resource.capability.*",
    "What the person may do with every one of the list's marked rows: `marked.resource.capability.delete`.",
  ),
  internal(
    "marked.capability.*",
    "What the person may do with any resource wherever a marked row is: `marked.capability.create.jobs.batch`.",
  ),
  ...MARK_KEYS,
];
