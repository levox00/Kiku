import { input, number, option, select, toggle } from './integration-settings.js';
import { ensure } from './store.js';

export function autonomyPage() {
  return {
    id:'autonomy', title:'Autonomy',
    description:'Choose when Kiku joins a conversation and how long her own voice actions last on this server.',
    sections:[
      {
        title:'Conversation', description:'Applies to Cascade voice calls. Commands and moderation always run first.',
        fields:[
          toggle('enabled','Enable Autonomy','Master switch for all sections. Switching off cancels pending returns and leaves Discord unchanged.'),
          select('turns','Group replies','Direct requests always get through. Balanced also answers open questions and samples other remarks.',[
            option('balanced','Balanced'), option('direct','Only when addressed'), option('all','Every turn'),
          ]),
          input('alias','Extra call name','Optional nickname alongside Kiku. Voice commands still start with Kiku.','',32),
          number('talk','Join other remarks (%)','Chance of commenting on a group remark in Balanced mode. Kiku skips turns addressed to someone else.',35,0,100),
          number('gap','Time between comments (s)','Minimum gap before joining in again without a direct question.',8,0,300),
          toggle('listen','Skip short acknowledgements','Let “mhm” and similar responses pass in solo and Balanced calls.',true),
        ],
      },
      {
        title:'Initiative', description:'Needs Events enabled and “Kiku events on” from every listener. Shared Events limits still apply.',
        fields:[
          toggle('proactive','Start conversations','After a quiet spell, try one short line about the last remark using the configured dialogue model.'),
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
