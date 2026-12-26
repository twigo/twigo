import {
  isHelmList,
  toIpcError,
  type ClusterVersion,
  type Discovered,
  type Gvr,
  type IpcError,
  type Resource,
} from "@twigo/protocol";
import { useEffect } from "react";
import { HELM_RESOURCE } from "./helm/status";
import { Changes, useChanges, type Workbench } from "@twigo/workbench";

export type Loaded<T> =
  | { readonly state: "loading" }
  | {
      readonly state: "ready";
      readonly value: T;
      /** Why a later try failed, while the value is the last that came. */
      readonly failure?: IpcError;
    }
  | { readonly state: "failed"; readonly error: IpcError };

/** How long the active space's cluster may take to answer before it is said to be waited for. */
const SLOW_MS = 2000;

/**
 * The resources of the active space, as Rust follows them (ARCHITECTURE
 * 3.6), and its cluster's version. A space shown again keeps its last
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
  /** The version each space's cluster said, none while it is asked. */
  readonly #versions = new Map<string, { value?: ClusterVersion }>();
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
    workbench.spaces.onClose((space) => {
      this.#versions.delete(space);
    });
    // Rust looks again for a plugin the person has just trusted only after a
    // pause; a new follow, whatever the last answer was, ends it.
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

  /** Whether the space is the active one, and its cluster takes its time to answer since it became so. */
  slow(space: string): boolean {
    return this.#slow === space;
  }

  /** Tells `listener` each space whose context has come to reach another cluster, so that what the one before said goes. */
  onMoved(listener: (space: string) => void): () => void {
    this.#moved.add(listener);
    return () => {
      this.#moved.delete(listener);
    };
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

  /** The Kubernetes version of the space's cluster, which is asked once it has answered. */
  version(space: string): ClusterVersion | undefined {
    return this.#versions.get(space)?.value;
  }

  /** Asks for the version of a cluster that has answered and not said it yet. */
  askVersion(space: string): void {
    const [context, ...more] = this.workbench.spaces.get(space)?.contexts ?? [];
    if (
      context === undefined ||
      more.length > 0 ||
      this.get(space).state !== "ready" ||
      this.#versions.has(space)
    )
      return;
    const version: { value?: ClusterVersion } = {};
    this.#versions.set(space, version);
    this.workbench.backend.invoke("cluster_version", context).then(
      (value) => {
        version.value = value;
        this.changes.emit();
      },
      () => {
        if (this.#versions.get(space) === version) this.#versions.delete(space);
      },
    );
  }

  #follow(space: string | undefined): void {
    if (space === this.#space) return;
    this.#space = space;
    this.#wait(space);
    if (space !== undefined) this.#watch(space);
  }

  /** Counts from now how long the cluster of `space` takes to answer, or with none counts no more. */
  #wait(space: string | undefined): void {
    clearTimeout(this.#slowing);
    this.#slowing = undefined;
    this.#slow = undefined;
    if (space === undefined) return;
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
        this.#versions.delete(space);
        for (const moved of this.#moved) moved(space);
      }
    }
    switch (discovered.state) {
      case "pending": {
        if (this.#clusters.get(space) !== discovered.cluster) {
          this.#spaces.delete(space);
          this.#clusters.delete(space);
          break;
        }
        // The same cluster is asked anew, so why it failed before goes.
        const last = this.#spaces.get(space);
        if (last?.state !== "ready" || !last.failure) return;
        this.#spaces.set(space, { state: "ready", value: last.value });
        break;
      }
      case "ready":
        this.#spaces.set(space, {
          state: "ready",
          value: discovered.resources,
        });
        this.#clusters.set(space, discovered.cluster);
        this.askVersion(space);
        break;
      case "failed": {
        const error = toIpcError(discovered.error);
        const last = this.#spaces.get(space);
        if (last?.state === "ready") {
          this.#spaces.set(space, { ...last, failure: error });
        } else {
          this.#spaces.set(space, { state: "failed", error });
          this.#clusters.delete(space);
        }
        break;
      }
    }
    if (space === this.#space) {
      if (discovered.state !== "pending") this.#wait(undefined);
      else if (this.#slowing === undefined) this.#wait(space);
    }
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

/** The Kubernetes version of a space's cluster, once it has said it; a view that comes to show one that failed asks again. */
export function useClusterVersion(
  discovery: Discovery,
  space: string | undefined,
): ClusterVersion | undefined {
  useChanges(discovery.changes);
  useEffect(() => {
    if (space !== undefined) discovery.askVersion(space);
  }, [discovery, space]);
  return space === undefined ? undefined : discovery.version(space);
}
