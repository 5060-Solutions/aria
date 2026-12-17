/** Search localized labels only. Never open a page or inspect account values
 * to build the index. A section ID stays stable when the language changes. */
export type SettingsTerm = string | {
  id: string;
  label: string;
  terms: readonly string[];
};

interface SearchPage {
  title: string;
  terms: readonly SettingsTerm[];
}

interface Result<T> {
  page: T;
  match?: string;
  section?: string;
}

function normalize(text: string) {
  // Codec labels include a dot, but people often type "g711" or "g729".
  return text.toLowerCase().normalize("NFD").replace(/\p{M}/gu, "").replace(/\bg\.(?=\d)/g, "g");
}

function unmatched(words: string[], label: string) {
  const text = normalize(label);
  return words.filter(word => !text.includes(word));
}

/** Return one result per page. Rank page titles first, then matching settings
 * in menu order. All words must belong to one path through the menu. */
export function searchSettings<T extends SearchPage>(pages: readonly T[], query: string): Result<T>[] {
  const words = normalize(query).trim().split(/\s+/);
  const hits: Result<T>[] = [];
  const labels: Result<T>[] = [];
  for (const page of pages) {
    const missing = unmatched(words, page.title);
    if (!missing.length) {
      hits.push({ page });
      continue;
    }
    for (const term of page.terms) {
      if (typeof term === "string") {
        if (unmatched(missing, term).length) continue;
        labels.push({ page, match: term });
      } else {
        const rest = unmatched(missing, term.label);
        const match = rest.length
          ? term.terms.find(label => !unmatched(rest, label).length)
          : term.label;
        if (!match) continue;
        labels.push({ page, match, section: term.id });
      }
      break;
    }
  }
  return hits.concat(labels);
}
