import { useState, useEffect, useRef } from "react";
import { Box, Typography, Alert, Divider, MenuItem, Button, Select, FormControl, InputLabel } from "@mui/material";
import MicIcon from "@mui/icons-material/Mic";
import VolumeUpIcon from "@mui/icons-material/VolumeUp";
import { useTranslation } from "react-i18next";
import { invoke } from "@tauri-apps/api/core";
import { useAppStore } from "../../stores/appStore";
import { AudioLevelMeter } from "../call/AudioLevelMeter";
import { log } from "../../utils/log";
import type { VoiceProcessingSettings, VoiceProcessingStatus } from "../../types/sip";
import { SettingsSwitch } from "./SettingsSwitch";
import { backendDeviceName, pushAudioDevices } from "../../utils/audioDevices";

interface AudioDevice {
  name: string;
  isDefault: boolean;
}

interface AudioDevices {
  inputDevices: AudioDevice[];
  outputDevices: AudioDevice[];
}

function DevicePicker({ kind, devices, device, onChange }: {
  kind: "microphone" | "speaker";
  devices: AudioDevice[];
  device: string;
  onChange: (name: string) => void;
}) {
  const { t } = useTranslation();
  const label = t(`settings.${kind}`);
  const defaultDevice = devices.find(d => d.isDefault);
  const systemLabel = t("settings.systemDefault");
  const missing = device !== "default" && !devices.some(d => d.name === device);
  const Icon = kind === "microphone" ? MicIcon : VolumeUpIcon;
  return (
    <FormControl fullWidth size="small">
      <InputLabel id={`audio-${kind}`}>{label}</InputLabel>
      <Select
        value={device}
        labelId={`audio-${kind}`}
        label={label}
        renderValue={value => value === "default" ? defaultDevice?.name ?? systemLabel : value}
        title={device === "default" ? systemLabel : device}
        onChange={e => onChange(e.target.value)}
        startAdornment={<Icon sx={{ fontSize: 18, mr: 1, color: "text.secondary" }} />}
        sx={{ borderRadius: "12px", fontSize: "0.875rem", minHeight: 40 }}
      >
        <MenuItem value="default" sx={{ flexDirection: "column", alignItems: "flex-start" }}>
          {systemLabel}
          {defaultDevice && <Typography variant="caption" color="text.secondary">{defaultDevice.name}</Typography>}
        </MenuItem>
        {missing && <MenuItem value={device} disabled>{device}</MenuItem>}
        {devices.map(d => (
          <MenuItem key={d.name} value={d.name} sx={{ whiteSpace: "normal", overflowWrap: "anywhere" }}>
            {d.name}
          </MenuItem>
        ))}
      </Select>
      {missing && <Typography variant="caption" color="warning.main">{t("settings.deviceMissing")}</Typography>}
    </FormControl>
  );
}

export function AudioSettings() {
  const { t } = useTranslation();
  const [audioDevices, setAudioDevices] = useState<AudioDevices | null>(null);
  const [deviceError, setDeviceError] = useState(false);
  const storeInputDevice = useAppStore((s) => s.selectedInputDevice);
  const storeOutputDevice = useAppStore((s) => s.selectedOutputDevice);
  const voiceProcessing = useAppStore((s) => s.voiceProcessing);
  const setVoiceProcessing = useAppStore((s) => s.setVoiceProcessing);
  const [voiceStatus, setVoiceStatus] = useState<VoiceProcessingStatus | null>(null);
  const storeSetInputDevice = useAppStore((s) => s.setSelectedInputDevice);
  const storeSetOutputDevice = useAppStore((s) => s.setSelectedOutputDevice);
  const [micTesting, setMicTesting] = useState(false);
  const [tonePlaying, setTonePlaying] = useState(false);

  const selectedInputDevice = storeInputDevice || "default";
  const selectedOutputDevice = storeOutputDevice || "default";
  const testing = useRef(false);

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

  const loadDevices = () => {
    invoke<AudioDevices>("get_audio_devices")
      .then(setAudioDevices)
      .catch((e) => {
        setDeviceError(true);
        log.error("Failed to load audio devices:", e);
      });
  };

  useEffect(() => {
    loadDevices();
    invoke<VoiceProcessingStatus>("get_voice_processing")
      .then(setVoiceStatus)
      .catch((e) => log.error("Failed to load voice processing status:", e));

    return () => {
      if (testing.current) {
        testing.current = false;
        void invoke("stop_audio_test").catch(() => {});
      }
    };
  }, []);

  const setTest = async (on: boolean, device = selectedInputDevice) => {
    const wasTesting = testing.current;
    testing.current = on;
    setMicTesting(on);
    if (wasTesting) await invoke("stop_audio_test").catch(() => {});
    // Navigating back while a device switch is pending cancels the restart.
    if (!on || !testing.current) return;
    try {
      await invoke("start_audio_test", { deviceName: backendDeviceName(device) });
    } catch (e) {
      testing.current = false;
      setMicTesting(false);
      log.error("Failed to start mic test:", e);
    }
  };

  const handlePlayTestTone = async () => {
    if (tonePlaying) return;
    setTonePlaying(true);
    try {
      await invoke("play_test_tone", {
        deviceName: backendDeviceName(selectedOutputDevice),
      });
      // Tone plays for ~1.5s, reset button state after
      setTimeout(() => setTonePlaying(false), 2000);
    } catch (e) {
      log.error("Failed to play test tone:", e);
      setTonePlaying(false);
    }
  };

  return (
    <Box sx={{ pt: 1 }}>
      {audioDevices && (
        <>
          <Box sx={{ display: "flex", gap: 1, alignItems: "flex-start", mb: 2 }}>
            <DevicePicker
              kind="microphone"
              devices={audioDevices.inputDevices}
              device={selectedInputDevice}
              onChange={name => {
                storeSetInputDevice(name);
                void pushAudioDevices(invoke, name, selectedOutputDevice).catch(() => {});
                if (micTesting) void setTest(true, name);
              }}
            />
            <Button
              aria-describedby="audio-microphone"
              size="small"
              variant={micTesting ? "contained" : "outlined"}
              color={micTesting ? "error" : "primary"}
              onClick={() => void setTest(!micTesting)}
              sx={{
                minWidth: 60, px: 1.25,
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

          <Box sx={{ display: "flex", gap: 1, alignItems: "flex-start" }}>
            <DevicePicker
              kind="speaker"
              devices={audioDevices.outputDevices}
              device={selectedOutputDevice}
              onChange={name => {
                storeSetOutputDevice(name);
                void pushAudioDevices(invoke, selectedInputDevice, name).catch(() => {});
              }}
            />
            <Button
              aria-describedby="audio-speaker"
              size="small"
              variant="outlined"
              onClick={handlePlayTestTone}
              disabled={tonePlaying}
              sx={{
                minWidth: 60, px: 1.25,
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
            <SettingsSwitch
              key={key}
              id={`audio-${key}`}
              label={t(label)}
              hint={t(hint)}
              checked={voiceProcessing[key] && voiceSupported}
              disabled={!voiceSupported}
              onChange={(on) => handleVoiceProcessingChange(key, on)}
            />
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
          <Typography variant="caption" sx={{ display: "block", mt: 1.5, color: "text.secondary" }}>
            {t("call.devicesNextCall")}
          </Typography>
        </>
      )}
      {!audioDevices && (deviceError ? (
        <Alert severity="warning" action={
          <Button size="small" onClick={() => { setDeviceError(false); loadDevices(); }}>
            {t("settings.retryDevices")}
          </Button>
        }>{t("settings.audioLoadFailed")}</Alert>
      ) : (
        <Typography variant="body2" sx={{ color: "text.secondary", textAlign: "center", py: 2 }}>
          {t("settings.loadingAudio")}
        </Typography>
      ))}
    </Box>
  );
}
