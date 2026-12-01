import {
  Orientation,
  type AnchoredBox,
  type Box,
  type SerializedDockview,
  type SerializedEdgeGroups,
  type SerializedTabGroup,
} from "dockview-react";
import * as v from "valibot";

type Grid = SerializedDockview["grid"]["root"];
type Group = Exclude<Grid["data"], readonly unknown[]>;
type Panel = SerializedDockview["panels"][string];
type Floating = NonNullable<SerializedDockview["floatingGroups"]>[number];
type Popout = NonNullable<SerializedDockview["popoutGroups"]>[number];
type Nested = NonNullable<Floating["grid"]>;
type Edge = NonNullable<SerializedEdgeGroups["top"]>;

const MEASURE = v.optional(v.number());

const record = <T>(value: v.GenericSchema<unknown, T>) =>
  v.pipe(
    v.custom<object>((input) => !Array.isArray(input)),
    v.record(v.string(), value),
  );

const TAB_GROUP: v.GenericSchema<unknown, SerializedTabGroup> = v.looseObject({
  id: v.string(),
  label: v.optional(v.string()),
  color: v.optional(v.string()),
  collapsed: v.boolean(),
  panelIds: v.array(v.string()),
  componentParams: v.optional(record(v.unknown())),
});

const GROUP: v.GenericSchema<unknown, Group> = v.looseObject({
  id: v.string(),
  views: v.array(v.string()),
  activeView: v.optional(v.string()),
  tabGroups: v.optional(v.array(TAB_GROUP)),
  locked: v.optional(v.union([v.boolean(), v.literal("no-drop-target")])),
  hideHeader: v.optional(v.boolean()),
  headerPosition: v.optional(v.picklist(["top", "bottom", "left", "right"])),
  skipSetActive: v.optional(v.boolean()),
  constraints: v.optional(
    v.looseObject({
      minimumWidth: MEASURE,
      maximumWidth: MEASURE,
      minimumHeight: MEASURE,
      maximumHeight: MEASURE,
    }),
  ),
  initialWidth: MEASURE,
  initialHeight: MEASURE,
});

const SIZING = { size: MEASURE, visible: v.optional(v.boolean()) };

const BRANCH = v.looseObject({
  type: v.literal("branch"),
  data: v.array(v.lazy(() => NODE)),
  ...SIZING,
});

const NODE: v.GenericSchema<unknown, Grid> = v.variant("type", [
  BRANCH,
  v.looseObject({ type: v.literal("leaf"), data: GROUP, ...SIZING }),
]);

const GRIDVIEW = {
  width: v.number(),
  height: v.number(),
  orientation: v.enum(Orientation),
};

const PANEL: v.GenericSchema<unknown, Panel> = v.looseObject({
  id: v.string(),
  contentComponent: v.optional(v.string()),
  tabComponent: v.optional(v.string()),
  title: v.optional(v.string()),
  renderer: v.optional(v.picklist(["onlyWhenVisible", "always"])),
  params: v.optional(record(v.unknown())),
  minimumWidth: MEASURE,
  minimumHeight: MEASURE,
  maximumWidth: MEASURE,
  maximumHeight: MEASURE,
  pinned: v.optional(v.boolean()),
});

const NESTED: v.GenericSchema<unknown, Nested> = v.looseObject({
  root: NODE,
  ...GRIDVIEW,
  maximizedNode: v.optional(v.looseObject({ location: v.array(v.number()) })),
});

const BOX: v.GenericSchema<unknown, Box> = v.looseObject({
  left: v.number(),
  top: v.number(),
  height: v.number(),
  width: v.number(),
});

const SIZE = { width: v.number(), height: v.number() };

const ANCHORED: v.GenericSchema<unknown, AnchoredBox> = v.union([
  v.looseObject({ ...SIZE, top: v.number(), left: v.number() }),
  v.looseObject({ ...SIZE, top: v.number(), right: v.number() }),
  v.looseObject({ ...SIZE, bottom: v.number(), left: v.number() }),
  v.looseObject({ ...SIZE, bottom: v.number(), right: v.number() }),
]);

const FLOATING: v.GenericSchema<unknown, Floating> = v.looseObject({
  data: v.optional(GROUP),
  grid: v.optional(NESTED),
  position: ANCHORED,
});

const POPOUT: v.GenericSchema<unknown, Popout> = v.looseObject({
  data: v.optional(GROUP),
  grid: v.optional(NESTED),
  url: v.optional(v.string()),
  gridReferenceGroup: v.optional(v.string()),
  position: v.nullable(BOX),
});

const EDGE: v.GenericSchema<unknown, Edge> = v.looseObject({
  size: v.number(),
  visible: v.boolean(),
  collapsed: v.optional(v.boolean()),
  group: v.optional(GROUP),
  autoHide: v.optional(v.boolean()),
  autoReveal: v.optional(v.boolean()),
  minimumSize: MEASURE,
  maximumSize: MEASURE,
  collapsedSize: MEASURE,
});

/**
 * What dockview 8.10 serializes (`SerializedDockview`), so a layout that does
 * not fit is left out before `fromJSON`. Fields it does not name are kept, as
 * a newer dockview may write more. Its root must be a branch, which
 * `fromJSON` refuses otherwise.
 */
export const LAYOUT: v.GenericSchema<unknown, SerializedDockview> =
  v.looseObject({
    grid: v.looseObject({ root: BRANCH, ...GRIDVIEW }),
    panels: record(PANEL),
    activeGroup: v.optional(v.string()),
    floatingGroups: v.optional(v.array(FLOATING)),
    popoutGroups: v.optional(v.array(POPOUT)),
    edgeGroups: v.optional(
      v.looseObject({
        top: v.optional(EDGE),
        bottom: v.optional(EDGE),
        left: v.optional(EDGE),
        right: v.optional(EDGE),
      }),
    ),
  });
