import { describe, expect, it } from "vitest";
import type { ActiveCall } from "../types/sip";
import { headsetCallState, IDLE_HEADSET_STATE, planHeadsetAction } from "./headsetControl";

function call(over: Partial<ActiveCall>): ActiveCall {
  return {
    id: "c1",
    state: "connected",
    direction: "inbound",
    muted: false,
    held: false,
    recording: false,
    ...over,
  } as ActiveCall;
}

describe("headsetCallState", () => {
  it("is idle with no primary call or an ended one", () => {
    expect(headsetCallState(null)).toEqual(IDLE_HEADSET_STATE);
    expect(headsetCallState(call({ state: "ended" }))).toEqual(IDLE_HEADSET_STATE);
  });

  it("an incoming call is ringing, and its mute and hold flags do not count", () => {
    expect(headsetCallState(call({ state: "incoming", muted: true }))).toEqual({
      phase: "ringing",
      muted: false,
      held: false,
    });
  });

  it("a call in progress carries its mute and hold", () => {
    expect(headsetCallState(call({ state: "held", held: true }))).toEqual({
      phase: "inCall",
      muted: false,
      held: true,
    });
  });
});

describe("planHeadsetAction", () => {
  it("answers only a ringing call", () => {
    expect(planHeadsetAction("answer", call({ state: "incoming" }))).toEqual({
      kind: "answer",
      callId: "c1",
    });
    expect(planHeadsetAction("answer", call({ state: "connected" }))).toBeNull();
  });

  it("rejects an incoming call and hangs up one in progress", () => {
    expect(planHeadsetAction("reject", call({ state: "incoming" }))).toEqual({
      kind: "hangUp",
      callId: "c1",
    });
    expect(planHeadsetAction("hangUp", call({ state: "connected" }))).toEqual({
      kind: "hangUp",
      callId: "c1",
    });
  });

  it("toggles mute to the opposite of the current state", () => {
    expect(planHeadsetAction("toggleMute", call({ muted: false }))).toEqual({
      kind: "toggleMute",
      callId: "c1",
      mute: true,
    });
    expect(planHeadsetAction("toggleMute", call({ muted: true }))).toEqual({
      kind: "toggleMute",
      callId: "c1",
      mute: false,
    });
  });

  it("does not hold a call that is still dialing", () => {
    expect(planHeadsetAction("toggleHold", call({ state: "dialing" }))).toBeNull();
    expect(planHeadsetAction("toggleHold", call({ state: "connected" }))).toEqual({
      kind: "toggleHold",
      callId: "c1",
      hold: true,
    });
  });

  it("does nothing without a primary call, so a stale press is harmless", () => {
    expect(planHeadsetAction("hangUp", null)).toBeNull();
    expect(planHeadsetAction("toggleMute", undefined)).toBeNull();
  });
});
