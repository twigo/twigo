import { useId, type ReactNode, type Ref } from "react";
import { ListFilter, X, type LucideIcon } from "lucide-react";
import { cn } from "../lib/cn";
import { Kbd } from "./kbd";

/**
 * A one-line text field for filtering or searching: an icon, the text, a
 * clear button once there is text, and otherwise the key that focuses it.
 * Escape clears it, then leaves it.
 */
export function SearchField({
  label,
  value,
  onChange,
  placeholder,
  icon: Icon = ListFilter,
  keys,
  inputRef,
  trailing,
  onEnter,
  error,
  className,
}: {
  label: string;
  value: string;
  onChange: (value: string) => void;
  placeholder?: string;
  icon?: LucideIcon;
  /** The key that focuses the field, shown while it is empty. */
  keys?: string;
  inputRef?: Ref<HTMLInputElement>;
  /** What follows the text while there is some, such as a search's `3 of 5`. */
  trailing?: ReactNode;
  /** Enter, or Shift+Enter, such as a search's step to its next match or back. */
  onEnter?: (back: boolean) => void;
  /** Why the text does nothing, said under the field. */
  error?: string | undefined;
  className?: string;
}) {
  const said = useId();
  return (
    <div
      className={cn(
        "relative flex h-6 items-center gap-1.5 rounded-md bg-well px-2 text-xs text-support hover:bg-well-hover focus-within:shadow-[inset_0_0_0_1px_var(--ring)]",
        error !== undefined &&
          "shadow-[inset_0_0_0_1px_var(--error)] focus-within:shadow-[inset_0_0_0_1px_var(--error)]",
        className,
      )}
    >
      <Icon aria-hidden className="size-3.5 shrink-0" />
      <input
        ref={inputRef}
        value={value}
        aria-label={label}
        aria-invalid={error !== undefined || undefined}
        aria-describedby={error === undefined ? undefined : said}
        placeholder={placeholder}
        spellCheck={false}
        onChange={(event) => {
          onChange(event.target.value);
        }}
        onKeyDown={(event) => {
          if (event.key === "Enter" && onEnter) {
            event.preventDefault();
            onEnter(event.shiftKey);
            return;
          }
          if (event.key !== "Escape") return;
          event.preventDefault();
          if (value) onChange("");
          else event.currentTarget.blur();
        }}
        className="min-w-0 flex-1 bg-transparent text-content outline-none placeholder:text-support"
      />
      {value && trailing}
      {value ? (
        <button
          type="button"
          aria-label={`Clear ${label.toLowerCase()}`}
          onClick={() => {
            onChange("");
          }}
          className="flex size-4 items-center justify-center rounded-xs hover:bg-row-hover hover:text-content"
        >
          <X aria-hidden className="size-3" />
        </button>
      ) : (
        keys && <Kbd className="rounded-[3px]">{keys}</Kbd>
      )}
      {error !== undefined && (
        <p
          id={said}
          role="status"
          className="absolute top-full right-0 z-30 mt-1 w-max max-w-80 rounded-md border border-border bg-popover px-2 py-1 text-error shadow-md"
        >
          {error}
        </p>
      )}
    </div>
  );
}
