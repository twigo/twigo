export type { Command, CommandDescriptor } from "./commands/registry";
export type { MenuId, MenuItem } from "./commands/menus";
export {
  nativeMenus,
  type NativeMenu,
  type NativeMenuItem,
} from "./commands/nativeMenu";
export type { ContextKeyDescriptor } from "./contextkey/registry";
export type { ContextKeys, Scope } from "./contextkey/service";
export { keysOf, parseWhen } from "./contextkey/when";
export type { ContextValue, Lookup } from "./contextkey/when";
export {
  formatAddress,
  KIND,
  pageAddress,
  PAGES,
  parseAddress,
  SHARE,
  type Address,
  type Page,
  type Rest,
  type Shared,
} from "./editors/address";
export { openPage } from "./editors/openPage";
export type {
  EditorProps,
  EditorProvider,
  SessionState,
} from "./editors/registry";
export type { RecentEditor, RecentEditors } from "./editors/recent";
export { EditorFocus } from "./editors/focus";
export { EditorBuffers } from "./editors/buffers";
export type { ListTarget } from "./lists/service";
export { useListRegistration } from "./lists/react";
export type { Platform } from "./keybindings/chord";
export { platformOf } from "./keybindings/platform";
export type { KeybindingRule } from "./keybindings/rules";
export { Changes } from "./changes";
export { newest, Watch } from "./watch";
export { stripKept } from "./parts/strip";
export { Held } from "./parts/Held";
export { useHandOnFocus } from "./parts/useHandOnFocus";
export {
  EditorShownContext,
  useActionRoom,
  useChanges,
  useEditorShown,
  useFocusTarget,
  useScopeKeys,
  useWorkbench,
} from "./react";
export type {
  AcceptOptions,
  PickSource,
  Picked,
  QuickAccessContext,
  QuickAccessProvider,
  QuickPickItem,
} from "./quickaccess/registry";
export { filtered, problemRow } from "./quickaccess/providers";
export { createWorkbench, Workbench } from "./services";
export {
  errorDetails,
  errorOneLine,
  errorText,
  type ErrorLike,
} from "./errors";
export { ClusterLine } from "./cluster/ClusterLine";
export {
  heldBetween,
  settlesIn,
  useClusterLine,
  type Holds,
} from "./cluster/line";
export {
  isClusterFailure,
  isRefusal,
  type ClusterTrouble,
} from "./cluster/trouble";
export { clusterTrouble } from "./cluster/useClusterTrouble";
export { ErrorBanner } from "./ErrorBanner";
export { ErrorMessage } from "./ErrorMessage";
export { INTERNAL_ERROR, isInternalError } from "./internalError";
export { REPORT_PROBLEM } from "./report/commands";
export { ReportButton, ReportLink } from "./report/ReportLink";
export { notifyError } from "./notifyError";
export type { Look, Outcome } from "./operations/service";
export { canUnlock, unlockAction } from "./operations/unlock";
export {
  appKey,
  appKeys,
  spaceKey,
  spaceKeys,
  type AppKey,
  type Declaration,
  type KeyFamily,
  type SpaceKey,
  type StateKey,
} from "./state/keys";
export { StateStore } from "./state/store";
export { Backups } from "./state/backups";
export { SET_CONTEXT_ENVIRONMENT } from "./spaces/modeCommands";
export { DISMISS_AGENT_DRAFT } from "./agents/ids";
export type {
  SpaceConnection,
  SpaceCount,
  SpaceHealth,
  SpaceStatusProvider,
} from "./spaces/status";
export type {
  Folds,
  Place,
  PlaceGroup,
  PlaceNumbers,
  Places,
  PlaceSource,
  Watermark,
} from "./views/registry";
export { SpaceTile } from "./parts/SpaceTile";
export { spaceMark } from "./parts/spaceMark";
export { ownName } from "./parts/spaceBadge";
export {
  accessOfSpace,
  chipLabel,
  describeAccess,
  modeLabel,
  unchangeable,
} from "./spaces/modes";
export {
  ALL_NAMESPACES,
  NAMESPACE,
  scopeNames,
  scopeWords,
} from "./spaces/scope";
export { WorkbenchView } from "./WorkbenchView";
