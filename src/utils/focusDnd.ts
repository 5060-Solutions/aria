import type { Mailbox } from "./voicemail";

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

/** Where the sync keeps its ownership record for one account. */
export function ownershipKey(prefix: string, mailbox: Mailbox): string {
  return `${prefix}:${mailbox.accountId}|${mailbox.extension}|${mailbox.domain}`;
}

/** Where the record lives between syncs (localStorage in the app). */
export interface DndOwnership {
  load(key: string): DndSyncState;
  save(key: string, state: DndSyncState): void;
}

/** What one sync reads and writes. The PBX read returns `null` when it fails. */
export interface DndSyncDeps {
  ownership: DndOwnership;
  readFocus(): Promise<FocusState>;
  readPbxDnd(mailbox: Mailbox): Promise<boolean | null>;
  writePbxDnd(mailbox: Mailbox, value: boolean): Promise<void>;
}

/** The key prefix the app stores ownership under, per account. */
export const OWNERSHIP_PREFIX = "aria_focus_dnd_owned";

/**
 * One sync pass for one account. The record is saved right after the PBX
 * accepts a change, and nothing here depends on the caller still being
 * mounted, so a teardown mid-write cannot lose the ownership. A failed write
 * saves nothing and throws, so the next pass retries from the old record.
 */
export async function syncDnd(args: {
  mailbox: Mailbox;
  enabled: boolean;
  deps: DndSyncDeps;
}): Promise<void> {
  const { mailbox, enabled, deps } = args;
  const key = ownershipKey(OWNERSHIP_PREFIX, mailbox);
  const prev = deps.ownership.load(key);
  const focus = enabled ? await deps.readFocus() : "unknown";
  // Only read the PBX flag when it can matter.
  const pbxDnd = enabled && focus !== "unknown" ? await deps.readPbxDnd(mailbox) : null;
  const step = nextDndStep(prev, { enabled, focus, pbxDnd });
  if (step.command) await deps.writePbxDnd(mailbox, step.command.value);
  deps.ownership.save(key, step.state);
}

/**
 * Runs tasks one after another. Syncs from successive effect runs (or the
 * interval) never overlap, so a second sync cannot read the record before the
 * first one has written it. A failed task does not stop the queue.
 */
export function createSerialRunner(): (task: () => Promise<void>) => Promise<void> {
  let queue: Promise<void> = Promise.resolve();
  return (task) => {
    const next = queue.then(task, task);
    queue = next.catch(() => undefined);
    return next;
  };
}
