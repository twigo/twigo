import type { Backend, Frames, KeyboardLayout } from "@twigo/protocol";
import { toIpcError } from "@twigo/protocol";
import { notify, type Action, type ActionGroups } from "@twigo/ui";
import { AgentOpens } from "./agents/opens";
import { Agents } from "./agents/service";
import { Approvals } from "./approvals/service";
import { commandAction, menuActions } from "./commands/actions";
import { Menus, type MenuId } from "./commands/menus";
import { Commands } from "./commands/registry";
import { WORKBENCH_KEYS } from "./contextkey/keys";
import { ContextKeyRegistry } from "./contextkey/registry";
import { ContextKeys } from "./contextkey/service";
import { EditorBuffers } from "./editors/buffers";
import { RecentEditors } from "./editors/recent";
import { Editors } from "./editors/registry";
import { ShellEnvironmentStatus } from "./environment";
import type { Platform } from "./keybindings/chord";
import { Credentials } from "./credentials";
import type { Lookup } from "./contextkey/when";
import { Keybindings } from "./keybindings/service";
import { UserKeybindings } from "./keybindings/user";
import { Lists } from "./lists/service";
import { notifyError } from "./notifyError";
import { CANCEL_COUNTDOWN, Operations, UNDO } from "./operations/service";
import { SideBar } from "./parts/sideBar";
import { PartSizes } from "./parts/sizes";
import { announceProblem, dismissProblem } from "./problems/notice";
import { Problems } from "./problems/service";
import { ProblemReport } from "./report/service";
import { spaceMark } from "./parts/spaceMark";
import { QuickAccess } from "./quickaccess/registry";
import { UserSettings } from "./settings/service";
import { UserFiles } from "./userfiles/service";
import { Catalog } from "./spaces/catalog";
import { ContextColors } from "./spaces/colors";
import { SpaceStatus } from "./spaces/status";
import { Spaces } from "./spaces/store";
import { StateStore } from "./state/store";
import { Views } from "./views/registry";
import { Waits } from "./waits/service";
import { newest, Watch } from "./watch";
import { registerCore } from "./core";
import { Zoom } from "./zoom";

const kubeconfigToast = (source: string) => `kubeconfig:${source}`;

/**
 * The services of one window. Features, the workbench's own included,
 * contribute through the same registries (ARCHITECTURE 1, 2.3).
 */
export class Workbench {
  readonly keys: ContextKeys;
  readonly commands = new Commands((command, error) => {
    this.report(error, command);
  });
  readonly menus = new Menus();
  readonly views = new Views();
  readonly waits = new Waits((error) => {
    this.report(error);
  });
  readonly editors: Editors;
  readonly buffers = new EditorBuffers();
  readonly quickAccess: QuickAccess;
  readonly lists = new Lists();
  readonly spaceStatus = new SpaceStatus();
  readonly keybindings: Keybindings;
  readonly userKeybindings: UserKeybindings;
  readonly settings: UserSettings;
  readonly userFiles: UserFiles;
  readonly catalog: Catalog;
  readonly colors: ContextColors;
  readonly spaces: Spaces;
  readonly recent: RecentEditors;
  readonly sizes: PartSizes;
  readonly sideBar: SideBar;
  readonly zoom: Zoom;
  readonly shellEnvironment: ShellEnvironmentStatus;
  readonly credentials: Credentials;
  readonly operations: Operations;
  readonly approvals: Approvals;
  readonly problemReport: ProblemReport;
  readonly problems: Problems;
  readonly agentOpens: AgentOpens;
  readonly agents: Agents;

  constructor(
    readonly backend: Backend,
    readonly platform: Platform,
    layout: KeyboardLayout,
    readonly state: StateStore,
    readonly frames: Frames,
    strict: boolean,
  ) {
    const registry = new ContextKeyRegistry(strict);
    registry.register(WORKBENCH_KEYS);
    this.keys = new ContextKeys(registry);
    this.editors = new Editors(
      this.keys,
      (area) => {
        const space = this.spaces.active;
        if (!space) return;
        // A maximized panel covers the editor area, as VS Code's does until an
        // editor opens there.
        this.spaces.setPanel(
          space.id,
          area === "panel" ? { visible: true } : { maximized: false },
        );
      },
      () => {
        const space = this.spaces.active;
        if (!space) return;
        this.spaces.setPanel(space.id, { visible: false, maximized: false });
      },
      (space, area) => {
        const state = this.spaces.state(space);
        return area === "panel" ? state.panelEditors : state.editors;
      },
      (area) => {
        const space = this.spaces.active;
        const panel = space && this.spaces.state(space.id).panel;
        const visible = panel?.visible ?? false;
        return area === "panel" ? visible : !(visible && panel?.maximized);
      },
    );
    this.editors.onClose((uri) => {
      this.buffers.closed(uri);
    });
    this.quickAccess = new QuickAccess(this.keys, (to) => {
      this.editors.returnFocus(to);
    });
    this.keys.set("platform", platform);
    this.keybindings = new Keybindings(
      this.commands,
      this.keys,
      layout,
      platform,
    );
    this.settings = new UserSettings(backend);
    this.userFiles = new UserFiles(backend, state, this.editors);
    this.catalog = new Catalog(
      backend,
      (failure) => {
        notifyError(failure.error, {
          lead: `${failure.source}: `,
          warning: true,
          key: kubeconfigToast(failure.source),
        });
      },
      (source) => {
        notify.dismiss(kubeconfigToast(source));
      },
    );
    this.colors = new ContextColors(this.catalog, state);
    this.spaces = new Spaces(
      backend,
      state,
      this.catalog,
      this.keys,
      (error) => {
        this.report(error);
      },
    );
    this.recent = new RecentEditors(this.editors, this.spaces);
    this.sizes = new PartSizes(state);
    this.sideBar = new SideBar(state);
    this.zoom = new Zoom(state);
    this.shellEnvironment = new ShellEnvironmentStatus(backend, this.keys);
    this.credentials = new Credentials(backend, this.spaces, (error) => {
      this.report(error);
    });
    this.operations = new Operations(
      backend,
      this.keys,
      () => this.keybindings.keysOf(CANCEL_COUNTDOWN),
      () => this.keybindings.keysOf(UNDO),
      (error) => {
        this.report(error);
      },
      this.spaces,
    );
    this.approvals = new Approvals(
      backend,
      () => this.operations.confirming,
      this.spaces,
    );
    this.problemReport = new ProblemReport(backend);
    this.problems = new Problems(
      backend,
      (problem) => {
        announceProblem(this, problem);
      },
      dismissProblem,
    );
    this.userKeybindings = new UserKeybindings(
      backend,
      this.keybindings,
      this.problems,
    );
    this.agentOpens = new AgentOpens(this.spaces, this.editors, (error) => {
      this.report(error);
    });
    this.agents = new Agents(
      backend,
      this.operations,
      (error) => {
        this.report(error);
      },
      (space, opening, label) => this.agentOpens.open(space, opening, label),
    );
  }

  /** A menu's commands as actions to draw, run against `lookup` with `args`, such as the space a cluster row's menu is about. */
  actions(menu: MenuId, lookup: Lookup, args?: unknown): ActionGroups {
    return menuActions(this, menu, lookup, args);
  }

  /** One command as an action to draw, run against `lookup` with `args`, for what no menu lists, as a table's row. */
  action(id: string, lookup: Lookup, args?: unknown): Action | undefined {
    return commandAction(this, id, lookup, args);
  }

  /** Opens a link in the person's browser: https, or http to this computer; Rust checks it first. */
  openUrl(url: string): void {
    this.backend.invoke("url_open", url).catch((error: unknown) => {
      this.report(error);
    });
  }

  /** Shows a failure the user did not ask to see but must know about, led by the tile of the space whose context the gate refused. */
  report(error: unknown, command?: string): void {
    const ipc = toIpcError(error);
    notifyError(ipc, {
      ...(command && { lead: `${command}: ` }),
      tile: spaceMark(
        ipc.blocked && this.spaces.ofContext(ipc.blocked.context),
      ),
    });
  }
}

/**
 * A workbench on the backend's keyboard layout and stored state, following
 * their changes, with the spaces loaded. The catalog comes when its sources
 * have been read, which waits for the login shell's environment. `strict`
 * makes a context key that nobody registered throw, as tests and the
 * development build want.
 */
export async function createWorkbench(
  backend: Backend,
  platform: Platform,
  frames: Frames,
  strict: boolean,
): Promise<Workbench> {
  const target: { workbench?: Workbench } = {};
  const state = await StateStore.load(backend, (error) => {
    target.workbench?.report(error);
  });
  const layout = new Watch<KeyboardLayout>(
    (on) => backend.subscribe("keyboard_layout_watch", null, on),
    (next) => {
      target.workbench?.keybindings.setLayout(next);
    },
  );
  const workbench = new Workbench(
    backend,
    platform,
    newest(await layout.start()),
    state,
    frames,
    strict,
  );
  target.workbench = workbench;
  registerCore(workbench);
  // Nothing here waits for it: a `Wait` says so if it did not load.
  workbench.shellEnvironment.watch().catch((error: unknown) => {
    workbench.report(error);
  });
  workbench.catalog.watch().catch((error: unknown) => {
    workbench.report(error);
  });
  await Promise.all([workbench.spaces.load(), workbench.settings.watch()]);
  workbench.credentials.start().catch((error: unknown) => {
    workbench.report(error);
  });
  workbench.problems.watch().catch((error: unknown) => {
    workbench.report(error);
  });
  workbench.userKeybindings.watch().catch((error: unknown) => {
    workbench.report(error);
  });
  // Rust denies every ask while no window follows them.
  workbench.approvals.watch().catch((error: unknown) => {
    workbench.report(error);
  });
  workbench.agents.watch().catch((error: unknown) => {
    workbench.report(error);
  });
  return workbench;
}
