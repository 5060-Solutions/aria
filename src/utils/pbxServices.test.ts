import { describe, expect, it } from "vitest";
import { serviceProblem, sameMailbox } from "./pbxServices";
import { showMessagesNav } from "./messaging";

describe("account service errors", () => {
  it("keeps login and connection problems actionable without exposing server responses", () => {
    expect(serviceProblem({ kind: "network", message: "HTTP 404" })).toBe("connection");
    expect(serviceProblem({ kind: "status", status: 404 })).toBe("address");
    expect(serviceProblem({ kind: "noMailbox" })).toBe("noMailbox");
    expect(serviceProblem({ kind: "unauthorized" })).toBe("signIn");
    expect(serviceProblem({ kind: "noPassword" })).toBe("signIn");
    expect(serviceProblem({ kind: "notBound" })).toBe("address");
    expect(serviceProblem({ status: 403 })).toBe("unavailable");
    expect(serviceProblem({ status: 429 })).toBe("busy");
    expect(serviceProblem({ status: 503 })).toBe("temporary");
  });

  it("keeps a sign-in 404 distinct from a missing inbox service", () => {
    const visible = (error: unknown) => showMessagesNav({ error, loaded: true, inboxes: [] });
    expect(visible({ kind: "status", status: 404 })).toBe(true);
    expect(visible({ kind: "rejected", status: 404 })).toBe(false);
    expect(visible({ kind: "rejected", status: 403 })).toBe(false);
    expect(visible({ kind: "server", status: 502 })).toBe(true);
    expect(visible({ kind: "unauthorized" })).toBe(true);
  });

  it("scopes cached capabilities and messages to the same binding", () => {
    const box = { accountId: "a", extension: "123", domain: "test.invalid", apiUrl: "https://pbx.example" };
    expect(sameMailbox(box, { ...box })).toBe(true);
    for (const key of Object.keys(box)) {
      expect(sameMailbox(box, { ...box, [key]: "different" })).toBe(false);
    }
    expect(sameMailbox(null, undefined)).toBe(false);
  });
});
