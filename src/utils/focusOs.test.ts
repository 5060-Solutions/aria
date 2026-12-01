import { beforeEach, describe, expect, it, vi } from "vitest";

const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

import { askFocusAccess, readOsFocus, turnedOn } from "./focusOs";

describe("reading the OS Focus", () => {
  beforeEach(() => {
    invoke.mockReset();
  });

  it("the poll reads the state and never asks for permission", async () => {
    invoke.mockResolvedValue("on");
    expect(await readOsFocus()).toBe("on");
    expect(invoke).toHaveBeenCalledTimes(1);
    expect(invoke).toHaveBeenCalledWith("os_focus_state");
  });

  it("a failed read is unknown, so nothing is changed", async () => {
    invoke.mockRejectedValue(new Error("no backend"));
    expect(await readOsFocus()).toBe("unknown");
  });

  it("asking for access is its own call", async () => {
    invoke.mockResolvedValue("off");
    expect(await askFocusAccess()).toBe("off");
    expect(invoke).toHaveBeenCalledWith("os_focus_request_access");
  });
});

describe("when the permission is asked for", () => {
  it("only when the person turns the setting on", () => {
    expect(turnedOn(false, true)).toBe(true);
    expect(turnedOn(true, true)).toBe(false);
    expect(turnedOn(true, false)).toBe(false);
    expect(turnedOn(false, false)).toBe(false);
  });
});
