import test from 'node:test';
import assert from 'node:assert/strict';
import {Cascade} from '../src/cascade.js';
import {selfName} from '../src/call-names.js';
import {liveCallQuestion} from '../src/call-questions.js';

function room(t) {
  const x={now:1,room:'group',assistant:'Kiku',people:[
    {id:'caller-a',name:'Alex'}, {id:'caller-b',name:'Mira'}, {id:'caller-c',name:'Julia'},
  ],lookups:[],spoken:[]};
  const bot=x.bot=new Cascade({
    now:()=>x.now, audience:()=>x.people, scopeFor:id=>x.room+':'+id, assistantName:()=>x.assistant,
    callGame:id=>{x.lookups.push(id);return id==='caller-b'?'Portal':'Hades';},
    tts:{sampleRate:24000,async *synthesize(){yield Buffer.from([1,0,2,0]);}},
    play:async(_pcm,{onFirstPlayout})=>onFirstPlayout?.(), onSpoken:text=>x.spoken.push(text),
    fetchImpl:async()=>assert.fail('Unexpected model request'),
  });
  bot.beginSession({sessionId:'discord:context',group:true,ownerId:'caller-a'});
  t.after(()=>bot.close());
  x.hear=(text,userId='caller-a')=>assert.equal(bot.onTranscript({text,userId,listenOnly:true}).reason,'listening');
  // Exercise the real prompt assembly, stopping just before the model request.
  x.prompt=async(text,userId='caller-a')=>{
    const heard=bot.rememberSpeech({},userId,text);
    const input=await bot.dialogInput({controller:new AbortController(),timing:{}},{text,userId,heard});
    return input.messages[0].content;
  };
  x.send=async text=>{
    assert.equal(bot.onTranscript({text,userId:'caller-a'}).queued,true);
    await bot.drain();
    return x.spoken.at(-1);
  };
  return x;
}

test('self-corrections replace only the intended session label, never a different speaker',async t=>{
  const x=room(t);
  x.hear('Nenn mich Leni.','caller-b');
  x.hear('Ich heiße nicht Alex.','caller-b');
  x.hear('Nenn mich nicht Leni.','caller-c');
  assert.match(await x.prompt('Kiku, kennst du Leni?'),/\["leni","\[P2\]"\]/);
  const correction='Nee, ich heiße nicht Leni, sondern Luisa.';
  x.hear(correction,'caller-b');
  assert.equal(selfName(correction),undefined);
  const changed=await x.prompt('Leni oder Luisa?');
  assert.doesNotMatch(changed,/\["leni"/);
  assert.match(changed,/\["luisa","\[P2\]"\]/);
  x.hear('Don’t call me Luisa, call me River.','caller-b');
  assert.match(await x.prompt('River?'),/\["river","\[P2\]"\]/);
  x.hear('Nee, nenn mich nicht River.','caller-b');
  assert.doesNotMatch(await x.prompt('River?'),/\["river"/);
});

test('one recent explicit topic gives only a provisional participant tag, including after a repair',async t=>{
  const x=room(t);
  x.hear('Es geht um Julia.');
  assert.match(await x.prompt('Nee, ich meinte Mira, nicht Julia.'),/Possible subject of the correction: \[P2\]/);
  x.now+=19000;
  const prompt=await x.prompt('Kiku, was meint sie damit?');
  assert.match(prompt,/Possible subject of the follow-up: \[P2\]/);
  assert.doesNotMatch(prompt,/caller-[abc]|Possible subject of the follow-up: \[P3\]/);
  assert.doesNotMatch(await x.prompt('Was denkt sie darüber?'),/Possible subject/);
  x.hear('No, not Mira but Julia.');
  assert.match(await x.prompt('What did she mean by that?'),/Possible subject of the follow-up: \[P3\]/);
  assert.deepEqual(x.lookups,[]);
});

test('ambiguous, stale, cross-room and different-speaker references stay unresolved',async t=>{
  for(const [prior,change,question='Was denkt sie darüber?'] of [
    ['Es geht um Mira und Julia.'], ['Es geht um Alex.'], ['Es geht um eine Freundin.'],
    ['Ich meinte nicht Mira.'], ['Mira hat das gesagt.',null,'Was meinen sie damit?'],
    ['Es geht um Mira.',x=>x.people[2].aliases=['Mira']],
    ['Es geht um Mira.',x=>x.people[2].name='Mira Klein'],
    ['Es geht um Mira.',x=>x.assistant='Mira'],
    ['Es geht um Mira.',x=>x.hear('Es geht um Julia.','caller-b')],
    ['Es geht um Mira.',x=>x.people.pop()],
    ['Es geht um Mira.',x=>x.room='different'],
    ['Es geht um Mira.',x=>x.now+=21000],
    ['Es geht um Mira.',x=>x.now--],
    ['Es geht um Mira.',x=>x.bot.audienceChanged()],
  ]){
    const x=room(t);
    x.hear(prior);
    change?.(x);
    assert.doesNotMatch(await x.prompt(question),/Possible subject/,prior+' '+String(change));
  }
});

test('speech arriving during prompt preparation cannot change the prior topic or introduce a later name',async t=>{
  const x=room(t);
  x.hear('Es geht um Mira.');
  x.bot.personality=async()=>{
    x.now++;
    x.hear('Es geht um Julia.','caller-c');
    return '';
  };
  const prompt=await x.prompt('Was denkt sie darüber?');
  assert.match(prompt,/Possible subject of the follow-up: \[P2\]/);
  assert.doesNotMatch(prompt,/\["julia"/);
});

test('game repairs check the newly named participant, never a temporary name or third-person guess about self',async t=>{
  const x=room(t);
  assert.equal(liveCallQuestion('Nein, ich meinte Mira.','Kiku',false),undefined);
  assert.equal(liveCallQuestion('I mean we could play later.','Kiku',true),undefined);
  x.hear('Nenn mich Leni.','caller-b');
  assert.match(await x.send('Was spielt Julia?'),/Julia.*Hades/);
  x.lookups.length=0;
  assert.match(await x.send('Nein, ich meinte Mira.'),/Mira.*Portal/);
  assert.deepEqual([...new Set(x.lookups)],['caller-b']);
  x.lookups.length=0;
  assert.match(await x.send('Nein, ich meinte Leni.'),/Wen im Call/);
  assert.deepEqual(x.lookups,[]);
  assert.match(await x.send('Was spiele ich?'),/Hades/);
  x.lookups.length=0;
  assert.match(await x.send('Was spielt sie?'),/Wen im Call/);
  assert.deepEqual(x.lookups,[]);
});
