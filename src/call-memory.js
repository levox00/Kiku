// A consent request belongs to a specific microphone subscription. Neither
// joining the channel nor creating a roster entry can enable transcript storage.
export function callMemory({ current, store, client, now = Date.now }) {
  const grants = new WeakMap();

  function microphone(scope, userId) {
    const live = current();
    const session = live?.lease.current;
    if (!session || session.closed || scope !== session.guildId + ':' + userId) return;
    return session.mics.get(userId);
  }

  function allowed(scope, userId, mic) {
    const live = current();
    return mic && microphone(scope, userId) === mic && live.asr.enabled &&
      live.canListen(userId) && store.prefs(scope).autoMemory === true &&
      !store.profileRevoked(scope, userId);
  }

  async function refresh({ guildId, userId, scope = guildId + ':' + userId }, changed = false) {
    if (scope !== guildId + ':' + userId) return false;
    const mic = microphone(scope, userId);
    if (!mic) return false;
    grants.delete(mic);
    if (!store.prefs(scope).autoMemory) return true;
    if (!allowed(scope, userId, mic)) return false;
    // On a mid-call opt-in, exclude speech that began before the change.
    const since = changed ? now() : 0;
    const pending = client.grant({ scope, userId, name: mic.name });
    const grant = { since, pending };
    grants.set(mic, grant);
    try {
      await pending;
      return grants.get(mic) === grant && allowed(scope, userId, mic);
    } catch (error) {
      if (grants.get(mic) === grant) grants.delete(mic);
      throw error;
    }
  }

  return {
    onConsent: info => { refresh(info, !!info.resumed).catch(() => {}); },
    async changed(info) {
      if (info.domain !== 'autoMemory') return { applied: false };
      return { applied: await refresh(info, true) };
    },
    async ingest(args) {
      const { scope, speaker } = args;
      const mic = microphone(scope, speaker);
      const grant = grants.get(mic);
      if (!grant || !(args.atMs >= grant.since) || !allowed(scope, speaker, mic)) return;
      await grant.pending;
      if (grants.get(mic) !== grant || !allowed(scope, speaker, mic)) return;
      return client.ingestCallSegment(args);
    },
  };
}
