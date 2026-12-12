import { describe, expect, it } from "vitest";
import {
  HeavyLoadHold,
  MicGapWindow,
  duration,
  hasWarning,
  hints,
  kilohertz,
  sinceLastPacket,
  snapshotText,
  warns,
} from "./callHealth";
import { health } from "./callHealth.fixture";

describe("hints", () => {
  it("are empty on a clean call", () => {
    expect(hints(health())).toEqual([]);
    expect(hasWarning(hints(health()))).toBe(false);
  });

  it("warn that the computer is busy, last, and mark the indicator", () => {
    const list = hints(health({ heavyLoad: true, recentLossPercent: 3 }));
    expect(list).toEqual(["highLoss", "heavyLoad"]);
    expect(hasWarning(["heavyLoad"])).toBe(true);
    expect(warns("deviceLoad", health(), ["heavyLoad"])).toBe(true);
  });

  it("follow the held busy flag rather than the raw one", () => {
    expect(hints(health({ heavyLoad: false }), null, true)).toEqual(["heavyLoad"]);
    expect(hints(health({ heavyLoad: true }), null, false)).toEqual([]);
  });

  it("say nothing about loss, jitter or load while held", () => {
    const held = health({ onHold: true, heavyLoad: true, recentLossPercent: 10, jitterMs: 80, quality: "unknown" });
    expect(hints(held)).toEqual([]);
  });

  it("explain a Poor rating with no audio, or with a poor-quality hint", () => {
    expect(hints(health({ quality: "poor", mos: null, msSinceLastPacket: null }))).toEqual(["noAudio"]);
    expect(hints(health({ quality: "poor", mos: 3.2, recentLossPercent: 1.5 }))).toEqual(["poorQuality"]);
    expect(hints(health({ quality: "poor", mos: 2.9, recentLossPercent: 4 }))).toEqual(["highLoss"]);
  });

  it("treat paused audio as information and an unencrypted call as the padlock's job", () => {
    const paused = hints(health({ msSinceLastPacket: 4_000, quality: "unknown", mos: null }));
    expect(paused).toEqual(["audioPaused"]);
    expect(hasWarning(paused)).toBe(false);
    expect(hints(health({ encrypted: false }))).toEqual(["notEncrypted"]);
    expect(hasWarning(["notEncrypted"])).toBe(false);
  });

  it("flag slow sending and recent mic gaps", () => {
    expect(hints(health({ sentPerSecond: 40 }))).toEqual(["slowSend"]);
    expect(hints(health(), 5)).toEqual(["micGaps"]);
    expect(hints(health(), 4)).toEqual([]);
  });
});

describe("warns", () => {
  it("marks outgoing loss from the far end's report", () => {
    expect(warns("lossOut", health({ remoteLossPercent: 3 }), [])).toBe(true);
    expect(warns("lossOut", health({ remoteLossPercent: 0.5 }), [])).toBe(false);
    expect(warns("lossOut", health(), [])).toBe(false);
  });
});

describe("HeavyLoadHold", () => {
  it("keeps the busy flag up for five seconds after the last busy read", () => {
    const hold = new HeavyLoadHold();
    expect(hold.add(0, false)).toBe(false);
    expect(hold.add(1_000, true)).toBe(true);
    expect(hold.add(2_000, false)).toBe(true);
    expect(hold.add(5_999, false)).toBe(true);
    expect(hold.add(6_000, false)).toBe(false);
  });
});

describe("MicGapWindow", () => {
  it("counts the gaps of the last five seconds once two have passed", () => {
    const w = new MicGapWindow();
    expect(w.add(0, 10)).toBeNull();
    expect(w.add(1_000, 12)).toBeNull();
    expect(w.add(2_000, 15)).toBe(5);
    expect(w.add(8_000, 15)).toBeNull();
    expect(w.add(10_000, 20)).toBe(5);
  });

  it("restarts when the counter goes back", () => {
    const w = new MicGapWindow();
    w.add(0, 50);
    expect(w.add(3_000, 2)).toBeNull();
    expect(w.add(5_000, 4)).toBe(2);
  });
});

describe("formatting", () => {
  it("formats the last packet, sample rate and call duration", () => {
    expect(sinceLastPacket(null)).toBeNull();
    expect(sinceLastPacket(320, "en")).toEqual({ value: "320", seconds: false });
    expect(sinceLastPacket(4_200, "de")).toEqual({ value: "4,2", seconds: true });
    expect(kilohertz(8000)).toBe("8");
    expect(kilohertz(48_000)).toBe("48");
    expect(kilohertz(44_100, "en")).toBe("44.1");
    expect(duration(75)).toBe("01:15");
    expect(duration(3_725)).toBe("1:02:05");
    expect(duration(null)).toBe("00:00");
  });
});

describe("snapshotText", () => {
  it("has every figure, the warnings and the app, in English", () => {
    const text = snapshotText(
      health({ heavyLoad: true, rttMs: 84.2, remoteLossPercent: 1.17, remoteJitterMs: 3, cpuPercent: 37.5, lateSends: 12 }),
      { recentMicGaps: 2, busy: true, takenAt: "2026-12-11T20:00:00.000Z", appVersion: "0.8.6", os: "macos aarch64" },
    );
    expect(text).toContain("App: Aria 0.8.6 (macos aarch64)");
    expect(text).toContain("Quality: Good; MOS 4.40 (estimated)");
    expect(text).toContain("Round trip: 84.2 ms");
    expect(text).toContain("Packet loss out: 1.17% (reported by the far end; its jitter 3.0 ms)");
    expect(text).toContain("Computer load: busy; late sends 12; app CPU 37.5% of one core (web view not included)");
    expect(text).toContain("Mic gaps: 0 skipped frames of 3000 sent; last 5 s: 2");
    expect(text).toMatch(/Warnings: heavy_load$/);
  });

  it("says what was not measured", () => {
    const text = snapshotText(health({ cpuPercent: null, sentPerSecond: null }), {
      recentMicGaps: null,
      busy: false,
      takenAt: "t",
      appVersion: "v",
      os: "o",
    });
    expect(text).toContain("Round trip: not measured (no RTCP report from the far end)");
    expect(text).toContain("app CPU not measured");
    expect(text).toContain("Packets per second: sent measuring");
    expect(text).toContain("Warnings: none");
  });
});
