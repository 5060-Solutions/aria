import { useState, useEffect } from "react";
import {
  Box, IconButton, alpha, useTheme, Typography, Dialog, DialogTitle,
  DialogContent, TextField, Button, Popover, List, ListItemButton,
  ListItemIcon, ListItemText, Divider, ButtonBase, Menu, MenuItem,
} from "@mui/material";
import VideocamOutlinedIcon from "@mui/icons-material/VideocamOutlined";
import VideocamOffOutlinedIcon from "@mui/icons-material/VideocamOffOutlined";
import { openPreview, stopCamera, useVideoStatus, useVideoStore, videoEligible } from "../../video/camera";
import { useAppLockStore } from "../../stores/appLockStore";
import MoreHorizIcon from "@mui/icons-material/MoreHoriz";
import MicIcon from "@mui/icons-material/Mic";
import MicOffIcon from "@mui/icons-material/MicOff";
import PauseIcon from "@mui/icons-material/Pause";
import PlayArrowIcon from "@mui/icons-material/PlayArrow";
import CallEndIcon from "@mui/icons-material/CallEnd";
import DialpadIcon from "@mui/icons-material/Dialpad";
import HeadsetMicIcon from "@mui/icons-material/HeadsetMic";
import FiberManualRecordIcon from "@mui/icons-material/FiberManualRecord";
import StopIcon from "@mui/icons-material/Stop";
import AddIcCallIcon from "@mui/icons-material/AddIcCall";
import SwapCallsIcon from "@mui/icons-material/SwapCalls";
import CheckIcon from "@mui/icons-material/Check";
import VolumeUpIcon from "@mui/icons-material/VolumeUp";
import { motion } from "framer-motion";
import { useTranslation } from "react-i18next";
import { invoke } from "@tauri-apps/api/core";
import { useAppStore } from "../../stores/appStore";
import CallIcon from "@mui/icons-material/Call";
import { hangupCall, placeCall, sipAnswer, sipMute, sipHold, sipStartRecording, sipStopRecording, sipConferenceEnd, sipSwapCalls, sipTransferBlind } from "../../hooks/useSip";
import PhoneForwardedIcon from "@mui/icons-material/PhoneForwarded";
import DevicesIcon from "@mui/icons-material/Devices";
import { MoveToDialog } from "./MoveToDialog";
import { useMoveMailbox } from "../../hooks/useCallMove";
import { dialTargetError } from "../../utils/dialTarget";
import { dialUri } from "../../utils/sipUri";
import { log } from "../../utils/log";
import { errorText, notifyError } from "../../stores/toastStore";
import { pushAudioDevices } from "../../utils/audioDevices";

interface AudioDevice {
  name: string;
  isDefault: boolean;
}

interface AudioDevices {
  inputDevices: AudioDevice[];
  outputDevices: AudioDevice[];
}

interface ControlButtonProps {
  icon: React.ReactNode;
  label: string;
  active?: boolean;
  menuOpen?: boolean;
  onClick: (anchor: HTMLButtonElement) => void;
}

function ControlButton({ icon, label, active, menuOpen, onClick }: ControlButtonProps) {
  const theme = useTheme();
  return (
    <ButtonBase
      onClick={(e) => onClick(e.currentTarget)}
      aria-label={label}
      aria-pressed={active}
      aria-haspopup={menuOpen !== undefined ? "menu" : undefined}
      aria-expanded={menuOpen}
      sx={{
        flex: 1, minWidth: 0, alignSelf: "stretch", flexDirection: "column", gap: 0.5, py: 0.5,
        borderRadius: "16px",
        "&:hover .action-icon": {
          bgcolor: active ? "primary.light" : alpha(theme.palette.text.primary, 0.13),
        },
        "&:active .action-icon": { transform: "scale(0.93)" },
        "&.Mui-focusVisible": { outline: "2px solid", outlineColor: "primary.main" },
      }}
    >
      <Box
        component="span"
        className="action-icon"
        sx={{
          width: "var(--call-control)", height: "var(--call-control)", borderRadius: "50%",
          display: "grid", placeItems: "center", flexShrink: 0,
          bgcolor: active ? "primary.main" : alpha(theme.palette.text.primary, 0.07),
          color: active ? "primary.contrastText" : "text.primary",
          transition: "background-color 150ms, transform 100ms",
        }}
      >
        {icon}
      </Box>
      <Typography
        variant="caption"
        sx={{ fontWeight: 500, lineHeight: 1.25, color: "text.secondary", overflowWrap: "anywhere" }}
      >
        {label}
      </Typography>
    </ButtonBase>
  );
}

type CallAction = ControlButtonProps & { key: string };

/** Keep the camera and recording stop actions in reach, even on a call
 * with video, transfer, a second line and a device handoff available. */
function CallActions({ primary, secondary, compact }: {
  primary: CallAction[]; secondary: CallAction[]; compact: boolean;
}) {
  const { t } = useTranslation();
  const [anchor, setAnchor] = useState<HTMLButtonElement | null>(null);
  const overflow = secondary.length > 3 ? secondary.slice(2) : [];
  const row = overflow.length ? secondary.slice(0, 2) : secondary;
  const open = !!anchor && overflow.length > 0;
  const button = ({ key, ...props }: CallAction) => <ControlButton key={key} {...props} />;

  return (
    <Box sx={{
      display: "flex", flexDirection: "column", gap: 0.5,
      ...(compact && {
        // Reclaim space for the call without removing call actions.
        "& > div": { gap: 0.5 },
        "& button": {
          flexDirection: "row", px: 0.5, minHeight: 40, borderRadius: "12px", bgcolor: "action.hover",
          "&:hover": { bgcolor: "action.selected" },
          "&[aria-pressed=true]": { bgcolor: "primary.main", "& span": { color: "primary.contrastText" } },
          "&:hover .action-icon, & .action-icon": { width: 18, height: 18, bgcolor: "transparent" },
          "& svg": { fontSize: 18 },
        },
      }),
    }}>
      <Box sx={{ display: "flex" }}>{primary.map(button)}</Box>
      <Box sx={{ display: "flex" }}>
        {row.map(button)}
        {overflow.length > 0 && (
          <ControlButton icon={<MoreHorizIcon />} label={t("call.more")} menuOpen={open} onClick={setAnchor} />
        )}
      </Box>
      <Menu
        anchorEl={anchor}
        open={open}
        onClose={() => setAnchor(null)}
        anchorOrigin={{ vertical: "top", horizontal: "right" }}
        transformOrigin={{ vertical: "bottom", horizontal: "right" }}
        slotProps={{
          list: { "aria-label": t("call.more") },
          paper: { sx: { width: 220, borderRadius: "16px" } },
        }}
      >
        {overflow.map(({ key, label, icon, onClick }) => (
          <MenuItem key={key} onClick={() => {
            setAnchor(null);
            // The audio picker needs a persistent anchor after the menu closes.
            if (anchor) onClick(anchor);
          }}>
            <ListItemIcon>{icon}</ListItemIcon>
            <ListItemText>{label}</ListItemText>
          </MenuItem>
        ))}
      </Menu>
    </Box>
  );
}

interface CallControlsProps {
  /** Use horizontal labels to leave room for video, captions or DTMF. */
  compact?: boolean;
  /** The in-call keypad is open (it is part of the call screen's layout, not a popover). */
  keypadOpen: boolean;
  onToggleKeypad: () => void;
}

export function CallControls({ keypadOpen, onToggleKeypad, compact = keypadOpen }: CallControlsProps) {
  const { t } = useTranslation();
  const activeCall = useAppStore((s) => s.activeCall);
  const video = useVideoStatus(activeCall?.id);
  const locked = useAppLockStore((s) => s.locked);
  const videoReady = useVideoStore((s) => s.feature === "ready") && !locked;
  const sharing = useVideoStore((s) => !!activeCall && s.owner === activeCall.id);
  const activeCalls = useAppStore((s) => s.activeCalls);
  const conferences = useAppStore((s) => s.conferences);
  const toggleMute = useAppStore((s) => s.toggleMute);
  const toggleHold = useAppStore((s) => s.toggleHold);
  const setCallRecording = useAppStore((s) => s.setCallRecording);
  const updateCall = useAppStore((s) => s.updateCall);
  const removeCall = useAppStore((s) => s.removeCall);
  const setPrimaryCall = useAppStore((s) => s.setPrimaryCall);
  const endConference = useAppStore((s) => s.endConference);
  const accounts = useAppStore((s) => s.accounts);

  const selectedInputDevice = useAppStore((s) => s.selectedInputDevice);
  const selectedOutputDevice = useAppStore((s) => s.selectedOutputDevice);
  const setSelectedInputDevice = useAppStore((s) => s.setSelectedInputDevice);
  const setSelectedOutputDevice = useAppStore((s) => s.setSelectedOutputDevice);

  const [addCallDialogOpen, setAddCallDialogOpen] = useState(false);
  const [newCallUri, setNewCallUri] = useState("");
  const [transferDialogOpen, setTransferDialogOpen] = useState(false);
  const [transferUri, setTransferUri] = useState("");
  const [transferring, setTransferring] = useState(false);
  const [moveToOpen, setMoveToOpen] = useState(false);
  const moveMailbox = useMoveMailbox();
  const [audioAnchor, setAudioAnchor] = useState<HTMLButtonElement | null>(null);
  const [audioDevices, setAudioDevices] = useState<AudioDevices | null>(null);

  // Load audio devices when popover opens
  useEffect(() => {
    if (audioAnchor) {
      invoke<AudioDevices>("get_audio_devices")
        .then(setAudioDevices)
        .catch(() => {});
    }
  }, [audioAnchor]);

  if (!activeCall) return null;

  const isIncoming = activeCall.state === "incoming";
  const canAnswerVideo = videoReady && video?.offered && !activeCall.originateId && !activeCall.moveId;
  const answerLabel = t(canAnswerVideo ? "video.answerAudio" : "call.answer");

  const handleAnswer = async () => {
    try {
      await sipAnswer(activeCall.id);
    } catch (e) {
      log.error("Answer failed:", e);
    }
  };

  const handleDecline = async () => {
    await hangupCall(activeCall);
  };

  // A call the phone system refused stays on screen to say why; there is
  // nothing to hang up, only the screen to close.
  if (activeCall.state === "ended") {
    return (
      <Button
        onClick={() => removeCall(activeCall.id)}
        variant="outlined"
        disableElevation
        sx={{ alignSelf: "center", minWidth: "56%", borderRadius: "30px", minHeight: 46, fontWeight: 600 }}
      >
        {t("common.close")}
      </Button>
    );
  }

  // A move this app asked for is answered by the backend path at once; there
  // is nothing to choose, so no answer and decline buttons flash up.
  if (isIncoming && activeCall.moveAuto) {
    return (
      <Typography role="status" variant="body2" sx={{ textAlign: "center", color: "text.secondary" }}>
        {t("callMove.moving")}
      </Typography>
    );
  }

  if (isIncoming) {
    return (
      <Box sx={{
        display: "flex", justifyContent: "center", gap: canAnswerVideo ? 1 : 6,
        ...(canAnswerVideo && { "& > div": { flex: 1, textAlign: "center" } }),
      }}>
        <Box sx={{ display: "flex", flexDirection: "column", alignItems: "center", gap: 0.5 }}>
          <motion.div whileTap={{ scale: 0.88 }}>
            <IconButton
              onClick={handleDecline}
              aria-label={t("call.decline")}
              sx={{
                width: "var(--call-hangup, 64px)",
                height: "var(--call-hangup, 64px)",
                borderRadius: "50%",
                bgcolor: "error.main",
                color: "#fff",
                boxShadow: (theme) =>
                  `0 6px 24px ${alpha(theme.palette.error.main, 0.4)}`,
                "&:hover": { bgcolor: "error.dark" },
              }}
            >
              <CallEndIcon sx={{ fontSize: 28 }} />
            </IconButton>
          </motion.div>
          <Typography variant="caption" sx={{ fontSize: "0.7rem", color: "text.secondary" }}>
            {t("call.decline")}
          </Typography>
        </Box>
        <Box sx={{ display: "flex", flexDirection: "column", alignItems: "center", gap: 0.5 }}>
          <motion.div whileTap={{ scale: 0.88 }}>
            <IconButton
              onClick={handleAnswer}
              aria-label={answerLabel}
              sx={{
                width: "var(--call-hangup, 64px)",
                height: "var(--call-hangup, 64px)",
                borderRadius: "50%",
                bgcolor: "success.main",
                color: "#fff",
                boxShadow: (theme) =>
                  `0 6px 24px ${alpha(theme.palette.success.main, 0.4)}`,
                "&:hover": { bgcolor: "success.dark" },
              }}
            >
              <CallIcon sx={{ fontSize: 28 }} />
            </IconButton>
          </motion.div>
          <Typography variant="caption" sx={{ fontSize: "0.7rem", color: "text.secondary" }}>
            {answerLabel}
          </Typography>
        </Box>
        {canAnswerVideo && (
          <Box sx={{ display: "flex", flexDirection: "column", alignItems: "center", gap: 0.5 }}>
            <IconButton
              aria-label={t("video.answer")}
              onClick={() => void openPreview({ action: "answer", callId: activeCall.id })}
              sx={{
                width: "var(--call-hangup)", height: "var(--call-hangup)", borderRadius: "50%", bgcolor: "primary.main",
                color: "primary.contrastText", "&:hover": { bgcolor: "primary.dark" },
              }}
            >
              <VideocamOutlinedIcon sx={{ fontSize: 28 }} />
            </IconButton>
            <Typography variant="caption" sx={{ fontSize: "0.7rem", color: "text.secondary" }}>
              {t("video.answer")}
            </Typography>
          </Box>
        )}
      </Box>
    );
  }

  const connectedCalls = activeCalls.filter(
    (c) => c.state === "connected" || c.state === "held" || c.state === "conferenced"
  );
  const heldCalls = activeCalls.filter((c) => c.state === "held");
  const hasMultipleCalls = connectedCalls.length > 1;
  const isInConference = activeCall.conferenceId !== undefined;
  const canAddCall = activeCall.state === "connected" && !isInConference && !activeCall.directSip;
  // No Merge: the engine has no mixer, so "merged" calls could hear Aria's
  // user but not each other. It comes back with mixing (or a PBX bridge).

  // Stopping the recording and filing history both happen when the backend
  // reports the call ended, so hangup is the same whichever side ends it.
  const handleHangup = async () => {
    // In a conference, End hangs up every leg. It used to hang up only the
    // primary one, leaving the other leg live and still marked "conferenced".
    if (isInConference && activeCall.conferenceId) {
      const legs = activeCalls.filter((c) => c.conferenceId === activeCall.conferenceId);
      await sipConferenceEnd(activeCall.conferenceId).catch(() => {});
      endConference(activeCall.conferenceId);
      await Promise.all(legs.map((c) => hangupCall(c).catch(() => {})));
      return;
    }
    await hangupCall(activeCall);
  };

  // Mute and hold flip the UI at once and put it back if the backend could
  // not do it. Failures used to be ignored, so the screen could say "Held"
  // while the far end still heard everything.
  const handleMute = async () => {
    // The leg the PBX had this device place stays muted: nothing from the
    // room goes out on it.
    if (activeCall.originateId) return;
    const { id, muted } = activeCall;
    toggleMute();
    try {
      await sipMute(id, !muted);
    } catch (e) {
      log.error("Mute toggle failed:", e);
      updateCall(id, { muted });
      notifyError(t(muted ? "errors.unmute" : "errors.mute", { error: errorText(e) }));
    }
  };

  const handleHold = async () => {
    const { id, held, state } = activeCall;
    toggleHold();
    try {
      await sipHold(id, !held);
    } catch (e) {
      log.error("Hold toggle failed:", e);
      updateCall(id, { held, state });
      notifyError(t(held ? "errors.resume" : "errors.hold", { error: errorText(e) }));
    }
  };

  const handleRecord = async () => {
    try {
      if (activeCall.recording) {
        await sipStopRecording(activeCall.id);
        setCallRecording(activeCall.id, false);
      } else {
        const path = await sipStartRecording(activeCall.id);
        setCallRecording(activeCall.id, true, path);
      }
    } catch (e) {
      log.error("Recording toggle failed:", e);
      notifyError(t("errors.record", { error: errorText(e) }));
    }
  };

  const currentTransport = accounts.find((a) => a.id === activeCall.accountId)?.transport;
  const addCallError = dialTargetError(newCallUri, currentTransport);
  const transferError = dialTargetError(transferUri, currentTransport);
  const handleAddCall = async () => {
    if (!newCallUri.trim() || addCallError) return;

    try {
      await sipHold(activeCall.id, true).catch((e) => {
        notifyError(t("errors.hold", { error: errorText(e) }));
        throw e;
      });
      updateCall(activeCall.id, { held: true, state: "held" });
      const account = accounts.find((a) => a.id === activeCall.accountId);
      await placeCall(
        {
          uri: dialUri(newCallUri, account, useAppStore.getState().defaultCountry),
          accountId: activeCall.accountId,
        },
        { asAdditionalCall: true },
      );
      setAddCallDialogOpen(false);
      setNewCallUri("");
    } catch (e) {
      log.error("Add call failed:", e);
    }
  };

  const handleTransfer = async () => {
    if (!transferUri.trim() || transferError) return;
    setTransferring(true);
    const account = accounts.find((a) => a.id === activeCall.accountId);
    try {
      await sipTransferBlind(
        activeCall.id,
        dialUri(transferUri, account, useAppStore.getState().defaultCountry),
      );
      // The 202 only means the far end will try. The backend ends the call
      // when the transfer's NOTIFY reports success (sipfrag 200); a refusal
      // arrives later as a transfer-progress event, which useSipEvents shows.
      setTransferDialogOpen(false);
      setTransferUri("");
    } catch (e) {
      log.error("Transfer failed:", e);
      notifyError(t("errors.transferFailed", { error: errorText(e) }));
    } finally {
      setTransferring(false);
    }
  };

  const handleSwap = async () => {
    const otherCall = heldCalls.find((c) => c.id !== activeCall.id);
    if (!otherCall) return;

    try {
      await sipSwapCalls(activeCall.id, otherCall.id);
      updateCall(activeCall.id, { held: true, state: "held" });
      updateCall(otherCall.id, { held: false, state: "connected" });
      setPrimaryCall(otherCall.id);
    } catch (e) {
      log.error("Swap failed:", e);
      notifyError(t("errors.swap", { error: errorText(e) }));
    }
  };

  const handleSelectDevice = (type: "input" | "output", name: string) => {
    if (type === "input") {
      setSelectedInputDevice(name);
    } else {
      setSelectedOutputDevice(name);
    }
    // Push to backend. The call in progress keeps its devices (the engine
    // cannot move a running stream); the menu says so.
    pushAudioDevices(
      invoke,
      type === "input" ? name : selectedInputDevice,
      type === "output" ? name : selectedOutputDevice,
    ).catch(() => {});
  };

  const hasNonDefaultDevice = audioDevices && (
    audioDevices.inputDevices.length > 1 || audioDevices.outputDevices.length > 1
  );

  const primary: CallAction[] = [
    {
      key: "mute",
      icon: activeCall.muted ? <MicOffIcon /> : <MicIcon />,
      label: activeCall.muted ? t("call.unmute") : t("call.mute"),
      active: activeCall.muted,
      onClick: handleMute,
    },
    {
      key: "keypad",
      icon: <DialpadIcon />,
      label: t("call.keypad"),
      active: keypadOpen,
      onClick: onToggleKeypad,
    },
    {
      key: "hold",
      icon: activeCall.held ? <PlayArrowIcon /> : <PauseIcon />,
      label: activeCall.held ? t("call.resume") : t("call.hold"),
      active: activeCall.held,
      onClick: handleHold,
    },
  ];
  const secondary: CallAction[] = [];
  const record: CallAction = {
    key: "record",
    icon: activeCall.recording ? <StopIcon /> : <FiberManualRecordIcon />,
    label: activeCall.recording ? t("call.stopRec") : t("call.record"),
    active: activeCall.recording,
    onClick: handleRecord,
  };
  const canOfferVideo = videoReady && activeCall.state === "connected" && !isInConference &&
    !activeCall.held && !activeCall.originateId && videoEligible(activeCall.remoteUri) &&
    video && !video.pending && !video.requested && !video.paused && (!video.session || video.canSend);
  if (sharing || canOfferVideo) {
    secondary.push({
      key: "video",
      icon: sharing ? <VideocamOffOutlinedIcon /> : <VideocamOutlinedIcon />,
      label: t(sharing ? "video.stop" : video?.session ? "video.start" : "video.request"),
      active: sharing,
      onClick: () => {
        const callId = activeCall.id;
        if (sharing) stopCamera(callId);
        else if (video?.session) void openPreview({ action: "resume", callId, session: video.session });
        else void openPreview({ action: "request", callId });
      },
    });
  }
  if (activeCall.recording) secondary.push(record);
  if (hasMultipleCalls && heldCalls.some((c) => c.id !== activeCall.id)) {
    secondary.push({
      key: "swap", icon: <SwapCallsIcon />, label: t("call.swap"), onClick: handleSwap,
    });
  }
  if (canAddCall) {
    secondary.push({
      key: "transfer", icon: <PhoneForwardedIcon />, label: t("call.transfer"),
      onClick: () => setTransferDialogOpen(true),
    });
  }
  if (!activeCall.recording) secondary.push(record);
  if (canAddCall) {
    secondary.push({
      key: "add", icon: <AddIcCallIcon />, label: t("call.addCall"),
      onClick: () => setAddCallDialogOpen(true),
    });
    if (moveMailbox) {
      secondary.push({
        key: "moveTo", icon: <DevicesIcon />, label: t("callMove.moveTo"),
        onClick: () => setMoveToOpen(true),
      });
    }
  }
  secondary.push({
    key: "audio", icon: <HeadsetMicIcon />, label: t("call.audio"), onClick: setAudioAnchor,
  });

  return (
    <>
      <Box sx={{ display: "flex", flexDirection: "column", gap: 1.75, "@media (max-height: 680px)": { gap: 1 } }}>
        <CallActions key={activeCall.id} primary={primary} secondary={secondary} compact={compact} />

        {/* Conference indicator */}
        {isInConference && (
          <Box sx={{ textAlign: "center" }}>
            <Typography variant="caption" color="primary">
              {t("call.inConference")} ({conferences.find(c => c.id === activeCall.conferenceId)?.callIds.length ?? 0} {t("call.participants")})
            </Typography>
          </Box>
        )}

        <Button
          onClick={handleHangup}
          aria-label={t("call.hangUp")}
          variant="contained"
          color="error"
          disableElevation
          startIcon={<CallEndIcon />}
          sx={{
            alignSelf: "center", minWidth: "56%", borderRadius: "30px", minHeight: 46,
            fontWeight: 600, color: "error.contrastText",
            "&.Mui-focusVisible": { outline: "2px solid", outlineOffset: 3, outlineColor: "error.main" },
          }}
        >
          {t("call.hangUp")}
        </Button>
      </Box>

      {/* Audio device picker popover */}
      <Popover
        open={Boolean(audioAnchor)}
        anchorEl={audioAnchor}
        onClose={() => setAudioAnchor(null)}
        anchorOrigin={{ vertical: "top", horizontal: "center" }}
        transformOrigin={{ vertical: "bottom", horizontal: "center" }}
        slotProps={{
          paper: {
            sx: {
              borderRadius: "16px",
              minWidth: 240,
              maxWidth: 300,
              mb: 1,
            },
          },
        }}
      >
        {audioDevices && (
          <Box sx={{ py: 1 }}>
            <Typography
              variant="caption"
              sx={{ px: 2, pb: 0.5, display: "block", color: "text.secondary" }}
            >
              {t("call.devicesNextCall")}
            </Typography>
            {/* Microphone section */}
            <Typography
              variant="overline"
              sx={{
                px: 2,
                py: 0.5,
                display: "block",
                fontSize: "0.6rem",
                color: "text.secondary",
                letterSpacing: 1,
              }}
            >
              {t("settings.microphone")}
            </Typography>
            <List dense disablePadding>
              {audioDevices.inputDevices.map((device) => {
                const isSelected = selectedInputDevice === device.name
                  || ((!selectedInputDevice || selectedInputDevice === "default") && device.isDefault);
                return (
                  <ListItemButton
                    key={device.name}
                    selected={isSelected}
                    onClick={() => handleSelectDevice("input", device.name)}
                    sx={{
                      py: 0.5,
                      px: 2,
                      borderRadius: "8px",
                      mx: 0.5,
                      minHeight: 36,
                    }}
                  >
                    <ListItemIcon sx={{ minWidth: 28 }}>
                      <MicIcon sx={{ fontSize: 16, color: isSelected ? "primary.main" : "text.secondary" }} />
                    </ListItemIcon>
                    <ListItemText
                      primary={device.name}
                      slotProps={{
                        primary: {
                          noWrap: true,
                          sx: {
                            fontSize: "0.78rem",
                            fontWeight: isSelected ? 600 : 400,
                          },
                        },
                      }}
                    />
                    {isSelected && <CheckIcon sx={{ fontSize: 16, color: "primary.main" }} />}
                  </ListItemButton>
                );
              })}
            </List>

            {hasNonDefaultDevice && <Divider sx={{ my: 0.5 }} />}

            {/* Speaker section */}
            <Typography
              variant="overline"
              sx={{
                px: 2,
                py: 0.5,
                display: "block",
                fontSize: "0.6rem",
                color: "text.secondary",
                letterSpacing: 1,
              }}
            >
              {t("settings.speaker")}
            </Typography>
            <List dense disablePadding>
              {audioDevices.outputDevices.map((device) => {
                const isSelected = selectedOutputDevice === device.name
                  || ((!selectedOutputDevice || selectedOutputDevice === "default") && device.isDefault);
                return (
                  <ListItemButton
                    key={device.name}
                    selected={isSelected}
                    onClick={() => handleSelectDevice("output", device.name)}
                    sx={{
                      py: 0.5,
                      px: 2,
                      borderRadius: "8px",
                      mx: 0.5,
                      minHeight: 36,
                    }}
                  >
                    <ListItemIcon sx={{ minWidth: 28 }}>
                      <VolumeUpIcon sx={{ fontSize: 16, color: isSelected ? "primary.main" : "text.secondary" }} />
                    </ListItemIcon>
                    <ListItemText
                      primary={device.name}
                      slotProps={{
                        primary: {
                          noWrap: true,
                          sx: {
                            fontSize: "0.78rem",
                            fontWeight: isSelected ? 600 : 400,
                          },
                        },
                      }}
                    />
                    {isSelected && <CheckIcon sx={{ fontSize: 16, color: "primary.main" }} />}
                  </ListItemButton>
                );
              })}
            </List>

          </Box>
        )}
      </Popover>

      {/* Add Call Dialog */}
      <Dialog
        open={addCallDialogOpen}
        onClose={() => setAddCallDialogOpen(false)}
        maxWidth="xs"
        fullWidth
      >
        <DialogTitle>{t("call.addCall", "Add Call")}</DialogTitle>
        <DialogContent>
          <TextField
            autoFocus
            margin="dense"
            label={t("call.phoneNumber")}
            fullWidth
            variant="outlined"
            value={newCallUri}
            error={!!addCallError}
            helperText={addCallError && t(addCallError)}
            onChange={(e) => setNewCallUri(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") {
                handleAddCall();
              }
            }}
          />
          <Box sx={{ display: "flex", gap: 1, mt: 2, justifyContent: "flex-end" }}>
            <Button onClick={() => setAddCallDialogOpen(false)}>
              {t("common.cancel", "Cancel")}
            </Button>
            <Button variant="contained" onClick={handleAddCall} disabled={!!addCallError || !newCallUri.trim()}>
              {t("call.dial")}
            </Button>
          </Box>
        </DialogContent>
      </Dialog>

      <MoveToDialog open={moveToOpen} onClose={() => setMoveToOpen(false)} />

      {/* Blind transfer dialog */}
      <Dialog
        open={transferDialogOpen}
        onClose={() => setTransferDialogOpen(false)}
        maxWidth="xs"
        fullWidth
      >
        <DialogTitle>{t("call.transfer", "Transfer")}</DialogTitle>
        <DialogContent>
          <Typography variant="caption" sx={{ color: "text.secondary", display: "block", mb: 1 }}>
            {t("call.transferHint")}
          </Typography>
          <TextField
            autoFocus
            margin="dense"
            label={t("call.phoneNumber")}
            fullWidth
            variant="outlined"
            value={transferUri}
            error={!!transferError}
            helperText={transferError && t(transferError)}
            onChange={(e) => setTransferUri(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") handleTransfer();
            }}
          />
          <Box sx={{ display: "flex", gap: 1, mt: 2, justifyContent: "flex-end" }}>
            <Button onClick={() => setTransferDialogOpen(false)}>
              {t("common.cancel", "Cancel")}
            </Button>
            <Button
              variant="contained"
              onClick={handleTransfer}
              disabled={!!transferError || !transferUri.trim() || transferring}
            >
              {t("call.transfer", "Transfer")}
            </Button>
          </Box>
        </DialogContent>
      </Dialog>
    </>
  );
}
