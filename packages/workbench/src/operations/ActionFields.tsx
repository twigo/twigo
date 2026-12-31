import { useId, useState } from "react";
import { ChevronDown } from "lucide-react";
import type { FormField, FormInput, FormOption } from "@twigo/protocol";
import {
  ActionDropdown,
  cn,
  SearchField,
  Segmented,
  TriggerButton,
} from "@twigo/ui";
import { filtered } from "../quickaccess/providers";

/** How many options, of how many letters at most, stand side by side. */
const SEGMENTS = 4;
const SEGMENT_LETTERS = 16;
/** Past how many options a list of checkboxes gets a filter. */
const FILTER_PAST = 8;

const LABEL = "text-2xs font-semibold text-support";
const BOX = "accent-brand-fill";

/** Enter in the filter would confirm the action. */
const KEEP_DIALOG = () => undefined;

const keyOf = (value: unknown) => JSON.stringify(value);

const wordsOf = ({ text, detail }: FormOption) =>
  detail === null ? text : `${text} · ${detail}`;

/** Several objects whose values differ take none, and keep theirs. */
const EACH = "Each keeps its own";

type Flag = FormInput & { field: Extract<FormField, { kind: "flag" }> };

const isFlag = (input: FormInput): input is Flag => input.field.kind === "flag";

/** Flags that follow each other stand together. */
function grouped(inputs: readonly FormInput[]): (FormInput | Flag[])[] {
  const groups: (FormInput | Flag[])[] = [];
  for (const input of inputs) {
    const [last] = groups.slice(-1);
    if (!isFlag(input)) groups.push(input);
    else if (Array.isArray(last)) last.push(input);
    else groups.push([input]);
  }
  return groups;
}

/**
 * The form of an extension's action as the core computed it: `values` holds
 * what the person gave, which stands in place of what the core computed.
 */
export function ActionFields({
  inputs,
  values,
  onSet,
}: {
  inputs: readonly FormInput[];
  values: Readonly<Record<string, unknown>>;
  onSet: (name: string, value: unknown, typing?: boolean) => void;
}) {
  const valueOf = ({ name, field }: FormInput): unknown =>
    Object.prototype.hasOwnProperty.call(values, name)
      ? values[name]
      : field.value;
  return (
    <div className="grid content-start gap-3">
      {grouped(inputs).map((group) =>
        Array.isArray(group) ? (
          <div
            key={group[0]?.name}
            className="grid grid-cols-2 items-start gap-x-3 gap-y-1.5"
          >
            {group.map((input) => (
              <FlagField
                key={input.name}
                input={input}
                value={valueOf(input) as boolean | null}
                onSet={onSet}
              />
            ))}
          </div>
        ) : (
          <Field
            key={group.name}
            input={group}
            value={valueOf(group)}
            onSet={onSet}
          />
        ),
      )}
    </div>
  );
}

function Problem({ id, problem }: { id: string; problem: string | null }) {
  return (
    problem !== null && (
      <p id={id} className="text-2xs text-error wrap-anywhere">
        {problem}
      </p>
    )
  );
}

function Title({ input, empty }: { input: FormInput; empty: boolean }) {
  return (
    <>
      {input.title}
      {input.required && empty && (
        <>
          {" "}
          <span className="font-normal text-quiet">required</span>
        </>
      )}
    </>
  );
}

function FlagField({
  input,
  value,
  onSet,
}: {
  input: Flag;
  value: boolean | null;
  onSet: (name: string, value: unknown) => void;
}) {
  const said = useId();
  return (
    <div className="grid gap-0.5">
      <label className="flex min-h-6 cursor-pointer items-center gap-2">
        <input
          type="checkbox"
          className={BOX}
          checked={value === true}
          ref={(box) => {
            if (box) box.indeterminate = value === null;
          }}
          aria-describedby={input.problem === null ? undefined : said}
          onChange={(event) => {
            onSet(input.name, event.target.checked);
          }}
        />
        <span>{input.title}</span>
      </label>
      <Problem id={said} problem={input.problem} />
    </div>
  );
}

function Field({
  input,
  value,
  onSet,
}: {
  input: FormInput;
  value: unknown;
  onSet: (name: string, value: unknown, typing?: boolean) => void;
}) {
  const id = useId();
  const label = useId();
  const said = useId();
  const { name, field, problem } = input;
  const described = problem === null ? undefined : said;
  switch (field.kind) {
    case "text":
      return (
        <div className="grid gap-1">
          <label htmlFor={id} className={LABEL}>
            <Title input={input} empty={!value} />
          </label>
          <input
            id={id}
            value={(value as string | null) ?? ""}
            placeholder={value === null ? EACH : undefined}
            autoComplete="off"
            autoCapitalize="off"
            autoCorrect="off"
            spellCheck={false}
            aria-invalid={problem !== null || undefined}
            aria-describedby={described}
            onChange={(event) => {
              onSet(name, event.target.value, true);
            }}
            className={cn(
              "h-7 w-full min-w-0 rounded-md bg-well px-2 font-mono text-xs outline-none placeholder:font-sans placeholder:text-support hover:bg-well-hover focus:shadow-[inset_0_0_0_1px_var(--ring)]",
              problem !== null &&
                "shadow-[inset_0_0_0_1px_var(--error)] focus:shadow-[inset_0_0_0_1px_var(--error)]",
            )}
          />
          <Problem id={said} problem={problem} />
        </div>
      );
    case "choice": {
      const chosen = field.options.find(
        (option) => value !== null && keyOf(option.value) === keyOf(value),
      );
      const none = value === null && !input.required ? EACH : "Choose…";
      const beside =
        field.options.length <= SEGMENTS &&
        field.options.every(
          ({ text, detail }) =>
            detail === null && text.length <= SEGMENT_LETTERS,
        );
      return (
        <div className="grid justify-items-start gap-1">
          <span id={label} className={LABEL}>
            <Title input={input} empty={!chosen} />
          </span>
          {field.options.length === 0 ? null : beside ? (
            <Segmented
              label={input.title}
              value={chosen && keyOf(chosen.value)}
              items={field.options.map((option) => ({
                value: keyOf(option.value),
                label: option.text,
              }))}
              onChange={(next) => {
                onSet(name, JSON.parse(next) as unknown);
              }}
            />
          ) : (
            <ActionDropdown
              label={input.title}
              choice={chosen ? wordsOf(chosen) : none}
              align="start"
              actions={[
                field.options.map((option) => ({
                  id: keyOf(option.value),
                  label: wordsOf(option),
                  checked: option === chosen,
                  run: () => {
                    onSet(name, option.value);
                  },
                })),
              ]}
            >
              <TriggerButton className="max-w-full">
                <span className="truncate">
                  {chosen ? wordsOf(chosen) : none}
                </span>
                <ChevronDown aria-hidden className="size-3 text-support" />
              </TriggerButton>
            </ActionDropdown>
          )}
          <Problem id={said} problem={problem} />
        </div>
      );
    }
    case "choices":
      return (
        <ChoiceList
          input={input}
          options={field.options}
          value={value as readonly unknown[] | null}
          onSet={onSet}
        />
      );
    case "flag":
      return null;
  }
}

function ChoiceList({
  input,
  options,
  value,
  onSet,
}: {
  input: FormInput;
  options: readonly FormOption[];
  value: readonly unknown[] | null;
  onSet: (name: string, value: unknown) => void;
}) {
  const label = useId();
  const said = useId();
  const [filter, setFilter] = useState("");
  const chosen = new Set((value ?? []).map(keyOf));
  const shown = filtered(
    options.map((option) => ({
      id: keyOf(option.value),
      label: option.text,
      option,
    })),
    filter,
  );
  return (
    <div
      role="group"
      aria-labelledby={label}
      aria-describedby={input.problem === null ? undefined : said}
      className="grid min-w-0 gap-1"
    >
      <span id={label} className={LABEL}>
        <Title input={input} empty={chosen.size === 0} />
        {value === null && (
          <>
            {" "}
            <span className="font-normal text-quiet">{EACH}</span>
          </>
        )}
      </span>
      {options.length > FILTER_PAST && (
        <div data-owns-escape={filter === "" ? undefined : true}>
          <SearchField
            label={`Filter ${input.title}`}
            placeholder="Filter"
            value={filter}
            onChange={setFilter}
            onEnter={KEEP_DIALOG}
          />
        </div>
      )}
      {options.length > 0 && (
        <ul className="max-h-[132px] overflow-y-auto rounded-lg py-1 shadow-[inset_0_0_0_1px_var(--border)]">
          {shown.map(({ id, option }) => (
            <li key={id}>
              <label className="flex h-[22px] cursor-pointer items-center gap-2 px-2 hover:bg-row-hover">
                <input
                  type="checkbox"
                  className={BOX}
                  checked={chosen.has(id)}
                  onChange={(event) => {
                    const on = event.target.checked;
                    // In the options' order, and only what they hold.
                    onSet(
                      input.name,
                      options
                        .filter(({ value }) =>
                          keyOf(value) === id ? on : chosen.has(keyOf(value)),
                        )
                        .map(({ value }) => value),
                    );
                  }}
                />
                <span className="truncate">{option.text}</span>{" "}
                {option.detail !== null && (
                  <span className="truncate text-support">{option.detail}</span>
                )}
              </label>
            </li>
          ))}
        </ul>
      )}
      <Problem id={said} problem={input.problem} />
    </div>
  );
}
