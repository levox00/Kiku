import { randomUUID } from 'node:crypto';
import { MessageFlags, PermissionFlagsBits as P } from 'discord.js';

const day = 86400000;
const reason = 'Kiku · temporary nickname requested by member';

// Keep only the data needed while a job is pending. No audio, transcription
// history or delivery payloads go into the activity log or the Brain.
export class ActionJobs {
  constructor({ db, client, now, report, canRemind }) {
    Object.assign(this, { db, client, now, report, canRemind });
    db.exec(`CREATE TABLE IF NOT EXISTS integration_action_jobs (
      id TEXT PRIMARY KEY, guild TEXT NOT NULL, user TEXT NOT NULL, channel TEXT NOT NULL,
      source TEXT NOT NULL, kind TEXT NOT NULL, due INTEGER NOT NULL, retry INTEGER NOT NULL,
      value TEXT NOT NULL, previous TEXT
    );
    CREATE UNIQUE INDEX IF NOT EXISTS integration_one_nickname ON integration_action_jobs(guild,user)
      WHERE kind='nickname';
    CREATE INDEX IF NOT EXISTS integration_job_due ON integration_action_jobs(retry);`);
  }

  rows(guildId) {
    return this.db.prepare(`SELECT kind, COUNT(*) AS n FROM integration_action_jobs WHERE guild=? GROUP BY kind`)
      .all(guildId).map(row => ({ label: row.kind === 'reminder' ? 'Pending reminders' : 'Nickname restores', detail: String(row.n) }));
  }

  add(ctx, kind, value, due, previous = null) {
    const count = this.db.prepare('SELECT COUNT(*) AS n FROM integration_action_jobs WHERE guild=? AND user=? AND kind=?')
      .get(ctx.guild.id, ctx.userId, kind).n;
    if (count >= (kind === 'nickname' ? 1 : 5)) return false;
    this.db.prepare('INSERT INTO integration_action_jobs VALUES (?,?,?,?,?,?,?,?,?,?)')
      .run(randomUUID(), ctx.guild.id, ctx.userId, ctx.channel.id, ctx.source, kind, due, due, value, previous);
    return true;
  }

  async nickname(ctx, member, name, minutes) {
    if (member.nickname === name || !member.manageable || !member.permissions.has(P.ChangeNickname)
        || !ctx.guild.members.me.permissions.has(P.ManageNicknames)) return false;
    // Reserve the restore before the Discord write. Even if the reply is lost
    // we can conditionally restore the previous value after a restart.
    if (!this.add(ctx, 'nickname', name, this.now() + minutes * 60000, member.nickname)) return false;
    await member.setNickname(name, reason);
    return true;
  }

  async run(job) {
    const guild = this.client.guilds.cache.get(job.guild);
    if (!guild?.available) return false;
    const member = await guild.members.fetch({ user: job.user, force: true });
    if (this.closed || member?.id !== job.user || member.guild !== guild || member.user.bot !== false) return false;
    if (job.kind === 'nickname') {
      if (member.nickname !== job.value) return true; // Respect manual changes.
      if (!member.manageable || !guild.members.me?.permissions.has(P.ManageNicknames)) return false;
      await member.setNickname(job.previous, 'Kiku · restore temporary nickname');
      this.report(job.guild, 'actions', 'Nickname restored');
    } else if (job.kind === 'reminder') {
      if (!this.canRemind(guild, job, member)) {
        this.report(job.guild, 'actions', 'Reminder cancelled after access changed');
        return true;
      }
      await member.send({ content: '⏰ ' + job.value, allowedMentions: { parse: [] }, flags: MessageFlags.SuppressEmbeds });
      this.report(job.guild, 'actions', 'Reminder delivered privately');
    }
    return true;
  }

  async tick() {
    if (this.closed || this.busy) return;
    this.busy = true;
    try {
      const now = this.now();
      const due = this.db.prepare('SELECT * FROM integration_action_jobs WHERE retry<=? ORDER BY retry LIMIT 20').all(now);
      for (const job of due) {
        if (this.closed) return;
        // Claim once even if two workers see a due row. A crash leaves a
        // retryable job instead of silently abandoning a pending restore.
        if (!this.db.prepare('UPDATE integration_action_jobs SET retry=? WHERE id=? AND retry=?')
          .run(now + 60000, job.id, job.retry).changes) continue;
        let done = job.kind === 'reminder' && now - job.due > day;
        try {
          if (!done) done = await this.run(job);
        } catch (error) {
          // Deleted accounts, unknown guilds/members and blocked DMs.
          done = [10004, 10007, 10013, 50007].includes(error.code);
          this.report(job.guild, 'actions', done ? 'Scheduled action unavailable' : 'Scheduled action failed. Retrying.');
        }
        if (this.closed) return;
        if (done || now - job.due > 7 * day) {
          this.db.prepare('DELETE FROM integration_action_jobs WHERE id=?').run(job.id);
          if (!done) this.report(job.guild, 'actions', 'Nickname restore expired. Check permissions.');
        }
      }
    } finally { this.busy = false; }
  }

  close() { this.closed = true; }
}
