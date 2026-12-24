import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  useSyncExternalStore,
  type FunctionComponent,
  type MouseEvent,
  type ReactNode,
  type RefObject,
} from "react";
import { flushSync } from "react-dom";
import {
  DockviewReact,
  themeLight,
  type DockviewApi,
  type DockviewPanelApi,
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
  type ActionRoom,
} from "../react";
import {
  DockTopContext,
  startOf,
  STRIP,
  useDockTop,
  useTopPlace,
  type Docks,
} from "./dockTop";
import { KubeconfigFailures } from "./KubeconfigFailures";
import { PanelBoundary, PartCrash } from "./PanelBoundary";
import {
  ACTIONS_GAP,
  ACTIONS_PADDING,
  DRAG_ROOM,
  OVERFLOW_BUTTON,
  STRIP_LEAVES,
  TABS_GAP,
  TABS_START,
  TITLE_FLOOR,
  TITLE_SEPARATOR,
} from "./strip";
import { TabTooltip } from "./TabTooltip";
import { TopRow } from "./TopRow";
import { GroupEnd } from "./TopRowEnd";
import { GroupStart } from "./TopRowStart";
import { useInertWhile } from "./useInertWhile";

const THEME: DockviewTheme = {
  ...themeLight,
  className: `${themeLight.className} twigo-dockview`,
  gap: 0,
};

/**
 * The active space's editor groups; each space has its own layout
 * (ARCHITECTURE 4.1, 4.2). `atTop`, the strips along its top are the window's
 * top row, and with no space a plain row stands there.
 */
export function EditorArea({ atTop, docks }: { atTop: boolean; docks: Docks }) {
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
          atTop={atTop}
          docks={docks}
          theme={THEME}
          actions={EditorGroupActions}
          watermark={Watermark}
        />
      ) : (
        <div className="flex h-full flex-col">
          <TopRow />
          <div className="min-h-0 flex-1">
            {catalog.list?.length === 0 && catalog.failures.length > 0 && (
              <KubeconfigFailures failures={catalog.failures} />
            )}
          </div>
        </div>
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
  atTop,
  docks,
  theme,
  actions,
  watermark,
}: {
  space: string;
  area: Area;
  /** Whether it stands at the window's top. */
  atTop: boolean;
  docks: Docks;
  theme: DockviewTheme;
  actions: FunctionComponent<IDockviewHeaderActionsProps>;
  watermark: FunctionComponent<IWatermarkPanelProps>;
}) {
  const workbench = useWorkbench();
  const [api, setApi] = useState<DockviewApi>();
  const [host, setHost] = useState<HTMLDivElement | null>(null);
  const { top, begin } = useDockTop(api, atTop);
  const key = area === "editor" ? "editors" : "panelEditors";

  // Dockview 8.8 lays out a frame after its ResizeObserver fires
  // (watchElementResize defers to requestAnimationFrame), so the editors
  // trailed a dragged sash; laying out straight from the observer keeps up.
  useEffect(() => {
    if (!api || !host) return;
    let last = "";
    const layOut = () => {
      // A hidden element measures zero, which would collapse the grid: a
      // hidden part is 0 px high, not display:none (allotment 1.20.6).
      if (!host.offsetParent) return;
      // Whole pixels and deduplicated: a fractional devicePixelRatio would
      // otherwise lay out against itself.
      const { clientWidth: width, clientHeight: height } = host;
      if (width === 0 || height === 0) return;
      const size = `${String(width)}x${String(height)}`;
      if (size === last) return;
      last = size;
      api.layout(width, height);
    };
    const observer = new ResizeObserver(layOut);
    observer.observe(host);
    docks.add(layOut);
    return () => {
      observer.disconnect();
      docks.delete(layOut);
    };
  }, [api, docks, host]);

  useEffect(() => {
    if (!api) return;
    const save = () => {
      workbench.spaces.update(space, (state) => ({
        ...state,
        [key]: workbench.editors.layout(api),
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
        ready.fromJSON(workbench.editors.loaded(saved));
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
        [key]: workbench.editors.layout(ready),
      }));
    }
    workbench.editors.addPermanent(ready, area, space);
    if (ready.groups.length === 0) ready.addGroup();
    begin(ready);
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
      <DockTopContext value={top}>
        <DockviewReact
          theme={theme}
          components={COMPONENTS}
          tabComponents={TABS}
          prefixHeaderActionsComponent={GroupStart}
          rightHeaderActionsComponent={actions}
          watermarkComponent={watermark}
          noPanelsOverlay="emptyGroup"
          disableFloatingGroups={area === "editor"}
          disableAutoResizing
          onReady={onReady}
        />
      </DockTopContext>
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

/** The tabs that a group's actions never cover: the active one, and the permanent editor's. */
const KEPT_TABS = ".dv-active-tab, :has(.twigo-tab-permanent)";

/**
 * The width a group's actions may take without a tab giving way: the
 * strip's, less what it starts with, every tab at the width it asks for, the
 * space before the first tab and between the tabs, the overflow button, the
 * room to drag the window by in a strip at its top, what stands `after` the
 * actions and the space at the end. That room is held against the tabs too,
 * but in a strip too narrow for a list with its actions, whose tab it would
 * cut. Each measure also brings the active tab back into view, since dockview
 * does that only as a tab activates, before the actions settle: by the tab
 * list's own scroll, as dockview 8.8.3's `Tabs._scrollTabIntoView` does, since
 * `scrollIntoView` would scroll the split views around the strip too.
 */
function useActionsRoom(after: HTMLElement | null, onTop: boolean): ActionRoom {
  const [measured, setMeasured] = useState<ActionRoom>({
    room: undefined,
    most: 0,
    end: 0,
  });
  useLayoutEffect(() => {
    const strip = after?.closest<HTMLElement>(STRIP);
    const start = startOf(strip ?? null);
    const list = strip?.querySelector(".dv-tabs-container");
    if (!after || !strip || !start || !list) return;
    const measure = () => {
      const last = after.offsetWidth;
      const end = last > 0 ? ACTIONS_GAP + last : 0;
      const width = strip.clientWidth - start.offsetWidth - end;
      const free =
        width - OVERFLOW_BUTTON - (onTop ? DRAG_ROOM : 0) - ACTIONS_PADDING;
      strip.style.setProperty(
        "--twigo-drag-room",
        `${String(onTop && width >= STRIP_LEAVES ? DRAG_ROOM : 0)}px`,
      );
      const tabs = [...list.children] as HTMLElement[];
      const without = (kept: readonly HTMLElement[]) =>
        Math.max(
          0,
          kept.reduce(
            (left, tab, index) =>
              left - (index === 0 ? TABS_START : TABS_GAP) - tab.offsetWidth,
            free,
          ),
        );
      const room = without(tabs);
      const most = without(tabs.filter((tab) => tab.matches(KEPT_TABS)));
      setMeasured((was) =>
        was.room === room && was.most === most && was.end === end
          ? was
          : { room, most, end },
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
      for (const part of [strip, start, list, after, ...list.children]) {
        observer.observe(part);
      }
      measure();
    };
    // The actions take their stage in the frame that shows what came or went.
    const changed = new MutationObserver(() => {
      flushSync(watch);
    });
    changed.observe(list, { childList: true });
    changed.observe(start, { childList: true, subtree: true });
    watch();
    return () => {
      observer.disconnect();
      changed.disconnect();
    };
  }, [after, onTop]);
  return measured;
}

/** The right end of a group's strip: what its active editor puts there, and what stands `after` that. */
export function GroupActions({
  activePanel,
  panels,
  group,
  after,
}: IDockviewHeaderActionsProps & { after: ReactNode }) {
  const { onTop } = useTopPlace(group);
  const [last, setLast] = useState<HTMLDivElement | null>(null);
  const room = useActionsRoom(last, onTop);
  const params = readParams(
    activePanel && panels.includes(activePanel)
      ? activePanel.params
      : undefined,
  );
  return (
    <div
      style={{ columnGap: ACTIONS_GAP, paddingRight: ACTIONS_PADDING }}
      className="flex h-full items-center"
    >
      <ActionRoomContext value={room}>
        {params && <EditorActions key={params.uri} uri={params.uri} />}
      </ActionRoomContext>
      <div
        ref={setLast}
        className="flex shrink-0 items-center gap-1 empty:hidden"
      >
        {after}
      </div>
    </div>
  );
}

function EditorActions({ uri }: { uri: string }) {
  const { editors } = useWorkbench();
  const provider = editors.resolve(uri);
  if (!provider?.actions) return null;
  const Actions = provider.actions;
  return (
    <PanelBoundary
      label="Actions"
      fallback={(crash) => <PartCrash crash={crash} iconOnly />}
    >
      <Actions uri={uri} />
    </PanelBoundary>
  );
}

function EditorGroupActions(props: IDockviewHeaderActionsProps) {
  return <GroupActions {...props} after={<GroupEnd group={props.group} />} />;
}

export function EditorTab(props: IDockviewPanelHeaderProps) {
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

/** What a session's tab says after its title; nothing of one that runs. */
const SAID = {
  connecting: "Connecting",
  ended: "ended",
  failed: "Failed",
} as const;

/** Names the tab that `inside` stands in by its title and `said`, since dockview names it by the title alone: anew with each title, and with each group, where it makes another tab. */
function useTabName(
  api: DockviewPanelApi,
  inside: RefObject<HTMLElement | null>,
  title: string,
  said: string | undefined,
): void {
  const subscribe = useCallback(
    (changed: () => void) => {
      const listener = api.onDidGroupChange(changed);
      return () => {
        listener.dispose();
      };
    },
    [api],
  );
  const group = useSyncExternalStore(subscribe, () => api.group.id);
  useLayoutEffect(() => {
    inside.current
      ?.closest("[role=tab]")
      ?.setAttribute("aria-label", said ? `${title} ${said}` : title);
  }, [inside, title, said, group]);
}

function TabBody({ api, params: raw, tabLocation }: IDockviewPanelHeaderProps) {
  const { editors } = useWorkbench();
  useChanges(editors.changes);
  const params = readParams(raw);
  const provider = params && editors.resolve(params.uri);
  const dirty = params !== undefined && editors.isDirty(params.uri);
  useChanges(provider?.session?.changes ?? NEVER);
  const state = params && provider?.session?.state(params.uri);
  const title = api.title ?? "";
  const said = state && state !== "running" ? SAID[state] : undefined;
  const body = useRef<HTMLDivElement>(null);
  useTabName(api, body, title, said);
  if (params && provider?.icon && editors.isPermanent(params.uri)) {
    const Icon = provider.icon;
    const overflow = tabLocation === "headerOverflow";
    return (
      <TabTooltip
        tooltip={() => provider.tooltip?.(new URL(params.uri))}
        className="twigo-tab-permanent flex h-full items-center gap-2 text-body"
      >
        <span
          {...(overflow
            ? { "aria-hidden": true }
            : { role: "img", "aria-label": title })}
          className="flex"
        >
          <Icon uri={params.uri} className="size-4 shrink-0 text-support" />
        </span>
        {overflow && <span>{title}</span>}
      </TabTooltip>
    );
  }
  const cutInTheMiddle =
    provider?.titleEndTells === true ||
    (params && provider?.scope?.(new URL(params.uri))) !== undefined;
  return (
    <TabTooltip
      tooltip={() => params && provider?.tooltip?.(new URL(params.uri))}
      ref={body}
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
      {said !== undefined && " "}
      {state === "ended" && (
        <span className="shrink-0 text-xs text-quiet">{SAID.ended}</span>
      )}
      {state === "connecting" && (
        <StatusDot tone="idle" pulse label={SAID.connecting} />
      )}
      {state === "failed" && <StatusDot tone="error" label={SAID.failed} />}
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
 * whose `when` holds, else how to open something.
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
