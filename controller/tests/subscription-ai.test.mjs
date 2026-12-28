import assert from 'node:assert/strict';
import test from 'node:test';
import '../dashboard/subscription-ai.js';

const {mapping, options, rolesForProvider, splitEffort} = globalThis.SubscriptionAi;

test('model options keep signed-in live models and configured local model ids', () => {
  const grouped = options({
    providers: [
      {provider: 'anthropic', auth_status: 'signed in', accountId: 'private-fixture'},
      {provider: 'unavailable', auth_status: 'not signed in'}
    ],
    models: [
      {provider: 'anthropic', selector: 'anthropic/fixture', name: 'Fixture', efforts: ['high', 'unsupported'], accountId: 'private-fixture'},
      {provider: 'unavailable', selector: 'unavailable/hidden', efforts: []}
    ],
    local_models: [
      {selector: 'llama.cpp/fixture-local', id: 'fixture-local', name: 'Synthetic Local'}
    ]
  });
  assert.deepEqual(grouped.subscription.map(row => row.selector), ['anthropic/fixture']);
  assert.deepEqual(grouped.subscription[0].efforts, ['high']);
  assert.deepEqual(grouped.local.map(row => row.selector), ['llama.cpp/fixture-local']);
  assert.deepEqual(grouped.local[0].efforts, []);
  assert.equal(grouped.local[0].name, 'Synthetic Local');
  assert.equal(grouped.local[0].id, 'fixture-local');
  assert.equal(JSON.stringify(grouped).includes('private-fixture'), false);
});


test('local choices remain available when the subscription catalog fails', () => {
  const available = options({
    catalog_error: 'Model catalog unavailable',
    providers: [],
    models: [],
    local_models: [{selector: 'llama.cpp/demo', id: 'demo', name: 'Synthetic local'}]
  });
  assert.deepEqual(available.local.map(model => model.selector), ['llama.cpp/demo']);
});
test('role provider labels follow aliases and avoid cycles', () => {
  const models = {
    default: 'anthropic/fixture:high',
    coder: '@default',
    reviewer: '@cycle',
    cycle: '@reviewer'
  };
  assert.deepEqual(rolesForProvider(models, 'anthropic'), ['default', 'coder']);
  assert.deepEqual(rolesForProvider(JSON.stringify(models), 'anthropic'), ['default', 'coder']);
  assert.equal(mapping('{"default":"anthropic/fixture"}').default, 'anthropic/fixture');
});

test('effort suffix is kept separate from the model selector', () => {
  assert.deepEqual(splitEffort('anthropic/fixture:high'), {selector: 'anthropic/fixture', effort: 'high'});
  assert.deepEqual(splitEffort('anthropic/fixture'), {selector: 'anthropic/fixture', effort: null});
  assert.deepEqual(splitEffort('llama.cpp/model:high'), {selector: 'llama.cpp/model:high', effort: null});
});

test('dated duplicates are omitted except for the current model', () => {
  const snapshot = {
    providers: [{provider: 'anthropic', auth_status: 'signed in'}],
    models: [
      {provider: 'anthropic', selector: 'anthropic/claude-haiku-4-5', name: 'Haiku'},
      {provider: 'anthropic', selector: 'anthropic/claude-haiku-4-5-20251001', name: 'Haiku dated'}
    ]
  };
  assert.deepEqual(options(snapshot).subscription.map(row => row.selector), [
    'anthropic/claude-haiku-4-5'
  ]);
  assert.deepEqual(options(snapshot, 'anthropic/claude-haiku-4-5-20251001').subscription.map(row => row.selector), [
    'anthropic/claude-haiku-4-5',
    'anthropic/claude-haiku-4-5-20251001'
  ]);
});
