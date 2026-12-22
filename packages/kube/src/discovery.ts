import {
  isHelmList,
  toIpcError,
  type ClusterVersion,
  type Discovered,
  type Gvr,
  type IpcError,
  type Resource,
} from "@twigo/protocol";
import { useEffect, useState } from "react";
import { HELM_RESOURCE } from "./helm/status";
import {
  Changes,
  useChanges,
  useWorkbench,
  type Workbench,
} from "@twigo/workbench";

export type Loaded<T> =
  | { readonly state: "loading" }
  | { readonly state: "ready"; readonly value: T }
  | { readonly state: "failed"; readonly error: IpcError };

/** How long a cluster may take to answer first before it is said to be waited for. */
const SLOW_MS = 2000;

/**
 * The resources of the active space, as Rust follows them (ARCHITECTURE
 * 3.6), and each context's version. A space shown again keeps its last
 * resources, so it shows at once, while the cluster its context reaches is
 * still theirs, which Rust tells before it asks the cluster for its
 * discovery.
 */
export class Discovery {
  readonly changes = new Changes();
  readonly #spaces = new Map<string, Loaded<readonly Resource[]>>();
  /** The cluster each space's resources came from. */
  readonly #clusters = new Map<string, string>();
  /** The cluster each space's context reached last, whatever became of its resources. */
  readonly #reached = new Map<string, string>();
  readonly #moved = new Set<(space: string) => void>();
  readonly #versions = new Map<string, Promise<ClusterVersion>>();
  #moves = 0;
  #space: string | undefined;
  /** The active space, once its cluster is slow to answer. */
  #slow: string | undefined;
  #slowing: ReturnType<typeof setTimeout> | undefined;
  #ready: number;
  /**
   * The last watch asked for, which the next waits on: Rust keeps one
   * follower per page, that of the follow that took its turn last, and two
   * watches in flight may take their turns in either order, so the next is
   * sent only once the one before has answered.
   */
  #watching: Promise<void> = Promise.resolve();

  constructor(
    private readonly workbench: Pick<Workbench, "backend" | "spaces"> & {
      readonly credentials: Pick<Workbench["credentials"], "changes" | "ready">;
    },
  ) {
    this.#ready = workbench.credentials.ready;
    workbench.spaces.changes.subscribe(() => {
      this.#follow(workbench.spaces.active?.id);
    });
    // Rust stops following the discovery whose credential failed until the
    // context's kubeconfig entry changes; so the space is followed again
    // once a credential comes, whatever the last answer was.
    workbench.credentials.changes.subscribe(() => {
      const { ready } = workbench.credentials;
      if (ready === this.#ready) return;
      this.#ready = ready;
      if (this.#space !== undefined) this.#watch(this.#space);
    });
    this.#follow(workbench.spaces.active?.id);
  }

  get(space: string): Loaded<readonly Resource[]> {
    return this.#spaces.get(space) ?? { state: "loading" };
  }

  /** Whether the space's resources came, or why not; undefined until Rust answered. */
  last(space: string): Loaded<readonly Resource[]> | undefined {
    return this.#spaces.get(space);
  }

  /** Whether the active space's cluster has not answered yet, and has taken its time. */
  slow(space: string): boolean {
    return this.#slow === space && !this.#spaces.has(space);
  }

  /** Tells `listener` each space whose context has come to reach another cluster, so that what the one before said goes. */
  onMoved(listener: (space: string) => void): () => void {
    this.#moved.add(listener);
    return () => {
      this.#moved.delete(listener);
    };
  }

  /** How many times a context came to reach another cluster, whose version is asked anew. */
  get moves(): number {
    return this.#moves;
  }

  /** The space's resources once they come, or why they did not. */
  resources(space: string): Promise<readonly Resource[]> {
    return new Promise((resolve, reject) => {
      const settle = () => {
        const loaded = this.get(space);
        if (loaded.state === "loading") return;
        unsubscribe();
        if (loaded.state === "ready") resolve(loaded.value);
        else reject(loaded.error);
      };
      const unsubscribe = this.changes.subscribe(settle);
      settle();
    });
  }

  /** The Kubernetes version of the cluster a context reaches, asked once. */
  version(context: string): Promise<ClusterVersion> {
    let pending = this.#versions.get(context);
    if (!pending) {
      pending = this.workbench.backend.invoke("cluster_version", context);
      pending.catch(() => this.#versions.delete(context));
      this.#versions.set(context, pending);
    }
    return pending;
  }

  #follow(space: string | undefined): void {
    if (space === this.#space) return;
    this.#space = space;
    this.#time();
    if (space !== undefined) this.#watch(space);
  }

  /** Counts from now how long the active space's cluster takes to answer, unless it has. */
  #time(): void {
    clearTimeout(this.#slowing);
    this.#slow = undefined;
    const space = this.#space;
    if (space === undefined || this.#spaces.has(space)) return;
    this.#slowing = setTimeout(() => {
      this.#slow = space;
      this.changes.emit();
    }, SLOW_MS);
  }

  #watch(space: string): void {
    this.#watching = this.#watching.then(async () => {
      if (space !== this.#space) return;
      try {
        await this.workbench.backend.subscribe(
          "resources_watch",
          space,
          (next) => {
            this.#set(space, next);
          },
        );
      } catch (error: unknown) {
        this.#set(space, { state: "failed", error: toIpcError(error) });
      }
    });
  }

  #set(space: string, discovered: Discovered): void {
    if (discovered.state !== "failed") {
      const { cluster } = discovered;
      const before = this.#reached.get(space);
      this.#reached.set(space, cluster);
      if (before !== undefined && before !== cluster) {
        this.#moves++;
        for (const context of this.workbench.spaces.get(space)?.contexts ?? [])
          this.#versions.delete(context);
        for (const moved of this.#moved) moved(space);
      }
    }
    switch (discovered.state) {
      case "pending":
        if (this.#clusters.get(space) === discovered.cluster) return;
        this.#spaces.delete(space);
        this.#clusters.delete(space);
        break;
      case "ready":
        this.#spaces.set(space, {
          state: "ready",
          value: discovered.resources,
        });
        this.#clusters.set(space, discovered.cluster);
        break;
      case "failed":
        this.#spaces.set(space, {
          state: "failed",
          error: toIpcError(discovered.error),
        });
        this.#clusters.delete(space);
        break;
    }
    if (space === this.#space) this.#time();
    this.changes.emit();
  }
}

export function useResources(
  discovery: Discovery,
  space: string,
): Loaded<readonly Resource[]> {
  useChanges(discovery.changes);
  return discovery.get(space);
}

/** Whether the resource has a `status` subresource, which the engine owns: false until discovery says. */
export function hasStatusSubresource(
  resources: Loaded<readonly Resource[]>,
  gvr: Gvr | undefined,
): boolean {
  return (
    gvr !== undefined &&
    resources.state === "ready" &&
    (resources.value
      .find((resource) => sameGvr(resource.gvr, gvr))
      ?.subresources.includes("status") ??
      false)
  );
}

export function sameGvr(a: Gvr, b: Gvr): boolean {
  return (
    a.group === b.group && a.version === b.version && a.resource === b.resource
  );
}

/**
 * Discovery names each group's preferred version; a list of another
 * version that the cluster serves has the same kind and scope.
 */
export function servedAs(
  resources: readonly Resource[],
  gvr: Gvr,
): Resource | undefined {
  if (isHelmList(gvr)) return HELM_RESOURCE;
  return (
    resources.find((candidate) => sameGvr(candidate.gvr, gvr)) ??
    resources.find(
      (candidate) =>
        candidate.gvr.group === gvr.group &&
        candidate.gvr.resource === gvr.resource,
    )
  );
}

/** A context's Kubernetes version once Rust answers, asked again once its credential comes or it reaches another cluster. */
export function useClusterVersion(
  discovery: Discovery,
  context: string | undefined,
): ClusterVersion | undefined {
  const { credentials } = useWorkbench();
  useChanges(credentials.changes);
  useChanges(discovery.changes);
  const { ready } = credentials;
  const { moves } = discovery;
  const [version, setVersion] = useState<{
    context: string;
    moves: number;
    value: ClusterVersion;
  }>();
  useEffect(() => {
    if (!context) return;
    let live = true;
    discovery.version(context).then(
      (value) => {
        if (live) setVersion({ context, moves, value });
      },
      () => undefined,
    );
    return () => {
      live = false;
    };
  }, [discovery, context, ready, moves]);
  return version?.context === context && version?.moves === moves
    ? version.value
    : undefined;
}
