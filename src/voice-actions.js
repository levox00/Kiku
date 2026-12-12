import { ChannelType, PermissionFlagsBits as P } from 'discord.js';

const required = {
  move: P.MoveMembers,
  disconnect: P.MoveMembers,
  mute: P.MuteMembers,
  deafen: P.DeafenMembers,
};
const protectedPermissions = [
  P.Administrator, P.ManageGuild, P.ManageRoles, P.ManageChannels, P.ManageMessages,
  P.ModerateMembers, P.BanMembers, P.KickMembers, P.MoveMembers, P.MuteMembers, P.DeafenMembers,
];
const access = [P.ViewChannel, P.Connect];

// The only possible target is the speaker attached to the live Discord mic.
// Callers may invalidate a pending lookup when policies or listening scopes change.
export async function applyVoiceAction({ client, session, userId, action, channelId, category, operators, isCurrent = () => true }) {
  if (typeof action !== 'string' || !Object.hasOwn(required, action)
      || !['funny', 'serious'].includes(category)) return 'invalid-rule';
  try {
    const mic = session?.mics?.get(userId);
    const guild = client.guilds.cache.get(session?.guildId);
    const botId = client.user?.id;
    if (!guild || !botId || !userId || !mic || !session.channelId) return 'inactive';
    if (userId === botId || operators?.has(userId) || userId === guild.ownerId) return 'protected';

    const present = () => !session.closed && !session.setupPending && isCurrent()
      && session.connection?.state?.status === 'ready'
      && session.mics.get(userId) === mic && guild.available && client.guilds.cache.get(guild.id) === guild
      && guild.voiceStates.cache.get(userId)?.channelId === session.channelId
      && guild.voiceStates.cache.get(botId)?.channelId === session.channelId;
    if (!present()) return 'inactive';

    // The host does not subscribe to GuildMembers. A cached member might
    // have been promoted since joining the call. Recheck the mic after I/O.
    const member = await guild.members.fetch({ user: userId, force: true });
    if (!present() || member?.id !== userId) return 'inactive';
    const me = guild.members.me;
    const source = guild.channels.cache.get(session.channelId);
    if (!me || source?.type !== ChannelType.GuildVoice) return 'inactive';
    if (member.user.bot || !member.manageable || member.permissions.any(protectedPermissions)
        || source.permissionsFor(member)?.any(protectedPermissions) !== false) return 'protected';
    if (!source.permissionsFor(me)?.has([...access, required[action]])) return 'missing-permission';

    const voice = member.voice;
    const reason = `Kiku voice moderation (${category})`;
    if (action === 'move') {
      const target = guild.channels.cache.get(channelId);
      if (target?.type !== ChannelType.GuildVoice || target.guildId !== guild.id
          || target.id === source.id || target.full) return 'invalid-destination';
      if (!target.permissionsFor(me)?.has([...access, P.MoveMembers])
          || !target.permissionsFor(member)?.has(access)) return 'missing-permission';
      await voice.setChannel(target, reason);
    } else if (action === 'disconnect') {
      await voice.disconnect(reason);
    } else if (action === 'mute') {
      if (voice.serverMute) return 'already-set';
      await voice.setMute(true, reason);
    } else if (action === 'deafen') {
      if (voice.serverDeaf) return 'already-set';
      await voice.setDeaf(true, reason);
    }
    return 'applied';
  } catch {
    // Discord errors can contain identifiers and request payloads.
    return 'discord-error';
  }
}
