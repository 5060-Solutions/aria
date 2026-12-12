import { beforeAll, describe, expect, it, vi } from "vitest";
import { createElement, type ComponentType } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { health } from "../../utils/callHealth.fixture";
import type { CallHealthReading } from "../../hooks/useCallHealth";

type Reading = { reading: CallHealthReading | null };
let CallQualityIndicator: ComponentType<Reading>;
let CallStatsBody: ComponentType<Reading>;

beforeAll(async () => {
  // i18n reads the stored language and the browser's at import.
  vi.stubGlobal("localStorage", { getItem: () => "en", setItem: () => {} });
  vi.stubGlobal("navigator", { language: "en-US" });
  await import("../../i18n");
  ({ CallQualityIndicator, CallStatsBody } = await import("./CallQualityIndicator"));
});

const render = (C: ComponentType<Reading>, reading: CallHealthReading | null) =>
  renderToStaticMarkup(createElement(C, { reading }));

describe("CallQualityIndicator", () => {
  it("waits for the first reading", () => {
    const html = render(CallQualityIndicator, null);
    expect(html).toContain('data-quality="unknown"');
    expect(html).toContain("Call quality");
    expect(render(CallStatsBody, null)).toContain("Waiting for audio stats");
  });

  it("shows the rating, with no warning mark on a clean call", () => {
    const html = render(CallQualityIndicator, { health: health(), busy: false, recentMicGaps: 0 });
    expect(html).toContain('data-quality="good"');
    expect(html).toContain(">Good<");
    expect(html).not.toContain("data-warning");
  });

  it("marks a busy computer and says so in its label", () => {
    const html = render(CallQualityIndicator, { health: health(), busy: true, recentMicGaps: 0 });
    expect(html).toContain('data-warning="true"');
    expect(html).toContain("Your computer is busy: audio may break up");
  });
});

describe("CallStatsBody", () => {
  it("lists every row in the phones' order", () => {
    const html = render(CallStatsBody, { health: health({ rttMs: 42 }), busy: false, recentMicGaps: 0 });
    const rows = [...html.matchAll(/data-row="([a-zA-Z]+)"/g)].map((m) => m[1]);
    expect(rows).toEqual([
      "quality",
      "codec",
      "encrypted",
      "lossIn",
      "lossOut",
      "jitter",
      "packetRate",
      "lastPacket",
      "micGaps",
      "deviceLoad",
      "roundTrip",
      "mediaServer",
      "duration",
    ]);
    expect(html).toContain("Good (MOS 4.4)");
    expect(html).toContain("PCMU, 8 kHz");
    expect(html).toContain("42.0 ms");
    expect(html).toContain("Normal, 0 late sends, app CPU 4%");
    expect(html).not.toContain("data-hint");
  });

  it("shows the busy hint and an amber load row", () => {
    const html = render(CallStatsBody, {
      health: health({ heavyLoad: true, lateSends: 140, cpuPercent: 96 }),
      busy: true,
      recentMicGaps: 0,
    });
    expect(html).toContain('data-hint="heavyLoad"');
    expect(html).toContain("Your computer is busy: audio may break up");
    expect(html).toContain("Busy, 140 late sends, app CPU 96%");
    expect(html).toMatch(/data-row="deviceLoad" data-warn="true"/);
  });

  it("says what is not measured without RTCP reports", () => {
    const html = render(CallStatsBody, { health: health(), busy: false, recentMicGaps: null });
    expect(html.match(/Not measured/g)?.length).toBe(2);
  });
});
