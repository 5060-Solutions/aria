import { Box, Divider, Typography } from "@mui/material";
import { SettingsSwitch } from "./SettingsSwitch";
import { useTranslation } from "react-i18next";
import { useCallMoveStore } from "../../stores/callMoveStore";
import { useErgonomicsStore } from "../../stores/ergonomicsStore";
import { useMoveMailbox } from "../../hooks/useCallMove";
import { updatePlatform } from "../../stores/updateStore";
import { bleHintFor, type HandoffSettings } from "../../utils/callMove";

/** Settings for moving calls between this user's devices (`/me/call-handoff`). */
export function CallHandoff() {
  const { t } = useTranslation();
  const mailbox = useMoveMailbox();
  const handoff = useCallMoveStore((s) => s.handoff);
  const loaded = useCallMoveStore((s) => s.handoffLoaded);
  const save = useCallMoveStore((s) => s.saveHandoff);
  const bleAvailable = useCallMoveStore((s) => s.bleAvailable);
  const bleLocal = useErgonomicsStore((s) => s.bleProximity);
  const setBleLocal = useErgonomicsStore((s) => s.setBleProximity);
  const bleStatus = useCallMoveStore((s) => s.bleStatus);
  const bleProblem = bleHintFor(bleStatus);

  if (!mailbox) return null;
  const set = (patch: Partial<HandoffSettings>) => void save(mailbox, { ...handoff, ...patch });
  const disabled = !loaded;

  return (
    <>
      <Divider sx={{ my: 1.5 }} />
      <Typography variant="subtitle2">{t("callMove.settingsTitle")}</Typography>
      <SettingsSwitch
        id="handoff-nearby"
        label={t("callMove.suggestNearby")}
        hint={t("callMove.suggestNearbyHint")}
        checked={handoff.suggestNearby}
        disabled={disabled}
        onChange={(on) => set({ suggestNearby: on })}
      />
      <SettingsSwitch
        id="handoff-lock"
        label={t("callMove.autoMoveOnLock")}
        hint={t("callMove.autoMoveOnLockHint")}
        checked={handoff.autoMoveOnLock}
        disabled={disabled}
        onChange={(on) => set({ autoMoveOnLock: on })}
      />
      {/* Shown off and unavailable on a computer without Bluetooth support
          (a platform with no backend), rather than saved and silently doing nothing. It is on
          only when the account has it on and this computer was asked too:
          the OS's Bluetooth prompt appears only from this switch. */}
      <SettingsSwitch
        id="handoff-ble"
        label={t("callMove.ble")}
        hint={bleAvailable ? t("callMove.bleHint") : t("callMove.bleUnavailable")}
        checked={bleAvailable && handoff.bleOptIn && bleLocal}
        disabled={disabled || !bleAvailable}
        onChange={(on) => {
          setBleLocal(on);
          set({ bleOptIn: on });
        }}
      />
      {bleAvailable && (
        <Box component="details" sx={{ mt: 0.5, mb: 1, fontSize: "0.8rem", color: "text.secondary" }}>
          <Box component="summary" sx={{ cursor: "pointer", color: "primary.main", py: 0.5 }}>
            {t("callMove.bleDetails")}
          </Box>
          <Typography variant="caption" sx={{ display: "block", lineHeight: 1.5 }}>
            {t("callMove.bleLimits")}
          </Typography>
        </Box>
      )}
      {/* What the OS refused (permission, no radio) or that Windows could not
          advertise: said here, not only logged. */}
      {bleAvailable && handoff.bleOptIn && bleLocal && bleProblem && (
        <Typography id="handoff-ble-problem" role="status" variant="caption" sx={{ color: "error.main", display: "block" }}>
          {bleProblem === "permission" &&
            t(updatePlatform === "linux" ? "callMove.bleProblemPermissionLinux" : "callMove.bleProblemPermission")}
          {bleProblem === "restricted" && t("callMove.bleProblemRestricted")}
          {bleProblem === "noRadio" && t("callMove.bleProblemNoRadio")}
          {bleProblem === "other" && t("callMove.bleProblemOther")}
          {bleProblem === "advertising" && t("callMove.bleAdvertisingFailed")}
        </Typography>
      )}
    </>
  );
}
