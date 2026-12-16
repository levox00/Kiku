import { setTimeout as delay } from 'node:timers/promises';
import { spokenReply } from './spoken-reply.js';
import { resamplePcm16 } from './cascade.js';

// Integration turns never enter Cascade's personal conversation or Brain queue.
export class IntegrationDialog {
  constructor({live,cascade,tts,client,touch = () => {}}) {
    Object.assign(this,{live,cascade,tts,client,touch});
    this.stop = new AbortController();
  }
  async ask({system,prompt,signal,responseFormat}, taskRoute) {
    if (this.busy || this.stop.signal.aborted || (!taskRoute && this.cascade.dialog.audioInput) || this.cascade.active)
      throw new Error('Text dialogue unavailable.');
    this.busy = true;
    try {
      this.touch();
      const request = AbortSignal.any([this.stop.signal,AbortSignal.timeout(25000),...(signal ? [signal] : [])]);
      const api = taskRoute ? await taskRoute() : undefined;
      request.throwIfAborted();
      const result = await this.cascade.requestDialog([
        {role:'system',content:system},{role:'user',content:prompt},
      ],{api,signal:request,stream:false,maxTokens:400,temperature:responseFormat ? 0 : 0.45,responseFormat});
      const choice = (await result.json()).choices?.[0];
      if(responseFormat && choice?.finish_reason==='length')throw Error('Incomplete structured dialogue response.');
      const answer = choice?.message?.content;
      request.throwIfAborted();
      if (typeof answer !== 'string' || !answer.trim())
        throw new Error('No dialogue output.');
      let text = spokenReply(answer,true).replace(/[\p{Bidi_Control}]/gu,'').trim();
      if (!text || /<\/?think\b/iu.test(text)) throw new Error('No dialogue output.');
      // Some providers wrap even schema-constrained replies in a single
      // Markdown code block. Never extract commands from surrounding prose.
      if(responseFormat){
        const fenced=/^`{3}(?:json)?\s*\n(\{[\s\S]*\})\s*\n`{3}$/i.exec(text);
        if(fenced)text=fenced[1];
        // Keep fragments of private model output out of parser errors.
        try { JSON.parse(text); } catch { throw Error('Invalid structured dialogue response.'); }
      }
      return text;
    } finally { this.busy = false; }
  }
  interrupt() {
    this.waiting?.abort();
    this.playing?.abort();
  }
  close() {
    this.interrupt();
    this.stop.abort();
  }
  async speak({guildId,channelId,text,isCurrent,waitForReply=false}) {
    const call = this.live.lease.current;
    // A signal is detected on the same final that starts the normal reply.
    // Let that turn finish, then drop the reminder if anyone spoke again.
    if (waitForReply) {
      if (this.waiting || this.stop.signal.aborted || call?.pipeline !== 'cascade') return false;
      const waiting = this.waiting = new AbortController();
      const signal = AbortSignal.any([waiting.signal, AbortSignal.timeout(6000)]);
      try {
        do {
          await delay(100,undefined,{signal});
          if (!isCurrent() || this.live.lease.current !== call) return false;
        } while (this.playing || this.cascade.active || call.output?.buffer.length);
      } catch { return false; }
      finally { this.waiting = null; }
    }
    const valid = () => !this.stop.signal.aborted && call && this.live.lease.current === call && !call.modelPaused &&
      !call.closed && !call.setupPending && call.guildId === guildId && call.channelId === channelId &&
      call.connection?.state?.status === 'ready' && call.pipeline === 'cascade' && call.output &&
      this.client.guilds.cache.get(guildId)?.voiceStates.cache.get(this.client.user.id)?.channelId === channelId &&
      !this.cascade.active && isCurrent() === true;
    if (this.playing || !text || !valid() || call.output.buffer.length) return false;
    const controller = this.playing = new AbortController();
    const signal = AbortSignal.any([controller.signal,AbortSignal.timeout(30000)]);
    let queued = false;
    const clear = () => {
      if (queued && this.live.lease.current === call && !this.cascade.active) this.live.clearCascadeOutput();
    };
    signal.addEventListener('abort',clear,{once:true});
    const guard = setInterval(()=>{
      try { if (!valid()) controller.abort(); } catch { controller.abort(); }
    },20);
    try {
      for await (const pcm of this.tts.synthesize(text.slice(0,500),{signal})) {
        if (signal.aborted || !valid()) return false;
        const onFirstPlayout = !queued && this.cascade.onSpoken ? () => {
          if (!signal.aborted && this.live.lease.current===call && !call.closed) this.cascade.onSpoken(text.slice(0,500));
        } : undefined;
        queued = true;
        const frame = resamplePcm16(Buffer.from(pcm),this.tts.sampleRate ?? 24000,24000);
        if (!await this.live.playCascade(frame,{signal,onFirstPlayout})) return false;
      }
      if (!queued || signal.aborted || !valid()) return false;
      this.live.finishCascadeOutput();
      while (call.output.buffer.length && !signal.aborted && valid()) await delay(15,undefined,{signal});
      return !signal.aborted && valid();
    } catch { return false; }
    finally {
      clearInterval(guard);
      signal.removeEventListener('abort',clear);
      if (queued && call.output.buffer.length) clear();
      this.playing = null;
    }
  }
}
