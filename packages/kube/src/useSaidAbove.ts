import {
  isClusterFailure,
  useClusterLine,
  type ErrorLike,
} from "@twigo/workbench";

/** Whether a line over the view says what `error` says, where one is on screen. */
export function useSaidAbove(error: ErrorLike | null | undefined): boolean {
  const lined = useClusterLine();
  return lined && !!error && isClusterFailure(error.code);
}
