import { FolderOpen } from "lucide-react";
import { Button, IconButton, TonedText } from "@twigo/ui";
import { Held, useHandOnFocus } from "@twigo/workbench";
import { isListed, type Entry, type Refused } from "./entries";
import { Logo } from "./Logo";
import { Opener } from "./parts";
import type { Page } from "./usePage";

const CARD =
  "flex items-center gap-3 rounded-lg p-3 shadow-[inset_0_0_0_1px_var(--border)]";

/** An installed extension: what it is called, where its kinds are, and whether a newer version is out. */
export function InstalledCard({ entry, page }: { entry: Entry; page: Page }) {
  if (!isListed(entry)) return <RefusedCard entry={entry} page={page} />;
  const { name, icon, about, installed, newer } = entry;
  return (
    <article className={`relative ${CARD} hover:bg-row-hover`}>
      <Logo icon={icon} size="sm" />
      <div className="grid min-w-0 flex-1">
        <h3 className="flex items-baseline gap-1.5">
          <Opener
            onClick={() => {
              page.show(name);
            }}
          >
            {about.title}
          </Opener>{" "}
          {/* Support and not quiet, which the hovered card takes under 4.5:1. */}
          <span className="text-xs text-support">{about.version}</span>
        </h3>
        <p className="truncate text-xs text-support">
          {newer === null
            ? about.kinds.map((kind) => page.title(kind)).join(", ")
            : `${newer} is out`}
        </p>
      </div>
      {newer !== null ? (
        <Held>
          <Button
            variant="brand"
            size="sm"
            isLoading={page.extensions.installing(name)}
            onClick={() => {
              page.extensions.install(name);
            }}
            className="relative z-10"
          >
            Update
          </Button>
        </Held>
      ) : (
        installed === "own" && (
          <span className="text-xs text-support">Your own file</span>
        )
      )}
    </article>
  );
}

/** One whose file is not used, with why and where in it. */
function RefusedCard({ entry, page }: { entry: Refused; page: Page }) {
  const ref = useHandOnFocus<HTMLElement>();
  const { name, icon, installed, at, message } = entry;
  return (
    <article ref={ref} className={CARD}>
      <Logo icon={icon} size="sm" />
      <div className="grid min-w-0 flex-1 wrap-anywhere">
        <h3 className="text-body font-semibold text-strong">{name}</h3>
        <p className="text-xs">
          <TonedText tone="error">
            {at !== null && (
              <>
                <span className="font-mono">{at}</span>
                {": "}
              </>
            )}
            {message}
          </TonedText>
        </p>
      </div>
      {installed === "own" ? (
        <IconButton
          icon={FolderOpen}
          label="Reveal Folder"
          onClick={() => {
            page.extensions.reveal(name);
          }}
        />
      ) : (
        <Button
          variant="outline"
          size="sm"
          onClick={() => {
            page.extensions.remove(name);
          }}
        >
          Remove
        </Button>
      )}
    </article>
  );
}
