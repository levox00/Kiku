import { callMemoryOn } from './store.js';

// Grants belong to active microphone subscriptions only. A roster entry
// never grants access, and each server member can disable their own memory.
export function callMemory({ current, store, client, now = Date.now, liveProcessing = false, batchMs = 15000, ready = async()=>true }) {
  const grants = new WeakMap();

  function microphone(scope, userId) {
    const live = current();
    const session = live?.lease.current;
    if (!session || session.closed || scope !== (session.brainGuildId??session.guildId) + ':' + userId) return;
    if (session.local && userId!==session.owner) return;
    return session.mics.get(userId);
  }

  function allowed(scope, userId, mic) {
    const live = current();
    return mic && microphone(scope, userId) === mic && live.asr.enabled &&
      live.canListen(userId) && callMemoryOn(store.prefs(scope)) &&
      !store.profileRevoked(scope, userId);
  }

  async function refresh({ guildId, userId, scope = guildId + ':' + userId }, changed = false) {
    if (scope !== guildId + ':' + userId) return false;
    const mic = microphone(scope, userId);
    if (!mic) return false;
    grants.delete(mic);
    const prefs=store.prefs(scope);
    if (!callMemoryOn(prefs)) return true;
    if (!allowed(scope, userId, mic)) return false;
    // Grant creates a people row. Preserve the resolved default before that
    // row would make a legacy guest look like a prior Brain user.
    if (prefs.callMemory && !prefs.autoMemory) store.pinCallDefault(scope);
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

  // Coalesce final transcripts per microphone. Never keep transcript text in
  // a timer, alter the global voice-busy flag or force a quarantined batch.
  function schedule(grant,mic,scope,speaker,session) {
    if (!liveProcessing || !session?.startsWith(current()?.lease.current?.local?'local:':'discord:') || grant.timer) return;
    if (grant.running) { grant.again=true; return; }
    grant.timer=setTimeout(async()=>{
      grant.timer=null;
      grant.running=true;
      const valid=()=>grants.get(mic)===grant && allowed(scope,speaker,mic);
      try {
        if (!valid()) return;
        const status=await client.status();
        if (!valid()) return;
        if (status.scheduler?.processing || !(await ready())) {
          // Bounded retry during startup. The normal scheduler remains the fallback.
          if ((grant.retries??0)<2) { grant.again=true; grant.retries=(grant.retries??0)+1; }
          else if(valid())grant.builder='retry';
          return;
        }
        if (!valid()) return;
        grant.builder='processing';
        const reply=await client.process({scope,session,timeoutMs:125000});
        if(!valid())return;
        const row=reply?.results?.find(r=>r.scope===scope && r.session===session);
        const commit=row?.commit;
        if(row?.skipped==='quarantined')grant.builder='blocked';
        else if(!row || row.error || row.skipped)grant.builder='retry';
        else if(grant.again || (commit && commit.cursor<grant.latest))grant.builder='pending';
        else if(!commit || commit.created || commit.evidence_added)grant.builder='checked';
        else grant.builder=commit.filtered?'filtered':'empty';
      } catch {
        if(valid())grant.builder='retry';
        // Never log transcript text or replay on a timed-out commit.
      } finally {
        grant.running=false;
        if (grant.again && valid()) {
          grant.again=false;
          schedule(grant,mic,scope,speaker,session);
        }
      }
    },batchMs);
    grant.timer.unref?.();
  }

  return {
    grantFor(scope,userId) {
      const mic=microphone(scope,userId);
      return allowed(scope,userId,mic) ? grants.get(mic) : undefined;
    },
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
      const result=await client.ingestCallSegment(args);
      if (!result?.skipped && grants.get(mic)===grant && allowed(scope,speaker,mic)) {
        grant.retries=0;
        if(liveProcessing && Number.isSafeInteger(result?.id)){
          grant.latest=Math.max(grant.latest??0,result.id);
          if(!grant.running)grant.builder='pending';
        }
        schedule(grant,mic,scope,speaker,args.session);
      }
      return result;
    },
  };
}
