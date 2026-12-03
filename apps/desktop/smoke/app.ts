import AxeBuilder from "@axe-core/playwright";
import { expect, test as base, type Page } from "@playwright/test";
import { TOKEN } from "./host.ts";

export const NAMESPACE = "twigo-smoke";

const WCAG = ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa"];

/**
 * What the app breaks and the flows pass over: a rule axe reports and the
 * markup of the elements it reports it on, each with what is wrong.
 *
 * @todo: remove an entry once the app has fixed what it names.
 */
const KNOWN_VIOLATIONS: [rule: string, html: RegExp][] = [
  // The search button's name leaves out the shortcut it shows.
  ["label-content-name-mismatch", /^<button[^>]* aria-label="Search /],
  // A space's button in the rail is named by its context and shows its initials.
  [
    "label-content-name-mismatch",
    / aria-current="true" class="group relative /,
  ],
  // An action's name leaves out the key its button shows.
  [
    "label-content-name-mismatch",
    / aria-label="[^"]+" tabindex="-?\d" class="inline-flex h-6\.5 /,
  ],
  // The log's menu of where the lines start is named by what it sets and shows the choice.
  ["label-content-name-mismatch", / aria-haspopup="menu" /],
  // An object's link in the details is named by its kind and name and shows its name.
  [
    "label-content-name-mismatch",
    /^<button type="button" title="[^"]+" aria-label="[^"]+" class="rounded-sm text-left text-brand /,
  ],
  // The vitals' dl holds a div in a div where a dt and a dd belong.
  ["definition-list", / aria-label="Vitals" /],
  // A tab holds its close button.
  ["nested-interactive", /^<div class="dv-tab /],
  // The original side of a diff editor has no name.
  ["aria-input-field-name", / class="native-edit-context" /],
  // Quick access's list has no option while it asks for a value.
  ["aria-required-children", / aria-label="Suggestions" /],
];

/**
 * The uncaught errors the app throws and the flows pass over.
 *
 * @todo: remove an entry once the app no longer throws it.
 */
const KNOWN_ERRORS = [
  // Monaco's diff editor rejects it as the apply preview opens. It was gone
  // with React's StrictMode taken out once; the cause is not found.
  "no diff result available",
];

const failed = (page: Page) => page.getByText("Twigo could not start");

/** The page that says it could not start, or that the host closed, ends the test with what it says. */
async function stopsIfFailed(page: Page) {
  if (await failed(page).isVisible())
    throw new Error(
      `the page failed: ${await page.locator("body").innerText()}`,
    );
}

/**
 * A page of the app on the host. The host keeps the workbench's state for the
 * whole run, so a page starts with what the one before left open: it is
 * closed here, and a page that logs an error fails its test.
 */
export const test = base.extend({
  page: async ({ page }, provide) => {
    const errors: string[] = [];
    page.on("pageerror", ({ message }) => {
      if (!KNOWN_ERRORS.includes(message)) errors.push(`uncaught: ${message}`);
    });
    page.on("console", (message) => {
      if (message.type() === "error") errors.push(`console: ${message.text()}`);
    });
    await page.goto(`/#token=${TOKEN}`);
    const started = page
      .getByRole("contentinfo")
      .getByRole("status", { name: /Kubernetes v/ });
    await expect(started.or(failed(page))).toBeVisible();
    await stopsIfFailed(page);
    const close = page.getByRole("button", { name: /^Close / });
    while ((await close.count()) > 0) await close.first().click();
    await provide(page);
    await stopsIfFailed(page);
    expect(errors).toEqual([]);
  },
});

export async function openList(page: Page, kind: string) {
  await page.getByRole("button", { name: /^Search / }).click();
  await page
    .getByRole("combobox", { name: "Quick access" })
    .fill(`:${kind} ${NAMESPACE}`);
  await expect(
    page.getByRole("option", { name: new RegExp(`in ${NAMESPACE}$`) }),
  ).toBeVisible();
  await page.keyboard.press("Enter");
}

/** What WCAG 2.0, 2.1 and 2.2 at levels A and AA find in the page, in both themes. */
export async function accessible(page: Page) {
  for (const scheme of ["dark", "light"] as const) {
    await page.emulateMedia({ colorScheme: scheme });
    const root = page.locator("html");
    if (scheme === "dark") await expect(root).toHaveClass(/\bdark\b/);
    else await expect(root).not.toHaveClass(/\bdark\b/);
    const { violations } = await new AxeBuilder({ page })
      .withTags(WCAG)
      .analyze();
    const found = violations.flatMap(({ id, nodes }) =>
      nodes
        .filter(
          ({ html }) =>
            !KNOWN_VIOLATIONS.some(
              ([rule, known]) => rule === id && known.test(html),
            ),
        )
        .map(({ target }) => ({ scheme, rule: id, target: target.join(" ") })),
    );
    expect(found).toEqual([]);
  }
}
