import assert from 'node:assert/strict';
import test from 'node:test';
import { PNG } from 'pngjs';
import { compare } from './check.mjs';

const blank = () => new PNG({ width: 1600, height: 1000 });
const expected = blank();
expected.data.fill(255);

test('identical RGBA bytes pass', () => {
  assert.equal(compare(expected, expected).count, 0);
});

test('one shade at the last pixel fails, including alpha', () => {
  const frame = blank();
  for (let c = 0; c < 4; c++) {
    expected.data.copy(frame.data);
    frame.data[frame.data.length - 4 + c]--;
    assert.equal(compare(expected, frame).count, 1);
  }
});

test('reject a different resolution even with the same pixel count', () => {
  const portrait = new PNG({ width: 1000, height: 1600 });
  assert.throws(() => compare(expected, portrait), /1600x1000/);
});
