export const OPEN_AGENTS = "workbench.action.agents";
export const CONNECT_AGENT = "workbench.action.connectAgent";
export const GRANT_AGENT = "workbench.action.grantAgent";
export const WITHDRAW_AGENT_GRANT = "workbench.action.withdrawAgentGrant";
export const FORGET_AGENT = "workbench.action.forgetAgent";

export interface AgentTarget {
  readonly client: string;
  readonly context?: string;
}
