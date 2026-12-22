import {
  act,
  cleanup,
  fireEvent,
  screen,
  within,
} from "@testing-library/react";
import { afterEach, expect, test } from "vitest";
import { plan } from "@twigo/protocol/testing";
import { confirmAsking } from "../testing";
import { client, grant, withAgents } from "./fake";

afterEach(cleanup);

const CLAUDE = client("a1", "Claude Code");

const GRANT_PLAN = plan({
  question: "Let Claude Code read prod-eu?",
  confirm: "Grant",
  destructive: false,
  consequences: ["Claude Code reads prod-eu."],
});

const pressed = (button: HTMLElement) => button.getAttribute("aria-pressed");

const checked = (box: HTMLElement) =>
  box instanceof HTMLInputElement && box.checked;

function sheet() {
  return screen.getByRole("dialog", { name: "Let Claude Code read prod-eu?" });
}

function open(workbench: Awaited<ReturnType<typeof withAgents>>["workbench"]) {
  act(() => {
    workbench.agents.openSheet("a1", "prod-eu");
  });
}

test("the sheet names the client and the context, and starts on every namespace with no logs", async () => {
  const { workbench } = await withAgents([CLAUDE]);
  open(workbench);
  const dialog = within(sheet());
  expect(pressed(dialog.getByRole("button", { name: "Every namespace" }))).toBe(
    "true",
  );
  expect(
    checked(dialog.getByRole("checkbox", { name: "Read the pods' logs" })),
  ).toBe(false);
  expect(
    dialog.queryByRole("group", { name: "Namespaces to read" }),
  ).toBeNull();
  expect(
    dialog.getByText(
      /Claude Code reads prod-eu: every namespace, without logs/,
    ),
  ).toBeTruthy();
});

test("Grant plans the grant of every namespace, and the confirmation is the plan's own dialog", async () => {
  const { workbench, fake } = await withAgents([CLAUDE]);
  fake.action(GRANT_PLAN);
  open(workbench);
  fireEvent.click(within(sheet()).getByRole("button", { name: "Grant" }));
  await act(() => Promise.resolve());
  expect(fake.requests("command_plan")).toEqual([
    {
      action: "mcpGrant",
      client: "a1",
      context: "prod-eu",
      namespaces: "all",
      logs: false,
    },
  ]);
  expect(workbench.agents.sheet).toBeUndefined();
  await screen.findByRole("dialog", { name: "Let Claude Code read prod-eu?" });
  expect(fake.requests("command_execute")).toEqual([]);
  await confirmAsking(workbench);
  expect(fake.requests("command_execute")).toEqual([{ plan: 1, typed: null }]);
});

test("the namespaces and the logs a person chooses are exactly what is planned", async () => {
  const { workbench, fake } = await withAgents([CLAUDE]);
  fake.reply("namespaces_list", ["default", "kube-system", "payments"]);
  fake.action(GRANT_PLAN);
  open(workbench);
  const dialog = within(sheet());
  fireEvent.click(dialog.getByRole("button", { name: "These namespaces" }));
  const group = await dialog.findByRole("group", {
    name: "Namespaces to read",
  });
  fireEvent.click(
    await within(group).findByRole("checkbox", { name: "payments" }),
  );
  fireEvent.click(within(group).getByRole("checkbox", { name: "default" }));
  fireEvent.click(
    dialog.getByRole("checkbox", { name: "Read the pods' logs" }),
  );
  expect(
    dialog.getByText(
      /Claude Code reads prod-eu: the namespaces default and payments, with the pods' logs/,
    ),
  ).toBeTruthy();
  fireEvent.click(dialog.getByRole("button", { name: "Grant" }));
  await act(() => Promise.resolve());
  expect(fake.requests("command_plan")).toEqual([
    {
      action: "mcpGrant",
      client: "a1",
      context: "prod-eu",
      namespaces: { only: ["default", "payments"] },
      logs: true,
    },
  ]);
});

test("a namespace the person may not list is typed, and a name that is none is not offered", async () => {
  const { workbench, fake } = await withAgents([CLAUDE]);
  fake.refuse("namespaces_list", "server.forbidden", "namespaces is forbidden");
  fake.action(GRANT_PLAN);
  open(workbench);
  const dialog = within(sheet());
  fireEvent.click(dialog.getByRole("button", { name: "These namespaces" }));
  const group = await dialog.findByRole("group", {
    name: "Namespaces to read",
  });
  const field = within(group).getByRole("textbox", {
    name: "Filter namespaces",
  });
  expect(
    await within(group).findByText(/may not list the namespaces/),
  ).toBeTruthy();
  fireEvent.change(field, { target: { value: "Not A Name" } });
  expect(within(group).queryAllByRole("checkbox")).toEqual([]);
  fireEvent.change(field, { target: { value: "payments" } });
  fireEvent.click(
    await within(group).findByRole("checkbox", { name: "payments" }),
  );
  fireEvent.click(dialog.getByRole("button", { name: "Grant" }));
  await act(() => Promise.resolve());
  expect(fake.requests("command_plan")).toEqual([
    expect.objectContaining({ namespaces: { only: ["payments"] } }),
  ]);
});

test("these namespaces with none chosen plans nothing and says so", async () => {
  const { workbench, fake } = await withAgents([CLAUDE]);
  fake.reply("namespaces_list", ["default"]);
  open(workbench);
  const dialog = within(sheet());
  fireEvent.click(dialog.getByRole("button", { name: "These namespaces" }));
  fireEvent.click(dialog.getByRole("button", { name: "Grant" }));
  await act(() => Promise.resolve());
  expect(
    dialog.getByText("Choose a namespace, or every namespace."),
  ).toBeTruthy();
  expect(fake.requests("command_plan")).toEqual([]);
  expect(workbench.agents.sheet).toBeDefined();
});

test("a sheet for a context the client holds starts from what it holds", async () => {
  const { workbench, fake } = await withAgents([
    client("a1", "Claude Code", {
      grants: [
        grant("prod-eu", { namespaces: { only: ["payments"] }, logs: true }),
      ],
    }),
  ]);
  fake.reply("namespaces_list", ["default", "payments"]);
  open(workbench);
  const dialog = within(sheet());
  expect(
    pressed(dialog.getByRole("button", { name: "These namespaces" })),
  ).toBe("true");
  expect(checked(dialog.getByRole("checkbox", { name: "payments" }))).toBe(
    true,
  );
  expect(
    checked(dialog.getByRole("checkbox", { name: "Read the pods' logs" })),
  ).toBe(true);
});

test("Cancel closes the sheet and plans nothing", async () => {
  const { workbench, fake } = await withAgents([CLAUDE]);
  open(workbench);
  fireEvent.click(within(sheet()).getByRole("button", { name: /^Cancel/ }));
  expect(workbench.agents.sheet).toBeUndefined();
  expect(fake.requests("command_plan")).toEqual([]);
  expect(screen.queryByRole("dialog")).toBeNull();
});

test("a context no space of the person's is open on is typed too", async () => {
  const { workbench, fake } = await withAgents([CLAUDE]);
  fake.action(GRANT_PLAN);
  act(() => {
    workbench.agents.openSheet("a1", "kind-local");
  });
  const dialog = within(
    screen.getByRole("dialog", { name: "Let Claude Code read kind-local?" }),
  );
  fireEvent.click(dialog.getByRole("button", { name: "These namespaces" }));
  expect(
    await dialog.findByText(/No cluster of yours is open on kind-local/),
  ).toBeTruthy();
  expect(fake.requests("namespaces_list")).toEqual([]);
});

test("the sheet says that nobody marked a context, not the mode that holds it until then", async () => {
  const { workbench } = await withAgents([CLAUDE]);
  act(() => {
    workbench.agents.openSheet("a1", "qa");
  });
  const dialog = screen.getByRole("dialog", {
    name: "Let Claude Code read qa?",
  });
  expect(dialog.textContent).toContain("Not marked");
  expect(dialog.textContent).not.toContain("Guarded");
});

test("the sheet goes from the screen when its client is forgotten in another window", async () => {
  const { workbench, fake } = await withAgents([CLAUDE]);
  open(workbench);
  expect(sheet()).toBeTruthy();
  fake.reply("mcp_clients", []);
  await act(async () => {
    fake.stream("agents_watch").push({ event: "changed" });
    await Promise.resolve();
  });
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(workbench.agents.sheet).toBeUndefined();
});

test("Enter in the namespace filter submits nothing and keeps what is typed", async () => {
  const { workbench, fake } = await withAgents([CLAUDE]);
  fake.refuse("namespaces_list", "server.forbidden", "namespaces is forbidden");
  open(workbench);
  const dialog = within(sheet());
  fireEvent.click(dialog.getByRole("button", { name: "These namespaces" }));
  const field = await dialog.findByRole("textbox", {
    name: "Filter namespaces",
  });
  fireEvent.change(field, { target: { value: "payments" } });
  const proceeded = fireEvent.keyDown(field, { key: "Enter", code: "Enter" });
  expect(proceeded).toBe(false);
  expect(fake.requests("command_plan")).toEqual([]);
  expect(workbench.agents.sheet).toBeDefined();
  expect(field).toHaveProperty("value", "payments");
});
