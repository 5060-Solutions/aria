import { useEffect, useRef } from "react";
import { stopCamera, useVideoStore, videoEligible } from "../video/camera";
import { directIdentity, directTarget } from "../utils/directSip";
import { dialTargetError } from "../utils/dialTarget";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useAppStore, getAccountWithPassword } from "../stores/appStore";
import type {
  ActiveCall,
  CallFailure,
  CallState,
  SipAccount,
  RegistrationState,
  PresenceState,
} from "../types/sip";
import { useRingtone } from "./useRingtone";
import { useRingback } from "./useRingback";
import { shouldPlayRingback } from "../utils/ringback";
import { receivingLineLabel } from "../utils/callerDisplay";
import { shownCallerTrust } from "../utils/callerTrust";
import { filedInHistory, originateCallFields, originateOf, ringInstead, shownState } from "../utils/originateCall";
import { log } from "../utils/log";
import { playRecordingAudio } from "../utils/recordingPlayer";
import type { ConnectionReport } from "../types/connection";
import { isAuthFailure } from "../utils/authFailure";
import i18n from "i18next";
import { errorText, notifyError, useToastStore } from "../stores/toastStore";
import { movedAway, pulledRemoteUri, startedAtMs } from "../utils/callMove";
import { playHandoffChirp } from "../audio/handoffChirp";
import { blfDiff, blfExtensions, isNotRegistered } from "../utils/blf";
import { useVoicemailStore } from "../stores/voicemailStore";
import { MOVE_FAILURE_TAG, useCallMoveStore } from "../stores/callMoveStore";
import { repeatReturningMiss, returningCallNotice } from "../utils/returningCall";
import type { CountryCode } from "libphonenumber-js";
import { notifyText } from "../utils/messageNotification";
import { dismissStoppedRinging, notifyRingingCall } from "../utils/callNotification";
import { useDirectoryStore } from "../stores/directoryStore";
import { isReportableFailure } from "../utils/callFailure";

interface ConnectionPayload {
  accountId: string;
  report: ConnectionReport;
}

interface RegistrationPayload {
  accountId: string;
  state: RegistrationState;
  error: string | null;
}

interface PresenceEntry {
  extension: string;
  state: string;
  displayName: string | null;
}

interface PresencePayload {
  accountId: string;
  entries: PresenceEntry[];
}

interface CallPayload {
  accountId: string;
  callId: string;
  state: string;
  remoteUri: string;
  remoteName: string | null;
  direction: string;
  sipCallId?: string;
  /** Set on the "ended" event when the call produced a recording. */
  recordingPath?: string;
  /** Set on "connected": whether the media is encrypted, as negotiated. */
  srtpActive?: boolean;
  /** Set with srtpActive: whether the signalling (and so the SDES key) went over TLS. */
  signalingTls?: boolean;
  /** Set on 180/183 when early media stream is present. */
  hasEarlyMedia?: boolean;
  /** Set on an incoming call that is a call being moved here (`X-Aria-Move`). */
  moveId?: string;
  /** With moveId: this app asked for the move, so it is answered at once. */
  moveAutoAnswer?: boolean;
  /** On "ended": why the call ended, when the user should be told (`moved`: the PBX moved it to another device). */
  reason?: string;
  /** On "ended" for an outgoing call the far end refused: the final SIP status. */
  sipStatus?: number;
  /** With sipStatus: the response's reason phrase ("Address Incomplete"). */
  sipReason?: string;
  /** On "incoming": what the PBX said about the caller (passed, failed or none), and the attestation letter of a pass. */
  callerResult?: string;
  callerAttest?: string;
  /** On "incoming": the PBX is having this device place a call (`X-Aria-Originate`): its id and the number. */
  originateId?: string;
  originateTo?: string;
  /** On "incoming": the PBX is ringing a call back after a move failed (`X-Aria-Returning: move`). */
  returning?: boolean;
}

interface VoicemailPayload {
  accountId: string;
  hasMessages: boolean;
  newMessages: number;
  oldMessages: number;
}

interface TransferPayload {
  callId: string;
  status: number;
  message: string;
}

interface RecordingPayload {
  accountId: string;
  callId: string;
  recording: boolean;
  path?: string;
  /** The recording runs, but its consent tone could not play. */
  toneFailed?: boolean;
}

/**
 * Waits between retries when an account cannot be handed to the backend at
 * all — typically at login, before the network is up and DNS answers.
 */
const REGISTER_RETRY_DELAYS_MS = [2000, 4000, 6000, 10000, 15000];

const sleep = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

/**
 * Whether a registration error is the server rejecting the credentials. Those
 * are never retried automatically: every attempt is another failed login, and
 * PBXes commonly ban an address after a handful of them.
 */
export { isAuthFailure };

/**
 * One attempt to hand an account to the backend. Errors here are the backend
 * not even getting as far as a REGISTER (DNS, connect); a rejected login
 * arrives later, as a registration event.
 */
async function attemptRegister(account: SipAccount): Promise<boolean> {
  useAppStore.getState().setAccountRegistrationState(account.id, "registering");
  try {
    await sipRegister(await getAccountWithPassword(account));
    return true;
  } catch (e) {
    log.error(`[register] ${account.id} failed:`, e);
    useAppStore.getState().setAccountRegistrationState(account.id, "error", String(e));
    return false;
  }
}

/** Point the backend at the user's chosen account for outbound calls. */
async function applyActiveAccount() {
  const { activeAccountId } = useAppStore.getState();
  if (activeAccountId) await sipSetActiveAccount(activeAccountId).catch(() => {});
}

/**
 * One retry loop per account. Bumping the generation makes a sleeping loop
 * give up when it wakes, which is how "Retry now" keeps a forced attempt from
 * racing the scheduled one.
 */
const retryGenerations = new Map<string, number>();

/** Stop the retry loop for `accountId`, if one is waiting. */
export function cancelRetry(accountId: string): void {
  retryGenerations.set(accountId, (retryGenerations.get(accountId) ?? 0) + 1);
  useAppStore.getState().setRetryPlan(accountId, { kind: "none" });
}

/**
 * Why the loop will not try again, if it will not. Reads the store, because
 * the user may have edited, disabled or removed the account, or something
 * else may have registered it, while the loop waited.
 */
function retryBlocker(accountId: string): "auth" | "disabled" | "settled" | null {
  const { accounts, accountStates } = useAppStore.getState();
  const account = accounts.find((a) => a.id === accountId);
  const st = accountStates[accountId];
  if (!account) return "settled";
  if (!account.enabled) return "disabled";
  if (st?.registrationState !== "error") return "settled";
  if (isAuthFailure(st.registrationError)) return "auth";
  return null;
}

/**
 * Keep trying an account that failed, until it works or the delays run out.
 * The store's retry plan says what the loop is doing, so the connection
 * panel can show when the next attempt is, or why there is none.
 */
export async function retryRegister(accountId: string): Promise<void> {
  const generation = (retryGenerations.get(accountId) ?? 0) + 1;
  retryGenerations.set(accountId, generation);
  const { setRetryPlan } = useAppStore.getState();
  const current = () => retryGenerations.get(accountId) === generation;

  for (const delay of REGISTER_RETRY_DELAYS_MS) {
    const blocker = retryBlocker(accountId);
    if (blocker === "auth" || blocker === "disabled") {
      setRetryPlan(accountId, { kind: "stopped", reason: blocker });
      return;
    }
    if (blocker === "settled") {
      setRetryPlan(accountId, { kind: "none" });
      return;
    }
    setRetryPlan(accountId, { kind: "scheduled", at: Date.now() + delay });
    await sleep(delay);
    if (!current()) return;
    if (retryBlocker(accountId) !== null) continue;
    log.info(`[register] Retrying ${accountId}`);
    const account = useAppStore.getState().accounts.find((a) => a.id === accountId);
    if (account && (await attemptRegister(account))) {
      // The backend only learns which account is active once it knows the
      // account, so a late registration has to be told again.
      await applyActiveAccount();
      if (current()) setRetryPlan(accountId, { kind: "none" });
      return;
    }
  }
  if (current()) setRetryPlan(accountId, { kind: "stopped", reason: "gave_up" });
}

/**
 * The connection panel's "Retry now" / "Re-register": cancel any waiting
 * retry, ask the backend for a fresh attempt at once, and if that fails start
 * the retry loop again so one failed click does not switch retries off.
 */
export async function retryNow(accountId: string): Promise<void> {
  cancelRetry(accountId);
  const store = useAppStore.getState();
  const account = store.accounts.find((a) => a.id === accountId);
  if (!account) return;
  // A refresh of a live registration is invisible to the chip; only a failed
  // or unknown account is shown "registering" while the attempt runs.
  if (store.accountStates[accountId]?.registrationState !== "registered") {
    store.setAccountRegistrationState(accountId, "registering");
  }
  try {
    const result = await sipRegisterNow(await getAccountWithPassword(account));
    if (result === "already_registering") return;
  } catch (e) {
    log.error(`[register] Retry now for ${accountId} failed:`, e);
    useAppStore.getState().setAccountRegistrationState(accountId, "error", String(e));
    void retryRegister(accountId);
    return;
  }
  await applyActiveAccount();
}

/**
 * The connection panel's "Re-register": a real one. The account is signed
 * out and registered afresh from DNS (a refresh only while a call is up),
 * so the chip visibly goes through "Connecting…" and a stale binding is
 * replaced. A failure starts the retry loop like any other.
 */
export async function reregister(accountId: string): Promise<void> {
  cancelRetry(accountId);
  const store = useAppStore.getState();
  const account = store.accounts.find((a) => a.id === accountId);
  if (!account) return;
  store.setAccountRegistrationState(accountId, "registering");
  try {
    await sipReregister(await getAccountWithPassword(account));
  } catch (e) {
    log.error(`[register] Re-register for ${accountId} failed:`, e);
    useAppStore.getState().setAccountRegistrationState(accountId, "error", String(e));
    void retryRegister(accountId);
    return;
  }
  await applyActiveAccount();
}

/**
 * Put the chips right from what the backend actually has. Events can be
 * missed or overtaken while the window sits in the background (macOS
 * suspends the web view), and the chip used to stay on whatever it last
 * heard, "Connecting…" included, until the next event. Accounts the backend
 * does not know yet are left alone: an attempt may be resolving DNS.
 */
export async function syncRegistrationStates(): Promise<void> {
  const before = useAppStore.getState().accountStates;
  const states = await invoke<RegistrationPayload[]>("sip_registration_states");
  const store = useAppStore.getState();
  for (const { accountId, state, error } of states) {
    if (!store.accounts.some((a) => a.id === accountId)) continue;
    const current = store.accountStates[accountId];
    // An event (or an attempt the user started) landed while the backend
    // was answering: it is newer than this snapshot.
    if (current !== before[accountId]) continue;
    if (current?.registrationState === state && current.registrationError === (error ?? null)) continue;
    log.info("[register] Chip out of step with the backend; now", { accountId, state });
    store.setAccountRegistrationState(accountId, state, error ?? undefined);
  }
}

/**
 * The connection panel's "Unregister": sign the account out and leave it
 * out until the user registers it again (or the app restarts; the account
 * stays enabled). Nothing automatic brings it back: the retry loop is
 * cancelled and the network monitor only retries accounts in error.
 */
export async function unregisterNow(accountId: string): Promise<void> {
  cancelRetry(accountId);
  await sipUnregisterAccount(accountId);
  useAppStore.getState().setAccountRegistrationState(accountId, "unregistered");
}

/**
 * Register `accounts` (default: every enabled account).
 *
 * Accounts are handed over one at a time and the active account is set after
 * all of them, as the backend needs the account before it can be made active;
 * otherwise outbound calls fall back to whichever account it has first. With
 * `retry`, an account that fails keeps being retried in the background, which
 * is what lets Aria launched at login register once the network comes up.
 */
export async function registerAccounts(
  accounts: SipAccount[] = useAppStore.getState().accounts.filter((a) => a.enabled),
  { retry = false }: { retry?: boolean } = {},
) {
  if (accounts.length === 0) return;
  log.info("[register] Registering:", accounts.map((a) => ({
    id: a.id,
    username: a.username,
    transport: a.transport,
    port: a.port,
  })));

  for (const account of accounts) {
    if (!(await attemptRegister(account)) && retry) void retryRegister(account.id);
  }
  await applyActiveAccount();
}

/** Auto-registers ALL enabled accounts on app launch. */
export function useAutoRegister() {
  const setupComplete = useAppStore((s) => s.setupComplete);
  const hasRegistered = useRef(false);

  useEffect(() => {
    // Guard against React StrictMode double-execution
    if (hasRegistered.current) return;
    if (!setupComplete) return;

    hasRegistered.current = true;
    void registerAccounts(undefined, { retry: true });
  }, [setupComplete]);
}

/** How long an ended call stays on screen before it is removed. */
const ENDED_DISPLAY_MS = 1200;
/** How long a call the phone system refused stays on screen, so the reason can be read. */
export const FAILED_DISPLAY_MS = 6000;
/** How long "Moved to" waits for the `call_moved` event that names the device, when the BYE came first. */
export const MOVED_LABEL_WAIT_MS = 400;


/** The BYE's reason for a call moved or pulled here whose audio never connected here. */
export const NO_MEDIA_REASON = "no_media";

/** The CANCEL's reason when another device or person answered the call (RFC 3326 `cause=200`). */
export const ANSWERED_ELSEWHERE_REASON = "answered_elsewhere";
/** The CANCEL's reason when one 30 s round of a returning call timed out (`cause=480`). */
export const ROUND_ENDED_REASON = "round_ended";

/** "The call stayed on <device>: audio didn't connect here", for a `no_media` end. */
export function stayedText(device?: string): string {
  return device ? i18n.t("callMove.stayedOn", { device }) : i18n.t("callMove.stayedElsewhere");
}

/**
 * Take a call out of service: file it in history, show it as ended briefly,
 * then remove it.
 *
 * The single place a call ends in the UI, whichever side hung up. Hangup used
 * to be handled here and again by each hangup button, so a local hangup filed
 * two history rows, and a button's delayed cleanup could wipe out a call
 * placed in the meantime. Calling this twice for one call is harmless.
 */
export function finishCall(
  callId: string,
  details: {
    remoteUri?: string;
    remoteName?: string;
    recordingPath?: string;
    sipCallId?: string;
    /** Why the backend ended the call, when the user should be told. */
    reason?: string;
    /** The final SIP response that refused an outgoing call. */
    failure?: CallFailure;
  } = {},
) {
  const store = useAppStore.getState();
  const call = store.activeCalls.find((c) => c.id === callId);
  if (!call || call.state === "ended") return;

  stopCamera(callId);
  const endTime = Date.now();
  // The leg the PBX had this device answer to place a call is plumbing: the
  // call it referred this device to is the one that is filed.
  // A call moved or pulled here whose audio never connected (`X-Aria-Ended:
  // no_media`) stayed on the device it came from: it is that device's call,
  // not this one's, so it is not filed here.
  const stayed = details.reason === NO_MEDIA_REASON;
  // Only an outgoing call that never connected was refused; the call screen
  // and the history row say why.
  const failure =
    details.failure && call.direction === "outbound" && !call.connectTime && !call.directSip
      ? details.failure
      : undefined;
  // Rang here, then the PBX sent CANCEL because another device or person
  // answered: filed, but not as missed.
  const unanswered = call.direction === "inbound" && !call.connectTime;
  const answeredElsewhere = unanswered && details.reason === ANSWERED_ELSEWHERE_REASON;
  // A returning call rings in rounds; one missed row stands for them all.
  const repeatRound =
    unanswered &&
    call.returning === true &&
    !answeredElsewhere &&
    repeatReturningMiss(store.callHistory, call, endTime);
  if (!stayed && !repeatRound && filedInHistory(call)) store.addCallHistory({
    id: call.id,
    accountId: call.accountId,
    ...(call.directSip ? { directSip: true } : {}),
    // A pulled call is a call to `*11` as far as the backend knows.
    remoteUri: call.pulled || call.directSip ? call.remoteUri : details.remoteUri || call.remoteUri,
    remoteName: call.pulled || call.directSip ? call.remoteName : (details.remoteName ?? call.remoteName),
    callerTrust: call.callerTrust,
    direction: call.direction,
    startTime: call.startTime ?? endTime,
    duration: call.connectTime ? Math.floor((endTime - call.connectTime) / 1000) : 0,
    // Only an inbound call that never connected was missed. An outbound call
    // that failed or was cancelled while ringing is not, and used to be filed
    // with the red "missed" marker all the same.
    missed: unanswered && !answeredElsewhere,
    ...(answeredElsewhere ? { answeredElsewhere: true } : {}),
    ...(call.returning === true ? { returning: true } : {}),
    // The backend attaches the path on every ended event, however the call
    // ended, because it is the one that finishes the recording.
    recordingPath: details.recordingPath ?? call.recordingPath,
    sipCallId: details.sipCallId ?? call.sipCallId,
    ...(failure ? { failure } : {}),
  });
  // The PBX BYEs this leg after swapping the call to another device; if it
  // said so, the call did not end, it moved.
  // The BYE says so itself (`X-Aria-Ended: moved`), and the `call_moved`
  // event, before or after it, names the device.
  const sipCallId = details.sipCallId ?? call.sipCallId ?? null;
  const away = movedAway(useCallMoveStore.getState().movedTo, endTime, sipCallId);
  const movedTo =
    away !== null || details.reason === "moved" ? away || i18n.t("callMove.anotherDevice") : undefined;
  store.updateCall(callId, {
    state: "ended",
    endTime,
    recording: false,
    ...(movedTo ? { movedTo } : {}),
    ...(failure ? { failure } : {}),
  });
  // The backend sends a code for the reasons it ends a call itself.
  if (details.reason === "encryption-required") {
    useToastStore.getState().show(i18n.t("call.endedEncryptionRequired"), "warning");
  } else if (details.reason === "unsupported-audio") {
    useToastStore.getState().show(i18n.t("call.endedUnsupportedAudio"), "warning");
  }
  if (stayed) {
    // Said instead of "Call ended": the call goes on on the other device.
    useToastStore.getState().show(stayedText(call.moveFrom), "warning");
  }
  if (movedTo) {
    useCallMoveStore.getState().clearMovedTo();
    playHandoffChirp();
    // The call screen is gone once a call ends, so this is where "Moved to"
    // is said instead of "Call ended".
    const say = (device: string) => useToastStore.getState().show(i18n.t("callMove.movedTo", { device }), "info");
    if (away) {
      say(away);
    } else {
      // Only the BYE said so: the `call_moved` naming the device comes over
      // the WebSocket and is often a moment behind. It is told once, with
      // the device's name if that arrives in time.
      useCallMoveStore.getState().noteMovedSaid(sipCallId);
      setTimeout(() => {
        const label = useCallMoveStore.getState().movedLabel;
        if (label) useAppStore.getState().updateCall(callId, { movedTo: label });
        say(label || movedTo);
      }, MOVED_LABEL_WAIT_MS);
    }
  }
  // Answered elsewhere, or a round of a returning call that rings again: the
  // ringing card just goes, with no "Call ended".
  const quiet =
    unanswered &&
    (answeredElsewhere || (details.reason === ROUND_ENDED_REASON && call.returning === true));
  if (quiet) {
    store.removeCall(callId);
    return;
  }
  setTimeout(() => useAppStore.getState().removeCall(callId), failure ? FAILED_DISPLAY_MS : ENDED_DISPLAY_MS);
}

/** Whether any call is still in progress. */
function hasLiveCall(): boolean {
  return useAppStore.getState().activeCalls.some((c) => c.state !== "ended");
}

/**
 * The desktop notification for an incoming call the PBX is bringing back
 * after a failed move: one per INVITE, so each emergency re-ring is shown
 * too. Nothing for any other call. A call that rings here is the
 * notification's own and takes it away once it stops ringing (see
 * `watchRingingNotifications`); one declined at once because another call is
 * live never rings, so its notice stays as the word that the call came back.
 */
export function notifyIfReturning(p: CallPayload, ringsHere = true): void {
  if (p.returning !== true) return;
  const store = useAppStore.getState();
  const notice = returningCallNotice(
    p,
    store.contacts,
    store.defaultCountry as CountryCode,
    (k) => i18n.t(k),
    useDirectoryStore.getState().byAccount[p.accountId]?.people ?? [],
    store.accounts.find((account) => account.id === p.accountId)?.domain,
  );
  if (!notice) return;
  const receiving = receivingLineLabel(store.accounts, p.accountId, i18n.t("provision.line"));
  const title = receiving ? notice.title + " · " + receiving : notice.title;
  if (ringsHere) notifyRingingCall(p.callId, title, notice.body);
  else void notifyText(title, notice.body);
}

/**
 * Takes a ringing call's notification away once the call stops ringing:
 * answered here or elsewhere, hung up, missed, declined, or moved all leave
 * it no longer incoming, or gone. Returns the unsubscribe.
 */
export function watchRingingNotifications(): () => void {
  return useAppStore.subscribe((s, prev) => {
    if (s.activeCalls !== prev.activeCalls) dismissStoppedRinging(s.activeCalls);
  });
}

/**
 * An incoming call while another is live. An ordinary one is declined (486)
 * and filed as missed; a call the PBX has this device place (originate) is
 * declined too, but it is plumbing for a call the person asked for from
 * another device, not a missed call, so it is not filed: they are told why it
 * did not happen instead. Returns whether the call was declined.
 */
export function declineIfBusy(p: CallPayload): boolean {
  // A "Move here" pull in flight is a call too, though not on screen yet;
  // only the move INVITE its own fallback asked for gets through, and a call
  // the PBX brings back because a move failed (it may be the one pulled).
  const pulling = useCallMoveStore.getState().pulling !== null && !p.moveAutoAnswer && p.returning !== true;
  if (!hasLiveCall() && !pulling) return false;
  log.info("[useSipEvents] Second incoming call while busy; declining", p.callId);
  // Declined, but the person is still told their call came back.
  notifyIfReturning(p, false);
  const store = useAppStore.getState();
  const now = Date.now();
  // On another call: one that is up, being placed, or being pulled here. A
  // call that only rings in (two callers at once) is not one the person is on.
  const onAnotherCall =
    pulling || store.activeCalls.some((c) => c.state !== "ended" && c.state !== "incoming");
  if (originateOf(p)) {
    notifyError(i18n.t("callFromDevice.busyHere"));
  } else if (p.returning === true && repeatReturningMiss(store.callHistory, p, now)) {
    // Another round of a returning call already filed as missed.
  } else {
    store.addCallHistory({
      id: p.callId,
      accountId: p.accountId,
      remoteUri: p.remoteUri,
      remoteName: p.remoteName ?? undefined,
      direction: "inbound",
      startTime: now,
      duration: 0,
      missed: true,
      // Refused here with 486, so the PBX can no longer say whether another
      // device answered it: labeled for what is known.
      ...(onAnotherCall ? { missedWhileBusy: true } : {}),
      sipCallId: p.sipCallId,
      ...(p.returning === true ? { returning: true } : {}),
    });
  }
  void sipHangup(p.callId).catch(() => {});
  return true;
}

/**
 * Answer the leg the PBX had this device place. Its microphone is muted
 * before it is answered and stays muted (see `sipMute`): the leg is only the
 * way to the PBX, the call the person asked for is the REFERred one, and
 * nothing from the room may go out on this one. If it cannot be answered it
 * is unmuted again, so it rings as an ordinary call.
 */
export async function answerOriginateLeg(callId: string): Promise<void> {
  await invoke("sip_mute", { callId, mute: true });
  try {
    await sipAnswer(callId);
  } catch (e) {
    await invoke("sip_mute", { callId, mute: false }).catch(() => {});
    throw e;
  }
}

/**
 * What an incoming call's `X-Aria-Move` means here. The backend decided
 * whether this app asked for the move (it holds the pending ids and their
 * 30 s expiry); the store supplies the original call's start, so the timer
 * continues rather than restarting.
 */
export function incomingMove(p: CallPayload): { moveId?: string; auto: boolean; startTime?: number; from?: string } {
  if (!p.moveId) return { auto: false };
  const moves = useCallMoveStore.getState();
  if (p.moveAutoAnswer) {
    const pending = moves.pendingFor(p.moveId);
    moves.settle({ kind: "answered", moveId: p.moveId });
    return { moveId: p.moveId, auto: true, startTime: pending?.startedAt ?? undefined };
  }
  const remote = p.remoteUri;
  const elsewhere = moves.calls.find((c) => remote.includes(c.remote.number) && c.remote.number !== "");
  return { moveId: p.moveId, auto: false, from: elsewhere?.device.label };
}

/**
 * An event for the call a "Move here" pull placed (to `*11`). Its dialing is
 * not shown: the banner says "Moving call..." until the PBX answers. Once it
 * does, the call appears as the call it is, with the original party and the
 * original start. A refusal is the store's to act on (fall back, retry, or
 * explain). Returns whether the event was the pull's.
 */
export function pullCallEvent(p: CallPayload): boolean {
  const moves = useCallMoveStore.getState();
  const pulled = moves.pullFor(p.callId);
  if (!pulled) return false;
  if (p.state === "connected") {
    const store = useAppStore.getState();
    const started = startedAtMs(pulled) ?? Date.now();
    store.setActiveCall({
      id: p.callId,
      accountId: p.accountId,
      remoteUri: pulledRemoteUri(p.remoteUri, pulled.remote.number),
      remoteName: pulled.remote.name ?? undefined,
      state: "connected",
      direction: pulled.direction,
      startTime: started,
      connectTime: started,
      muted: false,
      held: false,
      recording: false,
      sipCallId: p.sipCallId,
      srtpActive: p.srtpActive,
      signalingTls: p.signalingTls,
      hasEarlyMedia: false,
      pulled: true,
      // Named if the PBX gives up on the pull because no audio arrived from here.
      ...(pulled.device.label ? { moveFrom: pulled.device.label } : {}),
    });
    store.setCurrentView("dialer");
  }
  moves.pullEvent(p.callId, p.state, p.sipStatus);
  return true;
}

/**
 * A new incoming call: declined when busy, else put on screen (answered at
 * once when it is a move this app asked for or a call it places for another
 * device).
 */
export function showIncomingCall(p: CallPayload): void {
  // Busy: one call at a time in the UI. Decline it so the backend sends
  // 486 and the caller stops ringing, and file the missed call — a
  // second incoming call used to be dropped silently, so the caller
  // rang into nothing and no history row was written.
  if (declineIfBusy(p)) return;
  const store = useAppStore.getState();
  const move = incomingMove(p);
  // The PBX has this device place a call for another of the user's
  // devices: answered at once, shown as outgoing.
  const originate = originateOf(p);
  store.setActiveCall({
    id: p.callId,
    accountId: p.accountId,
    remoteUri: p.remoteUri,
    remoteName: p.remoteName ?? undefined,
    state: "incoming",
    direction: "inbound",
    startTime: move.startTime ?? Date.now(),
    // The original call's start, taken as the connect time once this
    // leg connects; a move that never connects is still a missed call.
    moveStartTime: move.startTime,
    muted: false,
    held: false,
    recording: false,
    sipCallId: p.sipCallId,
    hasEarlyMedia: false,
    callerTrust: shownCallerTrust(
      p.callerResult,
      p.callerAttest,
      store.accounts.find((a) => a.id === p.accountId)?.showCallerVerification === true,
    ),
    attestation: p.callerAttest,
    moveId: move.moveId,
    moveAuto: move.auto,
    moveFrom: move.from,
    ...(p.returning === true ? { returning: true } : {}),
    ...(originate
      ? originateCallFields(originate, store.accounts.find((a) => a.id === p.accountId)?.domain)
      : {}),
  });
  store.setCurrentView("dialer");
  if (p.returning === true) {
    // The call is back because a move failed: it says so itself, and a
    // failure toast left up would cover its Answer and Decline.
    useToastStore.getState().clearTag(MOVE_FAILURE_TAG);
  }
  notifyIfReturning(p);
  if (originate) {
    void answerOriginateLeg(p.callId).catch((e) => {
      log.error("[originate] could not answer:", e);
      store.updateCall(p.callId, ringInstead(p.remoteUri, p.remoteName ?? undefined));
    });
    return;
  }
  if (move.auto) {
    // A move this app asked for: pick it up now, with no ring. If that
    // fails, the call rings like any other so the person can still
    // answer or decline it by hand.
    void sipAnswer(p.callId).catch((e) => {
      log.error("[callMove] could not answer the move:", e);
      store.updateCall(p.callId, { moveAuto: false });
    });
  }
}

export function useSipEvents() {
  const activeCall = useAppStore((s) => s.activeCall);

  const isIncoming = activeCall?.state === "incoming" && !activeCall.moveAuto;
  const isRinging = shouldPlayRingback(activeCall);
  useRingtone(isIncoming);
  useRingback(isRinging);

  // Track which accounts we've already subscribed presence for
  const subscribedAccounts = useRef<Set<string>>(new Set());

  // Registered once for the life of the app. Handlers read the store when an
  // event arrives rather than closing over it: this effect used to depend on
  // the active call, so every call-state change tore the listeners down and
  // re-registered them over IPC, and any event landing in that gap — often
  // the recording event that immediately follows "connected" — was lost.
  useEffect(() => {
    const unlistenReg = listen<RegistrationPayload>(
      "sip-registration",
      (event) => {
        const { accountId, state, error } = event.payload;
        log.info("[useSipEvents] Registration event received:", { accountId, state, error });
        useAppStore.getState().setAccountRegistrationState(accountId, state, error ?? undefined);

        // Presence subscriptions held over a reconnect (a wake, a lost
        // connection) are sent again once the account is back.
        if (state === "registered") {
          invoke("process_pending_resubscriptions").catch(() => {});
        }

        // Auto-subscribe to presence for internal contacts after registration
        // success. The account stays marked only once the backend took the
        // request: it subscribes from the *active* account, which may not be
        // registered yet when another account's event arrives, and marking
        // it unconditionally meant that "Not registered" was never retried.
        if (state === "registered" && !subscribedAccounts.current.has(accountId)) {
          subscribedAccounts.current.add(accountId);
          void autoSubscribePresence(useAppStore.getState().contacts).then((ok) => {
            if (!ok) subscribedAccounts.current.delete(accountId);
          });
        }
      },
    );

    // Keep presence subscriptions in step with the contact list: a contact
    // added while registered used to get no dot until a restart, and a
    // deleted one stayed subscribed.
    const unwatchRinging = watchRingingNotifications();

    const unsubscribeContacts = useAppStore.subscribe((s, prev) => {
      if (s.contacts === prev.contacts) return;
      const { add, remove } = blfDiff(prev.contacts, s.contacts);
      if (add.length > 0) {
        sipSubscribeBlf(add).catch((e) => {
          // Not registered: the registration event subscribes every contact.
          if (!isNotRegistered(e)) log.error("[presence] Subscribe failed:", e);
        });
      }
      for (const ext of remove) {
        sipUnsubscribeBlf(ext).catch((e) => log.warn("[presence] Unsubscribe failed:", ext, e));
        useAppStore.getState().clearPresenceFor(ext);
      }
    });

    // Listen for presence/BLF updates
    const unlistenPresence = listen<PresencePayload>(
      "sip-presence",
      (event) => {
        const { entries } = event.payload;
        if (entries && entries.length > 0) {
          useAppStore.getState().setPresenceBulk(
            entries.map((e) => ({
              extension: e.extension,
              state: mapPresenceState(e.state),
            })),
          );
        }
      },
    );

    const unlistenConnection = listen<ConnectionPayload>("sip-connection", (event) => {
      useAppStore.getState().setConnectionReport(event.payload.report);
    });

    const unlistenCall = listen<CallPayload>("sip-call", (event) => {
      const p = event.payload;
      const store = useAppStore.getState();

      // "Move here" by pull: nothing is shown until the PBX answered.
      if (pullCallEvent(p)) return;

      if (p.state === "ended") {
        const ended = store.activeCalls.find((c) => c.id === p.callId && c.state !== "ended");
        if (ended?.directSip) {
          if (p.sipStatus === 401 || p.sipStatus === 407) {
            notifyError(i18n.t("dialer.directAuthRequired"));
          } else if (p.reason === "direct-disconnected") {
            notifyError(i18n.t("dialer.directDisconnected"));
          } else if (p.sipStatus && p.sipStatus >= 300 && p.sipStatus !== 487) {
            notifyError(i18n.t("dialer.directRefused", { status: p.sipStatus }));
          }
        }
        finishCall(p.callId, {
          remoteUri: p.remoteUri,
          remoteName: p.remoteName ?? undefined,
          recordingPath: p.recordingPath,
          sipCallId: p.sipCallId,
          reason: p.reason,
          ...(isReportableFailure(p.sipStatus)
            ? { failure: { status: p.sipStatus, ...(p.sipReason ? { reason: p.sipReason } : {}) } }
            : {}),
        });
        return;
      }

      if (p.state === "incoming") {
        showIncomingCall(p);
        return;
      }

      // Any call we know about, not only the one on screen: a held call in a
      // three-way still changes state.
      const call = store.activeCalls.find((c) => c.id === p.callId);
      if (!call || call.state === "ended") {
        // A live state for a call the UI has never seen: the backend set it
        // up itself. Being transferred (REFER) or being the target of an
        // attended transfer (INVITE with Replaces) connects a new call with
        // no prior "incoming"/"dialing" — without this it had no card and no
        // way to hang up. "ended" for an unknown call is nothing to show.
        if (p.state === "connected" || p.state === "ringing" || p.state === "dialing") {
          store.setActiveCall({
            id: p.callId,
            accountId: p.accountId,
            directSip: p.accountId === `direct:${p.callId}`,
            remoteUri: p.remoteUri,
            remoteName: p.remoteName ?? undefined,
            state: p.state as CallState,
            direction: p.direction === "inbound" ? "inbound" : "outbound",
            startTime: Date.now(),
            connectTime: p.state === "connected" ? Date.now() : undefined,
            muted: false,
            held: false,
            recording: false,
            sipCallId: p.sipCallId,
            srtpActive: p.srtpActive,
            signalingTls: p.signalingTls,
            hasEarlyMedia: p.hasEarlyMedia ?? false,
          });
          store.setCurrentView("dialer");
        }
        return;
      }
      // A call moved here connects: the same cue as on the device it left.
      if (p.state === "connected" && call.moveAuto && !call.connectTime) playHandoffChirp();
      store.updateCall(p.callId, {
        state: shownState(call, p.state),
        connectTime:
          p.state === "connected" && !call.connectTime && !call.originateId
            ? (call.moveStartTime ?? Date.now())
            : call.connectTime,
        sipCallId: p.sipCallId ?? call.sipCallId,
        srtpActive: p.srtpActive ?? call.srtpActive,
        signalingTls: p.signalingTls ?? call.signalingTls,
        hasEarlyMedia: p.hasEarlyMedia ?? call.hasEarlyMedia,
      });
    });

    const unlistenVoicemail = listen<VoicemailPayload>("sip-voicemail", (event) => {
      const { accountId, hasMessages, newMessages, oldMessages } = event.payload;
      useAppStore.getState().setVoicemailStatus(accountId, { hasMessages, newMessages, oldMessages });
      // A mailbox already shown in the app reloads, so a new message appears
      // without a click.
      useVoicemailStore.getState().onMwi(accountId);
    });

    const unlistenTransfer = listen<TransferPayload>("sip-transfer", (event) => {
      const { callId, status, message } = event.payload;
      log.info("[useSipEvents] Transfer progress:", { callId, status, message });
      useAppStore.getState().setTransferStatus({ callId, status, message });
      // The dialog closed on the 202; a refusal after that (the target
      // rejected, busy, unknown) leaves the call up and used to say nothing.
      if (status >= 400) {
        notifyError(i18n.t("errors.transferFailed", { error: `${status} ${message}`.trim() }));
      }
    });

    // Auto-record is started by the backend, so the UI only learns a call is
    // being recorded from this event.
    const unlistenRecording = listen<RecordingPayload>("sip-recording", (event) => {
      const { callId, recording, path, toneFailed } = event.payload;
      log.info("[useSipEvents] Recording event received:", { callId, recording });
      useAppStore.getState().setCallRecording(callId, recording, path);
      // The recording is fine; only the beep failed. Say so, briefly.
      if (toneFailed) {
        useToastStore.getState().show(i18n.t("call.recordingToneFailed"), "warning");
      }
    });

    return () => {
      unwatchRinging();
      unsubscribeContacts();
      unlistenReg.then((fn_) => fn_());
      unlistenConnection.then((fn_) => fn_());
      unlistenCall.then((fn_) => fn_());
      unlistenPresence.then((fn_) => fn_());
      unlistenRecording.then((fn_) => fn_());
      unlistenVoicemail.then((fn_) => fn_());
      unlistenTransfer.then((fn_) => fn_());
    };
  }, []);
}

/**
 * Place an outbound call and show it immediately.
 *
 * The call's id is chosen here and handed to the backend, so the call is in
 * the store under its real id before the INVITE goes out. The backend used to
 * pick the id, and events it sent before `sipMakeCall` resolved named an id
 * the UI had never seen; a peer that answered instantly left the call stuck
 * on "dialing" and filed as missed.
 *
 * With `asAdditionalCall`, the call joins the existing ones (three-way
 * calling) instead of replacing the primary call's slot.
 */
export async function placeCall(
  call: { uri: string; accountId: string; remoteName?: string },
  { asAdditionalCall = false, direct = false, videoId }: {
    asAdditionalCall?: boolean;
    direct?: boolean;
    /** Only the confirmed local preview may supply a video call id. */
    videoId?: string;
  } = {},
): Promise<string> {
  const store = useAppStore.getState();
  const account = store.accounts.find((a) => a.id === call.accountId);
  // Resolve the explicitly chosen route before holding or creating a call.
  // A failed direct call must never retry through the configured provider.
  const directUri = direct ? directTarget(call.uri, store.directSipEnabled) : null;
  const busy = store.activeCalls.some((c) => c.state !== "ended" && c.state !== "idle");
  if (videoId && (!store.videoEnabled || useVideoStore.getState().owner !== videoId ||
      !videoEligible(call.uri) || busy || asAdditionalCall)) throw Error(i18n.t("video.unavailable"));
  const problem = direct
    ? (!directUri || busy || asAdditionalCall ? "dialer.directUnavailable" : null)
    : dialTargetError(call.uri, account?.transport);
  if (problem) {
    const message = i18n.t(problem);
    notifyError(message);
    throw new Error(message);
  }
  // Already on a call: this is a call-waiting swap, not a second live call.
  // Hold the current one and add the new one. Placing it straight used to
  // leave both connected, both sending mic audio.
  const live = store.activeCalls.find((c) => c.state === "connected" || c.state === "held");
  const addOn = asAdditionalCall || !!live;
  if (live && !live.held) {
    await sipHold(live.id, true).catch(() => {});
    store.updateCall(live.id, { held: true, state: "held" });
  }
  const id = videoId ?? crypto.randomUUID();
  const newCall: ActiveCall = {
    id,
    accountId: call.accountId,
    ...(direct ? { directSip: true } : {}),
    remoteUri: directUri ?? call.uri,
    remoteName: call.remoteName,
    state: "dialing",
    direction: "outbound",
    startTime: Date.now(),
    muted: false,
    held: false,
    recording: false,
    hasEarlyMedia: false,
  };

  if (addOn) {
    store.addCall(newCall);
    store.setPrimaryCall(id);
  } else {
    store.setActiveCall(newCall);
  }
  // So the call screen shows: placing from Contacts/History used to leave the
  // user on that list with a live call and no controls in sight.
  store.setCurrentView("dialer");

  try {
    if (videoId) {
      await invoke<string>("sip_video_call", {
        uri: directUri ?? call.uri, callId: id, direct, identity: direct ? directIdentity(account) : null,
      });
    } else if (direct) {
      await invoke<string>("sip_make_direct_call", { uri: directUri, callId: id, identity: directIdentity(account) });
    } else {
      await (addOn ? sipAddCall(call.uri, id) : sipMakeCall(call.uri, id));
    }
  } catch (e) {
    if (direct && String(e) === "Direct call cancelled") {
      finishCall(id);
      return id;
    }
    log.error("[placeCall] Failed to place call:", e);
    useAppStore.getState().removeCall(id);
    // Every caller (dialer, history, contacts, voicemail) used to swallow
    // this, so the card flashed and vanished with no word why.
    notifyError(i18n.t("errors.placeCall", { error: errorText(e) }));
    throw e;
  }
  return id;
}

/**
 * Hang up `call`. The backend saves any recording and reports the call ended,
 * which is what files it in history; this only does so itself when the
 * backend could not be reached, since no ended event will come then.
 */
export async function hangupCall(call: ActiveCall): Promise<void> {
  try {
    await sipHangup(call.id);
  } catch (e) {
    log.error("[hangupCall] Backend hangup failed, ending locally:", e);
    finishCall(call.id);
  }
}

export async function sipRegister(account: SipAccount): Promise<string> {
  log.info("[sipRegister] Registering account:", {
    id: account.id,
    username: account.username,
    domain: account.domain,
    transport: account.transport,
    port: account.port,
    hasPassword: !!account.password,
  });
  return invoke<string>("sip_register", { config: toSipConfig(account) });
}

/**
 * The backend's view of an account. Every field the backend reads must be
 * listed here. Omitting one does not fall back to the stored account — it
 * falls back to whatever serde default the Rust struct declares, which
 * silently discarded the user's choice for autoRecord and srtpMode once.
 */
function toSipConfig(account: SipAccount) {
  return {
    id: account.id,
    displayName: account.displayName,
    username: account.username,
    domain: account.domain,
    password: account.password,
    transport: account.transport,
    port: account.port,
    registrar: account.registrar ?? null,
    outboundProxy: account.outboundProxy ?? null,
    authUsername: account.authUsername ?? null,
    authRealm: account.authRealm ?? null,
    tlsServerName: account.tlsServerName ?? null,
    enabled: account.enabled,
    autoRecord: account.autoRecord ?? false,
    recordingTone: account.recordingTone ?? false,
    recordingToneRepeatSecs: account.recordingToneRepeatSecs ?? 0,
    srtpMode: account.srtpMode ?? null,
    codecs: account.codecs ?? null,
  };
}

/** A fresh registration attempt now: a refresh when registered, else from DNS. */
export async function sipRegisterNow(account: SipAccount): Promise<string> {
  return invoke("sip_register_now", { config: toSipConfig(account) });
}

/** Sign out and back in; only a refresh while a call is up. */
export async function sipReregister(account: SipAccount): Promise<string> {
  return invoke("sip_reregister", { config: toSipConfig(account) });
}

export async function sipUnregister(): Promise<void> {
  return invoke("sip_unregister");
}

export async function sipUnregisterAccount(accountId: string): Promise<void> {
  return invoke("sip_unregister_account", { accountId });
}

export async function sipSetActiveAccount(accountId: string): Promise<void> {
  return invoke("sip_set_active_account", { accountId });
}

export async function sipMakeCall(uri: string, callId?: string): Promise<string> {
  return invoke<string>("sip_make_call", { uri, callId });
}

export async function sipHangup(callId: string): Promise<void> {
  stopCamera(callId);
  return invoke("sip_hangup", { callId });
}

export async function sipAnswer(callId: string): Promise<void> {
  stopCamera(callId);
  return invoke("sip_answer", { callId });
}

export async function sipHold(callId: string, hold: boolean): Promise<void> {
  if (hold) stopCamera(callId);
  return invoke("sip_hold", { callId, hold });
}

export async function sipMute(callId: string, mute: boolean): Promise<void> {
  // The originate leg is never unmuted, whoever asks (button, headset).
  if (!mute && useAppStore.getState().activeCalls.some((c) => c.id === callId && c.originateId)) return;
  return invoke("sip_mute", { callId, mute });
}

export async function sipSendDtmf(
  callId: string,
  digit: string,
): Promise<void> {
  return invoke("sip_send_dtmf", { callId, digit });
}

export async function sipStartRecording(callId: string): Promise<string> {
  return invoke("sip_start_recording", { callId });
}

export async function sipStopRecording(callId: string): Promise<string | null> {
  return invoke("sip_stop_recording", { callId });
}

export async function sipIsRecording(callId: string): Promise<boolean> {
  return invoke("sip_is_recording", { callId });
}

// ── Conference Calling ─────────────────────────────────────────────────────

/** Start a second call (for three-way calling) - first call should be on hold */
export async function sipAddCall(uri: string, callId?: string): Promise<string> {
  return invoke<string>("sip_add_call", { uri, callId });
}

/** Merge multiple calls into a conference */
export async function sipConferenceMerge(callIds: string[]): Promise<string> {
  return invoke<string>("sip_conference_merge", { callIds });
}

/** Split a call from a conference */
export async function sipConferenceSplit(conferenceId: string, callId: string): Promise<void> {
  return invoke("sip_conference_split", { conferenceId, callId });
}

/** End a conference (hangs up all calls) */
export async function sipConferenceEnd(conferenceId: string): Promise<void> {
  return invoke("sip_conference_end", { conferenceId });
}

/** Swap between two calls (put one on hold, resume other) */
export async function sipSwapCalls(holdCallId: string, resumeCallId: string): Promise<void> {
  return invoke("sip_swap_calls", { holdCallId, resumeCallId });
}

/** Blind-transfer a call to another number or SIP URI. */
export async function sipTransferBlind(callId: string, targetUri: string): Promise<void> {
  return invoke("sip_transfer_blind", { callId, targetUri });
}

export async function getDefaultRecordingsDir(): Promise<string> {
  return invoke("get_default_recordings_dir");
}

export async function openRecordingsFolder(): Promise<void> {
  return invoke("open_recordings_folder");
}

export async function playRecording(path: string): Promise<void> {
  return playRecordingAudio(path);
}

/** Save a decrypted copy of a recording where the person picks. False if they cancel. */
export async function exportRecording(path: string, title: string, filterName: string): Promise<boolean> {
  return invoke<boolean>("export_recording", { path, title, filterName });
}

// ── System Contacts ─────────────────────────────────────────────────────────

import type { SystemContact } from "../utils/systemContacts";
export type { SystemContact } from "../utils/systemContacts";

// ── Per-call diagnostics ─────────────────────────────────────────────────────

/**
 * Export PCAP for a specific call by SIP Call-ID.
 *
 * The backend asks the user where to save it, so the destination never passes
 * through the webview. Resolves to the path written, or null if they cancelled.
 */
export async function exportCallPcap(
  sipCallId: string,
  options: { defaultName?: string; title?: string; filterName?: string } = {},
): Promise<string | null> {
  return invoke<string | null>("export_call_pcap", { sipCallId, ...options });
}

/** Get SIP message trace for a specific call */
export async function getCallSipTrace(
  sipCallId: string,
): Promise<unknown[]> {
  return invoke<unknown[]>("get_call_sip_trace", { sipCallId });
}

export async function fetchSystemContacts(): Promise<SystemContact[]> {
  return invoke("fetch_system_contacts");
}

/** macOS: open System Settings › Privacy & Security › Contacts. */
export async function openContactsPrivacySettings(): Promise<void> {
  return invoke("open_contacts_privacy_settings");
}

// ── Presence / BLF ──────────────────────────────────────────────────────────

/** Subscribe to presence for contact extensions */
export async function sipSubscribeBlf(extensions: string[]): Promise<string[]> {
  return invoke<string[]>("sip_subscribe_blf", { extensions });
}

/** Drop the presence subscription for one extension. */
export async function sipUnsubscribeBlf(extension: string): Promise<void> {
  return invoke("sip_unsubscribe_blf", { extension });
}

/**
 * Subscribe to presence for every contact that looks like an internal
 * extension. False when the backend was not registered yet, so the caller can
 * try again on the next registration.
 */
async function autoSubscribePresence(contacts: Array<{ uri: string }>): Promise<boolean> {
  const unique = blfExtensions(contacts);
  if (unique.length === 0) {
    log.info("[autoSubscribePresence] No internal extensions to subscribe to");
    return true;
  }
  log.info("[autoSubscribePresence] Subscribing to presence for extensions:", unique);

  try {
    await sipSubscribeBlf(unique);
    return true;
  } catch (e) {
    log.error("[autoSubscribePresence] Failed:", e);
    return !isNotRegistered(e);
  }
}

/** Map backend presence state strings to our PresenceState type */
function mapPresenceState(state: string): PresenceState {
  switch (state) {
    case "available":
      return "available";
    case "busy":
      return "busy";
    case "away":
      return "away";
    case "onThePhone":
      return "onThePhone";
    case "ringing":
      return "ringing";
    case "doNotDisturb":
      return "doNotDisturb";
    case "unknown":
      return "unknown";
    case "offline":
      return "offline";
    default:
      return "offline";
  }
}
