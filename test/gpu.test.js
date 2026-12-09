import {test} from 'node:test';
import assert from 'node:assert/strict';
import {parseGpuLine} from '../src/models/gpu.js';
import {gpuStats} from '../src/control-api.js';

test('GPU probe maps memory, utilization and temperature', () => {
  assert.deepEqual(parseGpuLine('12227, 1400, 10827, 5, 61'), {total:12227, used:1400, free:10827, util:5, temp:61});
});

test('a driver without temperature keeps the rest of the probe', () => {
  assert.deepEqual(parseGpuLine('12227, 1400, 10827, 5, [N/A]'), {total:12227, used:1400, free:10827, util:5, temp:null});
  assert.deepEqual(parseGpuLine('12227, 1400, 10827, 5'), {total:12227, used:1400, free:10827, util:5, temp:null});
});

test('malformed probe lines are rejected instead of producing NaN telemetry', () => {
  assert.equal(parseGpuLine(''), null);
  assert.equal(parseGpuLine('[N/A], 1400, 10827, 5, 61'), null);
});

test('gpuStats exposes the structured status fields and keeps temp nullable', () => {
  assert.deepEqual(gpuStats({total:12227, used:1400, free:10827, util:5}), {used:1400, total:12227, free:10827, util:5, temp:null});
  assert.deepEqual(gpuStats({total:1, used:2, free:3, util:4, temp:55}), {used:2, total:1, free:3, util:4, temp:55});
  assert.equal(gpuStats(null), null);
});
