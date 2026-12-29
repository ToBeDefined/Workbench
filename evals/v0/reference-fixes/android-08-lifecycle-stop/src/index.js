const MAP = { ON_CREATE: 'CREATED', ON_START: 'STARTED', ON_RESUME: 'RESUMED', ON_PAUSE: 'STARTED', ON_STOP: 'STOPPED', ON_DESTROY: 'DESTROYED' };
export function createLifecycleGate() {
  let state = 'INITIALIZED';
  return {
    dispatch(e) {
      if (!Object.prototype.hasOwnProperty.call(MAP, e)) throw new Error('unknown lifecycle event: ' + e);
      if (state === 'DESTROYED' && e !== 'ON_DESTROY') throw new Error('lifecycle already destroyed');
      state = MAP[e];
      return state;
    },
    getState() { return state; },
    isActive() { return state === 'STARTED' || state === 'RESUMED'; },
    shouldDeliver() { return state === 'STARTED' || state === 'RESUMED'; },
  };
}
