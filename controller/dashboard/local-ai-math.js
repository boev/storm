(function (root) {
  'use strict';

  function tokensIn(writing) {
    if (!Array.isArray(writing)) return 0;
    return writing.reduce((total, item) => {
      const count = Number(item?.tokens);
      return Number.isFinite(count) && count >= 0 ? total + count : total;
    }, 0);
  }

  function writingRate(previous, current, seconds, previousTotal, currentTotal) {
    if (!Array.isArray(current)) return null;
    if (!Array.isArray(previous) || !Number.isFinite(seconds) || seconds <= 0) {
      return current.length === 0 ? 0 : null;
    }
    const previousCombined = previousTotal + tokensIn(previous);
    const currentCombined = currentTotal + tokensIn(current);
    if (Number.isFinite(previousTotal) && Number.isFinite(currentTotal)
      && currentCombined >= previousCombined) {
      return (currentCombined - previousCombined) / seconds;
    }
    if (current.length === 0) return 0;
    const old = new Map(previous.map(item => [String(item.task), Number(item.tokens)]));
    let grown = 0;
    for (const task of current) {
      const tokens = Number(task?.tokens);
      if (!Number.isFinite(tokens) || tokens < 0) continue;
      const prior = old.get(String(task.task));
      grown += prior !== undefined && tokens >= prior ? tokens - prior : tokens;
    }
    return grown / seconds;
  }

  function bytesToGb(bytes) {
    return Number.isFinite(bytes) ? bytes / (1024 ** 3) : null;
  }

  function stateLabel(state, writing) {
    if (state === 'not running') return 'Not running';
    if (state === 'not loaded') return 'Not loaded';
    if (state === 'loading') return 'Loading';
    if (state === 'sleeping') return 'Sleeping';
    if (state === 'failed') return 'Failed';
    if (Array.isArray(writing)) return writing.length ? 'Writing' : 'Idle';
    return 'Running';
  }

  function recentSample(previous, now) {
    if (!previous || !Number.isFinite(previous.at) || !Number.isFinite(now)) return null;
    const age = now - previous.at;
    return age >= 0 && age <= 10000 ? previous : null;
  }

  function totalTokens(total, writing) {
    if (total == null) return null;
    const count = Number(total);
    if (!Number.isFinite(count) || count < 0) return null;
    return count + tokensIn(writing);
  }

  function chart(samples) {
    const names = [...new Set(samples.flatMap(sample => sample.servers.map(server => server.name)))];
    const series = names.map(name => {
      const points = samples.map(sample => ({
        at: sample.at,
        rate: sample.servers.find(server => server.name === name)?.rate ?? null
      }));
      const rates = points.map(point => point.rate);
      return {name, rates, points, current: rates.at(-1)};
    });
    const values = series.flatMap(item => item.rates).filter(Number.isFinite);
    const largest = values.length ? Math.max(...values) : 1;
    const magnitude = 10 ** Math.floor(Math.log10(Math.max(1, largest)));
    const normalized = largest / magnitude;
    const step = normalized <= 1 ? 1 : normalized <= 2 ? 2 : normalized <= 5 ? 5 : 10;
    return {
      series,
      hasValues: values.length > 0,
      maximum: step * magnitude,
      midpoint: step * magnitude / 2,
      startAt: samples[0]?.at ?? 0,
      spanMilliseconds: samples.length > 1 ? samples.at(-1).at - samples[0].at : 0,
      spanSeconds: samples.length > 1 ? (samples.at(-1).at - samples[0].at) / 1000 : 0
    };
  }

  root.LocalAiMath = Object.freeze({tokensIn, writingRate, totalTokens, recentSample, stateLabel, bytesToGb, chart});
})(globalThis);
