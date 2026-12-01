import type { SipAccount } from "../types/sip";

/** The repeat intervals the backend plays, in seconds. */
export const REPEAT_CHOICES = [15, 30, 60] as const;
export type RepeatChoice = (typeof REPEAT_CHOICES)[number];

/** What turning "Repeat the tone" on picks until the user chooses. */
export const DEFAULT_REPEAT_SECS: RepeatChoice = 30;

export interface RecordingToneForm {
  recordingTone: boolean;
  /** 0 means the tone plays once. */
  recordingToneRepeatSecs: number;
}

export const DEFAULT_RECORDING_TONE: RecordingToneForm = {
  recordingTone: false,
  recordingToneRepeatSecs: 0,
};

/** Anything that is not an offered interval is "once" (0). */
export function normalizeRepeatSecs(value: unknown): number {
  return REPEAT_CHOICES.some((c) => c === value) ? (value as number) : 0;
}

/** The form's tone fields for an account; accounts saved before it existed are off. */
export function toneFormFrom(
  account: Pick<SipAccount, "recordingTone" | "recordingToneRepeatSecs"> | null | undefined,
): RecordingToneForm {
  return {
    recordingTone: account?.recordingTone ?? false,
    recordingToneRepeatSecs: normalizeRepeatSecs(account?.recordingToneRepeatSecs),
  };
}

/** The "Repeat the tone" switch changed. */
export function withRepeat(form: RecordingToneForm, on: boolean): RecordingToneForm {
  return { ...form, recordingToneRepeatSecs: on ? DEFAULT_REPEAT_SECS : 0 };
}

/** An interval was picked; only the offered ones are accepted. */
export function withRepeatSecs(form: RecordingToneForm, secs: number): RecordingToneForm {
  const next = normalizeRepeatSecs(secs);
  return next === 0 ? form : { ...form, recordingToneRepeatSecs: next };
}

/** The fields saved on the account: no repeat is kept for a tone that is off. */
export function toneFieldsToSave(form: RecordingToneForm): RecordingToneForm {
  return {
    recordingTone: form.recordingTone,
    recordingToneRepeatSecs: form.recordingTone ? normalizeRepeatSecs(form.recordingToneRepeatSecs) : 0,
  };
}
