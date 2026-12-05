import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";
import { inWorkbench } from "@twigo/workbench/testing";
import { base } from "../../test/edits";
import { setupEdit } from "../../test/fake";
import { YamlSurface } from "./YamlSurface";

vi.mock("./YamlEditor", () => ({ default: () => null }));

afterEach(cleanup);

test("an object's bar says that it changed after the person opened it", async () => {
  const { workbench, edits, uri } = await setupEdit();
  edits.copies.see(
    uri,
    JSON.stringify({
      ...base,
      metadata: { ...base.metadata, resourceVersion: "9" },
      data: { a: "9" },
    }),
    false,
  );
  render(
    <YamlSurface
      edits={edits}
      uri={uri}
      space="dev"
      text=""
      onChange={() => undefined}
      statusLocked={false}
      schemaKind={undefined}
      note=""
    />,
    { wrapper: inWorkbench(workbench) },
  );
  expect(screen.getByText("Changed on server")).toBeTruthy();
  expect(
    screen.getByText("The object changed after you opened it."),
  ).toBeTruthy();
});
