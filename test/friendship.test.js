import {test} from 'node:test';
import assert from 'node:assert/strict';
import {familiarityLabel, friendshipTone, personalityBrief} from '../src/brain.js';
import {Cascade} from '../src/cascade.js';
import {characterOptions} from '../src/haru.js';
import {liveProfile} from '../src/live.js';
import {MoshiWorker} from '../src/models/moshi.js';

const close = {familiarity:72, sessions:43, seconds:5400};

test('spoken familiarity follows the same four thresholds as the displayed level', () => {
  for (const [score, level, phrase] of [
    [9.9, 'stranger', /barely know each other/],
    [10, 'acquaintance', /getting to know each other/],
    [29.9, 'acquaintance', /getting to know each other/],
    [30, 'friend', /You are friends/],
    [59.9, 'friend', /You are friends/],
    [60, 'close friend', /You are close friends/],
  ]) {
    const tone = friendshipTone({bond:{familiarity:score}});
    assert.equal(familiarityLabel(score), level);
    assert.match(tone, phrase);
    assert.match(tone, score < 30 ? /Avoid personal jokes/ : /current speaker.*only if reciprocated/);
  }
  const idle = {familiarity:31, lastAt:Date.now() - 5 * 86400000};
  assert.match(friendshipTone({bond:idle}), /Avoid personal jokes/);
  assert.equal(idle.familiarity, 31);
});

test('the speaker can opt out of teasing without losing a close bond', () => {
  const brief = personalityBrief({language:'de', bond:close, banter:false});
  assert.match(brief, /eng befreundet/);
  assert.match(brief, /Keine persönlichen Witze oder Neckereien/);
  assert.doesNotMatch(brief, /Necke nur/);
  assert.match(brief, /43 gemeinsame Sessions/);
  const group = personalityBrief({language:'de', bond:close, group:true});
  assert.match(group, /Necke nur die sprechende Person/);
  assert.match(group, /Keine privaten Details/);
  assert.doesNotMatch(group, /eng befreundet|Sessions|43|72/);
  const stable = {humor:'Always roast them'};
  const card = characterOptions({humor:'Tease them'}, 'en', {
    group:true, banter:false, stable, mood:{label:'private mood'}, adaptive:{traits:'private traits'},
  });
  assert.doesNotMatch(card.persona, /Always roast|Tease them|private mood|private traits/);
  assert.equal(stable.humor, 'Always roast them');
});

test('serious turns set a boundary even with close friends and long character cards', () => {
  const character = {description:'A'.repeat(650), traits:'B'.repeat(350), humor:'C'.repeat(250)};
  const {persona} = characterOptions(character, 'en', {bond:close, serious:true, includeLanguageDirective:false});
  assert.match(persona.slice(0,1200), /familiar tone.*boundary.*No teasing.*moderation actions/);
  assert.doesNotMatch(persona, /sessions together|gentle teasing|close friends/);
  assert.match(friendshipTone({language:'de', serious:true}), /sachlich.*Grenze.*Keine Neckerei/);
  assert.match(friendshipTone({language:'de', serious:true, bond:close}), /vertraut.*Grenze.*Keine Neckerei/);
});

test('group speech-to-speech prompts omit the caller’s private bond and disable banter', () => {
  const snapshot = {
    character:{name:'Kiku', language:'en', description:'A'.repeat(650)},
    preferences:{bond:close, banter:true}, voice:{reference:'demo', consent:{confirmed:true}},
    reference:Buffer.alloc(1),
  };
  const worker = new MoshiWorker({});
  const solo = liveProfile(snapshot);
  assert.match(worker.systemPrompt(solo.card, solo.personality), /close friends.*gentle teasing/);
  const {card, personality} = liveProfile(snapshot, true);
  assert.equal(personality.bond, undefined);
  assert.equal(personality.banter, false);
  for (const prompt of [
    worker.systemPrompt(card, personality),
    characterOptions(card, 'en', personality).persona,
  ]) {
    assert.match(prompt, /Avoid personal jokes.*No private details/s);
    assert.doesNotMatch(prompt, /close friends|gentle teasing|sessions together/);
  }
});

test('Cascade follows each speaker’s own scope and current words even with identical names', async () => {
  const contexts = [], prompts = [];
  const cascade = new Cascade({
    audience:() => [{id:'20', name:'Alex'}, {id:'21', name:'Alex'}],
    scopeFor:id => '10:' + id,
    language:() => 'en',
    personality:async context => {
      contexts.push(context);
      return personalityBrief({
        bond:close, banter:context.scope === '10:20',
        group:context.group, serious:context.utterance === 'You idiot!',
      });
    },
    fetchImpl:async (_, options) => {
      prompts.push(JSON.parse(options.body).messages[0].content);
      return Response.json({choices:[{message:{content:'Okay.'}}]});
    },
    tts:{sampleRate:24000, async *synthesize() { yield Buffer.alloc(960); }},
    play:async () => {},
  });
  cascade.beginSession({sessionId:'demo', guildId:'10', ownerId:'20', group:true});
  const turns = [['20','Hi!'], ['21','Hello!'], ['20','You idiot!']];
  for (const [userId,text] of turns) {
    cascade.onTranscript({userId, name:'Alex', text});
    await cascade.drain();
  }
  cascade.close();
  assert.deepEqual(contexts, turns.map(([userId,utterance]) => ({
    userId, scope:'10:' + userId, name:'Alex', language:'en', group:true, utterance,
  })));
  assert.equal(prompts.length, 3);
  assert.match(prompts[0], /gentle teasing/);
  assert.match(prompts[1], /Avoid personal jokes/);
  assert.match(prompts[2], /No teasing.*moderation actions/);
  for (const prompt of prompts) assert.doesNotMatch(prompt, /close friends|43 sessions|You idiot!/);
});

test('Cascade only supplies private friendship history for a verified solo audience', async () => {
  for (const [group, audience, privateCall] of [
    [false, ['20'], true],
    [true, ['20'], false],
    [false, [], false],
    [false, ['21'], false],
    [false, ['20','21'], false],
  ]) {
    const cascade = new Cascade({
      audience:() => audience,
      personality:({group}) => personalityBrief({bond:close, group}),
    });
    cascade.beginSession({sessionId:'demo', ownerId:'20', group});
    const input = await cascade.dialogInput({controller:new AbortController()}, {userId:'20', text:'Hello'});
    const prompt = input.messages[0].content;
    assert.equal(prompt.includes('43 sessions together'), privateCall);
    assert.equal(prompt.includes('No private details'), !privateCall);
    cascade.close();
  }
});

test('a listener joining during personality lookup invalidates the private prompt', async () => {
  const audience = ['20'];
  let requests = 0;
  const cascade = new Cascade({
    audience:() => audience,
    personality:async ({group}) => {
      audience.push('21');
      return personalityBrief({bond:close, group});
    },
    fetchImpl:async () => { requests++; return Response.json({choices:[]}); },
  });
  cascade.beginSession({sessionId:'demo', ownerId:'20'});
  cascade.onTranscript({userId:'20', text:'Hello'});
  await cascade.drain();
  assert.equal(audience.length, 2);
  assert.equal(requests, 0);
  assert.deepEqual(cascade.history, []);
  cascade.close();
});
