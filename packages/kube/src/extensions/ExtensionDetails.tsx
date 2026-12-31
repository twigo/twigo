import type { ReactNode } from "react";
import {
  ArrowLeft,
  CirclePlus,
  FolderOpen,
  Globe,
  LayoutList,
  PencilLine,
  ShieldCheck,
  type LucideIcon,
} from "lucide-react";
import { Button, cn, LinkButton } from "@twigo/ui";
import { Held } from "@twigo/workbench";
import { kindKey } from "../kinds";
import { allowedBy } from "./allowed";
import { mainKind, type Listed } from "./entries";
import { Glow, Logo } from "./Logo";
import { MainButton, PAGE_TITLE, UpdateButton } from "./parts";
import { FirstRow, Preview } from "./Preview";
import { usePreview, type Page } from "./usePage";

/** Where the store's extensions are read, each in a folder of its name. */
const STORE = "https://github.com/twigo/extensions/blob/main";

/** An extension's page: what it shows, larger, and beside it all it may do. */
export function ExtensionDetails({
  entry,
  page,
}: {
  entry: Listed;
  page: Page;
}) {
  const preview = usePreview(page, entry);
  const { name, icon, about, installed, newer } = entry;
  const main = mainKind(about);
  const [first] = preview?.rows ?? [];
  return (
    <div className="relative isolate min-h-full overflow-hidden">
      <Glow
        icon={icon}
        className="-top-60 -left-24 size-[560px] opacity-(--glow-page)"
      />
      <div className="mx-auto grid max-w-[1200px] gap-6 px-7 py-5.5">
        <Button
          variant="ghost"
          size="sm"
          onClick={() => {
            page.show(undefined);
          }}
          className="-ml-2 justify-self-start"
        >
          <ArrowLeft aria-hidden />
          Extensions
        </Button>
        <header className="flex flex-wrap items-center gap-5">
          <Logo icon={icon} size="xl" />
          <div className="grid min-w-0 flex-1 gap-1">
            <div className="flex items-baseline gap-2">
              <h1 className={cn("truncate", PAGE_TITLE)}>{about.title}</h1>{" "}
              <span className="text-support">{about.version}</span>
            </div>
            <p className="text-prose text-content">{about.summary}</p>
            {newer !== null && (
              <p className="text-support">{page.update(entry)}</p>
            )}
          </div>
          <div className="flex items-center gap-2">
            {newer !== null ? (
              <UpdateButton name={name} page={page} />
            ) : (
              <MainButton entry={entry} page={page} />
            )}
            {installed === "store" && (
              <Held>
                <Button
                  variant="outline"
                  onClick={() => {
                    page.extensions.remove(name);
                  }}
                >
                  Remove
                </Button>
              </Held>
            )}
            {installed === "own" && (
              <>
                <span className="text-support">Your own file</span>{" "}
                <Button
                  variant="outline"
                  onClick={() => {
                    page.extensions.reveal(name);
                  }}
                >
                  <FolderOpen aria-hidden />
                  Reveal Folder
                </Button>
              </>
            )}
          </div>
        </header>
        <div className="grid items-start gap-x-8 gap-y-6 @3xl:grid-cols-[minmax(0,2.2fr)_minmax(0,1fr)]">
          <div className="min-w-0">
            {preview && main && (
              <div className="overflow-hidden rounded-lg shadow-[0_0_0_1px_var(--border),var(--shadow-lg)]">
                <Preview preview={preview} title={page.title(main)} />
                {first && <FirstRow row={first} />}
              </div>
            )}
          </div>
          <Facts entry={entry} page={page} />
        </div>
      </div>
    </div>
  );
}

function Facts({ entry, page }: { entry: Listed; page: Page }) {
  const { name, about, installed } = entry;
  const { homepage, kinds } = about;
  return (
    <ul className="grid gap-4">
      <Fact icon={LayoutList} title="Shows">
        <span className="text-support">
          {kinds.map((kind, at) => {
            const title = page.title(kind);
            const open = installed && page.open(kind);
            return (
              <span key={kindKey(kind)}>
                {at > 0 && ", "}
                {open ? <LinkButton onClick={open}>{title}</LinkButton> : title}
              </span>
            );
          })}
        </span>
      </Fact>
      {allowedBy(kinds).map((allowed) => (
        <Fact
          key={`${allowed.verb} ${allowed.group}/${allowed.kind}`}
          icon={allowed.verb === "create" ? CirclePlus : PencilLine}
          title={`Can ${allowed.verb} ${page.written(kinds, allowed)}`}
        >
          <span className="text-support">{allowed.actions.join(", ")}</span>
        </Fact>
      ))}
      <Fact icon={ShieldCheck} title="Runs no code">
        <span className="text-support">It can do only what is listed here</span>
        {installed !== "own" && (
          <LinkButton
            onClick={() => {
              page.workbench.openUrl(`${STORE}/${name}/extension.yaml`);
            }}
          >
            Read its file
          </LinkButton>
        )}
      </Fact>
      {homepage !== null && (
        <Fact icon={Globe} title="Website">
          <LinkButton
            onClick={() => {
              page.workbench.openUrl(homepage);
            }}
          >
            {homepage.replace(/^https:\/\//, "")}
          </LinkButton>
        </Fact>
      )}
    </ul>
  );
}

function Fact({
  icon: Icon,
  title,
  children,
}: {
  icon: LucideIcon;
  title: string;
  children: ReactNode;
}) {
  return (
    <li className="grid grid-cols-[auto_minmax(0,1fr)] gap-x-2.5">
      <Icon aria-hidden className="mt-px size-4 text-support" />
      <div className="grid justify-items-start gap-0.5 wrap-anywhere">
        <span className="font-semibold text-strong">{title}</span> {children}
      </div>
    </li>
  );
}
