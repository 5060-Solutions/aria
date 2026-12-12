import { afterEach, describe, expect, it, vi } from "vitest";
import { CHIRP_FADE_S, CHIRP_GAIN, chirpLength, chirpSchedule, playHandoffChirp } from "./handoffChirp";

describe("chirpSchedule", () => {
  it("is 660 Hz for 120 ms, then 990 Hz for 140 ms from 160 ms, at -20 dBFS", () => {
    const [a, b] = chirpSchedule(10);
    expect(a.freq).toBe(660);
    expect(a.at).toBeCloseTo(10);
    expect(a.end).toBeCloseTo(10.12);
    expect(b.freq).toBe(990);
    expect(b.at).toBeCloseTo(10.16);
    expect(b.end).toBeCloseTo(10.3);
    expect(CHIRP_GAIN).toBeCloseTo(0.1);
    expect(20 * Math.log10(a.gain)).toBeCloseTo(-20);
    expect(chirpLength()).toBeCloseTo(0.3);
  });

  it("fades each tone in and out", () => {
    for (const t of chirpSchedule(0)) {
      expect(t.fullAt - t.at).toBeCloseTo(CHIRP_FADE_S);
      expect(t.end - t.fadeAt).toBeCloseTo(CHIRP_FADE_S);
      expect(t.fadeAt).toBeGreaterThan(t.fullAt);
    }
  });
});

describe("playHandoffChirp", () => {
  afterEach(() => {
    vi.unstubAllGlobals();
    vi.useRealTimers();
  });

  it("plays both tones on the local output and closes its context afterwards", () => {
    vi.useFakeTimers();
    const freqs: number[] = [];
    const close = vi.fn(async () => {});
    const param = () => ({ setValueAtTime: vi.fn(), linearRampToValueAtTime: vi.fn() });
    class FakeContext {
      currentTime = 5;
      destination = {};
      close = close;
      createGain() {
        return { gain: param(), connect: vi.fn() };
      }
      createOscillator() {
        const frequency = { setValueAtTime: (f: number) => freqs.push(f) };
        return { type: "", frequency, connect: vi.fn(), start: vi.fn(), stop: vi.fn() };
      }
    }
    vi.stubGlobal("AudioContext", FakeContext);
    playHandoffChirp();
    expect(freqs).toEqual([660, 990]);
    expect(close).not.toHaveBeenCalled();
    vi.advanceTimersByTime(1000);
    expect(close).toHaveBeenCalledOnce();
  });

  it("does nothing, and does not throw, with no audio output", () => {
    vi.stubGlobal(
      "AudioContext",
      vi.fn(function NoDevice() {
        throw new Error("no device");
      }),
    );
    expect(() => playHandoffChirp()).not.toThrow();
  });
});
