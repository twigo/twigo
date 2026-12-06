import {
  act,
  cleanup,
  fireEvent,
  screen,
  within,
} from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";
import type { McpClientMade } from "@twigo/protocol";
import { withAgents } from "./fake";

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

const MADE: McpClientMade = {
  id: "c3",
  snippets: [
    {
      agent: "Claude Code",
      place: { kind: "terminal" },
      text: "claude mcp add twigo -- twigo mcp --client c3",
    },
    {
      agent: "Claude Desktop",
      place: {
        kind: "file",
        path: "~/Library/Application Support/Claude/claude_desktop_config.json",
      },
      text: '{\n  "mcpServers": {\n    "twigo": {\n      "command": "twigo",\n      "args": ["mcp", "--client", "c3"]\n    }\n  }\n}',
    },
    {
      agent: "Cursor",
      place: { kind: "file", path: "~/.cursor/mcp.json" },
      text: '{\n  "mcpServers": {\n    "twigo": {\n      "command": "twigo",\n      "args": ["mcp", "--client", "c3"]\n    }\n  }\n}',
    },
    {
      agent: "VS Code with Copilot, and the Copilot CLI",
      place: { kind: "file", path: ".vscode/mcp.json" },
      text: '{ "servers": { "twigo": { "args": ["mcp", "--client", "c3"] } } }',
    },
    {
      agent: "Codex",
      place: { kind: "terminal" },
      text: "codex mcp add twigo -- twigo mcp --client c3",
    },
    {
      agent: "Gemini CLI",
      place: { kind: "terminal" },
      text: "gemini mcp add -s user twigo twigo mcp --client c3",
    },
    {
      agent: "Zed",
      place: { kind: "file", path: "~/.config/zed/settings.json" },
      text: '{ "context_servers": { "twigo": { "args": ["mcp", "--client", "c3"] } } }',
    },
  ],
};

function clipboard() {
  const copied: string[] = [];
  Object.defineProperty(navigator, "clipboard", {
    configurable: true,
    value: {
      writeText: (text: string) => {
        copied.push(text);
        return Promise.resolve();
      },
    },
  });
  return copied;
}

function dialog() {
  return within(screen.getByRole("dialog"));
}

async function connected(agent: string, label?: string) {
  const { workbench, fake } = await withAgents([]);
  fake.reply("mcp_client_make", MADE);
  act(() => {
    workbench.agents.connect();
  });
  const naming = dialog();
  fireEvent.click(naming.getByRole("button", { name: agent }));
  if (label !== undefined) {
    fireEvent.change(naming.getByRole("textbox", { name: "Name" }), {
      target: { value: label },
    });
  }
  fireEvent.click(naming.getByRole("button", { name: "Connect" }));
  await screen.findByRole("tablist");
  return { workbench, fake };
}

test("connecting asks for a name that starts as the agent's, and makes a client of it", async () => {
  const { fake } = await connected("Cursor");
  expect(fake.requests("mcp_client_make")).toEqual([{ label: "Cursor" }]);
  expect(
    screen.getByRole("dialog", { name: "Cursor is ready to connect" }),
  ).toBeTruthy();
});

test("a name the person types is the client's label, and the agent picked shows first", async () => {
  const { fake } = await connected("Cursor", "Work laptop");
  expect(fake.requests("mcp_client_make")).toEqual([{ label: "Work laptop" }]);
  const tab = dialog().getByRole("tab", { selected: true });
  expect(tab.textContent).toBe("Cursor");
  expect(dialog().getByRole("tabpanel").textContent).toContain(
    "~/.cursor/mcp.json",
  );
});

test("an agent whose name starts as another's shows its own snippet first", async () => {
  const { fake } = await connected("Claude Desktop");
  expect(fake.requests("mcp_client_make")).toEqual([
    { label: "Claude Desktop" },
  ]);
  const tab = dialog().getByRole("tab", { selected: true });
  expect(tab.textContent).toBe("Claude Desktop");
  expect(dialog().getByRole("tabpanel").textContent).toContain(
    "~/Library/Application Support/Claude/claude_desktop_config.json",
  );
});

test("there is a tab for each agent, and each shows its snippet whole, as it is to be pasted", async () => {
  await connected("Claude Code");
  const tabs = dialog().getAllByRole("tab");
  expect(tabs.map((tab) => tab.textContent)).toEqual(
    MADE.snippets.map(({ agent }) => agent),
  );
  for (const snippet of MADE.snippets) {
    fireEvent.click(dialog().getByRole("tab", { name: snippet.agent }));
    const panel = dialog().getByRole("tabpanel", { name: snippet.agent });
    const shown = panel.querySelector("pre");
    expect(shown?.textContent).toBe(snippet.text);
  }
});

test("Copy puts the exact snippet of the tab on the clipboard", async () => {
  const copied = clipboard();
  await connected("Claude Code");
  fireEvent.click(dialog().getByRole("tab", { name: "Cursor" }));
  await act(async () => {
    fireEvent.click(dialog().getByRole("button", { name: "Copy" }));
    await Promise.resolve();
  });
  expect(copied).toEqual([
    MADE.snippets.find(({ agent }) => agent === "Cursor")?.text,
  ]);
  expect(dialog().getByRole("button", { name: "Copied" })).toBeTruthy();
  fireEvent.click(dialog().getByRole("tab", { name: "Codex" }));
  expect(dialog().getByRole("button", { name: "Copy" })).toBeTruthy();
});

test("Copy says Copied for a moment and then Copy again, and says when the clipboard refuses", async () => {
  clipboard();
  await connected("Claude Code");
  vi.useFakeTimers({ shouldAdvanceTime: true });
  fireEvent.click(dialog().getByRole("button", { name: "Copy" }));
  await screen.findByRole("button", { name: "Copied" });
  await act(() => vi.advanceTimersByTimeAsync(1600));
  expect(dialog().getByRole("button", { name: "Copy" })).toBeTruthy();
  Object.defineProperty(navigator, "clipboard", {
    configurable: true,
    value: { writeText: () => Promise.reject(new Error("denied")) },
  });
  fireEvent.click(dialog().getByRole("button", { name: "Copy" }));
  await screen.findByRole("button", { name: "Could not copy" });
});

test("the dialog says that the id in the snippet is what Twigo grants to, and that any program as the person can present it", async () => {
  await connected("Claude Code");
  expect(dialog().getByText(/what Twigo grants to/)).toBeTruthy();
  expect(
    dialog().getByText(/Any program running as you can present it/),
  ).toBeTruthy();
});

test("a refusal stays on the name, says why, and makes no second client", async () => {
  const { workbench, fake } = await withAgents([]);
  fake.refuse(
    "mcp_client_make",
    "grants.unsaved",
    "Twigo could not save the client",
  );
  act(() => {
    workbench.agents.connect();
  });
  fireEvent.click(dialog().getByRole("button", { name: "Connect" }));
  await screen.findByText(/Twigo could not save the client/);
  expect(dialog().queryByRole("tablist")).toBeNull();
  expect(fake.requests("mcp_client_make")).toHaveLength(1);
  expect(workbench.agents.connecting?.made).toBeUndefined();
});

test("an empty name makes no client", async () => {
  const { workbench, fake } = await withAgents([]);
  act(() => {
    workbench.agents.connect();
  });
  fireEvent.change(dialog().getByRole("textbox", { name: "Name" }), {
    target: { value: "  " },
  });
  fireEvent.click(dialog().getByRole("button", { name: "Connect" }));
  expect(dialog().getByText("Give the agent a name.")).toBeTruthy();
  expect(fake.requests("mcp_client_make")).toEqual([]);
});

test("Close ends the dialog, and a second connect starts from the name again", async () => {
  const { workbench } = await connected("Claude Code");
  fireEvent.click(dialog().getByRole("button", { name: "Close" }));
  expect(workbench.agents.connecting).toBeUndefined();
  expect(screen.queryByRole("dialog")).toBeNull();
  act(() => {
    workbench.agents.connect();
  });
  expect(dialog().getByRole("textbox", { name: "Name" })).toBeTruthy();
});

test("Escape while the client is being made leaves the dialog, which then shows its command", async () => {
  const { workbench, fake } = await withAgents([]);
  const held = fake.hold("mcp_client_make");
  act(() => {
    workbench.agents.connect();
  });
  fireEvent.click(dialog().getByRole("button", { name: "Connect" }));
  fireEvent.keyDown(screen.getByRole("dialog"), {
    key: "Escape",
    code: "Escape",
  });
  expect(screen.getByRole("dialog")).toBeTruthy();
  held.release(MADE);
  await screen.findByRole("tablist");
  expect(
    dialog().getByRole("tabpanel", { name: "Claude Code" }).textContent,
  ).toContain("twigo mcp --client c3");
});
