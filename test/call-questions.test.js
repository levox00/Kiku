import test from 'node:test';
import assert from 'node:assert/strict';
import {Cascade} from '../src/cascade.js';
import {liveCallQuestion} from '../src/call-questions.js';

const a = {id:'a',name:'Alex'};
const b = {id:'b',name:'Mira',aliases:['mira_test','Mira Sonne']};
const c = {id:'c',name:'Julia'};
function fixture(listeners=[a,b]) {
  const x = {now:1,events:[],lookups:[],spoken:[],requests:[],listeners,games:{a:'Portal',b:'Stardew Valley',c:'Hades'}};
  const bot = x.bot = new Cascade({
    now:()=>x.now, audience:()=>x.listeners, scopeFor:id=>'server:'+id, language:()=>'auto',
    callGame:id=>{x.lookups.push(id); return x.games[id];}, onCallQuestion:event=>x.events.push(event),
    tts:{sampleRate:24000, async *synthesize(){x.beforePlay?.();yield Buffer.from([1,0,2,0]);}},
    play:async(_pcm,{onFirstPlayout})=>{onFirstPlayout?.();},
    onSpoken:text=>x.spoken.push(text),
    fetchImpl:async(_url, init)=>{
      x.requests.push(JSON.parse(init.body));
      return {ok:true,headers:{get:()=> 'text/event-stream'},body:(async function*(){
        yield 'data: '+JSON.stringify({choices:[{delta:{content:'A model response.'}}]})+'\n\n';
      })()};
    },
  });
  bot.beginSession({sessionId:'discord:test',group:false,ownerId:'a'});
  x.send = async (text,userId='a')=>{
    assert.equal(bot.onTranscript({userId,text}).queued,true);
    await bot.drain();
    return x.spoken.at(-1);
  };
  return x;
}

test('German and English call questions tolerate common ASR forms and preserve ordinary dialogue',()=>{
  for (const text of [
    'Hallo Kiko, warum kannst du mir nicht sagen, wer alles im Discord Call ist?',
    'Kannst du mir mal sagen wer alles bei uns im Discord Call ist?',
    'Wer ist denn gerade hier im Sprachkanal?', 'Wer ist mit im Call?', 'Wer ist alles da?',
    'Wer ist gerade mit uns im Discord Call?', 'Wie viele sind wir im Call?', 'Sag mir mal wer im Call ist',
    'Hey Kiku, wer ist hier?', 'Nenn mir die Teilnehmer im Discord Call.',
    'Who is in our call?', 'Who’s here right now?', 'Who else is in this voice channel?',
    'Why can’t you tell me who’s in the Discord call?', 'How many people are in this call?',
    'Who is here, Juniper?', 'Juniper, who is on the call with me?',
  ]) assert.equal(liveCallQuestion(text,'Juniper')?.kind,'roster',text);
  for (const text of [
    'Kiku, was spielt Mira gerade für ein Spiel?', 'Was zockt denn Mira?', 'Welches Spiel spielt Mira jetzt?',
    'Was spielt denn Mira jetzt gerade?', 'Was spielt Mira eigentlich gerade?', 'Was für ein Spiel spielt Mira?',
    'Kiko, sag mir mal, was Mira gerade spielt.', 'Hey Juniper, what’s Mira playing?', 'What game is Mira playing right now?',
    'Which game is Mira playing?',
  ]) assert.equal(liveCallQuestion(text,'Juniper')?.target,'mira',text);
  for (const text of [
    'What are we playing next?', 'Wer war gestern im Call?', 'Was spielt Mira morgen?', 'Who was on the call?',
    'Who is in the movie?', 'Wie viele Leute passen in den Call?', 'Soll ich Mira anrufen?', 'Und Mira?',
    'Was spielst du?', 'Was spielt ihr zusammen?', 'Who is talking?', 'Wer spielt welches Instrument?',
    'Was spiele ich für ein Instrument?', 'Was spielt Mira für eine Rolle?', 'Was spielt das Radio?',
  ]) assert.equal(liveCallQuestion(text,'Juniper'),undefined,text);
});

test('roster answers include silent listeners, avoid invented names and do not call Brain or a model',async()=>{
  const x=fixture();
  let retrievals=0;
  x.bot.brain={retrieve:async()=>{retrievals++;return [];}};
  assert.equal(await x.send('Hallo Kiko, warum kannst du mir nicht sagen, wer alles im Discord Call ist?'),
    'Du und Mira seid mit mir im Call.');
  assert.deepEqual(x.events[0],{kind:'roster',userId:'a',targetId:'',audience:['a','b'],language:'de'});
  assert.match(await x.send('How many people are in this call?'),/2 people/);
  for(const name of ['<@123456789012345678>','123456789012345678','Alex','Kiku','@everyone','']) {
    x.listeners=[a,{...b,name}];
    assert.match(await x.send('Wer ist gerade im Call?'),/2 Personen/);
  }
  x.listeners=[a,{...b,name:'🌿 Mira ♥ Sonnenschein'}];
  assert.match(await x.send('Wer ist gerade im Call?'),/Mira Sonnenschein/);
  x.listeners=[a];
  assert.match(await x.send('Who is in our call?'),/you and me/);
  x.listeners=[];
  assert.match(await x.send('Wer ist hier?'),/nicht sicher/);
  assert.equal(x.requests.length+retrievals+x.lookups.length,0);
});

test('follow-ups use the preceding speaker, same audience and fresh activity without forwarding activity to a model',async()=>{
  const x=fixture([a,b,c]);
  assert.match(await x.send('Kiko, was spielt Mira Sonne?'),/Mira.*Stardew Valley/);
  assert.deepEqual(x.events.at(-1),{kind:'game',userId:'a',targetId:'b',audience:['a','b','c'],language:'de'});
  x.games.b='Minecraft';
  assert.match(await x.send('Was spielt sie gerade?'),/Mira.*Minecraft/);
  assert.match(await x.send('Und Julia?'),/Julia.*Hades/);
  assert.match(await x.send('And me?'),/Portal.*you/);
  delete x.games.b;
  assert.match(await x.send('What is Mira Test playing?'),/can’t see a game shared by Mira/);
  assert.equal(x.requests.length,0);
  assert.deepEqual(x.bot.history,[]);
  await x.send('Tell me a story.');
  assert.doesNotMatch(JSON.stringify(x.requests.at(-1)),/mira_test|Mira Sonne|Minecraft|Hades|Stardew Valley|Portal/);
});

test('ambiguous, unknown, stale and cross-room game references never read the wrong account',async()=>{
  const x=fixture([a,b,{...c,name:'Mira'}]);
  for (const line of ['Was spielt Mira?', 'Was spielt Mi?', 'Was spielt Paul?', 'Was spielt er gerade?']) {
    assert.match(await x.send(line),/Wen im Call/);
  }
  assert.equal(x.lookups.length,0);
  x.listeners=[a,{...b,name:'🌿 Mira ♥ Sonnenschein'},{...c,name:'Mira Neumann'}];
  assert.match(await x.send('Was spielt Mira?'),/Wen im Call/);
  x.listeners=[a,{...b,name:'🌿 Mira ♥ Sonnenschein'},c];
  assert.match(await x.send('Was spielt Mira?'),/Mira Sonnenschein.*Stardew/);
  x.listeners=[a,b,c];
  await x.send('Was spielt Mira?');
  assert.match(await x.send('Was spielt sie?','c'),/Wen im Call/);
  await x.send('Was spielt Mira?');
  x.now+=46000;
  assert.match(await x.send('Was spielt sie?'),/Wen im Call/);
  await x.send('Was spielt Mira?');
  x.bot.audienceChanged();
  assert.match(await x.send('Was spielt sie?'),/Wen im Call/);
});

test('a consent change, departure or rename during synthesis prevents playback and initiative',async()=>{
  for (const before of [x=>delete x.games.b,x=>{x.listeners=[a];},x=>{x.listeners=[a,{...b,name:'Other'}];}]) {
    const x=fixture();
    x.beforePlay=()=>before(x);
    await x.send('What game is Mira playing?');
    assert.deepEqual(x.spoken,[]);
    assert.deepEqual(x.events,[]);
    assert.deepEqual(x.bot.history,[]);
  }
});

test('local microphone mode never uses Discord answers or reads presence',async()=>{
  const x=fixture([a]);
  x.bot.beginSession({sessionId:'local:test',ownerId:'a'});
  await x.send('Who is in this call?');
  await x.send('Was spiele ich?');
  assert.equal(x.requests.length,2);
  assert.equal(x.lookups.length+x.events.length,0);
});
