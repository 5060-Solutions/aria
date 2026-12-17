import { afterAll, beforeAll, describe, expect, it, vi } from "vitest";
import React, { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import type { ActiveCall, SipAccount } from "../../types/sip";

import type * as CallControlsModule from "./CallControls";
import type { useAppStore } from "../../stores/appStore";
import type { useVideoStore } from "../../video/camera";

let controls: typeof CallControlsModule;
let app: typeof useAppStore;
let video: typeof useVideoStore;
beforeAll(async () => {
  vi.stubGlobal("localStorage", { getItem: () => null, setItem: () => {} });
  vi.stubGlobal("navigator", { language: "en-US" });
  vi.stubGlobal("window", {
    matchMedia: () => ({ matches: false, addEventListener: () => {}, removeEventListener: () => {} }),
    addEventListener: () => {}, removeEventListener: () => {},
  });
  await import("../../i18n");
  ({ useAppStore: app } = await import("../../stores/appStore"));
  ({ useVideoStore: video } = await import("../../video/camera"));
  // Render the current client snapshot in this server-only test.
  vi.spyOn(React, "useSyncExternalStore").mockImplementation((_, snapshot) => snapshot());
  controls = await import("./CallControls");
});

afterAll(() => { vi.restoreAllMocks(); vi.unstubAllGlobals(); });

function buttons(patch: Partial<ActiveCall> = {}, multi = false, enableVideo = true) {
  const call: ActiveCall = {
    id: "one", accountId: "test", remoteUri: "sip:person@pbx.test", state: "connected",
    direction: "outbound", muted: false, held: false, recording: false, ...patch,
  };
  const held: ActiveCall = { ...call, id: "two", state: "held", held: true };
  app.setState({
    activeCall: call, activeCalls: multi ? [call, held] : [call], activeAccountId: "test",
    accounts: [{ id: "test", pbxApiUrl: "https://pbx.test" } as SipAccount],
  });
  video.setState({
    feature: enableVideo ? "ready" : "off",
    status: { callId: call.id } as NonNullable<ReturnType<typeof video.getState>["status"]>,
  });
  const html = renderToStaticMarkup(createElement(controls.CallControls, { keypadOpen: false, onToggleKeypad: () => {} }));
  return Array.from(html.matchAll(/<button[^>]*aria-label="([^"]+)"/g), m => m[1]);
}

describe("in-call controls", () => {
  it("keeps an enabled PBX with video to two rows and a dedicated hang up button", () => {
    expect(buttons()).toEqual(["Mute", "Keypad", "Hold", "Add video", "Transfer", "More", "Hang up"]);
  });

  it("keeps the first row stable and the active recording directly stoppable", () => {
    const labels = buttons({ muted: true, recording: true }, true);
    expect(labels.slice(0, 3)).toEqual(["Unmute", "Keypad", "Hold"]);
    expect(labels).toContain("Stop Rec");
    expect(labels[labels.length - 1]).toBe("Hang up");
    expect(labels.length).toBeLessThanOrEqual(7);
    expect(buttons({ state: "held", held: true })[2]).toBe("Resume");
  });

  it("keeps swap reachable and does not offer transfers on a direct call", () => {
    expect(buttons({}, true)).toContain("Swap");
    expect(buttons({ directSip: true }, false, false)).toEqual(["Mute", "Keypad", "Hold", "Record", "Audio", "Hang up"]);
  });
});
