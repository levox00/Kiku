import { PermissionFlagsBits as P } from 'discord.js';
import { access, protectedPermissions, voicePermissions } from './voice-actions.js';

const channelFlags = { warn: P.SendMessages, ...voicePermissions };
const guildFlags = { timeout: P.ModerateMembers, kick: P.KickMembers, ban: P.BanMembers };
const actions = [...Object.keys(channelFlags), ...Object.keys(guildFlags), 'points'];
const labels = new Map([
  [P.ViewChannel, 'View Channel'], [P.Connect, 'Connect'], [P.Speak, 'Speak'],
  [P.SendMessages, 'Send Messages'], [P.MoveMembers, 'Move Members'],
  [P.MuteMembers, 'Mute Members'], [P.DeafenMembers, 'Deafen Members'],
  [P.ModerateMembers, 'Timeout Members'], [P.KickMembers, 'Kick Members'], [P.BanMembers, 'Ban Members'],
]);
const result = (status, detail) => ({ status, detail });
const unknown = result('unknown', 'Could not verify access. Refresh after Kiku reconnects.');
const roleRequired = ['Kiku’s role above the speaker'];

// A manual refresh only looks up the bot itself. Guild roles, channel
// overwrites and voice states come from the gateway on each read.
export async function refreshBot(guild) {
  let timer;
  try {
    const member = await Promise.race([
      guild.members.fetchMe({ force: true }),
      new Promise(resolve => { timer = setTimeout(resolve, 1000); }),
    ]);
    return !!member && member === guild.members.me && member.guild === guild;
  } catch { return false; }
  finally { clearTimeout(timer); }
}

function roleOrder(guild, me) {
  const top = me.roles.highest;
  const everyone = guild.roles.everyone;
  if (top.comparePositionTo(everyone) <= 0) {
    return { blocked: true, ...result('limited', 'Move Kiku’s highest role above the roles it should moderate.') };
  }
  if (everyone.permissions.any(protectedPermissions)) {
    return { blocked: true, ...result('limited', 'Everyone has moderation privileges. Kiku protects all speakers.') };
  }
  for (const role of guild.roles.cache.values()) {
    if (role.id !== top.id && !role.tags?.botId && !role.permissions.any(protectedPermissions)
        && role.comparePositionTo(top) > 0) {
      return result('limited', 'Some roles outrank Kiku. Only members with lower roles can be moderated.');
    }
  }
  return result('ok', 'Only lower roles qualify. Kiku protects owners, staff, bots and operators.');
}

function check(permissions, flags, where) {
  if (!permissions) return unknown;
  const missing = flags.filter(flag => !permissions.has(flag)).map(flag => labels.get(flag));
  return missing.length ? result('missing', 'Missing ' + missing.join(', ') + ' ' + where + '.') : result('ok', '');
}

function summarize(checks, where, ready) {
  if (!checks.length) return result('limited', 'No ' + where + ' available.');
  const count = checks.filter(c => c.status === 'ok').length;
  if (count === checks.length) return result('ok', ready);
  if (count) return result('limited', 'Access verified for ' + count + ' of ' + checks.length + ' ' + where + '.');
  if (checks.some(c => c.status === 'unknown')) return unknown;
  const limited = checks.find(c => c.status === 'limited');
  if (limited) return limited;
  if (checks.every(c => c.detail === checks[0].detail)) return checks[0];
  return result('missing', 'No ' + where + ' have all the required permissions.');
}

// Advisory only. Never cache or trust this report when executing an action.
// No member roster or speaker identity is needed to evaluate a draft.
export function moderationPermissions(guild, rooms, unavailable = false) {
  const report = { actions: {}, channels: [], sourceChannelId: '', roles: { ...unknown, required: roleRequired } };
  const required = (action, base) => [...base, channelFlags[action] || guildFlags[action]].filter(Boolean).map(f => labels.get(f));
  const fallback = () => {
    for (const name of actions) report.actions[name] = { ...unknown, required: required(name, access) };
    report.channels = rooms.map(({id}) => ({ id, ...report.actions.move }));
    report.roles = { ...unknown, required: roleRequired };
    return report;
  };
  try {
    const me = guild.members?.me;
    if (unavailable || !guild.available || !me || me.guild !== guild || me.id !== guild.client.user.id || me.partial) return fallback();
    const current = guild.voiceStates.cache.get(me.id)?.channelId;
    if (current && !rooms.some(r => r.id === current)) return fallback();
    report.sourceChannelId = current || '';
    const { blocked, ...roles } = roleOrder(guild, me);
    report.roles = { ...roles, required: roleRequired };
    const server = me.permissions;
    const channels = rooms.map(room => {
      const {id} = room;
      try {
        if (room.guild === guild && room.guildId === guild.id) {
          return { id, permissions:room.permissionsFor(me), full:room.full };
        }
      } catch { /* Missing channel data must not grant access. */ }
      return {id};
    });
    const sources = current ? channels.filter(c => c.id === current) : channels;
    // Starting a new Kiku call needs Speak. An existing call can still
    // moderate without it. A move destination only needs access and Move.
    const base = current ? access : [...access, P.Speak];
    const sourceWhere = current ? 'in the current voice channel' : 'in voice channels';
    const describe = (name, verdict) => {
      const {status, detail} = blocked && verdict.status === 'ok' ? roles : verdict;
      return { status, required: required(name, base), detail };
    };
    for (const name of actions) {
      const grant = guildFlags[name];
      if (grant && !server.has(grant)) {
        report.actions[name] = describe(name, result('missing', 'Missing ' + labels.get(grant) + ' on this server.'));
        continue;
      }
      const flags = channelFlags[name] ? [...base, channelFlags[name]] : base;
      const checks = sources.map(c => check(c.permissions, flags, sourceWhere));
      const ready = name === 'points' ? 'Point counting is local. Check each enabled step separately.'
        : name === 'warn' ? 'Kiku can mention the speaker. Notifications depend on their Discord settings.'
        : 'Bot permissions verified ' + sourceWhere + '.';
      if (name !== 'move') {
        report.actions[name] = describe(name, summarize(checks, 'voice channels', ready));
        continue;
      }
      const destinationFlags = [...access, P.MoveMembers];
      report.channels = channels.map(target => {
        let verdict = check(target.permissions, destinationFlags, 'in the destination');
        if (target.id === current) verdict = result('limited', 'The destination must differ from the current channel.');
        else if (verdict.status === 'ok') {
          const other = checks.filter((_, i) => sources[i].id !== target.id);
          verdict = summarize(other, 'other voice channels', 'Bot access verified. The speaker must also be able to join.');
          if (target.full && ['ok', 'limited'].includes(verdict.status)) verdict = result('limited', 'This destination is currently full.');
        }
        return { id:target.id, ...describe(name, verdict) };
      });
      const destinations = report.channels.filter(c => c.id !== current);
      const source = summarize(checks, 'voice channels', ready);
      report.actions.move = describe(name, source.status === 'missing' ? source :
        summarize(destinations, 'destinations', 'Bot access verified. Speaker access is checked live.'));
    }
    return report;
  } catch { return fallback(); }
}
