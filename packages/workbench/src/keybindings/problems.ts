import type { ErrorCode } from "@twigo/protocol";

/** The codes of the contract's `keybindings.*` family that the webview answers for a rule of `keybindings.json` (ARCHITECTURE 5.2). */
export type KeybindingProblemCode = Extract<
  ErrorCode,
  | "keybindings.unknown-command"
  | "keybindings.key-invalid"
  | "keybindings.key-unmapped"
  | "keybindings.when-invalid"
  | "keybindings.unknown-context-key"
>;

/** A rule the service could not take, with the place its writer gave it. */
export interface KeybindingProblem {
  readonly place: unknown;
  readonly code: KeybindingProblemCode;
  /** In words that name no text of the rule. */
  readonly message: string;
}
