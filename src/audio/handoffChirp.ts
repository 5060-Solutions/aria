/**
 * The handover chirp: two short rising tones played on this computer only
 * when a call moves (to here, or away from here), the same cue as the mobile
 * apps'. It goes to the local speaker through Web Audio, never into the call:
 * rtp-engine's `play_tone` mixes into the outgoing RTP, so the far party
 * would hear it.
 */

/** One tone of the chirp: its pitch, and when it starts and stops, in seconds from the start. */
export interface ChirpTone {
  freq: number;
  start: number;
  duration: number;
}

/** 660 Hz for 120 ms, then 990 Hz for 140 ms from 160 ms: about 300 ms in all. */
export const HANDOFF_CHIRP: readonly ChirpTone[] = [
  { freq: 660, start: 0, duration: 0.12 },
  { freq: 990, start: 0.16, duration: 0.14 },
];

/** -20 dBFS. */
export const CHIRP_GAIN = 10 ** (-20 / 20);
/** Each tone fades in and out over this long, so it does not click. */
export const CHIRP_FADE_S = 0.01;

/** One tone, placed on an audio clock: its gain rises from `at`, holds, and falls to zero at `end`. */
export interface ScheduledTone {
  freq: number;
  at: number;
  /** The gain reaches `CHIRP_GAIN` here... */
  fullAt: number;
  /** ...holds until here... */
  fadeAt: number;
  /** ...and is zero here, when the oscillator stops. */
  end: number;
  gain: number;
}

/** The chirp's tones on a clock that reads `t0` now. Pure, for the tests. */
export function chirpSchedule(t0: number): ScheduledTone[] {
  return HANDOFF_CHIRP.map(({ freq, start, duration }) => {
    const at = t0 + start;
    const end = at + duration;
    return { freq, at, fullAt: at + CHIRP_FADE_S, fadeAt: end - CHIRP_FADE_S, end, gain: CHIRP_GAIN };
  });
}

/** How long the chirp lasts, in seconds. */
export function chirpLength(): number {
  return Math.max(...HANDOFF_CHIRP.map((t) => t.start + t.duration));
}

/**
 * Play the chirp once. A context of its own, closed when the chirp is over,
 * so nothing is left open between calls. Never throws: a computer with no
 * audio output simply does not hear it.
 */
export function playHandoffChirp(): void {
  let ctx: AudioContext;
  try {
    ctx = new AudioContext();
  } catch {
    return;
  }
  try {
    for (const tone of chirpSchedule(ctx.currentTime)) {
      const gain = ctx.createGain();
      gain.connect(ctx.destination);
      gain.gain.setValueAtTime(0, tone.at);
      gain.gain.linearRampToValueAtTime(tone.gain, tone.fullAt);
      gain.gain.setValueAtTime(tone.gain, tone.fadeAt);
      gain.gain.linearRampToValueAtTime(0, tone.end);
      const osc = ctx.createOscillator();
      osc.type = "sine";
      osc.frequency.setValueAtTime(tone.freq, tone.at);
      osc.connect(gain);
      osc.start(tone.at);
      osc.stop(tone.end);
    }
  } catch {
    // Nothing to do: the cue is a courtesy.
  }
  setTimeout(() => void ctx.close().catch(() => {}), Math.ceil(chirpLength() * 1000) + 200);
}
