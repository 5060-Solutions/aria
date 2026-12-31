import { CallerLabel } from "./CallerLabel";
import { Box, Typography, Avatar, alpha, useTheme, Tooltip } from "@mui/material";
import LockIcon from "@mui/icons-material/Lock";
import LockOpenIcon from "@mui/icons-material/LockOpen";
import VideocamOffOutlinedIcon from "@mui/icons-material/VideocamOffOutlined";
import PersonIcon from "@mui/icons-material/Person";
import { useState } from "react";
import { motion } from "framer-motion";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../stores/appStore";
import { useCaptionsStore } from "../../stores/captionsStore";
import { useVideoStatus, useVideoStore } from "../../video/camera";
import { VideoView } from "../../video/VideoView";
import { CallControls } from "./CallControls";
import { InCallKeypad } from "./InCallKeypad";
import { sipSendDtmf } from "../../hooks/useSip";
import { appendSent, callLayout, digitsFor, type SentDigits } from "../../utils/inCallKeypad";
import { AudioLevelMeter } from "./AudioLevelMeter";
import { RecordingIndicator } from "./RecordingIndicator";
import { CallerTrustBadge } from "./CallerTrustBadge";
import { CaptionPanel } from "./CaptionPanel";
import { useCallTimer } from "../../hooks/useCallTimer";
import type { SrtpMode } from "../../types/sip";
import { receivingLineLabel } from "../../utils/callerDisplay";
import { callerInitials } from "../../utils/callerAvatar";
import { useCallerDisplay } from "../../hooks/useCallerDisplay";
import { useDirectoryPhoto } from "../../hooks/useDirectory";
import { mediaSecurity } from "../../utils/callSecurity";
import { CallQualityIndicator } from "./CallQualityIndicator";
import { useCallHealth } from "../../hooks/useCallHealth";
import { returningLabelKey } from "../../utils/returningCall";
import { callFailureText } from "../../utils/callFailure";

const stateMessageKeys: Record<string, string> = {
  dialing: "call.calling",
  ringing: "call.ringing",
  incoming: "call.incoming",
  connected: "",
  held: "call.onHold",
  ended: "call.ended",
};

// The action area stays at the bottom. The space above it is measured
// independently of the window so device banners and captions also fit.
const callScreenLayout = {
  "--call-avatar": "80px",
  "--call-avatar-font": "2rem",
  "--call-control": "50px",
  "--call-hangup": "64px",
  gap: 2,
  pt: 1.5,
  pb: 2.5,
  "@media (max-height: 680px)": {
    "--call-avatar": "60px",
    "--call-avatar-font": "1.5rem",
    "--call-control": "44px",
    "--call-hangup": "56px",
    gap: 1,
    pt: 1,
    pb: 1.5,
  },
} as const;

function EncryptionIndicator({
  srtpMode,
  srtpActive,
  signalingTls,
}: {
  srtpMode: SrtpMode;
  srtpActive: boolean | undefined;
  signalingTls: boolean | undefined;
}) {
  const { t } = useTranslation();
  const theme = useTheme();

  // What was negotiated, not what was configured: the backend reports
  // srtpActive with "connected". SRTP is preferred, not required, so a call
  // can be perfectly fine and unencrypted; the pill just has to say so. A
  // call the backend has not reported on yet (undefined) shows nothing
  // rather than guessing.
  if (srtpActive === undefined) return null;

  // SDES puts the key in the signalling, so the padlock needs TLS too: over
  // UDP or TCP the media is encrypted with a key anyone on the path can read.
  const security = mediaSecurity(srtpActive, signalingTls);
  const isEncrypted = security === "encrypted";
  const label =
    security === "encrypted"
      ? t("call.encrypted")
      : security === "keysInClear"
        ? t("call.keysExposed")
        : t("call.notEncrypted");
  // Only SDES encrypts; a stored "dtls" account was migrated to disabled.
  const tooltip =
    security === "encrypted"
      ? t("call.encryptedTooltip")
      : security === "keysInClear"
        ? t("call.keysExposedTooltip")
        : srtpMode === "sdes" || srtpMode === "sdes-required"
          ? t("call.notEncryptedRefused")
          : t("call.notEncryptedOff");
  const palette = isEncrypted ? theme.palette.success : theme.palette.warning;
  // The main shades are pale enough to wash out on the light background.
  const color = theme.palette.mode === "dark" ? palette.main : palette.dark;
  const Icon = isEncrypted ? LockIcon : LockOpenIcon;

  return (
    <Tooltip title={tooltip} placement="bottom">
      <Box
        tabIndex={0}
        aria-label={`${label}. ${tooltip}`}
        sx={{
          display: "inline-flex",
          alignItems: "center",
          gap: 0.5,
          px: 0.875,
          py: 0.3,
          borderRadius: "12px",
          minHeight: 24,
          bgcolor: alpha(palette.main, 0.1),
          border: "1px solid",
          borderColor: alpha(palette.main, 0.25),
          cursor: "default",
          transition: "all 0.2s ease",
          flexShrink: 0,
        }}
      >
        <Icon sx={{ fontSize: 13, color }} />
        <Typography
          variant="caption"
          sx={{
            fontSize: "0.68rem",
            fontWeight: 600,
            letterSpacing: "0.02em",
            color,
            lineHeight: 1.2,
          }}
        >
          {label}
        </Typography>
      </Box>
    </Tooltip>
  );
}

export function CallScreen() {
  const { t } = useTranslation();
  const captions = useCaptionsStore((s) => s.enabled);
  const activeCall = useAppStore((s) => s.activeCall);
  const video = useVideoStatus(activeCall?.id);
  const notice = useVideoStore((s) => s.notice?.callId === activeCall?.id ? s.notice?.key : null);
  const sharing = useVideoStore((s) => !!activeCall && s.owner === activeCall.id);
  const accounts = useAppStore((s) => s.accounts);
  const theme = useTheme();
  const elapsed = useCallTimer(activeCall?.connectTime ?? null);
  const [keypadOpen, setKeypadOpen] = useState(false);
  const [sent, setSent] = useState<SentDigits | null>(null);
  // The company directory's photo for the caller, when no personal contact
  // has the number.
  const who = useCallerDisplay(activeCall);
  const photo = useDirectoryPhoto(who?.entry, 192, activeCall?.accountId);
  // Read once a second while the call is up, for the quality indicator.
  const health = useCallHealth(
    activeCall?.id ?? null,
    activeCall?.state === "connected" || activeCall?.state === "held",
  );

  if (!activeCall || !who) return null;
  const layout = callLayout(keypadOpen);
  const sentDigits = digitsFor(sent, activeCall.id);

  const comingBack = returningLabelKey(activeCall);
  // An outgoing call the phone system refused: why, instead of "Call ended".
  const failureText =
    activeCall.state === "ended" && activeCall.failure
      ? callFailureText(
          activeCall.failure,
          activeCall.remoteUri,
          accounts.find((a) => a.id === activeCall.accountId),
          (key, values) => (values ? t(key, values) : t(key)),
        )
      : null;
  const receiving = activeCall.direction === "inbound" && activeCall.state === "incoming"
    ? receivingLineLabel(accounts, activeCall.accountId, t("provision.line"))
    : null;
  const initials = callerInitials(who.secondary ? who.primary : null);

  // `held` is the source of truth for hold; the "held" state exists but the
  // backend never emits it, so a held call stays state "connected" with
  // held = true. Treat it as connected-but-on-hold.
  const isConnected = activeCall.state === "connected" || activeCall.state === "held";
  const isRinging =
    activeCall.state === "dialing" || activeCall.state === "ringing";
  const isOnHold = activeCall.held;
  const showVideo = !isOnHold && !video?.paused && !layout.showKeypad && (sharing || !!video?.canReceive);
  const inlineIdentity = showVideo || layout.showKeypad;
  const compact = inlineIdentity || (isConnected && captions);
  // Leave room for the transcript, all twelve keys and verification warnings.
  const showAvatar = layout.showAvatar && !compact && !(isConnected && activeCall.callerTrust === "failed");
  const accountSrtpMode: SrtpMode =
    accounts.find((a) => a.id === activeCall.accountId)?.srtpMode ?? "disabled";

  return (
    <Box
      sx={{
        ...callScreenLayout,
        height: "100%",
        display: "flex",
        flexDirection: "column",
        alignItems: "center",
        justifyContent: "center",
        px: 2,
        background: `radial-gradient(ellipse at 50% 0%, ${alpha(theme.palette.primary.main, 0.1)} 0%, transparent 70%)`,
      }}
    >
      {/* Only this area may scroll at extreme text sizes. The keypad, badges
          and call controls must never be clipped to make the avatar fit. */}
      <Box sx={{
        width: "100%", minHeight: 0, flex: "1 1 auto", maxHeight: showVideo ? "none" : 500,
        overflowY: "auto", display: "flex", flexDirection: "column", alignItems: "center",
        gap: compact ? 0.5 : 1.75,
        "& > :first-child": { mt: "auto" },
        "& > :last-child": { mb: "auto" },
      }}>
        <Box
          sx={{
            flexShrink: layout.showKeypad ? 1 : 0,
            overflowY: layout.showKeypad ? "auto" : "visible",
            width: "100%", display: "flex", flexDirection: "column",
            alignItems: "center", gap: compact ? 0.25 : 0.875,
            "& > *": { flexShrink: 0 },
            pt: showAvatar ? (isRinging ? 3 : 1) : 0,
            pb: layout.showKeypad ? 0 : 0.5,
          }}
        >
          {showAvatar && (
            <motion.div
              animate={
                isRinging
                  ? {
                      scale: [1, 1.06, 1],
                      boxShadow: [
                        `0 0 0 0 ${alpha(theme.palette.primary.main, 0.3)}`,
                        `0 0 0 20px ${alpha(theme.palette.primary.main, 0)}`,
                        `0 0 0 0 ${alpha(theme.palette.primary.main, 0)}`,
                      ],
                    }
                  : {}
              }
              transition={isRinging ? { duration: 1.5, repeat: Infinity } : {}}
              style={{ borderRadius: "50%", flexShrink: 0 }}
            >
              <Avatar
                src={photo ?? undefined}
                alt={photo ? who.primary : undefined}
                sx={{
                  width: "var(--call-avatar)",
                  height: "var(--call-avatar)",
                  bgcolor: alpha(theme.palette.primary.main, 0.12),
                  color: "primary.main",
                  fontSize: "var(--call-avatar-font)",
                  fontWeight: 400,
                  fontFamily: "inherit",
                  mb: 0.5,
                }}
              >
                {initials ?? (
                  <PersonIcon
                    aria-hidden
                    sx={{ fontSize: "calc(var(--call-avatar) * 0.55)" }}
                  />
                )}
              </Avatar>
            </motion.div>
          )}

          {/* Reserve room for the timer beside the name in compact views.
              Allow SIP addresses to wrap so the domain stays visible. */}
          <Box sx={inlineIdentity ? {
            display: "flex", flexWrap: who.primary.includes("@") ? "wrap" : "nowrap",
            alignItems: "center", justifyContent: "center", width: "100%", columnGap: 1.5, rowGap: 0.25,
          } : { display: "contents" }}>
            <Typography
              variant="h5"
              noWrap={!who.primary.includes("@")}
              title={who.secondary ?? who.primary}
              sx={{
                maxWidth: "100%",
                ...(inlineIdentity ? { fontSize: "1.1rem" } : {}),
                ...(who.primary.includes("@") && {
                  overflowWrap: "anywhere", overflow: "hidden", display: "-webkit-box",
                  WebkitBoxOrient: "vertical", WebkitLineClamp: 2,
                }),
                flexShrink: inlineIdentity ? 1 : 0,
                fontWeight: 500,
                color: "text.primary",
                textAlign: "center",
                letterSpacing: "-0.01em",
                "@media (max-height: 680px)": { fontSize: inlineIdentity ? "1rem" : "1.25rem" },
              }}
            >
              <CallerLabel text={who.primary} />
            </Typography>
            {who.secondary && !inlineIdentity && (
              <Typography
                variant="body2"
                title={who.secondary}
                noWrap
                sx={{ maxWidth: "100%", flexShrink: 0, color: "text.secondary", mt: -0.5, fontVariantNumeric: "tabular-nums" }}
              >
                {who.secondary}
              </Typography>
            )}

            <Box sx={{ display: "flex", flexWrap: "wrap", flexShrink: 0, maxWidth: "100%", gap: 1, alignItems: "center", justifyContent: "center" }}>
              <Typography
                variant="body2"
                sx={{
                  flexShrink: 0,
                  maxWidth: "100%",
                  textAlign: "center",
                  overflowWrap: "anywhere",
                  color: isConnected ? "primary.main" : "text.secondary",
                  fontVariantNumeric: "tabular-nums",
                  fontWeight: isConnected ? 500 : 400,
                }}
              >
                {activeCall.directSip && <>{t("dialer.directSip")} · </>}
                {comingBack
                  ? t(comingBack)
                  : activeCall.state === "incoming" && activeCall.moveId
                  ? activeCall.moveAuto
                    ? t("callMove.moving")
                    : t("callMove.movingFrom", { device: activeCall.moveFrom || t("callMove.anotherDevice") })
                  : activeCall.state === "ended" && activeCall.movedTo
                  ? t("callMove.movedTo", { device: activeCall.movedTo })
                  : failureText
                  ? <Box component="span" role="alert" sx={{ color: "error.main", fontWeight: 500 }}>{failureText}</Box>
                  : isOnHold
                  ? t("call.onHold")
                  : isConnected
                    ? elapsed
                    : stateMessageKeys[activeCall.state]
                      ? t(stateMessageKeys[activeCall.state])
                      : ""}
                {receiving && <> · <Box component="span" sx={{ color: "primary.main", fontWeight: 600 }}>{receiving}</Box></>}
              </Typography>
              {activeCall.recording && <RecordingIndicator />}
            </Box>
          </Box>

          {notice && isConnected && !(layout.showKeypad && notice === "video.audioOnly") && (
            <Typography role="status" variant="caption" color="text.secondary" align="center"
              sx={{ display: "flex", alignItems: "center", gap: 0.75, lineHeight: 1.35 }}>
              <VideocamOffOutlinedIcon sx={{ fontSize: 16 }} />
              {t(notice)}
            </Typography>
          )}

          {isConnected && (
            <Box sx={{ display: "flex", gap: 0.75, flexWrap: "wrap", alignItems: "flex-start", justifyContent: "center", flexShrink: 0 }}>
              <EncryptionIndicator
                srtpMode={accountSrtpMode}
                srtpActive={activeCall.srtpActive}
                signalingTls={activeCall.signalingTls}
              />
              <CallQualityIndicator reading={health} />
            </Box>
          )}

          {activeCall.callerTrust && (
            <CallerTrustBadge trust={activeCall.callerTrust} attestation={activeCall.attestation} />
          )}
        </Box>

        {showVideo && <VideoView callId={activeCall.id} />}

        {isConnected && layout.showMeter && !showVideo && (
          <Box sx={{ width: "100%", maxWidth: 270, px: 1, flexShrink: 0 }}>
            <AudioLevelMeter compact inline />
          </Box>
        )}

        {isConnected && layout.showMeter && <CaptionPanel callId={activeCall.id} />}

        {layout.showKeypad && (
          <InCallKeypad
            digits={sentDigits}
            onDigit={(d) => {
              setSent((prev) => appendSent(prev, activeCall.id, d));
              sipSendDtmf(activeCall.id, d).catch(() => {});
            }}
          />
        )}
      </Box>

      <Box sx={{ width: "100%", maxWidth: 360, flexShrink: 0 }}>
        <CallControls
          compact={compact}
          keypadOpen={keypadOpen}
          onToggleKeypad={() => setKeypadOpen((open) => !open)}
        />
      </Box>
    </Box>
  );
}
