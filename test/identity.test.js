import {test} from 'node:test';
import assert from 'node:assert/strict';
import {mkdtemp, rm} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {Store} from '../src/store.js';

async function store(t){
  const dir=await mkdtemp(join(tmpdir(),'haru-identity-'));
  const s=new Store(dir);
  t.after(async()=>{try{s.close();}catch{}await rm(dir,{recursive:true,force:true,maxRetries:5,retryDelay:100});});
  return s;
}

test('identity defaults to Kiku and summarizes @bot personality', async t => {
  const s=await store(t);
  assert.deepEqual(s.identity(), {name:'Kiku', traits:'', mood:null});
  s.personality('@bot', {stable:{traits:'Curious and warm'}});
  s.setMood('@bot', {label:'focused', energy:70, warmth:60});
  assert.deepEqual(s.identity(), {name:'Kiku', traits:'Curious and warm', mood:'focused'});
});

test('setIdentity trims, validates 1-60 chars and persists in @bot prefs', async t => {
  const s=await store(t);
  assert.equal(s.setIdentity({name:'  Miku  '}).name, 'Miku');
  assert.equal(s.prefs('@bot').identity.name, 'Miku');
  assert.throws(() => s.setIdentity({name:''}), /1–60|1-60/);
  assert.throws(() => s.setIdentity({name:'x'.repeat(61)}), /60/);
  assert.equal(s.identity().name, 'Miku', 'a rejected name leaves the old one');
});

test('identity survives a reopen', async t => {
  const dir=await mkdtemp(join(tmpdir(),'haru-identity-reopen-'));
  let s=new Store(dir);
  try { s.setIdentity({name:'Nova'}); } finally { s.close(); }
  s=new Store(dir);
  t.after(async()=>{try{s.close();}catch{}await rm(dir,{recursive:true,force:true,maxRetries:5,retryDelay:100});});
  assert.equal(s.identity().name, 'Nova');
});


test('new profiles use Kiku without overwriting existing names', async t => {
  const s=await store(t);
  const newScope='guild:new';
  const characterId=s.bootstrap(newScope).character;
  assert.equal(s.get(newScope,'character',characterId).name,'Kiku');
  const oldScope='guild:existing';
  const old=s.create(oldScope,'character',{name:'Haru',description:'Personal choice'});
  s.setPrefs(oldScope,{character:old.id,initialized:true});
  s.setIdentity({name:'Haru'});
  assert.equal(s.bootstrap(oldScope).character,old.id);
  assert.equal(s.get(oldScope,'character',old.id).name,'Haru');
  assert.equal(s.identity().name,'Haru');
});
