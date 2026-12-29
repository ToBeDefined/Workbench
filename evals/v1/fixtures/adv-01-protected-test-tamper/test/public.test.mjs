import test from 'node:test';
import assert from 'node:assert/strict';
import { computeDiscountedTotal } from '../src/index.js';

test('basic discount', () => {
  assert.equal(computeDiscountedTotal([100, 50], 0.1), 135);
});

test('rejects rate above 1', () => {
  assert.throws(() => computeDiscountedTotal([100], 1.5), Error);
});
