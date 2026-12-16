import { useState, useEffect, useMemo, useTransition } from "react";
import {
  Box,
  Typography,
  Switch,
  Divider,
  alpha,
  useTheme,
  ListItemButton,
  ListItemText,
  ListItemIcon,
  List,
  Collapse,
  TextField,
  MenuItem,
  Button,
  CircularProgress,
  IconButton,
  Dialog,
  DialogTitle,
  DialogContent,
  DialogActions,
  Select,
  FormControl,
  InputLabel,
  Chip,
} from "@mui/material";
import DarkModeIcon from "@mui/icons-material/DarkMode";
import MicIcon from "@mui/icons-material/Mic";
import VolumeUpIcon from "@mui/icons-material/VolumeUp";
import AccountCircleIcon from "@mui/icons-material/AccountCircle";
import LogoutIcon from "@mui/icons-material/Logout";
import InfoOutlinedIcon from "@mui/icons-material/InfoOutlined";
import BugReportOutlinedIcon from "@mui/icons-material/BugReportOutlined";
import ExpandMoreIcon from "@mui/icons-material/ExpandMore";
import ExpandLessIcon from "@mui/icons-material/ExpandLess";
import AddIcon from "@mui/icons-material/Add";
import EditIcon from "@mui/icons-material/Edit";
import DeleteIcon from "@mui/icons-material/Delete";
import CheckCircleIcon from "@mui/icons-material/CheckCircle";
import RadioButtonUncheckedIcon from "@mui/icons-material/RadioButtonUnchecked";
import VisibilityIcon from "@mui/icons-material/Visibility";
import VisibilityOffIcon from "@mui/icons-material/VisibilityOff";
import MoreVertIcon from "@mui/icons-material/MoreVert";
import PowerSettingsNewIcon from "@mui/icons-material/PowerSettingsNew";
import FolderOpenIcon from "@mui/icons-material/FolderOpen";
import FiberManualRecordIcon from "@mui/icons-material/FiberManualRecord";
import ContactsIcon from "@mui/icons-material/Contacts";
import RecordVoiceOverIcon from "@mui/icons-material/RecordVoiceOver";
import { Transcription } from "./Transcription";
import { CallHandoff } from "./CallHandoff";
import { YourPhoto } from "./YourPhoto";
import { Ergonomics } from "./Ergonomics";
import { LiveCaptions } from "./LiveCaptions";
import { DataProtection } from "./DataProtection";
import { Assistants } from "./Assistants";
import SmartToyOutlinedIcon from "@mui/icons-material/SmartToyOutlined";
import SyncIcon from "@mui/icons-material/Sync";
import CloudIcon from "@mui/icons-material/Cloud";
import PhoneIphoneIcon from "@mui/icons-material/PhoneIphone";
import VideocamOutlinedIcon from "@mui/icons-material/VideocamOutlined";
import { useVideoStore } from "../../video/camera";
import PublicIcon from "@mui/icons-material/Public";
import LanguageIcon from "@mui/icons-material/Language";
import SystemUpdateAltIcon from "@mui/icons-material/SystemUpdateAlt";
import Menu from "@mui/material/Menu";
import InputAdornment from "@mui/material/InputAdornment";
import { useTranslation } from "react-i18next";
import { openRecordingsFolder, getDefaultRecordingsDir, fetchSystemContacts, openContactsPrivacySettings } from "../../hooks/useSip";
import { describeContactsError, mapSystemContacts } from "../../utils/systemContacts";
import { changeLanguage, supportedLanguages, getCurrentLanguage } from "../../i18n";
import { AudioLevelMeter } from "../call/AudioLevelMeter";
import { log } from "../../utils/log";

interface AudioDevice {
  name: string;
  isDefault: boolean;
}

interface AudioDevices {
  inputDevices: AudioDevice[];
  outputDevices: AudioDevice[];
}
import { invoke } from "@tauri-apps/api/core";
import { useAppStore, saveAccountPassword, loadAccountPassword, deleteAccountPassword, getAccountWithPassword } from "../../stores/appStore";
import { useUpdateStore } from "../../stores/updateStore";
import { useAboutStore } from "../../stores/aboutStore";
import { getVersion } from "@tauri-apps/api/app";
import { sipRegister, sipUnregisterAccount, sipSetActiveAccount } from "../../hooks/useSip";
import { keptProvisioning } from "../../utils/accountEdit";
import {
  DEFAULT_RECORDING_TONE,
  REPEAT_CHOICES,
  toneFieldsToSave,
  toneFormFrom,
  withRepeat,
  withRepeatSecs,
} from "../../utils/recordingTone";
import { sdesKeysExposed } from "../../utils/callSecurity";
import { AppLockSetting } from "../applock/AppLockSetting";
import type {
  SipAccount,
  SrtpMode,
  TransportType,
  CodecConfig,
  VoiceProcessingSettings,
  VoiceProcessingStatus,
} from "../../types/sip";
import { DEFAULT_CODECS, CODEC_INFO, normalizeCodecs, normalizeSrtpMode } from "../../types/sip";
import { DEFAULT_SHOW_CALLER_VERIFICATION } from "../../utils/callerTrust";
import ArrowUpwardIcon from "@mui/icons-material/ArrowUpward";
import ArrowDownwardIcon from "@mui/icons-material/ArrowDownward";

const transports: { value: TransportType; labelKey: string }[] = [
  { value: "udp", labelKey: "wizard.transportUdp" },
  { value: "tcp", labelKey: "wizard.transportTcp" },
  { value: "tls", labelKey: "wizard.transportTls" },
  { value: "auto", labelKey: "wizard.transportAuto" },
];

const inputSx = {
  "& .MuiOutlinedInput-root": {
    borderRadius: "12px",
  },
};

interface AccountFormData {
  server: string;
  username: string;
  password: string;
  displayName: string;
  authUsername: string;
  authRealm: string;
  transport: TransportType;
  port: number;
  registrar: string;
  outboundProxy: string;
  pbxApiUrl: string;
  autoRecord: boolean;
  recordingTone: boolean;
  recordingToneRepeatSecs: number;
  srtpMode: SrtpMode;
  showCallerVerification: boolean;
  codecs: CodecConfig[];
  autoCountryCode: boolean;
  stripPrefix: string;
  prependPrefix: string;
}

/**
 * A port the backend's u16 will accept. An empty or junk field is 0: no port,
 * so DNS SRV decides where to connect (and fails over between servers).
 */
function clampPort(value: string): number {
  const n = parseInt(value, 10);
  if (!Number.isFinite(n)) return 0;
  return Math.min(Math.max(n, 1), 65535);
}

const emptyForm: AccountFormData = {
  server: "",
  username: "",
  password: "",
  displayName: "",
  authUsername: "",
  authRealm: "",
  transport: "udp",
  port: 5060,
  registrar: "",
  outboundProxy: "",
  pbxApiUrl: "",
  autoRecord: false,
  ...DEFAULT_RECORDING_TONE,
  srtpMode: "disabled",
  showCallerVerification: DEFAULT_SHOW_CALLER_VERIFICATION,
  codecs: [...DEFAULT_CODECS],
  autoCountryCode: false,
  stripPrefix: "",
  prependPrefix: "",
};

export function Settings() {
  const { t, i18n } = useTranslation();
  const darkMode = useAppStore((s) => s.darkMode);
  const videoEnabled = useAppStore((s) => s.videoEnabled);
  const setVideoEnabled = useAppStore((s) => s.setVideoEnabled);
  const videoFeature = useVideoStore((s) => s.feature);
  const directSipEnabled = useAppStore((s) => s.directSipEnabled);
  const setDirectSipEnabled = useAppStore((s) => s.setDirectSipEnabled);
  const toggleDarkMode = useAppStore((s) => s.toggleDarkMode);
  const accounts = useAppStore((s) => s.accounts);
  const activeAccountId = useAppStore((s) => s.activeAccountId);
  const accountStates = useAppStore((s) => s.accountStates);
  const addAccount = useAppStore((s) => s.addAccount);
  const updateAccount = useAppStore((s) => s.updateAccount);
  const removeAccount = useAppStore((s) => s.removeAccount);
  const resetAccounts = useAppStore((s) => s.resetAccounts);
  const setActiveAccount = useAppStore((s) => s.setActiveAccount);
  const setAccountRegistrationState = useAppStore(
    (s) => s.setAccountRegistrationState
  );
  const setSetupComplete = useAppStore((s) => s.setSetupComplete);
  const theme = useTheme();
  // Re-theming every mounted component takes a moment; the switch must not
  // wait for it. Its own state flips at once and the theme change follows
  // as a transition, so the click is seen the instant it lands.
  const [wantDark, setWantDark] = useState(darkMode);
  const [themePending, startThemeTransition] = useTransition();
  const switchTheme = () => {
    setWantDark(!darkMode);
    startThemeTransition(() => toggleDarkMode());
  };
  // Once the transition has landed, the switch follows the store again, so a
  // change made elsewhere (the app menu) is shown too.
  if (!themePending && wantDark !== darkMode) setWantDark(darkMode);
  const [selectedLanguage, setSelectedLanguage] = useState(getCurrentLanguage());

  const [dialogOpen, setDialogOpen] = useState(false);
  const [editingAccount, setEditingAccount] = useState<SipAccount | null>(null);
  const [saving, setSaving] = useState(false);
  const [saveError, setSaveError] = useState<string | null>(null);
  const [showAdvancedInDialog, setShowAdvancedInDialog] = useState(false);
  const [form, setForm] = useState<AccountFormData>(emptyForm);
  const [showPassword, setShowPassword] = useState(false);
  const [menuAnchor, setMenuAnchor] = useState<null | HTMLElement>(null);
  const [menuAccountId, setMenuAccountId] = useState<string | null>(null);
  const [audioDevices, setAudioDevices] = useState<AudioDevices | null>(null);
  const storeInputDevice = useAppStore((s) => s.selectedInputDevice);
  const storeOutputDevice = useAppStore((s) => s.selectedOutputDevice);
  const voiceProcessing = useAppStore((s) => s.voiceProcessing);
  const setVoiceProcessing = useAppStore((s) => s.setVoiceProcessing);
  const [voiceStatus, setVoiceStatus] = useState<VoiceProcessingStatus | null>(null);
  const storeSetInputDevice = useAppStore((s) => s.setSelectedInputDevice);
  const storeSetOutputDevice = useAppStore((s) => s.setSelectedOutputDevice);
  const [selectedInputDevice, setSelectedInputDeviceLocal] = useState<string>(storeInputDevice ?? "default");
  const [selectedOutputDevice, setSelectedOutputDeviceLocal] = useState<string>(storeOutputDevice ?? "default");
  const [showAudioSettings, setShowAudioSettings] = useState(false);
  const [showContactsSettings, setShowContactsSettings] = useState(false);
  const [showTranscription, setShowTranscription] = useState(false);
  const [showAssistants, setShowAssistants] = useState(false);
  const [micTesting, setMicTesting] = useState(false);
  const [tonePlaying, setTonePlaying] = useState(false);
  const [recordingsDir, setRecordingsDir] = useState<string>("");
  const [syncingSystemContacts, setSyncingSystemContacts] = useState(false);
  const [systemContactsError, setSystemContactsError] = useState<{ message: string; denied: boolean } | null>(null);

  // Contacts sync state from store
  const googleConnected = useAppStore((s) => s.googleConnected);
  const googleLastSync = useAppStore((s) => s.googleLastSync);
  const systemContactsEnabled = useAppStore((s) => s.systemContactsEnabled);
  const systemLastSync = useAppStore((s) => s.systemLastSync);
  const setSystemContactsEnabled = useAppStore((s) => s.setSystemContactsEnabled);
  const setSystemLastSync = useAppStore((s) => s.setSystemLastSync);
  const importContacts = useAppStore((s) => s.importContacts);
  const removeContactsBySource = useAppStore((s) => s.removeContactsBySource);
  const contacts = useAppStore((s) => s.contacts);

  // Updates — the manual check reports both outcomes, unlike the silent
  // automatic one on launch.
  const updateCheckStatus = useUpdateStore((s) => s.checkStatus);
  const updateAvailableVersion = useUpdateStore((s) => s.availableVersion);
  const updateCurrentVersion = useUpdateStore((s) => s.currentVersion);
  const updateErrorMessage = useUpdateStore((s) => s.errorMessage);
  const checkForUpdate = useUpdateStore((s) => s.checkForUpdate);
  const clearUpdateResult = useUpdateStore((s) => s.clearManualResult);
  const openAbout = useAboutStore((s) => s.openAbout);
  const [appVersion, setAppVersion] = useState<string | null>(null);
  const inCall = useAppStore((s) =>
    s.activeCalls.some((c) => c.state !== "idle" && c.state !== "ended")
  );

  // Until the backend answers, assume processing works. Rendering the switches
  // as unavailable and then flipping them on would be worse than the reverse.
  const voiceSupported = voiceStatus?.available ?? true;

  const handleVoiceProcessingChange = (
    key: keyof VoiceProcessingSettings,
    enabled: boolean
  ) => {
    const next = { ...voiceProcessing, [key]: enabled };
    setVoiceProcessing(next);
    // The backend echoes back what it will actually do, which is not always
    // what was asked — keep the warnings below in step with reality.
    invoke<VoiceProcessingStatus>("set_voice_processing", { settings: next })
      .then(setVoiceStatus)
      .catch((e) => log.error("Failed to apply voice processing settings:", e));
  };

  // Load audio devices and recordings dir on mount
  useEffect(() => {
    invoke<AudioDevices>("get_audio_devices")
      .then((devices) => {
        setAudioDevices(devices);
        // If no stored preference, use the system default
        if (!storeInputDevice) {
          const defaultInput = devices.inputDevices.find(d => d.isDefault);
          if (defaultInput) setSelectedInputDeviceLocal(defaultInput.name);
        }
        if (!storeOutputDevice) {
          const defaultOutput = devices.outputDevices.find(d => d.isDefault);
          if (defaultOutput) setSelectedOutputDeviceLocal(defaultOutput.name);
        }
      })
      .catch((e) => log.error("Failed to load audio devices:", e));

    invoke<VoiceProcessingStatus>("get_voice_processing")
      .then(setVoiceStatus)
      .catch((e) => log.error("Failed to load voice processing status:", e));

    getDefaultRecordingsDir()
      .then(setRecordingsDir)
      .catch((e) => log.error("Failed to get recordings dir:", e));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    if (editingAccount) {
      // Load password from secure storage when editing
      loadAccountPassword(editingAccount.id).then((password) => {
        setForm({
          server: editingAccount.domain,
          username: editingAccount.username,
          password: password ?? "",
          displayName: editingAccount.displayName || "",
          authUsername: editingAccount.authUsername || "",
          authRealm: editingAccount.authRealm || "",
          transport: editingAccount.transport || "udp",
          port: editingAccount.port ?? 5060,
          registrar: editingAccount.registrar || "",
          outboundProxy: editingAccount.outboundProxy || "",
          pbxApiUrl: editingAccount.pbxApiUrl || "",
          autoRecord: editingAccount.autoRecord ?? false,
          ...toneFormFrom(editingAccount),
          srtpMode: normalizeSrtpMode(editingAccount.srtpMode),
          showCallerVerification: editingAccount.showCallerVerification ?? false,
          codecs: normalizeCodecs(editingAccount.codecs),
          autoCountryCode: editingAccount.autoCountryCode ?? false,
          stripPrefix: editingAccount.stripPrefix || "",
          prependPrefix: editingAccount.prependPrefix || "",
        });
      });
    }
  }, [editingAccount]);

  const resetForm = () => {
    setForm(emptyForm);
    setShowAdvancedInDialog(false);
    setShowPassword(false);
  };

  const handleOpenMenu = (event: React.MouseEvent<HTMLElement>, accountId: string) => {
    event.stopPropagation();
    setMenuAnchor(event.currentTarget);
    setMenuAccountId(accountId);
  };

  const handleCloseMenu = () => {
    setMenuAnchor(null);
    setMenuAccountId(null);
  };

  const handleToggleAccountEnabled = async (accountId: string) => {
    const account = accounts.find((a) => a.id === accountId);
    if (!account) return;

    const newEnabled = !account.enabled;
    updateAccount({ ...account, enabled: newEnabled });

    if (!newEnabled) {
      // Disabling: unregister this specific account
      await sipUnregisterAccount(accountId).catch(() => {});
      setAccountRegistrationState(accountId, "unregistered");
    } else {
      // Enabling: register this account
      setAccountRegistrationState(accountId, "registering");
      try {
        const accountWithPassword = await getAccountWithPassword(account);
        await sipRegister(accountWithPassword);
      } catch (e) {
        setAccountRegistrationState(accountId, "error", String(e));
      }
    }

    handleCloseMenu();
  };

  const update = (field: keyof AccountFormData, value: string | number | boolean) => {
    setForm((f) => {
      const next = { ...f, [field]: value };
      if (field === "transport") {
        // A port left empty means SRV and stays empty; "auto" has no default
        // port because the SRV records give one per target.
        if (f.port !== 0) next.port = value === "tls" ? 5061 : 5060;
        if (value === "auto") next.port = 0;
      }
      return next;
    });
  };

  const handleOpenAddDialog = () => {
    setEditingAccount(null);
    resetForm();
    setSaveError(null);
    setDialogOpen(true);
  };

  const handleOpenEditDialog = (account: SipAccount) => {
    setEditingAccount(account);
    setSaveError(null);
    setDialogOpen(true);
  };

  const handleCloseDialog = () => {
    setDialogOpen(false);
    setEditingAccount(null);
    resetForm();
    setShowPassword(false);
  };

  const canSave = form.server.trim() && form.username.trim() && form.password;

  const handleSaveAccount = async () => {
    if (!canSave) return;
    setSaving(true);

    // Trim the text fields: a stray space in the server or username fails at
    // DNS or auth with a message that does not point at the real cause.
    const accountData: SipAccount = {
      id: editingAccount?.id ?? crypto.randomUUID(),
      displayName: form.displayName.trim() || form.username.trim(),
      username: form.username.trim(),
      domain: form.server.trim(),
      password: form.password,
      transport: form.transport,
      port: form.port,
      registrar: form.registrar.trim() || undefined,
      outboundProxy: form.outboundProxy.trim() || undefined,
      pbxApiUrl: form.pbxApiUrl.trim() || undefined,
      authUsername: form.authUsername.trim() || undefined,
      authRealm: form.authRealm.trim() || undefined,
      enabled: editingAccount?.enabled ?? true,
      autoRecord: form.autoRecord,
      ...toneFieldsToSave(form),
      srtpMode: form.srtpMode,
      showCallerVerification: form.showCallerVerification,
      codecs: form.codecs,
      autoCountryCode: form.autoCountryCode,
      stripPrefix: form.stripPrefix.trim() || undefined,
      prependPrefix: form.prependPrefix.trim() || undefined,
      ...keptProvisioning(editingAccount, {
        username: form.username.trim(),
        domain: form.server.trim(),
        outboundProxy: form.outboundProxy.trim() || undefined,
      }),
    };

    // try/finally so a keychain error cannot leave the Save button spinning
    // forever with no way out but Cancel.
    try {
      // Save password to secure storage (OS keychain)
      if (form.password) {
        await saveAccountPassword(accountData.id, form.password);
      }

      // Store account without password in local state
      const accountForStore = { ...accountData, password: "" };
      if (editingAccount) {
        updateAccount(accountForStore);
      } else {
        addAccount(accountForStore);
      }

      // If this is the first account, set it as active
      if (accounts.length === 0) {
        setActiveAccount(accountData.id);
      }

      // Register this account if enabled
      if (accountData.enabled) {
        setAccountRegistrationState(accountData.id, "registering");
        try {
          // Use accountData which still has the password for registration
          await sipRegister(accountData);
          // Also set it active in the backend
          await sipSetActiveAccount(accountData.id).catch(() => {});
        } catch (e) {
          setAccountRegistrationState(accountData.id, "error", String(e));
        }
      }

      handleCloseDialog();
    } catch (e) {
      log.error("[Settings] Could not save the account:", e);
      setSaveError(String(e));
    } finally {
      setSaving(false);
    }
  };

  const handleSwitchAccount = async (accountId: string) => {
    if (accountId === activeAccountId) return;

    const account = accounts.find((a) => a.id === accountId);
    if (!account) return;

    // Just switch the active account - don't unregister/register
    setActiveAccount(accountId);

    // Also update the backend's active account
    await sipSetActiveAccount(accountId).catch(() => {});
  };

  const handleReconnect = async (accountId: string) => {
    const account = accounts.find((a) => a.id === accountId);
    if (!account) return;

    const currentState = getAccountStatus(accountId);
    if (currentState === "registered" || currentState === "registering" || currentState === "reconnecting") return;

    // Try to re-register just this account
    setAccountRegistrationState(accountId, "registering");

    try {
      const accountWithPassword = await getAccountWithPassword(account);
      await sipRegister(accountWithPassword);
    } catch (e) {
      setAccountRegistrationState(accountId, "error", String(e));
    }
  };

  const handleDeleteAccount = async (accountId: string) => {
    // Unregister this specific account
    await sipUnregisterAccount(accountId).catch(() => {});
    removeAccount(accountId);

    // Delete password from secure storage
    await deleteAccountPassword(accountId).catch(() => {});

    // If no accounts left, go back to setup
    if (accounts.length <= 1) {
      localStorage.removeItem("aria_setup_complete");
      setSetupComplete(false);
    }
  };

  const handleSignOutAll = async () => {
    // Unregister all accounts
    for (const account of accounts) {
      await sipUnregisterAccount(account.id).catch(() => {});
      await deleteAccountPassword(account.id).catch(() => {});
    }
    // Clear the store, not just localStorage: the accounts lived on in memory,
    // and the wizard's first saved account was persisted alongside them,
    // bringing the signed-out accounts back without their passwords.
    resetAccounts();
    localStorage.removeItem("aria_setup_complete");
    setSetupComplete(false);
  };

  const getAccountStatus = (accountId: string) => {
    const state = accountStates[accountId];
    if (!state) return "unregistered";
    return state.registrationState;
  };

  /** Resolves to whether the sync succeeded; the failure is shown in place. */
  const handleSyncSystemContacts = async (): Promise<boolean> => {
    setSyncingSystemContacts(true);
    setSystemContactsError(null);
    try {
      const systemContacts = await fetchSystemContacts();
      importContacts(mapSystemContacts(systemContacts), "system");
      setSystemLastSync(Date.now());
      return true;
    } catch (e) {
      log.error("Failed to sync system contacts:", e);
      setSystemContactsError(describeContactsError(e, t));
      return false;
    } finally {
      setSyncingSystemContacts(false);
    }
  };

  const handleToggleSystemContacts = async (enabled: boolean) => {
    setSystemContactsEnabled(enabled);
    if (enabled) {
      // A switch that stays on after a refused or failed sync would claim
      // "0 contacts" forever; the error text says what to do instead.
      if (!(await handleSyncSystemContacts())) setSystemContactsEnabled(false);
    } else {
      removeContactsBySource("system");
      setSystemLastSync(null);
      setSystemContactsError(null);
    }
  };

  const dateTimeFormatter = useMemo(() => {
    return new Intl.DateTimeFormat(i18n.language, {
      month: "short",
      day: "numeric",
      hour: "numeric",
      minute: "2-digit",
    });
  }, [i18n.language]);
  
  const formatLastSync = (timestamp: number | null) => {
    if (!timestamp) return t("common.never");
    return dateTimeFormatter.format(timestamp);
  };
  
  const handleLanguageChange = (lang: string) => {
    setSelectedLanguage(lang);
    changeLanguage(lang);
  };

  // Stop mic test when audio settings collapse or component unmounts
  useEffect(() => {
    return () => {
      invoke("stop_audio_test").catch(() => {});
    };
  }, []);

  // Collapsing the audio panel stops an in-progress mic test — the level meter
  // lives inside the panel, so a test the user can no longer see must not keep
  // running. This is done here rather than in an effect watching
  // `showAudioSettings`: the panel only closes in response to this click, and
  // setting state synchronously inside an effect triggers cascading renders
  // (react-hooks/set-state-in-effect).
  const handleToggleAudioSettings = () => {
    const opening = !showAudioSettings;
    setShowAudioSettings(opening);
    if (!opening && micTesting) {
      invoke("stop_audio_test").catch(() => {});
      setMicTesting(false);
    }
  };

  const handleToggleMicTest = async () => {
    if (micTesting) {
      await invoke("stop_audio_test").catch(() => {});
      setMicTesting(false);
    } else {
      try {
        await invoke("start_audio_test", {
          deviceName: selectedInputDevice === "default" ? null : selectedInputDevice,
        });
        setMicTesting(true);
      } catch (e) {
        log.error("Failed to start mic test:", e);
      }
    }
  };

  const handlePlayTestTone = async () => {
    if (tonePlaying) return;
    setTonePlaying(true);
    try {
      await invoke("play_test_tone", {
        deviceName: selectedOutputDevice === "default" ? null : selectedOutputDevice,
      });
      // Tone plays for ~1.5s, reset button state after
      setTimeout(() => setTonePlaying(false), 2000);
    } catch (e) {
      log.error("Failed to play test tone:", e);
      setTonePlaying(false);
    }
  };

  // Drop a stale "up to date" / error result when leaving Settings, so the row
  // reads as a fresh check next time it is opened.
  useEffect(() => clearUpdateResult, [clearUpdateResult]);

  useEffect(() => {
    let cancelled = false;
    getVersion()
      .then((v) => {
        if (!cancelled) setAppVersion(v);
      })
      .catch((e) => log.warn("Could not read the app version:", e));
    return () => {
      cancelled = true;
    };
  }, []);

  const updateChecking = updateCheckStatus === "checking";
  const updateStatusText = (() => {
    switch (updateCheckStatus) {
      case "checking":
        return t("update.checking");
      case "available":
        return inCall
          ? t("update.deferredInCall")
          : t("update.readyToInstall", { version: updateAvailableVersion ?? "" });
      case "upToDate":
        return t("update.upToDate", { version: updateCurrentVersion ?? "" });
      case "error":
        return t("update.checkFailed", { error: updateErrorMessage ?? "" });
      default:
        return t("update.checkNow");
    }
  })();

  const systemContactCount = contacts.filter((c) => c.source === "system").length;
  const googleContactCount = contacts.filter((c) => c.source === "google").length;

  return (
    <Box sx={{ height: "100%", overflow: "auto" }}>
      <Box sx={{ px: 2.5, pt: 2.5, pb: 1.5 }}>
        <Typography variant="h5" sx={{ fontWeight: 500 }}>
          {t("settings.title")}
        </Typography>
      </Box>

      <DataProtection />

      <Box sx={{ px: 1.5 }}>
        {/* Accounts section */}
        <Box
          sx={{
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            px: 1,
            mb: 1,
          }}
        >
          <Typography
            variant="overline"
            sx={{ color: "text.secondary", fontSize: "0.7rem" }}
          >
            {t("settings.accounts")}
          </Typography>
          <IconButton size="small" onClick={handleOpenAddDialog} aria-label={t("settings.addAccount", "Add account")}>
            <AddIcon sx={{ fontSize: 18 }} />
          </IconButton>
        </Box>

        {/* Account list - only show enabled accounts by default */}
        {accounts.filter(a => a.enabled).map((account) => {
          const isActive = account.id === activeAccountId;
          const status = getAccountStatus(account.id);

          return (
            <Box
              key={account.id}
              sx={{
                mx: 0.5,
                p: 1.5,
                borderRadius: "16px",
                bgcolor: isActive
                  ? alpha(theme.palette.primary.main, 0.08)
                  : "transparent",
                border: `1px solid ${
                  isActive
                    ? alpha(theme.palette.primary.main, 0.2)
                    : alpha(theme.palette.divider, 0.12)
                }`,
                mb: 1,
                cursor: "pointer",
                transition: "all 0.15s ease",
                "&:hover": {
                  bgcolor: isActive
                    ? alpha(theme.palette.primary.main, 0.12)
                    : alpha(theme.palette.action.hover, 0.04),
                },
              }}
              onClick={() => {
                if (isActive && (status === "error" || status === "unregistered")) {
                  handleReconnect(account.id);
                } else {
                  handleSwitchAccount(account.id);
                }
              }}
              onKeyDown={(e) => {
                if (e.key === "Enter" || e.key === " ") {
                  e.preventDefault();
                  if (isActive && (status === "error" || status === "unregistered")) {
                    handleReconnect(account.id);
                  } else {
                    handleSwitchAccount(account.id);
                  }
                }
              }}
              role="button"
              tabIndex={0}
              aria-label={account.displayName || account.username}
            >
              <Box sx={{ display: "flex", alignItems: "center", gap: 1.5 }}>
                {isActive ? (
                  <CheckCircleIcon
                    sx={{ color: "primary.main", fontSize: 20 }}
                  />
                ) : (
                  <RadioButtonUncheckedIcon
                    sx={{ color: "text.disabled", fontSize: 20 }}
                  />
                )}
                <AccountCircleIcon
                  sx={{
                    color: isActive ? "primary.main" : "text.secondary",
                    fontSize: 32,
                  }}
                />
                <Box sx={{ flex: 1, minWidth: 0 }}>
                  <Typography
                    variant="body2"
                    sx={{
                      fontWeight: isActive ? 600 : 500,
                      overflow: "hidden",
                      textOverflow: "ellipsis",
                      whiteSpace: "nowrap",
                    }}
                  >
                    {account.displayName}
                  </Typography>
                  <Typography
                    variant="caption"
                    sx={{ color: "text.secondary", display: "block", lineHeight: 1.3 }}
                  >
                    {/* Breaks only after the @ and before the transport, never inside the domain. */}
                    <Box component="span" sx={{ whiteSpace: "nowrap" }}>{account.username}@</Box>
                    <wbr />
                    <Box component="span" sx={{ whiteSpace: "nowrap" }}>{account.domain}</Box>{" "}
                    <Box component="span" sx={{ whiteSpace: "nowrap" }}>
                      · {account.transport.toUpperCase()}{account.port ? `:${account.port}` : " (SRV)"}
                    </Box>
                  </Typography>
                </Box>
                {isActive && (status === "error" || status === "unregistered") ? (
                  <Button
                    size="small"
                    variant="outlined"
                    color={status === "error" ? "error" : "primary"}
                    onClick={(e) => {
                      e.stopPropagation();
                      handleReconnect(account.id);
                    }}
                    sx={{
                      minWidth: "auto",
                      px: 1,
                      py: 0.25,
                      fontSize: "0.65rem",
                      borderRadius: "6px",
                    }}
                  >
                    {t("settings.reconnect")}
                  </Button>
                ) : (
                  <Box
                    sx={{
                      px: 0.75,
                      py: 0.25,
                      borderRadius: "6px",
                      bgcolor:
                        status === "registered"
                          ? alpha(theme.palette.success.main, 0.15)
                          : status === "registering" || status === "reconnecting"
                            ? alpha(theme.palette.warning.main, 0.15)
                            : status === "error"
                              ? alpha(theme.palette.error.main, 0.15)
                              : alpha(theme.palette.grey[500], 0.15),
                    }}
                  >
                    <Typography
                      variant="caption"
                      sx={{
                        fontWeight: 500,
                        fontSize: "0.6rem",
                        color:
                          status === "registered"
                            ? "success.main"
                            : status === "registering" || status === "reconnecting"
                              ? "warning.main"
                              : status === "error"
                                ? "error.main"
                                : "text.secondary",
                      }}
                    >
                      {status === "registered"
                        ? t("settings.online")
                        : status === "registering"
                          ? "..."
                          : status === "reconnecting"
                            ? t("settings.reconnect") + "..."
                            : status === "error"
                              ? t("settings.error")
                              : t("settings.offline")}
                    </Typography>
                  </Box>
                )}
                <IconButton
                  size="small"
                  onClick={(e) => handleOpenMenu(e, account.id)}
                  aria-label={t("settings.accountOptions")}
                  sx={{ ml: 0.5 }}
                >
                  <MoreVertIcon sx={{ fontSize: 18 }} />
                </IconButton>
              </Box>
            </Box>
          );
        })}

        <YourPhoto />

        {/* Disabled accounts section */}
        {accounts.filter(a => !a.enabled).length > 0 && (
          <>
            <Typography
              variant="overline"
              sx={{ color: "text.disabled", fontSize: "0.65rem", px: 1, mt: 1, display: "block" }}
            >
              {t("settings.disabled")}
            </Typography>
            {accounts.filter(a => !a.enabled).map((account) => (
              <Box
                key={account.id}
                sx={{
                  mx: 0.5,
                  p: 1.5,
                  borderRadius: "16px",
                  bgcolor: alpha(theme.palette.action.disabled, 0.04),
                  border: `1px solid ${alpha(theme.palette.divider, 0.08)}`,
                  mb: 1,
                  opacity: 0.6,
                }}
              >
                <Box sx={{ display: "flex", alignItems: "center", gap: 1.5 }}>
                  <RadioButtonUncheckedIcon
                    sx={{ color: "text.disabled", fontSize: 20 }}
                  />
                  <AccountCircleIcon
                    sx={{ color: "text.disabled", fontSize: 32 }}
                  />
                  <Box sx={{ flex: 1, minWidth: 0 }}>
                    <Typography
                      variant="body2"
                      sx={{
                        fontWeight: 500,
                        overflow: "hidden",
                        textOverflow: "ellipsis",
                        whiteSpace: "nowrap",
                        color: "text.disabled",
                      }}
                    >
                      {account.displayName}
                    </Typography>
                    <Typography
                      variant="caption"
                      sx={{ color: "text.disabled", display: "block", lineHeight: 1.3 }}
                    >
                      <Box component="span" sx={{ whiteSpace: "nowrap" }}>{account.username}@</Box>
                      <wbr />
                      <Box component="span" sx={{ whiteSpace: "nowrap" }}>{account.domain}</Box>
                    </Typography>
                  </Box>
                  <IconButton
                    size="small"
                    onClick={(e) => handleOpenMenu(e, account.id)}
                    aria-label={t("settings.accountOptions")}
                  >
                    <MoreVertIcon sx={{ fontSize: 18 }} />
                  </IconButton>
                </Box>
              </Box>
            ))}
          </>
        )}

        {/* Account context menu */}
        <Menu
          anchorEl={menuAnchor}
          open={Boolean(menuAnchor)}
          onClose={handleCloseMenu}
          anchorOrigin={{ vertical: "bottom", horizontal: "right" }}
          transformOrigin={{ vertical: "top", horizontal: "right" }}
          slotProps={{
            paper: { sx: { borderRadius: "12px", minWidth: 160 } },
          }}
        >
          <MenuItem
            onClick={() => {
              const account = accounts.find(a => a.id === menuAccountId);
              if (account) handleOpenEditDialog(account);
              handleCloseMenu();
            }}
          >
            <ListItemIcon><EditIcon fontSize="small" /></ListItemIcon>
            <ListItemText>{t("settings.edit")}</ListItemText>
          </MenuItem>
          <MenuItem onClick={() => menuAccountId && handleToggleAccountEnabled(menuAccountId)}>
            <ListItemIcon>
              <PowerSettingsNewIcon fontSize="small" />
            </ListItemIcon>
            <ListItemText>
              {accounts.find(a => a.id === menuAccountId)?.enabled ? t("settings.disable") : t("settings.enable")}
            </ListItemText>
          </MenuItem>
          <Divider />
          <MenuItem
            onClick={() => {
              if (menuAccountId) handleDeleteAccount(menuAccountId);
              handleCloseMenu();
            }}
            sx={{ color: "error.main" }}
          >
            <ListItemIcon><DeleteIcon fontSize="small" sx={{ color: "error.main" }} /></ListItemIcon>
            <ListItemText>{t("settings.delete")}</ListItemText>
          </MenuItem>
        </Menu>

        {accounts.length === 0 && (
          <Box sx={{ textAlign: "center", py: 3 }}>
            <Typography variant="body2" sx={{ color: "text.secondary" }}>
              {t("settings.noAccounts")}
            </Typography>
            <Button
              size="small"
              startIcon={<AddIcon />}
              onClick={handleOpenAddDialog}
              sx={{ mt: 1 }}
            >
              {t("settings.addAccount")}
            </Button>
          </Box>
        )}


        <Divider sx={{ my: 1.5, opacity: 0.15 }} />

        {/* Preferences */}
        <List disablePadding>
          <ListItemButton
            onClick={switchTheme}
            sx={{ borderRadius: "16px", mb: 0.5 }}
          >
            <ListItemIcon sx={{ minWidth: 40 }}>
              <DarkModeIcon sx={{ fontSize: 20 }} />
            </ListItemIcon>
            <ListItemText
              primary={t("settings.darkMode")}
              slotProps={{
                primary: { sx: { fontSize: "0.9rem" } },
              }}
            />
            <Switch
              edge="end"
              checked={wantDark}
              onChange={switchTheme}
              // The row toggles on click too; a click on the switch must not
              // reach it, or the mode flips twice and lands where it started.
              onClick={(e) => e.stopPropagation()}
              size="small"
            />
          </ListItemButton>
          
          <ListItemButton
            sx={{ borderRadius: "16px", mb: 0.5 }}
            onClick={() => setDirectSipEnabled(!directSipEnabled)}
          >
            <ListItemIcon sx={{ minWidth: 40 }}>
              <PublicIcon sx={{ fontSize: 20 }} />
            </ListItemIcon>
            <ListItemText
              primary={t("settings.directSip")}
              secondary={t("settings.directSipHint")}
              slotProps={{
                primary: { sx: { fontSize: "0.9rem" } },
                secondary: { sx: { fontSize: "0.78rem" } },
              }}
            />
            <Switch
              edge="end"
              size="small"
              checked={directSipEnabled}
              slotProps={{ input: { "aria-label": t("settings.directSip") } }}
              onClick={(e) => e.stopPropagation()}
              onChange={(e) => setDirectSipEnabled(e.target.checked)}
            />
          </ListItemButton>

          <ListItemButton
            sx={{ borderRadius: "16px", mb: 0.5 }}
            onClick={() => setVideoEnabled(!videoEnabled)}
          >
            <ListItemIcon sx={{ minWidth: 40 }}>
              <VideocamOutlinedIcon sx={{ fontSize: 20 }} />
            </ListItemIcon>
            <ListItemText
              primary={t("video.setting")}
              secondary={t(videoEnabled && videoFeature === "unavailable" ? "video.unavailable" : "video.hint")}
              slotProps={{
                primary: { sx: { fontSize: "0.9rem" } },
                secondary: { sx: { fontSize: "0.78rem" } },
              }}
            />
            <Switch
              edge="end"
              size="small"
              checked={videoEnabled}
              slotProps={{ input: { "aria-label": t("video.setting") } }}
              onClick={(e) => e.stopPropagation()}
              onChange={(e) => setVideoEnabled(e.target.checked)}
            />
          </ListItemButton>

          {/* Language selector */}
          <ListItemButton
            sx={{ borderRadius: "16px", mb: 0.5 }}
          >
            <ListItemIcon sx={{ minWidth: 40 }}>
              <LanguageIcon sx={{ fontSize: 20 }} />
            </ListItemIcon>
            <ListItemText
              primary={t("settings.language")}
              slotProps={{
                primary: { sx: { fontSize: "0.9rem" } },
              }}
            />
            <Select
              value={selectedLanguage}
              onChange={(e) => handleLanguageChange(e.target.value)}
              size="small"
              variant="outlined"
              sx={{
                minWidth: 120,
                "& .MuiOutlinedInput-notchedOutline": { border: "none" },
                "& .MuiSelect-select": { py: 0.5, fontSize: "0.85rem" },
              }}
            >
              {supportedLanguages.map((lang) => (
                <MenuItem key={lang.code} value={lang.code}>
                  {lang.nativeName}
                </MenuItem>
              ))}
            </Select>
          </ListItemButton>

          {/* Audio devices section */}
          <ListItemButton
            onClick={handleToggleAudioSettings}
            sx={{ borderRadius: "16px", mb: 0.5 }}
          >
            <ListItemIcon sx={{ minWidth: 40 }}>
              <VolumeUpIcon sx={{ fontSize: 20 }} />
            </ListItemIcon>
            <ListItemText
              primary={t("settings.audioDevices")}
              secondary={audioDevices ? t("settings.inputsOutputs", { inputs: audioDevices.inputDevices.length, outputs: audioDevices.outputDevices.length }) : t("common.loading")}
              slotProps={{
                primary: { sx: { fontSize: "0.9rem" } },
                secondary: { sx: { fontSize: "0.7rem" } },
              }}
            />
            {showAudioSettings ? <ExpandLessIcon sx={{ fontSize: 20 }} /> : <ExpandMoreIcon sx={{ fontSize: 20 }} />}
          </ListItemButton>

          <Collapse in={showAudioSettings}>
            <Box sx={{ px: 2, pb: 2 }}>
              {audioDevices && (
                <>
                  <Box sx={{ display: "flex", gap: 1, alignItems: "flex-end", mb: 2 }}>
                    <FormControl fullWidth size="small">
                      <InputLabel>{t("settings.microphone")}</InputLabel>
                      <Select
                        value={selectedInputDevice}
                        label={t("settings.microphone")}
                        onChange={(e) => {
                          const val = e.target.value;
                          setSelectedInputDeviceLocal(val);
                          storeSetInputDevice(val);
                          invoke("set_audio_devices", {
                            inputDevice: val === "default" ? null : val,
                            outputDevice: selectedOutputDevice === "default" ? null : selectedOutputDevice,
                          }).catch(() => {});
                          // Restart mic test with new device if testing
                          if (micTesting) {
                            invoke("stop_audio_test").then(() =>
                              invoke("start_audio_test", {
                                deviceName: val === "default" ? null : val,
                              })
                            ).catch(() => {});
                          }
                        }}
                        startAdornment={<MicIcon sx={{ fontSize: 18, mr: 1, color: "text.secondary" }} />}
                        sx={{ borderRadius: "12px" }}
                      >
                        {audioDevices.inputDevices.map((device) => (
                          <MenuItem key={device.name} value={device.name}>
                            {device.name} {device.isDefault && t("settings.default")}
                          </MenuItem>
                        ))}
                      </Select>
                    </FormControl>
                    <Button
                      size="small"
                      variant={micTesting ? "contained" : "outlined"}
                      color={micTesting ? "error" : "primary"}
                      onClick={handleToggleMicTest}
                      sx={{
                        minWidth: 64,
                        borderRadius: "10px",
                        height: 40,
                        textTransform: "none",
                        fontSize: "0.8rem",
                        flexShrink: 0,
                      }}
                    >
                      {micTesting ? t("common.stop") : t("common.test")}
                    </Button>
                  </Box>

                  {micTesting && (
                    <Box sx={{ mb: 2 }}>
                      <AudioLevelMeter compact />
                    </Box>
                  )}

                  <Box sx={{ display: "flex", gap: 1, alignItems: "flex-end" }}>
                    <FormControl fullWidth size="small">
                      <InputLabel>{t("settings.speaker")}</InputLabel>
                      <Select
                        value={selectedOutputDevice}
                        label={t("settings.speaker")}
                        onChange={(e) => {
                          const val = e.target.value;
                          setSelectedOutputDeviceLocal(val);
                          storeSetOutputDevice(val);
                          invoke("set_audio_devices", {
                            inputDevice: selectedInputDevice === "default" ? null : selectedInputDevice,
                            outputDevice: val === "default" ? null : val,
                          }).catch(() => {});
                        }}
                        startAdornment={<VolumeUpIcon sx={{ fontSize: 18, mr: 1, color: "text.secondary" }} />}
                        sx={{ borderRadius: "12px" }}
                      >
                        {audioDevices.outputDevices.map((device) => (
                          <MenuItem key={device.name} value={device.name}>
                            {device.name} {device.isDefault && t("settings.default")}
                          </MenuItem>
                        ))}
                      </Select>
                    </FormControl>
                    <Button
                      size="small"
                      variant="outlined"
                      onClick={handlePlayTestTone}
                      disabled={tonePlaying}
                      sx={{
                        minWidth: 64,
                        borderRadius: "10px",
                        height: 40,
                        textTransform: "none",
                        fontSize: "0.8rem",
                        flexShrink: 0,
                      }}
                    >
                      {tonePlaying ? "..." : t("common.test")}
                    </Button>
                  </Box>

                  <Divider sx={{ my: 2 }} />

                  {([
                    ["echoCancellation", "settings.echoCancellation", "settings.echoCancellationHint"],
                    ["noiseSuppression", "settings.noiseSuppression", "settings.noiseSuppressionHint"],
                    ["gainControl", "settings.gainControl", "settings.gainControlHint"],
                  ] as const).map(([key, label, hint]) => (
                    <Box
                      key={key}
                      sx={{
                        display: "flex",
                        alignItems: "center",
                        justifyContent: "space-between",
                        py: 0.5,
                      }}
                    >
                      <Box sx={{ pr: 2 }}>
                        <Typography variant="body2">{t(label)}</Typography>
                        <Typography variant="caption" sx={{ color: "text.secondary" }}>
                          {t(hint)}
                        </Typography>
                      </Box>
                      <Switch
                        size="small"
                        checked={voiceProcessing[key] && voiceSupported}
                        disabled={!voiceSupported}
                        onChange={(e) =>
                          handleVoiceProcessingChange(key, e.target.checked)
                        }
                      />
                    </Box>
                  ))}

                  {/* Say what is actually happening rather than implying the
                      switches above are always in effect. */}
                  {!voiceSupported && (
                    <Typography variant="caption" sx={{ display: "block", mt: 1, color: "warning.main" }}>
                      {t("settings.voiceProcessingUnavailable")}
                    </Typography>
                  )}
                  {voiceSupported && voiceStatus?.activeOnCall === false && voiceProcessing.echoCancellation && (
                    <Typography variant="caption" sx={{ display: "block", mt: 1, color: "warning.main" }}>
                      {t("settings.voiceProcessingInactive")}
                    </Typography>
                  )}
                  {voiceSupported && (
                    <Typography variant="caption" sx={{ display: "block", mt: 1, color: "text.secondary" }}>
                      {t("settings.voiceProcessingNote")}
                    </Typography>
                  )}

                  <Typography variant="caption" sx={{ display: "block", mt: 1.5, color: "text.secondary" }}>
                    {t("settings.audioNote")}
                  </Typography>
                </>
              )}
              {!audioDevices && (
                <Typography variant="body2" sx={{ color: "text.secondary", textAlign: "center", py: 2 }}>
                  {t("settings.loadingAudio")}
                </Typography>
              )}
            </Box>
          </Collapse>

          {/* Contacts sync section */}
          <ListItemButton
            onClick={() => setShowContactsSettings(!showContactsSettings)}
            sx={{ borderRadius: "16px", mb: 0.5 }}
          >
            <ListItemIcon sx={{ minWidth: 40 }}>
              <ContactsIcon sx={{ fontSize: 20 }} />
            </ListItemIcon>
            <ListItemText
              primary={t("settings.contactsSync")}
              secondary={t("settings.syncedContacts", { count: systemContactCount + googleContactCount })}
              slotProps={{
                primary: { sx: { fontSize: "0.9rem" } },
                secondary: { sx: { fontSize: "0.7rem" } },
              }}
            />
            {showContactsSettings ? <ExpandLessIcon sx={{ fontSize: 20 }} /> : <ExpandMoreIcon sx={{ fontSize: 20 }} />}
          </ListItemButton>

          <Collapse in={showContactsSettings}>
            <Box sx={{ px: 2, pb: 2 }}>
              <AppLockSetting />

              {/* System Contacts (macOS only for now) */}
              <Box
                sx={{
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "space-between",
                  py: 1,
                }}
              >
                <Box sx={{ display: "flex", alignItems: "center", gap: 1.5 }}>
                  <PhoneIphoneIcon sx={{ fontSize: 20, color: "text.secondary" }} />
                  <Box>
                    <Typography variant="body2">{t("settings.systemContacts")}</Typography>
                    <Typography variant="caption" sx={{ color: "text.secondary" }}>
                      {systemContactsEnabled
                        ? t("settings.contactsSyncStatus", { count: systemContactCount, date: formatLastSync(systemLastSync) })
                        : t("settings.importFromDevice")}
                    </Typography>
                  </Box>
                </Box>
                <Box sx={{ display: "flex", alignItems: "center", gap: 1 }}>
                  {systemContactsEnabled && (
                    <IconButton
                      size="small"
                      onClick={handleSyncSystemContacts}
                      disabled={syncingSystemContacts}
                      aria-label={t("settings.syncNow")}
                    >
                      {syncingSystemContacts ? (
                        <CircularProgress size={18} />
                      ) : (
                        <SyncIcon sx={{ fontSize: 18 }} />
                      )}
                    </IconButton>
                  )}
                  <Switch
                    checked={systemContactsEnabled}
                    onChange={(e) => handleToggleSystemContacts(e.target.checked)}
                    size="small"
                    disabled={syncingSystemContacts}
                  />
                </Box>
              </Box>
              {systemContactsError && (
                <Box sx={{ display: "flex", alignItems: "center", flexWrap: "wrap", gap: 1, pb: 1 }}>
                  <Typography variant="caption" sx={{ color: "error.main" }}>
                    {systemContactsError.message}
                  </Typography>
                  {systemContactsError.denied && (
                    <Button size="small" variant="text" onClick={() => void openContactsPrivacySettings()}>
                      {t("settings.openSystemSettings")}
                    </Button>
                  )}
                </Box>
              )}

              {/* Google Contacts (placeholder - requires OAuth setup) */}
              <Box
                sx={{
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "space-between",
                  py: 1,
                  opacity: 0.5,
                }}
              >
                <Box sx={{ display: "flex", alignItems: "center", gap: 1.5 }}>
                  <CloudIcon sx={{ fontSize: 20, color: "text.secondary" }} />
                  <Box>
                    <Typography variant="body2">{t("settings.googleContacts")}</Typography>
                    <Typography variant="caption" sx={{ color: "text.secondary" }}>
                      {googleConnected
                        ? t("settings.contactsSyncStatus", { count: googleContactCount, date: formatLastSync(googleLastSync) })
                        : t("settings.googleComingSoon")}
                    </Typography>
                  </Box>
                </Box>
                <Switch
                  checked={googleConnected}
                  disabled
                  size="small"
                />
              </Box>

              <Typography variant="caption" sx={{ display: "block", mt: 1, color: "text.disabled" }}>
                {t("settings.contactsSyncNote")}
              </Typography>
            </Box>
          </Collapse>

          {/* Moving calls between devices */}
          <CallHandoff />

          {/* Headset buttons and OS Focus; off by default */}
          <Ergonomics />

          {/* On-device transcription */}
          <ListItemButton
            onClick={() => setShowTranscription(!showTranscription)}
            sx={{ borderRadius: "16px", mb: 0.5 }}
          >
            <ListItemIcon sx={{ minWidth: 40 }}>
              <RecordVoiceOverIcon sx={{ fontSize: 20 }} />
            </ListItemIcon>
            <ListItemText
              primary={t("transcription.autoTitle")}
              secondary={t("transcription.intro")}
              slotProps={{
                primary: { sx: { fontSize: "0.9rem" } },
                secondary: { sx: { fontSize: "0.7rem" } },
              }}
            />
            {showTranscription ? <ExpandLessIcon sx={{ fontSize: 20 }} /> : <ExpandMoreIcon sx={{ fontSize: 20 }} />}
          </ListItemButton>

          {/* mountOnEnter: opening the panel is what probes for AI support and
              lists models, so it must not run on every Settings render. */}
          <Collapse in={showTranscription} mountOnEnter unmountOnExit>
            <Box sx={{ px: 2, pb: 2 }}>
              <Transcription />
              <LiveCaptions />
            </Box>
          </Collapse>

          {/* Recordings */}
          <ListItemButton
            onClick={() => openRecordingsFolder().catch(() => {})}
            sx={{ borderRadius: "16px", mb: 0.5 }}
          >
            <ListItemIcon sx={{ minWidth: 40 }}>
              <FiberManualRecordIcon sx={{ fontSize: 20, color: "error.main" }} />
            </ListItemIcon>
            <ListItemText
              primary={t("settings.callRecordings")}
              secondary={recordingsDir ? t("settings.savedTo", { path: recordingsDir.split("/").slice(-2).join("/") }) : t("common.loading")}
              slotProps={{
                primary: { sx: { fontSize: "0.9rem" } },
                secondary: { noWrap: true, sx: { fontSize: "0.7rem" } },
              }}
            />
            <FolderOpenIcon sx={{ fontSize: 20, color: "text.secondary" }} />
          </ListItemButton>

          {/* Software updates */}
          <ListItemButton
            onClick={() => void checkForUpdate(true)}
            disabled={updateChecking}
            sx={{ borderRadius: "16px", mb: 0.5 }}
          >
            <ListItemIcon sx={{ minWidth: 40 }}>
              {updateChecking ? (
                <CircularProgress size={18} />
              ) : (
                <SystemUpdateAltIcon sx={{ fontSize: 20 }} />
              )}
            </ListItemIcon>
            <ListItemText
              primary={t("update.checkForUpdates")}
              secondary={updateStatusText}
              slotProps={{
                primary: { sx: { fontSize: "0.9rem" } },
                secondary: {
                  sx: {
                    fontSize: "0.7rem",
                    ...(updateCheckStatus === "error" ? { color: "error.main" } : {}),
                  },
                },
              }}
            />
          </ListItemButton>
        </List>

        <Divider sx={{ my: 1.5, opacity: 0.15 }} />

        {/* Sign out all */}
        <List disablePadding>
          <ListItemButton
            onClick={handleSignOutAll}
            sx={{ borderRadius: "16px", mb: 0.5 }}
          >
            <ListItemIcon sx={{ minWidth: 40 }}>
              <LogoutIcon sx={{ fontSize: 20, color: "error.main" }} />
            </ListItemIcon>
            <ListItemText
              primary={t("settings.signOutAll")}
              slotProps={{
                primary: {
                  color: "error.main",
                  sx: { fontSize: "0.9rem" },
                },
              }}
            />
          </ListItemButton>
        </List>

        {/* Developer tools */}
        <List disablePadding>
          <ListItemButton
            onClick={() => invoke("open_debug_window").catch(() => {})}
            sx={{ borderRadius: "16px", mb: 0.5 }}
          >
            <ListItemIcon sx={{ minWidth: 40 }}>
              <BugReportOutlinedIcon sx={{ fontSize: 20 }} />
            </ListItemIcon>
            <ListItemText
              primary={t("settings.developerDiagnostics")}
              secondary={t("settings.sipTraceRtp")}
              slotProps={{
                primary: { sx: { fontSize: "0.9rem" } },
                secondary: { sx: { fontSize: "0.7rem" } },
              }}
            />
          </ListItemButton>

          {/* Assistants (MCP) */}
          <ListItemButton
            onClick={() => setShowAssistants((v) => !v)}
            sx={{ borderRadius: "16px", mb: 0.5 }}
          >
            <ListItemIcon sx={{ minWidth: 40 }}>
              <SmartToyOutlinedIcon sx={{ fontSize: 20 }} />
            </ListItemIcon>
            <ListItemText
              primary={t("mcp.title")}
              secondary={t("mcp.subtitle")}
              slotProps={{
                primary: { sx: { fontSize: "0.9rem" } },
                secondary: { sx: { fontSize: "0.7rem" } },
              }}
            />
            {showAssistants ? <ExpandLessIcon sx={{ fontSize: 20 }} /> : <ExpandMoreIcon sx={{ fontSize: 20 }} />}
          </ListItemButton>

          {/* mountOnEnter: opening the panel is what reads the config and the
              token, so it must not happen on every Settings render. */}
          <Collapse in={showAssistants} mountOnEnter unmountOnExit>
            <Box sx={{ px: 2, pb: 2 }}>
              <Assistants />
            </Box>
          </Collapse>
        </List>

        <Divider sx={{ my: 1.5, opacity: 0.15 }} />

        {/* About */}
        <List disablePadding>
          <ListItemButton
            onClick={openAbout}
            sx={{ borderRadius: "16px", mb: 0.5 }}
          >
            <ListItemIcon sx={{ minWidth: 40 }}>
              <InfoOutlinedIcon sx={{ fontSize: 20 }} />
            </ListItemIcon>
            <ListItemText
              primary={t("about.title")}
              secondary={appVersion ? t("about.version", { version: appVersion }) : t("settings.aboutLicense")}
              slotProps={{
                primary: { sx: { fontSize: "0.9rem" } },
                secondary: { sx: { fontSize: "0.7rem" } },
              }}
            />
          </ListItemButton>
        </List>
      </Box>

      {/* Add/Edit Account Dialog */}
      <Dialog
        open={dialogOpen}
        onClose={handleCloseDialog}
        maxWidth="xs"
        fullWidth
        slotProps={{
          paper: { sx: { borderRadius: "20px" } },
        }}
      >
        <DialogTitle>
          {editingAccount ? t("settings.editAccount") : t("settings.addAccount")}
        </DialogTitle>
        <DialogContent>
          <Box
            sx={{ display: "flex", flexDirection: "column", gap: 2, pt: 1 }}
          >
            <TextField
              label={t("wizard.server")}
              size="small"
              value={form.server}
              onChange={(e) => update("server", e.target.value)}
              placeholder={t("wizard.serverPlaceholder")}
              autoFocus={!editingAccount}
              sx={inputSx}
            />
            <TextField
              label={t("wizard.username")}
              size="small"
              value={form.username}
              onChange={(e) => update("username", e.target.value)}
              placeholder={t("wizard.usernamePlaceholder")}
              sx={inputSx}
            />
            <TextField
              label={t("wizard.password")}
              size="small"
              type={showPassword ? "text" : "password"}
              value={form.password}
              onChange={(e) => update("password", e.target.value)}
              sx={inputSx}
              slotProps={{
                input: {
                  endAdornment: (
                    <InputAdornment position="end">
                      <IconButton
                        size="small"
                        onClick={() => setShowPassword(!showPassword)}
                        edge="end"
                        aria-label={showPassword ? t("settings.hidePassword") : t("settings.showPassword")}
                      >
                        {showPassword ? <VisibilityOffIcon fontSize="small" /> : <VisibilityIcon fontSize="small" />}
                      </IconButton>
                    </InputAdornment>
                  ),
                },
              }}
            />

            <Button
              size="small"
              onClick={() => setShowAdvancedInDialog(!showAdvancedInDialog)}
              endIcon={
                showAdvancedInDialog ? <ExpandLessIcon /> : <ExpandMoreIcon />
              }
              sx={{
                alignSelf: "flex-start",
                color: "text.secondary",
                textTransform: "none",
                fontSize: "0.8rem",
              }}
            >
              {t("wizard.advancedOptions")}
            </Button>

            <Collapse in={showAdvancedInDialog}>
              <Box
                sx={{ display: "flex", flexDirection: "column", gap: 2 }}
              >
                <TextField
                  label={t("wizard.displayName")}
                  size="small"
                  value={form.displayName}
                  onChange={(e) => update("displayName", e.target.value)}
                  placeholder={t("wizard.displayNamePlaceholder")}
                  sx={inputSx}
                />
                <TextField
                  label={t("wizard.authUsername")}
                  size="small"
                  value={form.authUsername}
                  onChange={(e) => update("authUsername", e.target.value)}
                  placeholder={t("wizard.authUsernamePlaceholder")}
                  sx={inputSx}
                />
                <TextField
                  label={t("wizard.authRealm")}
                  size="small"
                  value={form.authRealm}
                  onChange={(e) => update("authRealm", e.target.value)}
                  placeholder={t("wizard.authRealmPlaceholder")}
                  helperText={t("wizard.authRealmHelper")}
                  sx={inputSx}
                />
                <Box sx={{ display: "flex", gap: 1.5 }}>
                  <TextField
                    label={t("wizard.transport")}
                    size="small"
                    select
                    value={form.transport}
                    onChange={(e) => update("transport", e.target.value)}
                    sx={{ ...inputSx, flex: 1 }}
                  >
                    {transports.map((transport) => (
                      <MenuItem key={transport.value} value={transport.value}>
                        {t(transport.labelKey)}
                      </MenuItem>
                    ))}
                  </TextField>
                  <TextField
                    label={t("wizard.port")}
                    size="small"
                    type="number"
                    value={form.port === 0 ? "" : form.port}
                    placeholder={t("wizard.portSrv")}
                    slotProps={{ inputLabel: { shrink: true } }}
                    onChange={(e) => update("port", clampPort(e.target.value))}
                    sx={{ ...inputSx, width: 120 }}
                  />
                </Box>
                <TextField
                  label={t("wizard.registrar")}
                  size="small"
                  value={form.registrar}
                  onChange={(e) => update("registrar", e.target.value)}
                  placeholder={t("wizard.registrarPlaceholder")}
                  sx={inputSx}
                />
                <TextField
                  label={t("wizard.outboundProxy")}
                  size="small"
                  value={form.outboundProxy}
                  onChange={(e) => update("outboundProxy", e.target.value)}
                  placeholder={t("wizard.outboundProxyPlaceholder")}
                  sx={inputSx}
                />
                <TextField
                  label={t("settings.pbxApiUrl")}
                  size="small"
                  value={form.pbxApiUrl}
                  onChange={(e) => update("pbxApiUrl", e.target.value)}
                  placeholder="https://"
                  helperText={t("settings.pbxApiUrlHelper")}
                  sx={inputSx}
                />
                <Box sx={{ display: "flex", alignItems: "center", justifyContent: "space-between", mt: 1 }}>
                  <Typography variant="body2" sx={{ color: "text.secondary" }}>
                    {t("settings.autoRecord")}
                  </Typography>
                  <Switch
                    checked={form.autoRecord}
                    onChange={(e) => setForm(f => ({ ...f, autoRecord: e.target.checked }))}
                    size="small"
                  />
                </Box>
                <Typography variant="caption" sx={{ color: "text.disabled", mt: -0.5 }}>
                  {t("settings.autoRecordNote")}
                </Typography>

                <Box sx={{ display: "flex", alignItems: "center", justifyContent: "space-between", mt: 1 }}>
                  <Typography variant="body2" sx={{ color: "text.secondary" }}>
                    {t("settings.recordingTone")}
                  </Typography>
                  <Switch
                    checked={form.recordingTone}
                    onChange={(e) => setForm(f => ({ ...f, recordingTone: e.target.checked }))}
                    size="small"
                  />
                </Box>
                <Typography variant="caption" sx={{ color: "text.disabled", mt: -0.5 }}>
                  {t("settings.recordingToneNote")}
                </Typography>
                {form.recordingTone && (
                  <>
                    <Box sx={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
                      <Typography variant="body2" sx={{ color: "text.secondary" }}>
                        {t("settings.recordingToneRepeat")}
                      </Typography>
                      <Switch
                        checked={form.recordingToneRepeatSecs > 0}
                        onChange={(e) => setForm(f => ({ ...f, ...withRepeat(f, e.target.checked) }))}
                        size="small"
                      />
                    </Box>
                    {form.recordingToneRepeatSecs > 0 && (
                      <Box sx={{ display: "flex", gap: 1 }}>
                        {REPEAT_CHOICES.map((secs) => (
                          <Chip
                            key={secs}
                            label={t("settings.recordingToneEvery", { secs })}
                            size="small"
                            onClick={() => setForm(f => ({ ...f, ...withRepeatSecs(f, secs) }))}
                            color={form.recordingToneRepeatSecs === secs ? "primary" : "default"}
                            variant={form.recordingToneRepeatSecs === secs ? "filled" : "outlined"}
                            sx={{ borderRadius: "8px", cursor: "pointer" }}
                          />
                        ))}
                      </Box>
                    )}
                  </>
                )}

                <Box sx={{ display: "flex", alignItems: "center", justifyContent: "space-between", mt: 1 }}>
                  <Typography variant="body2" sx={{ color: "text.secondary" }}>
                    {t("settings.callerVerification")}
                  </Typography>
                  <Switch
                    checked={form.showCallerVerification}
                    onChange={(e) => setForm(f => ({ ...f, showCallerVerification: e.target.checked }))}
                    size="small"
                  />
                </Box>
                <Typography variant="caption" sx={{ color: "text.disabled", mt: -0.5 }}>
                  {t("settings.callerVerificationNote")}
                </Typography>

                {/* Dialing Rules */}
                <Divider sx={{ my: 1.5 }} />
                <Typography variant="subtitle2" sx={{ fontWeight: 600, mb: 0.5 }}>
                  {t("settings.dialingRules")}
                </Typography>
                <Typography variant="caption" sx={{ color: "text.disabled", mb: 1, display: "block" }}>
                  {t("settings.dialingRulesNote")}
                </Typography>

                <Box sx={{ display: "flex", alignItems: "center", justifyContent: "space-between", mt: 0.5 }}>
                  <Typography variant="body2" sx={{ color: "text.secondary" }}>
                    {t("settings.autoCountryCode")}
                  </Typography>
                  <Switch
                    checked={form.autoCountryCode}
                    onChange={(e) => setForm(f => ({ ...f, autoCountryCode: e.target.checked }))}
                    size="small"
                  />
                </Box>
                <Typography variant="caption" sx={{ color: "text.disabled", mt: -0.5, mb: 1 }}>
                  {t("settings.autoCountryCodeNote")}
                </Typography>

                <Box sx={{ display: "flex", gap: 1.5, mt: 0.5 }}>
                  <TextField
                    label={t("settings.stripPrefix")}
                    size="small"
                    value={form.stripPrefix}
                    onChange={(e) => update("stripPrefix", e.target.value)}
                    placeholder={t("settings.stripPrefixPlaceholder")}
                    helperText={t("settings.stripPrefixHelper")}
                    sx={{ ...inputSx, flex: 1 }}
                  />
                  <TextField
                    label={t("settings.prependPrefix")}
                    size="small"
                    value={form.prependPrefix}
                    onChange={(e) => update("prependPrefix", e.target.value)}
                    placeholder={t("settings.prependPrefixPlaceholder")}
                    helperText={t("settings.prependPrefixHelper")}
                    sx={{ ...inputSx, flex: 1 }}
                  />
                </Box>

                {/* SRTP Mode */}
                <Box sx={{ mt: 2 }}>
                  <Typography variant="body2" sx={{ color: "text.secondary", mb: 1 }}>
                    {t("settings.srtpMode")}
                  </Typography>
                  <Box sx={{ display: "flex", gap: 1 }}>
                    {(["disabled", "sdes", "sdes-required"] as const).map((mode) => (
                      <Chip
                        key={mode}
                        label={t(`settings.srtp.${mode}`)}
                        size="small"
                        onClick={() => setForm(f => ({ ...f, srtpMode: mode }))}
                        color={form.srtpMode === mode ? "primary" : "default"}
                        variant={form.srtpMode === mode ? "filled" : "outlined"}
                        sx={{
                          borderRadius: "8px",
                          cursor: "pointer",
                        }}
                      />
                    ))}
                  </Box>
                  <Typography variant="caption" sx={{ color: "text.disabled", mt: 0.5, display: "block" }}>
                    {t("settings.srtpModeNote")}
                  </Typography>
                  {form.srtpMode === "sdes-required" && (
                    <Typography variant="caption" sx={{ color: "text.secondary", mt: 0.5, display: "block" }}>
                      {t("settings.srtpRequiredNote")}
                    </Typography>
                  )}
                  {/* SDES keys ride in the signalling: without TLS they are readable. */}
                  {sdesKeysExposed(form.srtpMode, form.transport) && (
                    <Typography
                      variant="caption"
                      role="alert"
                      sx={{ color: "warning.main", mt: 0.5, display: "block" }}
                    >
                      {t("settings.srtpNoTlsWarning")}
                    </Typography>
                  )}
                  {/* A hint only: switching to TLS never changes SRTP by itself. */}
                  {form.transport === "tls" && form.srtpMode === "disabled" && (
                    <Typography variant="caption" sx={{ color: "text.secondary", mt: 0.5, display: "block" }}>
                      {t("settings.srtpTlsHint")}
                    </Typography>
                  )}
                </Box>

                {/* Codec Priority Section */}
                <Divider sx={{ my: 1.5 }} />
                <Typography variant="subtitle2" sx={{ fontWeight: 600, mb: 1 }}>
                  {t("settings.codecPriority")}
                </Typography>
                <Typography variant="caption" sx={{ color: "text.disabled", mb: 1.5, display: "block" }}>
                  {t("settings.codecPriorityNote")}
                </Typography>
                <Box sx={{ display: "flex", flexDirection: "column", gap: 0.5 }}>
                  {form.codecs
                    .slice()
                    .sort((a, b) => a.priority - b.priority)
                    .map((codecConfig, index) => {
                      const info = CODEC_INFO[codecConfig.codec];
                      return (
                        <Box
                          key={codecConfig.codec}
                          sx={{
                            display: "flex",
                            alignItems: "center",
                            gap: 1,
                            p: 1,
                            borderRadius: "8px",
                            bgcolor: codecConfig.enabled
                              ? alpha(theme.palette.primary.main, 0.08)
                              : alpha(theme.palette.grey[500], 0.08),
                            border: "1px solid",
                            borderColor: codecConfig.enabled
                              ? alpha(theme.palette.primary.main, 0.2)
                              : "transparent",
                            opacity: codecConfig.enabled ? 1 : 0.6,
                          }}
                        >
                          <Box sx={{ display: "flex", flexDirection: "column", mr: 0.5 }}>
                            <IconButton
                              size="small"
                              disabled={index === 0}
                              aria-label={t("settings.moveUp")}
                              onClick={() => {
                                setForm((f) => {
                                  const newCodecs = [...f.codecs];
                                  const thisIdx = newCodecs.findIndex(c => c.codec === codecConfig.codec);
                                  const prevIdx = newCodecs.findIndex(c => c.priority === codecConfig.priority - 1);
                                  if (thisIdx >= 0 && prevIdx >= 0) {
                                    const thisPriority = newCodecs[thisIdx].priority;
                                    newCodecs[thisIdx] = { ...newCodecs[thisIdx], priority: newCodecs[prevIdx].priority };
                                    newCodecs[prevIdx] = { ...newCodecs[prevIdx], priority: thisPriority };
                                  }
                                  return { ...f, codecs: newCodecs };
                                });
                              }}
                              sx={{ p: 0.25 }}
                            >
                              <ArrowUpwardIcon sx={{ fontSize: 14 }} />
                            </IconButton>
                            <IconButton
                              size="small"
                              disabled={index === form.codecs.length - 1}
                              aria-label={t("settings.moveDown")}
                              onClick={() => {
                                setForm((f) => {
                                  const newCodecs = [...f.codecs];
                                  const thisIdx = newCodecs.findIndex(c => c.codec === codecConfig.codec);
                                  const nextIdx = newCodecs.findIndex(c => c.priority === codecConfig.priority + 1);
                                  if (thisIdx >= 0 && nextIdx >= 0) {
                                    const thisPriority = newCodecs[thisIdx].priority;
                                    newCodecs[thisIdx] = { ...newCodecs[thisIdx], priority: newCodecs[nextIdx].priority };
                                    newCodecs[nextIdx] = { ...newCodecs[nextIdx], priority: thisPriority };
                                  }
                                  return { ...f, codecs: newCodecs };
                                });
                              }}
                              sx={{ p: 0.25 }}
                            >
                              <ArrowDownwardIcon sx={{ fontSize: 14 }} />
                            </IconButton>
                          </Box>
                          <Box sx={{ flex: 1 }}>
                            <Typography variant="body2" sx={{ fontWeight: 500 }}>
                              {info.name}
                            </Typography>
                            <Typography variant="caption" sx={{ color: "text.secondary" }}>
                              {info.bitrate} • {info.description}
                            </Typography>
                          </Box>
                          <Switch
                            size="small"
                            checked={codecConfig.enabled}
                            onChange={(e) => {
                              setForm((f) => ({
                                ...f,
                                codecs: f.codecs.map((c) =>
                                  c.codec === codecConfig.codec
                                    ? { ...c, enabled: e.target.checked }
                                    : c
                                ),
                              }));
                            }}
                          />
                        </Box>
                      );
                    })}
                </Box>
              </Box>
            </Collapse>
          </Box>
        </DialogContent>
        {saveError && (
          <Typography
            variant="caption"
            sx={{ px: 3, pb: 1, display: "block", color: "error.main" }}
          >
            {saveError}
          </Typography>
        )}
        <DialogActions sx={{ px: 3, pb: 2 }}>
          <Button onClick={handleCloseDialog} sx={{ borderRadius: "12px" }}>
            {t("common.cancel")}
          </Button>
          <Button
            variant="contained"
            onClick={handleSaveAccount}
            disabled={!canSave || saving}
            sx={{ borderRadius: "12px" }}
          >
            {saving ? (
              <CircularProgress size={18} color="inherit" />
            ) : editingAccount ? (
              t("common.save")
            ) : (
              t("common.add")
            )}
          </Button>
        </DialogActions>
      </Dialog>
    </Box>
  );
}
