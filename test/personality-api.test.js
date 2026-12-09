import {test} from 'node:test';
import assert from 'node:assert/strict';
import {mkdtemp, rm} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {Store} from '../src/store.js';
import {personalityView, applyPersonality, revertPersonality} from '../src/control-api.js';
async function store(t){
  const dir=await mkdtemp(join(tmpdir(),'haru-personality-'));
  const s=new Store(dir);
  t.after(async()=>{try{s.close();}catch{}await rm(dir,{recursive:true,force:true,maxRetries:5,retryDelay:100});});
  return s;
}

test('personality view reads the @bot defaults and the brain presets', async t => {
  const s=await store(t);
  const v=personalityView(s);
  assert.equal(v.scope,'@bot');
  assert.equal(v.mode,'manual');
  assert.deepEqual(v.stable,{});
  assert.deepEqual(v.adaptive,{});
  assert.equal(v.mood,null);
  assert.ok(v.presets.includes('warm'));
  assert.deepEqual(v.history,[]);
});

test('patching a trait and the mode updates the view and records history', async t => {
  const s=await store(t);
  const v=applyPersonality(s,{mode:'adaptive',stable:{humor:'dry'}});
  assert.equal(v.mode,'adaptive');
  assert.equal(v.stable.humor,'dry');
  assert.equal(v.history.length,1);
  assert.equal(v.history[0].mode,'manual');
});

test('mood goes through its own validation', async t => {
  const s=await store(t);
  const v=applyPersonality(s,{mood:{label:'calm',energy:30,warmth:80}});
  assert.equal(v.mood.label,'calm');
  assert.throws(()=>applyPersonality(s,{mood:{energy:30}}),/1–40|1-40/);
});

test('invalid modes, non-object stable layers and oversize fields are rejected', async t => {
  const s=await store(t);
  assert.throws(()=>applyPersonality(s,{mode:'chaos'}),/Unknown personality mode/);
  assert.throws(()=>applyPersonality(s,{stable:null}),/object/);
  assert.throws(()=>applyPersonality(s,{stable:{traits:'x'.repeat(351)}}),/350/);
  assert.throws(()=>applyPersonality(s,{}),/Nothing to change/);
});

test('history can be reverted through the API helper', async t => {
  const s=await store(t);
  applyPersonality(s,{stable:{humor:'dry'}});
  const v=applyPersonality(s,{stable:{humor:'warm'}});
  assert.equal(v.stable.humor,'warm');
  const target=v.history.find((h)=>h.summary.includes('dry'));
  assert.ok(target);
  const back=revertPersonality(s,target.id);
  assert.equal(back.stable.humor,'dry');
});
