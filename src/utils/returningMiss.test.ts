import { describe, expect, it } from "vitest";
import { RETURNING_MISS_WINDOW_MS, repeatReturningMiss } from "./returningCall";

const row = (over: Record<string, unknown> = {}) => ({
  accountId: "a",
  remoteUri: "sip:+13035550100@pbx",
  startTime: 1_000,
  missed: true,
  returning: true,
  ...over,
});
const call = { accountId: "a", remoteUri: "sips:+13035550100@other" };

describe("repeatReturningMiss", () => {
  it("matches a missed returning row from the same party inside the window", () => {
    expect(repeatReturningMiss([row()], call, 1_000 + RETURNING_MISS_WINDOW_MS - 1)).toBe(true);
  });
  it("does not match once the window has passed", () => {
    expect(repeatReturningMiss([row()], call, 1_000 + RETURNING_MISS_WINDOW_MS)).toBe(false);
  });
  it("does not match an ordinary, answered, other-party or other-account row", () => {
    expect(repeatReturningMiss([row({ returning: undefined })], call, 2_000)).toBe(false);
    expect(repeatReturningMiss([row({ missed: false })], call, 2_000)).toBe(false);
    expect(repeatReturningMiss([row({ remoteUri: "sip:1002@pbx" })], call, 2_000)).toBe(false);
    expect(repeatReturningMiss([row({ accountId: "b" })], call, 2_000)).toBe(false);
  });
  it("never folds withheld callers together", () => {
    const anon = { accountId: "a", remoteUri: "sip:anonymous@anonymous.invalid" };
    expect(repeatReturningMiss([row({ remoteUri: "sip:anonymous@anonymous.invalid" })], anon, 2_000)).toBe(false);
  });
  it("does not fold once a later call from the party was answered", () => {
    const answered = row({ missed: false, startTime: 1_500 });
    expect(repeatReturningMiss([answered, row()], call, 2_000)).toBe(false);
  });
});
