import { act, render } from "@testing-library/react";
import type { Report } from "@twigo/protocol";
import { createFake, REPORT, type FakeBackend } from "@twigo/protocol/testing";
import { Toaster } from "@twigo/ui";
import { testWorkbench } from "../fake";
import { inWorkbench } from "../testing";
import { ReportDialog } from "./ReportDialog";

/**
 * The report dialog open on the report the core recorded, or on `report`,
 * with every text it put on the clipboard in the order they came. What the
 * dialog sent is `fake.calls`, and a command it should be refused is
 * scripted on the fake before this.
 */
export async function openReport(
  fake: FakeBackend = createFake(),
  report: Report = REPORT,
) {
  fake.reply("report_problem", report);
  const clipboard: string[] = [];
  Object.defineProperty(navigator, "clipboard", {
    configurable: true,
    value: {
      writeText: (text: string) => {
        clipboard.push(text);
        return Promise.resolve();
      },
    },
  });
  const workbench = await testWorkbench(fake);
  render(
    <>
      <ReportDialog />
      <Toaster />
    </>,
    { wrapper: inWorkbench(workbench) },
  );
  await act(() => workbench.problemReport.show());
  return { workbench, fake, clipboard };
}
