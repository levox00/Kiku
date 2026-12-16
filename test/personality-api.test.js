import {test} from 'node:test';
import assert from 'node:assert/strict';
import {mkdtemp, rm} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {Store} from '../src/store.js';
import {studioProfile} from '../src/studio-personality.js';
import {localIdentity} from '../src/local-call.js';
import {personalityView, applyPersonality, revertPersonality} from '../src/control-api.js';
async function store(t){
  const dir=await mkdtemp(join(tmpdir(),'haru-personality-'));
  const s=new Store(dir);
  t.after(async()=>{try{s.close();}catch{}await rm(dir,{recursive:true,force:true,maxRetries:5,retryDelay:100});});
  return s;
}

const target=localIdentity({targetUserId:'12345678901234567',guildId:'98765432101234567'});
test('Desktop and Discord use the same active card, personality and history',async t=>{
  const s=await store(t);
  const key=target.brainGuildId+':'+target.owner;
  const id=s.bootstrap(key).character;
  const original=s.get(key,'character',id);
  s.update(key,'character',id,{description:'First bio',interests:'Music'},original.rev);
  s.personality(key,{stable:{traits:'Gentle'}});
  const v=studioProfile(s,target);
  assert.equal(v.linked,true);
  assert.equal(v.character.description,'First bio');
  assert.equal(v.stable.traits,'Gentle');
  const changed=studioProfile(s,target,{revision:v.revision,character:{description:'New bio'},stable:{traits:'Short'}});
  assert.equal(s.get(key,'character',id).description,'New bio');
  assert.equal(s.get(key,'character',id).interests,'Music');
  assert.equal(s.snapshot(key).preferences.stable.traits,'Short');
  assert.equal(studioProfile(s,target,{revision:changed.revision,id:changed.history[0].id},true).stable.traits,'Gentle');
  const other=s.create(key,'character',{name:'Another',description:'Different bio'});
  const before=studioProfile(s,target);
  s.activate(key,'character',other.id);
  assert.throws(()=>studioProfile(s,target,{revision:before.revision,character:{description:'Stale'}}),/Profile changed/);
  assert.equal(studioProfile(s,target).character.description,'Different bio');
  assert.equal(studioProfile(s,{...target,owner:'12345678901234568'}).character.description,undefined);
  assert.equal(studioProfile(s,{...target,brainGuildId:'98765432101234568'}).character.description,undefined);
});

test('first save is atomic, private mode stays local and explicit clearing survives a reload',async t=>{
  const s=await store(t);
  s.personality('@bot',{stable:{traits:'Old default'}});
  const v=studioProfile(s,target);
  assert.equal(v.inherited,true);
  assert.equal(s.prefs(v.scope).character,null);
  const edit={revision:v.revision,character:{description:'First card'},stable:{traits:''}};
  assert.throws(()=>studioProfile(s,localIdentity(),edit),/Profile changed/);
  assert.throws(()=>studioProfile(s,target,{...edit,stable:{traits:'x'.repeat(351)}}),/350/);
  assert.equal(s.list(v.scope,'character').length,0);
  studioProfile(s,target,edit);
  assert.equal(s.snapshot(v.scope).character.description,'First card');
  assert.equal(studioProfile(s,target).stable.traits,'');
  assert.equal(studioProfile(s,localIdentity()).stable.traits,'Old default');
  assert.equal(studioProfile(s,localIdentity()).linked,false);
});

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
