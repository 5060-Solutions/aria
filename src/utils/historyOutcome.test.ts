import { describe, expect, it } from "vitest";
import { missedLabelKey } from "./historyOutcome";

describe("missedLabelKey", () => {
  it("says a ring turned away while busy was missed while on another call", () => {
    expect(missedLabelKey({ missed: true, missedWhileBusy: true })).toBe("history.missedWhileBusy");
  });
  it("says any other unanswered ring was missed", () => {
    expect(missedLabelKey({ missed: true })).toBe("history.missed");
  });
  it("says nothing for a call that was not missed", () => {
    expect(missedLabelKey({ missed: false })).toBeNull();
    expect(missedLabelKey({ missed: false, answeredElsewhere: true })).toBeNull();
  });
});
