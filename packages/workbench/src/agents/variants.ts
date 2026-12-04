export interface AgentVariants {
  readonly place: "page" | "quick";
  readonly notice: "status" | "toast";
}

export const DEFAULT_AGENT_VARIANTS: AgentVariants = {
  place: "page",
  notice: "status",
};

export const AGENT_VARIANTS_KEY = "twigo.agents";

export function agentVariants(value: string | null): AgentVariants {
  const words = (value ?? "").split(",").map((word) => word.trim());
  return {
    place: words.includes("quick") ? "quick" : "page",
    notice: words.includes("toast") ? "toast" : "status",
  };
}
