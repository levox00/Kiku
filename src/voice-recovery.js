import { createHash, randomUUID } from 'node:crypto';
import { AuditLogEvent, ChannelType, PermissionFlagsBits as P } from 'discord.js';
import { access, protectedPermissions, voicePermissions } from './voice-actions.js';

const label = {mute:'Unmute', deafen:'Undeafen', move:'Return'};
const sessionKey = state => state?.sessionId && createHash('sha256').update(state.sessionId).digest('hex');
const enabled = (cfg, action, category) => cfg.enabled && cfg[action] &&
  (cfg.scope === 'both' || cfg.scope === category);
const expected = (job, voice) => sessionKey(voice) === job.session && voice.channelId === job.destination &&
  voice.serverMute === (job.action === 'mute' || !!job.muted) &&
  voice.serverDeaf === (job.action === 'deafen' || !!job.deaf);
const reason = job => `Kiku voice moderation (${job.category}) #${job.id}`;

// An observed reversal, leave or channel change permanently retires the job.
// With no continuous gateway history, require independent Discord evidence.
// Move entries can be merged and lack member IDs, so accept only one isolated
// move with our exact nonce and no more recent move anywhere on this server.
async function verifiedAfterGap(guild, job) {
  if (!guild.members.me?.permissions.has(P.ViewAuditLog)) return false;
  const move = job.action === 'move';
  const type = move ? AuditLogEvent.MemberMove : AuditLogEvent.MemberUpdate;
  const {entries} = await guild.fetchAuditLogs({type, limit:100});
  for (const entry of entries.values()) {
    if (!move && (entry.targetId !== job.user || !entry.changes.some(c => ['mute','deaf'].includes(c.key)))) continue;
    if (entry.executorId !== job.bot || entry.reason !== reason(job)) return false;
    return move ? entry.extra?.count === 1 && entry.extra.channel?.id === job.destination :
      entry.changes.some(c => c.key === (job.action === 'mute' ? 'mute' : 'deaf') && c.new === true);
  }
  return false;
}

export class VoiceRecovery {
  constructor({client, store, operators, settings, report, now = Date.now}) {
    Object.assign(this,{client,operators,settings,report,now});
    this.observed = new Set();
    this.pending = new Set();
    this.last = new Map();
    const db = store.db;
    db.exec(`CREATE TABLE IF NOT EXISTS voice_recovery (
      id TEXT PRIMARY KEY, guild TEXT NOT NULL, user TEXT NOT NULL, bot TEXT NOT NULL,
      category TEXT NOT NULL, action TEXT NOT NULL, session TEXT NOT NULL,
      source TEXT NOT NULL, destination TEXT NOT NULL, muted INTEGER NOT NULL, deaf INTEGER NOT NULL,
      created INTEGER NOT NULL, due INTEGER, UNIQUE(guild,user,action))`);
    this.insert = db.prepare('INSERT INTO voice_recovery VALUES (?,?,?,?,?,?,?,?,?,?,?,?,NULL)');
    this.arm = db.prepare('UPDATE voice_recovery SET due=? WHERE id=? AND due IS NULL');
    this.remove = db.prepare('DELETE FROM voice_recovery WHERE id=?');
    this.read = db.prepare('SELECT * FROM voice_recovery WHERE id=?');
    this.forGuild = db.prepare('SELECT * FROM voice_recovery WHERE guild=? ORDER BY due');
    this.forUser = db.prepare('SELECT * FROM voice_recovery WHERE guild=? AND user=?');
    this.ready = db.prepare('SELECT * FROM voice_recovery WHERE due<=? OR (due IS NULL AND created<=?) ORDER BY due LIMIT 50');
    this.onChange = (before,after) => {
      if (before.channelId === after.channelId && before.sessionId === after.sessionId &&
          before.serverMute === after.serverMute && before.serverDeaf === after.serverDeaf) return;
      for (const job of this.forUser.all(after.guild.id,after.id)) {
        if (!expected(job,after)) this.finish(job,'Voice state changed. No return.');
        else if (this.pending.has(job.id) && this.now()-job.created <= 5000 &&
          before.channelId === job.source && sessionKey(before) === job.session &&
          before.serverMute === !!job.muted && before.serverDeaf === !!job.deaf) this.observed.add(job.id);
      }
    };
    this.gap = () => { this.observed.clear(); this.pending.clear(); };
    this.unavailable = guild => {
      for (const {id} of this.forGuild.all(guild.id)) {
        this.observed.delete(id);
        this.pending.delete(id);
      }
    };
  }
  start(track) {
    if (this.timer) return;
    this.client.on('voiceStateUpdate',this.onChange);
    this.client.on('shardDisconnect',this.gap);
    this.client.on('shardReconnecting',this.gap);
    this.client.on('guildUnavailable',this.unavailable);
    this.client.on('invalidated',this.gap);
    const run = () => track(this.tick());
    this.timer = setInterval(run,1000);
    this.timer.unref?.();
    run();
  }
  close() {
    this.closed = true;
    clearInterval(this.timer);
    this.client.off('voiceStateUpdate',this.onChange);
    this.client.off('shardDisconnect',this.gap);
    this.client.off('shardReconnecting',this.gap);
    this.client.off('guildUnavailable',this.unavailable);
    this.client.off('invalidated',this.gap);
    this.gap();
  }
  note(guild, message) {
    this.last.set(guild,message);
    this.report(guild,'autonomy',message);
  }
  finish(job, message) {
    this.pending.delete(job.id);
    this.observed.delete(job.id);
    if (this.remove.run(job.id).changes) this.note(job.guild,label[job.action]+' · '+message);
  }
  reconfigure(guild) {
    const cfg = this.settings(guild,'autonomy');
    for (const job of this.forGuild.all(guild)) {
      if (!enabled(cfg,job.action,job.category)) this.finish(job,'Timer disabled. Check Discord manually.');
    }
  }
  rows(guild) {
    const jobs = this.forGuild.all(guild);
    const rows = [{label:'Pending returns',detail:String(jobs.length)}];
    const cfg = this.settings(guild,'autonomy');
    if (cfg.enabled && cfg.proactive && !this.settings(guild,'events').enabled)
      rows.push({label:'Initiative paused',detail:'Enable Events and ask everyone to opt in.'});
    if (cfg.enabled && cfg.resume && (cfg.mute || cfg.deafen || cfg.move) &&
      !this.client.guilds.cache.get(guild)?.members.me?.permissions.has(P.ViewAuditLog))
      rows.push({label:'Restart recovery unavailable',detail:'View Audit Log is missing. Uninterrupted timers still work.'});
    if (this.last.has(guild)) rows.push({label:'Last recovery',detail:this.last.get(guild)});
    return rows.concat(jobs.slice(0,40).map(job=>({
      label:label[job.action]+' · '+job.category,
      detail:job.due ? 'Due in '+Math.max(0,Math.ceil((job.due-this.now())/1000))+' s at refresh' : 'Waiting for Discord',
    })));
  }

  // Reserve before writing so a storage error cannot silently turn a timed
  // rule into an indefinite one. An unconfirmed write is never reversible.
  async apply({guild,voice,category,action,destination,write,originalReason}) {
    const cfg = this.settings(guild.id,'autonomy');
    if (!enabled(cfg,action,category)) {
      await write(originalReason);
      return 'applied';
    }
    const session = sessionKey(voice);
    if (this.closed || !session || typeof voice.serverMute !== 'boolean' || typeof voice.serverDeaf !== 'boolean') {
      this.note(guild.id,'Timed action skipped. Voice session unavailable.');
      return 'inactive';
    }
    const id = randomUUID();
    try {
      this.insert.run(id,guild.id,voice.id,this.client.user.id,category,action,session,
        voice.channelId,action === 'move' ? destination : voice.channelId,+voice.serverMute,+voice.serverDeaf,this.now());
    } catch {
      this.note(guild.id,'Timed action skipped. A timer already exists or could not be saved.');
      return 'unavailable';
    }
    const job = this.read.get(id);
    this.pending.add(id);
    try {
      await write(reason(job));
    } catch (error) {
      this.finish(job,'Action unconfirmed. Check Discord manually.');
      throw error;
    }
    if (this.arm.run(this.now()+cfg[action+'Seconds']*1000,id).changes)
      this.note(guild.id,label[action]+' scheduled.');
    return 'applied';
  }
  async tick() {
    if (this.closed || this.busy) return;
    this.busy = true;
    try {
      const now = this.now();
      for (const job of this.ready.all(now,now-60000)) {
        if (this.closed) return;
        try {
          if (!job.due || this.now()-job.due > 300000) {
            this.finish(job,'Expired. Check Discord manually.');
            continue;
          }
          const guild = this.client.guilds.cache.get(job.guild);
          if (!guild?.available) continue;
          await this.restore(job,guild);
        } catch {
          if (!this.closed) this.finish(job,'Could not verify or restore. Check Discord manually.');
        }
      }
    } finally { this.busy = false; }
  }
  async restore(job,guild) {
    const {user,action,bot} = job;
    const cfg = this.settings(job.guild,'autonomy');
    const current = () => !this.closed && guild.available && this.client.guilds.cache.get(job.guild) === guild &&
      this.client.user?.id === bot && bot !== user && user !== guild.ownerId && !this.operators?.has(user) &&
      enabled(this.settings(job.guild,'autonomy'),action,job.category) && this.read.get(job.id)?.due === job.due &&
      expected(job,guild.voiceStates.cache.get(user));
    const skip = () => {
      if (!this.closed) this.finish(job,'Access or state changed. Check Discord manually.');
    };
    if (!current()) return skip();
    const me = await guild.members.fetchMe({force:true});
    const member = await guild.members.fetch({user,force:true});
    if (!current()) return skip();
    const continuous = this.observed.has(job.id);
    if (!continuous && (!cfg.resume || !await verifiedAfterGap(guild,job))) {
      if (!this.closed) this.finish(job,'Ownership unverified. Check Discord manually.');
      return;
    }
    const room = guild.channels.cache.get(job.destination);
    const target = guild.channels.cache.get(job.source);
    const allowed = channel => channel?.type === ChannelType.GuildVoice && channel.guildId === job.guild &&
      channel.permissionsFor(me)?.has([...access,voicePermissions[action]]) &&
      channel.permissionsFor(member)?.any(protectedPermissions) === false;
    if (!current() || (continuous ? !this.observed.has(job.id) : !this.settings(job.guild,'autonomy').resume) ||
        me !== guild.members.me || me?.id !== bot || member?.id !== user || member.guild !== guild ||
        member.user.bot !== false || member.user.system || !member.manageable ||
        member.permissions.any(protectedPermissions) || !allowed(room) ||
        (action === 'move' && (job.source === job.destination || !allowed(target) ||
          target.full || !target.permissionsFor(member)?.has(access)))) return skip();
    // Atomically claim this job immediately before its single Discord write.
    // A REST failure needs review, never a delayed replay against a new state.
    if (!this.remove.run(job.id).changes) return;
    this.pending.delete(job.id);
    this.observed.delete(job.id);
    const why = 'Kiku timed voice recovery';
    try {
      if (action === 'mute') await member.voice.setMute(false,why);
      else if (action === 'deafen') await member.voice.setDeaf(false,why);
      else if (action === 'move') await member.voice.setChannel(target,why);
      this.note(job.guild,label[action]+' completed.');
    } catch { this.note(job.guild,label[action]+' failed. Check Discord manually.'); }
  }
}
