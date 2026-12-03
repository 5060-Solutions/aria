import { create } from "zustand";
import i18n from "../i18n";
import { log } from "../utils/log";
import { notifyError, useToastStore } from "./toastStore";
import { meRequest } from "./callMoveStore";
import type { Mailbox } from "../utils/voicemail";
import {
  ORIGINATE_LIMIT_MS,
  ORIGINATE_POLL_MS,
  originateErrorKey,
  originateFailedKey,
  originateOutcome,
  parseOriginated,
  parseOriginateDetail,
  parseOriginateStatus,
  STATUS_UNKNOWN_KEY,
  statusReadDeniedKey,
  type OriginateStatus,
} from "../utils/callFromDevice";

/** A call this app asked the PBX to place from another device, and how far it got. */
export interface OriginateProgress {
  callId: string;
  device: string;
  destination: string;
  status: OriginateStatus | "unknown";
}

function statusOf(e: unknown): number | undefined {
  return e && typeof e === "object" && "status" in e && typeof (e as { status: unknown }).status === "number"
    ? (e as { status: number }).status
    : undefined;
}

let timers: { limit: ReturnType<typeof setTimeout>; next: ReturnType<typeof setTimeout> | null; stopped: boolean } | null = null;

function stopTimers() {
  if (!timers) return;
  timers.stopped = true;
  clearTimeout(timers.limit);
  if (timers.next) clearTimeout(timers.next);
  timers = null;
}

interface CallFromDeviceState {
  /** A request is being posted: no second one until it is answered. */
  requesting: boolean;
  progress: OriginateProgress | null;
  /** Ask the PBX to dial `destination` from `device`; resolves to whether it was accepted. */
  start: (mailbox: Mailbox, device: { registrationId: string; label: string }, destination: string) => Promise<boolean>;
  /** Read the call's status once. */
  poll: (mailbox: Mailbox) => Promise<void>;
  /** Stop watching (the call itself carries on or ends at the PBX). */
  dismiss: () => void;
}

export const useCallFromDeviceStore = create<CallFromDeviceState>((set, get) => ({
  requesting: false,
  progress: null,

  start: async (mailbox, device, destination) => {
    if (get().requesting || !destination) return false;
    set({ requesting: true });
    try {
      const raw = await meRequest<unknown>(mailbox, "POST", "/me/calls", {
        destination,
        device_id: device.registrationId,
      });
      const callId = parseOriginated(raw);
      if (!callId) throw new Error("no call_id");
      get().dismiss();
      set({ progress: { callId, device: device.label, destination, status: "pending" } });
      const t = {
        stopped: false,
        next: null as ReturnType<typeof setTimeout> | null,
        limit: setTimeout(() => {
          if (t.stopped) return;
          get().dismiss();
          notifyError(i18n.t(originateFailedKey("timeout"), { device: device.label }));
        }, ORIGINATE_LIMIT_MS),
      };
      timers = t;
      const schedule = () => {
        t.next = setTimeout(async () => {
          await get().poll(mailbox);
          if (!t.stopped) schedule();
        }, ORIGINATE_POLL_MS);
      };
      schedule();
      return true;
    } catch (e) {
      log.warn("[callFromDevice] not placed:", e);
      notifyError(i18n.t(originateErrorKey(statusOf(e))));
      return false;
    } finally {
      set({ requesting: false });
    }
  },

  poll: async (mailbox) => {
    const p = get().progress;
    if (!p) return;
    try {
      const raw = await meRequest<unknown>(
        mailbox,
        "GET",
        `/tenants/current/calls/${encodeURIComponent(p.callId)}`,
      );
      const status = parseOriginateStatus(raw);
      // An answer for a call that is no longer the one watched says nothing.
      if (get().progress?.callId !== p.callId) return;
      const outcome = originateOutcome(status);
      if (outcome === "waiting") {
        set({ progress: { ...p, status } });
        return;
      }
      get().dismiss();
      if (outcome === "unreadable") {
        notifyError(i18n.t(STATUS_UNKNOWN_KEY, { device: p.device }));
      } else if (outcome === "done") {
        useToastStore.getState().show(i18n.t("callFromDevice.connected", { device: p.device }), "success");
      } else if (status === "failed" || status === "expired") {
        const detail = status === "failed" ? parseOriginateDetail(raw) : null;
        notifyError(
          detail
            ? i18n.t("callFromDevice.failedDetail", { device: p.device, detail })
            : i18n.t(originateFailedKey(status), { device: p.device }),
        );
      }
    } catch (e) {
      log.warn("[callFromDevice] status not read:", e);
      // The PBX refusing to answer for this call is final: say so now. Any
      // other failure is not a signal, and the limit runs on regardless.
      const denied = statusReadDeniedKey(statusOf(e));
      if (denied && get().progress?.callId === p.callId) {
        get().dismiss();
        notifyError(i18n.t(denied, { device: p.device }));
      }
    }
  },

  dismiss: () => {
    stopTimers();
    set({ progress: null });
  },
}));
