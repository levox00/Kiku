import { ChannelType, Collection, PermissionFlagsBits as P } from 'discord.js';
import { FRIENDSHIP_LEVELS } from './brain.js';
import { input, number, option, select, toggle, words } from './integration-settings.js';

const slots = [1, 2, 3];
const examples = [['Applause', 'well done'], ['Victory', 'we won'], ['Oops', 'my bad']];
const phrases = value => String(value ?? '').split(/[,\n]/).map(words).filter(Boolean);
const request = text => /^(?:(?:spiel(?:e)?(?: den)?|play(?: the)?) )?sound(?:board)? (.+)$/u.exec(words(text))?.[1];
const usable = sound => sound && sound.available !== false && /^\d{1,20}$/.test(sound.soundId);

function sounds(guild, defaults) {
  const result = new Map();
  for (const sound of defaults?.values() ?? []) {
    if (usable(sound) && !sound.guildId) result.set(sound.soundId, sound);
  }
  for (const sound of guild.soundboardSounds?.cache?.values() ?? []) {
    if (usable(sound) && sound.guildId === guild.id) result.set(sound.soundId, sound);
  }
  return result;
}

export function soundboardPage({ guild, defaults }) {
  const options = [option('none', 'Off')];
  for (const sound of sounds(guild, defaults).values()) {
    options.push(option(sound.soundId, `${sound.name} · ${sound.guildId ? 'Server' : 'Discord'}`));
  }
  return {
    id: 'soundboard', title: 'Soundboard',
    description: 'Play Discord sounds in Kiku’s current call. Both Kiku and the speaker need Use Soundboard and Speak.',
    sections: [
      { title: 'Requests', description: 'Only people sharing their microphone with Kiku can request sounds.', fields: [
        toggle('enabled', 'Soundboard', 'Allow only the selected server sounds or Discord defaults.'),
        toggle('chatEnabled', 'Chat requests', 'Mention Kiku in the voice channel chat. Try “@Kiku sound Applause”.'),
        toggle('voiceEnabled', 'Voice requests', 'Say “Kiku, play sound Applause”.'),
        number('cooldownSeconds', 'Pause between sounds (s)', 'Shared across requests and automatic reactions on this server.', 30, 5, 600),
      ] },
      { title: 'Automatic reactions', description: 'Reactions use complete phrases in final speech and respect the speaker’s banter setting.', fields: [
        toggle('automatic', 'React to speech', 'Listen for phrases below without needing a direct request. Serious moderation matches are skipped.'),
        select('minimumBond', 'Minimum friendship', 'Applies to automatic reactions only.', [
          option('friend', 'Friend · 30+'), option('close', 'Close friend · 60+'), option('acquaintance', 'Acquaintance · 10+'), option('anyone', 'Anyone'),
        ]),
        number('chance', 'Reaction chance (%)', 'Probability of playing a sound after a matching phrase.', 25, 1, 100),
      ] },
      ...slots.map(n => ({
        title: `Sound ${n}`, description: 'Choose a sound, a request name and optional phrases for automatic reactions.',
        fields: [
          select('sound' + n, 'Sound', 'Choose from available Discord defaults and sounds on this server.', options),
          input('alias' + n, 'Request name', 'Use a distinct short name after “sound”.', examples[n - 1][0], 40),
          input('phrases' + n, 'Reaction phrases', 'Separate phrases with commas. Leave blank for requests only.', examples[n - 1][1], 300),
        ],
      })),
    ],
  };
}

export class IntegrationSoundboard {
  constructor({ client, settings, session, store, report = () => {}, now = Date.now, random = Math.random }) {
    Object.assign(this, { client, settings, session, store, report, now, random });
    this.defaults = new Collection();
    this.cooldowns = new Map();
    this.pending = new Set();
  }

  matches(text) { return !!request(text); }

  validate(policy, guild) {
    if (!policy.enabled) return;
    const choices = sounds(guild, this.defaults), aliases = new Set();
    for (const n of slots) {
      if (policy['sound' + n] === 'none') continue;
      const alias = words(policy['alias' + n]);
      if (!choices.has(policy['sound' + n])) throw new Error('Refresh and choose an available sound.');
      if (!alias || aliases.has(alias)) throw new Error('Each active sound needs a different request name.');
      aliases.add(alias);
    }
  }

  async discover() {
    if (this.closed || this.discovering || this.discoveredAt + 60000 > this.now()) return;
    this.discovering = true;
    this.discoveredAt = this.now();
    try {
      try { this.defaults = await this.client.fetchDefaultSoundboardSounds(); }
      catch { /* Guild sounds remain available without Discord defaults. */ }
      for (const guild of this.client.guilds.cache.values()) {
        if (this.closed) return;
        if (!guild.available || !guild.soundboardSounds?.fetch) continue;
        try {
          // discord.js adds fetched sounds to its cache but keeps deleted ones.
          const previous = [...guild.soundboardSounds.cache.keys()];
          const found = await guild.soundboardSounds.fetch();
          for (const key of previous) if (!found.has(key)) guild.soundboardSounds.cache.delete(key);
        } catch { this.report(guild.id, 'soundboard', 'Server sounds unavailable. Check Discord access.'); }
      }
    } finally { this.discovering = false; }
  }

  automaticAllowed(guildId, userId, policy) {
    const state = this.store?.friendship(guildId, userId);
    return state?.banter === true && Number.isFinite(state.score) && state.score >= FRIENDSHIP_LEVELS[policy.minimumBond];
  }

  async handle(ctx, addressed, serious, selectedSlot) {
    const { guild, userId, source } = ctx;
    const active = this.settings(guild.id, 'soundboard');
    if (this.closed || !active?.enabled || serious) return false;
    const policy = Object.isFrozen(active) ? active : { ...active };
    const alias = request(ctx.text);
    const direct = !!addressed && !!alias;
    if (direct ? !policy[source + 'Enabled'] : (alias || addressed || source !== 'voice' || !policy.automatic)) return false;
    const said = ' ' + words(ctx.text) + ' ';
    const slot = slots.find(n => policy['sound' + n] !== 'none' && (selectedSlot ? n === selectedSlot && phrases(policy['phrases'+n]).length : direct
      ? alias === words(policy['alias' + n])
      : phrases(policy['phrases' + n]).some(p => said.includes(' ' + p + ' '))));
    if (!slot || this.pending.has(guild.id) || this.cooldowns.get(guild.id) > this.now()) return direct;
    const call = this.session(), mic = call?.mics?.get(userId);
    const ready = () => !this.closed && !!mic && !mic.filtered && guild.available && this.client.guilds.cache.get(guild.id) === guild
      && this.session() === call && !call.closed && !call.setupPending && call.connection?.state?.status === 'ready'
      && call.guildId === guild.id && call.channelId === ctx.channel.id && call.mics.get(userId) === mic
      && ctx.channel.type === ChannelType.GuildVoice && guild.channels.cache.get(call.channelId) === ctx.channel
      && ctx.isCurrent() === true;
    if (!ready()) return direct;
    this.pending.add(guild.id);
    try {
      if (!direct && (!this.automaticAllowed(guild.id, userId, policy) || this.random() * 100 >= policy.chance)) return false;
      const speaker = await guild.members.fetch({ user: userId, force: true });
      const latest = this.settings(guild.id, 'soundboard');
      if (!ready() || (Object.isFrozen(policy) ? policy !== latest : !Object.keys(policy).every(k => latest[k] === policy[k]))
          || (!direct && !this.automaticAllowed(guild.id, userId, latest))) return direct;
      const bot = guild.members.me;
      const eligible = member => {
        const voice = guild.voiceStates.cache.get(member?.id);
        return member?.guild === guild && voice?.channelId === call.channelId && !voice.mute && !voice.deaf && !voice.suppress
          && !member.isCommunicationDisabled() && ctx.channel.permissionsFor(member)?.has([P.ViewChannel, P.Connect, P.Speak, P.UseSoundboard]);
      };
      if (!bot || bot.id !== this.client.user.id || speaker?.id !== userId || speaker.user.bot !== false
          || speaker.user.system || !eligible(bot) || !eligible(speaker)) {
        this.report(guild.id, 'soundboard', 'Check voice state and soundboard permissions.');
        return direct;
      }
      const sound = sounds(guild, this.defaults).get(policy['sound' + slot]);
      if (!sound) {
        this.report(guild.id, 'soundboard', 'Sound unavailable. Refresh and choose another.');
        return direct;
      }
      this.cooldowns.set(guild.id, this.now() + policy.cooldownSeconds * 1000);
      await ctx.channel.sendSoundboardSound(sound);
      this.report(guild.id, 'soundboard', `Sound ${slot} played · ${direct ? 'Request' : 'Reaction'}`);
      if (selectedSlot) return true;
    } catch { this.report(guild.id, 'soundboard', 'Discord soundboard request failed.'); }
    finally { this.pending.delete(guild.id); }
    return direct;
  }

  close() {
    this.closed = true;
    this.cooldowns.clear();
  }
}
