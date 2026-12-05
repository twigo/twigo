export const OPEN_AGENTS = "workbench.action.agents";
export const CONNECT_AGENT = "workbench.action.connectAgent";
export const GRANT_AGENT = "workbench.action.grantAgent";
export const WITHDRAW_AGENT_GRANT = "workbench.action.withdrawAgentGrant";
export const DISMISS_AGENT_ASK = "workbench.action.dismissAgentAsk";
export const FORGET_AGENT = "workbench.action.forgetAgent";
export const OPEN_AGENT_DRAFT = "workbench.action.openAgentDraft";
export const DISMISS_AGENT_DRAFT = "workbench.action.dismissAgentDraft";

export interface AgentTarget {
  readonly client: string;
  readonly context?: string;
}
