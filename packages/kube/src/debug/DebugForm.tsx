import { useId, type ReactNode, type RefCallback } from "react";
import { ChevronDown } from "lucide-react";
import type { DebugContainer, DebugRights } from "@twigo/protocol";
import {
  ActionDropdown,
  Button,
  Callout,
  Segmented,
  TriggerButton,
  type SegmentedItem,
} from "@twigo/ui";
import type { DebugTab } from "./tabs";

const RIGHTS: readonly SegmentedItem<DebugRights>[] = [
  { value: "same", label: "Same as the container" },
  { value: "root", label: "Root" },
];

function rightsHint(
  rights: DebugRights,
  { steady, userKnown }: Pick<DebugContainer, "steady" | "userKnown">,
): string {
  if (rights === "same") {
    return userKnown
      ? `The container's own user and limits${steady ? ", usually enough to read its files" : ""}.`
      : `The container's own limits. Its user is not known, so the image's own user runs${steady ? ", which may not read its files" : ""}.`;
  }
  return `${steady ? "Reads the files of any user. " : ""}A namespace with the baseline or restricted level refuses it.`;
}

/** A row of the form: what is chosen, the control, and what the choice means, which goes under the control where the two do not fit. */
function Row({
  label,
  hint,
  children,
}: {
  label: ReactNode;
  hint: string;
  children: ReactNode;
}) {
  return (
    <div className="grid grid-cols-[5rem_minmax(0,1fr)] gap-x-3">
      <div className="text-label leading-6.5 text-support">{label}</div>
      <div className="flex min-w-0 flex-wrap items-center gap-x-3 gap-y-1">
        {children}
        <span className="min-w-56 flex-1 text-xs text-support">{hint}</span>
      </div>
    </div>
  );
}

/**
 * What a debug container asks before it is added: the container it looks
 * into, its image and its rights. The image takes the focus, so Enter starts
 * with what is there and typing replaces it.
 */
export function DebugForm({
  tab,
  field,
  onStart,
}: {
  tab: DebugTab;
  field: RefCallback<HTMLInputElement>;
  onStart: () => void;
}) {
  const image = useId();
  const { choice, refusal } = tab;
  const containers =
    tab.found?.state === "ready" ? tab.found.containers : undefined;
  const into = containers?.find(({ name }) => name === choice.container);
  const { steady, userKnown } = into ?? { steady: true, userKnown: true };
  return (
    <form
      className="grid max-w-3xl gap-2.5 px-3.5 py-3"
      onSubmit={(event) => {
        event.preventDefault();
        onStart();
      }}
    >
      {refusal && (
        <Callout
          tone={refusal.tone === "error" ? "error" : "warn"}
          title={refusal.title}
        >
          {refusal.detail !== undefined && (
            <p className="text-xs break-words text-content select-text">
              {refusal.detail}
            </p>
          )}
        </Callout>
      )}
      <Row
        label="Container"
        hint={
          steady
            ? "The shell sees its processes, and its files where the rights allow."
            : "It does not stay up, so the shell gets its variables and volumes, not its files."
        }
      >
        {containers?.length === 1 ? (
          <span className="px-2 text-xs leading-6.5 text-content">
            {choice.container}
          </span>
        ) : (
          <ActionDropdown
            label="Container"
            choice={choice.container}
            align="start"
            actions={[
              (containers ?? []).map(({ name }) => ({
                id: name,
                label: name,
                checked: name === choice.container,
                run: () => {
                  tab.choose({ container: name });
                },
              })),
            ]}
          >
            <TriggerButton>
              <span className="max-w-72 truncate">{choice.container}</span>
              <ChevronDown aria-hidden className="size-3 text-support" />
            </TriggerButton>
          </ActionDropdown>
        )}
      </Row>
      <Row
        label={<label htmlFor={image}>Image</label>}
        hint="Any image with a shell. The cluster pulls it."
      >
        <input
          ref={field}
          id={image}
          value={choice.image}
          autoComplete="off"
          autoCorrect="off"
          spellCheck={false}
          onFocus={(event) => {
            event.target.select();
          }}
          onChange={(event) => {
            tab.choose({ image: event.target.value });
          }}
          className="h-6.5 w-72 rounded-md bg-well px-2 font-mono text-xs outline-none hover:bg-well-hover focus:shadow-[inset_0_0_0_1px_var(--ring)]"
        />
      </Row>
      <Row
        label="Rights"
        hint={rightsHint(choice.rights, { steady, userKnown })}
      >
        <Segmented<DebugRights>
          label="Rights"
          items={RIGHTS}
          value={choice.rights}
          onChange={(value) => {
            tab.choose({ rights: value });
          }}
        />
      </Row>
      <div className="grid grid-cols-[5rem_minmax(0,1fr)] gap-x-3 pt-0.5">
        <div className="col-start-2 flex flex-wrap items-center gap-x-3 gap-y-1">
          <Button
            type="submit"
            size="sm"
            variant="brand"
            isLoading={tab.planning}
            disabled={!into || choice.image.trim() === ""}
          >
            Start
          </Button>
          <span className="text-xs text-support">
            It ends when this tab closes. The pod lists it as ended until the
            pod is deleted.
          </span>
        </div>
      </div>
    </form>
  );
}
