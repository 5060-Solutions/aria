import { describe, expect, it } from "vitest";
import {
  destinationOf,
  originateErrorKey,
  originateFailedKey,
  offerable,
  originateOutcome,
  statusReadDeniedKey,
  parseOriginated,
  parseOriginateDetail,
  parseOriginateStatus,
  placeableDevices,
} from "./callFromDevice";
import { parseDevices } from "./callMove";

describe("placeableDevices", () => {
  const devices = parseDevices([
    { registration_id: "me", label: "This Mac", online: true, can_place_calls: true, current: true },
    { registration_id: "a", label: "iPhone", online: true, can_place_calls: true },
    { registration_id: "b", label: "Desk phone", online: true, can_place_calls: false },
    { registration_id: "c", label: "Old phone", online: false, can_place_calls: true },
    { registration_id: "d", label: "Android", online: true },
  ]);

  it("offers only online devices the PBX says can place calls, never this computer", () => {
    expect(placeableDevices(devices, "me").map((d) => d.label)).toEqual(["iPhone"]);
  });

  it("offers nothing from a PBX that does not send the flag", () => {
    expect(placeableDevices(parseDevices([{ registration_id: "a", label: "x", online: true }]), null)).toEqual([]);
  });
});

describe("destinationOf", () => {
  it("takes the number out of a dial URI", () => {
    expect(destinationOf("sip:+13035550100@pbx.example.com")).toBe("+13035550100");
    expect(destinationOf("sips:1002@pbx;user=phone")).toBe("1002");
    expect(destinationOf("tel:+1 303 555 0100")).toBe("+13035550100");
    expect(destinationOf(" 1002 ")).toBe("1002");
  });
});

describe("the PBX's answers", () => {
  it("reads the call id of a 201", () => {
    expect(parseOriginated({ call_id: "abc" })).toBe("abc");
    expect(parseOriginated({})).toBeNull();
    expect(parseOriginated(null)).toBeNull();
  });

  it("reads each status, and reports a new or missing one as unreadable", () => {
    for (const s of ["pending", "ringing", "connected", "failed", "expired"] as const) {
      expect(parseOriginateStatus({ status: s })).toBe(s);
    }
    expect(parseOriginateStatus({ status: "dialing" })).toBe("unknown");
    expect(parseOriginateStatus({})).toBe("unknown");
    expect(parseOriginateStatus({ status: 3 })).toBe("unknown");
    expect(parseOriginateStatus({ call: { status: "connected" } })).toBe("unknown");
    expect(parseOriginateStatus(null)).toBe("unknown");
    expect(originateOutcome("unknown")).toBe("unreadable");
    expect(originateOutcome("pending")).toBe("waiting");
    expect(originateOutcome("ringing")).toBe("waiting");
    expect(originateOutcome("connected")).toBe("done");
    expect(originateOutcome("failed")).toBe("failed");
    expect(originateOutcome("expired")).toBe("failed");
  });

  it("has a message for every refusal the PBX documents", () => {
    const keys = [400, 403, 404, 409, 422, 429].map(originateErrorKey);
    expect(new Set(keys).size).toBe(6);
    expect(originateErrorKey(500)).toBe("callFromDevice.errGeneric");
    expect(originateErrorKey(undefined)).toBe("callFromDevice.errGeneric");
  });

  it("says a call nobody answered was not answered", () => {
    expect(originateFailedKey("expired")).toBe("callFromDevice.notAnswered");
    expect(originateFailedKey("timeout")).toBe("callFromDevice.notAnswered");
    expect(originateFailedKey("failed")).toBe("callFromDevice.failed");
  });
});

describe("a refused status read", () => {
  it("is final for 401, 403 and 404 only", () => {
    for (const s of [401, 403, 404]) expect(statusReadDeniedKey(s)).toBe("callFromDevice.statusDenied");
    for (const s of [undefined, 400, 429, 500, 503]) expect(statusReadDeniedKey(s)).toBeNull();
  });
});

describe("offerable", () => {
  it("is not offered for an emergency number, nor for nothing", () => {
    for (const n of ["911", "112", "999", "000", "+911"]) expect(offerable(n)).toBe(false);
    expect(offerable("")).toBe(false);
  });

  it("is offered for any other number, including one that only contains an emergency number", () => {
    for (const n of ["1002", "9111", "+13035550100", "*67", "9999"]) expect(offerable(n)).toBe(true);
  });
});

describe("parseOriginateDetail", () => {
  it("reads a non-empty detail string and nothing else", () => {
    expect(parseOriginateDetail({ status: "failed", detail: " busy " })).toBe("busy");
    expect(parseOriginateDetail({ detail: null })).toBeNull();
    expect(parseOriginateDetail({ detail: "  " })).toBeNull();
    expect(parseOriginateDetail({ detail: 4 })).toBeNull();
    expect(parseOriginateDetail(null)).toBeNull();
  });
});


it("never truncates an external or secure SIP address to a local originate number", () => {
  expect(destinationOf("sip:101@other.example", "pbx")).toBe("");
  expect(destinationOf("sip:101@pbx@other.example", "pbx")).toBe("");
  expect(destinationOf("sip:alice@pbx", "pbx")).toBe("");
  expect(destinationOf("sips:101@pbx", "pbx")).toBe("");
  expect(destinationOf("sip:101@PBX", "pbx")).toBe("101");
  expect(destinationOf("sip:*123%23@PBX", "pbx")).toBe("*123%23");
});
