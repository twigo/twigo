import { expect, test } from "vitest";
import type { ErrorCode } from "@twigo/protocol";
import { errorLabel, troubleWords } from "./errorWords";

test.each<[ErrorCode, string]>([
  ["connect.refused", "unreachable"],
  ["connect.certificate", "unreachable"],
  ["credentials.plugin-failed", "not signed in"],
  ["credentials.untrusted", "not signed in"],
  ["server.unauthorized", "not signed in"],
  ["server.forbidden", "access denied"],
  ["server.other", "server error"],
  ["kubeconfig.unparsable", "kubeconfig error"],
  ["context.missing-user", "kubeconfig error"],
  ["kuberc.unreadable", "kuberc error"],
  ["answer.undecodable", "error"],
])("a cluster that fails with %s is %s", (code, words) => {
  expect(troubleWords({ code })).toBe(words);
});

test("a list that failed is named by the server's own reason, or by what is wrong where it gave none", () => {
  const answered = (reason: string) => ({ reason, causes: [] });
  expect(
    errorLabel({ code: "server.invalid", server: answered("BadRequest") }),
  ).toBe("BadRequest");
  expect(errorLabel({ code: "server.other", server: answered("") })).toBe(
    "Server error",
  );
  expect(errorLabel({ code: "connect.refused" })).toBe("Unreachable");
});
