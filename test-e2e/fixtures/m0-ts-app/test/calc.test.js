import test from 'node:test';
import assert from 'node:assert/strict';
import { add, sub } from '../src/calc.js';

test('add returns sum of two numbers', () => {
  assert.equal(add(2, 3), 5);
  assert.equal(add(-1, 1), 0);
});

test('sub returns difference of two numbers', () => {
  assert.equal(sub(5, 3), 2);
  assert.equal(sub(3, 5), -2);
});
