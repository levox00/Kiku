import { readFileSync, renameSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { ChannelType } from 'discord.js';
import { applyVoiceAction } from './voice-actions.js';
import { FRIENDSHIP_LEVELS } from './brain.js';
import { activeActions, defaults, escalation, match, validate } from './moderation-rules.js';
import { moderationPermissions, refreshBot } from './moderation-permissions.js';

const snowflake = /^\d{17,20}$/;
const outcomes = new Map([
  ['preview', 'Preview only'],
  ['review', 'Held for review · No action'],
  ['banter-off', 'Skipped · Banter off'],
  ['below-minimum', 'Skipped · Below the friendship minimum'],
  ['unavailable', 'Skipped · Friendship unavailable'],
  ['applied', 'Applied'],
  ['protected', 'Skipped a protected member'],
  ['inactive', 'Call or permissions changed'],
  ['missing-permission', 'Check Discord permissions and role order'],
  ['invalid-destination', 'Choose a different, available voice channel'],
  ['already-set', 'Already set'],
  ['discord-error', 'Discord request failed'],
  ['score-error', 'Could not read points'],
  ['save-error', 'Could not save points · Check Discord before retrying'],
  ['cooldown', 'Point recorded · Repeated action on cooldown'],
]);

export class VoiceModeration {
  constructor({ dataDir, client, operators, store, apply = applyVoiceAction, log = console.log, now = Date.now }) {
    Object.assign(this, { client, operators, store, apply, log, now });
    this.file = join(dataDir, 'moderation.json');
    this.rules = new Map();
    this.lastResult = new Map();
    this.cooldowns = new Map();
    this.pending = new Map();
    this.previewScores = new Map();
    this.seen = new WeakMap();
    this.unverified = new WeakSet();
    try {
      const saved = JSON.parse(readFileSync(this.file, 'utf8'));
      for (const [guildId, settings] of Object.entries(saved)) {
        if (!snowflake.test(guildId)) continue;
        try { this.rules.set(guildId, validate(settings)); }
        catch { log('[Moderation] Invalid server rules disabled. Check Discord → Moderation in Studio.'); }
      }
    } catch (error) {
      if (error.code !== 'ENOENT') log('[Moderation] Settings unreadable. Voice moderation is off.');
    }
  }

  control({ method, body, url }) {
    const guilds = this.client.guilds.cache;
    if (method === 'GET' && url?.searchParams.has('refreshPermissions')) {
      const guildId = url.searchParams.get('refreshPermissions');
      const guild = guilds.get(guildId);
      if (!snowflake.test(guildId) || !guild?.available) throw new Error('Choose an available server.');
      return refreshBot(guild).then(ok => {
        // A later settings response must not quietly restore stale green
        // checks after the operator just learned that verification failed.
        if (ok) this.unverified.delete(guild);
        else this.unverified.add(guild);
        return this.snapshot();
      });
    }
    if (method === 'POST') {
      const guildId = body?.guildId;
      const guild = guilds.get(guildId);
      if (!guild?.available || typeof guildId !== 'string' || !snowflake.test(guildId)) {
        throw new Error('Choose an available server.');
      }
      if (Object.hasOwn(body, 'resetPoints')) {
        if (body.settings !== undefined || !this.store?.resetModerationScore(guildId, body.resetPoints)) {
          throw new Error('Could not reset these points. Refresh and try again.');
        }
        this.lastResult.set(guildId, 'Serious · Points cleared');
      } else {
        const settings = validate(body.settings, guild);
        if (!settings.previewOnly && activeActions(settings).some(a => a === 'kick' || a === 'ban')
            && body.confirmDestructive !== true) {
          throw new Error('Confirm that Kiku may kick or ban a speaker on this server.');
        }
        const next = new Map(this.rules).set(guildId, settings);
        try {
          writeFileSync(this.file + '.tmp', JSON.stringify(Object.fromEntries(next), null, 2), { mode: 0o600 });
          // Extending or disabling expiry must never bring back an old strike.
          const prior = this.rules.get(guildId)?.serious.resetMinutes;
          const interval = settings.serious.resetMinutes;
          if (prior && (!interval || interval > prior)) {
            this.store.discardExpiredModerationScores(guildId, prior, this.now());
          }
          renameSync(this.file + '.tmp', this.file);
        } catch {
          throw new Error('Could not save the voice moderation settings.');
        }
        this.rules = next;
        this.previewScores.delete(guildId);
        this.lastResult.delete(guildId);
      }
    } else if (method !== 'GET') throw new Error('Use GET or POST.');

    return this.snapshot();
  }

  snapshot() {
    return { ok: true, servers: [...this.client.guilds.cache.values()].filter(g => g.available).map(g => {
      const settings = this.rules.get(g.id) ?? defaults();
      const rooms = [...g.channels.cache.values()].filter(c => c.type === ChannelType.GuildVoice);
      return {
        id: g.id, name: g.name,
        voiceChannels: rooms.map(c => ({ id: c.id, name: c.name })),
        permissions: moderationPermissions(g, rooms, this.unverified.has(g)),
        settings, bonds: this.store?.friendships?.(g.id) ?? [],
        points: this.store?.moderationScores?.(g.id, settings.serious.resetMinutes, this.now()) ?? [],
        lastResult: this.lastResult.get(g.id) ?? '',
      };
    }) };
  }

  // The speaking model receives only a tone cue. The separate tool pass
  // can flag a category, never choose a target, sanction or point amount.
  seriousTone(guildId, text, channelId) {
    return !this.rules.get(guildId)?.previewOnly && this.seriousMatch(guildId,text,channelId);
  }

  seriousMatch(guildId, text, channelId) {
    const rules = this.rules.get(guildId);
    if (this.safety && channelId && !this.safety.allows(this.safety.settings(guildId,'safety'),channelId,'serious')) return false;
    return !!rules && !!text && match(rules, text)?.category === 'serious';
  }

  funnyBlock(guildId, userId, settings) {
    try {
      const { score, banter } = this.store.friendship(guildId, userId);
      if (!Number.isFinite(score) || typeof banter !== 'boolean') return 'unavailable';
      if (!banter) return 'banter-off';
      if (score < FRIENDSHIP_LEVELS[settings.funnyMinBond]) return 'below-minimum';
      return null;
    } catch { return 'unavailable'; }
  }

  notice(guildId) {
    const rules = this.rules.get(guildId);
    if (!rules) return '';
    const actions = activeActions(rules);
    if (!actions.length) return '';
    if (rules.previewOnly) return 'Voice moderation is in preview. Matches are logged without your words or user ID.';
    const scored = rules.serious.enabled && rules.serious.action === 'points';
    const list = actions.map(a => a === 'warn' ? 'ping and warn' : a === 'timeout' ? 'time out' : a);
    return 'Voice moderation is on.' + (scored ? ' Kiku tracks moderation points on this server.' : '')
      + ` Kiku may ${list.join(' or ')} you when your speech matches a rule.`;
  }

  // Accept a final only once per stream, including when a worker repeats an item.
  // Never use the spoken text as the key: saying the same thing twice is valid.
  duplicate(session, userId, eventId) {
    if (!eventId) return false;
    let ids = this.seen.get(session);
    if (!ids) this.seen.set(session, ids = new Set());
    const id = `${userId}:${eventId}`;
    if (ids.has(id)) return true;
    ids.add(id);
    if (ids.size > 256) ids.delete(ids.values().next().value);
    return false;
  }

  async onFinal({ session, userId, text, isCurrent, eventId }) {
    const { guildId } = session;
    const settings = this.rules.get(guildId);
    if (!text || !isCurrent()) return;
    const policy = this.safety?.settings(guildId,'safety');
    const hit = settings && match(settings, text);
    if (hit?.category==='reported') {
      // Preserve explicit safety-review history, never assign points or
      // dispatch the configured consequence for a report.
      if (settings.previewOnly || !this.safety?.hold(policy,guildId,userId,text) ||
          this.duplicate(session,userId,eventId)) return;
      return this.processHit({session,userId,text,isCurrent},settings,policy,
        {category:'serious',hits:0,reviewOnly:true});
    }
    if ((!hit && !policy?.enabled) || this.duplicate(session,userId,eventId)) return;
    if (!hit) return this.safety.observe({session,userId,text,isCurrent},policy);
    return this.processHit({session,userId,text,isCurrent},settings,policy,hit);
  }

  contextChoices({session,userId,text},cfg) {
    const g = session.guildId, rules = this.rules.get(g);
    if (!cfg.enabled || cfg.tools==='off' || !cfg.toolVoice || !rules || !text || match(rules,text)) return [];
    const policy = this.safety?.settings(g,'safety');
    const allowed = category=>!this.safety || this.safety.allows(policy,session.channelId,category);
    const kinds = [];
    if (cfg.contextSerious && rules.serious.enabled && allowed('serious')) kinds.push('serious');
    if (cfg.contextFunny && rules.funny.enabled && allowed('funny') && !this.funnyBlock(g,userId,rules)) kinds.push('funny');
    return kinds;
  }

  async onContext(final,category,cfg,expected) {
    const {session,userId,eventId,isCurrent} = final;
    const rules = this.rules.get(session.guildId);
    if (!eventId || rules!==expected || !isCurrent() || !this.contextChoices(final,cfg).includes(category) ||
        this.duplicate(session,userId,'context:'+eventId)) return;
    const policy = this.safety?.settings(session.guildId,'safety');
    return this.processHit(final,rules,policy,{category,hits:1},cfg);
  }

  async processHit({session,userId,text,isCurrent},settings,policy,hit,context) {
    const {guildId} = session;
    const { category, hits } = hit;
    if (this.safety && !this.safety.allows(policy,session.channelId,category)) return;
    const key = `${guildId}:${userId}`;
    const now = this.now();
    const rule = settings[category];
    const current = () => this.rules.get(guildId) === settings && this.safety?.settings(guildId,'safety') === policy
      && this.now() - now < 10000 && isCurrent();
    const report = (action, result, score = '') => {
      const summary = [context && 'Context',category === 'funny' ? 'Funny' : 'Serious', score, action,
        outcomes.get(result) ?? 'Skipped'].filter(Boolean).join(' · ');
      if (this.rules.get(guildId) === settings) this.lastResult.set(guildId, summary);
      this.log(`[Moderation] ${summary}`);
      if (this.safety && ['applied','review','already-set','cooldown'].includes(result))
        this.safety.record(guildId,userId,summary,true,policy);
      return summary;
    };
    const blocked = () => category === 'funny' ? this.funnyBlock(guildId, userId, settings) : null;
    const block = blocked();
    if (block) return report(rule.action, block);
    if (context && (settings.previewOnly || context.tools!=='auto' || !context.contextLive)) return report(rule.action,'preview');
    if (settings.previewOnly) {
      if (rule.action !== 'points') return report(rule.action, 'preview');
      return this.preview(guildId, userId, rule, hits, now, report);
    }

    for (const [id, until] of this.cooldowns) if (until <= now) this.cooldowns.delete(id);
    const previous = this.pending.get(key);
    if (rule.action !== 'points' && (previous || this.cooldowns.has(key))) return;
    // Serialize a speaker's finals across Discord I/O. A second insult can
    // escalate immediately even while the warning is still being delivered.
    const run = async () => {
      if (previous) await previous;
      if (!current()) return;
      const perform = async (choice, points, valid = current) => {
        if (context) {
          const action=choice.action;
          if (['ban','kick'].includes(action) ||
              (['disconnect','timeout'].includes(action) && !context.contextRemoval) ||
              (['mute','deafen','move'].includes(action) && (!this.recovery || !context[action] ||
                !['both',category].includes(context.scope)))) return 'review';
        }
        try {
          return await this.apply({
            client: this.client, operators: this.operators, session, userId, category, points, recovery:this.recovery,
            action: choice.action, channelId: choice.channelId, timeoutMinutes: choice.timeoutMinutes,
            warning: rule.warning, isCurrent: () => valid() && !blocked(),
          });
        } catch { return 'discord-error'; }
      };
      if (category === 'serious' && (hit.reviewOnly || this.safety?.hold(policy,guildId,userId,text))) {
        if (this.cooldowns.get(key + ':review') > now) return;
        this.cooldowns.set(key + ':review',now+Math.max(10,settings.cooldownSeconds)*1000);
        const result = await perform({action:'count'},hits);
        return report('review',result === 'applied' ? 'review' : result);
      }
      if (rule.action === 'points') {
        return this.score({ guildId, userId, key, settings, hits, now, current, perform, report });
      }
      this.cooldowns.set(key, now + settings.cooldownSeconds * 1000);
      return report(rule.action, await perform(rule, hits));
    };
    const work = run();
    this.pending.set(key, work);
    try { return await work; }
    finally { if (this.pending.get(key) === work) this.pending.delete(key); }
  }

  preview(guildId, userId, rule, hits, now, report) {
    let scores = this.previewScores.get(guildId);
    if (!scores) this.previewScores.set(guildId, scores = new Map());
    const prev = scores.get(userId);
    const expired = prev && rule.resetMinutes && now - prev.at >= rule.resetMinutes * 60000;
    const { points, step, reset } = escalation(rule, expired ? 0 : prev?.points ?? 0, hits);
    if (reset) scores.delete(userId);
    else scores.set(userId, { points, at: now });
    return report(step?.action ?? 'count', 'preview', pointLabel(points, reset));
  }

  async score({ guildId, userId, key, settings, hits, now, current, perform, report }) {
    const rule = settings.serious;
    const read = () => this.store.moderationScore(guildId, userId, rule.resetMinutes, now);
    let before;
    try { before = read(); }
    catch { return report('points', 'score-error'); }
    const { points, step, reset } = escalation(rule, before, hits);
    const repeatKey = step && `${key}:step:${step.points}:${step.action}`;
    const cooling = step && (this.cooldowns.get(repeatKey) ?? 0) > now;
    // Even counting without a Discord write requires current mic, role and
    // immunity checks. A manual reset during member lookup cancels this final.
    const action = step && !cooling ? step : { action: 'count' };
    const result = await perform(action, points, () => current() && read() === before);
    if (result !== 'applied' && result !== 'already-set') return report(action.action, result);
    if (this.rules.get(guildId) !== settings) return;
    try {
      if (read() !== before) return;
      this.store.setModerationScore(guildId, userId, reset && !cooling ? 0 : points, now);
    } catch { return report(action.action, 'save-error'); }
    if (step && !cooling) {
      const until = now + settings.cooldownSeconds * 1000;
      this.cooldowns.set(repeatKey, until);
      this.cooldowns.set(key, until);
    }
    return report(step?.action ?? 'count', cooling ? 'cooldown' : result, pointLabel(points, reset && !cooling));
  }
}

function pointLabel(points, reset) {
  return `${points} ${points === 1 ? 'point' : 'points'}${reset ? ' → 0' : ''}`;
}
