// Run with: node --test scripts/release-notes.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { toPlainNotes, FALLBACK_NOTES } from './release-notes.mjs';

const generated = `<!-- Release notes generated using configuration in .github/release.yml at v0.8.12 -->

## What's Changed
### Other
* Avoid false failures when Cloudflare accepts a build by @joshelson in https://github.com/5060-Solutions/aria/pull/176
* fix(sip): retry accounts stuck in registration error, harden DNS, keep a log file by @joshelson in https://github.com/5060-Solutions/aria/pull/177
* chore(release): 0.8.12 by @joshelson in https://github.com/5060-Solutions/aria/pull/178


**Full Changelog**: https://github.com/5060-Solutions/aria/compare/v0.8.11...v0.8.12`;

test('keeps user-facing pull requests as plain bullets without authors or links', () => {
  assert.equal(
    toPlainNotes(generated),
    [
      '- Retry accounts stuck in registration error, harden DNS, keep a log file',
      '- Avoid false failures when Cloudflare accepts a build',
    ].join('\n'),
  );
});

test('lists new features before fixes and drops housekeeping', () => {
  const md = [
    '* fix(calls): file a returning call again by @a in https://x/pull/1',
    '* chore(deps): December dependency updates by @a in https://x/pull/2',
    '* feat(calls): show when a call is coming back to you by @a in https://x/pull/3',
    '* docs(readme): install section by @a in https://x/pull/4',
    '* build(deps): bump tauri to 2.13.0 by @dependabot[bot] in https://x/pull/5',
    '* style: cargo fmt by @a in https://x/pull/6',
    '* feat: caller verification header by @a in https://x/pull/7',
  ].join('\n');
  assert.equal(
    toPlainNotes(md),
    [
      '- Show when a call is coming back to you',
      '- Caller verification header',
      '- File a returning call again',
    ].join('\n'),
  );
});

test('keeps a breaking-change marker out of the text', () => {
  assert.equal(
    toPlainNotes('* feat(sip)!: drop UDP by @a in https://x/pull/9'),
    '- Drop UDP',
  );
});

test('falls back to a generic line when nothing user-facing changed', () => {
  assert.equal(
    toPlainNotes('* chore(release): 0.8.13 by @a in https://x/pull/10'),
    FALLBACK_NOTES,
  );
  assert.equal(toPlainNotes(''), FALLBACK_NOTES);
});
