import { describe, expect, it } from "vitest";
import {
  DEFAULT_RECORDING_TONE,
  DEFAULT_REPEAT_SECS,
  normalizeRepeatSecs,
  toneFieldsToSave,
  toneFormFrom,
  withRepeat,
  withRepeatSecs,
} from "./recordingTone";

describe("recording tone settings", () => {
  it("is off by default, for new and older accounts", () => {
    expect(DEFAULT_RECORDING_TONE).toEqual({ recordingTone: false, recordingToneRepeatSecs: 0 });
    expect(toneFormFrom(undefined)).toEqual(DEFAULT_RECORDING_TONE);
    expect(toneFormFrom({})).toEqual(DEFAULT_RECORDING_TONE);
  });

  it("reads a saved account", () => {
    expect(toneFormFrom({ recordingTone: true, recordingToneRepeatSecs: 60 })).toEqual({
      recordingTone: true,
      recordingToneRepeatSecs: 60,
    });
  });

  it("treats an interval that is not offered as once", () => {
    expect(normalizeRepeatSecs(15)).toBe(15);
    expect(normalizeRepeatSecs(45)).toBe(0);
    expect(normalizeRepeatSecs(undefined)).toBe(0);
    expect(toneFormFrom({ recordingTone: true, recordingToneRepeatSecs: 7 }).recordingToneRepeatSecs).toBe(0);
  });

  it("turning repeat on picks a default, off clears it", () => {
    const on = withRepeat({ recordingTone: true, recordingToneRepeatSecs: 0 }, true);
    expect(on.recordingToneRepeatSecs).toBe(DEFAULT_REPEAT_SECS);
    expect(withRepeat(on, false).recordingToneRepeatSecs).toBe(0);
  });

  it("only accepts offered intervals", () => {
    const form = { recordingTone: true, recordingToneRepeatSecs: 30 };
    expect(withRepeatSecs(form, 15).recordingToneRepeatSecs).toBe(15);
    expect(withRepeatSecs(form, 20)).toBe(form);
  });

  it("saves no repeat for a tone that is off", () => {
    expect(toneFieldsToSave({ recordingTone: false, recordingToneRepeatSecs: 30 })).toEqual({
      recordingTone: false,
      recordingToneRepeatSecs: 0,
    });
    expect(toneFieldsToSave({ recordingTone: true, recordingToneRepeatSecs: 30 }).recordingToneRepeatSecs).toBe(30);
  });
});
