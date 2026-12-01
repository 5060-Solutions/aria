import { beforeEach, describe, expect, it, vi } from "vitest";

const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

import { useCaptionsStore } from "./captionsStore";

const line = (id: number) => ({ id, speaker: "remote" as const, text: `t${id}`, startMs: 0, endMs: 1 });

beforeEach(() => {
  invoke.mockReset();
  useCaptionsStore.setState({
    enabled: false,
    includeMine: false,
    loaded: false,
    lines: {},
    notice: {},
    stats: {},
  });
});

describe("captions settings", () => {
  it("are off until the backend says otherwise", () => {
    const s = useCaptionsStore.getState();
    expect(s.enabled).toBe(false);
    expect(s.includeMine).toBe(false);
  });

  it("load from the backend", async () => {
    invoke.mockResolvedValueOnce({ enabled: true, includeMine: true });
    await useCaptionsStore.getState().load();
    expect(invoke).toHaveBeenCalledWith("captions_settings");
    expect(useCaptionsStore.getState()).toMatchObject({ enabled: true, includeMine: true, loaded: true });
  });

  it("stay off when the backend cannot be reached", async () => {
    invoke.mockRejectedValueOnce(new Error("no backend"));
    await useCaptionsStore.getState().load();
    expect(useCaptionsStore.getState()).toMatchObject({ enabled: false, includeMine: false, loaded: true });
  });

  it("are saved before they are shown as on", async () => {
    invoke.mockResolvedValueOnce({ enabled: true, includeMine: false });
    await useCaptionsStore.getState().setEnabled(true);
    expect(invoke).toHaveBeenCalledWith("captions_set_settings", {
      settings: { enabled: true, includeMine: false },
    });
    expect(useCaptionsStore.getState().enabled).toBe(true);
  });

  it("stay as they were when saving fails", async () => {
    invoke.mockRejectedValueOnce(new Error("disk full"));
    await useCaptionsStore.getState().setEnabled(true);
    expect(useCaptionsStore.getState().enabled).toBe(false);
  });

  it("turning captions off discards what is on screen", async () => {
    useCaptionsStore.setState({ enabled: true, lines: { c1: [line(1)] }, notice: { c1: "x" } });
    invoke.mockResolvedValueOnce({ enabled: false, includeMine: false });
    await useCaptionsStore.getState().setEnabled(false);
    expect(useCaptionsStore.getState().lines).toEqual({});
    expect(useCaptionsStore.getState().notice).toEqual({});
  });
});

describe("caption lines", () => {
  it("are kept per call", () => {
    const s = useCaptionsStore.getState();
    s.addLine("c1", line(1));
    s.addLine("c2", line(1));
    expect(Object.keys(useCaptionsStore.getState().lines)).toEqual(["c1", "c2"]);
  });

  it("are dropped with the call", () => {
    const s = useCaptionsStore.getState();
    s.addLine("c1", line(1));
    s.setNotice("c1", "model-missing");
    s.clearCall("c1");
    expect(useCaptionsStore.getState().lines).toEqual({});
    expect(useCaptionsStore.getState().notice).toEqual({});
  });
});
