import { act } from "@testing-library/react";
import { createFake, createFrames, settings } from "@twigo/protocol/testing";
import { expect, test, vi } from "vitest";
import { createWorkbench } from "../services";

test("the window is built on the first settings, which come over the channel before the watch answers, and follows the next", async () => {
  const fake = createFake();
  fake.reply("settings_watch", (_request, stream) => {
    stream.push(settings({ "workbench.colorTheme": "dark" }));
    return null;
  });
  const workbench = await act(() =>
    createWorkbench(fake, "mac", createFrames(), true),
  );
  expect(workbench.settings.values["workbench.colorTheme"]).toBe("dark");

  const changed = vi.fn();
  workbench.settings.changes.subscribe(changed);
  act(() => {
    fake
      .stream("settings_watch")
      .push(settings({ "workbench.colorTheme": "light", "list.flash": false }));
  });
  expect(workbench.settings.values).toMatchObject({
    "workbench.colorTheme": "light",
    "list.flash": false,
  });
  expect(changed).toHaveBeenCalledTimes(1);
});
