import { input, number, option, select, toggle } from './integration-settings.js';
import { ensure } from './store.js';

export function autonomyPage() {
  return {
    id:'autonomy', title:'Autonomy',
    description:'Choose when Kiku speaks, which tools she can use and how long her voice actions last on this server.',
    sections:[
      {
        title:'Conversation', description:'Applies to Cascade voice calls. Commands and moderation always run first.',
        fields:[
          toggle('enabled','Enable Autonomy','Controls optional initiative, style, tools and timers. Group replies also work with Autonomy off.'),
          select('turns','Group replies','Balanced uses names and recent spoken replies to interpret “you”. Only when addressed requires a call name. Every turn bypasses group filtering.',[
            option('balanced','Balanced'), option('direct','Only when addressed'), option('all','Every turn'),
          ]),
          input('alias','Extra call name','Optional nickname alongside Kiku. Voice commands still start with Kiku.','',32),
          number('talk','Join other remarks (%)','Chance of commenting on a group remark in Balanced mode. Kiku skips turns addressed to someone else.',35,0,100),
          number('gap','Time between comments (s)','Minimum gap before joining in again without a direct question.',8,0,300),
          toggle('listen','Skip short acknowledgements','Let “mhm” and similar responses pass in solo and Balanced calls.',true),
        ],
      },
      {
        title:'Conversation tools', description:'After a pause, the configured text model sees recent remarks and may choose one tool. Enable Events and say “Kiku events on”. Everyone in a call must opt in.',
        fields:[
          select('tools','Tool mode','Preview records decisions here. Suggest sends confirmation cards. Automatic also allows the direct actions selected below.',[
            option('off','Off'),option('preview','Preview only'),option('suggest','Suggest actions'),option('auto','Automatic'),
          ]),
          toggle('toolVoice','Cascade voice','Use final speech from the current call. AI Actions also requires Voice requests and Natural requests.'),
          toggle('toolChat','Channel chat','Consider ordinary messages by opted-in authors. Requires Chat, Include ordinary messages, Chat mentions and Natural requests.'),
          number('toolTurns','Recent remarks','Keep this many short remarks in memory for up to one minute. Chat history stays with one author and channel.',4,1,8),
          number('toolPause','Pause before choosing (s)','Wait for a break. New speech cancels the pending decision.',4,1,20),
          number('toolCooldown','Action interval (s)','Minimum time between choices on this server. Each feature keeps its own limits.',60,5,3600),
          number('toolLimit','Action limit','Maximum per call or per ten minutes of chat on this server.',4,1,30),
        ],
      },
      {
        title:'Direct actions', description:'Automatic mode only. Enable each feature on its own page too. Personal changes and reminders still need confirmation.',
        fields:[
          toggle('autoPoll','Publish polls','Post a vote with choices from the conversation in the same channel.'),
          toggle('autoRoom','Create private rooms','Create a private room for the speaker or current call. Nobody is moved.'),
          toggle('autoTeams','Teams and move invitations','Post teams or invite volunteers to move. Each person still opts in.'),
          toggle('autoSound','Play sounds','Choose a Soundboard slot with reaction phrases. Requires automatic reactions, friendship and permission to play.'),
          toggle('autoGame','Suggest games','Offer a game from Gaming to an opted-in player.'),
        ],
      },
      {
        title:'Context moderation', description:'Cascade voice only. An exact rule always takes priority. Context can flag the latest speaker once. Preview never changes points or Discord.',
        fields:[
          toggle('contextSerious','Recognize targeted abuse','Use the enabled Serious rule or one point for a personal insult. The model can misread context. Test in Preview first.'),
          toggle('contextFunny','Recognize playful challenges','Use the enabled Funny rule for a willing speaker. Friendship and banter settings apply.'),
          toggle('contextLive','Apply context matches','Requires Automatic mode and live Moderation rules. Voice mutes, deafens and moves require matching recovery timers. Kicks and bans always stay in review.'),
          toggle('contextRemoval','Allow disconnects and timeouts','Also allow these configured outcomes for context matches. Leave off to hold them for review.'),
        ],
      },
      {
        title:'Initiative', description:'Needs Events enabled and “Kiku events on” from every listener. Shared Events limits still apply.',
        fields:[
          toggle('proactive','Start conversations','After a pause, ask about a recent game or call question in groups, or let the dialogue model respond to the last remark.'),
          number('quiet','Silence before speaking (s)','Wait after the latest audible activity. The longer Events wait wins.',45,15,3600),
          number('cooldown','Minimum interval (s)','Time between spontaneous lines. The longer Events cooldown wins.',300,60,86400),
          number('limit','Maximum per call','Counts all spontaneous lines, including Events. The smaller limit wins.',3,1,20),
          number('chance','Spontaneity (%)','Chance per new topic. Kiku never keeps rolling during the same silence.',65,0,100),
          input('starters','Your conversation starters','Optional alternative to generated lines. One per line, up to 180 characters each.','',900,true),
        ],
      },
      {
        title:'Personality', description:'Fine-tune spoken replies alongside your character in Personality.',
        fields:[
          toggle('expressive','Companion style','Keep replies conversational and skip routine offers of help.',true),
          select('stance','Opinions','How readily Kiku takes a side.',[option('casual','Share a preference'),option('strong','Speak her mind'),option('neutral','Stay neutral')]),
          select('length','Reply length','Guidance for the dialogue model.',[option('short','One short reaction'),option('natural','Conversational'),option('detail','Explain when useful')]),
          toggle('questions','Ask follow-up questions','Only when the answer would add something.'),
        ],
      },
      {
        title:'Social behavior', description:'Friendship follows each person across servers. Their banter opt-out always wins.',
        fields:[
          select('teasing','Teasing','Only with friends who play along. Serious moments take priority.',[option('gentle','Gentle'),option('dry','Dry wit'),option('off','Off')]),
          number('bond','Minimum friendship','Required for teasing and spontaneous inside jokes.',30,30,100),
          toggle('mood','Adapt to mood','Use volunteered moods from Relationships and respond gently to distress.',true),
          toggle('jokes','Recall inside jokes','Initiative can use a saved Relationships joke once per call, only for the same consenting audience.'),
        ],
      },
      {
        title:'Moderation recovery', description:'Only new live actions by Kiku qualify. Leaving or changing channels cancels the return. Check pending actions below before switching off.',
        fields:[
          select('scope','Eligible rules','Applies to enabled timers, including actions in points steps.',[option('funny','Funny only'),option('serious','Serious only'),option('both','Funny and Serious')]),
          toggle('mute','Automatically unmute','Remove a server mute. Personal microphone settings stay untouched.'),
          number('muteSeconds','Mute duration (s)','From the successful action.',15,5,86400),
          toggle('deafen','Automatically undeafen','Clear only Kiku’s own server deafen.'),
          number('deafenSeconds','Deafen duration (s)','From the successful action.',15,5,86400),
          toggle('move','Return to original channel','Only if the member stayed at the destination and both still have access.'),
          number('moveSeconds','Return after (s)','From the successful move.',30,5,86400),
          toggle('resume','Resume after restart','Requires View Audit Log and matching evidence after a gap. Uncertain actions need manual review.',true),
        ],
      },
    ],
  };
}

export function validateAutonomy(value) {
  ensure(!value.alias || /^[\p{L}\p{N}][\p{L}\p{M}\p{N} '-]*$/u.test(value.alias), 'Use a spoken name without mentions or links.');
  for (const line of value.starters.split(/\r?\n/)) {
    ensure([...line].length <= 180 && !/[\p{Cc}<>@]|https?:\/\//iu.test(line), 'Keep each starter under 181 characters without mentions or links.');
  }
}
