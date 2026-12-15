import test from 'node:test';
import assert from 'node:assert/strict';
import {mkdtempSync, rmdirSync, unlinkSync} from 'node:fs';
import {join} from 'node:path';
import {tmpdir} from 'node:os';
import {Cascade} from '../src/cascade.js';
import {ConversationApi} from '../src/conversation-api.js';
import {improvePersona, editorModel, personaTarget} from '../src/persona-editor.js';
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

test('the selected local conversation worker receives only the draft',async()=>{
  const pool = models([id,other],id);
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
  assert.equal(editorModel(pool).id,id);
  assert.deepEqual(result,{ok:true,text:'Sprich locker und höflich.',model:editorModel(pool).label});
  assert.equal(pool.selected.dialog,id);
});

test('cold drafts use only the selected model even when another model is running',async()=>{
  const pool = models([id,other],other);
  const result = await improvePersona(pool,'short replies',{
    temporary:async(original,model,run)=>{
      assert.equal(original,pool);
      assert.equal(model.id,id);
      return run(models([id],id));
    },
    request:async()=>completion('Keep replies short.'),
  });
  assert.equal(result.ok,true);
  assert.equal(pool.running.get("dialog").id,other);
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

test('missing selection never falls back to another installed worker',async()=>{
  const pool=models([other],other);
  assert.equal((await improvePersona(pool,'brief')).code,'no-model');
  assert.equal(personaTarget(pool).missing,true);
});

test('API rewrites pin the displayed model and send only editing instructions and draft',async t=>{
  const dir=mkdtempSync(join(tmpdir(),'kiku-editor-api-'));
  t.after(()=>rmdirSync(dir));
  const api=new ConversationApi({dataDir:dir,routerKey:'router-test',openRouterKey:'direct-test'});
  const calls=[];
  const cascade=new Cascade({fetchImpl:async(url,opts)=>{
    calls.push({url,opts,body:JSON.parse(opts.body)});
    return completion('Be concise.');
  }});
  const options={cascade,conversationApi:api};
  for(const provider of ['9router','openrouter']){
    api.active={provider,model:'demo/selected',thinking:'off'};
    const target=personaTarget(null,options);
    assert.ok(target.external);
    assert.match(target.label,/demo\/selected/);
    assert.doesNotMatch(JSON.stringify(target),/-test/);
    const before=calls.length;
    for(const expected of [undefined,'local:stale',target.key+'other']){
      assert.equal((await improvePersona(null,'brief',{...options,expected})).code,'changed');
    }
    assert.equal(calls.length,before);
    const result=await improvePersona(null,'brief',{...options,expected:target.key});
    assert.deepEqual(result,{ok:true,model:target.label,text:'Be concise.'});
    const {url,opts,body}=calls.at(-1);
    assert.equal(url,api.route().url);
    assert.equal(opts.headers.authorization,'Bearer '+api.route().apiKey);
    assert.equal(body.model,provider==='9router' ? api.active.model+'(none)' : api.active.model);
    assert.equal(body.stream,false);
    assert.equal(body.messages.length,2);
    assert.deepEqual(body.messages[1],{role:'user',content:'brief'});
    assert.equal(body.messages[0].role,'system');
    assert.equal(opts.redirect,'error');
  }
  api.replaceApiKey('api-openrouter','');
  const expected=personaTarget(null,options).key;
  assert.equal((await improvePersona(null,'brief',{...options,expected})).code,'unavailable');
  assert.equal(calls.length,2);
});

test('a shared Lab selection uses the verified voice worker',async()=>{
  const voices={worker:{},labInfo:()=>({revision:'1',label:'Example'}),labChat:async(worker,role,body)=>{
    assert.equal(worker,voices.worker);
    assert.equal(role,'dialog');
    assert.equal(body.messages[1].content,'friendly');
    return 'Be kind.';
  }};
  const labBackbone={active:role=>role==='dialog',voices};
  const target=personaTarget(null,{labBackbone});
  assert.deepEqual(await improvePersona(null,'friendly',{labBackbone,expected:target.key}),
    {ok:true,model:'Example · Shared',text:'Be kind.'});
});
