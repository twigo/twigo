import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  useSyncExternalStore,
  type FunctionComponent,
  type MouseEvent,
} from "react";
import {
  DockviewReact,
  themeLight,
  type DockviewApi,
  type DockviewReadyEvent,
  type DockviewTheme,
  type IDockviewHeaderActionsProps,
  type IDockviewPanelHeaderProps,
  type IDockviewPanelProps,
  type IWatermarkPanelProps,
} from "dockview-react";
import { FileQuestion, X } from "lucide-react";
import {
  cn,
  CutInTheMiddle,
  EmptyState,
  KeyHints,
  StatusDot,
  UnsavedMark,
} from "@twigo/ui";
import { NEVER } from "../changes";
import { parseAddress } from "../editors/address";
import {
  EDITOR_COMPONENT,
  EDITOR_TAB,
  readParams,
  type Area,
  type Editors,
} from "../editors/registry";
import {
  ActionRoomContext,
  EditorShownContext,
  useChanges,
  useWorkbench,
} from "../react";
import { scopeWords } from "../spaces/scope";
import { KubeconfigFailures } from "./KubeconfigFailures";
import { PanelBoundary, PartCrash } from "./PanelBoundary";
import {
  ACTIONS_PADDING,
  OVERFLOW_BUTTON,
  TABS_GAP,
  TABS_START,
  TITLE_FLOOR,
  TITLE_SEPARATOR,
} from "./strip";
import { TabTooltip } from "./TabTooltip";
import { useInertWhile } from "./useInertWhile";

const THEME: DockviewTheme = {
  ...themeLight,
  className: `${themeLight.className} twigo-dockview`,
  gap: 0,
};

/** The active space's editor groups; each space has its own layout (ARCHITECTURE 4.1, 4.2). */
export function EditorArea() {
  const { spaces, keys, catalog } = useWorkbench();
  useChanges(spaces.changes);
  useChanges(catalog.changes);
  const space = spaces.active;
  const ref = useRef<HTMLDivElement>(null);

  useInertWhile(ref, "editor");

  useEffect(() => {
    const element = ref.current;
    if (!element) return;
    const scope = keys.scope(element);
    scope.set("editorFocus", true);
    return () => {
      scope.dispose();
    };
  }, [keys]);

  return (
    <div ref={ref} className="h-full min-h-0">
      {space ? (
        <SpaceDock
          key={space.id}
          space={space.id}
          area="editor"
          theme={THEME}
          actions={GroupActions}
          watermark={Watermark}
        />
      ) : (
        catalog.list?.length === 0 &&
        catalog.failures.length > 0 && (
          <KubeconfigFailures failures={catalog.failures} />
        )
      )}
    </div>
  );
}

/**
 * An area's dockview in a space: its saved layout loaded, kept as it
 * changes, and attached to the editor service while it is mounted.
 */
export function SpaceDock({
  space,
  area,
  theme,
  actions,
  watermark,
}: {
  space: string;
  area: Area;
  theme: DockviewTheme;
  actions: FunctionComponent<IDockviewHeaderActionsProps>;
  watermark: FunctionComponent<IWatermarkPanelProps>;
}) {
  const workbench = useWorkbench();
  const [api, setApi] = useState<DockviewApi>();
  const [host, setHost] = useState<HTMLDivElement | null>(null);
  const key = area === "editor" ? "editors" : "panelEditors";

  // Dockview 8.8 lays out a frame after its ResizeObserver fires
  // (watchElementResize defers to requestAnimationFrame), so the editors
  // trailed a dragged sash; laying out straight from the observer keeps up.
  useEffect(() => {
    if (!api || !host) return;
    let last = "";
    const observer = new ResizeObserver(([entry]) => {
      // A hidden element measures zero, which would collapse the grid: a
      // hidden part is 0 px high, not display:none (allotment 1.20.6).
      if (!entry || !host.offsetParent) return;
      // Rounded and deduplicated: a fractional devicePixelRatio would
      // otherwise lay out against itself.
      const width = Math.round(entry.contentRect.width);
      const height = Math.round(entry.contentRect.height);
      if (width === 0 || height === 0) return;
      const size = `${String(width)}x${String(height)}`;
      if (size === last) return;
      last = size;
      api.layout(width, height);
    });
    observer.observe(host);
    return () => {
      observer.disconnect();
    };
  }, [api, host]);

  useEffect(() => {
    if (!api) return;
    const save = () => {
      workbench.spaces.update(space, (state) => ({
        ...state,
        [key]: api.toJSON(),
      }));
    };
    const changes = api.onDidLayoutChange(save);
    const detach = workbench.editors.attach(api, area, space);
    // Dockview reports layout changes a microtask late (its AsapEvent), so
    // the layout is saved once more as the space goes away, after the
    // listener stops, so nothing the teardown reports can overwrite it.
    return () => {
      changes.dispose();
      save();
      detach();
    };
  }, [api, area, key, space, workbench]);

  const onReady = ({ api: ready }: DockviewReadyEvent) => {
    const saved = workbench.spaces.state(space)[key];
    if (saved) {
      try {
        ready.fromJSON(saved);
      } catch (error) {
        // Dockview 8.8 clears what a failed load added before it rethrows.
        workbench.report(error);
      }
    }
    const unparsed = ready.panels.filter((panel) => {
      const uri = readParams(panel.params)?.uri;
      return uri === undefined || parseAddress(uri) === undefined;
    });
    for (const panel of unparsed) {
      ready.removePanel(panel);
      workbench.backend
        .invoke("diagnostics_log", {
          level: "warn",
          message: "left out a saved editor whose URI does not parse",
          stack: null,
          source: "layout",
        })
        .catch(() => undefined);
    }
    if (unparsed.length > 0) {
      workbench.spaces.update(space, (state) => ({
        ...state,
        [key]: ready.toJSON(),
      }));
    }
    workbench.editors.addPermanent(ready, area, space);
    if (area === "panel" && ready.groups.length === 0) ready.addGroup();
    setApi(ready);
  };

  return (
    <div
      ref={setHost}
      className="h-full"
      onMouseDown={(event) => {
        const { target } = event;
        if (!api || !isPlainPress(event) || !(target instanceof Element)) {
          return;
        }
        const uri = pressedEditor(api, target);
        if (uri !== undefined) focusLater(workbench.editors, uri);
      }}
      onKeyDownCapture={(event) => {
        const { target, key } = event;
        if (!api || (key !== "Delete" && key !== "Backspace")) return;
        if (!(target instanceof Element) || !target.matches("[role=tab]")) {
          return;
        }
        const uri = pressedEditor(api, target);
        if (uri === undefined) return;
        event.preventDefault();
        // Dockview's tab strip closes a focused tab on these keys by the
        // panel's own api, past the editor service, so a permanent tab stops
        // the press here too.
        event.stopPropagation();
        if (workbench.editors.isPermanent(uri)) return;
        const next = neighbourTab(api, target);
        const dock = event.currentTarget;
        workbench.editors.dismiss(uri);
        if (next !== undefined && api.getPanel(next)) {
          tabElement(dock, next)?.focus();
        }
      }}
    >
      <DockviewReact
        theme={theme}
        components={COMPONENTS}
        tabComponents={TABS}
        rightHeaderActionsComponent={actions}
        watermarkComponent={watermark}
        noPanelsOverlay={area === "panel" ? "emptyGroup" : undefined}
        disableFloatingGroups={area === "editor"}
        disableAutoResizing
        onReady={onReady}
      />
    </div>
  );
}

/** A left press that no button takes, such as a tab's X. */
function isPlainPress(event: MouseEvent): boolean {
  return (
    event.button === 0 &&
    !(
      event.target instanceof Element &&
      event.target.closest("button, [role=button]")
    )
  );
}

/**
 * The editor a press on a group's tab strip is for: a tab's own, or the
 * group's active one where the strip is empty, as VS Code's title control
 * gives the focus to its group's active editor.
 */
function pressedEditor(api: DockviewApi, target: Element): string | undefined {
  const tab = target.closest<HTMLElement>("[role=tab][data-tab-panel-id]");
  if (tab) {
    return readParams(api.getPanel(tab.dataset.tabPanelId ?? "")?.params)?.uri;
  }
  if (!target.closest(".dv-void-container")) return undefined;
  const group = api.groups.find((each) => each.element.contains(target));
  return readParams(group?.activePanel?.params)?.uri;
}

/** The tab dockview focuses after a key closes `tab`: the next in its group, else the previous. */
function neighbourTab(api: DockviewApi, tab: Element): string | undefined {
  const panel = api.getPanel(tab.getAttribute("data-tab-panel-id") ?? "");
  if (!panel) return undefined;
  const { panels } = panel.group;
  const at = panels.indexOf(panel);
  return (panels[at + 1] ?? panels[at - 1])?.id;
}

function tabElement(dock: Element, id: string): HTMLElement | undefined {
  return [
    ...dock.querySelectorAll<HTMLElement>("[role=tab][data-tab-panel-id]"),
  ].find((tab) => tab.dataset.tabPanelId === id);
}

/** The browser moves the focus after a press's listeners ran, so the editor takes it a task later. */
function focusLater(editors: Editors, uri: string): void {
  setTimeout(() => {
    editors.activate(uri);
  });
}

function EditorPanel(props: IDockviewPanelProps) {
  return (
    <PanelBoundary label={props.api.title ?? "Editor"}>
      <EditorBody {...props} />
    </PanelBoundary>
  );
}

function EditorBody({ params: raw, api }: IDockviewPanelProps) {
  const { editors, spaces } = useWorkbench();
  useChanges(editors.changes);
  useChanges(spaces.changes);
  const subscribe = useCallback(
    (changed: () => void) => {
      const listener = api.onDidVisibilityChange(changed);
      return () => {
        listener.dispose();
      };
    },
    [api],
  );
  const visible = useSyncExternalStore(subscribe, () => api.isVisible);
  const params = readParams(raw);
  const provider = params && editors.resolve(params.uri);
  if (!params || !provider) {
    return (
      <EmptyState
        icon={FileQuestion}
        title="Nothing opens this"
        className="h-full"
      >
        <p className="font-mono text-xs">{params?.uri}</p>
      </EmptyState>
    );
  }
  const Component = provider.component;
  const covered = !editors.onScreen(provider.area ?? "editor");
  return (
    <EditorShownContext.Provider value={visible && !covered}>
      <Component uri={params.uri} />
    </EditorShownContext.Provider>
  );
}

/**
 * The width a group's actions may take without a tab giving way: the
 * strip's, less every tab at the width it asks for, the space before the
 * first tab and between the tabs, the overflow button and the space after the
 * actions. Undefined until measured. Each measure also brings the active tab
 * back into view, since dockview does that only as a tab activates, before the
 * actions settle: by the tab list's own scroll, as dockview 8.8.3's
 * `Tabs._scrollTabIntoView` does, since `scrollIntoView` would scroll the split
 * views around the strip too.
 */
function useActionsRoom(wrapper: HTMLElement | null): number | undefined {
  const [room, setRoom] = useState<number>();
  useLayoutEffect(() => {
    const strip = wrapper?.closest<HTMLElement>(
      ".dv-tabs-and-actions-container",
    );
    const list = strip?.querySelector(".dv-tabs-container");
    if (!wrapper || !strip || !list) return;
    const measure = () => {
      const tabs = [...list.children].reduce(
        (sum, tab) => sum + (tab as HTMLElement).offsetWidth,
        0,
      );
      const spaces =
        list.childElementCount === 0
          ? 0
          : TABS_START + TABS_GAP * (list.childElementCount - 1);
      setRoom(
        Math.max(
          0,
          strip.clientWidth - tabs - spaces - OVERFLOW_BUTTON - ACTIONS_PADDING,
        ),
      );
      const active = list.querySelector<HTMLElement>(".dv-active-tab");
      if (
        active &&
        (active.offsetLeft < list.scrollLeft ||
          active.offsetLeft + active.offsetWidth >
            list.scrollLeft + list.clientWidth)
      )
        list.scrollLeft = active.offsetLeft;
    };
    const observer = new ResizeObserver(measure);
    const watch = () => {
      observer.disconnect();
      observer.observe(strip);
      observer.observe(list);
      for (const tab of list.children) observer.observe(tab);
      measure();
    };
    const changed = new MutationObserver(watch);
    changed.observe(list, { childList: true });
    watch();
    return () => {
      observer.disconnect();
      changed.disconnect();
    };
  }, [wrapper]);
  return room;
}

export function GroupActions({
  activePanel,
  panels,
}: IDockviewHeaderActionsProps) {
  const { editors } = useWorkbench();
  const [wrapper, setWrapper] = useState<HTMLDivElement | null>(null);
  const room = useActionsRoom(wrapper);
  const params = readParams(
    activePanel && panels.includes(activePanel)
      ? activePanel.params
      : undefined,
  );
  const provider = params && editors.resolve(params.uri);
  if (!params || !provider?.actions) return null;
  const Actions = provider.actions;
  return (
    <div
      ref={setWrapper}
      style={{ paddingRight: ACTIONS_PADDING }}
      className="flex h-full items-center"
    >
      <ActionRoomContext.Provider value={room}>
        <PanelBoundary
          key={params.uri}
          label="Actions"
          fallback={(crash) => <PartCrash crash={crash} iconOnly />}
        >
          <Actions uri={params.uri} />
        </PanelBoundary>
      </ActionRoomContext.Provider>
    </div>
  );
}

function EditorTab(props: IDockviewPanelHeaderProps) {
  return (
    <PanelBoundary
      label={props.api.title ?? "Tab"}
      fallback={(crash) => (
        <PartCrash crash={crash} className="h-full max-w-55 px-2" />
      )}
    >
      <TabBody {...props} />
    </PanelBoundary>
  );
}

function TabBody({ api, params: raw, tabLocation }: IDockviewPanelHeaderProps) {
  const { editors } = useWorkbench();
  useChanges(editors.changes);
  const params = readParams(raw);
  const provider = params && editors.resolve(params.uri);
  const dirty = params !== undefined && editors.isDirty(params.uri);
  useChanges(provider?.session?.changes ?? NEVER);
  useChanges(provider?.scopeChanges ?? NEVER);
  const state = params && provider?.session?.state(params.uri);
  if (params && provider?.icon && editors.isPermanent(params.uri)) {
    const Icon = provider.icon;
    return (
      <TabTooltip
        tooltip={() => provider.tooltip?.(new URL(params.uri))}
        className="twigo-tab-permanent flex h-full items-center gap-2 text-body"
      >
        <span role="img" aria-label={api.title ?? ""} className="flex">
          <Icon uri={params.uri} className="size-4 shrink-0 text-support" />
        </span>
        {tabLocation === "headerOverflow" && <span>{api.title}</span>}
      </TabTooltip>
    );
  }
  const scope = params && provider?.scope?.(new URL(params.uri));
  const title = scope?.own
    ? `${api.title ?? ""} · ${scopeWords(scope.namespaces).all}`
    : (api.title ?? "");
  const cutInTheMiddle =
    provider?.titleEndTells === true || scope?.own === true;
  return (
    <TabTooltip
      tooltip={() => params && provider?.tooltip?.(new URL(params.uri))}
      data-session={state}
      className="flex h-full items-center gap-1.5 text-body"
      onDoubleClick={() => {
        if (params) editors.pin(params.uri);
      }}
      onAuxClick={(event) => {
        if (event.button === 1) editors.dismiss(api.id);
      }}
    >
      {params && provider?.icon && (
        <provider.icon
          uri={params.uri}
          className="size-4 shrink-0 text-support"
        />
      )}
      <span
        data-preview={params?.preview ?? false}
        data-cut={cutInTheMiddle ? "middle" : "end"}
        className="twigo-tab-title"
      >
        {cutInTheMiddle ? (
          <CutInTheMiddle
            text={title}
            floor={TITLE_FLOOR}
            separator={TITLE_SEPARATOR}
          />
        ) : (
          title
        )}
      </span>
      {state === "ended" && (
        <span className="shrink-0 text-xs text-quiet">ended</span>
      )}
      {state === "connecting" && (
        <StatusDot tone="idle" pulse label="Connecting" />
      )}
      {state === "failed" && <StatusDot tone="error" label="Failed" />}
      {/* Not a <button>: an accessibility press on a role=tab element clicks
          the native control inside it, which would close the tab instead of
          selecting it:
          https://github.com/WebKit/WebKit/blob/WebKit-7625.2.8.11.9/Source/WebCore/accessibility/AccessibilityNodeObject.cpp#L1603-L1678
          No tabindex either, not even -1: axe fails a focusable control inside a tab. */}
      <div
        role="button"
        aria-label={`Close ${title}`}
        data-dirty={dirty}
        onPointerDown={(event) => {
          event.preventDefault();
        }}
        onClick={(event) => {
          event.stopPropagation();
          editors.dismiss(api.id);
        }}
        className={cn(
          "twigo-tab-close -ml-[3px] flex size-5 shrink-0 items-center justify-center rounded-sm",
          "hover:bg-row-hover",
        )}
      >
        {dirty && <UnsavedMark className="twigo-tab-unsaved" />}
        <X className="twigo-tab-x size-3.5" />
      </div>
    </TabTooltip>
  );
}

/**
 * What an empty editor area shows: the first watermark a feature registered
 * whose `when` holds, such as the cluster's home, else how to open something.
 */
function Watermark() {
  const { views, keys, spaces, keybindings } = useWorkbench();
  useChanges(views.changes);
  useChanges(keys.changes);
  useChanges(keybindings.changes);
  const space = spaces.active;
  const contributed = views.watermark(keys.lookup(null));
  if (space && contributed) {
    const Contributed = contributed.component;
    return (
      <PanelBoundary label={contributed.id}>
        <Contributed space={space.id} />
      </PanelBoundary>
    );
  }
  const hints = HINTS.flatMap(({ command, label }) => {
    const binding = keybindings.primary(command);
    return binding
      ? [{ id: command, keys: keybindings.label(binding.presses), label }]
      : [];
  });
  return (
    <div className="flex h-full items-center justify-center bg-editor">
      <KeyHints hints={hints} />
    </div>
  );
}

const HINTS: readonly { command: string; label: string }[] = [
  { command: "workbench.action.quickOpen", label: "Go to resource" },
  { command: "workbench.action.showCommands", label: "Show all commands" },
  { command: "workbench.action.quickOpenHelp", label: "Quick access help" },
];

const COMPONENTS = { [EDITOR_COMPONENT]: EditorPanel };
const TABS = { [EDITOR_TAB]: EditorTab };
