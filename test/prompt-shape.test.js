import {test} from 'node:test';
import assert from 'node:assert/strict';
import {PRESETS, preset, personalityBrief, languageDirective} from '../src/brain.js';
import {characterOptions} from '../src/haru.js';
import {MoshiWorker} from '../src/models/moshi.js';

test('personality presets stay shallow so the adaptive layer still matters', () => {
  for (const [id, values] of Object.entries(PRESETS)) {
    const keys = Object.keys(values);
    assert.ok(keys.length >= 1 && keys.length <= 3, id + ' sets ' + keys.length + ' fields');
    for (const value of Object.values(values)) {
      assert.equal(typeof value, 'string');
      assert.ok(value.length > 10 && value.length <= 200, id + ' field is a short one-liner');
      assert.ok(!value.includes('\n'));
    }
  }
  assert.deepEqual(Object.keys(preset('warm')).sort(), Object.keys(PRESETS.warm).sort());
});

test('the adaptive layer still contributes to the brief when a preset is active', () => {
  const card = characterOptions({name:'Haru', language:'en'}, 'en', {mode:'adaptive', stable:preset('calm'), adaptive:{traits:'Learned to be more playful'}});
  assert.match(card.persona, /Measured/, 'the preset field is present');
  assert.match(card.persona, /Learned traits: Learned to be more playful/, 'the learned layer is not crowded out');
});

test('language mode auto follows the user and a code forces the reply language', () => {
  const auto = languageDirective('auto', 'en');
  assert.match(auto, /language the user speaks/i);
  assert.match(auto, /switch/i);
  assert.match(languageDirective('de', 'en'), /Reply in German/);
  assert.match(languageDirective('de', 'de'), /Antworte auf German/);
});

test('the personality brief carries the language directive instead of a card lock', () => {
  assert.match(personalityBrief({name:'Haru', language:'en', languageMode:'auto'}), /language the user speaks/i);
  assert.match(personalityBrief({name:'Haru', language:'en', languageMode:'ja'}), /Reply in Japanese/);
});

test('preview prompts carry the language directive without locking to the card language', () => {
  const card = characterOptions({name:'Haru', language:'de'}, 'de', {mode:'manual', languageMode:'en'});
  assert.match(card.persona, /Antworte auf English/);
  const worker = new MoshiWorker({exe:'missing.exe', modelDir:'missing', modelRoot:'missing', languages:['en']});
  const prompt = worker.systemPrompt({name:'Haru', language:'en', description:'Warm.'}, {languageMode:'de'}, true);
  assert.match(prompt, /Reply in German/);
});
