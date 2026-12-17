import { useState, useTransition } from "react";
import { Box, MenuItem, Select, Switch, Typography } from "@mui/material";
import ContactsOutlined from "@mui/icons-material/ContactsOutlined";
import HeadsetMicOutlined from "@mui/icons-material/HeadsetMicOutlined";
import InfoOutlined from "@mui/icons-material/InfoOutlined";
import LockOutlined from "@mui/icons-material/LockOutlined";
import RecordVoiceOverOutlined from "@mui/icons-material/RecordVoiceOverOutlined";
import SmartToyOutlined from "@mui/icons-material/SmartToyOutlined";
import PaletteOutlined from "@mui/icons-material/PaletteOutlined";
import VideocamOutlined from "@mui/icons-material/VideocamOutlined";
import VolumeUpOutlined from "@mui/icons-material/VolumeUpOutlined";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../stores/appStore";
import { useVideoStore } from "../../video/camera";
import { changeLanguage, supportedLanguages } from "../../i18n";
import { useAccountDirectory, useActiveMailbox } from "../../hooks/useDirectory";
import { AppLockSetting } from "../applock/AppLockSetting";
import { stateLabelsKeys } from "../layout/statusChip";
import { accountSections } from "../../utils/accountSections";
import { SettingsMenu, type SettingsPage } from "./SettingsMenu";
import { SettingsSwitch } from "./SettingsSwitch";
import { AboutSettings } from "./AboutSettings";
import { AccountSettings } from "./AccountSettings";
import { Assistants } from "./Assistants";
import { AudioSettings } from "./AudioSettings";
import { CallHandoff } from "./CallHandoff";
import { ContactSettings } from "./ContactSettings";
import { Ergonomics } from "./Ergonomics";
import { RecordingSettings } from "./RecordingSettings";
import { YourPhoto } from "./YourPhoto";

function Appearance() {
  const { t, i18n } = useTranslation();
  const darkMode = useAppStore((s) => s.darkMode);
  const toggleDarkMode = useAppStore((s) => s.toggleDarkMode);
  // Respond immediately while the theme is being applied to the app.
  const [wantDark, setWantDark] = useState(darkMode);
  const [pending, startTransition] = useTransition();

  return (
    <>
      <Box component="label" sx={{ display: "flex", alignItems: "center", justifyContent: "space-between", py: 1, cursor: "pointer" }}>
        <Typography variant="body2">{t("settings.darkMode")}</Typography>
        <Switch
          size="small"
          checked={pending ? wantDark : darkMode}
          onChange={(event) => {
            setWantDark(event.target.checked);
            startTransition(toggleDarkMode);
          }}
        />
      </Box>
      <Box sx={{ display: "flex", gap: 1, alignItems: "center", justifyContent: "space-between", py: 1 }}>
        <Typography variant="body2" id="settings-language">{t("settings.language")}</Typography>
        <Select
          labelId="settings-language"
          value={i18n.resolvedLanguage}
          onChange={(event) => changeLanguage(event.target.value)}
          size="small"
          sx={{ minWidth: 120, fontSize: "0.875rem", borderRadius: "12px" }}
        >
          {supportedLanguages.map((lang) => (
            <MenuItem key={lang.code} value={lang.code}>{lang.nativeName}</MenuItem>
          ))}
        </Select>
      </Box>
    </>
  );
}

function Calling() {
  const { t } = useTranslation();
  const videoEnabled = useAppStore((s) => s.videoEnabled);
  const setVideoEnabled = useAppStore((s) => s.setVideoEnabled);
  const videoFeature = useVideoStore((s) => s.feature);
  const directSipEnabled = useAppStore((s) => s.directSipEnabled);
  const setDirectSipEnabled = useAppStore((s) => s.setDirectSipEnabled);
  return (
    <>
      <SettingsSwitch
        id="video-enabled" label={t("video.setting")}
        hint={t(videoEnabled && videoFeature === "unavailable" ? "video.unavailable" : "video.hint")}
        checked={videoEnabled} onChange={setVideoEnabled}
      />
      <SettingsSwitch
        id="direct-sip" label={t("settings.directSip")} hint={t("settings.directSipHint")}
        checked={directSipEnabled} onChange={setDirectSipEnabled}
      />
      <CallHandoff />
    </>
  );
}

export function Settings() {
  const { t } = useTranslation();
  const account = useAppStore((s) => s.accounts.find((a) => a.id === s.activeAccountId));
  const registration = useAppStore((s) => account && s.accountStates[account.id]?.registrationState);
  const mailbox = useActiveMailbox();
  const directory = useAccountDirectory();
  const googleConnected = useAppStore((s) => s.googleConnected);

  const accountSection = useAppStore((s) => s.accountSettingsSection);
  const sections = accountSections(t);
  const pages: SettingsPage[] = [
    {
      id: "accounts", group: "profile", title: t("settings.accounts"),
      icon: <YourPhoto />,
      content: (section) => <AccountSettings initial={sections.find(s => s.id === section)} />,
      summary: account
        ? [account.displayName || account.username, t(stateLabelsKeys[registration ?? "unregistered"])].join(" · ")
        : t("settings.addAccount"),
      terms: [
        ...(mailbox && directory?.status === "ready" ? [t("yourPhoto.title"), t("settings.menu.editPhoto")] : []),
        t("settings.addAccount"), t("settings.editAccount"), t("settings.reconnect"), t("settings.disabled"),
        t("settings.signOutAll"), t("settings.delete"), t("settings.menu.switchAccount"),
        ...sections,
      ],
    },
    {
      id: "audio", group: "calling", title: t("settings.audioDevices"),
      icon: <VolumeUpOutlined fontSize="inherit" />, content: <AudioSettings />,
      terms: [t("settings.microphone"), t("settings.speaker"), t("settings.echoCancellation"),
        t("settings.noiseSuppression"), t("settings.gainControl"), t("settings.menu.headphones"), t("common.test")],
    },
    {
      id: "calling", group: "calling", title: t("settings.menu.calls"),
      icon: <VideocamOutlined fontSize="inherit" />, content: <Calling />,
      terms: [t("video.setting"), t("video.camera"), t("settings.directSip"),
        ...(mailbox ? [t("callMove.settingsTitle"), t("callMove.suggestNearby"), t("callMove.autoMoveOnLock"), t("callMove.ble")] : [])],
    },
    {
      id: "recordings", group: "calling", title: t("settings.menu.recordings"),
      icon: <RecordVoiceOverOutlined fontSize="inherit" />,
      content: (section) => <RecordingSettings initial={section} />,
      terms: [
        t("captions.enable"), t("captions.includeMine"), t("settings.callRecordings"), t("recordings.openFolder"),
        { id: "transcripts", label: t("transcription.transcripts"), terms: [] },
        { id: "models", label: t("transcription.models"), terms: [
          t("transcription.autoTitle"), t("transcription.kindSpeech"), t("transcription.kindSummaries"),
          t("transcription.download"),
        ] },
      ],
    },
    {
      id: "headset", group: "calling", title: t("settings.menu.headset"),
      icon: <HeadsetMicOutlined fontSize="inherit" />, content: <Ergonomics />,
      terms: [t("ergonomics.headsetControl"), t("ergonomics.focusDnd"), t("settings.menu.dnd"), t("ergonomics.settingsIntro")],
    },
    {
      id: "appearance", group: "app", title: t("settings.menu.appearance"),
      icon: <PaletteOutlined fontSize="inherit" />, content: <Appearance />,
      terms: [t("settings.darkMode"), t("settings.language"), ...supportedLanguages.map(lang => lang.nativeName)],
    },
    {
      id: "contacts", group: "app", title: t("settings.contactsSync"),
      icon: <ContactsOutlined fontSize="inherit" />, content: <ContactSettings />,
      terms: [t("settings.systemContacts"), t("settings.importFromDevice"), t("settings.syncNow"),
        ...(googleConnected ? [t("settings.googleContacts")] : [])],
    },
    {
      id: "lock", group: "app", title: t("settings.appLock.title"),
      icon: <LockOutlined fontSize="inherit" />, content: <AppLockSetting />,
      terms: [t("settings.appLock.idleLabel"), t("settings.menu.privacy"), t("settings.appLock.hint")],
    },
    {
      id: "assistants", group: "app", title: t("mcp.title"),
      icon: <SmartToyOutlined fontSize="inherit" />, content: <Assistants />,
      terms: [t("mcp.token"), t("mcp.port"), t("mcp.enableRead"), t("mcp.enableControl"), t("mcp.setupLine")],
    },
    {
      id: "about", group: "app", title: t("settings.menu.about"),
      icon: <InfoOutlined fontSize="inherit" />, content: <AboutSettings />,
      terms: [t("update.checkForUpdates"), t("about.title"), t("about.license"), t("about.releaseNotes"),
        t("settings.developerDiagnostics"), t("settings.sipTraceRtp")],
    },
  ];

  return <SettingsMenu pages={pages} accountSection={accountSection} />;
}
