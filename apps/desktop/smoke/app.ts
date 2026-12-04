import AxeBuilder from "@axe-core/playwright";
import {
  expect,
  test as base,
  type Locator,
  type Page,
} from "@playwright/test";
import { TOKEN } from "./host.ts";

export const NAMESPACE = "twigo-smoke";

const WCAG = ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa"];

/**
 * What the app breaks and the flows pass over: a rule axe reports, the markup
 * of the elements it reports it on and, where that markup alone would match
 * others, their place in the page, each with what is wrong.
 *
 * @todo: remove an entry once the app has fixed what it names.
 */
const KNOWN_VIOLATIONS: [rule: string, html: RegExp, target?: RegExp][] = [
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
  // axe cuts the value of an attribute at 20 characters.
  ["label-content-name-mismatch", / aria-label="Where the lines star/],
  // A list's menu of rows by health is named by what it sets and, once its
  // toolbar gives way, as on Linux's wider fonts, shows the choice and its count.
  ["label-content-name-mismatch", / aria-label="Rows by health"/],
  // An object's link in the details is named by its kind and name and shows its name.
  [
    "label-content-name-mismatch",
    /^<button type="button" title="[^"]+" aria-label="[^"]+" class="rounded-sm text-left text-brand /,
  ],
  // The vitals' dl holds a div in a div where a dt and a dd belong.
  ["definition-list", / aria-label="Vitals" /],
  // A tab holds its close button.
  ["nested-interactive", /^<div class="dv-tab /],
  // Both sides of a diff editor have no name.
  [
    "aria-input-field-name",
    / class="native-edit-context" /,
    /^\.(original|modified)-in-monaco-diff-editor /,
  ],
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

const reloads = new WeakMap<Page, number>();

/** Reloads the page, which is the one new document a flow may ask for. */
export async function reload(page: Page) {
  reloads.set(page, (reloads.get(page) ?? 0) + 1);
  await page.reload();
}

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
 * closed here. A page that logs an error, or loads a new document that the
 * flow did not ask for, as Vite does to reload what it optimized late, fails
 * its test at once.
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
    let loaded = 0;
    page.on("load", () => {
      loaded += 1;
      if (loaded <= (reloads.get(page) ?? 0)) return;
      const message = "the page reloaded, which the flow did not ask for";
      errors.push(message);
      void page.close({ reason: message });
    });
    const started = page
      .getByRole("contentinfo")
      .getByRole("status", { name: /Kubernetes v/ });
    await expect(started.or(failed(page))).toBeVisible();
    await stopsIfFailed(page);
    const close = page.getByRole("button", { name: /^Close / });
    while ((await close.count()) > 0) await close.first().click();
    await provide(page);
    if (!page.isClosed()) await stopsIfFailed(page);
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

export async function confirmByName(dialog: Locator, button: string) {
  const asked = await dialog.getByText(/^Type .+ to confirm$/).innerText();
  await dialog
    .getByRole("textbox")
    .fill(asked.replace(/^Type (.+) to confirm$/, "$1"));
  await dialog.getByRole("button", { name: button }).click();
}

const TYPES = { Staging: "Staging · guarded", None: "Not marked" };

/**
 * Sets the context's type through its command. The host keeps the type for
 * the run, and a context nobody marked asks what it is before its first
 * write or shell, so a flow that makes either sets the type it needs first.
 */
export async function setType(page: Page, type: keyof typeof TYPES) {
  const chip = page.getByRole("button", { name: /^Mode of kind-/ });
  if ((await chip.getAttribute("aria-label"))?.endsWith(TYPES[type])) return;
  await page.getByRole("button", { name: /^Search / }).click();
  await page
    .getByRole("combobox", { name: "Quick access" })
    .fill(">Set Environment Type");
  await page.keyboard.press("Enter");
  await page.getByRole("option", { name: new RegExp(`^${type}`) }).click();
  if (type === "None")
    await confirmByName(
      page.getByRole("dialog", { name: /^Clear the type of / }),
      "Clear type",
    );
  await expect(chip).toHaveAccessibleName(new RegExp(`${TYPES[type]}$`));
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
          ({ html, target }) =>
            !KNOWN_VIOLATIONS.some(
              ([rule, known, where]) =>
                rule === id &&
                known.test(html) &&
                (where?.test(target.join(" ")) ?? true),
            ),
        )
        .map(({ target }) => ({ scheme, rule: id, target: target.join(" ") })),
    );
    expect(found).toEqual([]);
  }
}
