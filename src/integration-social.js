import { ActivityType, Status } from 'discord.js';
import { FRIENDSHIP_LEVELS } from './brain.js';
import { ensure } from './store.js';
import { presenceAvailable } from './integration-social-pages.js';

export { socialPages } from './integration-social-pages.js';

const DAY = 86_400_000;
const HOUR = 3_600_000;
const MAX_GAMES = 32;
const commands = {
  relationships:[
    ['social', /^(?:social|sozial) (on|off|forget|an|aus|vergessen)$/iu],
    ['groups', /^(?:groups|gruppen) (on|off|an|aus)$/iu],
    ['nickname', /^(?:call me|nenn(?:e)? mich) (.+)$/iu],
    ['clearNickname', /^(?:forget nickname|vergiss (?:meinen )?spitznamen)$/iu],
    ['birthday', /^(?:birthday|geburtstag) (.+)$/iu],
    ['privateJoke', /^(?:joke private|insider privat) (.+)$/iu],
    ['groupJoke', /^(?:joke share|insider teilen) (.+)$/iu],
    ['recallJoke', /^(?:recall joke|erzähl(?:e)? (?:den )?insider)$/iu],
    ['clearJoke', /^(?:forget joke|vergiss (?:den )?insider)$/iu],
    ['mood', /^(?:mood|stimmung) (on|off|an|aus|happy|fröhlich|gut|low|traurig|schlecht|tired|müde|calm|ruhig|stressed|gestresst)$/iu],
    ['roast', /^(?:roast me|roaste? mich)$/iu],
  ],
  gaming:[
    ['gaming', /^gaming (on|off|an|aus)$/iu],
    ['presence', /^(?:presence|präsenz) (on|off|an|aus)$/iu],
    ['shareGame', /^(?:share game|spiel teilen) (on|off|an|aus)$/iu],
    ['game', /^(?:game|ich spiele) (.+)$/iu],
    ['currentGame', /^(?:my game|mein spiel)$/iu],
    ['win', /^(?:win|gewonnen|sieg)$/iu],
    ['loss', /^(?:loss|verloren|niederlage)$/iu],
    ['stats', /^(?:stats|statistik)$/iu],
    ['clearStats', /^(?:reset stats|statistik löschen)$/iu],
    ['achievements', /^(?:achievements|erfolge)$/iu],
    ['challenge', /^(?:challenge|herausforderung)$/iu],
    ['suggest', /^(?:suggest (?:a )?game|spielvorschlag|schlag ein spiel vor)$/iu],
  ],
  events:[
    ['events', /^(?:events|ereignisse) (on|off|an|aus)$/iu],
    ['pause', /^(?:pause events|events pausieren|events pause)$/iu],
    ['resume', /^(?:resume events|events fortsetzen|events resume)$/iu],
    ['dailyMood', /^(?:daily mood|tagesstimmung)$/iu],
  ],
};

function parseCommand(text) {
  const clean = String(text ?? '').trim().replace(/\s+/gu, ' ').replace(/[.!?]+$/u, '').trim();
  for (const [page, patterns] of Object.entries(commands)) {
    for (const [command, pattern] of patterns) {
      const m = clean.match(pattern);
      if (m) return {page, command, value:m[1] ?? ''};
    }
  }
}

const isOn = value => /^(?:on|an)$/iu.test(value);
const isOff = value => /^(?:off|aus)$/iu.test(value);
const cleanup = (command, value) => ['clearNickname', 'clearJoke', 'clearStats', 'pause'].includes(command) ||
  (['groups', 'mood', 'birthday', 'presence', 'shareGame', 'game'].includes(command) && isOff(value));
const version = config => Object.isFrozen(config) ? config : JSON.stringify(config);
const language = config => config.language === 'de' ? (de) => de : (de, en) => en;
const pick = list => list[Math.floor(Math.random() * list.length)];
const validLine = (text, max) => text && text.length <= max && !/[\p{Cc}\p{Cf}<>@]|https?:\/\//iu.test(text);
// Discord may retain the last presence while reconnecting. Never infer a
// game from custom status, Spotify, a saved manual title or an expired match.
function activeGame(guild, user, now) {
  const presence = guild.presences?.cache.get(user);
  if (!['online','idle','dnd'].includes(presence?.status)) return;
  const games = presence.activities?.filter(activity=>activity.type===ActivityType.Playing);
  if (games?.length!==1) return;
  const {name, timestamps} = games[0];
  if (timestamps?.end!=null && !(Number(timestamps.end)>now)) return;
  if (timestamps?.start!=null && !(Number(timestamps.start)<=now)) return;
  if (typeof name==='string' && validLine(name,60) && !/\d{12}/u.test(name)) return name.trim() || undefined;
}
const lines = (text, max) => String(text ?? '').split(/\r?\n/u).map(s => s.trim()).filter(s => validLine(s, max));
export function validateSocial(page, settings) {
  const keys = page === 'events' ? ['questions', 'activities'] : page === 'gaming' ? ['games'] : [];
  for (const key of keys) {
    const max = key === 'games' ? 60 : 180;
    for (const line of String(settings[key] ?? '').split(/\r?\n/u)) {
      ensure(!line.trim() || validLine(line.trim(), max),
        `Use up to ${max} characters per line in ${key}, without mentions, links or control characters.`);
    }
  }
}
const dayMonth = now => new Date(now).toISOString().slice(5, 10);
const moods = {
  happy:'happy', fröhlich:'happy', gut:'happy',
  low:'low', traurig:'low', schlecht:'low',
  tired:'tired', müde:'tired',
  calm:'calm', ruhig:'calm',
  stressed:'stressed', gestresst:'stressed',
};
const sensitive = mood => ['low','stressed','tired'].includes(mood);
const dailyTones = [
  ['neugierig','curious'], ['entspannt','relaxed'], ['optimistisch','optimistic'],
  ['nachdenklich','thoughtful'], ['energiegeladen','energetic'],
];
const dailyTone = now => dailyTones[Math.floor(now / DAY) % dailyTones.length];

function birthday(value) {
  const m = /^(?:(share|teilen) )?(\d{1,2})\s*[./-]\s*(\d{1,2})$/iu.exec(value);
  if (!m) return null;
  const day = Number(m[2]), month = Number(m[3]);
  const date = new Date(Date.UTC(2000, month - 1, day));
  if (date.getUTCDate() !== day || date.getUTCMonth() !== month - 1) return null;
  return {date:dayMonth(date), shared:!!m[1]};
}

// Use a single local row per opt-in. Absent rows mean no consent, including
// after deletion. There is no transcript log or link to personal backups.
class SocialData {
  constructor(db) {
    db.exec(`
      CREATE TABLE IF NOT EXISTS integration_social (
        guild TEXT NOT NULL, page TEXT NOT NULL, user TEXT NOT NULL, data TEXT NOT NULL,
        PRIMARY KEY (guild, page, user)
      );
      CREATE TABLE IF NOT EXISTS integration_groups (
        guild TEXT NOT NULL, audience TEXT NOT NULL, visits INTEGER NOT NULL,
        last_seen INTEGER NOT NULL, joke TEXT, PRIMARY KEY (guild, audience)
      );
    `);
    this.db = db;
    this.query = db.prepare('SELECT data FROM integration_social WHERE guild=? AND page=? AND user=?');
    this.write = db.prepare(`INSERT INTO integration_social VALUES (?,?,?,?)
      ON CONFLICT(guild,page,user) DO UPDATE SET data=excluded.data`);
    this.lookup = db.prepare('SELECT visits,joke FROM integration_groups WHERE guild=? AND audience=?');
  }
  get(guild, page, user) {
    const row = this.query.get(guild, page, user);
    return row && JSON.parse(row.data);
  }
  set(guild, page, user, data) {
    this.write.run(guild, page, user, JSON.stringify(data));
  }
  remove(guild, page, user) {
    this.db.prepare('DELETE FROM integration_social WHERE guild=? AND page=? AND user=?').run(guild, page, user);
  }
  forgetGroups(guild, user) {
    this.db.prepare(`DELETE FROM integration_groups WHERE guild=?
      AND EXISTS (SELECT 1 FROM json_each(audience) WHERE value=?)`).run(guild, user);
  }
  visit(guild, audience, now) {
    this.db.prepare(`INSERT INTO integration_groups(guild,audience,visits,last_seen) VALUES (?,?,1,?)
      ON CONFLICT(guild,audience) DO UPDATE SET visits=visits+1,last_seen=excluded.last_seen`).run(guild, audience, now);
    this.db.prepare(`DELETE FROM integration_groups WHERE guild=? AND audience IN (
      SELECT audience FROM integration_groups WHERE guild=? ORDER BY last_seen DESC,rowid DESC LIMIT -1 OFFSET 128
    )`).run(guild, guild);
  }
  joke(guild, audience, line) {
    this.db.prepare('UPDATE integration_groups SET joke=? WHERE guild=? AND audience=?').run(line, guild, audience);
  }
}

export class IntegrationSocial {
  constructor({client, store, settings, report, session, speak, now = Date.now}) {
    Object.assign(this, {client, store, settings, report, session, speak, now});
    this.data = new SocialData(store.db);
    this.calls = new WeakMap();
    this.moods = new Map();
    this.roasts = new Map();
    this.lastEvent = new Map();
  }
  matches(text) {
    return !!parseCommand(text);
  }
  state(call) {
    if (!this.calls.has(call)) {
      this.calls.set(call, {groups:new Set(), welcomed:new Set(), seen:new Set(), lastVoice:0, revision:0, events:0, busy:false});
    }
    return this.calls.get(call);
  }
  // The participant list alone cannot reveal silent listeners. A single
  // additional voice state (even another bot) blocks private/group playback.
  audience(call) {
    if (!call || call !== this.session() || call.closed || call.setupPending || call.modelPaused ||
        call.connection?.state?.status !== 'ready' || !call.mics?.size) return null;
    const guild = this.client.guilds.cache.get(call.guildId);
    const states = guild?.voiceStates?.cache;
    const bot = states?.get(this.client.user.id);
    if (!states || guild.available === false || bot?.channelId !== call.channelId || bot.serverMute || bot.serverDeaf) return null;
    const ids = [];
    for (const [id, state] of states) {
      if (state.channelId !== call.channelId || id === this.client.user.id) continue;
      if (!call.mics.has(id) || state.member?.user?.bot || state.serverMute || state.serverDeaf) return null;
      ids.push(id);
    }
    if (ids.length !== call.mics.size || (!call.group && ids.length !== 1)) return null;
    return ids.sort();
  }
  // IntegrationDialog checks this guard for each chunk and while draining.
  // Incoming audible mic packets must stop speech before the next ASR final.
  // Kiku's output also advances call.lastActivity, so do not compare that here.
  guard(call, ids) {
    const revision = this.state(call).revision;
    const mics = ids.map(id => call.mics.get(id));
    const marks = mics.map(mic => mic.lastVoiceMs);
    return () => {
      if (this.state(call).revision !== revision) return false;
      const current = this.audience(call);
      return !!current && current.length === ids.length && current.every((id, i) =>
        id === ids[i] && call.mics.get(id) === mics[i] && mics[i].lastVoiceMs === marks[i]);
    };
  }
  groupKey(call, user, config) {
    if (!config.enabled || !config.groups || !call?.group) return null;
    const ids = this.audience(call);
    if (!ids || ids.length < 2 || !ids.includes(user) ||
        !ids.every(id => this.data.get(call.guildId, 'relationships', id)?.groups)) return null;
    return JSON.stringify(ids);
  }
  visit(call, key) {
    const state = this.state(call);
    if (!state.groups.has(key) || !this.data.lookup.get(call.guildId, key)) {
      this.data.visit(call.guildId, key, this.now());
      state.groups.add(key);
    }
  }
  mood(guild, user) {
    const item = this.moods.get(`${guild}:${user}`);
    if (item?.expires > this.now()) return item.name;
  }
  voice(ctx) {
    const call = this.session();
    const guild = ctx.guild.id, user = ctx.userId;
    if (!ctx.isCurrent() || !call || call.guildId !== guild || call.channelId !== ctx.channel.id || !call.mics.has(user)) return;
    const state = this.state(call);
    state.revision++;
    const now = state.lastVoice = this.now();
    const config = this.settings(guild, 'relationships');
    if (!config.enabled) return;
    const profile = this.data.get(guild, 'relationships', user);
    if (!profile) return;
    if (config.moods && profile.listenMood) {
      // Recognize explicit first-person self-reports, never diagnose a person.
      const m = /^(?:ich bin|i am|i['’]m) (?:gerade |heute |really |very )?(\p{L}+)[.!]?$/iu.exec(ctx.text.trim());
      const name = m && moods[m[1].toLowerCase()];
      if (typeof name === 'string') this.moods.set(`${guild}:${user}`, {name, expires:now + HOUR});
    }
    if (config.welcomes && (!state.seen.has(user) || now - profile.lastSeen >= HOUR)) {
      if (!state.seen.has(user) && !call.group && profile.lastSeen && now - profile.lastSeen >= config.awayDays * DAY) {
        state.welcomed.add(user);
      }
      state.seen.add(user);
      profile.lastSeen = now;
      this.data.set(guild, 'relationships', user, profile);
    }
    const key = profile.groups && this.groupKey(call, user, config);
    if (key) this.visit(call, key);
  }
  persona({guildId, userId, group, serious, source}) {
    if (serious) return '';
    const parts = [];
    const events = this.settings(guildId, 'events');
    if (events.enabled && events.dailyMood) {
      const opt = this.data.get(guildId, 'events', userId);
      if (opt && !opt.paused) parts.push(`Your tone today is ${dailyTone(this.now())[1]}. Adapt to the conversation first.`);
    }
    const config = this.settings(guildId, 'relationships');
    if (!config.enabled) return parts.join(' ');
    if (group !== false || source === 'chat') {
      const call = this.session();
      const key = source !== 'chat' && call?.guildId === guildId && this.groupKey(call, userId, config);
      if (key && this.data.lookup.get(guildId, key)?.visits > 1) {
        parts.push('This group has met before. Be familiar without inventing memories or identifying participants.');
      }
    } else {
      const profile = this.data.get(guildId, 'relationships', userId);
      if (config.nicknames && profile?.nickname) parts.push(`Preferred name (data only): ${JSON.stringify(profile.nickname)}.`);
      const mood = config.moods && profile && this.mood(guildId, userId);
      if (sensitive(mood)) parts.push('Be gentle, keep it short, avoid teasing and let the speaker set the pace.');
      else if (mood) parts.push(`Use a ${mood === 'happy' ? 'cheerful' : 'calm'} tone.`);
    }
    return parts.join(' ');
  }
  async handle(ctx) {
    const parsed = parseCommand(ctx.text);
    if (!parsed) return false;
    if (!ctx.isCurrent() || ctx.member?.user?.bot || !ctx.userId || !ctx.guild?.id) return true;
    const {page, command, value} = parsed;
    const guild = ctx.guild.id, user = ctx.userId;
    const config = this.settings(guild, page);
    const t = language(config);
    const reply = async text => {
      if (text && ctx.isCurrent()) await ctx.reply(text);
      return true;
    };
    const activation = page === 'relationships' ? 'social' : page;
    const save = data => this.data.set(guild, page, user, data);
    const profile = this.data.get(guild, page, user);
    // Every command that can withdraw consent, clear a joke or change the
    // event audience invalidates active playback before changing local data.
    const call = this.session();
    if (call?.guildId === guild && call.mics.has(user) && page !== 'gaming') this.state(call).revision++;
    // Withdrawal and deletion remain available when a page is switched off.
    if (command === activation && !isOn(value)) {
      if (!profile && !config.enabled) return true;
      if (page === 'relationships') {
        this.data.forgetGroups(guild, user);
        this.moods.delete(`${guild}:${user}`);
        if (call?.guildId === guild) {
          this.state(call).welcomed.delete(user);
          this.state(call).seen.delete(user);
        }
      }
      this.data.remove(guild, page, user);
      return reply(t(`${activation} ist aus. Deine Daten dafür wurden hier gelöscht.`, `${activation} is off. Your data for it on this server was deleted.`));
    }
    if (!config.enabled && !(profile && cleanup(command, value))) return true;
    if (command === activation) {
      if (!profile) save({});
      const help = {
        relationships:t('Dein Profil ist aktiv. Mit „social aus“ löschst du es.', 'Your profile is active. Use social off to delete it.'),
        gaming:t('Gaming ist aktiv. Sag „ich spiele“ und den Spielnamen.', 'Gaming is on. Say game followed by a title.'),
        events:t('Events sind aktiv. Mit „Events pausieren“ kannst du sie anhalten.', 'Events are on. Say pause events to take a break.'),
      };
      if (page === 'events' && profile?.paused) save({paused:false});
      const tools=page==='events' && this.settings(guild,'autonomy');
      const notice=page==='events' && tools?.enabled && tools.tools!=='off' && (tools.toolVoice || tools.toolChat)
        ? t(' Für Discord-Aktionen können letzte Beiträge an das konfigurierte Textmodell gehen. Mit „events aus“ aussteigen.',
          ' Recent remarks can go to the configured text model for Discord actions. Use “events off” to opt out.') : '';
      return reply(help[page]+notice);
    }
    if (!profile) return reply(t(`Aktiviere zuerst „${activation} an“.`, `Opt in first with “${activation} on”.`));
    const action = {ctx, guild, user, command, value, config, t, profile, save};
    if (page === 'relationships') return reply(await this.relationship(action));
    if (page === 'gaming') return reply(this.gaming(action));
    if (command === 'dailyMood') {
      return config.dailyMood && !profile.paused
        ? reply(t(`Heute bin ich ${dailyTone(this.now())[0]}.`, `I'm feeling ${dailyTone(this.now())[1]} today.`))
        : reply(t('Die Tagesstimmung ist aus.', 'Daily mood is off.'));
    }
    const paused = command === 'pause';
    save({paused});
    return reply(paused ? t('Events pausiert.', 'Events paused.') : t('Events sind wieder aktiv.', 'Events resumed.'));
  }
  async relationship(action) {
    const {guild, user, command, value, config, t, profile, save} = action;
    const id = `${guild}:${user}`;
    const disabled = t('Diese Funktion ist aus.', 'That feature is off.');
    const saved = t('Gespeichert.', 'Saved.');
    const cleared = t('Gelöscht.', 'Cleared.');
    if (command === 'groups') {
      if (!isOn(value)) {
        this.data.forgetGroups(guild, user);
        delete profile.groups;
        save(profile);
        return cleared;
      }
      if (!config.groups) return disabled;
      profile.groups = true;
      save(profile);
      return t('Gruppenerkennung und gemeinsame Insider sind für dich freigegeben.', 'You opted in to group recognition and shared jokes.');
    }
    if (command === 'clearNickname') {
      delete profile.nickname;
      save(profile);
      return cleared;
    }
    if (command === 'nickname') {
      if (!config.nicknames) return disabled;
      if (!/^\p{L}[\p{L}\p{M}\d'’-]{0,23}$/u.test(value)) {
        return t('Ein Name mit bis zu 24 Zeichen, bitte.', 'Please use a single name of up to 24 characters.');
      }
      profile.nickname = value;
      save(profile);
      return t('Ich verwende den Namen im Einzelgespräch.', 'I’ll use that name in solo conversations.');
    }
    if (command === 'birthday') {
      if (isOff(value)) {
        delete profile.birthday;
        save(profile);
        return cleared;
      }
      if (!config.birthdays) return disabled;
      const date = birthday(value);
      if (!date) return t('Bitte nur Tag und Monat, etwa 24.12.', 'Use day and month only, e.g. 24.12.');
      profile.birthday = date;
      save(profile);
      return date.shared ? t('Für Gruppengrüße freigegeben.', 'Group birthday greetings allowed.')
        : t('Nur für Einzelgespräche gespeichert.', 'Saved for solo calls only.');
    }
    if (command === 'mood') {
      if (isOff(value)) {
        this.moods.delete(id);
        delete profile.listenMood;
        save(profile);
        return cleared;
      }
      if (!config.moods) return disabled;
      if (isOn(value)) {
        profile.listenMood = true;
        save(profile);
        return t('Ich beachte deine direkten Aussagen zur Stimmung.', 'I’ll listen for explicit statements about how you feel.');
      }
      this.moods.set(id, {name:moods[value.toLowerCase()], expires:this.now() + HOUR});
      return t('Ich passe meinen Ton eine Stunde lang an.', 'I’ll adjust my tone for the next hour.');
    }
    if (command === 'roast') {
      if (!config.roasts) return disabled;
      const friend = this.store.friendship(guild, user);
      if (!friend.banter || friend.score < Math.max(FRIENDSHIP_LEVELS.friend, config.roastFriendship ?? 30)
          || sensitive(this.mood(guild, user)) || this.roasts.get(id) > this.now()) {
        return t('Heute lassen wir das Necken lieber.', 'Let’s skip the teasing for now.');
      }
      this.roasts.set(id, this.now() + config.roastCooldown * 60_000);
      return pick([
        t('Bei dir braucht sogar die Pause einen Ladebildschirm.', 'Even your breaks have a loading screen.'),
        t('Du würdest dich beim Tutorial verlaufen und eine Nebenquest daraus machen.', 'You’d get lost in the tutorial and turn it into a side quest.'),
        t('Dein Zeitmanagement spielt wohl im Kreativmodus.', 'Your time management runs in creative mode.'),
      ]);
    }
    if (!config.jokes && command !== 'clearJoke') return disabled;
    return this.insideJoke(action);
  }
  async insideJoke({ctx, guild, user, command, value, config, t, profile, save}) {
    const call = this.session();
    const unavailable = t('Das geht nur im passenden Sprachgespräch mit Zustimmung aller.', 'Use the matching voice call with everyone opted in.');
    const ids = this.audience(call);
    if (ctx.source !== 'voice' || call?.guildId !== guild || call.channelId !== ctx.channel.id || !ids?.includes(user)) return unavailable;
    const group = call.group;
    const clear = command === 'clearJoke';
    const key = group && this.groupKey(call, user, clear ? {enabled:true, groups:true} : config);
    if ((group && (!key || command === 'privateJoke')) || (!group && command === 'groupJoke')) return unavailable;
    if (key && !clear) this.visit(call, key);
    if (command === 'recallJoke') {
      const text = group ? this.data.lookup.get(guild, key)?.joke : profile.joke;
      if (!text) return t('Kein Insider gespeichert.', 'No joke saved.');
      const sameAudience = this.guard(call, ids);
      const snapshot = version(config);
      const isCurrent = () => ctx.isCurrent() && sameAudience() && version(this.settings(guild, 'relationships')) === snapshot;
      // Never use a public text response as a fallback for a private line.
      if (await this.speak?.({guildId:guild, channelId:call.channelId, text, isCurrent})) return null;
      return t('Vorlesen ist gerade nicht möglich.', 'Voice playback is unavailable.');
    }
    if (!clear && !validLine(value, 160)) {
      return t('Bitte eine kurze Zeile ohne Links oder Erwähnungen.', 'Use one short line without links or mentions.');
    }
    if (group) this.data.joke(guild, key, clear ? null : value);
    else {
      if (clear) delete profile.joke;
      else profile.joke = value;
      save(profile);
    }
    return clear ? t('Insider gelöscht.', 'Joke cleared.') : t('Insider gespeichert.', 'Joke saved.');
  }
  // A voice question can be heard by anyone in the room. Individual
  // "presence on" only permits the owner's existing command, so other
  // participants' questions require an explicit call-sharing opt-in.
  callGame(user) {
    const call = this.session();
    if (!call || call.local || call.closed || call.setupPending || call.modelPaused ||
        call.connection?.state?.status!=='ready' || !this.client.isReady() || !presenceAvailable(this.client)) return;
    const guild = this.client.guilds.cache.get(call.guildId);
    if (!guild?.available || guild.shard?.status!==Status.Ready) return;
    const states = guild.voiceStates.cache;
    const target = states.get(user);
    if (states.get(this.client.user.id)?.channelId!==call.channelId || target?.channelId!==call.channelId ||
        target.member?.user?.bot!==false || target.member.pending || target.member.user.system) return;
    const config = this.settings(call.guildId,'gaming');
    if (!config.enabled || !config.presence) return;
    const profile = this.data.get(call.guildId,'gaming',user);
    if (profile?.presence!==true || profile.shareGame!==true) return;
    return activeGame(guild,user,this.now());
  }
  gaming({ctx, user, command, value, config, t, profile, save}) {
    const disabled = t('Diese Funktion ist aus.', 'That feature is off.');
    if (command === 'presence' || command === 'shareGame') {
      if (isOn(value) && (!config.presence || !presenceAvailable(this.client))) {
        return t('Präsenz ist nicht verfügbar. Verwende „ich spiele“ und den Spielnamen.',
          'Presence is unavailable. Use game followed by a title.');
      }
      if (command === 'shareGame') {
        profile.shareGame = isOn(value);
        if (profile.shareGame) profile.presence = true;
        save(profile);
        return profile.shareGame
          ? t('Auf Nachfrage können andere im Call dein aktuelles Discord-Spiel hören. Mit „Spiel teilen aus“ beenden.',
            'People in your call can ask about your current Discord game. Say “share game off” to stop.')
          : t('Spiel im Call nicht mehr freigegeben.', 'Game sharing in calls is off.');
      }
      profile.presence = isOn(value);
      if (!profile.presence) delete profile.shareGame;
      save(profile);
      return profile.presence
        ? t('Ich prüfe das aktive Spiel auf Anfrage.', 'I’ll check the current game on request.')
        : t('Präsenz aus.', 'Presence off.');
    }
    if (command === 'game') {
      if (isOff(value)) {
        delete profile.game;
        save(profile);
        return t('Manuelles Spiel gelöscht.', 'Manual game cleared.');
      }
      if (!validLine(value, 60)) return t('Bitte einen kurzen Spieltitel.', 'Please use a short game title.');
      profile.game = value;
      save(profile);
      return t('Manuelles Spiel gespeichert.', 'Manual game saved.');
    }
    if (command === 'suggest') {
      if (!config.suggestions) return disabled;
      const options = lines(config.games, 60);
      if (!options.length) return t('Die Vorschlagsliste ist leer.', 'The game list is empty.');
      const game = pick(options);
      return t(`Wie wäre es mit ${game}?`, `How about ${game}?`);
    }
    if (!config.stats && !['currentGame','clearStats'].includes(command)) return disabled;
    if (command === 'challenge' && !config.challenges) return disabled;
    let game = profile.game;
    if (config.enabled && profile.presence && config.presence && presenceAvailable(this.client)) {
      game = activeGame(ctx.guild,user,this.now()) ?? game;
    }
    if (!game) return t('Sag zuerst „ich spiele“ und den Spielnamen.', 'Set a game first with game followed by a title.');
    if (command === 'currentGame') return game;
    const games = profile.games ??= [];
    const key = game.toLowerCase();
    const index = games.findIndex(item => item.game.toLowerCase() === key);
    if (command === 'clearStats') {
      if (index >= 0) games.splice(index, 1);
      save(profile);
      return t(`Statistik für ${game} gelöscht.`, `Cleared results for ${game}.`);
    }
    const stats = games[index] ?? {game, wins:0, losses:0, streak:0, best:0, challenges:0};
    const result = command === 'win' || command === 'loss';
    const start = command === 'challenge' && !stats.goal;
    if (result || start) {
      if (index < 0 && games.length >= MAX_GAMES) {
        return t('Lösche zuerst eine Statistik mit „Statistik löschen“.', 'Use reset stats for an older game first.');
      }
      if (index < 0) games.push(stats);
      if (start) stats.goal = stats.wins + config.challengeWins;
      if (command === 'win') {
        stats.wins++;
        stats.best = Math.max(stats.best, ++stats.streak);
      } else if (command === 'loss') {
        stats.losses++;
        stats.streak = 0;
      }
      if (stats.wins === stats.goal) {
        stats.challenges++;
        delete stats.goal;
        save(profile);
        return t(`Herausforderung in ${game} geschafft!`, `Challenge complete in ${game}!`);
      }
      save(profile);
    }
    if (command === 'achievements') {
      const badges = [
        stats.wins > 0 && t('Erster Sieg', 'First win'),
        stats.best >= 3 && t('Drei Siege in Folge', 'Three in a row'),
        stats.wins + stats.losses >= 10 && t('Zehn Runden', 'Ten rounds'),
        stats.challenges > 0 && t(`${stats.challenges} Herausforderungen geschafft`, `${stats.challenges} challenges won`),
      ].filter(Boolean);
      return `${game} · ${badges.join(', ') || t('Noch keine Erfolge.', 'No achievements yet.')}`;
    }
    if (command === 'challenge') {
      const remaining = stats.goal - stats.wins;
      return t(`${game} · Noch ${remaining} Siege bis zum Ziel.`, `${game} · Wins left to reach the goal: ${remaining}.`);
    }
    return t(`${game} · Siege ${stats.wins}, Niederlagen ${stats.losses}, Serie ${stats.streak}.`,
      `${game} · Wins ${stats.wins}, losses ${stats.losses}, streak ${stats.streak}.`);
  }
  rows(guildId, page) {
    if (!Object.hasOwn(commands, page)) return [];
    const {db} = this.data;
    const {count} = db.prepare('SELECT count(*) AS count FROM integration_social WHERE guild=? AND page=?').get(guildId, page);
    const rows = [{label:'Opted in', detail:String(count)}];
    if (page === 'relationships') {
      const {groups} = db.prepare('SELECT count(*) AS groups FROM integration_groups WHERE guild=? AND visits>1').get(guildId);
      rows.push({label:'Returning groups', detail:String(groups)});
    } else if (page === 'gaming') {
      rows.push({label:'Presence intent', detail:presenceAvailable(this.client) ? 'Available' : 'Manual game only'});
    } else {
      const {paused} = db.prepare(`SELECT count(*) AS paused FROM integration_social
        WHERE guild=? AND page=? AND json_extract(data,'$.paused')=1`).get(guildId, page);
      rows.push({label:'Paused', detail:String(paused)});
    }
    return rows;
  }

  eventAudience(call) {
    const ids = this.audience(call);
    if (!ids) return null;
    for (const id of ids) {
      const consent = this.data.get(call.guildId, 'events', id);
      if (!consent || consent.paused || sensitive(this.mood(call.guildId, id))) return null;
    }
    return ids;
  }
  eventLimits(guild,events) {
    const cfg = this.settings(guild,'autonomy');
    const active = cfg?.enabled && cfg.proactive;
    return {
      max:active ? Math.min(events.maxPerCall,cfg.limit) : events.maxPerCall,
      quiet:1000*(active ? Math.max(events.quietSeconds,cfg.quiet) : events.quietSeconds),
      interval:1000*(active ? Math.max(events.cooldownMinutes*60,cfg.cooldown) : events.cooldownMinutes*60),
    };
  }
  greeting(call, config, ids) {
    const guild = call.guildId;
    const social = this.settings(guild, 'relationships');
    if (!social.enabled) return null;
    const t = language(config);
    const date = new Date(this.now());
    if (social.birthdays && config.birthdayGreetings) {
      for (const id of ids) {
        const profile = this.data.get(guild, 'relationships', id);
        const birthday = profile?.birthday;
        if (birthday?.date !== dayMonth(date) || (call.group && !birthday.shared) || profile.greeted === date.getUTCFullYear()) continue;
        return {kind:'birthday', id, year:date.getUTCFullYear(), text:t(
          'Alles Gute zum Geburtstag! Was wäre heute dein perfekter Tag?',
          'Happy birthday! What would your perfect day look like?')};
      }
    }
    if (social.welcomes && config.returnGreetings && !call.group && this.state(call).welcomed.has(ids[0])) {
      return {kind:'welcome', id:ids[0], text:t('Willkommen zurück! Wie ist es dir ergangen?', 'Welcome back! How have you been?')};
    }
  }
  spontaneous(config, previous) {
    const t = language(config);
    const pools = [];
    if (config.starters) {
      const questions = lines(config.questions, 180);
      pools.push(questions.length ? questions : [
        t('Welche Spielwelt würdet ihr für einen Tag besuchen?', 'Which game world would you visit for a day?'),
        t('Was hat euch heute zum Lachen gebracht?', 'What made you laugh today?'),
        t('Welcher Song würde jetzt gut passen?', 'Which song fits this moment?'),
      ]);
    }
    if (config.fun) {
      const activities = lines(config.activities, 180);
      pools.push(activities.length ? activities : [
        t('Lust auf eine Geschichte mit je einem Wort? Ich fange an. Gestern.', 'One-word story? I’ll start. Yesterday.'),
        t('Wer mag, beschreibt sein Lieblingsspiel mit drei Wörtern.', 'Want to describe your favorite game in just three words?'),
      ]);
    }
    if (!pools.length) return null;
    const choices = pools.map(pool => pool.filter(line => line !== previous)).filter(pool => pool.length);
    return {kind:'prompt', text:pick(pick(choices.length ? choices : pools))};
  }
  async tick() {
    const now = this.now();
    for (const [id, mood] of this.moods) if (mood.expires <= now) this.moods.delete(id);
    for (const [id, until] of this.roasts) if (until <= now) this.roasts.delete(id);
    for (const [guild, at] of this.lastEvent) if (now - at >= DAY) this.lastEvent.delete(guild);
    const call = this.session();
    if (!this.speak || !call || call.pipeline !== 'cascade') return;
    const guildId = call.guildId;
    const config = this.settings(guildId, 'events');
    if (!config.enabled) return;
    const state = this.state(call);
    const lastActivity = Math.max(state.lastVoice, call.lastAudible ?? call.lastActivity ?? 0, call.startedAt);
    const previous = this.lastEvent.get(guildId);
    const {max,quiet,interval} = this.eventLimits(guildId,config);
    if (state.busy || state.events >= max || now - lastActivity < quiet ||
        (previous != null && now - previous < interval)) return;
    const ids = this.eventAudience(call);
    if (!ids) return;
    const event = this.greeting(call, config, ids) ?? this.spontaneous(config, state.previous);
    if (!event) return;
    const sameAudience = this.guard(call, ids);
    const snapshot = version(config);
    const social = version(this.settings(guildId, 'relationships'));
    const isCurrent = () => sameAudience() && version(this.settings(guildId, 'events')) === snapshot &&
      (event.kind === 'prompt' || version(this.settings(guildId, 'relationships')) === social);
    state.busy = true;
    try {
      const played = await this.speak({guildId, channelId:call.channelId, text:event.text, isCurrent});
      if (!played) return;
      state.events++;
      state.previous = event.text;
      this.lastEvent.set(guildId, this.now());
      if (event.kind === 'birthday' && isCurrent()) {
        const profile = this.data.get(guildId, 'relationships', event.id);
        this.data.set(guildId, 'relationships', event.id, {...profile, greeted:event.year});
      }
      if (event.id) state.welcomed.delete(event.id);
      this.report?.(guildId, 'events', 'Spoken event completed.');
    } finally {
      state.busy = false;
    }
  }
}
