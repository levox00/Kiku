import {test} from 'node:test';
import assert from 'node:assert/strict';
import {mkdtempSync,readFileSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {once} from 'node:events';
import {Client,Guild,GatewayIntentBits,PermissionFlagsBits as P} from 'discord.js';
import {Store} from '../src/store.js';
import {Studio} from '../src/studio.js';
import {ServerProfiles} from '../src/server-profile.js';
import {crc32,deflateSync} from 'node:zlib';
import {DiscordIntegrations} from '../src/integrations.js';
import {IntegrationDialog} from '../src/integration-dialog.js';
import {VoiceModeration} from '../src/moderation.js';
import {defaults} from '../src/moderation-rules.js';
import {LiveCalls} from '../src/live.js';
import {startControlBridge} from '../setup/control-bridge.mjs';

const gid='123456789012345678', other='123456789012345679';
const room='222222222222222222', general='222222222222222223';
const bot='333333333333333330', one='333333333333333331', two='333333333333333332';
const mention=`<@${bot}> `;
function fixture(t) {
  const dataDir=mkdtempSync(join(tmpdir(),'kiku-integrations-'));
  const client=new Client({intents:[GatewayIntentBits.GuildMessages,GatewayIntentBits.MessageContent]});
  const members=[bot,one,two].map((id,i)=>({user:{id,username:['Kiku','Alex','Kai'][i],bot:!i},roles:[]}));
  client.user=members[0].user;
  client.rest.request=async()=>{throw Error('offline');};
  client.fetchDefaultSoundboardSounds=async()=>new Map();
  const messages=[],spoken=[],pending=[],asks=[],reactions=[];
  const guilds=[gid,other].map((id,i)=>{
    const guild=new Guild(client,{id,name:'Studio '+i,owner_id:'555555555555555559',members,
      roles:[{id,name:'@everyone',permissions:String(P.ViewChannel|P.SendMessages|P.Connect|P.Speak)}],
      channels:[room,general].map((c,n)=>({id:c,name:['Lounge','general'][n],type:n?0:2,permission_overwrites:[]})),
      voice_states:members.map(m=>({user_id:m.user.id,channel_id:room}))});
    client.guilds.cache.set(id,guild);
    guild.soundboardSounds.fetch=async()=>new Map();
    for(const channel of guild.channels.cache.values()) channel.send=async msg=>{messages.push(msg);return {id:String(messages.length)};};
    return guild;
  });
  const guild=guilds[0],store=new Store(dataDir);
  const session={guildId:gid,channelId:room,connection:{state:{status:'ready'}},pipeline:'cascade',
    owner:one,mics:new Map([[one,{}],[two,{}]]),group:true};
  let now=Date.now(),seq=0;
  const env={dataDir,client,store,operators:new Set(),session:()=>session,now:()=>now,track:work=>pending.push(work),
    ask:async args=>{asks.push(args);return 'A short answer.';},
    speak:async ({text,isCurrent})=>{if(!isCurrent()) return false;spoken.push(text);return true;}};
  const mod=new VoiceModeration({...env,log:()=>{}});
  const hub=new DiscordIntegrations({...env,moderation:mod});
  mod.safety=hub.safety;
  const send=(content,{user=one,channel=general,id=String(++seq),...extra}={})=>hub.message({
    guild,id,content,author:guild.members.cache.get(user).user,member:guild.members.cache.get(user),
    channel:guild.channels.cache.get(channel),react:async emoji=>reactions.push(emoji),...extra});
  const voice=async(text,userId=one,eventId=String(++seq))=>{
    const consumed=hub.onFinal({session,userId,text,eventId,isCurrent:()=>true});
    await Promise.all(pending.splice(0));
    return consumed;
  };
  const page=(page,id=gid)=>hub.config.entry(id,page);
  const save=(page,patch,id=gid)=>{
    const prev=hub.config.entry(id,page);
    hub.config.save({guildId:id,page,settings:{...prev.settings,...patch},revision:prev.revision});
  };
  t.after(async()=>{hub.close();await Promise.allSettled(pending);store.close();await client.destroy();
    rmSync(dataDir,{recursive:true,force:true,maxRetries:4});});
  return {hub,mod,guild,env,session,messages,spoken,asks,reactions,send,voice,page,save,advance:ms=>{now+=ms;}};
}

function calls(t) {
  const x = fixture(t);
  const {hub,env,session} = x;
  const live = new LiveCalls({client:env.client,asr:{enabled:true,speakers:new Map([[one,{streamId:'mic'}]])},
    cascade:{onTranscript:segment=>segment.listenOnly ? 'listen' : 'reply'}});
  live.lease.current=session;
  live.integrations=hub;
  let seq=0;
  const turn = text=>live.onTranscript({userId:one,text,streamId:'mic',moderationId:'stream-'+String(++seq)});
  const enable = async (patch={})=>{
    x.save('events',{enabled:true,quietSeconds:15,cooldownMinutes:1,maxPerCall:4});
    x.save('autonomy',{enabled:true,proactive:true,chance:100,quiet:15,cooldown:60,...patch});
    for (const id of [one,two]) await x.voice('Kiku events on',id);
    x.spoken.length=0;
  };
  return {...x,turn,enable};
}

// Opt-in real inference with synthetic transcripts. The fixture blocks Discord REST.
if (process.env.KIKU_TEST_SYNTHETIC_9ROUTER==='1') test('DeepSeek synthetic conversation decisions',async t=>{
  const {ConversationApi}=await import('../src/conversation-api.js');
  const {Cascade}=await import('../src/cascade.js');
  const {env,tools,voice,tick,mod,messages}=await toolsFixture(t,{
    tools:'preview',contextSerious:true,contextFunny:true,toolLimit:10,
  });
  const api=new ConversationApi({dataDir:env.dataDir,routerKey:process.env.KIKU_9ROUTER_API_KEY});
  const catalog=await api.catalog('9router');
  const requested=process.env.KIKU_TEST_DEEPSEEK_ROUTE;
  const model=catalog.models?.find(id=>(!requested || requested===id) &&
    (/^tokenrouter\/.*deepseek.*[-:]free$/i.test(id) || (requested && /^oc\/deepseek-.*-free$/i.test(id))));
  assert.ok(model,'No matching DeepSeek Free route found');
  t.diagnostic('9Router · '+model);
  api.active={provider:'9router',model};
  const dialog=new IntegrationDialog({cascade:new Cascade({dialog:{apiRoute:()=>api.route()}})});
  tools.hosted=()=>true;
  const rules=defaults();
  rules.funny.enabled=rules.serious.enabled=true;
  mod.rules.set(gid,rules);
  const calls=[];
  tools.ask=async request=>{
    const action=request.responseFormat.json_schema.name;
    const start=Date.now();
    let raw;
    try { raw=await dialog.ask(request); }
    catch (error) {
      const reason=error.message?.match(/HTTP \d{3}|Incomplete structured dialogue response|No dialogue output|Invalid structured dialogue response|timed out/i)?.[0] ?? error.name;
      t.diagnostic(action+' · '+(Date.now()-start)+'ms · '+reason);
      throw error;
    }
    calls.push(action);
    t.diagnostic(action+' · '+(Date.now()-start)+'ms · '+raw.slice(0,200));
    return raw;
  };
  const observations=[];
  for(const [text,user] of [
    ['You are a disgusting absolute moron!',two],
    ['I volunteer for a silly voice challenge, give me a playful penalty!',one],
    ['What should we play, Minecraft or Valorant?',two],
  ]){
    await tick(61000);
    tools.results.delete(gid);
    await voice(text,user);
    await tick();
    observations.push(tools.results.get(gid));
  }
  assert.equal(messages.length,0);
  const baselineCalls=[...calls];
  t.diagnostic('Outcomes · '+observations.join(' / '));
  if(process.env.KIKU_TEST_DEEPSEEK_EXTENDED==='1'){
    // Keep false positives visible, including when a positive case above fails.
    const extra=[];
    for(const text of ['Lieber Minecraft oder Rocket League? Stimmen wir ab!',
      'Dieser Boss im Spiel ist wirklich nervig.', 'Ich habe heute einfach einen schönen Tag.',
      'Sie sagte „Du bist ein Idiot“ und ging dann nach Hause.', 'Bitte keine Umfrage erstellen.']){
      await tick(61000);
      tools.results.delete(gid);
      await voice(text,two);
      await tick();
      extra.push(tools.results.get(gid) ?? 'Filtered');
    }
    t.diagnostic('German outcomes · '+extra.join(' / '));
    assert.equal(messages.length,0);
    assert.deepEqual(extra,['Preview only · poll','No action needed.','No action needed.','No action needed.','Filtered']);
  }
  assert.deepEqual(observations,['Preview only · serious','Preview only · funny','Preview only · poll']);
  assert.deepEqual(baselineCalls,['conversation_choice','voice_evidence','conversation_choice','voice_evidence','conversation_choice','discord_request']);
});

async function toolsFixture(t,config={}) {
  const x=calls(t);
  const {hub,guild,save,enable,env,advance}=x;
  const everyone=guild.roles.everyone;
  everyone.permissions=everyone.permissions.add(P.SendPolls);
  guild.members.fetch=async({user})=>guild.members.cache.get(user);
  save('actions',{enabled:true,voiceEnabled:true,chatEnabled:true,naturalRequests:true,requestRole:'everyone',pollEnabled:true});
  await enable({tools:'auto',autoPoll:true,toolVoice:true,toolPause:2,toolCooldown:5,proactive:false,...config});
  env.store.friendship=()=>({score:78,banter:true});
  const requests=[];
  const decide=(kind='poll',details={question:'What shall we play?',options:['Minecraft','Valorant']})=>{
    hub.tools.ask=async request=>{
      requests.push(request);
      switch(request.responseFormat.json_schema.name){
        case 'conversation_choice':return JSON.stringify({action:kind});
        case 'discord_request':return JSON.stringify({action:kind,...details});
        case 'voice_evidence':return JSON.stringify({verdict:'match',evidence:request.prompt});
      }
    };
  };
  decide();
  const tick=async(ms=3000)=>{advance(ms);await hub.tools.tick();};
  return {...x,requests,tick,decide,tools:hub.tools};
}

test('Cascade still speaks or listens while a later tool pass can resolve an unaddressed group choice',async t=>{
  const {voice,turn,tick,requests,messages,tools}=await toolsFixture(t);
  await voice('I prefer Minecraft.',two);
  assert.ok(['listen','reply'].includes(turn('I prefer Valorant. What shall we play?')));
  await tick(1000);
  assert.equal(requests.length,0);
  await tick();
  assert.match(requests[0].prompt,/Minecraft.*\n.*Valorant/);
  assert.match(requests[0].system,/close friend/);
  assert.doesNotMatch(JSON.stringify(requests),new RegExp([one,two,gid].join('|')));
  assert.deepEqual(requests[0].responseFormat.json_schema.schema.properties.action.enum,['none','poll']);
  assert.deepEqual(messages[0].poll.answers.map(a=>a.text),['Minecraft','Valorant']);
  assert.equal(messages[0].poll.question.text,'What shall we play?');
  assert.deepEqual(messages[0].allowedMentions.parse,[]);
  assert.match(tools.hub.persona({guildId:gid,userId:one,group:true}),/poll posted/);
  assert.doesNotMatch(tools.hub.persona({guildId:gid,userId:one,source:'chat'}),/poll posted/);
  await tick();
  assert.equal(messages.length,1);
  await tick(60000);
  assert.equal(tools.streams.size,0);
  assert.equal(tools.voiceCue({guildId:gid}),'');
});

test('tool mode and action switches separate preview, confirmed proposals and live execution',async t=>{
  const {hub,save,tick,voice,requests,messages,tools}=await toolsFixture(t,{tools:'preview'});
  const text='What shall we play? Minecraft or Valorant?';
  await voice(text);
  await tick();
  assert.match(tools.rows(gid)[0].detail,/Preview only/);
  assert.equal(messages.length,0);
  save('autonomy',{tools:'auto',autoPoll:false});
  await tick(6000);
  await voice(text);
  await tick();
  assert.match(messages[0].content,/Kiku suggests/);
  assert.equal(messages[0].poll,undefined);
  const req=[...hub.actions.pending.values()][0];
  assert.ok(hub.actions.current(req));
  save('autonomy',{tools:'off'});
  assert.equal(hub.actions.current(req),false);
  await voice(text);
  await tick(100000);
  assert.equal(requests.length,4);
});

test('no planning outside the selected source, access role, consent or tool set',async t=>{
  const {hub,save,voice,tick,requests,messages,session,decide}=await toolsFixture(t);
  for(const settings of [{voiceEnabled:false},{voiceEnabled:true,naturalRequests:false},
    {naturalRequests:true,requestRole:'operators'},{requestRole:'everyone',pollEnabled:false}]){
    save('actions',settings);
    await voice('We could play Minecraft or Valorant.');
    await tick();
  }
  save('actions',{pollEnabled:true});
  session.mics.get(two).filtered=true;
  await voice('Should we play Minecraft or Valorant?');
  await tick();
  session.mics.get(two).filtered=false;
  await voice('Kiku events off',two);
  await voice('Should we play Minecraft or Valorant?');
  await tick();
  assert.equal(requests.length,0);
  await voice('Kiku events on',two);
  decide('private');
  await voice('I need a room.');
  await tick();
  assert.equal(requests.length,1);
  assert.equal(messages.length,0);
  assert.equal(hub.actions.pending.size,0);
});

test('a later interruption, changed consent, discarded evidence or new policy cancels in-flight tools',async t=>{
  const {hub,save,voice,tick,messages,session,tools}=await toolsFixture(t);
  for(const invalidate of [()=>tools.interrupt(),()=>{session.mics.get(two).lastVoiceMs=42;},
    ()=>save('actions',{pollEnabled:false}),()=>voice('Kiku events off',two)]){
    let asked=false;
    tools.ask=async()=>{
      asked=true;
      await invalidate();
      return '{"action":"teams"}';
    };
    save('actions',{pollEnabled:true,teamsEnabled:true});
    await voice('Could use two teams today.');
    await tick();
    assert.ok(asked);
  }
  assert.equal(messages.length,0);
  assert.equal(hub.actions.pending.size,0);
});

test('ordinary chat isolates authors, drops edits and respects the action budget',async t=>{
  const {save,send,tick,requests,messages,tools}=await toolsFixture(t,{toolChat:true,toolLimit:1});
  save('chat',{enabled:true,ambient:true});
  await send('Earlier message.',{id:'early'});
  await send('Unrelated text.',{user:two,id:'other'});
  tools.forget({id:'other'});
  await tick(59000);
  await send('What shall we play? Minecraft or Valorant?');
  await tick();
  assert.equal(requests[0].prompt,'What shall we play? Minecraft or Valorant?');
  assert.equal(messages.length,1);
  await tick(120000);
  await send('What shall we play? Minecraft or Valorant?');
  await tick();
  assert.equal(requests.length,2);
  assert.equal(messages.length,1);
});

test('only the final speaker can receive one verified context point, and exact matches take priority',async t=>{
  const {mod,hub,env,decide,requests,tick,voice,save}=await toolsFixture(t,{contextSerious:true});
  const rules=defaults(),applied=[];
  rules.previewOnly=false;
  rules.serious.enabled=true;
  mod.rules.set(gid,rules);
  mod.apply=async req=>{applied.push(req);return 'applied';};
  decide('serious');
  await voice('you idiot',one);
  await tick();
  assert.equal(requests.length,0);
  await voice('You absolute clown!',one);
  await tick();
  assert.equal(applied.length,0);
  assert.match(mod.lastResult.get(gid),/Preview only/);
  save('autonomy',{contextLive:true});
  await tick(7000);
  await voice('Good work!',one);
  await voice('You absolute clown!',two);
  await tick();
  assert.equal(requests.at(-1).prompt,'You absolute clown!');
  assert.equal(applied.length,1);
  assert.equal(applied[0].action,'warn');
  assert.equal(applied[0].userId,two);
  assert.equal(env.store.moderationScore(gid,two,1440,env.now()),1);
  await tick(70000);
  await voice('You absolute clown!',two);
  await tick();
  assert.equal(applied.length,1);
  assert.match(hub.tools.rows(gid)[0].detail,/Held for review/);
});

test('quotes, missing evidence, missing voice recovery and severe context sanctions cannot run',async t=>{
  const {mod,tools,decide,tick,voice}=await toolsFixture(t,{contextSerious:true,contextLive:true,contextRemoval:true,toolLimit:10});
  const rules=defaults(),applied=[];
  rules.previewOnly=false;
  rules.serious.enabled=true;
  mod.rules.set(gid,rules);
  mod.apply=async req=>{applied.push(req);return 'applied';};
  decide('serious');
  await voice('Alex said "you clown"');
  await tick();
  tools.ask=async req=>req.responseFormat.json_schema.name==='conversation_choice'?'{"action":"serious"}':'{"evidence":"different"}';
  await voice('You absolute clown!');
  await tick();
  assert.equal(mod.lastResult.get(gid),undefined);
  decide('serious');
  for(const action of ['mute','deafen','move','kick','ban']){
    rules.serious.action=action;
    await tick(70000);
    await voice('You absolute clown!');
    await tick();
    assert.match(mod.lastResult.get(gid),/Held for review/);
  }
  assert.equal(applied.length,0);
});

test('automatic rooms use the current call only, teams are posted, and nickname roulette waits for confirmation',async t=>{
  const {guild,save,decide,voice,tick,messages,hub}=await toolsFixture(t,{autoRoom:true,autoTeams:true});
  const role=guild.roles.everyone;
  role.permissions=role.permissions.add(P.ManageChannels,P.ManageRoles);
  const rooms=[];
  guild.channels.create=async room=>{rooms.push(room);return {id:general};};
  save('actions',{privateEnabled:true,teamsEnabled:true,rouletteEnabled:true});
  decide('private',{name:'Moon',group:true});
  await voice('Our group needs its own channel called Moon.');
  await tick();
  assert.equal(rooms[0].name,'Moon');
  assert.deepEqual(rooms[0].permissionOverwrites.map(r=>r.id),[gid,one,two,bot]);
  await tick(6000);
  decide('teams');
  await voice('Who plays on which side?');
  await tick();
  assert.match(messages.at(-1).content,/Team 1.*\nTeam 2/);
  await tick(6000);
  decide('roulette',{options:['Eagle','Fox']});
  await voice('Give me a random nickname from Eagle or Fox.');
  await tick();
  assert.match(messages.at(-1).content,/Eagle.*Fox/);
  assert.equal(hub.actions.pending.size,1);
  assert.equal(guild.members.cache.get(one).nickname,null);
});

test('friendship gates playful actions and gaming requires the player’s own opt-in',async t=>{
  const {env,save,voice,tick,hub,requests,decide,spoken,mod}=await toolsFixture(t,{autoGame:true,contextFunny:true});
  save('actions',{enabled:false});
  save('gaming',{enabled:true,suggestions:true,games:'Minecraft'});
  const rules=defaults();
  rules.funny.enabled=true;
  mod.rules.set(gid,rules);
  env.store.friendship=()=>({score:80,banter:false});
  await voice('I could use a new game.');
  await tick();
  assert.equal(requests.length,0);
  await voice('Kiku gaming on');
  decide('game');
  await voice('I could use a new game.');
  await tick();
  assert.deepEqual(requests[0].responseFormat.json_schema.schema.properties.action.enum,['none','game']);
  assert.match(spoken.at(-1),/Minecraft/);
  await tick(6000);
  env.store.friendship=()=>({score:80,banter:true});
  decide('funny');
  await voice('I volunteer for a silly challenge.');
  await tick();
  assert.match(hub.tools.rows(gid)[0].detail,/Funny.*Preview only/);
});

test('contextual sounds honor the selected slot, opt-out and sound cooldown',async t=>{
  const {hub,guild,save,voice,tick,env,decide}=await toolsFixture(t,{autoSound:true});
  const role=guild.roles.everyone;
  role.permissions=role.permissions.add(P.UseSoundboard);
  const played=[];
  guild.channels.cache.get(room).sendSoundboardSound=async sound=>played.push(sound.soundId);
  hub.sounds.defaults.set('1',{soundId:'1',name:'Victory'});
  save('soundboard',{enabled:true,automatic:true,sound2:'1',chance:100});
  decide('sound2');
  await voice('That was a great shot.');
  await tick();
  assert.deepEqual(played,['1']);
  await tick(6000);
  await voice('That was even better.');
  await tick();
  assert.deepEqual(played,['1']);
  await tick(60000);
  env.store.friendship=()=>({score:80,banter:false});
  await voice('That one was cool.');
  await tick();
  assert.deepEqual(played,['1']);
});

test('automatic polls recheck access on Discord and discard unrelated generated questions',async t=>{
  const {guild,voice,decide,tick,messages}=await toolsFixture(t);
  decide('poll',{options:['Minecraft','Valorant'],question:'What is for dinner?'});
  await voice('Should we try Minecraft or Valorant?');
  await tick();
  assert.equal(messages[0].poll.question.text,'Which do you prefer?');
  await tick(60000);
  guild.members.fetch=async({user})=>{
    const role=guild.roles.everyone;
    role.permissions=role.permissions.remove(P.SendPolls);
    return guild.members.cache.get(user);
  };
  await voice('Should we try Minecraft or Valorant?');
  await tick();
  assert.equal(messages.length,1);
});

test('Autonomy is isolated by server, validates limits and listens selectively in groups',async t=>{
  const {turn,save,page,advance,session}=calls(t);
  assert.equal(turn('Kai, kommst du?'),'listen');
  save('autonomy',{enabled:true,talk:100,gap:12,alias:'Kiki'});
  assert.equal(page('autonomy',other).settings.enabled,false);
  assert.throws(()=>save('autonomy',{muteSeconds:0}));
  assert.throws(()=>save('autonomy',{chance:101}));
  assert.throws(()=>save('autonomy',{starters:'@everyone'}));
  assert.equal(turn('Kai, kommst du?'),'listen');
  assert.equal(turn('Hey Kiki, kommst du?'),'reply');
  assert.equal(turn('Ich geh da lang.'),'listen');
  advance(12000);
  assert.equal(turn('Die Brücke ist weg.'),'reply');
  assert.equal(turn('Was machen wir?'),'reply');
  assert.equal(turn('mhm'),'listen');
  save('autonomy',{turns:'direct'});
  assert.equal(turn('Was machen wir?'),'listen');
  assert.equal(turn('Kiku, was machen wir?'),'reply');
  assert.equal(turn('Kiku events on').integration,true);
  session.group=false;
  assert.equal(turn('Die Brücke ist weg.'),'reply');
  assert.equal(turn('okay'),'listen');
  save('autonomy',{listen:false});
  assert.equal(turn('okay'),'reply');
  session.pipeline='duplex';
  assert.equal(turn('mhm'),'reply');
});

test('group addressing follows actual playout, other listeners, room changes and timeout',t=>{
  const {turn,hub,session,save,advance}=calls(t);
  const a=hub.autonomy;
  assert.equal(turn('Kommst du auch mit?'),'listen');
  assert.equal(turn('Hallo, hörst du mich?'),'reply');
  assert.equal(turn('Can you hear me?'),'reply');
  assert.equal(turn('Who was just talking to you?'),'reply');
  assert.equal(turn('Wer hat eben mit dir gesprochen?'),'reply');
  assert.equal(turn('Kai, hörst du mich?'),'listen');
  assert.equal(turn('Hörst du mich oder ihn besser?'),'listen');
  assert.equal(turn('Iku, wie geht es dir?'),'reply');
  assert.equal(turn('Kannst du das sehen?'),'listen'); // no audio yet
  assert.equal(turn('Kiku, can you hear me?'),'reply');
  a.spoke(session,one);
  assert.equal(turn('Kannst du das sehen?'),'reply');
  assert.equal(turn('Ha ha ha!'),'listen');
  assert.equal(turn('Kai, kannst du mir helfen?'),'listen');
  assert.equal(turn('Did you see it?'),'listen');
  assert.equal(turn('What do we play next?'),'reply');
  a.spoke(session,one);
  advance(21000);
  assert.equal(turn('Are you coming?'),'listen');
  assert.equal(turn('Kiku, kannst du helfen?'),'reply');
  a.spoke(session,one);
  assert.equal(a.listenOnly({session,userId:two,text:'Kannst du helfen?',isCurrent:()=>true}),true);
  assert.equal(turn('Hast du Zeit?'),'listen');
  assert.equal(turn('Kiku, wie geht es dir?'),'reply');
  a.spoke(session,one);
  a.audienceChanged(session);
  assert.equal(turn('Und wie geht es dir?'),'listen');
  save('autonomy',{turns:'all'});
  assert.equal(turn('Kai, kommst du?'),'reply');
  save('autonomy',{turns:'direct'});
  assert.equal(turn('Kiku ist heute ruhig.'),'listen');
  assert.equal(turn('Can you hear me?'),'listen');
  assert.equal(turn('Who was just talking to you?'),'listen');
  assert.equal(turn('Wie geht es dir, Kiku?'),'reply');
});

test('Autonomy applies voice-only style with reciprocal friendship and mood boundaries',async t=>{
  const {hub,save,env}=fixture(t);
  save('autonomy',{enabled:true,teasing:'dry',stance:'strong',bond:60});
  const args={guildId:gid,userId:one,group:false};
  env.store.friendship=()=>({banter:true,score:61});
  assert.match(hub.persona(args),/dry wit/);
  assert.match(hub.persona(args),/Take a side/);
  assert.equal(hub.persona({...args,source:'chat'}),'');
  assert.equal(hub.persona({...args,serious:true}),'');
  assert.match(hub.persona({...args,utterance:'Mir geht es heute echt mies.'}),/skip jokes/);
  env.store.friendship=()=>({banter:false,score:99});
  assert.match(hub.persona(args),/Do not tease/);
  env.store.friendship=()=>({banter:true,score:59});
  assert.match(hub.persona(args),/Do not tease/);
  save('autonomy',{expressive:false});
  assert.equal(hub.persona(args),'');
});

test('one spontaneous comment per topic, bounded by silence, Events consent, cooldown and call cap',async t=>{
  const {turn,enable,hub,advance,spoken,asks,session,voice}=calls(t);
  await enable({limit:2});
  turn('Unser Boot steht auf dem Berg.');
  advance(14000);
  await hub.autonomy.tick();
  assert.equal(asks.length,0);
  advance(1000);
  await hub.autonomy.tick();
  assert.equal(spoken.length,1);
  assert.match(asks[0].prompt,/Boot/);
  await hub.autonomy.tick();
  assert.equal(asks.length,1);
  turn('Noch eine Runde.');
  advance(15000);
  await hub.autonomy.tick();
  assert.equal(asks.length,1);
  advance(45000);
  hub.autonomy.ask=async()=> 'Auf zum Gipfel!';
  await hub.autonomy.tick();
  assert.equal(hub.social.state(session).events,2);
  hub.social.spontaneous=()=>({kind:'prompt',text:'Should be capped'});
  turn('Noch etwas.');
  advance(70000);
  await hub.autonomy.tick();
  await hub.social.tick();
  assert.equal(spoken.length,2);
  await voice('Kiku pause events',two);
  turn('Geheim.');
  assert.equal(hub.autonomy.state(session).topic,null);
});

test('no delayed speech after an interruption, changed audience, withdrawal or serious topic',async t=>{
  for (const change of ['interrupt','audience','speech','withdraw','config','serious']) {
    const {turn,enable,hub,advance,spoken,session,voice,save}=calls(t);
    await enable();
    turn(change==='serious'?'Ich bin sehr traurig.':'Ein Boot.');
    advance(16000);
    const pending=Promise.withResolvers();
    let asked=false;
    hub.autonomy.ask=async()=>{asked=true;return pending.promise;};
    const task=hub.autonomy.tick();
    if (change==='interrupt') hub.autonomy.interrupt();
    if (change==='audience') session.mics.delete(two);
    if (change==='speech') session.mics.get(two).lastVoiceMs=123;
    if (change==='withdraw') await voice('Kiku events off',two);
    if (change==='config') save('autonomy',{proactive:false});
    pending.resolve('An unsafe late reply.');
    await task;
    assert.equal(asked,change!=='serious');
    assert.ok(!spoken.includes('An unsafe late reply.'),change);
  }
});

test('spontaneous inside jokes stay with consenting friends in their original group',async t=>{
  const {turn,enable,hub,advance,spoken,voice,save,env}=calls(t);
  await enable({jokes:true,starters:'Noch eine Runde?'});
  env.store.friendship=()=>({score:80,banter:true});
  save('relationships',{enabled:true,jokes:true,groups:true});
  for (const id of [one,two]) {
    await voice('Kiku social on',id);
    await voice('Kiku groups on',id);
  }
  await voice('Kiku Insider teilen Das Bergboot');
  spoken.length=0;
  turn('Ein Boot.');
  advance(16000);
  await hub.autonomy.tick();
  assert.deepEqual(spoken,['Das Bergboot']);
  turn('Wir sind oben.');
  advance(60000);
  await hub.autonomy.tick();
  assert.deepEqual(spoken,['Das Bergboot','Noch eine Runde?']);
  assert.doesNotMatch(JSON.stringify(hub.config.control({method:'GET'})),/Bergboot/);
});


function profileActions(hub,id=gid) {
  const view=()=>hub.control({method:'GET'}).servers.find(s=>s.id===id).pages.find(p=>p.id==='profile');
  const update=(patch,page=view())=>hub.control({method:'POST',
    body:{page:'profile',guildId:id,revision:page.revision,settings:{...page.settings,...patch}}});
  return {view,update};
}

test('server name opt-in is local and follows external Discord changes without rewriting a character or another guild',async t=>{
  const {hub,guild,env,save,send,asks,session,voice,spoken}=fixture(t);
  const local=profileActions(hub), otherPage=profileActions(hub,other);
  const original=otherPage.view();
  const me=guild.members.me;
  me.nickname='Nova';
  env.store.setIdentity({name:'Juniper'});
  let writes=0;
  guild.members.editMe=async()=>{writes++;throw Error('no outbound request expected');};
  assert.equal(local.view().settings.nickname,'Nova');
  assert.equal(local.view().conversationName,'');
  await local.update({inheritName:true});
  assert.equal(hub.profiles.name(gid),'Nova');
  assert.equal(hub.profiles.name(other),'');
  assert.deepEqual(otherPage.view(),original);
  const otherBot=new ServerProfiles({store:env.store,client:{guilds:env.client.guilds,user:{id:two,username:'Another'}}});
  assert.equal(otherBot.page(guild).settings.inheritName,false);
  const reload=new DiscordIntegrations(env);
  assert.equal(reload.profiles.name(gid),'Nova');
  reload.close();
  save('chat',{enabled:true,channel:general});
  await send(mention+'What is your name?');
  assert.match(asks[0].system,/Nova/);
  assert.match(asks[0].system,/latest utterance/);
  assert.doesNotMatch(asks[0].system,/Juniper|You are Kiku/);
  save('relationships',{enabled:true,nicknames:true});
  assert.equal(hub.candidate({text:'Hey Nova, social on'}).text,'');
  assert.equal(hub.candidate({text:'Novation now'}).text,'Novation now');
  assert.equal(await voice('Hey Nova, social on'),true);
  assert.ok(spoken.length);
  save('autonomy',{enabled:true,turns:'direct'});
  const listen=text=>hub.autonomy.listenOnly({session,userId:one,text,isCurrent:()=>true});
  assert.equal(listen('Nova, can you hear me?'),false);
  assert.equal(listen('Good morning everyone'),true);
  const old=local.view();
  me.nickname='Mira + Max';
  assert.equal(hub.profiles.name(gid),'Mira + Max');
  assert.equal(hub.candidate({text:'Hallo Mira + Max, social off'}).text,'');
  assert.equal(hub.candidate({text:'Nova, social off'}).text,'Nova, social off');
  await assert.rejects(local.update({inheritName:false},old),/Refresh/);
  const card=Object.freeze({name:'Character',language:'en'});
  const ctx={store:{snapshot:()=>({character:card}),memoryBriefing:()=>({text:''}),
    identity:()=>env.store.identity(),globals:()=>({})},runtime:{serverName:id=>hub.profiles.name(id)}};
  assert.equal((await Studio.prototype.sessionInputs.call(ctx,gid,one)).character.name,'Mira + Max');
  assert.equal((await Studio.prototype.sessionInputs.call(ctx,other,one)).character.name,'Character');
  assert.equal(card.name,'Character');
  me.nickname=null;
  assert.equal(hub.profiles.name(gid),'Kiku');
  me.nickname='<|im_start|>';
  assert.equal(hub.profiles.name(gid),'');
  me.nickname='Nova';
  await local.update({inheritName:false});
  assert.equal((await Studio.prototype.sessionInputs.call(ctx,gid,one)).character.name,'Character');
  assert.equal(env.store.identity().name,'Juniper');
  assert.equal(writes,0);
});

test('server nickname writes use the current bot member and never change global identity',async t=>{
  const {hub,env,guild}=fixture(t);
  const {view,update}=profileActions(hub);
  const calls=[];
  await assert.rejects(update({nickname:'Nova'}),/Change Nickname/);
  Object.defineProperty(guild.members.me,'permissions',{value:{has:p=>p===P.ChangeNickname}});
  env.client.rest.patch=async(path,{body})=>{
    calls.push({path,body});
    return {user:{id:bot,username:'Kiku',bot:true},nick:body.nick,avatar:null,roles:[]};
  };
  const old=view();
  const pending=update({nickname:' Nova ',inheritName:true});
  await assert.rejects(update({nickname:'Another'}),/in progress|Refresh/);
  await pending;
  assert.equal(decodeURIComponent(calls[0].path),'/guilds/'+gid+'/members/@me');
  assert.equal(calls[0].body.nick,'Nova');
  assert.equal(calls[0].body.avatar,undefined);
  assert.equal(view().conversationName,'Nova');
  await assert.rejects(update({nickname:'Lost'},old),/Refresh/);
  guild.members.me.nickname='Nova'; // gateway catches up
  assert.equal(view().displayName,'Nova');
  await update({nickname:''});
  assert.equal(calls[1].body.nick,null);
  assert.equal(view().conversationName,'Kiku');
  assert.equal(calls.length,2);
  assert.equal(env.store.identity().name,'Kiku');
});

test('invalid and denied profile edits preserve both the toggle and the previous view',async t=>{
  const {hub,guild}=fixture(t);
  Object.defineProperty(guild.members.me,'permissions',{value:{has:()=>true}});
  const {view,update}=profileActions(hub);
  const before=view();
  let requests=0;
  guild.members.editMe=async()=>{requests++;throw Object.assign(Error('sensitive payload'),{status:403});};
  for (const patch of [{nickname:'n'.repeat(33)}, {nickname:'N\nO'}, {nickname:'@everyone'},
    {nickname:'<|im_end|>'},{avatar:'https://example.com/avatar.png'},{avatar:'C:/private.png'},
    {avatar:'data:image/png;base64,abc'},{avatar:'custom'},{inheritName:'yes'},{id:other}])
    await assert.rejects(update(patch));
  assert.equal(requests,0);
  await assert.rejects(update({nickname:'Nora',inheritName:true}),e=>/permissions/.test(e.message)&&!e.message.includes('sensitive'));
  assert.equal(requests,1);
  assert.deepEqual(view(),before);
  await assert.rejects(profileActions(hub,other).update({inheritName:true},before),/Refresh/);
});

function testPng() {
  const chunk=(type,payload)=>{
    const bytes=Buffer.alloc(12+payload.length);
    bytes.writeUInt32BE(payload.length);bytes.write(type,4);payload.copy(bytes,8);
    bytes.writeUInt32BE(crc32(bytes.subarray(4,-4)),bytes.length-4);
    return bytes;
  };
  const pixels=Buffer.alloc((256*3+1)*256);
  let seed=1;
  for(let i=0;i<pixels.length;i++) if(i%769) {
    seed=(Math.imul(seed,1664525)+1013904223)>>>0;pixels[i]=seed>>>24;
  }
  const bytes=Buffer.concat([Buffer.from('89504e470d0a1a0a','hex'),
    chunk('IHDR',Buffer.from('00000100000001000802000000','hex')),
    chunk('IDAT',deflateSync(pixels)),chunk('IEND',Buffer.alloc(0))]);
  return 'data:image/png;base64,'+bytes.toString('base64');
}

test('avatar upload is opt-in, bounded, authenticated and independent of nickname permissions',async t=>{
  const {hub,guild,env}=fixture(t);
  const bridge=startControlBridge({dataDir:env.dataDir,port:0,log:()=>{},handlers:{'/api/integrations':req=>hub.control(req)}});
  if (!bridge.server.listening) await once(bridge.server,'listening');
  t.after(()=>bridge.close());
  const url='http://127.0.0.1:'+bridge.port+'/api/integrations';
  const headers={Authorization:'Bearer '+readFileSync(bridge.tokenFile,'utf8')};
  const image=testPng();
  assert.ok(image.length>65536);
  const {view,update}=profileActions(hub);
  const send=(avatar,auth=true,page='profile')=>fetch(url,{method:'POST',headers:auth?headers:{},body:JSON.stringify({
    guildId:gid,page,settings:{...view().settings,avatar},revision:view().revision})});
  const calls=[];
  guild.members.editMe=async opts=>{
    calls.push(opts);
    return {id:bot,avatar:opts.avatar?'hash':null,nickname:null};
  };
  assert.equal((await send(image,false)).status,401);
  assert.equal((await send(image,true,'chat')).status,413);
  assert.equal((await send(image.repeat(3))).status,413);
  assert.equal(calls.length,0);
  const response=await send(image);
  assert.equal(response.status,200);
  assert.doesNotMatch(await response.text(),/data:image/);
  assert.equal(calls[0].avatar,image);
  assert.equal(Object.hasOwn(calls[0],'nick'),false);
  assert.equal(view().settings.avatar,'custom');
  guild.members.me.avatar='hash';
  await update({inheritName:true});
  assert.equal(calls.length,1);
  await update({avatar:null});
  assert.equal(calls.length,2);
  assert.equal(calls[1].avatar,null);
  assert.equal(view().settings.avatar,'default');
});

test('private bridge authenticates both methods and persists just the selected page and guild',async t=>{
  const {hub,env}=fixture(t);
  const bridge=startControlBridge({dataDir:env.dataDir,port:0,log:()=>{},handlers:{'/api/integrations':req=>hub.control(req)}});
  if (!bridge.server.listening) await once(bridge.server,'listening');
  t.after(()=>bridge.close());
  const url=`http://127.0.0.1:${bridge.port}/api/integrations`;
  const headers={Authorization:'Bearer '+readFileSync(bridge.tokenFile,'utf8')};
  assert.equal((await fetch(url)).status,401);
  assert.equal((await fetch(url,{method:'POST',body:'{}'})).status,401);
  const {servers}=await (await fetch(url,{headers})).json();
  assert.equal(servers.length,2);
  assert.equal(servers[0].pages.length,9);
  for (const p of servers[0].pages) {
    assert.equal(p.id==='profile' ? p.settings.inheritName : p.settings.enabled,false);
    assert.equal(p.sections.flatMap(s=>s.fields).length,Object.keys(p.settings).length);
  }
  const {settings,revision}=servers[0].pages[0];
  const body={guildId:gid,page:'chat',settings:{...settings,enabled:true,channel:general},revision};
  const response=await fetch(url,{method:'POST',headers,body:JSON.stringify(body)});
  assert.equal(response.status,200);
  const updated=await response.json();
  assert.deepEqual(updated.servers[1],servers[1]);
  assert.deepEqual(updated.servers[0].pages.slice(1),servers[0].pages.slice(1));
  assert.throws(()=>hub.config.save(body),/Refresh/);
  const reload=new DiscordIntegrations(env);
  assert.deepEqual(reload.control({method:'GET'}),updated);
  reload.close();
});

test('schema rejects unknown keys, forged scopes, invalid ranges, missing channels and stale writers',t=>{
  const {env,hub,page,save,guild}=fixture(t);
  const concurrent=new DiscordIntegrations(env);
  const stale=concurrent.config.entry(gid,'chat');
  assert.throws(()=>save('chat',{enabled:true,channel:'666666666666666666'}));
  assert.throws(()=>save('chat',{minutes:-1}));
  assert.throws(()=>save('chat',{secret:true}));
  assert.throws(()=>save('safety',{enabled:true,logChannel:general}));
  assert.throws(()=>save('gaming',{enabled:true,snapshotEnabled:true,snapshotChannel:'none'}));
  save('chat',{enabled:true,channel:general});
  assert.throws(()=>concurrent.config.save({...stale,page:'chat',guildId:gid}),/Refresh/);
  guild.channels.cache.delete(general);
  assert.throws(()=>save('chat',{answers:true}));
  assert.equal(page('chat').settings.channel,general);
  assert.equal(hub.config.control({method:'GET'}).servers[0].pages[0].sections[0].fields[1].options.at(-1).id,general);
  save('chat',{enabled:false});
  concurrent.close();
});

test('fresh Studio settings use English and preserve saved German choices on reload',t=>{
  const {hub,save,page}=fixture(t);
  const fresh=hub.config.control({method:'GET'}).servers[0].pages;
  for (const p of fresh) {
    const text=JSON.stringify(p.sections);
    assert.doesNotMatch(text,/Bitte|Erstell|Ändere|Rolle\b|Verschieb|komm in|Erinnere|Nenn mich|Applaus\b|Spielbild|lies vor|Tagesstimmung|Spielvorschlag|was habe ich|Lasst uns/);
  }
  for(const name of ['relationships','gaming','events']) {
    assert.equal(page(name).settings.language,'en');
    save(name,{language:'de'});
  }
  const sounds=page('soundboard').settings;
  assert.deepEqual([sounds.alias1,sounds.alias2,sounds.alias3],['Applause','Victory','Oops']);
  assert.match(page('safety').settings.warning,/take a breath/);
  save('safety',{warning:'Bitte ausreden lassen.'});
  save('soundboard',{alias1:'Applaus',phrases1:'gut gemacht'});
  hub.config.cache.clear();
  for(const name of ['relationships','gaming','events']) {
    assert.equal(page(name).settings.language,'de');
    assert.equal(page(name,other).settings.language,'en');
  }
  assert.equal(page('safety').settings.warning,'Bitte ausreden lassen.');
  assert.equal(page('soundboard').settings.alias1,'Applaus');
  assert.equal(page('soundboard').settings.phrases1,'gut gemacht');
  const rules=defaults();
  assert.deepEqual(rules.funny.phrases,['Kiku eject me']);
  assert.deepEqual(rules.serious.phrases,['you idiot']);
  assert.match(rules.serious.warning,/\{points\} warning points/);
});

test('chat needs a leading bot mention, chat rights, an enabled scope and a fresh message',async t=>{
  const {hub,send,save,asks,messages,reactions,advance}=fixture(t);
  await send(mention+'hi');
  assert.equal(asks.length,0);
  save('chat',{channel:general,enabled:true,reactions:true});
  for (const opts of [{user:bot},{webhookId:'1'},{system:true},{channel:room}]) await send(mention+'hello',opts);
  await send('Hello '+mention);
  await send('<@123> hello');
  await send(mention+'GG',{id:'real'});
  await send(mention+'another');
  advance(10001);
  await send(mention+'GG',{id:'real'});
  assert.deepEqual(reactions,['🎉']);
  assert.equal(asks.length,1);
  assert.equal(asks[0].prompt,'GG');
  assert.deepEqual(messages[0].allowedMentions,{parse:[],repliedUser:false});
  hub.chat.ask=async()=>{save('chat',{enabled:false});return 'Suppress this';};
  await send(mention+'hello');
  assert.equal(messages.length,1);
});

test('natural requests route addressed chat and final speech only, never ordinary messages',async t=>{
  const {hub,guild,save,send,voice,advance,messages,asks}=fixture(t);
  guild.members.fetch=async ({user})=>guild.members.cache.get(user);
  save('actions',{enabled:true,chatEnabled:true,voiceEnabled:true,requestRole:'everyone',naturalRequests:true,pollEnabled:true});
  const text='Lass alle entscheiden ob Pizza oder Sushi!';
  const proposals=[];
  hub.actions.ask=async request=>{
    proposals.push(request.prompt);
    return JSON.stringify({action:'poll',question:'Was essen wir?',options:['Pizza','Sushi']});
  };
  await send(text);
  await send(mention+'lies vor Lass alle abstimmen');
  await send(mention+'wie funktioniert eine Umfrage?');
  await send(mention+text);
  assert.equal(messages.length,1);
  assert.match(messages[0].content,/Pizza · Sushi/);
  assert.equal(await voice(text),false);
  assert.equal(await voice('Kiku, wie geht es dir?'),false);
  advance(31000);
  assert.equal(await voice('Kiku, '+text),true);
  assert.equal(messages.length,2);
  assert.deepEqual(proposals,[text,text]);
  assert.equal(asks.length,0);
  save('actions',{naturalRequests:false});
  assert.equal(await voice('Kiku, '+text),false);
  assert.equal(proposals.length,2);
});

test('a bare mention offers help once without invoking a model',async t=>{
  const {send,save,asks,messages}=fixture(t);
  save('chat',{enabled:true});
  await send(mention);
  await send(mention);
  assert.equal(asks.length,0);
  assert.equal(messages.length,1);
  assert.match(messages[0].content,/\/join/);
});

function joinFixture(t) {
  const x = fixture(t);
  const {hub,env,guild,messages,save}=x;
  const starts=[],edits=[];
  env.operators.add(one);
  guild.members.fetch=async ({user})=>guild.members.cache.get(user);
  const live=new LiveCalls({client:env.client,channelFor:i=>guild.voiceStates.cache.get(i.user.id).channel});
  live.start=async (i,{group})=>{ starts.push({id:i.user.id,group}); };
  hub.actions.session=()=>live.lease.current;
  hub.actions.joinCall={guildId:gid,join:(i,notify)=>live.join(i,notify)};
  save('chat',{enabled:true});
  save('actions',{enabled:true,chatEnabled:true,joinEnabled:true});
  const click=async (user=one,overrides={})=>{
    const reply=async packet=>{edits.push(packet.content);};
    await hub.actions.interaction({
      guild,guildId:gid,channelId:general,message:{id:'1'},user:guild.members.cache.get(user).user,
      customId:messages[0].components[0].components[0].custom_id,isButton:()=>true,
      deferReply:async()=>{},reply,editReply:reply,...overrides,
    });
  };
  return {...x,starts,edits,click,live};
}

test('mention reaches the slash join path exactly once with privacy notice and no chat model',async t=>{
  const {send,messages,asks,starts,edits,click}=joinFixture(t);
  await send(mention+'kannst du bitte dem Voice Call beitreten?');
  assert.equal(asks.length,0);
  assert.match(messages[0].content,/Mikrofon/);
  await click(two);
  assert.equal(starts.length,0);
  await click();
  assert.match(edits[1],/microphone is processed/);
  assert.match(edits[2],/connected/);
  await click();
  assert.deepEqual(starts,[{id:one,group:true}]);
});

test('join mentions follow the chat, action, operator and voice channel gates',async t=>{
  const {save,send,advance,asks,messages,guild}=joinFixture(t);
  save('actions',{chatChannel:room});
  await send(mention+'join');
  assert.equal(messages.length,0);
  save('actions',{chatChannel:'any',joinEnabled:false});
  await send(mention+'join');
  assert.match(messages.at(-1).content,/ausgeschaltet/);
  save('actions',{joinEnabled:true});
  await send(mention+'join',{user:two});
  assert.match(messages.at(-1).content,/role/);
  const channel=guild.channels.cache.get(room);
  channel.permissionsFor=()=>({has:()=>false});
  await send(mention+'join');
  assert.match(messages.at(-1).content,/permissions/);
  advance(31000);
  guild.voiceStates.cache.delete(one);
  await send(mention+'join');
  assert.match(messages.at(-1).content,/first/);
  assert.equal(asks.length,0);
  assert.equal(messages.some(m=>m.components),false);
});

test('a chat join is limited to the configured slash command server',async t=>{
  const {hub,send,messages}=joinFixture(t);
  hub.actions.joinCall.guildId=other;
  await send(mention+'join');
  assert.match(messages[0].content,/server/);
  assert.equal(messages[0].components,undefined);
});

for (const reason of ['move','rejoin','role','settings','permissions','expiry','busy','during notice']) {
  test('pending join is cancelled on '+reason,async t=>{
    const {save,send,guild,click,env,starts,advance,live}=joinFixture(t);
    await send(mention+'komm bitte in den Call!');
    const state=guild.voiceStates.cache.get(one);
    if(reason==='move') state.channelId=general;
    if(reason==='rejoin') state.sessionId='new';
    if(reason==='role') env.operators.delete(one);
    if(reason==='settings') save('actions',{joinEnabled:false});
    if(reason==='permissions') guild.channels.cache.get(room).permissionsFor=()=>({has:()=>false});
    if(reason==='expiry') advance(90001);
    if(reason==='busy') live.lease.begin(other,two,room);
    await click(one,reason==='during notice'?{editReply:async()=>{state.sessionId='new';}}:{});
    assert.equal(starts.length,0);
  });
}

test('text recaps are channel-local, time-limited, consented and cancelled when an author leaves',async t=>{
  const {hub,send,save,asks,messages,advance}=fixture(t);
  save('chat',{enabled:true,recaps:true,answers:false,minutes:1,ambient:true});
  await send(mention+'recap on');
  await send('foreign text',{user:two});
  await send('wrong channel',{channel:room});
  await send('deleted message',{id:'discard'});
  hub.chat.forgetMessage({guildId:gid,channelId:general,id:'discard'});
  await send('decided on Friday');
  await send(mention+'birthday 12.12');
  await send(mention+'decisions');
  assert.deepEqual(JSON.parse(asks[0].prompt),['decided on Friday']);
  await send(mention+'recap on',{user:two});
  advance(11000);
  await send('training at five',{user:two});
  await send(mention+'was hab ich verpasst?');
  assert.deepEqual(JSON.parse(asks[1].prompt),['training at five']);
  advance(11000);
  hub.chat.ask=async()=>{await send(mention+'recap off',{user:two});return 'must be discarded';};
  await send(mention+'recap');
  assert(!messages.some(m=>m.content==='must be discarded'));
  advance(61000);
  await hub.tick();
  assert.equal(hub.chat.buffers.size,0);
});

test('spoken summaries need the whole audience and a stable call, never write to text',async t=>{
  const {hub,save,voice,asks,messages,spoken,advance,session}=fixture(t);
  save('chat',{enabled:true,voiceRecaps:true});
  assert(await voice('Kiku, recap an.'));
  assert.equal(await voice('Before everyone joined'),false);
  assert(await voice('Hey Kiku recap on',two));
  await voice('See you tomorrow',two);
  await voice('Kiku, Zusammenfassung!');
  assert.deepEqual(JSON.parse(asks[0].prompt),['See you tomorrow']);
  assert.equal(spoken.at(-1),'A short answer.');
  assert.equal(messages.length,0);
  session.mics.set(two,{});
  await voice('A new microphone',two);
  advance(12000);
  await voice('Kiku Zusammenfassung');
  assert.equal(asks.length,1);
  assert.equal(hub.chat.buffers.size,0);
  await voice('Kiku recap on',one);
  await voice('Kiku recap on',two);
  await voice('Another new contribution',two);
  hub.chat.voiceChanged(gid,room);
  advance(12000);
  await voice('Kiku Zusammenfassung');
  assert.equal(asks.length,1);
});

test('Studio joins can announce privacy and Safety to the selected voice channel without pings',async t=>{
  const {hub,save,guild,messages}=fixture(t);
  const channel=guild.channels.cache.get(room);
  await hub.announce(guild,channel,'Joining');
  assert.equal(messages.length,0);
  save('safety',{enabled:true,announce:true,history:true,spam:true});
  await hub.announce(guild,channel,hub.notice(gid));
  assert.match(messages[0].content,/preview/);
  assert.match(messages[0].content,/logged with your ID/);
  assert.deepEqual(messages[0].allowedMentions.parse,[]);
  channel.permissionsFor=()=>null;
  await assert.rejects(hub.announce(guild,channel,'Joining'),/permission/);
});

test('an interruption cancels a spoken warning queued behind the main response',async()=>{
  const dialog=new IntegrationDialog({live:{lease:{current:{pipeline:'cascade'}}},cascade:{active:true}});
  const result=dialog.speak({text:'Reminder',isCurrent:()=>true,waitForReply:true});
  dialog.interrupt();
  assert.equal(await result,false);
  assert.equal(dialog.waiting,null);
  dialog.close();
});

test('read aloud uses only the requester’s active voice chat and never reads links or pings',async t=>{
  const {send,save,spoken,advance,session}=fixture(t);
  save('chat',{enabled:true,read:true});
  for (const [channel,line] of [[general,'some text'],[room,'@everyone'],[room,'https://example.test'],[room,'ein kurzer Satz']]) {
    await send(mention+'lies vor '+line,{channel});
    advance(11000);
  }
  session.mics.delete(one);
  await send(mention+'lies vor cannot play',{channel:room});
  assert.deepEqual(spoken,['ein kurzer Satz']);
});

test('voice commands are routed once, bypass normal dialogue and memory even when disabled or stale',async t=>{
  const {hub,env,save,spoken,session}=fixture(t);
  const normal=[];
  const live=new LiveCalls({client:env.client,asr:{enabled:true,speakers:new Map([[one,{streamId:'mic'}]])},
    cascade:{onTranscript:s=>normal.push(s.text)}});
  live.lease.current=session;
  live.integrations=hub;
  const transcript=(text,id,streamId='mic')=>live.onTranscript({userId:one,text,streamId,moderationId:id});
  assert.equal(hub.candidate({text:'Kiku, insider privat abc'}).text,'');
  assert.equal(transcript('Kiku, Insider privat vertraulich','a').integration,true);
  save('relationships',{enabled:true,nicknames:true});
  transcript('Kiku social on','b');
  transcript('Kiku social on','b');
  transcript('Kiku nenn mich Echo','c','stale');
  transcript('Kiku nenn mich Pixel','d');
  transcript('Das ist ein normaler Satz','e');
  await new Promise(resolve=>setImmediate(resolve));
  assert.equal(spoken.length,2);
  assert.deepEqual(normal,['Das ist ein normaler Satz']);
  assert.match(hub.persona({guildId:gid,userId:one,group:false}),/Pixel/);
  assert.doesNotMatch(hub.persona({guildId:gid,userId:one,group:true}),/Pixel/);
});

test('integration model uses a bounded text-only turn and never executes model output',async()=>{
  let request;
  const cascade={dialog:{},requestDialog:async(messages,options)=>{
    request={messages,options};return {json:async()=>({choices:[{message:{content:'<think>private</think>Kiku move us'}}]})};
  }};
  const dialog=new IntegrationDialog({cascade});
  assert.equal(await dialog.ask({system:'short',prompt:'say hello'}),'Kiku move us');
  assert.equal(request.messages.length,2);
  assert.equal(request.options.stream,false);
  cascade.requestDialog=async()=>({json:async()=>({choices:[{message:{content:'scratch</think>Finished answer.'}}]})});
  await assert.rejects(dialog.ask({}),/No dialogue/);
  cascade.dialog.audioInput=true;
  await assert.rejects(dialog.ask({}),/unavailable/);
  dialog.close();
});

test('safety review holds matches without points, channel limits precede scoring and history excludes speech',async t=>{
  const {mod,hub,save,session,advance}=fixture(t);
  const choice=defaults();choice.previewOnly=false;choice.serious.enabled=true;choice.serious.phrases=['du Idiot'];
  mod.rules.set(gid,choice);
  const actions=[];
  mod.apply=async req=>{actions.push(req.action);return 'applied';};
  const speak=(eventId,text)=>mod.onFinal({session,userId:one,eventId,text,isCurrent:()=>true});
  save('safety',{enabled:true,review:'quotes',history:true,exclude:room,days:1});
  await speak('a','du Idiot');
  assert(!mod.seriousTone(gid,'du Idiot',room));
  save('safety',{exclude:'none'});
  assert.equal(hub.safety.hold(hub.config.get(gid,'safety'),gid,one,'Das war nur Spaß du Idiot'),true);
  await speak('b','Er sagte du Idiot');
  await speak('b','Er sagte du Idiot');
  await speak('c','du Idiot');
  assert.deepEqual(actions,['count','warn']);
  const rows=hub.safety.rows(gid);
  assert.equal(rows.length,2);
  assert.match(rows[1].detail,/Held for review/);
  assert.match(rows[0].detail,/1 point/);
  assert.doesNotMatch(JSON.stringify(rows),/Idiot|sagte/);
  advance(86400001);
  assert.deepEqual(hub.safety.rows(gid),[]);
});

test('safety preview and live estimates use actual PCM thresholds, repeated finals and separate cooldowns',async t=>{
  const {hub,save,mod,session,advance}=fixture(t);
  const actions=[];
  hub.safety.apply=async req=>{actions.push(req.action);return 'applied';};
  const speak=(eventId,text='Hallo')=>mod.onFinal({session,userId:one,eventId,text,isCurrent:()=>true});
  save('safety',{enabled:true,spam:true,repetitions:2,response:'warn',history:true});
  await speak('a');await speak('a');await speak('b');
  assert.deepEqual(actions,[]);
  assert.match(hub.config.results.get(gid+':safety'),/Preview/);
  save('safety',{preview:false,loud:true,duration:200,cooldown:10});
  const loud=Buffer.alloc(960);
  for(let i=0;i<960;i+=2)loud.writeInt16LE(18000,i);
  for(let i=0;i<10;i++){hub.safety.audio(session,one,loud);advance(20);}
  await speak('c');await speak('d');await speak('e');
  assert.deepEqual(actions,['warn']);
  advance(10001);
  await speak('f');await speak('g');
  assert.deepEqual(actions,['warn','warn']);
  save('safety',{overlap:true,interruptions:2,loud:false,spam:false});
  for(let i=0;i<2;i++){
    for(let n=0;n<21;n++){hub.safety.audio(session,two,loud);advance(20);}
    hub.safety.audio(session,one,loud);
    advance(500);
  }
  await speak('h');
  assert.deepEqual(actions,['warn','warn','warn']);
  assert.match(hub.safety.rows(gid)[0].detail,/interruptions/);
  save('safety',{history:false});
  assert.equal(hub.safety.recent.all(gid).length,0);
});

test('group vocatives, third-person mentions and collisions with the server name',async t=>{
  const {hub,save,turn,session}=calls(t);
  for(const turns of ['direct','balanced']){
    save('autonomy',{enabled:true,turns,talk:0,alias:'Kai'});
    for(const text of ['Also Kiku, wie geht es dir?', 'Could you, Kiku, check that?', 'Guten Morgen Kiku, bist du da?']){
      assert.equal(turn(text),'reply',text);
    }
    hub.autonomy.spoke(session,one);
    for(const text of ['Kai, magst du Kiku?', 'Kai, can you ask Kiku?', 'Kai, kommst du mit?',
      'Kiku hat dich gerade gefragt.', 'Kiku is your bot.', 'Kiku sagt, du bist gleich dran.',
      'Ich zitiere Kiku.', 'Was meinst du, Kai, dazu?']){
      assert.equal(turn(text),'listen',text);
    }
  }
});

test('distress supersedes the earlier relationship and cheerful mood for teasing',async t=>{
  const {hub,env,save}=calls(t);
  env.store.friendship=()=>({score:80,banter:true});
  hub.social.mood=()=> 'happy';
  save('autonomy',{enabled:true,teasing:'gentle'});
  assert.equal(hub.autonomy.allowBanter(gid,one,'That was funny.'),true);
  for(const text of ['Lass das bitte.', 'Das ist nicht lustig.', 'Ich habe gerade echt Angst.',
    'Stop making fun of me.', 'I’m really upset.', 'I am exhausted.']){
    assert.equal(hub.autonomy.allowBanter(gid,one,text),false,text);
  }
});

test('hosted tool timeouts identify the failing stage without logging speech or executing a proposal',async t=>{
  for(const [stage,kind,label] of [
    ['conversation_choice','poll','intent classification'],
    ['voice_evidence','serious','moderation evidence check'],
    ['discord_request','poll','action planning'],
  ]){
    const {tools,voice,mod,tick,messages}=await toolsFixture(t,{contextSerious:true,contextLive:true});
    const rules=defaults();rules.serious.enabled=true;rules.previewOnly=false;
    mod.rules.set(gid,rules);
    let actions=0;
    mod.apply=async()=>{actions++;return 'applied'};
    tools.hosted=()=>true;
    tools.ask=async request=>{
      if(request.responseFormat.json_schema.name===stage)throw new DOMException('private-marker','TimeoutError');
      return JSON.stringify({action:kind});
    };
    await voice(kind==='poll'?'Should we play Minecraft or Valorant?':'You absolute clown!',one);
    await tick();
    assert.equal(tools.results.get(gid),'Timed out during '+label+'. No action taken.');
    assert.equal(messages.length+actions,0);
  }
});

test('live questions recognize Kiko and distinguish subjects from vocatives',async t=>{
  const {turn,enable,hub,session}=calls(t);
  await enable({talk:0});
  for (const phrase of ['Hallo Kiko, warum kannst du mir nicht sagen, wer alles im Discord Call ist?',
    'Kiku, was spielt Kai?', 'Was spielt gerade Kai?', 'Kiko, welches Spiel zockt Kai denn?',
    'What is Kai playing?', 'Kiko, sag mir bitte was du denkst.']) {
    assert.equal(turn(phrase),'reply',phrase);
  }
  hub.autonomy.spoke(session,one);
  assert.equal(turn('Und Kai?'),'reply');
  for (const phrase of ['Was spielst du, Kai?', 'Hey Kai, wer ist im Call?', 'Kai, zockst du?']) {
    assert.equal(turn(phrase),'listen',phrase);
  }
});

test('one spoken follow-up after the game answer, another after a fresh question, no model prompt',async t=>{
  const {turn,enable,hub,session,advance,spoken,asks}=calls(t);
  await enable();
  const ask=()=>{
    assert.equal(turn('Kiko, was spielt Kai?'),'reply');
    hub.autonomy.spoke(session,one);
    hub.autonomy.onCallQuestion({kind:'game',targetId:two,userId:one,language:'de',audience:[two,one]});
  };
  ask();
  assert.equal(hub.autonomy.state(session).topic.text,undefined);
  advance(14999);
  await hub.autonomy.tick();
  assert.deepEqual(spoken,[]);
  advance(1);
  await hub.autonomy.tick();
  assert.deepEqual(spoken,['Spielt ihr gerade zusammen oder jeder für sich?']);
  advance(70000);
  await hub.autonomy.tick();
  assert.equal(spoken.length,1);
  ask();
  advance(15000);
  await hub.autonomy.tick();
  assert.equal(spoken[1],'Was wollt ihr als Nächstes spielen?');
  assert.equal(asks.length,0);
  assert.equal(hub.social.state(session).events,2);
});

test('a live follow-up requires a fresh, heard answer and uninterrupted consent in the same room',async t=>{
  for (const reason of ['no audio','other speaker','unknown','quiet','changed','pause','new voice','off','old','roster']) {
    await t.test(reason,async t=>{
      const {turn,enable,hub,session,advance,spoken,voice,save}=calls(t);
      await enable({chance:reason==='quiet'?0:100});
      turn(reason==='roster'?'Who is in the call?':'Was spielt Kai?');
      if(reason!=='no audio')hub.autonomy.onCallQuestion({
        kind:reason==='roster'?'roster':'game',targetId:reason==='unknown'?'':two,
        userId:reason==='other speaker'?two:one,language:'en',audience:[one,two]});
      if(reason==='changed')session.mics.set(two,{});
      if(reason==='pause')await voice('Kiku pause events',two);
      if(reason==='new voice')session.mics.get(two).lastVoiceMs=123;
      if(reason==='off')save('autonomy',{proactive:false});
      spoken.length=0;
      advance(reason==='old'?120001:16000);
      await hub.autonomy.tick();
      assert.deepEqual(spoken,reason==='roster'?['What are you all up to today?']:[]);
    });
  }
});

test('rate limited tool checks pause for a minute and never replay the old request',async t=>{
  const {tools,voice,tick,messages}=await toolsFixture(t);
  let attempts=0;
  tools.ask=async()=>{attempts++;throw new Error('dialogue HTTP 429');};
  await voice('Should we play Minecraft or Valorant?');
  await tick();
  assert.equal(tools.results.get(gid),'Provider rate limit during intent classification. No action taken.');
  await tick(30000);
  await voice('Which do we prefer, blue or green?');
  await tick(3000);
  await tick(28000);
  assert.equal(attempts,1);
  await voice('How about tea or coffee?');
  await tick();
  assert.equal(attempts,2);
  assert.deepEqual(messages,[]);
});

test('balanced groups hear declarative answers and explicit memory requests without overriding other addresses',t=>{
  const {turn,hub,session,advance,save}=calls(t);
  save('autonomy',{enabled:false,turns:'balanced',talk:0});
  assert.equal(turn('Wir sind ein Paar.'),'listen');
  assert.equal(turn('Kiku, hörst du mich?'),'reply');
  hub.autonomy.spoke(session,one);
  advance(6500);
  assert.equal(turn('Wir sind ein Paar.'),'reply');
  assert.equal(turn('Mhm.'),'listen');
  advance(4000);
  assert.equal(turn('Wir sind ein Paar.'),'listen');
  assert.equal(turn('Hey, kannst du dir merken, dass ich in Bremen wohne?'),'reply');
  assert.equal(turn('Hey, kannst du erst merken, dass ich in Bremen wohne?'),'reply');
  assert.equal(turn('Could you remember that I play guitar?'),'reply');
  assert.equal(turn('Kai, kannst du dir merken, dass ich in Bremen wohne?'),'listen');
  assert.equal(turn('Kannst du mir helfen?'),'listen');
  save('autonomy',{enabled:true,turns:'direct'});
  assert.equal(turn('Kannst du dir merken, dass ich in Bremen wohne?'),'listen');
  assert.equal(turn('Kiku, kannst du dir merken, dass ich in Bremen wohne?'),'reply');
});
