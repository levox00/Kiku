import {test} from 'node:test';
import assert from 'node:assert/strict';
import {Cascade} from '../src/cascade.js';
import {TEXT_MODELS} from '../src/models/text-catalog.js';

const phrase = 'The sky has a lovely colour.';
const follow = 'Which fruit is yellow?';
const first = 'What does the sky look like?';

function fixture(responses, id = 'local-test') {
  const spoken = [], requests = [];
  const c = new Cascade({
    localDialogId: () => id,
    audience: () => [{id:'a'}], scopeFor: id => 'server:'+id,
    tts:{sampleRate:24000, async *synthesize(text) {
      spoken.push(text); yield Buffer.from([1,0,2,0]);
    }},
    play:async()=>{},
    fetchImpl:async(url, init) => {
      const body=JSON.parse(init.body);
      requests.push(body);
      const next = responses.shift();
      assert.ok(next, 'unexpected extra generation');
      async function* chunks(){
        for (const token of next) {
          if (typeof token==='function') {token(c); continue;}
          yield 'data: '+JSON.stringify({choices:[{delta:{content:token}}]})+'\n\n';
        }
      }
      return {ok:true,headers:{get:()=> 'text/event-stream'},body:chunks()};
    },
  });
  c.beginSession({sessionId:'demo',ownerId:'a'});
  const send = async (text,userId='a') => {
    assert.equal(c.onTranscript({userId,name:'Sam',text}).queued,true);
    await c.drain();
  };
  return {c,spoken,requests,send};
}

test('direct replies switch with the speaker even with a fixed audio language',async()=>{
  const f=fixture([]);
  f.c.language=()=>'en';
  f.c.beginSession({sessionId:'discord:switch',ownerId:'a'});
  await f.send('Kiku, hörst du mich?');
  await f.send('Kiku, can you hear me?');
  assert.deepEqual(f.spoken,['Ja, ich höre dich.','Yes, I can hear you.']);
  assert.equal(f.requests.length,0);
});

test('each managed dialog model retries an identical reply before audio with the latest question intact',async()=>{
  for (const {id} of TEXT_MODELS.filter(x=>x.role==='dialog')){
    const f=fixture([[phrase],['The sky has ','a lovely colour!'],['A banana.']],id);
    await f.send(first); await f.send(follow);
    assert.deepEqual(f.spoken,[phrase,'A banana.'],id);
    assert.equal(f.requests.length,3);
    const retry=f.requests.at(-1);
    assert.equal(retry.messages.at(-1).content,'Sam: '+follow);
    assert.equal(retry.messages.some(m=>m.content===phrase),false);
    assert.equal(retry.chat_template_kwargs.enable_thinking,false);
    assert.equal(f.c.history.at(-1).content,'A banana.');
    assert.equal(f.c.liveTiming().repeatRetry,true);
    assert.equal(JSON.stringify(f.c.liveTiming()).includes(follow),false);
  }
});

test('short repeated uncertainty gets a single retry, including Heretic',async()=>{
  for(const phrase of ["I don't know.",'Keine Ahnung.']){
    const f=fixture([[phrase],[phrase],['Do you mean the yellow one?']],'dialog-qwen35-heretic');
    await f.send(first);await f.send(follow);
    assert.deepEqual(f.spoken,[phrase,'Do you mean the yellow one?']);
    assert.equal(f.requests.length,3);
  }
});

test('Discord speaker names and unaddressed remarks survive the next turn but never a changed audience',async()=>{
  const f=fixture([['Mira said green.'],['Who do you mean?']]);
  f.c.audience=()=>[{id:'a',name:'Sam'},{id:'b',name:'Mira'}];
  f.c.beginSession({sessionId:'discord:test',group:true,ownerId:'a'});
  f.c.onTranscript({userId:'b',text:'My bike is green.',listenOnly:true});
  await f.send('Who said green?');
  const prompt=f.requests[0].messages;
  assert.match(prompt[0].content,/Current speaker "Sam"/);
  assert.match(prompt.at(-1).content,/Mira.*bike is green/);
  f.c.audienceChanged();
  f.c.audience=()=>[{id:'a',name:'Sam'}];
  await f.send('What was the color?');
  assert.doesNotMatch(JSON.stringify(f.requests[1].messages),/Mira|bike is green/);
});

test('Discord audio checks and speaker questions use only the last live turn in this room',async()=>{
  const f=fixture([]);
  let time=0, lookups=0;
  f.c.now=()=>time;
  f.c.language=()=>'auto';
  f.c.brain={retrieve:async()=>{lookups++;return [];}};
  f.c.audience=()=>[{id:'a',name:'Sam'},{id:'b',name:'Mira'}];
  f.c.beginSession({sessionId:'discord:test',group:true,ownerId:'a'});
  f.c.onTranscript({userId:'b',text:'Good morning!',listenOnly:true});
  await f.send('Wer hat gerade mit dir gesprochen?');
  await f.send('Kiku, can you hear me?');
  await f.send('Who was just talking to you?');
  time+=91000;
  await f.send('Who spoke last?');
  f.c.audienceChanged();
  await f.send('Wer hat eben mit dir geredet?');
  f.c.audience=()=>[{id:'a',name:'Sam'},{id:'b',name:'<@12345678901234567>'}];
  f.c.onTranscript({userId:'b',text:'One more thing.',listenOnly:true});
  await f.send('Who just spoke?');
  assert.deepEqual(f.spoken,['Zuletzt habe ich Mira gehört.','Yes, I can hear you.','I heard you last.',
    "I'm not sure who spoke last.",'Das kann ich gerade nicht sicher zuordnen.',"I'm not sure who spoke last."]);
  assert.equal(lookups,0);
  assert.equal(f.requests.length,0);
});

test('Discord greetings skip stock questions but a follow-up to a real problem stays audible',async()=>{
  const f=fixture([['Hi! What’s up?'],['Oh! What’s up?']]);
  f.c.beginSession({sessionId:'discord:test',group:true,ownerId:'a'});
  await f.send('Hi!');
  await f.send('I have a problem.');
  assert.deepEqual(f.spoken,['Hi!','Oh!','What’s up?']);
});

test('personal preference prompts distinguish the current speaker from listen-only speech',async()=>{
  const f=fixture([['I don’t know yet.'],['Not sure.']]);
  f.c.audience=()=>[{id:'a',name:'Sam'},{id:'b',name:'Mira'}];
  f.c.beginSession({sessionId:'discord:test',group:true,ownerId:'a'});
  f.c.onTranscript({userId:'b',text:'I like orange.',listenOnly:true});
  await f.send('What is my favorite color?');
  assert.match(f.requests[0].messages.at(-1).content,/personal details reported by "Sam"/);
  assert.doesNotMatch(JSON.stringify(f.requests[0].messages),/orange/);
  assert.doesNotMatch(f.c.history.at(-2).content,/personal details reported/);
  await f.send('Was trinke ich am liebsten?');
  assert.match(f.requests[1].messages.at(-1).content,/Angaben von "Sam"/);
});

test('all Discord dialog backends identify themselves and omit recurring follow-ups before TTS',async()=>{
  for(const id of ['dialog-qwen35-heretic','another-model',null]){
    const f=fixture([['Gern geschehen, Nova! Was ist denn so lustig?'],['Verstanden. Was ist denn jetzt so lustig?'],['Ich bin Nova.']],id);
    f.c.assistantName=()=>'Nova';
    f.c.beginSession({sessionId:'discord:test',group:true,ownerId:'a'});
    assert.equal(f.c.onTranscript({userId:'a',text:'Ha ha ha!'}).queued,false);
    await f.send('Danke, Nova.');
    await f.send('Warum fragst du das?');
    await f.send('Wie heißt du?');
    assert.match(f.requests[0].messages[0].content,/Your own name is "Nova"/);
    assert.deepEqual(f.spoken,['Gern geschehen!','Was ist denn so lustig?','Verstanden.','Ich bin Nova.']);
    assert.equal(f.c.history.at(-3).content,'Verstanden.');
  }
});

test('a private audience denial does not trigger a solo lookup or a false outage',async()=>{
  const f=fixture([['Got it.']]);
  const lookups=[],events=[];
  f.c.brain={retrieve:async args=>{lookups.push(args.users);throw Object.assign(Error('audience not authorized'),{status:403});}};
  f.c.audience=()=>[{id:'a',name:'Sam'},{id:'b',name:'Mira'}];
  f.c.beginSession({sessionId:'discord:test',group:true,ownerId:'a'});
  f.c.onTranscript({userId:'a',text:'Are we ready?',trace:event=>events.push(event)});
  await f.c.drain();
  assert.deepEqual(lookups,[['a','b']]);
  assert.ok(events.includes('brain-private'));
  assert.ok(!events.includes('error-brain'));
  assert.deepEqual(f.spoken,['Got it.']);
});

test('one adjacent duplicate is removed from speech and future history',async()=>{
  const f=fixture([['The water looks very blue. ', 'The water looks very blue! ', 'I like it.']]);
  await f.send('What do you see?');
  assert.deepEqual(f.spoken,['The water looks very blue.','I like it.']);
  assert.equal(f.c.history.at(-1).content,f.spoken.join(' '));
  assert.equal(f.c.liveTiming().duplicatesSkipped,1);
});

test('repeat requests, same question, short and numeric answers, speaker changes and remote chats do not retry',async()=>{
  for(const [text,question,user,model] of [
    [phrase,'Bitte wiederhole das.'],[phrase,'Say that again.'],[phrase,first],
    ['Yes.',follow],['The number is 1234.',follow],[phrase,follow,'b'],[phrase,follow,'a',null],
  ]){
    const f=fixture([[text],[text]],model);
    await f.send(first); await f.send(question,user);
    assert.equal(f.requests.length,2,question);
    assert.deepEqual(f.spoken,[text,text]);
  }
});

test('matching openings can continue, short prefixes flush and one retry cannot loop',async()=>{
  const f=fixture([[phrase],[phrase,' And it looks bright.'],['The sky has a lovely colour.'],[phrase],[phrase]]);
  await f.send(first); await f.send('How about now?'); await f.send('Just the first sentence please.');
  assert.deepEqual(f.spoken,[phrase,phrase,'And it looks bright.',phrase]);
  await f.send(follow);
  assert.equal(f.requests.length,5);
  assert.equal(f.spoken.length,5);
});

test('a cancel during retry cannot emit the held answer or add to history',async()=>{
  const f=fixture([[phrase],[phrase],[c=>c.cancel('barge-in'),'New response.']]);
  await f.send(first); await f.send(follow);
  assert.deepEqual(f.spoken,[phrase]);
  assert.equal(f.c.history.length,2);
  assert.equal(f.requests.length,3);
});
