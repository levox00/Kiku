import { ChannelType } from 'discord.js';
import { toggle, select, option, number, input as field } from './integration-settings.js';

const text = (key, label, help, value) => field(key, label, help, value, 300);
const named = item => option(item.id, item.name);
const empty = option('none', 'Not selected');

export function cosmetic(guild, role) {
  return !!role && role.guild === guild && role.id !== guild.id && !role.managed && !role.tags
    && role.permissions.bitfield === 0n && ![...guild.channels.cache.values()].some(channel =>
      channel.permissionOverwrites?.cache.get(role.id)?.allow?.bitfield > 0n);
}

export function actionPage({ guild }) {
  const channels = [...guild.channels.cache.values()];
  const voice = [empty, ...channels.filter(c => c.type === ChannelType.GuildVoice).map(named)];
  const roles = [...(guild.roles?.cache?.values() ?? [])].filter(r => r.id !== guild.id);
  return {
    id: 'actions', title: 'Discord actions',
    description: 'Mention Kiku in chat or say its name in a call. Confirm requests in the same channel within 90 seconds.',
    sections: [
      { title: 'Who can ask', description: 'Only enabled requests from the selected sources are accepted.', fields: [
        toggle('enabled', 'Discord actions', 'Turn on the actions below for this server. Pending nickname restores remain active when turned off.'),
        toggle('chatEnabled', 'Chat mentions', 'Start the message with a direct mention of Kiku.'),
        select('chatChannel', 'Chat channel', 'Applies to mentions, including voice channel chats.', [
          option('any', 'All text and voice channels'),
          ...channels.filter(c => [ChannelType.GuildText, ChannelType.GuildVoice].includes(c.type)).map(named),
        ]),
        toggle('voiceEnabled', 'Voice requests', 'Use final speech from a participant in the current call. Buttons appear in the voice chat.'),
        toggle('naturalRequests', 'Natural requests', 'Let the dialogue model interpret requests for enabled actions only. Review each proposal before confirming.'),
        select('requestRole', 'Request access', 'The selected role applies to all actions. Only operators can request by default.', [
          option('operators', 'Kiku operators'), option('staff', 'Manage Server'), option('everyone', 'Everyone'), ...roles.map(named),
        ]),
        number('cooldownSeconds', 'Cooldown in seconds', 'Per requester and action on this server.', 30, 5, 3600),
      ] },
      { title: 'Voice rooms and teams', description: 'People choose whether to move. The requester starts the move after people opt in.', fields: [
        toggle('joinEnabled', 'Join call', 'Chat only. “@Kiku join my call” asks Kiku to join your current voice channel after you confirm.'),
        toggle('privateEnabled', 'Create private rooms', '“Create us a private gaming channel.” Shared rooms include the active call participants.'),
        toggle('teamsEnabled', 'Make two teams', '“Make two teams.” Kiku shuffles the participants in its call.'),
        toggle('moveTeams', 'Offer team moves', 'Let each member choose to move to their assigned team room.'),
        toggle('moveEnabled', 'Offer group moves', '“Move us to the second channel.” Only the two destinations below can be used.'),
        select('firstChannel', 'First channel', 'Team one or the first group destination.', voice),
        select('secondChannel', 'Second channel', 'Team two or the second group destination.', voice),
      ] },
      { title: 'Polls and reminders', description: 'Polls are public in the source channel. Kiku sends reminders by direct message.', fields: [
        toggle('pollEnabled', 'Discord polls', 'Include the choices in your request. Try “Poll Dinner? | Pizza | Sushi”.'),
        text('pollChoices', 'Fallback poll answers', 'Optional. Only used without inline choices. Separate 2–10 options with |.', ''),
        number('pollHours', 'Poll duration in hours', 'Discord closes the poll automatically.', 24, 1, 168),
        toggle('modelChoices', 'Extract poll options only', 'When Natural requests is off, use the model only for explicit polls with alternatives.'),
        toggle('reminderEnabled', 'Personal reminders', '“Remind me tomorrow at 6 pm to practice.” Uses the time zone of this computer.'),
      ] },
      { title: 'Roles and nicknames', description: 'Roles need the recipient’s consent. Nicknames apply only to the requester.', fields: [
        toggle('roleEnabled', 'Grant a cosmetic role', '“Give Max the Minecraft role.” Granting to others also requires Manage Roles.'),
        select('grantRole', 'Allowed role', 'Choose one role with no permissions or channel grants below Kiku’s role.', [
          empty, ...roles.filter(r => cosmetic(guild, r)).map(named),
        ]),
        toggle('nicknameEnabled', 'Temporary nickname', '“Change my Discord nickname to Pixel.” Kiku restores the previous nickname unless someone has changed it.'),
        toggle('rouletteEnabled', 'Nickname roulette', 'Try “Nickname roulette: Pixel, Kiwi or Mochi”. Review the draw before accepting.'),
        text('rouletteNames', 'Fallback roulette names', 'Optional. Only used without inline names. Separate names with |.', ''),
        number('nicknameMinutes', 'Nickname duration in minutes', 'Also applies to roulette. Restores survive restarts.', 15, 1, 1440),
      ] },
    ],
  };
}

export const choices = value => String(value).split('|').map(v => v.trim());
export const inlineList = value => value.split(/\s*(?:\||;|,(?:\s+(?:und|oder|or|and)\b)?)\s*|\s+(?:oder|und|or|and)\s+/iu)
  .map(s=>s.trim().replace(/^["„“'«]|["”‘'»]$/gu,''));
const unique = list => new Set(list.map(s => s.toLowerCase())).size === list.length;
export const validNames = list => Array.isArray(list) && list.length >= 2 && list.every(validName) && unique(list);
export const validChoices = list => Array.isArray(list) && list.length >= 2 && list.length <= 10
  && list.every(v => typeof v === 'string' && v.trim() && v.length <= 55) && unique(list);
export const validName = name => typeof name === 'string' && name.length <= 32
  && /^[\p{L}\p{N}][\p{L}\p{M}\p{N} ._'-]*$/u.test(name)
  && !/\b(?:admin|administrator|moderator|discord|support|staff|kiku)\b/i.test(name);

export function validate(settings, guild) {
  if (!settings.enabled) return;
  const room = id => guild.channels.cache.get(id)?.type === ChannelType.GuildVoice;
  if (settings.teamsEnabled && settings.moveTeams && (!room(settings.firstChannel) || !room(settings.secondChannel)
      || settings.firstChannel === settings.secondChannel)) throw new Error('Choose two different team channels.');
  if (settings.moveEnabled && !room(settings.firstChannel) && !room(settings.secondChannel)) throw new Error('Choose at least one group destination.');
  if (settings.roleEnabled && (settings.grantRole === settings.requestRole || !cosmetic(guild, guild.roles.cache.get(settings.grantRole)))) {
    throw new Error('Select a separate role without guild permissions or channel grants.');
  }
  if (settings.pollEnabled && settings.pollChoices && !validChoices(choices(settings.pollChoices))) throw new Error('Enter 2–10 distinct poll answers of 1–55 characters.');
  if (settings.rouletteEnabled && settings.rouletteNames) {
    const list = choices(settings.rouletteNames);
    if (!validNames(list)) throw new Error('Enter at least two distinct safe nickname choices.');
  }
}

const amounts = { ein: 1, eine: 1, einer: 1, eins: 1, zwei: 2, drei: 3, fünf: 5, zehn: 10, one: 1, two: 2, three: 3, five: 5, ten: 10 };
function reminder(input, now) {
  const relative = /^in (\d{1,5}|[\p{L}]+) (min(?:uten?)?|std|stunde[n]?|hours?|hrs?|minutes?|mins?)\b[\s,:-]+(.+)$/iu.exec(input);
  if (relative) {
    const amount = Number(relative[1]) || amounts[relative[1].toLowerCase()];
    const minutes = amount * (/^m/i.test(relative[2]) ? 1 : 60);
    if (minutes > 0 && minutes <= 43200) return { due: now + minutes * 60000, text: relative[3] };
    return null;
  }
  const clock = /^(morgen|heute|tomorrow|today) (?:um |at )?(\d\d?)(?::(\d\d))?(?:\s*(Uhr|am|pm))?[\s,:-]+(.+)$/i.exec(input);
  if (!clock) return null;
  const [, day, h, m = '0', marker = '', message] = clock;
  let hour = Number(h);
  if (/^[ap]m$/i.test(marker)) {
    if (hour < 1 || hour > 12) return null;
    hour = hour % 12 + (/^p/i.test(marker) ? 12 : 0);
  }
  if (hour > 23 || +m > 59) return null;
  const date = new Date(now);
  if (/^(morgen|tomorrow)$/i.test(day)) date.setDate(date.getDate() + 1);
  date.setHours(hour, Number(m), 0, 0);
  return date > now && date.getHours() === hour ? { due: date.getTime(), text: message } : null;
}

// A single confirmation must never silently select one of two requests.
export const compoundRequest = text => /\b(?:and (?:also |then )?|und (?:auch |dann )?)(?:please |bitte )?(?:set|change|make|create|move|split|remind|rename|start|ändere|erstelle?|mach(?:e)?|erinnere?|verschiebe?)\b/iu.test(text);

// Match the entire request. Never infer a destination from a name, link or model output.
const target = '(?:(?:den|dem|meinen|meinem|unseren|unserem|the|my|our) )?(?:voice[ -]?(?:call|chat|channel)|call|voice|vc|sprachkanal|sprachchat|anruf)';
const destination = '(?:(?:in|zum|zu|into|to) )?' + target;
const fillers = '(?: (?:bitte|mal|kurz|please)){0,3}';
const joinPatterns = [
  new RegExp('^/?join(?:e|en)?' + fillers + '(?: (?:uns|us|mir|me|zu uns|zu mir|' + destination + '))?(?: rein)?$'),
  new RegExp('^(?:komm(?:e|en)?|come|tritt)' + fillers + '(?: zu (?:mir|uns))? ' + destination + '(?: bei| rein)?$'),
  new RegExp('^(?:(?:zu uns|zu mir) )?' + destination + fillers + ' (?:joinen|kommen|beitreten)$'),
];
function joinRequest(input) {
  const phrase = input.toLowerCase().replace(/^(?:hey|hi|hallo)[, ]+/, '')
    .replace(/^(?:bitte|please) /, '').replace(/,? (?:bitte|please)$/, '');
  const request = phrase.replace(/^(?:kannst du|könntest du|würdest du|can you|could you|would you) /, '')
    .replace(/^(?:(?:bitte|please|mal|kurz|jetzt) ){1,3}/, '');
  return joinPatterns.some(pattern => pattern.test(request));
}

// Explicit commands also work without a running dialogue model.
export function parseAction(text, now) {
  if (typeof text !== 'string' || text.length > 900 || compoundRequest(text)) return;
  const input = text.normalize('NFC').replace(/\s+/g, ' ').trim().replace(/^(?:bitte|please)\s+/i, '').replace(/[.!?]+$/, '').trim();
  if (joinRequest(input)) return { kind: 'join' };
  let m = /^(?:erstell(?:e)?|mach(?:e)?) (uns|mir) (?:einen? )?privaten? (?:([\p{L}\p{N} _-]{1,40}?)[ -])?(?:sprachkanal|voice[ -]?channel|channel|kanal)$/iu.exec(input);
  if (m) return { kind: 'private', group: /^uns$/i.test(m[1]), name: m[2] || 'Gaming' };
  m = /^(?:make|create) (?:(us|me) )?(?:a )?private (?:([\p{L}\p{N} _-]{1,40}?)[ -])?(?:voice[ -]?)?(?:channel|room)$/iu.exec(input);
  if (m) return { kind: 'private', group: /^us$/i.test(m[1]), name: !m[2] || /^voice$/i.test(m[2]) ? 'Gaming' : m[2] };
  if (/^(?:mach(?:e)?|bild(?:e)?|erstell(?:e)?|make|create|split us into|teil(?:e)? uns in) (?:(?:zwei|two|2) )?teams(?: ein)?$/i.test(input)) return { kind: 'teams' };
  m = /^(?:verschieb(?:e)?|zieh(?:e)?|move) (?:uns|us)(?: alle| all)? (?:in|nach|to|into) (?:den |the )?(.+)$/i.exec(input);
  if (m) return { kind: 'move', destination: m[1] };
  m = /^(?:(?:mach(?:e)?|start(?:e)?|erstell(?:e)?) (?:eine )?|(?:make|create|start) (?:a )?)?(?:abstimmung|umfrage|poll)[\s,:-]+(.+)$/i.exec(input);
  if (m) {
    const [question, ...answers] = choices(m[1]);
    return { kind: 'poll', question, answers };
  }
  m = /^(?:erinnere? mich|remind me) (.+)$/i.exec(input);
  if (m) return { kind: 'reminder', ...reminder(m[1], now) };
  m = /^(?:gib|give) (\S+(?: \S+)*?) (?:die |the )?(.+?)[ -](?:rolle|role)$/i.exec(input);
  if (m) return { kind: 'role', person: m[1], role: m[2] };
  m = /^(?:ändere meinen discord[ -](?:namen|nickname) (?:in|zu)|discord[ -]nickname|(?:change|set) my discord nickname to) (.+)$/i.exec(input);
  if (m) return { kind: 'nickname', name: m[1] };
  m = /^(?:spitznamen?|nicknamen?)[ -]?roulette(?:(?:\s*[:,|-]\s*|\s+(?:mit|aus|zwischen|with|from)\s+)(.+))?$/i.exec(input);
  if (m) return {kind:'roulette',names:m[1] ? inlineList(m[1]) : []};
}
