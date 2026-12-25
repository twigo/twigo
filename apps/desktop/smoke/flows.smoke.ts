import { expect } from "@playwright/test";
import {
  accessible,
  confirmByName,
  openList,
  reload,
  setType,
  test,
} from "./app.ts";

const MODE = /^What is kind-/;

const SHELL_IMAGE = "docker.io/kindest/local-path-helper:v20260131-7181c60a";

test("the first start opens the cluster's space on its home", async ({
  page,
}) => {
  await expect(
    page.getByRole("heading", { level: 1, name: /^kind-/ }),
  ).toBeVisible();
  await expect(
    page.getByText(/^Kubernetes v1\.37\.\d+ · \d+ nodes$/),
  ).toBeVisible();
  const counts = page.getByRole("region", { name: "Counts" });
  for (const [kind, least] of [
    ["Nodes", 1],
    ["Pods", 2],
    ["Deployments", 1],
  ] as const) {
    await expect
      .poll(async () => {
        const text = await counts
          .getByRole("button", { name: new RegExp(`^${kind} \\d+`) })
          .innerText();
        return Number(/\d+/.exec(text)?.[0]);
      })
      .toBeGreaterThanOrEqual(least);
  }
  await accessible(page);

  await page.getByRole("button", { name: "Open a cluster" }).click();
  await expect(
    page
      .getByRole("listbox", { name: "Suggestions" })
      .getByRole("group", { name: "Open clusters" })
      .getByRole("option", { name: /kind-/ }),
  ).toBeVisible();
  await accessible(page);
});

test("a list filters by text, refuses a look-around and shows a row's details", async ({
  page,
}) => {
  await openList(page, "pods");
  const grid = page.getByRole("treegrid", { name: "Pods" });
  const ticker = grid.getByRole("row", { name: /Deployment ticker / });
  const web = grid.getByRole("row", { name: /Pod web / });
  await expect(ticker).toBeVisible();
  await expect(web).toBeVisible();
  // A cell taller than its row takes the pointer from the row above.
  const taller = await grid.locator("[data-column]").evaluateAll(
    (cells) =>
      cells.filter((cell) => {
        const row = cell.closest('[role="row"]') ?? cell;
        const [inner, outer] = [cell, row].map((box) =>
          box.getBoundingClientRect(),
        );
        return inner && outer && inner.height > outer.height;
      }).length,
  );
  expect(taller).toBe(0);

  const filter = page.getByRole("textbox", { name: "Filter rows" });
  await filter.fill("tick");
  await expect(ticker).toBeVisible();
  await expect(web).toBeHidden();

  await filter.fill("/(?=a)/");
  await expect(filter).toHaveAttribute("aria-invalid", "true");
  await expect(filter).toHaveAccessibleDescription(
    /look-around, including look-ahead and look-behind, is not supported/,
  );
  await expect(ticker).toBeVisible();
  await expect(web).toBeHidden();

  await page.getByRole("button", { name: "Clear filter rows" }).click();
  await web.click();
  const details = page.getByRole("complementary", { name: "Pod details" });
  await expect(details.getByRole("heading", { name: "Pod web" })).toBeVisible();
  await expect(details.getByRole("group", { name: "Verdict" })).toHaveText(
    /Running\s*1\/1 ready · no restarts/,
  );
  await accessible(page);
});

test("an object page shows the deployment, its pods, its events and its revisions", async ({
  page,
}) => {
  await openList(page, "deploy");
  await page.getByRole("row", { name: /^Mark row ticker / }).click();
  await page.getByRole("button", { name: "Open in an editor" }).click();
  const object = page.getByRole("region", { name: "Deployment ticker" });
  await expect(
    object.getByRole("heading", { name: "Deployment ticker" }),
  ).toBeVisible();
  await expect(object.getByRole("group", { name: "Verdict" })).toHaveText(
    /1\/1 ready/,
  );
  await expect(object.getByRole("region", { name: "Rollout" })).toContainText(
    "1 of 1 ready",
  );
  await expect(
    object
      .getByRole("region", { name: "Pods" })
      .getByRole("row", { name: /ticker-/ }),
  ).toBeVisible();
  await expect(object.getByRole("region", { name: "Events" })).toContainText(
    /Scaled (up|down) replica set ticker-\w+ from \d+ to \d+/,
  );
  await accessible(page);

  await object.getByRole("tab", { name: "History" }).click();
  await expect(object.getByRole("grid", { name: "Revisions" })).toContainText(
    "Current",
  );
  await accessible(page);
});

test("logs stream a line a second", async ({ page }) => {
  await openList(page, "deploy");
  await page.getByRole("row", { name: /^Mark row ticker / }).click();
  await page.getByRole("button", { name: "Logs" }).click();
  const log = page.getByRole("log", { name: "Logs of ticker" });
  const latest = async () =>
    Math.max(
      ...[...(await log.innerText()).matchAll(/tick (\d+)/g)].map(([, n]) =>
        Number(n),
      ),
    );
  await expect.poll(latest).toBeGreaterThan(0);
  const seen = await latest();
  await expect.poll(latest).toBeGreaterThan(seen + 2);
  await accessible(page);
});

test("an edit is previewed against the server's dry run and applied", async ({
  page,
}) => {
  await setType(page, "None");
  await openList(page, "cm");
  await page.getByRole("row", { name: /^Mark row settings / }).click();
  await page.getByRole("button", { name: "Open in an editor" }).click();
  await page.getByRole("tab", { name: "YAML" }).click();
  const yaml = page.getByRole("tabpanel", { name: "YAML" });
  await expect(yaml.getByText("In sync with the cluster")).toBeVisible();

  const key = `smoke-${String(Date.now())}`;
  await yaml.getByText("retries", { exact: true }).click();
  await page.keyboard.press("End");
  await page.keyboard.press("Enter");
  await page.keyboard.type(`${key}: edited`);
  await expect(yaml.getByText("Edited, not applied")).toBeVisible();
  await yaml.getByRole("button", { name: /^Apply/ }).click();

  const preview = page.getByRole("tabpanel", { name: /^Apply · settings/ });
  await expect(preview.getByText(`${key}: edited`)).toBeVisible();
  await accessible(page);
  await preview.getByRole("button", { name: "Apply" }).click();

  const mode = page.getByRole("dialog", { name: MODE });
  await expect(mode).toBeVisible();
  await accessible(page);
  await mode.getByRole("button", { name: "Staging" }).click();

  const confirm = page.getByRole("dialog", {
    name: /^Apply your changes to config map settings/,
  });
  await expect(confirm).toBeVisible();
  await accessible(page);
  await confirm.getByRole("button", { name: "Apply" }).click();
  await expect(
    page.getByRole("status").filter({ hasText: "Applied config map settings" }),
  ).toBeVisible();
  await expect(yaml.getByText("In sync with the cluster")).toBeVisible();
  await page.getByRole("tab", { name: "Overview" }).click();
  await expect(
    page
      .getByRole("region", { name: "ConfigMap settings" })
      .getByRole("region", { name: "Data", exact: true }),
  ).toContainText(key);
  await accessible(page);
});

test("a scale asks, scales and is undone", async ({ page }) => {
  await setType(page, "Staging");
  await openList(page, "deploy");
  await page.getByRole("row", { name: /^Mark row ticker / }).click();
  await page.getByRole("button", { name: "Open in an editor" }).click();
  const object = page.getByRole("region", { name: "Deployment ticker" });
  const pods = object
    .getByRole("region", { name: "Pods" })
    .getByRole("row", { name: /ticker-/ });
  await expect(pods).toHaveCount(1);

  await object.getByRole("button", { name: /^Scale/ }).click();
  await page.getByRole("combobox", { name: "Quick access" }).fill("2");
  await accessible(page);
  await page.keyboard.press("Enter");

  const confirm = page.getByRole("dialog", {
    name: /^Scale deployment ticker/,
  });
  await expect(confirm).toBeVisible();
  await accessible(page);
  await confirmByName(confirm, "Scale to 2");

  const toast = page
    .getByRole("status")
    .filter({ hasText: "Scaled deployment ticker to 2" });
  await expect(toast).toBeVisible();
  await expect(pods).toHaveCount(2);
  await toast.getByRole("button", { name: /^Undo/ }).click();
  await confirmByName(
    page.getByRole("dialog", {
      name: /^Scale deployment ticker in twigo-smoke back to 1/,
    }),
    "Undo",
  );
  await expect(pods).toHaveCount(1);
  await accessible(page);
});

test("a shell runs what is typed", async ({ page }) => {
  await setType(page, "Staging");
  await openList(page, "pods");
  await page
    .getByRole("row", { name: /Deployment ticker / })
    .getByRole("button", { name: "Expand" })
    .click();
  await page.getByRole("row", { level: 2 }).click();
  await page.getByRole("button", { name: "Shell" }).click();
  const confirm = page.getByRole("dialog", {
    name: /^Open a shell in container ticker of pod ticker-/,
  });
  await expect(confirm).toBeVisible();
  await accessible(page);
  await confirm.getByRole("button", { name: "Open shell" }).click();

  const input = page.getByRole("textbox", { name: "Terminal input" });
  const screen = page.locator(".xterm-rows");
  await expect(screen).toContainText(/bash-[\d.]+#/);
  await input.pressSequentially("echo hello-$((6*7))");
  await input.press("Enter");
  await expect(screen).toContainText("hello-42");
  await accessible(page);
});

test("a container with no shell gets one beside it", async ({ page }) => {
  await setType(page, "Staging");
  await openList(page, "pods");
  await page.getByRole("row", { name: /Pod web / }).click();
  await page.getByRole("button", { name: "Shell" }).click();
  await page
    .getByRole("dialog", { name: /^Open a shell in container dns of pod web/ })
    .getByRole("button", { name: "Open shell" })
    .click();
  const offer = page.getByRole("button", { name: "Debug…" });
  await expect(offer).toBeVisible();
  await accessible(page);

  await offer.click();
  const image = page.getByRole("textbox", { name: "Image" });
  await expect(image).toBeFocused();
  await accessible(page);
  await image.fill(SHELL_IMAGE);
  await image.press("Enter");
  const confirm = page.getByRole("dialog", {
    name: /^Add a debug container to pod web/,
  });
  await expect(confirm).toBeVisible();
  await accessible(page);
  await confirm.getByRole("button", { name: "Add debug container" }).click();

  const screen = page.locator(".xterm-rows").last();
  await expect(screen).toContainText(/bash-[\d.]+\$/);
  const input = page.getByRole("textbox", { name: "Terminal input" });
  await expect(input).toBeFocused();
  await input.pressSequentially("echo hello-$((6*7))");
  await input.press("Enter");
  await expect(screen).toContainText("hello-42");
  await accessible(page);
});

test("a forward is reached from outside", async ({ page, request }) => {
  await openList(page, "pods");
  await page.getByRole("row", { name: /Pod web / }).click();
  await page.getByRole("button", { name: "Forward" }).click();
  await page.getByRole("option", { name: /^web 8080/ }).click();

  const forward = page.getByRole("tabpanel", { name: /^web:web/ });
  await expect(forward.getByText("Ready", { exact: true })).toBeVisible();
  const address = await forward.getByText(/^localhost:\d+$/).innerText();
  const answer = await request.get(`http://${address}/health`);
  expect(answer.ok()).toBe(true);
  expect(await answer.text()).toBe("OK");
  await accessible(page);

  await page.getByRole("button", { name: "Remove" }).click();
  await expect(forward).toBeHidden();
  await expect(request.get(`http://${address}/health`)).rejects.toThrow();
});

test("a reload lists again", async ({ page }) => {
  await openList(page, "pods");
  const rows = page
    .getByRole("treegrid", { name: "Pods" })
    .getByRole("row", { name: /^Expand / });
  await expect(rows).toHaveCount(2);
  await reload(page);
  await expect(rows).toHaveCount(2);
  await accessible(page);
});
