import {
  Archive,
  Box,
  Boxes,
  CalendarClock,
  ChartPie,
  CirclePlay,
  Copy,
  Cpu,
  Cylinder,
  Database,
  FileCog,
  Folder,
  Gauge,
  Globe,
  HardDrive,
  Hexagon,
  IdCard,
  KeyRound,
  Layers,
  Link,
  ListOrdered,
  Puzzle,
  Route,
  Ruler,
  Scale,
  Server,
  ShipWheel,
  ShieldCheck,
  ShieldHalf,
  Spline,
  TimerReset,
  Waypoints,
  Webhook,
  Zap,
  type LucideIcon,
} from "lucide-react";
import {
  isHelmList,
  type ExtensionPlace,
  type Gvr,
  type Resource,
} from "@twigo/protocol";

/** Lucide icons for the built-in kinds, by resource (ARCHITECTURE 4.9). */
export const KIND_ICONS: Readonly<Record<string, LucideIcon>> = {
  pods: Box,
  deployments: Layers,
  replicasets: Copy,
  statefulsets: Database,
  daemonsets: Boxes,
  jobs: CirclePlay,
  cronjobs: CalendarClock,
  horizontalpodautoscalers: Gauge,
  poddisruptionbudgets: Scale,
  resourcequotas: ChartPie,
  limitranges: Ruler,
  priorityclasses: ListOrdered,
  runtimeclasses: Cpu,
  mutatingwebhookconfigurations: Webhook,
  validatingwebhookconfigurations: Webhook,
  services: Waypoints,
  ingresses: Globe,
  ingressclasses: Route,
  endpointslices: Spline,
  networkpolicies: ShieldHalf,
  configmaps: FileCog,
  secrets: KeyRound,
  persistentvolumeclaims: HardDrive,
  persistentvolumes: Cylinder,
  storageclasses: Archive,
  nodes: Server,
  namespaces: Folder,
  serviceaccounts: IdCard,
  roles: ShieldCheck,
  clusterroles: ShieldCheck,
  rolebindings: Link,
  clusterrolebindings: Link,
  leases: TimerReset,
  events: Zap,
  customresourcedefinitions: Puzzle,
  helm: ShipWheel,
};

/** Custom resources, whose groups always hold a dot, get the generic icon. */
export function kindIcon(gvr: Gvr): LucideIcon {
  return KIND_ICONS[iconKey(gvr)] ?? Hexagon;
}

/** The key of `KIND_ICONS` for a resource; custom resources have none. */
export function iconKey(gvr: Gvr): string {
  if (isHelmList(gvr)) return "helm";
  return isBuiltIn(gvr) ? gvr.resource : "";
}

export const PODS: Gvr = { group: "", version: "v1", resource: "pods" };
/** Whether a resource is the pods one, whichever version of it is meant. */
export const isPods = ({ group, resource }: Gvr): boolean =>
  group === PODS.group && resource === PODS.resource;
export const NODES: Gvr = { group: "", version: "v1", resource: "nodes" };
export const DEPLOYMENTS: Gvr = {
  group: "apps",
  version: "v1",
  resource: "deployments",
};
export const EVENTS: Gvr = { group: "", version: "v1", resource: "events" };

/** A resource by its group and name, whichever version of it is meant: `apps/deployments`, `/pods`. */
export const kindKey = ({ group, resource }: Pick<Gvr, "group" | "resource">) =>
  `${group}/${resource}`;

/** True for the groups Kubernetes itself serves; a custom group holds a dot outside k8s.io. */
export function isBuiltIn(gvr: Pick<Gvr, "group">): boolean {
  return !gvr.group.includes(".") || gvr.group.endsWith(".k8s.io");
}

/**
 * Whether the API server answers for the kind itself, as for the Secrets that
 * Helm's releases are, and does not hand its requests to an API that can be
 * down alone, as metrics-server's.
 */
export const isServersOwn = (gvr: Gvr): boolean =>
  isHelmList(gvr) ||
  (isBuiltIn(gvr) && !/(^|\.)metrics\.k8s\.io$/.test(gvr.group));

/** The side bar's sections for built-in resources, by `group/resource`, after Lens's sidebar. */
const SECTIONS: readonly {
  id: string;
  title: string;
  resources: readonly string[];
}[] = [
  {
    id: "workloads",
    title: "Workloads",
    resources: [
      "/pods",
      "apps/deployments",
      "apps/daemonsets",
      "apps/statefulsets",
      "apps/replicasets",
      "batch/jobs",
      "batch/cronjobs",
    ],
  },
  {
    id: "config",
    title: "Config",
    resources: [
      "/configmaps",
      "/secrets",
      "/resourcequotas",
      "/limitranges",
      "autoscaling/horizontalpodautoscalers",
      "policy/poddisruptionbudgets",
      "scheduling.k8s.io/priorityclasses",
      "node.k8s.io/runtimeclasses",
      "coordination.k8s.io/leases",
      "admissionregistration.k8s.io/mutatingwebhookconfigurations",
      "admissionregistration.k8s.io/validatingwebhookconfigurations",
    ],
  },
  {
    id: "network",
    title: "Network",
    resources: [
      "/services",
      "discovery.k8s.io/endpointslices",
      "networking.k8s.io/ingresses",
      "networking.k8s.io/ingressclasses",
      "networking.k8s.io/networkpolicies",
    ],
  },
  {
    id: "storage",
    title: "Storage",
    resources: [
      "/persistentvolumeclaims",
      "/persistentvolumes",
      "storage.k8s.io/storageclasses",
    ],
  },
  {
    id: "access",
    title: "Access Control",
    resources: [
      "/serviceaccounts",
      "rbac.authorization.k8s.io/clusterroles",
      "rbac.authorization.k8s.io/roles",
      "rbac.authorization.k8s.io/clusterrolebindings",
      "rbac.authorization.k8s.io/rolebindings",
    ],
  },
  {
    id: "cluster",
    title: "Cluster",
    resources: [
      "/nodes",
      "/namespaces",
      "/events",
      "apiextensions.k8s.io/customresourcedefinitions",
    ],
  },
];

const SECTIONED: ReadonlySet<string> = new Set(
  SECTIONS.flatMap(({ resources }) => resources),
);

/** Whether a kind has its row in the built-in sections, which no extension moves or renames. */
export const isSectioned = (gvr: Pick<Gvr, "group" | "resource">): boolean =>
  SECTIONED.has(kindKey(gvr));

export interface Section<T> {
  /** A stable name: what a person folded is kept by it. */
  readonly id: string;
  readonly title: string;
  readonly items: readonly T[];
  /** Custom resources come in one section, a group per API group, as in Lens. */
  readonly groups: readonly Section<T>[];
}

/**
 * The side bar's sections: the captions of the extensions' `places`, in their
 * order, the built-in ones in Lens's order, then Custom Resources by API
 * group. Other built-in resources stay out of the side bar; quick access still
 * opens them. A place names no kind of the built-in sections.
 */
export function sections<T extends { readonly gvr: Gvr }>(
  resources: readonly T[],
  places: ReadonlyMap<string, ExtensionPlace>,
): Section<T>[] {
  const byKey = new Map(
    resources.map((resource) => [kindKey(resource.gvr), resource]),
  );
  const builtIn = SECTIONS.map(({ id, title, resources: keys }) => ({
    id,
    title,
    items: keys.flatMap((key) => byKey.get(key) ?? []),
    groups: [],
  }));
  const captions = new Map<string, T[]>();
  for (const [key, { group }] of places) {
    const resource = byKey.get(key);
    if (resource)
      captions.set(group, [...(captions.get(group) ?? []), resource]);
  }
  const custom = new Map<string, T[]>();
  for (const resource of resources) {
    if (isBuiltIn(resource.gvr) || places.has(kindKey(resource.gvr))) continue;
    custom.set(resource.gvr.group, [
      ...(custom.get(resource.gvr.group) ?? []),
      resource,
    ]);
  }
  const groups = [...custom.entries()]
    .sort(([a], [b]) => a.localeCompare(b))
    .map(([group, items]) => ({
      id: `custom:${group}`,
      title: group,
      items,
      groups: [],
    }));
  return [
    ...[...captions].map(([title, items]) => ({
      id: `extension:${title}`,
      title,
      items,
      groups: [],
    })),
    ...builtIn.filter((section) => section.items.length > 0),
    ...(groups.length > 0
      ? [{ id: "custom", title: "Custom Resources", items: [], groups }]
      : []),
  ];
}

const kindWords = (kind: string) =>
  kind.replace(/([a-z0-9])([A-Z])/g, "$1 $2").split(" ");

/** A title inside a sentence: lower case, but for Helm, a name. */
const inText = (title: string): string =>
  title.toLowerCase().replace(/^helm\b/, "Helm");

/** One object of a kind: `NetworkPolicy` → `network policy`. */
export const singularTitle = (kind: string): string =>
  inText(kindWords(kind).join(" "));

/**
 * Objects of a kind inside a sentence, `network policies`, in the kind's own
 * words whatever title an extension gives it: one and many are then named alike.
 */
export const inWords = (
  { kind, gvr }: Pick<Resource, "kind" | "gvr">,
  count?: number,
): string =>
  count === 1 ? singularTitle(kind) : inText(pluralTitle(kind, gvr.resource));

/** The plural resource a kind is likely served as, for one that no cluster has said. */
export function likelyResource(kind: string): string {
  const name = kind.toLowerCase();
  if (/(s|x|z|ch|sh)$/.test(name)) return `${name}es`;
  return /[^aeiou]y$/.test(name) ? `${name.slice(0, -1)}ies` : `${name}s`;
}

/**
 * A list's title from its kind's words and its resource, the plural that
 * discovery gives: `NetworkPolicy` + `networkpolicies` → `Network Policies`.
 * A kind that is plural already stays whole where its resource names only its
 * first words: `PodMetrics` + `pods` → `Pod Metrics`.
 */
export function pluralTitle(kind: string, resource: string): string {
  const words = kindWords(kind);
  const last = words.pop() ?? "";
  const prefix = words.join("").toLowerCase();
  const leaves = resource.startsWith(prefix)
    ? resource.slice(prefix.length)
    : undefined;
  const plural =
    leaves === undefined
      ? `${last}s`
      : leaves.startsWith(last.charAt(0).toLowerCase())
        ? leaves
        : last;
  return [...words, plural.charAt(0).toUpperCase() + plural.slice(1)].join(" ");
}
