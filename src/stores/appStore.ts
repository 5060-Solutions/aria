import { create } from "zustand";
import { publicHistory } from "../utils/meetingTarget";
import { parseAppLockIdleMinutes } from "../utils/appLock";
import type {
  SipAccount,
  StoredAccount,
  AccountState,
  ActiveCall,
  CallHistoryEntry,
  Contact,
  ContactSource,
  RegistrationState,
  CallState,
  AudioDevice,
  Conference,
  PresenceState,
  VoiceProcessingSettings,
  VoicemailStatus,
  TransferStatus,
} from "../types/sip";
import { restoredPbxApiUrl } from "../utils/provisionLink";
import type { ConnectionReport, RetryPlan } from "../types/connection";
import { storeCredential, getCredential, deleteCredential } from "../utils/credentials";
import { log } from "../utils/log";
import { SecureEntry } from "../utils/secureStorage";
import { reportAtRestProblem } from "../utils/atRestNotice";
import { storedDefaultCountry } from "../utils/phoneFormat";
import { DARK_MODE_KEY, initialDarkMode } from "../utils/preferences";

type View = "dialer" | "history" | "contacts" | "voicemail" | "messages" | "recordings" | "settings";

/**
 * Echo cancellation and noise suppression default to on: a desktop softphone
 * on laptop speakers echoes badly without them, and that is the setup most
 * users start from. Anyone on a headset who prefers the raw signal can turn
 * them off.
 */
const VOICE_PROCESSING_DEFAULT: VoiceProcessingSettings = {
  echoCancellation: true,
  noiseSuppression: true,
  gainControl: true,
};

function readVoiceProcessing(): VoiceProcessingSettings {
  const raw = localStorage.getItem("aria_voice_processing");
  if (!raw) return VOICE_PROCESSING_DEFAULT;
  try {
    // Spread over the default so a stored value written by an older build,
    // missing a key, does not leave that key undefined.
    return { ...VOICE_PROCESSING_DEFAULT, ...JSON.parse(raw) };
  } catch {
    return VOICE_PROCESSING_DEFAULT;
  }
}

interface AppState {
  // Theme
  darkMode: boolean;
  toggleDarkMode: () => void;

  // Onboarding
  setupComplete: boolean;
  setSetupComplete: (complete: boolean) => void;

  // SIP Accounts (multi-account support)
  accounts: SipAccount[];
  activeAccountId: string | null;
  accountStates: Record<string, AccountState>;
  /** The backend's step-by-step registration picture, per account. */
  connectionReports: Record<string, ConnectionReport>;
  setConnectionReport: (report: ConnectionReport) => void;
  /** What the frontend will do next about a failed account. */
  retryPlans: Record<string, RetryPlan>;
  setRetryPlan: (accountId: string, plan: RetryPlan) => void;

  // Account management
  addAccount: (account: SipAccount) => void;
  updateAccount: (account: SipAccount) => void;
  removeAccount: (accountId: string) => void;
  /** Forget every account: sign-out. Clears the store and what it persisted. */
  resetAccounts: () => void;
  setActiveAccount: (accountId: string | null) => void;
  setAccountRegistrationState: (
    accountId: string,
    state: RegistrationState,
    error?: string | null
  ) => void;

  // Convenience getters for active account (backward compatibility)
  account: SipAccount | null;
  registrationState: RegistrationState;
  registrationError: string | null;

  // Legacy methods (operate on active account)
  setAccount: (account: SipAccount) => void;
  setRegistrationState: (state: RegistrationState, error?: string | null) => void;

  // Active Calls (multi-call support)
  activeCalls: ActiveCall[];
  conferences: Conference[];
  
  // Primary call is the one currently in focus (not held, or most recent)
  primaryCallId: string | null;
  
  // Call management
  addCall: (call: ActiveCall) => void;
  updateCall: (callId: string, updates: Partial<ActiveCall>) => void;
  removeCall: (callId: string) => void;
  setPrimaryCall: (callId: string | null) => void;
  
  // Legacy single-call interface (operates on primary call)
  activeCall: ActiveCall | null;
  setActiveCall: (call: ActiveCall | null) => void;
  updateCallState: (state: CallState) => void;
  toggleMute: () => void;
  toggleHold: () => void;
  toggleRecording: () => void;
  /**
   * Set the recording state of a specific call, for recording the backend
   * started on its own (auto-record) rather than at the UI's request.
   */
  setCallRecording: (callId: string, recording: boolean, path?: string) => void;

  /** Voicemail waiting, per account. */
  voicemail: Record<string, VoicemailStatus>;
  setVoicemailStatus: (accountId: string, status: VoicemailStatus) => void;

  /** The last word from the backend on a transfer in progress. */
  transferStatus: TransferStatus | null;
  setTransferStatus: (status: TransferStatus | null) => void;

  // Conference management
  createConference: (callIds: string[]) => string;
  addToConference: (conferenceId: string, callId: string) => void;
  removeFromConference: (conferenceId: string, callId: string) => void;
  endConference: (conferenceId: string) => void;

  // Dial pad
  dialInput: string;
  setDialInput: (input: string) => void;
  appendDigit: (digit: string) => void;
  clearDialInput: () => void;

  // Phone number settings
  videoEnabled: boolean;
  setVideoEnabled: (enabled: boolean) => void;
  directSipEnabled: boolean;
  setDirectSipEnabled: (enabled: boolean) => void;
  defaultCountry: string;
  setDefaultCountry: (country: string) => void;
  /** The company's calling country from the PBX; the default until the person picks one. */
  setPbxCountry: (country: string) => void;

  // Call History
  callHistory: CallHistoryEntry[];
  addCallHistory: (entry: CallHistoryEntry) => void;

  // Contacts
  contacts: Contact[];
  addContact: (contact: Contact) => void;
  updateContact: (contact: Contact) => void;
  removeContact: (id: string) => void;
  importContacts: (contacts: Contact[], source: ContactSource) => void;
  removeContactsBySource: (source: ContactSource) => void;

  // Contacts sync state
  googleConnected: boolean;
  googleLastSync: number | null;
  systemContactsEnabled: boolean;
  systemLastSync: number | null;
  setGoogleConnected: (connected: boolean) => void;
  setGoogleLastSync: (time: number | null) => void;
  setSystemContactsEnabled: (enabled: boolean) => void;
  setSystemLastSync: (time: number | null) => void;

  // Audio
  audioDevices: AudioDevice[];
  selectedInputDevice: string | null;
  selectedOutputDevice: string | null;
  setAudioDevices: (devices: AudioDevice[]) => void;
  setSelectedInputDevice: (id: string) => void;
  setSelectedOutputDevice: (id: string) => void;

  /// Echo cancellation / noise suppression preference. Applies to the next
  /// call, not the one in progress — swapping the canceller mid-call discards
  /// the echo path it has adapted to, which is audible.
  voiceProcessing: VoiceProcessingSettings;
  setVoiceProcessing: (settings: VoiceProcessingSettings) => void;

  // Recordings
  recordingsDirectory: string | null;
  setRecordingsDirectory: (path: string | null) => void;

  // App lock: off by default. See src/components/applock.
  appLockEnabled: boolean;
  appLockIdleMinutes: number;
  setAppLockEnabled: (enabled: boolean) => void;
  setAppLockIdleMinutes: (minutes: number) => void;

  // Presence
  presenceMap: Record<string, PresenceState>;
  setPresenceState: (extension: string, state: PresenceState) => void;
  setPresenceBulk: (entries: Array<{ extension: string; state: PresenceState }>) => void;
  clearPresence: () => void;
  /** Forget one extension's presence, when no contact watches it any more. */
  clearPresenceFor: (extension: string) => void;

  // Navigation
  currentView: View;
  setCurrentView: (view: View) => void;
  accountSettingsSection?: "login" | "connection";
  openAccountSettings: (section: "login" | "connection") => void;
}

export const useAppStore = create<AppState>((set, get) => {
  const initialData = loadAccounts();

  return {
    // Theme
    darkMode: initialDarkMode(
      localStorage.getItem(DARK_MODE_KEY),
      window.matchMedia("(prefers-color-scheme: dark)").matches,
    ),
    toggleDarkMode: () =>
      set((s) => {
        localStorage.setItem(DARK_MODE_KEY, String(!s.darkMode));
        return { darkMode: !s.darkMode };
      }),

    // Onboarding
    setupComplete: localStorage.getItem("aria_setup_complete") === "true",
    setSetupComplete: (complete) => {
      localStorage.setItem("aria_setup_complete", String(complete));
      set({ setupComplete: complete });
    },

    // SIP Accounts (multi-account)
    accounts: initialData.accounts,
    activeAccountId: initialData.activeAccountId,
    accountStates: initialData.accountStates,

    // Account management
    addAccount: (account) =>
      set((s) => {
        const accounts = [...s.accounts, account];
        // Preserve existing registration state if it exists (e.g., from backend event)
        const existingState = s.accountStates[account.id];
        const accountStates = {
          ...s.accountStates,
          [account.id]: existingState ?? {
            accountId: account.id,
            registrationState: "unregistered" as RegistrationState,
            registrationError: null,
          },
        };
        const activeAccountId = s.activeAccountId ?? account.id;
        saveAccounts(accounts, activeAccountId);
        return { accounts, accountStates, activeAccountId };
      }),

    updateAccount: (account) =>
      set((s) => {
        const accounts = s.accounts.map((a) =>
          a.id === account.id ? account : a
        );
        saveAccounts(accounts, s.activeAccountId);
        return { accounts };
      }),

    removeAccount: (accountId) =>
      set((s) => {
        const accounts = s.accounts.filter((a) => a.id !== accountId);
        const accountStates = Object.fromEntries(
          Object.entries(s.accountStates).filter(([id]) => id !== accountId)
        ) as Record<string, AccountState>;
        const connectionReports = Object.fromEntries(
          Object.entries(s.connectionReports).filter(([id]) => id !== accountId)
        ) as Record<string, ConnectionReport>;
        const retryPlans = Object.fromEntries(
          Object.entries(s.retryPlans).filter(([id]) => id !== accountId)
        ) as Record<string, RetryPlan>;
        const activeAccountId =
          s.activeAccountId === accountId
            ? accounts[0]?.id ?? null
            : s.activeAccountId;
        saveAccounts(accounts, activeAccountId);
        return { accounts, accountStates, connectionReports, retryPlans, activeAccountId };
      }),

    resetAccounts: () => {
      // The store, not just localStorage: signing out used to clear the
      // saved copy only, and the next account added was saved alongside the
      // old ones still in memory, resurrecting them without their passwords.
      localStorage.removeItem("aria_accounts_v2");
      set({
        accounts: [],
        activeAccountId: null,
        accountStates: {},
        connectionReports: {},
        retryPlans: {},
        voicemail: {},
      });
    },

    setActiveAccount: (accountId) =>
      set((s) => {
        saveAccounts(s.accounts, accountId);
        return { activeAccountId: accountId };
      }),

    connectionReports: {},
    setConnectionReport: (report) =>
      set((s) =>
        // The backend's last word on a removed account (its "unregistered"
        // report) arrives after the store dropped it; do not resurrect it.
        s.accounts.some((a) => a.id === report.accountId)
          ? { connectionReports: { ...s.connectionReports, [report.accountId]: report } }
          : {},
      ),
    retryPlans: {},
    setRetryPlan: (accountId, plan) =>
      set((s) => ({ retryPlans: { ...s.retryPlans, [accountId]: plan } })),

    setAccountRegistrationState: (accountId, state, error) =>
      set((s) => ({
        accountStates: {
          ...s.accountStates,
          [accountId]: {
            accountId,
            registrationState: state,
            registrationError: error ?? null,
          },
        },
      })),

    // Convenience getters (computed from active account)
    get account() {
      const state = get();
      return state.accounts.find((a) => a.id === state.activeAccountId) ?? null;
    },
    get registrationState() {
      const state = get();
      if (!state.activeAccountId) return "unregistered";
      return (
        state.accountStates[state.activeAccountId]?.registrationState ??
        "unregistered"
      );
    },
    get registrationError() {
      const state = get();
      if (!state.activeAccountId) return null;
      return state.accountStates[state.activeAccountId]?.registrationError ?? null;
    },

    // Legacy methods (operate on active account for backward compatibility)
    setAccount: (account) => {
      const state = get();
      const existing = state.accounts.find((a) => a.id === account.id);
      if (existing) {
        state.updateAccount(account);
      } else {
        state.addAccount(account);
      }
      state.setActiveAccount(account.id);
    },

    setRegistrationState: (regState, error) => {
      const state = get();
      if (state.activeAccountId) {
        state.setAccountRegistrationState(state.activeAccountId, regState, error);
      }
    },

    // Active Calls (multi-call support)
    activeCalls: [],
    conferences: [],
    primaryCallId: null,
    activeCall: null, // Derived from activeCalls + primaryCallId, kept in sync
    
    // Call management
    addCall: (call) =>
      set((s) => {
        const activeCalls = [...s.activeCalls, call];
        const primaryCallId = s.primaryCallId ?? call.id;
        return {
          activeCalls,
          primaryCallId,
          activeCall: activeCalls.find((c) => c.id === primaryCallId) ?? null,
        };
      }),
    
    updateCall: (callId, updates) =>
      set((s) => {
        const activeCalls = s.activeCalls.map((c) =>
          c.id === callId ? { ...c, ...updates } : c
        );
        return {
          activeCalls,
          activeCall: activeCalls.find((c) => c.id === s.primaryCallId) ?? null,
        };
      }),
    
    removeCall: (callId) =>
      set((s) => {
        let activeCalls = s.activeCalls.filter((c) => c.id !== callId);
        let primaryCallId = s.primaryCallId;
        if (primaryCallId === callId) {
          primaryCallId = activeCalls.find((c) => c.state !== "ended")?.id ?? null;
        }
        // Take the call out of its conference. A conference down to one
        // member is over: that call is an ordinary connected call again.
        // Conferences used to be cleared only once every call was gone, so
        // the survivor stayed "conferenced" with Add Call and Merge disabled.
        const conferences: Conference[] = [];
        for (const conf of s.conferences) {
          const callIds = conf.callIds.filter((id) => id !== callId);
          if (callIds.length >= 2) {
            conferences.push({ ...conf, callIds });
          } else {
            activeCalls = activeCalls.map((c) =>
              callIds.includes(c.id)
                ? { ...c, conferenceId: undefined, state: "connected" as CallState }
                : c
            );
          }
        }
        return {
          activeCalls,
          primaryCallId,
          activeCall: activeCalls.find((c) => c.id === primaryCallId) ?? null,
          conferences,
        };
      }),
    
    setPrimaryCall: (callId) =>
      set((s) => ({
        primaryCallId: callId,
        activeCall: s.activeCalls.find((c) => c.id === callId) ?? null,
      })),
    
    // Legacy single-call interface (operates on primary call)
    setActiveCall: (call) =>
      set((s) => {
        if (call === null) {
          return {
            activeCalls: [],
            primaryCallId: null,
            conferences: [],
            activeCall: null,
          };
        }

        // Calls are created under their final id (see `placeCall`), so a call
        // with this id is always the same call, never a placeholder for it.
        const exists = s.activeCalls.some((c) => c.id === call.id);
        const activeCalls = exists
          ? s.activeCalls.map((c) => (c.id === call.id ? call : c))
          : [...s.activeCalls, call];
        return {
          activeCalls,
          primaryCallId: call.id,
          activeCall: call,
        };
      }),
    
    updateCallState: (state) =>
      set((s) => {
        const callId = s.primaryCallId;
        if (!callId) return s;
        const activeCalls = s.activeCalls.map((c) =>
          c.id === callId ? { ...c, state } : c
        );
        return {
          activeCalls,
          activeCall: activeCalls.find((c) => c.id === callId) ?? null,
        };
      }),
    
    toggleMute: () =>
      set((s) => {
        const callId = s.primaryCallId;
        if (!callId) return s;
        const activeCalls = s.activeCalls.map((c) =>
          c.id === callId ? { ...c, muted: !c.muted } : c
        );
        return {
          activeCalls,
          activeCall: activeCalls.find((c) => c.id === callId) ?? null,
        };
      }),
    
    toggleHold: () =>
      set((s) => {
        const callId = s.primaryCallId;
        if (!callId) return s;
        // `held` and `state` both describe hold and used to drift apart: the
        // call screen's label and the swap button read `state`, this flipped
        // only `held`. Keep them together.
        const activeCalls = s.activeCalls.map((c) => {
          if (c.id !== callId) return c;
          const held = !c.held;
          const state: CallState =
            c.state === "connected" || c.state === "held" ? (held ? "held" : "connected") : c.state;
          return { ...c, held, state };
        });
        return {
          activeCalls,
          activeCall: activeCalls.find((c) => c.id === callId) ?? null,
        };
      }),
    
    toggleRecording: () =>
      set((s) => {
        const callId = s.primaryCallId;
        if (!callId) return s;
        const activeCalls = s.activeCalls.map((c) =>
          c.id === callId ? { ...c, recording: !c.recording } : c
        );
        return {
          activeCalls,
          activeCall: activeCalls.find((c) => c.id === callId) ?? null,
        };
      }),

    setCallRecording: (callId, recording, path) =>
      set((s) => {
        const activeCalls = s.activeCalls.map((c) =>
          c.id === callId
            ? { ...c, recording, recordingPath: path ?? c.recordingPath }
            : c
        );
        return {
          activeCalls,
          // Keep the legacy single-call view pointing at the primary call, not
          // at whichever call this event happened to be about.
          activeCall:
            activeCalls.find((c) => c.id === s.primaryCallId) ?? s.activeCall,
        };
      }),


    voicemail: {},
    setVoicemailStatus: (accountId, status) =>
      set((s) => ({ voicemail: { ...s.voicemail, [accountId]: status } })),

    transferStatus: null,
    setTransferStatus: (transferStatus) => set({ transferStatus }),

    // Conference management
    createConference: (callIds) => {
      const conferenceId = `conf-${Date.now()}`;
      set((s) => {
        const activeCalls = s.activeCalls.map((c) =>
          callIds.includes(c.id)
            ? { ...c, conferenceId, state: "conferenced" as CallState, held: false }
            : c
        );
        return {
          conferences: [
            ...s.conferences,
            { id: conferenceId, callIds, startTime: Date.now() },
          ],
          activeCalls,
          activeCall: activeCalls.find((c) => c.id === s.primaryCallId) ?? null,
        };
      });
      return conferenceId;
    },
    
    addToConference: (conferenceId, callId) =>
      set((s) => {
        const activeCalls = s.activeCalls.map((c) =>
          c.id === callId
            ? { ...c, conferenceId, state: "conferenced" as CallState, held: false }
            : c
        );
        return {
          conferences: s.conferences.map((conf) =>
            conf.id === conferenceId
              ? { ...conf, callIds: [...conf.callIds, callId] }
              : conf
          ),
          activeCalls,
          activeCall: activeCalls.find((c) => c.id === s.primaryCallId) ?? null,
        };
      }),
    
    removeFromConference: (conferenceId, callId) =>
      set((s) => {
        const activeCalls = s.activeCalls.map((c) =>
          c.id === callId
            ? { ...c, conferenceId: undefined, state: "connected" as CallState }
            : c
        );
        return {
          conferences: s.conferences.map((conf) =>
            conf.id === conferenceId
              ? { ...conf, callIds: conf.callIds.filter((id) => id !== callId) }
              : conf
          ),
          activeCalls,
          activeCall: activeCalls.find((c) => c.id === s.primaryCallId) ?? null,
        };
      }),
    
    endConference: (conferenceId) =>
      set((s) => {
        const activeCalls = s.activeCalls.map((c) =>
          c.conferenceId === conferenceId
            ? { ...c, conferenceId: undefined, state: "connected" as CallState }
            : c
        );
        return {
          conferences: s.conferences.filter((conf) => conf.id !== conferenceId),
          activeCalls,
          activeCall: activeCalls.find((c) => c.id === s.primaryCallId) ?? null,
        };
      }),

    // Dial pad
    dialInput: "",
    setDialInput: (dialInput) => set({ dialInput }),
    appendDigit: (digit) => set((s) => ({ dialInput: s.dialInput + digit })),
    clearDialInput: () => set({ dialInput: "" }),

    // Opting in reveals video controls. Camera consent is per call.
    videoEnabled: localStorage.getItem("aria_video_enabled") === "true",
    setVideoEnabled: (enabled) => {
      localStorage.setItem("aria_video_enabled", String(enabled));
      set({ videoEnabled: enabled });
    },

    // This preference only offers a choice. Every call still defaults to
    // the provider and an explicit click is required to bypass it.
    directSipEnabled: localStorage.getItem("aria_direct_sip_enabled") === "true",
    setDirectSipEnabled: (enabled) => {
      localStorage.setItem("aria_direct_sip_enabled", String(enabled));
      set({ directSipEnabled: enabled });
    },

    // Phone number settings
    // A country the person picked wins; else what the PBX said last time;
    // else the device's region.
    defaultCountry: storedDefaultCountry(),
    setDefaultCountry: (country) => {
      localStorage.setItem("aria_default_country", country);
      set({ defaultCountry: country });
    },
    setPbxCountry: (country) => {
      localStorage.setItem("aria_pbx_country", country);
      if (!localStorage.getItem("aria_default_country")) set({ defaultCountry: country });
    },

    // Call History
    // Filled by `hydrateSecureData` once the encrypted store has been read.
    callHistory: [],
    addCallHistory: (entry) =>
      set((s) => {
        // One row per call. A call can be reported ended more than once (the
        // backend's event, plus a local fallback when the backend could not be
        // reached), and each report used to add a row.
        const callHistory = [
          publicHistory(entry),
          ...s.callHistory.filter((e) => e.id !== entry.id),
        ].slice(0, MAX_HISTORY);
        historyStore.save(callHistory);
        return { callHistory };
      }),

    // Contacts
    contacts: [],
    addContact: (contact) =>
      set((s) => {
        const contactWithSource = { ...contact, source: contact.source ?? "local" as ContactSource };
        const contacts = [...s.contacts, contactWithSource];
        contactsStore.save(contacts);
        return { contacts };
      }),
    updateContact: (contact) =>
      set((s) => {
        const contacts = s.contacts.map((c) => (c.id === contact.id ? contact : c));
        contactsStore.save(contacts);
        return { contacts };
      }),
    removeContact: (id) =>
      set((s) => {
        const contacts = s.contacts.filter((c) => c.id !== id);
        contactsStore.save(contacts);
        return { contacts };
      }),
    importContacts: (newContacts, source) =>
      set((s) => {
        // Remove existing contacts from this source, then add new ones
        const otherContacts = s.contacts.filter((c) => c.source !== source);
        // Deduplicate by sourceId within the new contacts
        const deduped = newContacts.filter(
          (c, i, arr) => !c.sourceId || arr.findIndex((x) => x.sourceId === c.sourceId) === i
        );
        const contacts = [...otherContacts, ...deduped];
        contactsStore.save(contacts);
        return { contacts };
      }),
    removeContactsBySource: (source) =>
      set((s) => {
        const contacts = s.contacts.filter((c) => c.source !== source);
        contactsStore.save(contacts);
        return { contacts };
      }),

    // Contacts sync state
    googleConnected: localStorage.getItem("aria_google_connected") === "true",
    googleLastSync: (() => {
      const ts = localStorage.getItem("aria_google_last_sync");
      return ts ? parseInt(ts, 10) : null;
    })(),
    systemContactsEnabled: localStorage.getItem("aria_system_contacts_enabled") === "true",
    systemLastSync: (() => {
      const ts = localStorage.getItem("aria_system_last_sync");
      return ts ? parseInt(ts, 10) : null;
    })(),
    setGoogleConnected: (connected) => {
      localStorage.setItem("aria_google_connected", String(connected));
      set({ googleConnected: connected });
    },
    setGoogleLastSync: (time) => {
      if (time !== null) {
        localStorage.setItem("aria_google_last_sync", String(time));
      } else {
        localStorage.removeItem("aria_google_last_sync");
      }
      set({ googleLastSync: time });
    },
    setSystemContactsEnabled: (enabled) => {
      localStorage.setItem("aria_system_contacts_enabled", String(enabled));
      set({ systemContactsEnabled: enabled });
    },
    setSystemLastSync: (time) => {
      if (time !== null) {
        localStorage.setItem("aria_system_last_sync", String(time));
      } else {
        localStorage.removeItem("aria_system_last_sync");
      }
      set({ systemLastSync: time });
    },

    // Audio
    audioDevices: [],
    selectedInputDevice: localStorage.getItem("aria_input_device"),
    selectedOutputDevice: localStorage.getItem("aria_output_device"),
    setAudioDevices: (audioDevices) => set({ audioDevices }),
    setSelectedInputDevice: (id) => {
      if (id) {
        localStorage.setItem("aria_input_device", id);
      } else {
        localStorage.removeItem("aria_input_device");
      }
      set({ selectedInputDevice: id });
    },
    setSelectedOutputDevice: (id) => {
      if (id) {
        localStorage.setItem("aria_output_device", id);
      } else {
        localStorage.removeItem("aria_output_device");
      }
      set({ selectedOutputDevice: id });
    },

    voiceProcessing: readVoiceProcessing(),
    setVoiceProcessing: (voiceProcessing) => {
      localStorage.setItem("aria_voice_processing", JSON.stringify(voiceProcessing));
      set({ voiceProcessing });
    },

    // Recordings
    appLockEnabled: localStorage.getItem("aria_app_lock_enabled") === "true",
    appLockIdleMinutes: parseAppLockIdleMinutes(localStorage.getItem("aria_app_lock_idle_minutes")),
    setAppLockEnabled: (enabled) => {
      localStorage.setItem("aria_app_lock_enabled", String(enabled));
      set({ appLockEnabled: enabled });
    },
    setAppLockIdleMinutes: (minutes) => {
      const value = parseAppLockIdleMinutes(String(minutes));
      localStorage.setItem("aria_app_lock_idle_minutes", String(value));
      set({ appLockIdleMinutes: value });
    },
    recordingsDirectory: localStorage.getItem("aria_recordings_dir"),
    setRecordingsDirectory: (path) => {
      if (path) {
        localStorage.setItem("aria_recordings_dir", path);
      } else {
        localStorage.removeItem("aria_recordings_dir");
      }
      set({ recordingsDirectory: path });
    },

    // Presence
    presenceMap: {},
    setPresenceState: (extension, state) =>
      set((s) => ({
        presenceMap: { ...s.presenceMap, [extension]: state },
      })),
    setPresenceBulk: (entries) =>
      set((s) => {
        const updated = { ...s.presenceMap };
        for (const entry of entries) {
          updated[entry.extension] = entry.state;
        }
        return { presenceMap: updated };
      }),
    clearPresence: () => set({ presenceMap: {} }),
    clearPresenceFor: (extension) =>
      set((s) => {
        if (!(extension in s.presenceMap)) return s;
        const presenceMap = Object.fromEntries(
          Object.entries(s.presenceMap).filter(([ext]) => ext !== extension),
        ) as Record<string, PresenceState>;
        return { presenceMap };
      }),

    // Navigation
    currentView: "dialer",
    setCurrentView: (currentView) => set({ currentView, accountSettingsSection: undefined }),
    openAccountSettings: (accountSettingsSection) => set({ currentView: "settings", accountSettingsSection }),
  };
});

interface StoredAccountData {
  accounts: SipAccount[];
  activeAccountId: string | null;
  accountStates: Record<string, AccountState>;
}

/** Strip password from account for localStorage storage */
function toStoredAccount(account: SipAccount): StoredAccount {
  const copy = { ...account } as unknown as Record<string, unknown>;
  delete copy.password;
  return copy as unknown as StoredAccount;
}

/** Convert stored account to full account (password will be empty, needs to be loaded separately) */
function fromStoredAccount(stored: StoredAccount): SipAccount {
  // Migrate old srtpMode values: "optional" and "required" → "sdes"; "dtls"
  // was never implemented and sent plain RTP, so it becomes "disabled" (what
  // actually went on the wire) rather than silently turning encryption on.
  let srtpMode = stored.srtpMode;
  if (srtpMode === ("optional" as string) || srtpMode === ("required" as string)) {
    srtpMode = "sdes";
  } else if (srtpMode === ("dtls" as string)) {
    srtpMode = "disabled";
  }
  return {
    ...stored,
    pbxApiUrl: restoredPbxApiUrl(stored.provisionedFrom, stored.pbxApiUrl),
    srtpMode,
    password: "",
  };
}

function loadAccounts(): StoredAccountData {
  try {
    // Try new multi-account format first (without passwords)
    const stored = localStorage.getItem("aria_accounts_v2");
    if (stored) {
      const data = JSON.parse(stored) as {
        accounts: StoredAccount[];
        activeAccountId: string | null;
      };
      const accountStates: Record<string, AccountState> = {};
      const accounts: SipAccount[] = [];
      for (const acc of data.accounts) {
        accounts.push(fromStoredAccount(acc));
        accountStates[acc.id] = {
          accountId: acc.id,
          registrationState: "unregistered",
          registrationError: null,
        };
      }
      return { accounts, activeAccountId: data.activeAccountId, accountStates };
    }

    // Migrate from old format (with passwords in localStorage - insecure)
    const oldStored = localStorage.getItem("aria_accounts");
    if (oldStored) {
      const data = JSON.parse(oldStored) as {
        accounts: SipAccount[];
        activeAccountId: string | null;
      };
      const accountStates: Record<string, AccountState> = {};
      for (const acc of data.accounts) {
        accountStates[acc.id] = {
          accountId: acc.id,
          registrationState: "unregistered",
          registrationError: null,
        };
        // Migrate password to secure storage (async, fire and forget for migration)
        if (acc.password) {
          storeCredential(acc.id, acc.password).catch(() => {});
        }
      }
      // Save in new format without passwords
      saveAccountsInternal(data.accounts, data.activeAccountId);
      localStorage.removeItem("aria_accounts");
      return { ...data, accountStates };
    }

    // Migrate from legacy single-account format
    const legacyAccount = localStorage.getItem("aria_account");
    if (legacyAccount) {
      const account = JSON.parse(legacyAccount) as SipAccount;
      if (account.enabled === undefined) {
        account.enabled = true;
      }
      const accounts = [account];
      const activeAccountId = account.id;
      const accountStates: Record<string, AccountState> = {
        [account.id]: {
          accountId: account.id,
          registrationState: "unregistered",
          registrationError: null,
        },
      };
      // Migrate password to secure storage
      if (account.password) {
        storeCredential(account.id, account.password).catch(() => {});
      }
      // Save in new format and remove legacy
      saveAccountsInternal(accounts, activeAccountId);
      localStorage.removeItem("aria_account");
      return { accounts, activeAccountId, accountStates };
    }

    return { accounts: [], activeAccountId: null, accountStates: {} };
  } catch {
    return { accounts: [], activeAccountId: null, accountStates: {} };
  }
}

/** Internal save that strips passwords */
function saveAccountsInternal(accounts: SipAccount[], activeAccountId: string | null) {
  const storedAccounts = accounts.map(toStoredAccount);
  localStorage.setItem(
    "aria_accounts_v2",
    JSON.stringify({ accounts: storedAccounts, activeAccountId })
  );
}

function saveAccounts(accounts: SipAccount[], activeAccountId: string | null) {
  saveAccountsInternal(accounts, activeAccountId);
}

/** Load password for an account from secure storage */
export async function loadAccountPassword(accountId: string): Promise<string | null> {
  try {
    const password = await getCredential(accountId);
    log.info(`[loadAccountPassword] accountId=${accountId}, hasPassword=${!!password}`);
    return password;
  } catch (e) {
    log.error(`[loadAccountPassword] Failed for accountId=${accountId}:`, e);
    return null;
  }
}

/** Save password for an account to secure storage */
export async function saveAccountPassword(accountId: string, password: string): Promise<void> {
  log.info(`[saveAccountPassword] Saving password for accountId=${accountId}, hasPassword=${password.length > 0}`);
  try {
    await storeCredential(accountId, password);
    log.info(`[saveAccountPassword] Successfully saved password for accountId=${accountId}`);
  } catch (e) {
    log.error(`[saveAccountPassword] Failed to save password for accountId=${accountId}:`, e);
    throw e;
  }
}

/** Delete password for an account from secure storage */
export async function deleteAccountPassword(accountId: string): Promise<void> {
  await deleteCredential(accountId);
}

/** Get a full account with password loaded from secure storage */
export async function getAccountWithPassword(account: SipAccount): Promise<SipAccount> {
  const password = await loadAccountPassword(account.id);
  return { ...account, password: password ?? "" };
}

/**
 * Contacts and call history are kept encrypted by the backend; see
 * `secureStorage`. When an entry that could not be opened works again, what it
 * holds is merged with what was added meanwhile and saved.
 */
const contactsStore = new SecureEntry<Contact[]>("contacts", {
  onProblem: reportAtRestProblem,
  onRecovered: (stored) => applyContacts(stored),
});
const historyStore = new SecureEntry<CallHistoryEntry[]>("call_history", {
  onProblem: reportAtRestProblem,
  onRecovered: (stored) => applyHistory(stored),
});

const MAX_HISTORY = 200;

function applyHistory(history: CallHistoryEntry[] | null): void {
  useAppStore.setState((s) => {
    const have = new Set(s.callHistory.map((e) => e.id));
    const callHistory = [...s.callHistory, ...(history ?? []).filter((e) => !have.has(e.id))]
      .map(publicHistory)
      .sort((a, b) => b.startTime - a.startTime)
      .slice(0, MAX_HISTORY);
    return { callHistory };
  });
  // What was added before the store could be read has not been saved.
  const { callHistory } = useAppStore.getState();
  if (callHistory.length > 0) historyStore.save(callHistory);
}

function applyContacts(contacts: Contact[] | null): void {
  useAppStore.setState((s) => {
    const known = new Set(s.contacts.map((c) => c.id));
    const loaded = (contacts ?? [])
      // Contacts without a source field are from before it existed: local.
      .map((c) => ({ ...c, source: c.source ?? ("local" as ContactSource) }))
      .filter((c) => !known.has(c.id));
    return { contacts: [...loaded, ...s.contacts] };
  });
  const { contacts: merged } = useAppStore.getState();
  if (merged.length > 0) contactsStore.save(merged);
}

/**
 * Load contacts and call history from the encrypted store, moving over any
 * that were still in plain localStorage. Called once at startup; the lists are
 * empty until it finishes, which is a few milliseconds, and anything added in
 * that window is kept and merged in.
 */
export async function hydrateSecureData(): Promise<void> {
  const [history, contacts] = await Promise.all([historyStore.load(), contactsStore.load()]);
  applyHistory(history);
  applyContacts(contacts);
}
