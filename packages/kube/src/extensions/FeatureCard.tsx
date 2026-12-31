import { Button, cn } from "@twigo/ui";
import { mainKind, type Listed } from "./entries";
import { Glow, Logo } from "./Logo";
import { InstalledMark, MainButton, PAGE_TITLE, WritesMark } from "./parts";
import { FirstRow, Preview } from "./Preview";
import { usePreview, type Page } from "./usePage";

/**
 * An extension that has something to show on the active cluster, with what it
 * would show. `wide`, alone in its row, its words stand left of the preview.
 */
export function FeatureCard({
  entry,
  page,
  wide,
}: {
  entry: Listed;
  page: Page;
  wide: boolean;
}) {
  const preview = usePreview(page, entry);
  const { name, icon, about } = entry;
  const main = mainKind(about);
  const framed = preview !== null;
  const [first] = preview?.rows ?? [];
  return (
    <article
      className={cn(
        "relative isolate grid overflow-hidden rounded-lg bg-shell",
        "after:pointer-events-none after:absolute after:inset-0 after:rounded-lg after:shadow-[inset_0_0_0_1px_var(--border)]",
        wide &&
          framed &&
          "@3xl:min-h-[324px] @3xl:grid-cols-[minmax(0,1fr)_minmax(0,1.7fr)]",
      )}
    >
      <Glow
        icon={icon}
        className="-top-28 -left-24 size-96 opacity-(--glow-card)"
      />
      <div className="grid content-center justify-items-start gap-4 p-6">
        <Logo icon={icon} size="lg" />
        <div className="grid gap-1">
          <h3 className={PAGE_TITLE}>{about.title}</h3>
          <p className="text-prose text-content">{about.summary}</p>
          <WritesMark about={about} />
        </div>
        <div className="flex items-center gap-1.5">
          <MainButton entry={entry} page={page} />
          {entry.installed && <InstalledMark className="text-content" />}
          <Button
            variant="ghost"
            onClick={() => {
              page.show(name);
            }}
          >
            Details
          </Button>
        </div>
      </div>
      {framed && (
        <div
          className={cn(
            "relative min-w-0 pl-6",
            wide ? "@3xl:pt-7 @3xl:pl-2" : "min-h-52",
          )}
        >
          {preview && main && (
            <>
              <Preview
                preview={preview}
                title={page.title(main)}
                className="h-full rounded-tl-lg shadow-[0_0_0_1px_var(--border),var(--shadow-lg)]"
              />
              {wide && first && <FirstRow row={first} floating />}
            </>
          )}
        </div>
      )}
    </article>
  );
}
