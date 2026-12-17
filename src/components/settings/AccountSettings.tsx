import { useState, useEffect } from "react";
import {
  Box, Typography, Switch, Divider, alpha, useTheme, ButtonBase, ListItemText, ListItemIcon,
  Select, TextField, MenuItem, Button, CircularProgress, IconButton, Dialog,
  DialogTitle, DialogContent, DialogActions, Chip, Menu, InputAdornment, Tooltip,
} from "@mui/material";
import { useTranslation } from "react-i18next";
import { accountSections, type AccountSection } from "../../utils/accountSections";
import { stateColors, stateLabelsKeys } from "../layout/statusChip";
import { CallerLabel } from "../call/CallerLabel";
import { YourPhoto } from "./YourPhoto";
import LogoutIcon from "@mui/icons-material/Logout";
import AddIcon from "@mui/icons-material/Add";
import EditIcon from "@mui/icons-material/Edit";
import DeleteIcon from "@mui/icons-material/Delete";
import CheckCircleIcon from "@mui/icons-material/CheckCircle";
import VisibilityIcon from "@mui/icons-material/Visibility";
import VisibilityOffIcon from "@mui/icons-material/VisibilityOff";
import MoreVertIcon from "@mui/icons-material/MoreVert";
import PowerSettingsNewIcon from "@mui/icons-material/PowerSettingsNew";
import { log } from "../../utils/log";
import { useAppStore, saveAccountPassword, loadAccountPassword, deleteAccountPassword, getAccountWithPassword } from "../../stores/appStore";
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
import type { SipAccount, SrtpMode, TransportType, CodecConfig } from "../../types/sip";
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

export function AccountSettings({ initial }: { initial?: AccountSection }) {
  const theme = useTheme();
  const { t } = useTranslation();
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
  const [dialogOpen, setDialogOpen] = useState(false);
  const [editingAccount, setEditingAccount] = useState<SipAccount | null>(null);
  const [saving, setSaving] = useState(false);
  const [loadingPassword, setLoadingPassword] = useState(false);
  const [saveError, setSaveError] = useState<string | null>(null);
  const [section, setSection] = useState<AccountSection["id"]>("login");
  const [form, setForm] = useState<AccountFormData>(emptyForm);
  const [showPassword, setShowPassword] = useState(false);
  const [menuAnchor, setMenuAnchor] = useState<null | HTMLElement>(null);
  const [menuAccountId, setMenuAccountId] = useState<string | null>(null);
  const [removing, setRemoving] = useState<SipAccount | "all" | null>(null);

  useEffect(() => {
    let cancelled = false;
    if (editingAccount) {
      // Load password from secure storage when editing
      loadAccountPassword(editingAccount.id).then((password) => {
        if (cancelled) return;
        // The user can already be editing another section while the
        // keychain responds. Never overwrite those edits with the old values.
        setForm((previous) => ({ ...previous, password: password ?? "" }));
        setLoadingPassword(false);
      });
    }
    return () => { cancelled = true; };
  }, [editingAccount]);

  const resetForm = () => {
    setForm(emptyForm);
    setLoadingPassword(false);
    setSection("login");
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
    setSection(initial?.id ?? "login");
    setEditingAccount(account);
    setLoadingPassword(true);
    setForm({
      server: account.domain,
      username: account.username,
      password: "",
      displayName: account.displayName || "",
      authUsername: account.authUsername || "",
      authRealm: account.authRealm || "",
      transport: account.transport || "udp",
      port: account.port ?? 5060,
      registrar: account.registrar || "",
      outboundProxy: account.outboundProxy || "",
      pbxApiUrl: account.pbxApiUrl || "",
      autoRecord: account.autoRecord ?? false,
      ...toneFormFrom(account),
      srtpMode: normalizeSrtpMode(account.srtpMode),
      showCallerVerification: account.showCallerVerification ?? false,
      codecs: normalizeCodecs(account.codecs),
      autoCountryCode: account.autoCountryCode ?? false,
      stripPrefix: account.stripPrefix || "",
      prependPrefix: account.prependPrefix || "",
    });
    setSaveError(null);
    setDialogOpen(true);
  };

  const handleCloseDialog = () => {
    setDialogOpen(false);
    setEditingAccount(null);
    resetForm();
  };

  const canSave = form.server.trim() && form.username.trim() && form.password;

  const handleSaveAccount = async () => {
    if (!canSave || saving) return;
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
          // Editing a different account must not switch the outbound line.
          if (useAppStore.getState().activeAccountId === accountData.id) {
            await sipSetActiveAccount(accountData.id).catch(() => {});
          }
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

  const accountRow = (account: SipAccount) => {
    const isActive = account.enabled && account.id === activeAccountId;
    const status = getAccountStatus(account.id);
    const reconnect = !initial && isActive && (status === "error" || status === "unregistered");
    const name = account.displayName || account.username;
    const address = account.username + "@" + account.domain;
    const transport = account.transport.toUpperCase() + (account.port ? ":" + account.port : " (SRV)");
    const connection = reconnect ? t("settings.reconnect") : t(stateLabelsKeys[status]);
    const action = reconnect ? t("settings.reconnect") : initial || isActive || !account.enabled
      ? t("settings.editAccount") : t("settings.menu.switchAccount");

    return (
      <Box key={account.id} sx={{
        display: "flex", alignItems: "center", gap: 1, px: 1, py: 1.1, mb: 1,
        bgcolor: isActive ? (theme) => alpha(theme.palette.primary.main, 0.07) : "background.paper",
        border: "1px solid", borderRadius: "14px",
        borderColor: isActive ? (theme) => alpha(theme.palette.primary.main, 0.24) : "divider",
      }}>
        {isActive && <YourPhoto editable />}
        <Tooltip describeChild title={action} placement="bottom" enterDelay={700}>
          <ButtonBase
            aria-current={isActive || undefined}
            onClick={() => {
              if (reconnect) void handleReconnect(account.id);
              else if (initial || isActive || !account.enabled) handleOpenEditDialog(account);
              else void handleSwitchAccount(account.id);
            }}
            sx={{
              flex: 1, minWidth: 0, textAlign: "left", alignItems: "stretch", flexDirection: "column",
              borderRadius: "6px", gap: 0.25,
              "&.Mui-focusVisible": { outline: "2px solid", outlineColor: "primary.main" },
            }}
          >
            <Box component="span" sx={{ position: "absolute", width: 1, height: 1, overflow: "hidden", clipPath: "inset(50%)" }}>
              {action},{" "}
            </Box>
            <Box component="span" sx={{ display: "flex", alignItems: "center", gap: 0.75 }}>
              <Typography component="span" variant="body2" noWrap sx={{ fontWeight: 600 }}>{name}</Typography>
              {isActive && <CheckCircleIcon titleAccess={t("settings.menu.activeAccount")} color="primary" sx={{ fontSize: 15 }} />}
            </Box>
            <Typography component="span" variant="caption" color="text.secondary"
              sx={{ lineHeight: 1.35, overflowWrap: "anywhere" }}>
              <CallerLabel text={address} />
            </Typography>
            {account.enabled && (
              <Box component="span" sx={{ display: "flex", gap: 0.65, flexWrap: "wrap", alignItems: "center", mt: 0.25 }}>
                <Box component="span" sx={{ bgcolor: stateColors[status], borderRadius: "50%", width: 7, height: 7 }} />
                <Typography component="span" variant="caption" color={reconnect ? "primary.main" : "text.secondary"}>
                  {connection}{" · "}{transport}
                </Typography>
              </Box>
            )}
          </ButtonBase>
        </Tooltip>
        <IconButton
          size="small"
          onClick={(event) => handleOpenMenu(event, account.id)}
          aria-label={t("settings.menu.accountOptions", { name })}
          aria-haspopup="menu"
          aria-expanded={menuAccountId === account.id}
        >
          <MoreVertIcon fontSize="small" />
        </IconButton>
      </Box>
    );
  };

  return (
    <>
      {initial && accounts.length > 0 && (
        <Typography variant="body2" color="text.secondary" sx={{ mb: 1.5 }}>
          {t("settings.menu.editSection", { section: initial.label })}
        </Typography>
      )}
      {accounts.filter(a => a.enabled).map(accountRow)}
      {accounts.some(a => !a.enabled) && (
        <>
          <Typography variant="subtitle2" color="text.secondary" sx={{ mt: 2, mb: 1 }}>
            {t("settings.disabled")}
          </Typography>
          {accounts.filter(a => !a.enabled).map(accountRow)}
        </>
      )}
      {!accounts.length && (
        <Typography variant="body2" color="text.secondary" align="center" sx={{ py: 2 }}>
          {t("settings.noAccounts")}
        </Typography>
      )}
      <Button size="small" fullWidth variant="outlined" startIcon={<AddIcon />} onClick={handleOpenAddDialog}
        sx={{ py: 0.75, mt: 0.75, fontSize: "0.875rem" }}>
        {t("settings.addAccount")}
      </Button>
      {accounts.length > 0 && (
        <Button fullWidth size="small" color="error" startIcon={<LogoutIcon />} onClick={() => setRemoving("all")}
          sx={{ mt: 2, py: 0.75, fontSize: "0.875rem" }}>
          {t("settings.signOutAll")}
        </Button>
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
            setRemoving(accounts.find(a => a.id === menuAccountId) ?? null);
            handleCloseMenu();
          }}
          sx={{ color: "error.main" }}
        >
          <ListItemIcon><DeleteIcon fontSize="small" sx={{ color: "error.main" }} /></ListItemIcon>
          <ListItemText>{t("settings.delete")}</ListItemText>
        </MenuItem>
      </Menu>

      <Dialog open={!!removing} onClose={() => setRemoving(null)} aria-labelledby="account-removal-title">
        <DialogTitle id="account-removal-title">
          {t(removing === "all" ? "settings.menu.signOutConfirm" : "settings.menu.removeConfirm")}
        </DialogTitle>
        <DialogContent>
          {removing && removing !== "all" && (
            <Typography variant="body2" sx={{ mb: 1, overflowWrap: "anywhere" }}>{removing.username}@{removing.domain}</Typography>
          )}
          <Typography variant="body2" color="text.secondary">{t("settings.menu.removeDetails")}</Typography>
        </DialogContent>
        <DialogActions sx={{ flexWrap: "wrap", "& button": { px: 1.5, fontSize: "0.85rem" } }}>
          <Button autoFocus onClick={() => setRemoving(null)}>{t("common.cancel")}</Button>
          <Button color="error" onClick={() => {
            if (removing === "all") void handleSignOutAll();
            else if (removing) void handleDeleteAccount(removing.id);
            setRemoving(null);
          }}>
            {t(removing === "all" ? "settings.signOutAll" : "settings.delete")}
          </Button>
        </DialogActions>
      </Dialog>

      {/* Add/Edit Account Dialog */}
      <Dialog
        open={dialogOpen}
        onClose={saving ? undefined : handleCloseDialog}
        maxWidth="xs"
        fullWidth
        slotProps={{
          paper: { sx: { borderRadius: "20px", m: 1.5, width: "calc(100% - 24px)" } },
        }}
      >
        <DialogTitle sx={{ pb: 1 }}>
          {editingAccount ? t("settings.editAccount") : t("settings.addAccount")}
        </DialogTitle>
        <Box sx={{ px: 3, pb: 1.5 }}>
          <Select
            value={section}
            fullWidth
            size="small"
            inputProps={{ "aria-label": t("settings.menu.section") }}
            onChange={(event) => {
              setSection(event.target.value as AccountSection["id"]);
              setShowPassword(false);
            }}
            sx={{ borderRadius: "12px", fontSize: "0.9rem", bgcolor: "action.hover" }}
          >
            {accountSections(t).map(({ id, label }) => (
              <MenuItem key={id} value={id}>{label}</MenuItem>
            ))}
          </Select>
        </Box>
        <DialogContent key={section} dividers>
          <Box sx={{ display: "flex", flexDirection: "column", gap: 2, pt: 1 }}>
            {section === "login" && (
              <>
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
                  disabled={loadingPassword}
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
              </>
            )}
            {section === "connection" && (
              <>
                <Box sx={{ display: "flex", gap: 1.5 }}>
                  <TextField
                    label={t("wizard.transport")}
                    size="small"
                    select
                    value={form.transport}
                    onChange={(e) => update("transport", e.target.value)}
                    sx={{ ...inputSx, flex: 1, minWidth: 0 }}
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
                    sx={{ ...inputSx, width: 92 }}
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
                {/* SRTP Mode */}
                <Box sx={{ mt: 2 }}>
                  <Typography variant="body2" sx={{ color: "text.secondary", mb: 1 }}>
                    {t("settings.srtpMode")}
                  </Typography>
                  <Box sx={{ display: "flex", flexWrap: "wrap", gap: 1 }}>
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
                  <Typography variant="caption" sx={{ color: "text.secondary", mt: 0.5, display: "block" }}>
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
              </>
            )}
            {section === "calls" && (
              <>
                <Box sx={{ display: "flex", alignItems: "center", justifyContent: "space-between", mt: 1 }}>
                  <Typography variant="body2" sx={{ color: "text.secondary" }}>
                    {t("settings.autoRecord")}
                  </Typography>
                  <Switch
                    slotProps={{ input: { "aria-label": t("settings.autoRecord") } }}
                    checked={form.autoRecord}
                    onChange={(e) => setForm(f => ({ ...f, autoRecord: e.target.checked }))}
                    size="small"
                  />
                </Box>
                <Typography variant="caption" sx={{ color: "text.secondary", mt: -0.5 }}>
                  {t("settings.autoRecordNote")}
                </Typography>

                <Box sx={{ display: "flex", alignItems: "center", justifyContent: "space-between", mt: 1 }}>
                  <Typography variant="body2" sx={{ color: "text.secondary" }}>
                    {t("settings.recordingTone")}
                  </Typography>
                  <Switch
                    slotProps={{ input: { "aria-label": t("settings.recordingTone") } }}
                    checked={form.recordingTone}
                    onChange={(e) => setForm(f => ({ ...f, recordingTone: e.target.checked }))}
                    size="small"
                  />
                </Box>
                <Typography variant="caption" sx={{ color: "text.secondary", mt: -0.5 }}>
                  {t("settings.recordingToneNote")}
                </Typography>
                {form.recordingTone && (
                  <>
                    <Box sx={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
                      <Typography variant="body2" sx={{ color: "text.secondary" }}>
                        {t("settings.recordingToneRepeat")}
                      </Typography>
                      <Switch
                        slotProps={{ input: { "aria-label": t("settings.recordingToneRepeat") } }}
                        checked={form.recordingToneRepeatSecs > 0}
                        onChange={(e) => setForm(f => ({ ...f, ...withRepeat(f, e.target.checked) }))}
                        size="small"
                      />
                    </Box>
                    {form.recordingToneRepeatSecs > 0 && (
                      <Box sx={{ display: "flex", flexWrap: "wrap", gap: 1 }}>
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
                    slotProps={{ input: { "aria-label": t("settings.callerVerification") } }}
                    checked={form.showCallerVerification}
                    onChange={(e) => setForm(f => ({ ...f, showCallerVerification: e.target.checked }))}
                    size="small"
                  />
                </Box>
                <Typography variant="caption" sx={{ color: "text.secondary", mt: -0.5 }}>
                  {t("settings.callerVerificationNote")}
                </Typography>

              </>
            )}
            {section === "dialing" && (
              <>
                <Typography variant="caption" sx={{ color: "text.secondary", mb: 1, display: "block" }}>
                  {t("settings.dialingRulesNote")}
                </Typography>

                <Box sx={{ display: "flex", alignItems: "center", justifyContent: "space-between", mt: 0.5 }}>
                  <Typography variant="body2" sx={{ color: "text.secondary" }}>
                    {t("settings.autoCountryCode")}
                  </Typography>
                  <Switch
                    slotProps={{ input: { "aria-label": t("settings.autoCountryCode") } }}
                    checked={form.autoCountryCode}
                    onChange={(e) => setForm(f => ({ ...f, autoCountryCode: e.target.checked }))}
                    size="small"
                  />
                </Box>
                <Typography variant="caption" sx={{ color: "text.secondary", mt: -0.5, mb: 1 }}>
                  {t("settings.autoCountryCodeNote")}
                </Typography>

                <Box sx={{ display: "flex", flexDirection: "column", gap: 2, mt: 0.5 }}>
                  <TextField
                    label={t("settings.stripPrefix")}
                    size="small"
                    value={form.stripPrefix}
                    onChange={(e) => update("stripPrefix", e.target.value)}
                    placeholder={t("settings.stripPrefixPlaceholder")}
                    helperText={t("settings.stripPrefixHelper")}
                    sx={{ ...inputSx, flex: 1, minWidth: 0 }}
                  />
                  <TextField
                    label={t("settings.prependPrefix")}
                    size="small"
                    value={form.prependPrefix}
                    onChange={(e) => update("prependPrefix", e.target.value)}
                    placeholder={t("settings.prependPrefixPlaceholder")}
                    helperText={t("settings.prependPrefixHelper")}
                    sx={{ ...inputSx, flex: 1, minWidth: 0 }}
                  />
                </Box>
              </>
            )}
            {section === "codecs" && (
              <>
                <Typography variant="caption" sx={{ color: "text.secondary", mb: 1.5, display: "block" }}>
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
                            slotProps={{ input: { "aria-label": info.name } }}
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
              </>
            )}
          </Box>
        </DialogContent>
        {!canSave && !loadingPassword && section !== "login" && (
          <Typography variant="caption" sx={{ px: 3, pt: 1 }} color="text.secondary">
            {t("settings.menu.missingLogin")}
          </Typography>
        )}
        {saveError && (
          <Typography
            variant="caption"
            sx={{ px: 3, pb: 1, display: "block", color: "error.main" }}
          >
            {saveError}
          </Typography>
        )}
        <DialogActions sx={{ px: 2, py: 1, "& button": { px: 2 } }}>
          <Button disabled={saving} onClick={handleCloseDialog} sx={{ borderRadius: "12px" }}>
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
    </>
  );
}
