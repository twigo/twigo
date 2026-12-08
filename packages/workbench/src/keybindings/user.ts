import type {
  Backend,
  ErrorCode,
  FileVersion,
  KeybindingsFile,
  TextSpan,
  UserRule,
} from "@twigo/protocol";
import { Changes } from "../changes";
import type { ErrorLike } from "../errors";
import type { Problems } from "../problems/service";
import { Watch } from "../watch";
import type { KeybindingProblemCode } from "./problems";
import type { KeybindingRule, KeybindingRemoval } from "./rules";
import type { Keybindings, KeybindingSource } from "./service";

/** Something wrong in the text of `keybindings.json`, at the span it is about. */
export interface LocatedProblem {
  readonly span: TextSpan;
  readonly code: ErrorCode;
  readonly message: string;
}

const PROBLEMS = "keybindings.json";

/**
 * The person's `keybindings.json` as a source of rules at the user's weight
 * (ARCHITECTURE 5.2). Rust sends the rules whose shape it could read, each
 * with the place of its parts; the keybinding service checks the keys, the
 * commands and the `when`s, which only the webview knows, and leaves out
 * what it cannot take. While the file cannot be read the rules last read
 * stay. What is wrong goes to {@link Problems} as one problem of the file, and
 * to the editor of the file, by place, as long as its text is the version
 * they are about.
 */
export class UserKeybindings {
  readonly changes = new Changes();
  readonly #source: KeybindingSource;
  #rules: readonly UserRule[] = [];
  #file: KeybindingsFile | undefined;

  constructor(
    private readonly backend: Backend,
    private readonly keybindings: Keybindings,
    private readonly problems: Problems,
  ) {
    this.#source = keybindings.register("user", []);
    keybindings.problemsChanged.subscribe(() => {
      this.#publish();
    });
  }

  /** Follows the file: Rust sends its rules at once and again at each change of its text. */
  async watch(): Promise<void> {
    const watch = new Watch<null, KeybindingsFile>(
      (on) => this.backend.subscribe("keybindings_watch", null, on),
      (file) => {
        this.#take(file);
      },
    );
    const { early } = await watch.start();
    const latest = early[early.length - 1];
    if (latest) this.#take(latest);
  }

  /** What is wrong in the file's text at `version`; none for any other, whose places they are not. */
  located(version: FileVersion | null): readonly LocatedProblem[] {
    const file = this.#file;
    return file?.version === version ? this.#located(file) : [];
  }

  #take(file: KeybindingsFile): void {
    this.#file = file;
    if (!unreadable(file)) {
      this.#rules = file.rules;
      this.keybindings.replace(this.#source, file.rules.map(written));
    }
    this.#publish();
  }

  #located(file: KeybindingsFile): readonly LocatedProblem[] {
    const { problems } = file;
    if (unreadable(file)) return problems;
    return [
      ...problems,
      ...this.keybindings
        .problems(this.#source)
        .flatMap(({ place, code, message }) => {
          const rule =
            typeof place === "number" ? this.#rules[place] : undefined;
          return rule ? [{ span: spanOf(rule, code), code, message }] : [];
        }),
    ];
  }

  #publish(): void {
    const file = this.#file;
    this.problems.setLocal(
      PROBLEMS,
      file ? notice(file, this.#located(file)) : [],
    );
    this.changes.emit();
  }
}

function unreadable({ problems }: KeybindingsFile): boolean {
  return problems.some(({ code }) => code === "keybindings.unreadable");
}

function isRemoval(command: string): command is `-${string}` {
  return command.startsWith("-");
}

/** A rule as the keybinding service takes it, with its index in the file's list as the place its problems name. */
function written(
  { command, key, when, args }: UserRule,
  place: number,
): KeybindingRule | KeybindingRemoval {
  const common = { place, ...(when && { when: when.value }) };
  if (isRemoval(command.value)) {
    return {
      ...common,
      command: command.value,
      ...(key && { key: key.value }),
    };
  }
  if (!key) throw new Error("Rust sent a rule that binds no key");
  return {
    ...common,
    command: command.value,
    key: key.value,
    ...(args !== null && { args }),
  };
}

function spanOf(rule: UserRule, code: KeybindingProblemCode): TextSpan {
  switch (code) {
    case "keybindings.key-invalid":
    case "keybindings.key-unmapped":
      return (rule.key ?? rule).span;
    case "keybindings.when-invalid":
    case "keybindings.unknown-context-key":
      return (rule.when ?? rule).span;
    case "keybindings.unknown-command":
      return rule.command.span;
  }
}

/** The file's problems as the one notice they come to: that it cannot be read, or how many of its rules are left out. */
function notice(
  file: KeybindingsFile,
  located: readonly LocatedProblem[],
): readonly ErrorLike[] {
  if (unreadable(file)) {
    return [
      {
        code: "keybindings.unreadable",
        message:
          "Twigo cannot read keybindings.json, so it keeps the rules it last read, or none, until it can.",
      },
    ];
  }
  const count = located.length;
  if (count === 0) return [];
  return [
    {
      code: "keybindings.invalid",
      message: `keybindings.json has ${String(count)} ${count === 1 ? "problem" : "problems"}, and Twigo leaves out the ${count === 1 ? "rule" : "rules"} they name: the others apply.`,
    },
  ];
}
