import { Button } from "@twigo/ui";
import { Held } from "@twigo/workbench";
import type { Listed } from "./entries";
import { Glow, Logo } from "./Logo";
import { InstalledMark, Opener, WritesMark } from "./parts";
import type { Page } from "./usePage";

/** One that the store offers for another cluster: what it tells, and Install. The whole tile opens its page. */
export function StoreTile({ entry, page }: { entry: Listed; page: Page }) {
  const { name, icon, about, installed } = entry;
  return (
    <article className="group relative isolate grid content-start gap-3 overflow-hidden rounded-lg p-4 shadow-[inset_0_0_0_1px_var(--border)] hover:bg-row-hover">
      <Glow
        icon={icon}
        className="-top-16 -left-16 size-48 opacity-(--glow-tile) transition-opacity duration-200 group-hover:opacity-(--glow-tile-hover)"
      />
      <div className="flex items-start justify-between gap-3">
        <Logo icon={icon} size="md" />
        <div className="relative z-10">
          {installed ? (
            <InstalledMark className="text-support" />
          ) : (
            <Held>
              <Button
                variant="ghost"
                size="sm"
                isLoading={page.extensions.installing(name)}
                onClick={() => {
                  page.install(name);
                }}
                className="bg-well hover:bg-well-hover"
              >
                Install
              </Button>
            </Held>
          )}
        </div>
      </div>
      <div className="grid gap-0.5">
        <h3>
          <Opener
            onClick={() => {
              page.show(name);
            }}
          >
            {about.title}
          </Opener>
        </h3>
        <p className="line-clamp-2 text-xs text-support">{about.summary}</p>
        <WritesMark about={about} />
      </div>
    </article>
  );
}
