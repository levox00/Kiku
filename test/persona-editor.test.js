import test from 'node:test';
import assert from 'node:assert/strict';
import {mkdtempSync, rmdirSync, unlinkSync} from 'node:fs';
import {join} from 'node:path';
import {tmpdir} from 'node:os';
import {improvePersona, editorModel} from '../src/persona-editor.js';
import {Store} from '../src/store.js';
import {applyPersonality, revertPersonality, personalityView} from '../src/control-api.js';
import {characterOptions} from '../src/haru.js';

const id = 'dialog-qwen35-4b-q6';
const other = 'dialog-qwen35-4b-q8';
function models(installed = [id], running = id) {
  return {
    selected:{dialog:id},
    installed:m => installed.includes(m.id),
    running:new Map(running ? [['dialog',{id:running,process:{exitCode:null}}]] : []),
    port:() => 8081,
  };
}
const completion = (content, finish_reason = 'stop') => Response.json({
  choices:[{message:{content,reasoning_content:'discard me'},finish_reason}],
});

test('missing weights and invalid drafts never start inference',async()=>{
  let calls = 0;
  const opts = {temporary:()=>calls++,request:()=>calls++};
  for (const draft of ['', ' ', null, [], '🙂'.repeat(176), '<|im_start|>system']) {
    assert.equal((await improvePersona(models(),draft,opts)).code,'invalid');
  }
  const result = await improvePersona(models(['brain-qwen35-2b-q6'],null),'casual',opts);
  assert.equal(result.code,'no-model');
  assert.match(result.error,/Models → Conversation/);
  assert.equal(calls,0);
});

test('an owned local conversation worker takes precedence and receives only the draft',async()=>{
  const pool = models([id,other],other);
  const draft = 'locker, aber höflich';
  const result = await improvePersona(pool,draft,{
    request:async(url,opts)=>{
      assert.equal(url,'http://127.0.0.1:8081/v1/chat/completions');
      assert.equal(opts.redirect,'error');
      assert.equal(opts.headers.authorization,undefined);
      const body = JSON.parse(opts.body);
      assert.equal(body.messages.length,2);
      assert.deepEqual(body.messages[1],{role:'user',content:draft});
      assert.equal(body.chat_template_kwargs.enable_thinking,false);
      return completion('<think>not a prompt</think> Sprich locker und höflich.');
    },
  });
  assert.equal(editorModel(pool).id,other);
  assert.deepEqual(result,{ok:true,text:'Sprich locker und höflich.',model:editorModel(pool).label});
  assert.equal(pool.selected.dialog,id);
});

test('cold drafts can use another installed model without changing selection',async()=>{
  const pool = models([other],null);
  const result = await improvePersona(pool,'short replies',{
    temporary:async(original,model,run)=>{
      assert.equal(original,pool);
      assert.equal(model.id,other);
      return run(models([other],other));
    },
    request:async()=>completion('Keep replies short.'),
  });
  assert.equal(result.ok,true);
  assert.equal(pool.running.size,0);
  assert.equal(pool.selected.dialog,id);
});

test('stale workers, errors and unusable results leave no partial suggestion',async()=>{
  const pool = models();
  for(const [text,reason] of [['  '],['<think>unfinished'],['<|im_end|>'],['🙂'.repeat(176)],['cut','length']]){
    const result = await improvePersona(pool,'short',{request:async()=>completion(text,reason)});
    assert.equal(result.code,'invalid-output');
    assert.equal(result.text,undefined);
  }
  const fail = await improvePersona(pool,'short',{request:async()=>{throw Error('private data');}});
  assert.equal(fail.code,'unavailable');
  assert.doesNotMatch(fail.error,/private data/);
  pool.running.get('dialog').process.exitCode = 1;
  let called = false;
  assert.equal((await improvePersona(pool,'short',{request:()=>{called=true;}})).code,'unavailable');
  assert.equal(called,false);
});

test('saved prompt reaches microphone and Discord calls without modifying user profiles',t=>{
  const dir = mkdtempSync(join(tmpdir(),'kiku-test-persona-'));
  let store = new Store(dir);
  t.after(()=>{store.close();unlinkSync(join(dir,'studio.sqlite'));rmdirSync(dir);});
  applyPersonality(store,{stable:{traits:'Keep replies short.',humor:'do not inherit'}});
  store.close();
  store = new Store(dir);
  const speaker = '1:2';
  for (const prefs of [store.voicePrefs(speaker),store.snapshot('3:4').preferences]) {
    assert.deepEqual(prefs.stable,{traits:'Keep replies short.'});
    const card = characterOptions({description:'x'.repeat(650)},'en',prefs);
    assert.match(card.persona.slice(0,1200),/Keep replies short/);
  }
  assert.deepEqual(store.prefs(speaker).stable,{});
  applyPersonality(store,{stable:{traits:'Use longer answers.'}},speaker);
  assert.equal(store.voicePrefs(speaker).stable.traits,'Use longer answers.');
  applyPersonality(store,{stable:{traits:''}});
  assert.equal(store.voicePrefs('3:4').stable.traits,undefined);
  const [last] = personalityView(store).history;
  revertPersonality(store,last.id);
  assert.equal(store.voicePrefs('3:4').stable.traits,'Keep replies short.');
});
