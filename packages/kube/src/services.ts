import type { Workbench } from "@twigo/workbench";
import { Capabilities } from "./capabilities";
import { Connections } from "./connection";
import { Discovery } from "./discovery";
import { ListStatuses } from "./list/listStatus";
import { KnownMeasures } from "./list/measures";
import { ListStates } from "./listState";
import { LiveCounts } from "./places/live";
import { PinnedLists } from "./places/pinned";
import { KindTotals } from "./places/totals";
import { createEdits, type EditServices } from "./edit/services";
import { UserExtensions } from "./extensions/service";
import { OverviewStates } from "./object/overviewStates";
import { PageStates } from "./object/pageStates";
import { ObjectTabs } from "./object/tabs";
import { TreeStates } from "./object/tree/states";
import { ReleaseStates } from "./helm/states";
import { RevisionMarks } from "./rollout/marks";
import { ListPresets } from "./presets";
import { Selection } from "./selection";

/** The state Kubernetes keeps beside the workbench's, one of each per window. */
export interface ListServices {
  readonly discovery: Discovery;
  readonly connections: Connections;
  /** Each kind's columns, widths and grouping. */
  readonly presets: ListPresets;
  /** Each list editor's sort, filters and toggled groups. */
  readonly states: ListStates;
  /** Each list editor's selected row and marks. */
  readonly selection: Selection;
  /** Each list editor's rows and state, for its strip and the side bar. */
  readonly statuses: ListStatuses;
  /** Which columns of each kind are measures, as the session's lists learnt it. */
  readonly measures: KnownMeasures;
  /** The lists each space pinned to its side bar. */
  readonly pinned: PinnedLists;
  /** What fails among the rows of the side bar, and how many the live kinds are. */
  readonly live: LiveCounts;
  /** How many there are of the side bar's other kinds. */
  readonly totals: KindTotals;
  /** What the person chose in each kind's Overviews. */
  readonly overviews: OverviewStates;
  /** Each Overview's filter and place, by its editor's URI. */
  readonly pages: PageStates;
  /** The view each object editor shows. */
  readonly tabs: ObjectTabs;
  /** What of each editor's tree the person folded and looks at. */
  readonly trees: TreeStates;
  /** What RBAC lets the person do, for the `capability.*` keys. */
  readonly capabilities: Capabilities;
  /** Each YAML editor's working copy, preview and schema. */
  readonly edits: EditServices;
  /** What each release editor and inspector shows beyond the release: its view, its plate, its marks and what the person revealed. */
  readonly releases: ReleaseStates;
  /** The revisions marked in each workload's History. */
  readonly marks: RevisionMarks;
  /** The extensions of the person's folder. */
  readonly extensions: UserExtensions;
}

export function createServices(workbench: Workbench): ListServices {
  const states = new ListStates();
  const capabilities = new Capabilities(workbench.backend, (error) => {
    workbench.report(error);
  });
  const pages = new PageStates();
  const releases = new ReleaseStates();
  const marks = new RevisionMarks();
  const trees = new TreeStates();
  workbench.editors.onClose((uri) => {
    states.closed(uri);
    capabilities.closed(uri);
    pages.closed(uri);
    releases.closed(uri);
    marks.closed(uri);
    trees.closed(uri);
  });
  const discovery = new Discovery(workbench);
  const connections = new Connections();
  const live = new LiveCounts(workbench, connections);
  const totals = new KindTotals(workbench);
  discovery.onMoved((space) => {
    live.forget(space);
    totals.forget(space);
  });
  return {
    discovery,
    connections,
    presets: new ListPresets(workbench.state),
    states,
    selection: new Selection(),
    statuses: new ListStatuses(),
    measures: new KnownMeasures(),
    pinned: new PinnedLists(workbench.spaces),
    live,
    totals,
    overviews: new OverviewStates(),
    pages,
    tabs: new ObjectTabs(),
    trees,
    capabilities,
    edits: createEdits(workbench),
    releases,
    marks,
    extensions: new UserExtensions(workbench),
  };
}
