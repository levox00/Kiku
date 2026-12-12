import { readFileSync, renameSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { ChannelType } from 'discord.js';
import { applyVoiceAction } from './voice-actions.js';
import { FRIENDSHIP_LEVELS } from './brain.js';

const snowflake = /^\d{17,20}$/;
const categories = ['serious', 'funny'];
const actions = ['off', 'move', 'disconnect', 'mute', 'deafen'];
const cooldowns = [10, 30, 60, 120, 300];
const outcomes = new Map([
  ['preview', 'Preview only'],
  ['banter-off', 'Skipped · Banter off'],
  ['below-minimum', 'Skipped · Below the friendship minimum'],
  ['unavailable', 'Skipped · Friendship unavailable'],
  ['applied', 'Applied'],
  ['protected', 'Skipped a protected member'],
  ['inactive', 'Call or permissions changed'],
  ['missing-permission', 'Check channel permissions'],
  ['invalid-destination', 'Choose a different, available voice channel'],
  ['already-set', 'Already set'],
  ['discord-error', 'Discord request failed'],
]);

function defaults() {
  return {
    funny: { action: 'off', channelId: '', phrases: ['Kiku Abflug', 'Kiku eject me'] },
    serious: { action: 'off', channelId: '', phrases: ['du Idiot', 'you idiot'] },
    funnyMinBond: 'friend', previewOnly: true, cooldownSeconds: 60,
  };
}

// Only literal words are matched. A speaker cannot supply a target, a command
// or a regular expression. Keep accents and normalize ASR punctuation.
const words = text => text.normalize('NFKC').toLowerCase().replace(/[^\p{L}\p{M}\p{N}]+/gu, ' ').trim();

function validate(input, guild) {
  if (typeof input?.previewOnly !== 'boolean' || !cooldowns.includes(input.cooldownSeconds)) {
    throw new Error('Choose a preview mode and a supported cooldown.');
  }
  // Existing rules gain the same conservative minimum as new rules.
  const { funnyMinBond = 'friend' } = input;
  if (typeof funnyMinBond !== 'string' || !Object.hasOwn(FRIENDSHIP_LEVELS, funnyMinBond)) {
    throw new Error('Choose a minimum friendship level for Funny.');
  }
  const settings = { funnyMinBond, previewOnly: input.previewOnly, cooldownSeconds: input.cooldownSeconds };
  for (const category of categories) {
    const rule = input[category];
    if (!actions.includes(rule?.action)) throw new Error('Choose a valid voice action.');
    if (!Array.isArray(rule.phrases) || rule.phrases.length > 12 ||
        (rule.action !== 'off' && !rule.phrases.length)) {
      throw new Error('Enter 1–12 phrases for each enabled action.');
    }
    const phrases = rule.phrases.map(value => {
      if (typeof value !== 'string' || value.includes(',') || [...value.trim()].length > 64 ||
          (words(value).match(/[\p{L}\p{N}]/gu)?.length ?? 0) < 2) {
        throw new Error('Use 2–64 characters per phrase, including at least two letters or digits.');
      }
      return value.trim();
    });
    const channelId = rule.action === 'move' ? rule.channelId : '';
    if (rule.action === 'move' && (typeof channelId !== 'string' || !snowflake.test(channelId) ||
        (guild && guild.channels.cache.get(channelId)?.type !== ChannelType.GuildVoice))) {
      throw new Error('Choose a voice channel on this server.');
    }
    settings[category] = { action: rule.action, channelId, phrases };
  }
  return settings;
}

function match(settings, text) {
  const said = words(text);
  for (const category of categories) {
    const rule = settings[category];
    if (rule.action === 'off') continue;
    if (rule.phrases.some(phrase => category === 'funny'
      ? said === words(phrase) : ` ${said} `.includes(` ${words(phrase)} `))) return category;
  }
}

export class VoiceModeration {
  constructor({ dataDir, client, operators, store, apply = applyVoiceAction, log = console.log, now = Date.now }) {
    Object.assign(this, { client, operators, store, apply, log, now });
    this.file = join(dataDir, 'moderation.json');
    this.rules = new Map();
    this.lastResult = new Map();
    this.cooldowns = new Map();
    this.pending = new Set();
    try {
      const saved = JSON.parse(readFileSync(this.file, 'utf8'));
      for (const [guildId, settings] of Object.entries(saved)) {
        if (!snowflake.test(guildId)) continue;
        try { this.rules.set(guildId, validate(settings)); }
        catch { log('[Moderation] Invalid server rules disabled. Check Settings.'); }
      }
    } catch (error) {
      if (error.code !== 'ENOENT') log('[Moderation] Settings unreadable. Voice moderation is off.');
    }
  }

  control({ method, body }) {
    const guilds = this.client.guilds.cache;
    if (method === 'POST') {
      const guildId = body?.guildId;
      const guild = guilds.get(guildId);
      if (!guild?.available || typeof guildId !== 'string' || !snowflake.test(guildId)) {
        throw new Error('Choose an available server.');
      }
      const settings = validate(body.settings, guild);
      const next = new Map(this.rules).set(guildId, settings);
      try {
        writeFileSync(this.file + '.tmp', JSON.stringify(Object.fromEntries(next), null, 2), { mode: 0o600 });
        renameSync(this.file + '.tmp', this.file);
      } catch {
        throw new Error('Could not save the voice moderation settings.');
      }
      this.rules = next;
      this.lastResult.delete(guildId);
    } else if (method !== 'GET') throw new Error('Use GET or POST.');

    return { ok: true, servers: [...guilds.values()].filter(g => g.available).map(g => ({
      id: g.id, name: g.name,
      voiceChannels: [...g.channels.cache.values()].filter(c => c.type === ChannelType.GuildVoice)
        .map(c => ({ id: c.id, name: c.name })),
      settings: this.rules.get(g.id) ?? defaults(),
      bonds: this.store?.friendships(g.id) ?? [],
      lastResult: this.lastResult.get(g.id) ?? '',
    })) };
  }

  // The model receives a tone cue only. It cannot change a rule, grant
  // friendship or decide whether to run a Discord action.
  seriousTone(guildId, text) {
    const rules = this.rules.get(guildId);
    return !!rules && !rules.previewOnly && !!text && match(rules, text) === 'serious';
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
    if (!rules || categories.every(c => rules[c].action === 'off')) return '';
    if (rules.previewOnly) return 'Voice moderation is in preview. Matches are logged without your words or user ID.';
    const active = [...new Set(categories.map(c => rules[c].action).filter(a => a !== 'off'))];
    return `Voice moderation is on. Kiku may ${active.join(' or ')} you when your speech matches a rule.`;
  }

  async onFinal({ session, userId, text, isCurrent }) {
    const { guildId } = session;
    const settings = this.rules.get(guildId);
    if (!settings || !text || !isCurrent()) return;
    const category = match(settings, text);
    if (!category) return;
    const { action, channelId } = settings[category];
    const key = `${guildId}:${userId}`;
    const now = this.now();
    for (const [id, until] of this.cooldowns) if (until <= now) this.cooldowns.delete(id);
    // Reserve before any Discord I/O so duplicate finals cannot race. Preview
    // never contacts Discord, including role lookups, or consumes a live cooldown.
    const blocked = () => category === 'funny' ? this.funnyBlock(guildId, userId, settings) : null;
    let result = blocked();
    if (!result && settings.previewOnly) result = 'preview';
    if (!result) {
      if (this.pending.has(key) || this.cooldowns.has(key)) return;
      this.pending.add(key);
      this.cooldowns.set(key, now + settings.cooldownSeconds * 1000);
      try {
        result = await this.apply({
          client: this.client, operators: this.operators, session, userId, category, action, channelId,
          isCurrent: () => this.rules.get(guildId) === settings && this.now() - now < 10000 && isCurrent() && !blocked(),
        });
      } catch {
        result = 'discord-error';
      } finally {
        this.pending.delete(key);
      }
    }
    const summary = `${category === 'funny' ? 'Funny' : 'Serious'} · ${action} · ${outcomes.get(result) ?? 'Skipped'}`;
    if (this.rules.get(guildId) === settings) this.lastResult.set(guildId, summary);
    this.log(`[Moderation] ${summary}`);
  }
}
