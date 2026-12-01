/** One caption line, as the backend sends it. */
export interface CaptionLine {
  id: number;
  /** "remote" is the other party; "local" is you, when "Caption my side too" is on. */
  speaker: "remote" | "local";
  text: string;
  startMs: number;
  endMs: number;
}

/** How many lines the call screen keeps. Older lines are dropped; nothing is stored. */
export const MAX_CAPTION_LINES = 40;

/**
 * Whether captions should be running for a call right now: the setting is on
 * and the call is connected and not on hold. A held call's audio is hold music
 * from the far end, which is not a conversation to caption, and stopping also
 * frees the recognizer.
 */
export function shouldCaption(
  enabled: boolean,
  call: { state: string; held: boolean } | null,
): boolean {
  return enabled && call !== null && call.state === "connected" && !call.held;
}

/** Add a line, ignoring one already present, keeping the newest MAX_CAPTION_LINES. */
export function appendCaptionLine(lines: CaptionLine[], next: CaptionLine): CaptionLine[] {
  if (lines.some((l) => l.id === next.id)) return lines;
  const all = [...lines, next];
  return all.length > MAX_CAPTION_LINES ? all.slice(all.length - MAX_CAPTION_LINES) : all;
}

/** Whether a speech-to-text model is installed, from the model list the Transcription settings use. */
export function hasSpeechModel(models: Array<{ kind: string; installed: boolean }>): boolean {
  return models.some((m) => m.kind === "stt" && m.installed);
}

/** The wanted calls whose captions stopped because no model was installed. */
export function callsToRetry(notice: Record<string, string>, wanted: string[]): string[] {
  return wanted.filter((id) => notice[id] === "model-missing");
}

/**
 * The locale key explaining why captions did not start, from the backend's
 * refusal code. `null` for a setting that is simply off: nothing to explain.
 */
export function captionNotice(code: string): string | null {
  switch (code) {
    case "disabled":
    case "canceled":
      return null;
    case "model-missing":
      return "captions.modelMissing";
    case "ai-unavailable":
      return "captions.notBuilt";
    default:
      return "captions.unavailable";
  }
}
