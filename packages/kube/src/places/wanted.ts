import { useEffect, useId } from "react";
import { useChanges, type Changes } from "@twigo/workbench";

/** A service that reads for the side bar only what a place source asks of it. */
export interface Asked<T> {
  readonly changes: Changes;
  want(owner: string, space: string, items: readonly T[]): void;
  release(owner: string): void;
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
