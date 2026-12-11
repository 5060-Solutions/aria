import type { ReactNode } from "react";
import { Avatar, type SxProps, type Theme } from "@mui/material";
import { useDirectoryPhoto } from "../../hooks/useDirectory";
import type { DirectoryPerson, PhotoSize } from "../../utils/directory";

/**
 * An avatar that shows a company directory photo when the person has one and
 * `children` (initials, an icon, a flag) otherwise or while it loads.
 */
export function DirectoryAvatar({
  person,
  accountId,
  size = 96,
  alt,
  sx,
  children,
}: {
  person: DirectoryPerson | null | undefined;
  accountId?: string | null;
  size?: PhotoSize;
  alt?: string;
  sx?: SxProps<Theme>;
  children?: ReactNode;
}) {
  const photo = useDirectoryPhoto(person, size, accountId);
  return (
    <Avatar src={photo ?? undefined} alt={photo ? (alt ?? person?.display_name) : undefined} sx={sx}>
      {children}
    </Avatar>
  );
}
