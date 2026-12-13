import { createHash } from 'node:crypto';
import { ChannelType, PermissionFlagsBits as P } from 'discord.js';
import { applyVoiceAction } from './voice-actions.js';
import { channels, input, noPing, number, option, select, toggle, words } from './integration-settings.js';

export function safetyPage({guild}) {
  const voice = channels(guild,[ChannelType.GuildVoice]);
  return {id:'safety', title:'Safety', description:'Set exceptions for voice rules and review potential conflicts.',sections:[
    {title:'Channel rules',description:'Enabling Safety applies these limits to Rules as well. Disabling Safety restores the server-wide rules.',fields:[
      toggle('enabled','Safety','Use channel limits, review settings and optional activity history on this server.'),
      toggle('announce','Announce Studio joins','Before joining from Studio, post the call and privacy notice in voice chat. Requires Send Messages.'),
      select('seriousChannel','Serious rules','Also limits conflict signals.',[option('any','All voice channels'),...voice]),
      select('funnyChannel','Funny rules','Only allow playful actions here.',[option('any','All voice channels'),...voice]),
      select('exclude','Exempt channel','Skip all voice rules and conflict signals here.',[option('none','No exception'),...voice]),
      select('review','Hold Serious matches','Held matches receive no points or automatic action. Review the event in Studio or the staff log.',[
        option('none','Follow Rules'),option('quotes','Possible quotes or jokes'),
        option('friends','Quotes, jokes and friends with banter'),option('all','All Serious matches')]),
      number('friendship','Minimum for friend review','Applies only to the friends option.',30,30,100),
    ]},
    {title:'Conflict signals',description:'These estimates can be wrong. They never add points or trigger a timeout, kick or ban.',fields:[
      toggle('preview','Preview signals only','No warnings or speech for signals. Rules has its own independent preview switch.',true),
      toggle('spam','Repeated phrases','Count matching final voice phrases of at least four characters.'),
      number('repetitions','Repetitions','Matching phrases within the window.',3,2,20),
      toggle('loud','Sustained loud audio','Estimate from microphone volume before speech recognition.'),
      number('level','Volume threshold (%)','RMS as a percentage of maximum sample amplitude.',35,5,100),
      number('duration','Loud duration (ms)','Minimum sustained volume within one utterance.',900,200,5000),
      toggle('overlap','Repeated interruptions','Estimate from people starting to speak over another active microphone.'),
      number('interruptions','Interruptions','Overlapping starts within the window.',3,2,20),
      number('window','Window (s)','Time to count repeated phrases or interruptions.',30,5,300),
      number('cooldown','Pause between alerts (s)','Per person, across signals.',90,10,3600),
      select('response','Signal response','Live only. Spoken reminders require an idle Cascade call.',[
        option('record','Record only'),option('warn','Ping and warn in voice chat'),option('speak','Calm spoken reminder')]),
      input('warning','Reminder','Used for both warnings and spoken reminders.','Let’s take a breath and give everyone a chance to finish.',250),
    ]},
    {title:'Activity',description:'No transcripts. The staff channel must hide View Channel from @everyone. Check who can see it before enabling.',fields:[
      toggle('history','Local history','Store up to 200 recent outcomes with speaker ID per server. Saving with history off clears this server’s entries.'),
      number('days','Keep history (days)','Shows the most recent 50 entries below.',7,1,90),
      select('logChannel','Staff log','Post applied actions, held matches and live signals without pinging. Discord keeps its own history.',[
        option('none','Off'),...channels(guild,[ChannelType.GuildText])]),
    ]},
  ]};
}

function privateLog(guild,id) {
  const room = guild.channels.cache.get(id);
  if (room?.type === ChannelType.GuildText && room.permissionOverwrites.cache.get(guild.id)?.deny.has(P.ViewChannel) &&
      !room.permissionsFor(guild.roles.everyone)?.has(P.ViewChannel) &&
      room.permissionsFor(guild.members.me)?.has([P.ViewChannel,P.SendMessages])) return room;
}
export function validateSafety(config,guild) {
  if (!config.enabled) return;
  if (config.response !== 'record' && (!config.warning || /@|https?:|\{points\}/iu.test(config.warning)))
    throw new Error('Provide a reminder without links, mentions or point variables.');
  if (config.logChannel !== 'none' && !privateLog(guild,config.logChannel))
    throw new Error('Choose a private staff channel with View Channel denied to @everyone and write access for Kiku.');
}
const age = 86400000;
export class IntegrationSafety {
  constructor({apply=applyVoiceAction, ...deps}) {
    Object.assign(this, deps, {apply});
    this.states = new WeakMap();
    const db = this.store.db;
    db.exec(`CREATE TABLE IF NOT EXISTS integration_history(
      id INTEGER PRIMARY KEY, guild TEXT NOT NULL, user TEXT NOT NULL, time INTEGER NOT NULL, detail TEXT NOT NULL);
      CREATE INDEX IF NOT EXISTS history_by_guild ON integration_history(guild,id)`);
    this.remove = db.prepare('DELETE FROM integration_history WHERE guild=? AND time<=?');
    this.trim = db.prepare('DELETE FROM integration_history WHERE guild=? AND id NOT IN (SELECT id FROM integration_history WHERE guild=? ORDER BY id DESC LIMIT 200)');
    this.add = db.prepare('INSERT INTO integration_history(guild,user,time,detail) VALUES (?,?,?,?)');
    this.recent = db.prepare('SELECT * FROM integration_history WHERE guild=? ORDER BY id DESC LIMIT 50');
    this.expire();
  }
  expire() {
    const db = this.store.db;
    for (const {guild,body} of db.prepare("SELECT DISTINCT h.guild,s.body FROM integration_history h LEFT JOIN integration_settings s ON s.guild_id=h.guild AND s.page='safety'").all()) {
      let days = 0;
      try { const config = JSON.parse(body); if (config.history && Number.isInteger(config.days)) days = Math.min(config.days,90); } catch {}
      this.remove.run(guild,this.now()-days*age);
    }
  }
  rows(guildId) {
    const config = this.settings(guildId,'safety');
    if (!config.history) return [];
    this.remove.run(guildId,this.now()-config.days*age);
    const members = this.client.guilds.cache.get(guildId).members.cache;
    return this.recent.all(guildId).map(row=>({
      label:members.get(row.user)?.displayName || 'Speaker · ' + row.user.slice(-4),
      detail:new Date(row.time).toISOString().slice(0,16).replace('T',' ') + ' UTC · ' + row.detail,
    }));
  }
  record(guildId,userId,detail,live,config) {
    if (!config.enabled || config !== this.settings(guildId,'safety')) return;
    this.report(guildId,'safety',detail);
    if (config.history) {
      this.add.run(guildId,userId,this.now(),detail);
      this.trim.run(guildId,guildId);
    }
    if (!live || config.logChannel === 'none') return;
    const channel = privateLog(this.client.guilds.cache.get(guildId),config.logChannel);
    const failed = () => this.report(guildId,'safety','Staff log unavailable. Check privacy and permissions.');
    if (!channel) return failed();
    channel.send({content:`Kiku · <@${userId}> · ${detail}`,allowedMentions:noPing}).catch(failed);
  }
  allows(config,channelId,category) {
    return !config.enabled || (config.exclude !== channelId && ['any',channelId].includes(config[category+'Channel']));
  }
  hold(config,guildId,userId,text) {
    if (!config.enabled || config.review === 'none') return false;
    if (config.review === 'all' || /(?:^| )(?:zitat|zitiere|sagte|gesagt|nur spaß|nur spass|just kidding|quoted?|said|joking)(?: |$)/u.test(words(text)) ||
      /["„“”«»]/u.test(text)) return true;
    if (config.review === 'friends') {
      const bond = this.store.friendship(guildId,userId);
      return bond.banter && bond.score >= config.friendship;
    }
    return false;
  }
  state(mic,config) {
    let state = this.states.get(mic);
    if (state?.config !== config) {
      state = {config, loudMs:0, overlaps:[], phrases:[], until:0};
      this.states.set(mic,state);
    }
    return state;
  }
  // 24 kHz mono samples. Retain only the level duration and speech timing.
  audio(call,user,pcm) {
    const config = this.settings(call.guildId,'safety');
    if (!config.enabled || !(config.loud || config.overlap) || !this.allows(config,call.channelId,'serious')) return;
    const state = this.state(call.mics.get(user),config);
    let sum = 0;
    for (let i=0;i<pcm.length-1;i+=2) sum += pcm.readInt16LE(i)**2;
    const level = Math.sqrt(sum/(pcm.length/2))/32768;
    const now = this.now();
    if (config.loud) {
      state.loudMs = level*100 >= config.level ? (now-state.last < 150 ? state.loudMs : 0)+pcm.length/48 : 0;
      if (state.loudMs >= config.duration) state.loudAt = now;
    }
    if (config.overlap && level >= 0.02) {
      if (!(now-state.active < 400)) {
        for (const [id,mic] of call.mics) {
          const other = this.states.get(mic);
          if (id !== user && other?.config === config && now-other.active < 150 && now-other.started >= 300) {
            state.overlaps.push(now);
            if (state.overlaps.length > config.interruptions) state.overlaps.shift();
            break;
          }
        }
        state.started = now;
      }
      state.active = now;
    }
    state.last = now;
  }
  async observe({session,userId,text,isCurrent},config) {
    const {guildId,channelId} = session;
    if (!config.enabled || !this.allows(config,channelId,'serious') || !(config.loud || config.spam || config.overlap)) return;
    const mic = session.mics.get(userId);
    if (!mic || !isCurrent()) return;
    const state = this.state(mic,config);
    const now = this.now(), after = now-config.window*1000;
    const loud = now-state.loudAt < 10000;
    state.loudAt = undefined;
    if (now < state.until) return;
    state.overlaps = state.overlaps.filter(at=>at>after);
    let reason = loud ? 'Loud audio' : state.overlaps.length >= config.interruptions ? 'Possible interruptions' : '';
    const line = words(text);
    if (config.spam && line.length >= 4) {
      const hash = createHash('sha256').update(line).digest('hex');
      state.phrases = state.phrases.filter(p=>p.at>after).slice(-99);
      state.phrases.push({hash,at:now});
      if (state.phrases.filter(p=>p.hash===hash).length >= config.repetitions) reason = 'Repeated phrase';
    }
    if (!reason) return;
    state.until = now+1000*config.cooldown;
    state.overlaps = [];
    state.phrases = [];
    const lastSpeech = mic.lastVoiceMs;
    const current = () => isCurrent() && this.settings(guildId,'safety') === config && this.now()-now < 10000;
    if (config.preview) {
      this.report(guildId,'safety',reason+' · Preview only');
      return;
    }
    const result = await this.apply({client:this.client,operators:this.operators,category:'serious',
      session,userId,action:config.response === 'warn' ? 'warn' : 'count',warning:config.warning,isCurrent:current});
    if (result !== 'applied' || !current()) return;
    let action = config.response === 'warn' ? 'Warning sent' : 'Recorded';
    if (config.response === 'speak') {
      const played = await this.speak({guildId,channelId,text:config.warning,waitForReply:true,
        isCurrent:()=>current() && mic.lastVoiceMs === lastSpeech});
      action = played ? 'Spoken reminder' : 'Speech skipped';
    }
    this.record(guildId,userId,reason+' · '+action,true,config);
  }
}
