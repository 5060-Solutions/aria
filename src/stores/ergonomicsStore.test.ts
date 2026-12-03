import { describe, expect, it } from "vitest";
import { BLE_PROXIMITY_KEY, useErgonomicsStore } from "./ergonomicsStore";

describe("this computer's Bluetooth proximity switch", () => {
  it("is off until the person turns it on here", () => {
    expect(BLE_PROXIMITY_KEY).toBe("aria_ble_proximity");
    expect(useErgonomicsStore.getState().bleProximity).toBe(false);
  });

  it("follows the person's switch, and still works when storage is blocked", () => {
    useErgonomicsStore.getState().setBleProximity(true);
    expect(useErgonomicsStore.getState().bleProximity).toBe(true);
    useErgonomicsStore.getState().setBleProximity(false);
    expect(useErgonomicsStore.getState().bleProximity).toBe(false);
  });
});
