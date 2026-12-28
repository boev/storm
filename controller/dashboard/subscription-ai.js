(function (root) {
  'use strict';

  const effortLevels = new Set(['off', 'minimal', 'low', 'medium', 'high', 'xhigh', 'max', 'persistent', 'auto']);

  function mapping(value) {
    if (value && typeof value === 'object' && !Array.isArray(value)) return value;
    if (typeof value !== 'string') return {};
    try {
      const parsed = JSON.parse(value);
      return parsed && typeof parsed === 'object' && !Array.isArray(parsed) ? parsed : {};
    } catch { return {}; }
  }

  function splitEffort(value) {
    if (typeof value !== 'string') return {selector: '', effort: null};
    if (value.startsWith('llama.cpp/')) return {selector: value, effort: null};
    const split = value.lastIndexOf(':');
    if (split > 0 && effortLevels.has(value.slice(split + 1))) {
      return {selector: value.slice(0, split), effort: value.slice(split + 1)};
    }
    return {selector: value, effort: null};
  }

  function options(snapshot, currentSelectors = []) {
    const signedIn = new Set((Array.isArray(snapshot?.providers) ? snapshot.providers : [])
      .filter(provider => provider?.auth_status === 'signed in')
      .map(provider => provider.provider));
    const hasProviderStatus = Array.isArray(snapshot?.providers);
    const current = new Set((Array.isArray(currentSelectors) ? currentSelectors : [currentSelectors])
      .map(selector => splitEffort(selector).selector));
    const selectors = new Set((Array.isArray(snapshot?.models) ? snapshot.models : [])
      .map(model => model?.selector).filter(selector => typeof selector === 'string'));
    const subscription = (Array.isArray(snapshot?.models) ? snapshot.models : [])
      .filter(model => typeof model?.selector === 'string' && typeof model?.provider === 'string')
      .filter(model => !hasProviderStatus || signedIn.has(model.provider))
      .filter(model => !/^(.*)-[0-9]{8}$/.test(model.selector) || !selectors.has(model.selector.replace(/-[0-9]{8}$/, '')) || current.has(model.selector))
      .map(model => ({
        group: 'Subscription',
        selector: model.selector,
        name: typeof model.name === 'string' ? model.name : model.selector,
        provider: model.provider,
        efforts: Array.isArray(model.efforts) ? model.efforts.filter(level => effortLevels.has(level)) : []
      }));
    const local = (Array.isArray(snapshot?.local_models) ? snapshot.local_models : [])
      .map(model => typeof model === 'string' ? {selector: model, name: model, id: model} : model)
      .filter(model => typeof model?.selector === 'string' && model.selector.startsWith('llama.cpp/'))
      .map(model => ({
        group: 'Local',
        selector: model.selector,
        name: typeof model.name === 'string' ? model.name : model.selector,
        id: typeof model.id === 'string' ? model.id : model.selector.slice('llama.cpp/'.length),
        provider: 'llama.cpp',
        efforts: []
      }));
    return {subscription, local};
  }

  function roleUses(models, role, provider, visited) {
    if (visited.has(role)) return false;
    const value = models[role];
    if (typeof value !== 'string') return false;
    visited.add(role);
    for (const raw of value.split(',')) {
      const selector = raw.trim();
      if (selector.startsWith('@')) {
        const alias = selector.slice(1).split(':', 1)[0];
        if (roleUses(models, alias, provider, visited)) return true;
        continue;
      }
      if (selector.slice(0, selector.indexOf('/')) === provider && selector.includes('/')) return true;
    }
    visited.delete(role);
    return false;
  }

  function rolesForProvider(input, provider) {
    const models = mapping(input);
    return Object.keys(models).filter(role => roleUses(models, role, provider, new Set()));
  }

  root.SubscriptionAi = Object.freeze({mapping, splitEffort, options, rolesForProvider});
})(globalThis);
