import { useState } from "react";
import { CircularProgress, IconButton, ListItemText, Menu, MenuItem, Tooltip, Typography } from "@mui/material";
import PhoneForwardedIcon from "@mui/icons-material/PhoneForwarded";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../stores/appStore";
import { useCallMoveStore } from "../../stores/callMoveStore";
import { useCallFromDeviceStore } from "../../stores/callFromDeviceStore";
import { useMoveMailbox } from "../../hooks/useCallMove";
import { destinationOf, offerable, placeableDevices } from "../../utils/callFromDevice";

/**
 * "Call from <device>": rings another of the user's devices through the PBX and
 * has it dial `target` (a number or a dial URI). Shown only for an account that
 * has a PBX session, and lists only the devices the PBX says can place calls.
 */
export function CallFromDeviceMenu({ target, size = "small" }: { target: string; size?: "small" | "medium" }) {
  const { t } = useTranslation();
  const mailbox = useMoveMailbox();
  const devices = useCallMoveStore((s) => s.devices);
  const current = useCallMoveStore((s) => s.current);
  const requesting = useCallFromDeviceStore((s) => s.requesting);
  const [anchor, setAnchor] = useState<HTMLElement | null>(null);
  const [loading, setLoading] = useState(false);
  const [failed, setFailed] = useState(false);
  const ownDomain = useAppStore((s) => s.accounts.find((a) => a.id === s.activeAccountId)?.domain ?? "");
  const destination = destinationOf(target, ownDomain);

  // An emergency number is dialed on the phone itself, never through the PBX.
  if (!mailbox || !offerable(destination)) return null;

  const open = async (el: HTMLElement) => {
    setAnchor(el);
    setLoading(true);
    setFailed(false);
    const store = useCallMoveStore.getState();
    // This device's own id is read too, so it is never offered to itself.
    const [, listed] = await Promise.all([store.ensureCurrent(mailbox), store.loadDevices(mailbox)]);
    setFailed(!listed);
    setLoading(false);
  };
  const offered = placeableDevices(devices, current);

  return (
    <>
      <Tooltip title={t("callFromDevice.title")}>
        <span>
          <IconButton
            size={size}
            disabled={requesting}
            aria-label={t("callFromDevice.title")}
            aria-haspopup="menu"
            onClick={(e) => {
              e.stopPropagation();
              void open(e.currentTarget);
            }}
          >
            <PhoneForwardedIcon fontSize={size === "small" ? "small" : "medium"} />
          </IconButton>
        </span>
      </Tooltip>
      <Menu anchorEl={anchor} open={Boolean(anchor)} onClose={() => setAnchor(null)} onClick={(e) => e.stopPropagation()}>
        {loading && (
          <MenuItem disabled>
            <CircularProgress size={18} />
          </MenuItem>
        )}
        {!loading && failed && (
          <MenuItem disabled>
            <Typography variant="body2">{t("callFromDevice.devicesUnavailable")}</Typography>
          </MenuItem>
        )}
        {!loading && !failed && offered.length === 0 && (
          <MenuItem disabled>
            <Typography variant="body2">{t("callFromDevice.noDevices")}</Typography>
          </MenuItem>
        )}
        {!loading &&
          !failed &&
          offered.map((d) => (
            <MenuItem
              key={d.registrationId}
              onClick={() => {
                setAnchor(null);
                void useCallFromDeviceStore.getState().start(mailbox, d, destination);
              }}
            >
              <ListItemText>{t("callFromDevice.callFrom", { device: d.label || t("callMove.anotherDevice") })}</ListItemText>
            </MenuItem>
          ))}
      </Menu>
    </>
  );
}
