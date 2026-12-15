import { GatewayIntentBits } from 'discord.js';
import { toggle, number, input } from './integration-settings.js';

export function presenceAvailable(client) {
  return client?.options?.intents?.has?.(GatewayIntentBits.GuildPresences) === true;
}

const lines = (key, label, help, value = '') => input(key, label, help, value, 1500, true);
const language = () => ({
  key:'language', label:'Reply language', type:'select', default:'en',
  help:'For direct commands and built-in lines. Both English and German commands work.',
  options:[{id:'en', label:'English'}, {id:'de', label:'German'}],
});

export function socialPages({client} = {}) {
  return [
    {
      id:'relationships', title:'Relationships',
      description:'Optional memories for this server. Each person chooses what to share.',
      sections:[
        {
          title:'Personal details', description:'Say Kiku in voice or mention @Kiku in chat. Chat messages are visible in their channel.',
          fields:[
            toggle('enabled', 'Social memory', 'Kiku social on creates a local profile. Kiku social off deletes it and all associated groups. Friendship is separate.'),
            language(),
            toggle('nicknames', 'Preferred names', 'Say “Kiku, call me Pixel” to set your name in solo calls. Say “Kiku, forget nickname” to clear it.'),
            toggle('birthdays', 'Birthdays', 'Kiku birthday 24.12 saves day and month for solo greetings. Use birthday share 24.12 to allow group greetings or birthday off to remove it. Enable greetings in Events.'),
            toggle('welcomes', 'Remember a return', 'Remember the last active voice date to welcome someone back. Also enable return greetings in Events.'),
            number('awayDays', 'Days away', 'Minimum time away before a return greeting.', 7, 1, 365),
          ],
        },
        {
          title:'Groups and inside jokes', description:'Only the same set of consenting participants can recall a shared joke. Use voice for private details.',
          fields:[
            toggle('groups', 'Recognize repeat groups', 'Each participant must say Kiku groups on. Kiku groups off erases every group and shared joke involving you.'),
            toggle('jokes', 'Remember inside jokes', 'In a solo call say Kiku joke private followed by a line. In a consenting group use joke share. Use recall joke or forget joke in the same audience.'),
          ],
        },
        {
          title:'Conversation tone', description:'Personal banter preferences and account friendship always apply to roasts.',
          fields:[
            toggle('moods', 'Adapt to mood', 'Kiku mood tired sets a one-hour hint. Kiku mood on also recognizes simple spoken self-reports such as “I am tired”. Kiku mood off clears both.'),
            toggle('roasts', 'Friendly roasts on request', 'Kiku roast me asks for one gentle line about yourself. No targeting others. Disabled for low or tired moods.'),
            number('roastFriendship', 'Minimum friendship', 'At least Friend (30). Set 60 for Close friend.', 30, 30, 100),
            number('roastCooldown', 'Roast cooldown (minutes)', 'Minimum interval per person on this server.', 10, 1, 1440),
          ],
        },
      ],
    },
    {
      id:'gaming', title:'Gaming', description:'Share a game on request and track your own results on this server.',
      sections:[
        {
          title:'Game sharing', description:'Say Kiku in voice or mention @Kiku in chat. Your own game is private to your requests unless you enable call sharing.',
          fields:[
            toggle('enabled', 'Gaming commands', 'Kiku gaming on opts in. Kiku game Portal 2 sets the game. Kiku my game shows it. Kiku gaming off deletes game data and stats.'),
            language(),
            toggle('presence', 'Read Discord game activity', (presenceAvailable(client) ? 'Presence intent active. ' : 'Enable Presence Intent in Discord and restart with KIKU_DISCORD_PRESENCES=1. ') +
              'After Kiku gaming on, Kiku presence on enables personal requests. Kiku share game on also lets people in the same call ask about your live Discord game. Kiku share game off stops sharing. Manual titles stay out of call lookups.'),
            toggle('suggestions', 'Suggest a game', 'Say “Kiku, suggest a game” to pick a title from the list below.'),
            lines('games', 'Game suggestions', 'One title per line, up to 60 characters each.', 'Minecraft\nPortal 2\nStardew Valley\nRocket League'),
          ],
        },
        {
          title:'Match diary', description:'Self-reported totals per game. Kiku does not connect to game accounts.',
          fields:[
            toggle('stats', 'Results and achievements', 'Kiku win or Kiku loss records one result. Use stats, achievements or reset stats for the current game.'),
            toggle('challenges', 'Personal challenges', 'With results enabled, Kiku challenge starts a goal for the current game and checks its progress.'),
            number('challengeWins', 'Wins per challenge', 'Additional wins needed for a new challenge. Existing targets are preserved.', 3, 1, 50),
          ],
        },
      ],
    },
    {
      id:'events', title:'Events', description:'Give Kiku a daily mood or let her start a conversation during quiet moments.',
      sections:[
        {
          title:'Voice participation', description:'Say Kiku in voice or mention @Kiku in chat. Spontaneous speech needs Cascade and consent from every listener.',
          fields:[
            toggle('enabled', 'Allow events', 'Everyone uses Kiku events on. Use pause events for a break, resume events to continue or events off to withdraw.'),
            language(),
            number('quietSeconds', 'Quiet time (seconds)', 'Wait after the latest call activity before speaking.', 90, 15, 3600),
            number('cooldownMinutes', 'Cooldown (minutes)', 'Time between spontaneous lines on this server.', 20, 1, 1440),
            number('maxPerCall', 'Limit per call', 'Includes greetings, conversation starters and fun events.', 3, 1, 20),
            toggle('dailyMood', 'Daily mood', 'Say “Kiku, daily mood” to hear today’s tone. Changes daily at midnight UTC. Serious replies take priority.'),
          ],
        },
        {
          title:'Greetings', description:'Enable the matching memories in Relationships. Only volunteered details are used.',
          fields:[
            toggle('birthdayGreetings', 'Birthday greetings', 'Once per UTC birthday. Group greetings also require explicit birthday sharing.'),
            toggle('returnGreetings', 'Welcome back', 'Greet someone after the configured days away in a solo call.'),
          ],
        },
        {
          title:'Spontaneous lines', description:'Use your own lines or leave a list empty for built-in suggestions. Lines are spoken as written.',
          fields:[
            toggle('starters', 'Conversation starters', 'Ask a light question after a quiet spell.'),
            lines('questions', 'Your questions', 'One question per line, up to 180 characters each.'),
            toggle('fun', 'Random mini events', 'Offer an optional quick activity such as a one-word story.'),
            lines('activities', 'Your mini events', 'One invitation per line, up to 180 characters each.'),
          ],
        },
      ],
    },
  ];
}
