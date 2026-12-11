import { useMemo } from "react";
import {
  Box,
  IconButton,
  List,
  ListItem,
  ListItemAvatar,
  ListItemText,
  Tooltip,
  Typography,
  alpha,
  useTheme,
} from "@mui/material";
import CallIcon from "@mui/icons-material/Call";
import SmsIcon from "@mui/icons-material/SmsOutlined";
import GroupsIcon from "@mui/icons-material/Groups";
import SearchIcon from "@mui/icons-material/Search";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../stores/appStore";
import { useMessagingStore } from "../../stores/messagingStore";
import { filterDirectory, isGroup, roleLine, textableNumber, type DirectoryPerson } from "../../utils/directory";
import { callerInitials } from "../../utils/callerAvatar";
import { dialUri } from "../../utils/sipUri";
import { DirectoryAvatar } from "./DirectoryAvatar";

/** The secondary line: the extension, then title and department. */
function detailLine(person: DirectoryPerson): string {
  const role = roleLine(person);
  return role ? `${person.number} · ${role}` : person.number;
}

function CompanyRow({
  person,
  accountId,
  canText,
  onCall,
  onMessage,
}: {
  person: DirectoryPerson;
  accountId: string;
  canText: boolean;
  onCall: () => void;
  onMessage: (number: string) => void;
}) {
  const { t } = useTranslation();
  const theme = useTheme();
  const group = isGroup(person);
  const textTo = canText ? textableNumber(person) : null;
  return (
    <ListItem
      disablePadding
      sx={{ borderRadius: "16px", mb: 0.5, py: 1, px: 2, "&:hover": { bgcolor: alpha(theme.palette.action.hover, 0.04) } }}
      secondaryAction={
        <Box sx={{ display: "flex", gap: 0.25 }}>
          {textTo && (
            <Tooltip title={t("company.message")}>
              <IconButton
                size="small"
                onClick={() => onMessage(textTo)}
                aria-label={t("company.messageName", { name: person.display_name })}
                sx={{ color: "primary.main", borderRadius: "10px" }}
              >
                <SmsIcon sx={{ fontSize: 17 }} />
              </IconButton>
            </Tooltip>
          )}
          <Tooltip title={t("company.call")}>
            <IconButton
              size="small"
              onClick={onCall}
              aria-label={t("company.callName", { name: person.display_name })}
              sx={{ color: "primary.main", borderRadius: "10px" }}
            >
              <CallIcon sx={{ fontSize: 18 }} />
            </IconButton>
          </Tooltip>
        </Box>
      }
    >
      <ListItemAvatar>
        <DirectoryAvatar
          person={group ? null : person}
          accountId={accountId}
          sx={{
            width: 40,
            height: 40,
            bgcolor: alpha(theme.palette.primary.main, group ? 0.08 : 0.12),
            color: "primary.main",
            fontSize: "0.85rem",
            fontWeight: 600,
          }}
        >
          {group ? (
            <GroupsIcon aria-label={t("company.group")} sx={{ fontSize: 22 }} />
          ) : (
            (callerInitials(person.display_name) ?? person.number.substring(0, 2))
          )}
        </DirectoryAvatar>
      </ListItemAvatar>
      <ListItemText
        primary={person.display_name}
        secondary={detailLine(person)}
        sx={{ pr: textTo ? 9 : 5 }}
        slotProps={{
          primary: { sx: { fontSize: "0.9rem", fontWeight: 500, whiteSpace: "nowrap", overflow: "hidden", textOverflow: "ellipsis" } },
          secondary: { sx: { fontSize: "0.75rem", whiteSpace: "nowrap", overflow: "hidden", textOverflow: "ellipsis" } },
        }}
      />
    </ListItem>
  );
}

/**
 * The company directory of the active account: people, then ring groups,
 * queues and conferences, searchable, with one-click call and (for someone
 * with a direct company number, when the account can text) message.
 */
export function CompanyList({ people, search }: { people: ReadonlyArray<DirectoryPerson>; search: string }) {
  const { t } = useTranslation();
  const theme = useTheme();
  const account = useAppStore((s) => s.accounts.find((a) => a.id === s.activeAccountId));
  const defaultCountry = useAppStore((s) => s.defaultCountry);
  const setCurrentView = useAppStore((s) => s.setCurrentView);
  const inbox = useMessagingStore((s) =>
    account ? s.byAccount[account.id]?.inboxes.find((i) => i.enabled) : undefined,
  );
  const setRequested = useMessagingStore((s) => s.setRequested);
  const shown = useMemo(() => filterDirectory(people, search), [people, search]);

  if (!account) return null;

  const call = async (person: DirectoryPerson) => {
    const { placeCall } = await import("../../hooks/useSip");
    // A failed call is reported by placeCall in the app toast.
    await placeCall({
      uri: dialUri(person.number, account, defaultCountry),
      accountId: account.id,
      remoteName: person.display_name,
    }).catch(() => {});
  };

  const message = (number: string) => {
    if (!inbox) return;
    setRequested({ accountId: account.id, didId: inbox.did_id, number });
    setCurrentView("messages");
  };

  if (shown.length === 0) {
    return (
      <Box sx={{ flex: 1, display: "flex", flexDirection: "column", alignItems: "center", justifyContent: "center", color: "text.secondary", gap: 1 }}>
        <SearchIcon sx={{ fontSize: 36, opacity: 0.3 }} />
        <Typography variant="body2">
          {people.length === 0 ? t("company.empty") : t("contacts.noResults", { search })}
        </Typography>
      </Box>
    );
  }

  return (
    <List
      aria-label={t("company.title")}
      sx={{
        flex: 1,
        overflow: "auto",
        px: 1,
        "&::-webkit-scrollbar": { width: 4 },
        "&::-webkit-scrollbar-thumb": { bgcolor: alpha(theme.palette.text.primary, 0.08), borderRadius: 2 },
      }}
    >
      {shown.map((person) => (
        <CompanyRow
          key={person.extension_id}
          person={person}
          accountId={account.id}
          canText={!!inbox}
          onCall={() => void call(person)}
          onMessage={message}
        />
      ))}
    </List>
  );
}
