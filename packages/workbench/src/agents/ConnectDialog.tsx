import { useState } from "react";
import { Plug } from "lucide-react";
import type { McpSnippet } from "@twigo/protocol";
import { Button, ConfirmDialog, Segmented, TabBar } from "@twigo/ui";
import type { ErrorLike } from "../errors";
import { ErrorMessage } from "../ErrorMessage";
import { useChanges, useReturnFocus, useWorkbench } from "../react";
import type { Made } from "./service";

/** A snippet's agent name starts with the name picked here. */
const AGENTS = [
  "Claude Code",
  "Cursor",
  "VS Code",
  "Codex",
  "Gemini CLI",
  "Zed",
] as const;

const ID_WORDS =
  "The id in the snippet is what Twigo grants to. Any program running as you can present it, so a grant holds against nothing that runs as you.";

export function ConnectDialog() {
  const { agents } = useWorkbench();
  useChanges(agents.changes);
  const { connecting } = agents;
  if (!connecting) return null;
  return connecting.made ? (
    <Snippets made={connecting.made} />
  ) : (
    <Naming busy={connecting.busy} failure={connecting.failure} />
  );
}

function Naming({
  busy,
  failure,
}: {
  busy: boolean;
  failure: ErrorLike | undefined;
}) {
  const { agents } = useWorkbench();
  const returnFocus = useReturnFocus(true);
  const [agent, setAgent] = useState<(typeof AGENTS)[number]>(AGENTS[0]);
  const [typed, setTyped] = useState<string | undefined>();
  const [empty, setEmpty] = useState(false);
  const label = typed ?? agent;
  const error = failure ? (
    <ErrorMessage error={failure} />
  ) : empty ? (
    "Give the agent a name."
  ) : undefined;
  return (
    <ConfirmDialog
      question="Connect an agent to Twigo?"
      consequences={[
        "Twigo makes an id for it, which the agent's command carries. It reads nothing until you grant it a context.",
      ]}
      busy={busy}
      {...(error && { error })}
      choices={[
        {
          label: "Connect",
          icon: Plug,
          onSelect: () => {
            if (label.trim() === "") {
              setEmpty(true);
              return;
            }
            void agents.connectAs(label.trim(), agent);
          },
        },
      ]}
      onCancel={() => {
        agents.closeConnect();
      }}
      onCloseAutoFocus={returnFocus}
    >
      <div className="grid gap-2">
        <Segmented<(typeof AGENTS)[number]>
          label="Agent"
          value={agent}
          onChange={setAgent}
          items={AGENTS.map((value) => ({ value, label: value }))}
        />
        <label className="grid gap-1.5">
          Name
          <input
            value={label}
            autoComplete="off"
            spellCheck={false}
            onChange={(event) => {
              setTyped(event.target.value);
              setEmpty(false);
            }}
            className="h-7 rounded-md bg-well px-2 text-xs outline-none hover:bg-well-hover focus:shadow-[inset_0_0_0_1px_var(--ring)]"
          />
        </label>
      </div>
    </ConfirmDialog>
  );
}

function Snippets({ made }: { made: Made }) {
  const { agents } = useWorkbench();
  const returnFocus = useReturnFocus(true);
  const first =
    made.snippets.find((snippet) => snippet.agent.startsWith(made.agent)) ??
    made.snippets[0];
  const [shown, setShown] = useState(first?.agent);
  const snippet = made.snippets.find((each) => each.agent === shown) ?? first;
  return (
    <ConfirmDialog
      wide
      question={`${made.label} is ready to connect`}
      consequences={[ID_WORDS]}
      choices={[]}
      cancel="Close"
      onCancel={() => {
        agents.closeConnect();
      }}
      onCloseAutoFocus={returnFocus}
    >
      {snippet && (
        <div className="grid gap-1">
          <TabBar
            label="Agent"
            tabs={made.snippets.map(({ agent }) => ({
              value: agent,
              label: agent,
            }))}
            value={snippet.agent}
            onChange={setShown}
            className="-mx-1.5"
          />
          <SnippetPanel key={snippet.agent} snippet={snippet} />
        </div>
      )}
    </ConfirmDialog>
  );
}

function SnippetPanel({ snippet }: { snippet: McpSnippet }) {
  const [result, setResult] = useState<"idle" | "copied" | "failed">("idle");
  return (
    <div role="tabpanel" aria-label={snippet.agent} className="grid gap-2">
      <p className="text-support">
        {snippet.place.kind === "terminal"
          ? "Run this once in a terminal."
          : `Add this to ${snippet.place.path}, merged with what the file holds.`}
      </p>
      <pre className="max-h-[220px] overflow-y-auto rounded-lg bg-row-active p-2 font-mono text-2xs leading-[18px] break-all whitespace-pre-wrap text-content select-text">
        {snippet.text}
      </pre>
      <div className="flex justify-end">
        <Button
          type="button"
          size="sm"
          variant="outline"
          onClick={() => {
            navigator.clipboard.writeText(snippet.text).then(
              () => {
                setResult("copied");
              },
              () => {
                setResult("failed");
              },
            );
          }}
        >
          {result === "copied"
            ? "Copied"
            : result === "failed"
              ? "Could not copy"
              : "Copy"}
        </Button>
      </div>
    </div>
  );
}
