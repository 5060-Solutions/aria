/**
 * Mirrors the operating system's Focus / Do Not Disturb onto the account's
 * Do Not Disturb, and puts the account back the way it was when Focus ends.
 *
 * The policy is a pure step function so the rules are tested without a
 * backend or a PBX. The caller reads the OS state (`os_focus_state`) and the
 * PBX flag (`pbx_me` `/extensions/{id}/features`), calls `nextDndStep`, and
 * performs the command it returns.
 *
 * Rules:
 * - Only a change this sync made is undone. If the user already had Do Not
 *   Disturb on when Focus started, Focus does not own it and nothing changes.
 * - `unknown` from the OS (no platform signal) changes nothing. A platform
 *   that cannot tell must not flip the account.
 * - Turning the setting off while the sync owns the flag restores it.
 */

export type FocusState = "on" | "off" | "unknown";

export interface DndSyncState {
  /** True while this sync has set Do Not Disturb and has not restored it. */
  owned: boolean;
  /** The PBX value to restore when the sync lets go of the flag. */
  restoreTo: boolean;
}

export const NOT_OWNED: DndSyncState = { owned: false, restoreTo: false };

export interface DndStepInput {
  enabled: boolean;
  focus: FocusState;
  /** The account's current Do Not Disturb, or `null` if it could not be read. */
  pbxDnd: boolean | null;
}

export type DndCommand = { kind: "set"; value: boolean } | null;

export interface DndStep {
  state: DndSyncState;
  command: DndCommand;
}

export function nextDndStep(prev: DndSyncState, input: DndStepInput): DndStep {
  if (!input.enabled) {
    // Switched off while owning the flag: give it back.
    if (prev.owned) {
      return { state: NOT_OWNED, command: { kind: "set", value: prev.restoreTo } };
    }
    return { state: prev, command: null };
  }

  if (input.focus === "unknown" || input.pbxDnd === null) {
    return { state: prev, command: null };
  }

  if (input.focus === "on") {
    if (prev.owned || input.pbxDnd) {
      return { state: prev, command: null };
    }
    return {
      state: { owned: true, restoreTo: input.pbxDnd },
      command: { kind: "set", value: true },
    };
  }

  // Focus is off.
  if (prev.owned) {
    return { state: NOT_OWNED, command: { kind: "set", value: prev.restoreTo } };
  }
  return { state: prev, command: null };
}
