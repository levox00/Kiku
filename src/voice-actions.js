import { ChannelType, MessageFlags, PermissionFlagsBits as P } from 'discord.js';

export const voicePermissions = Object.freeze({
  move: P.MoveMembers,
  disconnect: P.MoveMembers,
  mute: P.MuteMembers,
  deafen: P.DeafenMembers,
});
const seriousOnly = new Set(['count', 'warn', 'timeout', 'kick', 'ban']);
export const protectedPermissions = Object.freeze([
  P.Administrator, P.ManageGuild, P.ManageRoles, P.ManageChannels, P.ManageMessages,
  P.ModerateMembers, P.BanMembers, P.KickMembers, P.MoveMembers, P.MuteMembers, P.DeafenMembers,
]);
export const access = Object.freeze([P.ViewChannel, P.Connect]);

function warningText(warning, points) {
  if (typeof warning !== 'string' || [...warning].length > 300) return '';
  if (warning.includes('{points}')) {
    if (!Number.isSafeInteger(points) || points < 0) return '';
    warning = warning.replaceAll('{points}', String(points));
  }
  // Only the prefix added by the bot can be a mention. allowedMentions
  // independently restricts notifications at the Discord API boundary.
  return warning.replace(/[\p{Cc}\p{Bidi_Control}]/gu, ' ').trim().replaceAll('@', '＠');
}

// The only possible target is the speaker attached to the live Discord mic.
// Callers may invalidate a pending lookup when policies or listening scopes change.
export async function applyVoiceAction({
  client, session, userId, action, channelId, category, operators, warning, points, timeoutMinutes, recovery, isCurrent = () => true,
}) {
  if (typeof action !== 'string' || !['funny', 'serious'].includes(category)
      || !(Object.hasOwn(voicePermissions, action) || (category === 'serious' && seriousOnly.has(action)))) return 'invalid-rule';
  if (action === 'timeout' && (!Number.isInteger(timeoutMinutes) || timeoutMinutes < 1 || timeoutMinutes > 40320)) return 'invalid-rule';
  const message = action === 'warn' ? warningText(warning, points) : '';
  if (action === 'warn' && !message) return 'invalid-rule';
  try {
    const mic = session?.mics?.get(userId);
    const guild = client.guilds.cache.get(session?.guildId);
    const botId = client.user?.id;
    if (!guild || !botId || typeof userId !== 'string' || !/^\d{1,20}$/.test(userId) || !mic || !session.channelId) return 'inactive';
    if (userId === botId || operators?.has(userId) || userId === guild.ownerId) return 'protected';

    const present = () => !session.closed && !session.setupPending && isCurrent() === true
      && guild.id === session.guildId && client.user?.id === botId
      && session.connection?.state?.status === 'ready'
      && session.mics.get(userId) === mic && guild.available && client.guilds.cache.get(guild.id) === guild
      && guild.voiceStates.cache.get(userId)?.channelId === session.channelId
      && guild.voiceStates.cache.get(botId)?.channelId === session.channelId;
    if (!present()) return 'inactive';

    // The host does not subscribe to GuildMembers. A cached member might
    // have been promoted since joining the call. Recheck the mic after I/O.
    const member = await guild.members.fetch({ user: userId, force: true });
    if (!present() || member?.id !== userId || member.guild !== guild) return 'inactive';
    const me = guild.members.me;
    const source = guild.channels.cache.get(session.channelId);
    if (!me || source?.type !== ChannelType.GuildVoice || source.id !== session.channelId || source.guildId !== guild.id) return 'inactive';
    const voice = member.voice;
    if (voice.id !== userId || voice.guild !== guild) return 'inactive';
    if (operators?.has(userId) || member.user.bot !== false || member.user.system
        || !member.manageable || member.permissions.any(protectedPermissions)
        || source.permissionsFor(member)?.any(protectedPermissions) !== false) return 'protected';
    // A lower tier needs the same membership checks but no Discord write.
    if (action === 'count') return 'applied';
    const required = action === 'warn' ? P.SendMessages : voicePermissions[action];
    if (!source.permissionsFor(me)?.has(required ? [...access, required] : access)) return 'missing-permission';

    const reason = `Kiku voice moderation (${category})`;
    let write;
    if (action === 'move') {
      const target = guild.channels.cache.get(channelId);
      if (target?.type !== ChannelType.GuildVoice || target.guildId !== guild.id
          || target.id === source.id || target.full) return 'invalid-destination';
      if (!target.permissionsFor(me)?.has([...access, P.MoveMembers])
          || !target.permissionsFor(member)?.has(access)) return 'missing-permission';
      write = audit => voice.setChannel(target, audit);
    } else if (action === 'disconnect') {
      write = () => voice.disconnect(reason);
    } else if (action === 'mute') {
      if (voice.serverMute) return 'already-set';
      write = audit => voice.setMute(true, audit);
    } else if (action === 'deafen') {
      if (voice.serverDeaf) return 'already-set';
      write = audit => voice.setDeaf(true, audit);
    } else if (action === 'warn') {
      write = () => source.send({
        content: `<@${userId}> ${message}`,
        allowedMentions: { parse: [], users: [userId], repliedUser: false },
        flags: MessageFlags.SuppressEmbeds,
      });
    } else if (action === 'timeout') {
      if (!member.moderatable) return 'missing-permission';
      const until = Date.now() + timeoutMinutes * 60000;
      if (member.communicationDisabledUntilTimestamp >= until) return 'already-set';
      write = () => member.disableCommunicationUntil(until, reason);
    } else if (action === 'kick') {
      if (!member.kickable) return 'missing-permission';
      write = () => member.kick(reason);
    } else if (action === 'ban') {
      if (!member.bannable) return 'missing-permission';
      write = () => member.ban({ deleteMessageSeconds: 0, reason });
    }
    if (!present()) return 'inactive';
    if (recovery && ['mute','deafen','move'].includes(action)) {
      return await recovery.apply({guild,voice,category,action,destination:channelId,write,originalReason:reason});
    }
    await write(reason);
    return 'applied';
  } catch {
    // Discord errors can contain identifiers and request payloads.
    return 'discord-error';
  }
}
