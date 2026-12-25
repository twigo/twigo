import type { ComponentType } from "react";
import type {
  DockviewApi,
  IDockviewPanel,
  SerializedDockview,
} from "dockview-react";
import { Changes } from "../changes";
import { isTypingTarget, type ContextKeys } from "../contextkey/service";
import { scopeWords } from "../spaces/scope";
import { KIND, parseAddress, SHARE } from "./address";
import { EditorFocus } from "./focus";

export interface EditorProps {
  readonly uri: string;
}

/** Where editors open: the editor area, or the panel, which holds sessions such as logs (ARCHITECTURE 4.1). */
export type Area = "editor" | "panel";

/** How a session stands, as its tab says it: a running session says nothing. */
export type SessionState = "connecting" | "running" | "ended" | "failed";

/** The sessions of one kind of editor: how each stands by its URI, and when one moves. */
export interface SessionStates {
  readonly changes: Changes;
  /** Undefined for a URI that has no session to tell of. */
  state(uri: string): SessionState | undefined;
}

/**
 * An editor pane for a kind of address (ARCHITECTURE 4.3). The resolver takes
 * the provider with the highest priority, as VS Code's editor resolver does.
 */
export interface EditorProvider {
  /** The `<kind>` of the addresses it opens, which is also the `editor.type` context key; it is lower case with hyphens between words, and `share` is the workbench's own. */
  readonly kind: string;
  readonly priority?: number;
  /** Where its editors open; the editor area by default. */
  readonly area?: Area;
  readonly title: (uri: URL) => string;
  /** The title ends in what tells tabs apart, a name or a port: a tab too narrow for it cuts the title in the middle, else at its end. */
  readonly titleEndTells?: boolean;
  /** What the tab's tooltip says: where the editor's subject is, from its context down. */
  readonly tooltip?: (uri: URL) => string | undefined;
  /** The namespaces chosen for the editor, as a pinned list's are, which its tab says after its name; none where it shows the space's (ARCHITECTURE 4.2). */
  readonly scope?: (uri: URL) => readonly string[] | undefined;
  /** Fires where an answer of `scope` may have changed. */
  readonly scopeChanges?: Changes;
  /** For an editor that is a session, such as logs or a shell: what its tab says of how the session stands. */
  readonly session?: SessionStates;
  /** The tab's icon, which may depend on the URI (the kind of a list). */
  readonly icon?: ComponentType<{ uri: string; className?: string }>;
  /**
   * The editor a space always has, as the first tab of its editor area's first
   * group (ARCHITECTURE 4.3): its address in a space, or none where the space
   * has none. Its tab draws its `icon` alone, and nothing drags it, drops a tab
   * before it or closes it.
   */
  readonly permanent?: (space: string) => string | undefined;
  readonly component: ComponentType<EditorProps>;
  /** What the editor shows at the right of its group's tab strip while it is the group's active one. */
  readonly actions?: ComponentType<EditorProps>;
  /**
   * Read as the person closes the editor: what it keeps to come back, as the
   * function that brings it back where reopening it would open its URI anew.
   * A session cannot be restored, so a shell's starts a new one.
   */
  readonly keep?: (uri: string) => () => void;
}

/** A place in an editor that `@` in quick access goes to, such as a YAML key. */
export interface EditorSymbol {
  readonly label: string;
  readonly detail?: string;
  reveal(): void;
}

/** What a dockview panel of an editor carries; it is also what a layout saves. */
export interface EditorParams {
  readonly uri: string;
  /** A preview tab: italic, and replaced by the next preview in its group. */
  readonly preview: boolean;
}

export interface OpenOptions {
  readonly preview?: boolean;
  readonly side?: boolean;
  /**
   * The open did not come from the person's own act, such as the answer to a
   * request, or the person's keys belong to a list that goes on, such as the
   * side bar's. The editor then takes the focus only from the page and from
   * the dock's own elements, never from anything outside the editors or from
   * another editor's content. Without it the person asked, and the editor
   * opened takes the focus from whatever held it but a field outside the
   * editors.
   */
  readonly preserveFocus?: boolean;
}

export const EDITOR_COMPONENT = "editor";
export const EDITOR_TAB = "editor-tab";

const CLOSED_LIMIT = 20;

/**
 * Layers that give the focus back themselves when they go, and so are not
 * where it returns to. Dockview's floating group is a `role=dialog` too, and
 * stays where it is.
 */
const LAYERS =
  "[data-slot=quick-input], [role=dialog]:not(.dv-resize-container), [role=alertdialog], [role=menu], [data-sonner-toaster]";

/** An editor the person closed, as {@link Editors.dismiss} remembers it. */
interface Closed {
  readonly uri: string;
  readonly kind: string;
  readonly space: string | undefined;
  readonly reopen: (() => void) | undefined;
}

/**
 * Opens editors in the active space's editor area and its panel. Each area
 * attaches its dockview while it is mounted; panels are keyed by URI, so
 * opening an open URI focuses it, in whichever area holds it.
 */
export class Editors {
  readonly changes = new Changes();
  /** Moves when a session of any provider does. */
  readonly sessionChanges = new Changes();
  /** What takes each drawn editor's keyboard focus. */
  readonly focus = new EditorFocus();
  readonly #providers = new Set<EditorProvider>();
  readonly #symbols = new Map<string, readonly EditorSymbol[]>();
  readonly #closed = new Set<(uri: string) => void>();
  readonly #openedAgain = new Set<(uri: string) => void>();
  readonly #dirty = new Set<string>();
  readonly #apis = new Map<Area, DockviewApi>();
  /** The space each mounted area shows. */
  readonly #spaces = new Map<Area, string>();
  /** Editors of a space whose dock is not shown, to open when it is. */
  readonly #waiting = new Map<
    string,
    {
      readonly space: string;
      readonly area: Area;
      readonly options: OpenOptions;
    }
  >();
  /** Editors of a space whose dock is not shown, to close when it is. */
  readonly #leaving = new Map<
    string,
    { readonly space: string; readonly area: Area }
  >();
  /** Tabs {@link add} keeps until their space shows or its group holds a tab. */
  readonly #adding = new Map<
    string,
    { readonly space: string; readonly area: Area }
  >();
  /**
   * What each editor is called, as its provider or the editor says it, without
   * the namespaces its tab adds when the editor owns them. A saved layout holds
   * these names ({@link layout}), and {@link attach} reads them back from it.
   */
  readonly #names = new Map<string, string>();
  #closing: Closed[] = [];
  /** The last element outside the panel to hold the focus: where it goes back to when the panel hides. */
  #outside: HTMLElement | undefined;
  #active: string | undefined;
  #keysHeld = false;

  /**
   * `reveal` shows a hidden area before an editor opens in it, `hidePanel`
   * hides the panel and leaves its maximize, `saved` reads the layout a space
   * keeps for an area, and `onScreen` says whether an area is on screen: not
   * a hidden panel, nor the editor area under a maximized one, which take no
   * focus.
   */
  constructor(
    private readonly keys: ContextKeys,
    private readonly reveal: (area: Area) => void,
    private readonly hidePanel: () => void,
    private readonly saved: (space: string, area: Area) => unknown,
    readonly onScreen: (area: Area) => boolean,
  ) {}

  register(provider: EditorProvider): () => void {
    if (provider.kind === SHARE || !KIND.test(provider.kind)) {
      throw new Error(`${provider.kind} is not a kind`);
    }
    this.#providers.add(provider);
    const rescoped = provider.scopeChanges?.subscribe(() => {
      let moved = false;
      for (const api of this.#apis.values()) {
        for (const panel of api.panels) {
          if (this.resolve(panel.id) === provider) {
            moved = this.#retitle(panel) || moved;
          }
        }
      }
      if (moved) this.changes.emit();
    });
    const sessions = provider.session?.changes.subscribe(() => {
      this.sessionChanges.emit();
    });
    this.changes.emit();
    return () => {
      rescoped?.();
      sessions?.();
      this.#providers.delete(provider);
      this.changes.emit();
    };
  }

  resolve(uri: string): EditorProvider | undefined {
    const address = parseAddress(uri);
    if (!address || address.shared) return undefined;
    let best: EditorProvider | undefined;
    for (const provider of this.#providers) {
      if (provider.kind !== address.kind) continue;
      if (!best || (provider.priority ?? 0) > (best.priority ?? 0))
        best = provider;
    }
    return best;
  }

  /** The URI of the editor area's active editor; the panel's does not count. */
  get active(): string | undefined {
    return this.#active;
  }

  holds(area: Area): boolean {
    return (this.#apis.get(area)?.panels.length ?? 0) > 0;
  }

  /** How many of the panel's editors hold a session that connects or runs, while the panel is that of `space`. */
  sessionsIn(space: string): number {
    if (this.#spaces.get("panel") !== space) return 0;
    const panels = this.#apis.get("panel")?.panels ?? [];
    return panels.filter(({ id }) => {
      const state = this.resolve(id)?.session?.state(id);
      return state === "connecting" || state === "running";
    }).length;
  }

  /** The active editor of an area. */
  activeIn(area: Area): string | undefined {
    const panel = this.#apis.get(area)?.activePanel;
    return panel && paramsOf(panel)?.uri;
  }

  /** Whether the editor is its area's active one, with the area on screen. */
  shows(uri: string): boolean {
    const area = this.resolve(uri)?.area ?? "editor";
    return this.onScreen(area) && this.activeIn(area) === uri;
  }

  /**
   * Tells `listener` the URI of each editor that closes, and of each open
   * that waited for a space and is forgotten, unless that space's saved layout
   * holds the editor. Moving an editor to another group closes none (dockview
   * reports no removal while it moves a panel), and neither does a space
   * giving way to another.
   */
  onClose(listener: (uri: string) => void): () => void {
    this.#closed.add(listener);
    return () => {
      this.#closed.delete(listener);
    };
  }

  /**
   * Tells `listener` the URI of each {@link open} that reaches an editor
   * already open, which it only brings to the front, as Open among what waits
   * does for an agent's draft whose tab is in front.
   */
  onOpenedAgain(listener: (uri: string) => void): () => void {
    this.#openedAgain.add(listener);
    return () => {
      this.#openedAgain.delete(listener);
    };
  }

  /** The permanent editor of the editor area that `space` has, if it has one. */
  permanentOf(space: string): string | undefined {
    for (const provider of this.#providers) {
      if ((provider.area ?? "editor") !== "editor") continue;
      const uri = provider.permanent?.(space);
      if (uri !== undefined) return uri;
    }
    return undefined;
  }

  /** Whether the editor is its space's permanent one (see {@link EditorProvider.permanent}). */
  isPermanent(uri: string): boolean {
    const space = parseAddress(uri)?.space;
    return space !== undefined && this.resolve(uri)?.permanent?.(space) === uri;
  }

  sharesGroupWithPermanent(uri: string): boolean {
    return (
      this.#find(uri)?.panel.group.panels.some((panel) =>
        this.isPermanent(panel.id),
      ) ?? false
    );
  }

  /**
   * Puts the permanent editors of `area` that `space` has, and `api` lacks,
   * first in its first group, as the area's layout is made. With no editor in
   * the layout the first becomes the active one, as at a first start; a layout
   * saved without it keeps its own active editor.
   */
  addPermanent(api: DockviewApi, area: Area, space: string): void {
    for (const provider of this.#providers) {
      const uri =
        (provider.area ?? "editor") === area
          ? provider.permanent?.(space)
          : undefined;
      if (uri === undefined || api.getPanel(uri)) continue;
      const [group] = api.groups;
      api.addPanel({
        ...this.#panelOf(uri, provider, false),
        ...(group && {
          position: { referenceGroup: group, index: 0 },
          inactive: api.panels.length > 0,
        }),
      });
    }
  }

  /**
   * An area's dockview while it is mounted, and the space it shows. What
   * waited for the space opens in it; what waited for another is forgotten,
   * since the person went elsewhere, and reported as closed to whoever kept
   * something for it, unless that space's saved layout holds the editor, which
   * is then still open there. What was closed for the space closes in it,
   * and what {@link add} kept for it is added, however many other spaces came
   * first. The area on screen takes the focus that fell to the page, which the
   * other, inert, would refuse.
   */
  attach(api: DockviewApi, area: Area, space: string): () => void {
    this.#apis.set(area, api);
    this.#spaces.set(area, space);
    const active = api.onDidActivePanelChange(({ panel }) => {
      if (area === "editor") this.#setActive(panel);
      else this.changes.emit();
    });
    const removal = api.onDidRemovePanel((panel) => {
      this.#notifyClosed(panel.id);
      if (area === "panel") this.changes.emit();
    });
    for (const panel of api.panels) {
      if (!this.#names.has(panel.id)) {
        this.#names.set(panel.id, panel.title ?? panel.id);
      }
      if (this.#retitle(panel)) this.changes.emit();
    }
    const added =
      area === "panel"
        ? api.onDidAddPanel(() => {
            this.changes.emit();
          })
        : undefined;
    const dragged = api.onWillDragPanel(({ nativeEvent, panel }) => {
      if (this.isPermanent(panel.id)) nativeEvent.preventDefault();
    });
    const draggedGroup = api.onWillDragGroup(({ nativeEvent, group }) => {
      if (group.panels.some((panel) => this.isPermanent(panel.id))) {
        nativeEvent.preventDefault();
      }
    });
    const dropped = api.onWillDrop((event) => {
      const [first] = event.group?.panels ?? [];
      if (event.index === 0 && first && this.isPermanent(first.id)) {
        event.preventDefault();
      }
    });
    const focusin = (event: FocusEvent) => {
      const { target } = event;
      if (
        target instanceof HTMLElement &&
        !this.#inArea("panel", target) &&
        !target.closest(LAYERS)
      ) {
        this.#outside = target;
      }
    };
    if (area === "panel") document.addEventListener("focusin", focusin);
    if (area === "editor") this.#setActive(api.activePanel);
    this.#placeAdded(api, area, space);
    if (area === this.#front) this.keepFocus(area);
    for (const [uri, later] of [...this.#leaving]) {
      if (later.area !== area || later.space !== space) continue;
      this.#leaving.delete(uri);
      api.getPanel(uri)?.api.close();
    }
    for (const [uri, later] of [...this.#waiting]) {
      if (later.area !== area) continue;
      this.#waiting.delete(uri);
      if (later.space === space) this.open(uri, later.options);
      else if (!hasPanel(this.saved(later.space, later.area), uri)) {
        this.#notifyClosed(uri);
      }
    }
    return () => {
      active.dispose();
      removal.dispose();
      added?.dispose();
      dragged.dispose();
      draggedGroup.dispose();
      dropped.dispose();
      if (area === "panel") document.removeEventListener("focusin", focusin);
      if (this.#apis.get(area) === api) {
        this.#apis.delete(area);
        this.#spaces.delete(area);
        if (area === "editor") this.#setActive(undefined);
      }
    };
  }

  /**
   * Opens an editor in its provider's area: in the area's active group, or
   * with `side` in a new group to its right. An open URI is focused where
   * it is, since a URI is one panel. One that belongs to another space than
   * the area shows opens when that space comes next.
   */
  open(uri: string, options: OpenOptions = {}): void {
    const { preview = false, side = false, preserveFocus = false } = options;
    const provider = this.resolve(uri);
    if (!provider) throw new Error(`no editor opens ${uri}`);
    this.#leaving.delete(uri);
    const area = provider.area ?? "editor";
    const space = parseAddress(uri)?.space;
    if (space !== undefined && this.#spaces.get(area) !== space) {
      this.#waiting.set(uri, { space, area, options });
      return;
    }
    const open = this.#find(uri);
    if (open) {
      if (!preview) this.pin(uri);
      this.reveal(open.area);
      open.panel.api.setActive();
      this.#focusOpened(open.area, open.panel, preserveFocus);
      for (const again of this.#openedAgain) again(uri);
      return;
    }
    const api = this.#apis.get(area);
    if (!api) throw new Error(`no ${area} area is mounted`);
    this.reveal(area);
    const group = api.activeGroup;
    // Changes of its own pin an editor that opens again.
    const previewed = preview && !this.#dirty.has(uri);
    const replaced =
      previewed && !side
        ? group?.panels.find((panel) => paramsOf(panel)?.preview)
        : undefined;
    const panel = api.addPanel({
      ...this.#panelOf(uri, provider, previewed),
      ...(group && {
        position: side
          ? { referenceGroup: group, direction: "right" }
          : {
              referenceGroup: group,
              ...(replaced && { index: group.panels.indexOf(replaced) }),
            },
      }),
    });
    replaced?.api.close();
    const shown = this.#spaces.get(area);
    if (shown !== undefined) this.#placeAdded(api, area, shown);
    this.#focusOpened(area, panel, preserveFocus);
  }

  /**
   * Adds an editor as a tab that is not active, in the active group of its
   * area in its space, and moves nothing on screen and not the focus, as an
   * agent's open does while the person works (ARCHITECTURE 4.3). Where that
   * group is on screen and holds no tab, as in a space with no permanent
   * editor, or the space is not shown, the tab waits until the group holds
   * one or the space shows, and is its area's active editor then if the area
   * has no other. An editor already open stays as it is.
   */
  add(uri: string): void {
    const provider = this.resolve(uri);
    if (!provider) throw new Error(`no editor opens ${uri}`);
    const space = parseAddress(uri)?.space;
    if (space === undefined) throw new Error(`${uri} is of no space`);
    if (this.#find(uri)) return;
    const area = provider.area ?? "editor";
    const api =
      this.#spaces.get(area) === space ? this.#apis.get(area) : undefined;
    if (
      api &&
      (!this.onScreen(area) || (api.activeGroup?.panels.length ?? 0) > 0)
    ) {
      this.#place(api, uri, provider);
    } else {
      this.#adding.set(uri, { space, area });
    }
  }

  /**
   * Leaves the keys out of the editors for an agent's open while another app
   * has the focus (ARCHITECTURE 4.3): until the person presses a key or a
   * pointer button in the page, the registry gives no group and no editor the
   * focus through {@link #focus}, whatever asks for it, an open, a close, a
   * space that shows or a dialog or quick access that gives it back, so a
   * focus that falls to the page stays there, where no bare key and no key of
   * an editor's or a list's scope runs. {@link returnFocus} still gives the
   * focus back to the element a dialog or quick access took it from, an
   * editor's too, as the person left the keys there.
   */
  holdKeys(): void {
    if (this.#keysHeld) return;
    this.#keysHeld = true;
    const release = () => {
      this.#keysHeld = false;
      window.removeEventListener("keydown", release, true);
      window.removeEventListener("pointerdown", release, true);
    };
    window.addEventListener("keydown", release, true);
    window.addEventListener("pointerdown", release, true);
  }

  /**
   * A click on an editor's tab, as VS Code's tab control does on mouse down:
   * the editor shows, its group becomes the active one, and the editor takes
   * the focus through its provider's `focus`. A preview stays one.
   */
  activate(uri: string): void {
    const open = this.#find(uri);
    if (!open) return;
    open.panel.api.setActive();
    this.#focusIn(open.area);
  }

  /** Turns a preview tab into an ordinary one. */
  pin(uri: string): void {
    const panel = this.#find(uri)?.panel;
    const params = panel && paramsOf(panel);
    if (!panel || !params?.preview) return;
    panel.api.updateParameters({ ...params, preview: false });
  }

  /** Whether the editor holds changes that nothing has applied yet; its tab says so. */
  isDirty(uri: string): boolean {
    return this.#dirty.has(uri);
  }

  /**
   * An editor with changes of its own marks its tab and pins it, so the next
   * preview does not replace it. The mark outlives the tab, as the changes
   * do: a tab that opens again for the URI shows it.
   */
  setDirty(uri: string, dirty: boolean): void {
    if (this.#dirty.has(uri) === dirty) return;
    if (dirty) {
      this.#dirty.add(uri);
      this.pin(uri);
    } else {
      this.#dirty.delete(uri);
    }
    this.changes.emit();
  }

  /** An editor publishes its symbols while it shows them. */
  publishSymbols(uri: string, symbols: readonly EditorSymbol[]): () => void {
    this.#symbols.set(uri, symbols);
    return () => {
      if (this.#symbols.get(uri) === symbols) this.#symbols.delete(uri);
    };
  }

  symbols(uri: string): readonly EditorSymbol[] {
    return this.#symbols.get(uri) ?? [];
  }

  /** What an open editor is called, without the namespaces its tab adds when they are its own. */
  title(uri: string): string | undefined {
    return this.#find(uri) && this.#names.get(uri);
  }

  /**
   * The layout a dock loads: each panel named by the title it was saved
   * with, unless its editor has named it since, and its tab given the words
   * it shows from that name and the editor's scope, so a tab its space brings
   * back reads them from its first paint.
   */
  loaded(saved: SerializedDockview): SerializedDockview {
    const panels = Object.fromEntries(
      Object.entries(saved.panels).map(([uri, panel]) => {
        if (!this.#names.has(uri) && panel.title !== undefined) {
          this.#names.set(uri, panel.title);
        }
        const name = this.#names.get(uri);
        const provider = this.resolve(uri);
        return [
          uri,
          name !== undefined && provider
            ? { ...panel, title: this.#shown(provider, uri, name) }
            : panel,
        ];
      }),
    );
    return { ...saved, panels };
  }

  /**
   * An area's layout as its space keeps it: each panel holds what its editor
   * is called, not the words its tab shows, which {@link loaded} makes again
   * from that title and the editor's scope as the layout comes back.
   */
  layout(api: DockviewApi): SerializedDockview {
    const layout = api.toJSON();
    for (const [uri, panel] of Object.entries(layout.panels)) {
      const name = this.#names.get(uri);
      if (name !== undefined) panel.title = name;
    }
    return layout;
  }

  /**
   * Renames an open editor, once the editor knows a better title: its tab
   * says the new name, with the namespaces the editor owns after it, and is
   * named by those words. A restored layout's editors mount before their dock
   * is attached, so a title set then waits for the attach.
   */
  setTitle(uri: string, title: string): void {
    const renamed = this.#names.get(uri) !== title;
    this.#names.set(uri, title);
    const panel = this.#find(uri)?.panel;
    if (panel && (this.#retitle(panel) || renamed)) this.changes.emit();
  }

  /**
   * Closes an editor, unless it is its space's permanent one. One that belongs
   * to another space than its area shows closes when that space's dock is
   * mounted, as an open for it waits.
   */
  close(uri: string): void {
    if (this.isPermanent(uri)) return;
    this.#waiting.delete(uri);
    const open = this.#find(uri);
    if (open) {
      open.panel.api.close();
      this.keepFocus(open.area);
      return;
    }
    const provider = this.resolve(uri);
    const space = provider && parseAddress(uri)?.space;
    const area = provider?.area ?? "editor";
    if (space !== undefined && this.#spaces.get(area) !== space) {
      this.#leaving.set(uri, { space, area });
    }
  }

  /**
   * Closes an editor at the person's own act: its tab's X, a middle click or
   * a key. The panel's last editor going this way hides the panel, which
   * leaves its maximize, and gives the focus back to the element that held it
   * before the panel took it, else to the editor area's active editor; closed
   * by the app, as {@link close} does, the panel stays as it is. The editor
   * can be brought back with {@link reopen}. A permanent editor stays.
   */
  dismiss(uri: string): void {
    if (this.isPermanent(uri)) return;
    const open = this.#find(uri);
    if (!open) {
      this.close(uri);
      return;
    }
    const provider = this.resolve(uri);
    if (provider) {
      this.#closing = [
        ...this.#closing.filter((closed) => closed.uri !== uri),
        {
          uri,
          kind: provider.kind,
          space: parseAddress(uri)?.space,
          reopen: provider.keep?.(uri),
        },
      ].slice(-CLOSED_LIMIT);
    }
    const last =
      open.area === "panel" && this.#apis.get("panel")?.panels.length === 1;
    if (!last) {
      this.close(uri);
      this.changes.emit();
      return;
    }
    this.#waiting.delete(uri);
    open.panel.api.close();
    const focused = document.activeElement;
    const held =
      focused === null ||
      focused === document.body ||
      this.#inArea("panel", focused);
    const before = this.#outside;
    this.hidePanel();
    if (held) this.returnFocus(before);
    this.changes.emit();
  }

  /**
   * The editor the person closed last in a space, whose kind is `kind` when
   * one is given, unless it is open again.
   */
  lastClosed(space: string, kind?: string): string | undefined {
    return this.#lastClosed(space, kind)?.uri;
  }

  /** Brings back what {@link lastClosed} tells of, if there is one. */
  reopen(space: string, kind?: string): void {
    const closed = this.#lastClosed(space, kind);
    if (!closed) return;
    this.#closing.splice(this.#closing.indexOf(closed), 1);
    if (closed.reopen) closed.reopen();
    else this.open(closed.uri);
  }

  /** Moves an area's active editor into a new group beside its own. */
  moveActive(side: "right" | "bottom", area: Area = "editor"): void {
    const panel = this.#apis.get(area)?.activePanel;
    if (!panel || panel.group.panels.length < 2 || this.isPermanent(panel.id)) {
      return;
    }
    panel.api.moveTo({ group: panel.group, position: side });
    this.keepFocus(area);
  }

  /**
   * An editor that opens, closes or moves, or a space that shows, takes a
   * focused element away, and the browser puts the keyboard focus on the page,
   * where no key reaches an editor; a group that already took it holds it for
   * nothing but its keys. The active group then takes it, and an editor that
   * can hold it, its own; an area with no editor left gives it to the editor
   * area.
   */
  keepFocus(area: Area): void {
    const focused = document.activeElement;
    if (focused !== document.body && !this.#groupHolds(focused)) return;
    this.#focusIn(this.activeIn(area) === undefined ? "editor" : area);
  }

  /**
   * A part that is hidden or covered keeps the focus it held, since it loses
   * its height and not its elements, and the keys go on to what nobody sees.
   * The focus inside `from` moves to the active editor of the area the person
   * works in, or off the page when that area has none.
   */
  releaseFocus(from: Element): void {
    if (!from.contains(document.activeElement)) return;
    this.#focusIn(this.#front);
    const focused = document.activeElement;
    if (focused instanceof HTMLElement && from.contains(focused)) {
      focused.blur();
    }
  }

  /**
   * Gives the focus back to the element that held it before quick access or
   * a dialog took it, or, when that cannot take it any more (inert with its
   * part, hidden or gone) or there was none, to the editor area's active
   * editor, and to the panel's when the editor area cannot take it (covered,
   * or with no editor), as {@link releaseFocus} does: the page's body would
   * take it, and no key does anything there. What held it meanwhile lets go:
   * quick access's field would keep it until the widget unmounts, which is
   * after the accepted command has opened its editor. While {@link holdKeys}
   * holds, only that element takes it back, as the person left the keys
   * there, and otherwise the focus stays on the page.
   */
  returnFocus(to: Element | null | undefined): void {
    const held = document.activeElement;
    if (to instanceof HTMLElement && to !== document.body && to.isConnected) {
      to.focus();
      if (document.activeElement === to) return;
    }
    if (!this.#focusIn("editor")) this.#focusIn("panel");
    if (document.activeElement === held && held instanceof HTMLElement) {
      held.blur();
    }
  }

  /** The area the person works in: the editor area, or the panel while it covers it. */
  get #front(): Area {
    return this.onScreen("editor") ? "editor" : "panel";
  }

  /**
   * Gives the focus to an area's active group and editor, if the area is on
   * screen and has one, and tells whether it holds the focus now. The group
   * that an area with no editor keeps does nothing with a key.
   */
  #focusIn(area: Area): boolean {
    const uri = this.activeIn(area);
    if (uri === undefined || !this.onScreen(area)) return false;
    this.#focus(area, uri);
    return (
      this.#apis
        .get(area)
        ?.groups.some((group) =>
          group.element.contains(document.activeElement),
        ) ?? false
    );
  }

  /**
   * What an open does to the focus (see {@link OpenOptions.preserveFocus}). A
   * field outside the editors, or in the editor opened, keeps it either way.
   */
  #focusOpened(
    area: Area,
    panel: IDockviewPanel,
    preserveFocus: boolean,
  ): void {
    const focused = document.activeElement;
    const content = panel.view.content.element;
    if (
      isTypingTarget(focused) &&
      (!this.#inGroup(focused) || content.contains(focused))
    ) {
      return;
    }
    const fell = focused === null || focused === document.body;
    if (
      preserveFocus &&
      !fell &&
      (!this.#inGroup(focused) || this.#inOtherEditor(focused, panel))
    ) {
      return;
    }
    this.#focus(area, panel.id);
  }

  /**
   * Gives an area's active group the focus, and the editor `uri` its own,
   * which it does not while {@link holdKeys} holds: one of the two places the
   * registry gives the focus, as the other, {@link returnFocus}, gives it back
   * to the element it was taken from, held or not, where the person left the
   * keys.
   */
  #focus(area: Area, uri: string | undefined): void {
    if (this.#keysHeld) return;
    this.#apis.get(area)?.focus();
    if (uri !== undefined) this.focus.request(uri);
  }

  /** A tab that is not active in the area's active group, or the area's active editor where it has none. */
  #place(api: DockviewApi, uri: string, provider: EditorProvider): void {
    const group = api.activeGroup;
    api.addPanel({
      ...this.#panelOf(uri, provider, false),
      ...(group && { position: { referenceGroup: group }, inactive: true }),
    });
  }

  /** Places what {@link add} kept for `space` in `area`, now that it shows. */
  #placeAdded(api: DockviewApi, area: Area, space: string): void {
    for (const [uri, later] of [...this.#adding]) {
      if (later.area !== area || later.space !== space) continue;
      this.#adding.delete(uri);
      const provider = this.resolve(uri);
      if (provider && !api.getPanel(uri)) this.#place(api, uri, provider);
    }
  }

  #groupHolds(element: Element | null): boolean {
    for (const api of this.#apis.values()) {
      if (api.groups.some((group) => group.element === element)) return true;
    }
    return false;
  }

  #lastClosed(space: string, kind?: string): Closed | undefined {
    const found = this.#closing.filter(
      (closed) =>
        (closed.space === undefined || closed.space === space) &&
        (kind === undefined || closed.kind === kind) &&
        !this.#find(closed.uri),
    );
    return found[found.length - 1];
  }

  #inArea(area: Area, element: Element | null): boolean {
    return (
      this.#apis
        .get(area)
        ?.groups.some((group) => group.element.contains(element)) ?? false
    );
  }

  #inGroup(element: Element | null): boolean {
    for (const api of this.#apis.values()) {
      if (api.groups.some((group) => group.element.contains(element))) {
        return true;
      }
    }
    return false;
  }

  #inOtherEditor(element: Element | null, except: IDockviewPanel): boolean {
    for (const api of this.#apis.values()) {
      if (
        api.panels.some(
          (panel) =>
            panel !== except && panel.view.content.element.contains(element),
        )
      ) {
        return true;
      }
    }
    return false;
  }

  #find(uri: string): { area: Area; panel: IDockviewPanel } | undefined {
    for (const [area, api] of this.#apis) {
      const panel = api.getPanel(uri);
      if (panel) return { area, panel };
    }
    return undefined;
  }

  #panelOf(uri: string, provider: EditorProvider, preview: boolean) {
    const name = provider.title(new URL(uri));
    this.#names.set(uri, name);
    const params: EditorParams = { uri, preview };
    return {
      id: uri,
      component: EDITOR_COMPONENT,
      tabComponent: EDITOR_TAB,
      title: this.#shown(provider, uri, name),
      params,
    };
  }

  #shown(provider: EditorProvider, uri: string, name: string): string {
    const own = provider.scope?.(new URL(uri));
    return own ? `${name} · ${scopeWords(own).all}` : name;
  }

  #retitle(panel: IDockviewPanel): boolean {
    const name = this.#names.get(panel.id);
    const provider = this.resolve(panel.id);
    if (name === undefined || !provider) return false;
    const shown = this.#shown(provider, panel.id, name);
    if (panel.title === shown) return false;
    panel.api.setTitle(shown);
    return true;
  }

  #notifyClosed(uri: string): void {
    this.#names.delete(uri);
    this.focus.closed(uri);
    for (const closed of this.#closed) closed(uri);
  }

  #setActive(panel: IDockviewPanel | undefined) {
    const uri = panel && paramsOf(panel)?.uri;
    if (uri === this.#active) return;
    this.#active = uri;
    this.keys.set("editor.open", uri !== undefined);
    this.keys.set(
      "editor.permanent",
      uri !== undefined && this.isPermanent(uri),
    );
    this.keys.set(
      "editor.type",
      uri === undefined ? undefined : this.resolve(uri)?.kind,
    );
    this.changes.emit();
  }
}

/** Whether a saved layout holds a panel; it is read back unchecked, so it is checked. */
function hasPanel(layout: unknown, id: string): boolean {
  if (typeof layout !== "object" || layout === null) return false;
  const { panels } = layout as { panels?: unknown };
  return typeof panels === "object" && panels !== null && id in panels;
}

export function paramsOf(panel: IDockviewPanel): EditorParams | undefined {
  return readParams(panel.params);
}

/** Panel params come back from saved layouts too, so they are checked. */
export function readParams(params: unknown): EditorParams | undefined {
  if (typeof params !== "object" || params === null) return undefined;
  const { uri, preview } = params as Record<string, unknown>;
  if (typeof uri !== "string") return undefined;
  return { uri, preview: preview === true };
}
