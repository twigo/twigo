import { useEffect, useId } from "react";
import { Changes, useChanges, type Workbench } from "@twigo/workbench";

export type Host = Pick<
  Workbench,
  "backend" | "frames" | "spaces" | "sideBar" | "credentials"
>;

/**
 * A service that reads for the side bar only what a place source asks of it,
 * of the active space and while the side bar shows.
 */
export abstract class Asked<T> {
  readonly changes = new Changes();
  readonly #wanted = new Map<
    string,
    { readonly space: string; readonly items: readonly T[] }
  >();
  #ready: number;

  constructor(protected readonly workbench: Host) {
    const { sideBar, spaces, credentials } = workbench;
    this.#ready = credentials.ready;
    const sync = () => {
      this.sync();
    };
    // A space or a scope that changed comes with the next ask of a source.
    sideBar.changes.subscribe(sync);
    document.addEventListener("visibilitychange", sync);
    spaces.onClose((space) => {
      this.forget(space);
      this.sync();
    });
    credentials.changes.subscribe(() => {
      if (credentials.ready === this.#ready) return;
      this.#ready = credentials.ready;
      this.renew();
      this.sync();
    });
  }

  want(owner: string, space: string, items: readonly T[]): void {
    this.#wanted.set(owner, { space, items });
    this.sync();
  }

  release(owner: string): void {
    this.#wanted.delete(owner);
    this.sync();
  }

  /** Drops what a space's cluster said, as it is closed or its context reaches another cluster. */
  abstract forget(space: string): void;

  /** Drops what was refused, since a credential that came may read it. */
  protected abstract renew(): void;

  /** Reads what is asked now, and no more. */
  protected abstract sync(): void;

  /** The active space and what is asked of it, none while the side bar is hidden. */
  protected get asked():
    { readonly space: string; readonly items: readonly T[] } | undefined {
    const { sideBar, spaces } = this.workbench;
    const space = sideBar.shown ? spaces.active?.id : undefined;
    if (space === undefined) return undefined;
    const wanted = [...this.#wanted.values()];
    return {
      space,
      items: wanted
        .filter((each) => each.space === space)
        .flatMap(({ items }) => items),
    };
  }
}

/** The map a space has in `maps`, made where it has none. */
export function mapOf<T>(
  maps: Map<string, Map<string, T>>,
  space: string,
): Map<string, T> {
  let map = maps.get(space);
  if (!map) maps.set(space, (map = new Map<string, T>()));
  return map;
}

/** Asks `service` for `items` of a space while the caller is mounted, and renders again as answers come. */
export function useWanted<T>(
  service: Asked<T>,
  space: string,
  items: readonly T[],
): void {
  const owner = useId();
  useChanges(service.changes);
  useEffect(
    () => () => {
      service.release(owner);
    },
    [service, owner],
  );
  useEffect(() => {
    service.want(owner, space, items);
  });
}
