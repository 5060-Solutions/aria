import { describe, expect, it } from "vitest";
import { filedInHistory, originateCallFields, originateOf, ringInstead, shownState } from "./originateCall";
import { shouldPlayRingback } from "./ringback";

describe("originateOf", () => {
  it("is an originate only with both the id and the number", () => {
    expect(originateOf({ originateId: "c1", originateTo: "13035550100" })).toEqual({ id: "c1", to: "13035550100" });
    expect(originateOf({ originateId: "c1" })).toBeNull();
    expect(originateOf({ originateTo: "1002" })).toBeNull();
    expect(originateOf({})).toBeNull();
  });
});

describe("an originate leg", () => {
  const o = { id: "c1", to: "13035550100" };

  it("shows as an outgoing call to the number", () => {
    const f = originateCallFields(o, "pbx.example.com");
    expect(f.direction).toBe("outbound");
    expect(f.state).toBe("dialing");
    expect(f.remoteUri).toBe("sip:13035550100@pbx.example.com");
    expect(originateCallFields(o, undefined).remoteUri).toBe("sip:13035550100");
  });

  it("keeps saying Calling once the PBX leg is connected", () => {
    const call = originateCallFields(o, "pbx");
    expect(shownState(call, "connected")).toBe("dialing");
    expect(shownState(call, "held")).toBe("held");
    expect(shownState({}, "connected")).toBe("connected");
  });

  it("is not filed in history, the call it dials is", () => {
    expect(filedInHistory(originateCallFields(o, "pbx"))).toBe(false);
    expect(filedInHistory({})).toBe(true);
  });

  it("rings like any call when it could not be answered", () => {
    const f = ringInstead("sip:200@pbx", "PBX");
    expect(f.state).toBe("incoming");
    expect(f.direction).toBe("inbound");
    expect(f.originateId).toBeUndefined();
  });

  it("is muted, and rings unmuted when it could not be answered", () => {
    expect(originateCallFields(o, "pbx").muted).toBe(true);
    expect(ringInstead("sip:x@pbx", undefined).muted).toBe(false);
  });

  it("plays no ringback tone", () => {
    expect(shouldPlayRingback(originateCallFields(o, "pbx"))).toBe(false);
    expect(shouldPlayRingback({ state: "dialing" })).toBe(true);
  });
});
