import { Check, PencilLine } from "lucide-react";
import { Button, cn } from "@twigo/ui";
import { Held } from "@twigo/workbench";
import { allowedBy } from "./allowed";
import { mainKind, type Listed } from "./entries";
import type { Page } from "./usePage";

/** A title of the page and of an extension, larger than the scale's largest step, as the accepted design has it. */
export const PAGE_TITLE =
  "text-[22px] leading-7 font-semibold tracking-[-0.01em] text-strong";

/** The one thing to do with an extension: install it, or open its main kind's list. */
export function MainButton({ entry, page }: { entry: Listed; page: Page }) {
  const { name, about, installed } = entry;
  if (!installed)
    return (
      <Held>
        <Button
          variant="brand"
          isLoading={page.extensions.installing(name)}
          onClick={() => {
            page.install(name);
          }}
        >
          Install
        </Button>
      </Held>
    );
  const main = mainKind(about);
  const open = main && page.open(main);
  return (
    open && (
      <Held>
        <Button variant="brand" onClick={open}>
          Open {page.title(main)}
        </Button>
      </Held>
    )
  );
}

/** Takes the version the store offers, above a card whose whole face is a press. */
export function UpdateButton({
  name,
  page,
  size,
}: {
  name: string;
  page: Page;
  size?: "sm";
}) {
  return (
    <Held>
      <Button
        variant="brand"
        size={size}
        isLoading={page.extensions.installing(name)}
        onClick={() => {
          page.extensions.install(name);
        }}
        className="relative z-10"
      >
        Update
      </Button>
    </Held>
  );
}

/** Tells one that writes from one that shows, on the store's tiles. */
export function WritesMark({ about }: { about: Listed["about"] }) {
  return (
    allowedBy(about.kinds).length > 0 && (
      <p className="flex items-center gap-1 text-2xs text-support">
        <PencilLine aria-hidden className="size-3" />
        Can make changes
      </p>
    )
  );
}

export function InstalledMark({ className }: { className: string }) {
  return (
    <span className={cn("flex items-center gap-1 px-1.5", className)}>
      <Check aria-hidden className="size-3.5 text-ok" />
      Installed
    </span>
  );
}

/** A card's title, whose press is the whole card's. */
export function Opener({
  onClick,
  children,
}: {
  onClick: () => void;
  children: string;
}) {
  return (
    <button
      type="button"
      onClick={onClick}
      className="truncate text-left text-body font-semibold text-strong outline-none after:absolute after:inset-0 after:rounded-lg focus-visible:after:shadow-[var(--focus-ring)]"
    >
      {children}
    </button>
  );
}
