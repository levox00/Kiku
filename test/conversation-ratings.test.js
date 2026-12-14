import test from 'node:test';
import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import scenarios from '../setup/conversation-scenarios.json' with {type:'json'};
import reviews from '../src/models/conversation-ratings.json' with {type:'json'};
import {TEXT_MODELS} from '../src/models/text-catalog.js';

test('conversation ratings refer to four fixed, three-speaker scripts in score order', () => {
  assert.deepEqual(scenarios.map(s => s.topic), ['Speakers','Corrections','Grounding','Conversation']);
  for (const {turns} of scenarios) {
    assert.deepEqual(turns.map(t => t.name).sort(), ['Alex','Riley','Sam']);
    assert.ok(turns.every(t => t.text.trim() && t.expect.trim()));
  }
  assert.equal(createHash('sha256').update(JSON.stringify(scenarios)).digest('hex'), reviews.suite);
});

test('each conversation review matches one exact catalog file and all twelve turns', () => {
  const ids = new Set();
  for (const {id,sha256,scores,note} of reviews.ratings) {
    assert.ok(!ids.has(id), id);
    ids.add(id);
    const model = TEXT_MODELS.find(m => m.id === id);
    assert.equal(model?.role, 'dialog', id);
    assert.equal(model.files[0].sha256, sha256, id);
    assert.equal(scores.length, 12, id);
    assert.ok(scores.every(n => Number.isInteger(n) && n >= 0 && n <= 3), id);
    assert.ok(note.trim(), id);
    assert.deepEqual(model.resources.conversationReview, {scores,note}, id);
  }
  for (const m of TEXT_MODELS.filter(m => !ids.has(m.id))) {
    assert.equal(m.resources?.conversationReview, undefined, m.id);
  }
});
