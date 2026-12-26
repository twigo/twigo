import { Blocks, ExternalLink, FolderOpen } from "lucide-react";
import type { Extension, Resource } from "@twigo/protocol";
import {
  Button,
  EmptyState,
  IconButton,
  LinkButton,
  TonedText,
} from "@twigo/ui";
import {
  useChanges,
  useFocusTarget,
  useWorkbench,
  type EditorProps,
} from "@twigo/workbench";
import { kindKey } from "../kinds";
import type { ListServices } from "../services";
import { listUri } from "../uri";
import { ViewStatus } from "../ViewStatus";

const REFERENCE = "https://github.com/twigo/twigo/blob/main/docs/extensions.md";

/** The extensions of the person's folder, and why one of them is not used. */
export function ExtensionsPage({
  uri,
  services,
}: EditorProps & { services: ListServices }) {
  const workbench = useWorkbench();
  const { spaces } = workbench;
  const { extensions, discovery } = services;
  useChanges(extensions.changes);
  useChanges(discovery.changes);
  useChanges(spaces.changes);
  const [, root] = useFocusTarget(uri);
  const space = spaces.active?.id;
  const resources = space === undefined ? undefined : discovery.last(space);
  const served = resources?.state === "ready" ? resources.value : [];
  const set = extensions.current;

  const open = (resource: Resource) => {
    if (space !== undefined)
      workbench.editors.open(listUri({ space, gvr: resource.gvr }));
  };
  const openFolder = () => {
    extensions.reveal(null);
  };

  return (
    <div
      ref={root}
      tabIndex={-1}
      className="h-full overflow-y-auto bg-editor outline-none"
    >
      <div className="mx-auto grid max-w-[46rem] gap-7 px-7 py-5.5">
        <div className="flex items-start gap-4">
          <div className="grid min-w-0 flex-1 gap-1">
            <h1 className="text-title font-semibold text-strong">Extensions</h1>
            <p className="text-support">
              What Twigo says of a product's kinds beyond what it says of any:
              their places, their health and their pages.
            </p>
          </div>
          {set && set.installed.length > 0 && (
            <Button variant="outline" size="sm" onClick={openFolder}>
              <FolderOpen />
              Open Folder
            </Button>
          )}
        </div>
        {extensions.failure && (
          <ViewStatus
            status={{ state: "error", error: extensions.failure }}
            what="extensions"
          />
        )}
        {set?.installed.length === 0 && !extensions.failure && (
          <EmptyState
            icon={Blocks}
            title="No extension is installed"
            action={{
              label: "Open Folder",
              icon: FolderOpen,
              onClick: openFolder,
            }}
            secondary={
              <LinkButton
                onClick={() => {
                  workbench.openUrl(REFERENCE);
                }}
              >
                How to write one
              </LinkButton>
            }
          >
            <p className="font-mono text-xs wrap-anywhere text-support">
              {set.folder}
            </p>
          </EmptyState>
        )}
        {set && set.installed.length > 0 && (
          <ul>
            {set.installed.map((extension) => (
              <Installed
                key={extension.name}
                extension={extension}
                served={served}
                services={services}
                onOpen={open}
              />
            ))}
          </ul>
        )}
      </div>
    </div>
  );
}

function Installed({
  extension: { name, icon, file },
  served,
  services: { extensions },
  onOpen,
}: {
  extension: Extension;
  served: readonly Resource[];
  services: ListServices;
  onOpen: (resource: Resource) => void;
}) {
  const workbench = useWorkbench();
  const homepage = file.state === "used" ? file.homepage : null;
  return (
    <li className="flex items-start gap-3 border-t border-border-subtle py-4 first:border-t-0 first:pt-0">
      <Logo icon={icon} />
      <div className="grid min-w-0 flex-1 gap-1 wrap-anywhere">
        {file.state === "used" ? (
          <>
            <h2>
              <span className="font-semibold text-strong">{file.title}</span>{" "}
              <span className="text-xs text-quiet">{file.version}</span>
            </h2>
            <p className="text-support">{file.summary}</p>
            <ul className="flex flex-wrap gap-x-3 gap-y-1">
              {file.kinds.map(({ group, kind, resource }) => {
                const title = extensions.title({ group, resource }, kind);
                const key = kindKey({ group, resource });
                const found = served.find(({ gvr }) => kindKey(gvr) === key);
                return (
                  <li key={key}>
                    {found ? (
                      <LinkButton
                        onClick={() => {
                          onOpen(found);
                        }}
                      >
                        {title}
                      </LinkButton>
                    ) : (
                      <span className="text-support">{title}</span>
                    )}
                  </li>
                );
              })}
            </ul>
          </>
        ) : (
          <>
            <h2 className="font-semibold text-strong">{name}</h2>
            <p>
              <TonedText tone="error">
                {file.at !== null && (
                  <>
                    <span className="font-mono">{file.at}</span>
                    {": "}
                  </>
                )}
                {file.message}
              </TonedText>
            </p>
          </>
        )}
      </div>
      <div className="flex shrink-0 gap-1">
        {homepage !== null && (
          <IconButton
            icon={ExternalLink}
            label="Open Website"
            onClick={() => {
              workbench.openUrl(homepage);
            }}
          />
        )}
        <IconButton
          icon={FolderOpen}
          label="Reveal Folder"
          onClick={() => {
            extensions.reveal(name);
          }}
        />
      </div>
    </li>
  );
}

/**
 * An extension's picture, on the paper it was drawn for. Only ever the source
 * of an image, where nothing in it runs or loads.
 */
function Logo({ icon }: { icon: string | null }) {
  if (icon === null)
    return (
      <span className="flex size-10 shrink-0 items-center justify-center">
        <Blocks aria-hidden className="size-5 text-support" />
      </span>
    );
  return (
    <span className="flex size-10 shrink-0 items-center justify-center rounded-lg bg-logo-plate ring-1 ring-border">
      <img
        alt=""
        className="size-7 object-contain"
        src={`data:image/svg+xml,${encodeURIComponent(icon)}`}
      />
    </span>
  );
}
