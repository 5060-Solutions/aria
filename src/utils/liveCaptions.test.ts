import { describe, expect, it } from "vitest";
import {
  MAX_CAPTION_LINES,
  appendCaptionLine,
  captionNotice,
  shouldCaption,
  type CaptionLine,
} from "./liveCaptions";

const line = (id: number, text = `line ${id}`): CaptionLine => ({
  id,
  speaker: "remote",
  text,
  startMs: id * 1000,
  endMs: id * 1000 + 900,
});

describe("shouldCaption", () => {
  const connected = { state: "connected", held: false };

  it("is off unless the setting is on", () => {
    expect(shouldCaption(false, connected)).toBe(false);
    expect(shouldCaption(true, connected)).toBe(true);
  });

  it("only runs on a connected call", () => {
    for (const state of ["dialing", "ringing", "incoming", "ended"]) {
      expect(shouldCaption(true, { state, held: false })).toBe(false);
    }
    expect(shouldCaption(true, null)).toBe(false);
  });

  it("stops while the call is on hold, so hold music is not captioned", () => {
    expect(shouldCaption(true, { state: "connected", held: true })).toBe(false);
    expect(shouldCaption(true, { state: "held", held: true })).toBe(false);
  });
});

describe("appendCaptionLine", () => {
  it("appends in order", () => {
    expect(appendCaptionLine([line(1)], line(2)).map((l) => l.id)).toEqual([1, 2]);
  });

  it("ignores a line it already has", () => {
    const once = appendCaptionLine([], line(1));
    expect(appendCaptionLine(once, line(1))).toBe(once);
  });

  it("keeps only the most recent lines", () => {
    let lines: CaptionLine[] = [];
    for (let i = 0; i < MAX_CAPTION_LINES + 5; i++) lines = appendCaptionLine(lines, line(i));
    expect(lines).toHaveLength(MAX_CAPTION_LINES);
    expect(lines[0].id).toBe(5);
    expect(lines[lines.length - 1].id).toBe(MAX_CAPTION_LINES + 4);
  });
});

describe("captionNotice", () => {
  it("names the problem the person can fix", () => {
    expect(captionNotice("model-missing")).toBe("captions.modelMissing");
    expect(captionNotice("ai-unavailable")).toBe("captions.notBuilt");
  });

  it("says nothing for a setting that is simply off", () => {
    expect(captionNotice("disabled")).toBeNull();
  });

  it("falls back to a generic message for anything else", () => {
    expect(captionNotice("no-media")).toBe("captions.unavailable");
    expect(captionNotice("engine: boom")).toBe("captions.unavailable");
  });
});
