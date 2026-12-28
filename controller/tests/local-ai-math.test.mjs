import assert from 'node:assert/strict';
import test from 'node:test';
import '../dashboard/local-ai-math.js';

const {bytesToGb, chart, recentSample, stateLabel, tokensIn, totalTokens, writingRate} = globalThis.LocalAiMath;

test('writing rate follows growth while an answer is in progress', () => {
  assert.equal(writingRate([{task: 1, tokens: 10}], [{task: 1, tokens: 17}], 2), 3.5);
});

test('finished tasks do not count and a newly started answer contributes its full count', () => {
  assert.equal(writingRate([{task: 1, tokens: 11}], [{task: 2, tokens: 4}], 2), 2);
});

test('a reused task with a smaller counter is treated as new', () => {
  assert.equal(writingRate([{task: 4, tokens: 30}], [{task: 4, tokens: 2}], 2), 1);
});
test('known totals include answers that finish between samples', () => {
  assert.equal(writingRate([{task: 1, tokens: 10}], [{task: 2, tokens: 4}], 2, 100, 110), 2);
  assert.equal(writingRate([{task: 1, tokens: 10}], [], 2, 100, 110), 0);
});

test('a falling aggregate falls back to task deltas', () => {
  assert.equal(writingRate([{task: 4, tokens: 4}], [{task: 4, tokens: 10}], 2, 90, 80), 3);
});

test('unknown is a chart gap and idle is zero', () => {
  assert.equal(writingRate([{task: 1, tokens: 10}], null, 2), null);
  assert.equal(writingRate(null, [{task: 1, tokens: 10}], 2), null);
  assert.equal(writingRate(null, [], 2), 0);
});

test('several slots contribute only their observed growth and total includes active tokens', () => {
  const previous = [{task: 1, tokens: 5}, {task: 2, tokens: 7}];
  const current = [{task: 1, tokens: 9}, {task: 2, tokens: 10}, {task: 3, tokens: 2}];
  assert.equal(writingRate(previous, current, 3), 3);
  assert.equal(tokensIn(current), 21);
  assert.equal(totalTokens(100, current), 121);
});

test('memory is shown in binary gigabytes with a GB label', () => {
  assert.equal(bytesToGb(20 * 1024 ** 3), 20);
  assert.equal(Number(bytesToGb(32.7e9).toFixed(1)), 30.5);
});

test('unknown activity remains Running while known idle is Idle', () => {
  assert.equal(stateLabel('running', null), 'Running');
  assert.equal(stateLabel('running', []), 'Idle');
  assert.equal(stateLabel('not running', null), 'Not running');
  assert.equal(stateLabel('sleeping', []), 'Sleeping');
});

test('samples older than ten seconds are ignored', () => {
  const sample = {at: 1000};
  assert.equal(recentSample(sample, 11000), sample);
  assert.equal(recentSample(sample, 11001), null);
  assert.equal(recentSample(sample, 999), null);
});

test('chart scale is rounded and unknown samples remain gaps across servers', () => {
  const model = chart([
    {at: 0, servers: [{name: 'Fast', rate: null}, {name: 'Slow', rate: null}, {name: 'Offline', rate: null}]},
    {at: 30000, servers: [{name: 'Fast', rate: 38}, {name: 'Slow', rate: 12}, {name: 'Offline', rate: null}]},
    {at: 60000, servers: [{name: 'Fast', rate: null}, {name: 'Slow', rate: 10}, {name: 'Offline', rate: null}]}
  ]);
  assert.equal(model.maximum, 50);
  assert.equal(model.midpoint, 25);
  assert.equal(model.spanSeconds, 60);
  assert.deepEqual(model.series[0].points.map(point => point.at), [0, 30000, 60000]);
  assert.deepEqual(model.series.map(item => item.rates), [[null, 38, null], [null, 12, 10], [null, null, null]]);
  assert.equal(model.series[0].current, null);
  assert.equal(model.series[1].current, 10);
  assert.equal(model.hasValues, true);
});
