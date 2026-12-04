import {
  act,
  cleanup,
  fireEvent,
  screen,
  within,
} from "@testing-library/react";
import { afterEach, expect, test } from "vitest";
import { createFake } from "@twigo/protocol/testing";
import { carriesCode } from "../testing";
import { openReport } from "./fake";
import { SECURITY_URL } from "./words";

afterEach(() => {
  cleanup();
});

const click = (name: string | RegExp) => {
  fireEvent.click(screen.getByRole("button", { name }));
};

test("the dialog says the issue is public and that nothing leaves before a button, and links private reporting for a security problem", async () => {
  const fake = createFake();
  fake.reply("url_open", null);
  await openReport(fake);
  const words = screen.getByRole("dialog").textContent;
  expect(words).toContain("which anyone can read");
  expect(words).toContain("Nothing leaves this computer until you choose");
  expect(words).toContain("Twigo itself sends nothing");
  expect(
    fake.calls.filter(({ command }) => command.startsWith("report_")),
  ).toHaveLength(1);
  click("Report it privately.");
  expect(fake.requests("url_open")).toEqual([SECURITY_URL]);
});

test("Reveal Log File shows the file, and Cancel closes the dialog without sending anything", async () => {
  const fake = createFake();
  fake.reply("log_reveal", null);
  await openReport(fake);
  click("Reveal Log File");
  await act(() => Promise.resolve());
  expect(fake.requests("log_reveal")).toHaveLength(1);
  click("Cancel");
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(
    fake.calls.filter(({ command }) => command.startsWith("report_")),
  ).toHaveLength(1);
});

test("Open Issue puts the log as the person sees it on the clipboard before it asks Rust, then closes and says where to paste it", async () => {
  const fake = createFake();
  fake.reply("report_open_issue", null);
  const { clipboard } = await openReport(fake);
  const field = screen.getByRole<HTMLTextAreaElement>("textbox", {
    name: "Log",
  });
  fireEvent.change(field, { target: { value: `${field.value}\nand my note` } });
  click("Open Issue on GitHub");
  expect(clipboard).toEqual([field.value]);
  expect(fake.requests("report_open_issue")).toHaveLength(0);
  await screen.findByText(/paste it into Logs/);
  expect(fake.requests("report_open_issue")).toHaveLength(1);
  expect(clipboard[0]).toContain("and my note");
  expect(screen.queryByRole("dialog")).toBeNull();
});

test("an Open Issue that fails keeps the dialog and shows the error with its code", async () => {
  const fake = createFake();
  fake.refuse("report_open_issue", "link.open-failed", "no browser answers");
  await openReport(fake);
  click("Open Issue on GitHub");
  const alert = await screen.findByRole("alert");
  expect(alert.textContent).toContain("no browser answers");
  expect(carriesCode(alert, "link.open-failed")).toBe(true);
  expect(screen.getByRole("dialog")).toBeTruthy();
});

test("a clipboard that refuses stops Open Issue before it opens anything, and says so", async () => {
  const fake = createFake();
  await openReport(fake);
  Object.defineProperty(navigator, "clipboard", {
    configurable: true,
    value: { writeText: () => Promise.reject(new Error("not allowed")) },
  });
  click("Open Issue on GitHub");
  const alert = await screen.findByRole("alert");
  expect(alert.textContent).toContain("not allowed");
  expect(fake.requests("report_open_issue")).toHaveLength(0);
});

test("Save sends Rust the text that Copy puts on the clipboard, and says where it was saved", async () => {
  const fake = createFake();
  fake.reply("report_save", "~/Downloads/twigo-report.txt");
  const { clipboard } = await openReport(fake);
  click("Copy");
  await act(() => Promise.resolve());
  click("Save…");
  await screen.findByText(/^Saved to /);
  expect(fake.requests("report_save")).toEqual([{ text: clipboard[0] }]);
  expect(clipboard[0]).toContain("Twigo: 0.1.0");
});

test("a Save that fails shows its error as the others do", async () => {
  const fake = createFake();
  fake.refuse("report_save", "file.unwritten", "the disk is full");
  await openReport(fake);
  click("Save…");
  const alert = await screen.findByRole("alert");
  expect(carriesCode(alert, "file.unwritten")).toBe(true);
});

test("the facts are read-only and only the optional ones have a tick, and the log is its own field", async () => {
  await openReport();
  const facts = within(screen.getByRole("region", { name: "In the issue" }));
  expect(facts.getByText("0.1.0 (3f2a9c1)")).toBeTruthy();
  expect(
    facts
      .getAllByRole("checkbox")
      .map((box) => (box as HTMLInputElement).checked),
  ).toEqual([true, true]);
  const log = screen.getByRole<HTMLTextAreaElement>("textbox", {
    name: "Log",
  });
  expect(log.value).toContain("twigo_log::facts Twigo started");
  expect(log.value).not.toContain("Twigo: 0.1.0");
  expect(
    screen.getByText(
      "Twigo hid 11 names, 3 paths, 1 token, 4 addresses and 4 quoted strings; read it before you paste.",
    ),
  ).toBeTruthy();
});

test("Open Issue states the facts left ticked and no more, and copies the log alone", async () => {
  const fake = createFake();
  fake.reply("report_open_issue", null);
  const { clipboard } = await openReport(fake);
  fireEvent.click(screen.getByRole("checkbox", { name: /v1\.33\.4/ }));
  click("Open Issue on GitHub");
  await screen.findByText(/paste it into Logs/);
  expect(clipboard[0]?.startsWith("2026-11-22T21:14:00Z INFO")).toBe(true);
  expect(fake.requests("report_open_issue")).toEqual([
    { facts: ["twigo", "system", "engine", "lastPanic"] },
  ]);
});

test("Save and Copy carry the facts left ticked above the log", async () => {
  const { clipboard } = await openReport();
  fireEvent.click(screen.getByRole("checkbox", { name: /crates\/twigo-core/ }));
  click("Copy");
  const [copied = ""] = clipboard;
  expect(copied.startsWith("Twigo: 0.1.0 (3f2a9c1)\nSystem: ")).toBe(true);
  expect(copied).toContain("Kubernetes: v1.33.4-eks-2d5f260, v1.37.2");
  expect(copied).not.toContain("Last panic:");
});
