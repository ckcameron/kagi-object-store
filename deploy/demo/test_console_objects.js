// SPDX-License-Identifier: CC-BY-NC-SA-4.0
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');
const { test } = require('node:test');
const { TextEncoder } = require('node:util');
const source = fs.readFileSync(path.join(__dirname, '../../src/webui.rs'), 'utf8');
const helpers = source.slice(source.indexOf('function retentionDeadline('), source.indexOf('let editingBucket=null;')) +
  source.slice(source.indexOf('function objectPath('), source.indexOf('async function objects(){'));
const context = vm.createContext({ TextEncoder });
vm.runInContext(helpers, context);
const { retentionDeadline, objectPath } = context;
const epoch = value => Date.parse(value);

test('UTC calendar periods clamp to the last valid day', () => {
  assert.equal(retentionDeadline(1, 'months', epoch('2024-01-31T12:34:56Z')), epoch('2024-02-29T12:34:56Z'));
  assert.equal(retentionDeadline(1, 'months', epoch('2023-01-31T12:34:56Z')), epoch('2023-02-28T12:34:56Z'));
  assert.equal(retentionDeadline(1, 'years', epoch('2024-02-29T00:00:00Z')), epoch('2025-02-28T00:00:00Z'));
});
test('fixed minutes, hours and 24-hour days', () => {
  const now = epoch('2024-03-10T02:30:00Z');
  for (const [unit, ms] of Object.entries({ minutes: 60000, hours: 3600000, days: 86400000 }))
    assert.equal(retentionDeadline(2, unit, now), now + 2 * ms);
});
test('reject invalid, nonfinite, fractional, negative and out-of-range duration', () => {
  const now = epoch('2024-01-01T00:00:00Z');
  for (const amount of [0, -1, 0.5, NaN, Infinity, Number.MAX_SAFE_INTEGER])
    assert.throws(() => retentionDeadline(amount, 'years', now));
  assert.throws(() => retentionDeadline(1, 'seconds', now));
});
test('object paths retain slashes, Unicode, and special characters', () => {
  assert.equal(objectPath('b/../a ?#%é'), '/ui/api/object-data/b%2F..%2Fa%20%3F%23%25%C3%A9');
  assert.equal(objectPath('b/a', true), '/ui/api/object/b%2Fa');
  for (const key of ['', '.', '..', '/', 'a\n', 'x'.repeat(4097)])
    assert.throws(() => objectPath(key));
});
