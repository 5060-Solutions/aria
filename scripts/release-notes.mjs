// Builds the plain-text release notes the in-app update window shows.
//
// GitHub's generated notes (from .github/release.yml) are markdown with an
// HTML comment, "by @user in <url>" on every line and the version-bump pull
// request. The update window prints text as-is, so this keeps only the
// user-facing pull request titles: new features first, then fixes, then
// anything without a conventional-commit type.
//
// Usage: node scripts/release-notes.mjs <tag> <owner/repo>
//   Prints the notes to stdout. Needs GITHUB_TOKEN (or a logged-in gh).

import { execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

export const FALLBACK_NOTES = '- Bug fixes and stability improvements';

const ENTRY = /^\* (.+?) by @\S+ in https?:\/\/\S+$/;
const TYPED = /^(\w+)(\([^)]*\))?!?:\s*(.+)$/;
const HIDDEN_TYPES = new Set(['chore', 'build', 'ci', 'docs', 'style', 'test', 'refactor']);
const ORDER = { feat: 0, fix: 1, perf: 1 };

function capitalize(text) {
  return text.charAt(0).toUpperCase() + text.slice(1);
}

export function toPlainNotes(markdown) {
  const entries = [];
  for (const line of markdown.split('\n')) {
    const match = ENTRY.exec(line.trim());
    if (!match) continue;
    const title = match[1].trim();
    const typed = TYPED.exec(title);
    const type = typed ? typed[1].toLowerCase() : null;
    if (type && HIDDEN_TYPES.has(type)) continue;
    const text = capitalize((typed ? typed[3] : title).trim());
    entries.push({ rank: ORDER[type] ?? 2, text, index: entries.length });
  }
  if (entries.length === 0) return FALLBACK_NOTES;
  entries.sort((a, b) => a.rank - b.rank || a.index - b.index);
  return entries.map((entry) => `- ${entry.text}`).join('\n');
}

function main([tag, repo]) {
  if (!tag || !repo) {
    console.error('usage: node scripts/release-notes.mjs <tag> <owner/repo>');
    process.exit(2);
  }
  const markdown = execFileSync(
    'gh',
    ['api', `repos/${repo}/releases/generate-notes`, '-f', `tag_name=${tag}`, '-q', '.body'],
    { encoding: 'utf8' },
  );
  process.stdout.write(`${toPlainNotes(markdown)}\n`);
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  main(process.argv.slice(2));
}
