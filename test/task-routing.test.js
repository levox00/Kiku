import {test} from 'node:test';
import assert from 'node:assert/strict';
import {EventEmitter,once} from 'node:events';
import {mkdtempSync,readFileSync,rmSync,writeFileSync,mkdirSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {TaskRouting} from '../src/task-routing.js';
import {startControlBridge} from '../setup/control-bridge.mjs';
import {LabBackbone} from '../src/models/lab-backbone.js';
import {Cascade} from '../src/cascade.js';

function setup(t) {
  const dataDir=mkdtempSync(join(tmpdir(),'kiku-tasks-'));
  t.after(()=>rmSync(dataDir,{recursive:true,force:true}));
  const id='dialog-qwen35-4b-q6';
  const textModels={selected:{dialog:id},installed:()=>true,running:new Map([['dialog',{id,process:{exitCode:null}}]])};
  const conversationApi={active:null,view:()=>({active:conversationApi.active}),
    route:()=>conversationApi.active && {url:'https://test.invalid/chat',model:conversationApi.active.model,apiKey:'private-key'}};
  const calls=[];
  const cascade=new Cascade({dialog:{apiRoute:()=>conversationApi.route()},fetchImpl:async(url,request)=>{
    calls.push({url,request});
    return Response.json({choices:[{finish_reason:'stop',message:{content:JSON.stringify({candidates:[],overflow:false})}}]});
  }});
  const voices={labRoles:()=>['dialog','brain'],labInfo:()=>({label:'Test voice',revision:'1'})};
  const labBackbone=new LabBackbone(voices,textModels);
  const store={prefs:()=>({callMemory:true}),profileRevoked:()=>false};
  const options={dataDir,textModels,conversationApi,cascade,labBackbone,brainManaged:true,store};
  const routing=new TaskRouting(options);
  const select=(role,enabled,modelKey=routing.target()?.key??null)=>routing.select({role,enabled,modelKey});
  const batch={scope:'guild:owner',session:'session-id',people:[{id:'owner',name:'Test person'}],
    new_transcripts:[{id:2,speaker:'owner',text:'I live in Berlin.'}],context_only:[],existing_memories:[{value:'private history'}]};
  const extract=()=>routing.extract({res:new EventEmitter(),body:{response_format:{type:'json_object',schema:{private:'owner'}},
    messages:[{role:'system',content:'Return JSON'},{role:'user',content:JSON.stringify(batch)}]}});
  return {options,routing,select,calls,batch,extract};
}

test('independent tool and Brain switches survive restart and reject invalid or stale writes',async t=>{
  const {options,routing,select,extract,calls}=setup(t);
  assert.equal(routing.toolsEnabled(),true);
  assert.deepEqual(await extract(),{dedicated:true});
  assert.equal(select('tools',false).ok,true);
  assert.equal(select('brain',true).ok,true);
  const restart=new TaskRouting(options);
  assert.equal(restart.toolsEnabled(),false);
  assert.equal(restart.view().brain,true);
  assert.equal(select('tools',true,'another').ok,false);
  assert.equal(select('tools','false').ok,false);
  assert.equal(select('unknown',true).ok,false);
  assert.ok((await extract()).choices);
  assert.equal(calls[0].url,'http://127.0.0.1:8081/v1/chat/completions');
  assert.ok(JSON.parse(calls[0].request.body).response_format.schema);
  options.textModels.running.clear();
  assert.equal((await extract()).ok,false);
  assert.equal(calls.length,1);
  mkdirSync(routing.file+'.tmp');
  assert.equal(select('brain',false).ok,false);
  assert.equal(routing.view().brain,true);
  writeFileSync(routing.file,'{');
  assert.equal(new TaskRouting(options).toolsEnabled(),false);
});

test('hosted sharing is pinned to each target and strips identifiers before sending',async t=>{
  const {options,routing,select,extract,calls,batch}=setup(t);
  select('brain',true);
  options.conversationApi.active={provider:'openrouter',model:'example'};
  assert.equal(routing.view().brain,false);
  assert.equal(routing.toolsEnabled(),false);
  assert.equal(select('brain',true).ok,true);
  assert.equal(select('tools',true).ok,true);
  assert.equal(new TaskRouting(options).view().brain,true);
  assert.ok((await extract()).choices);
  const {request}=calls[0];
  assert.equal(request.headers.authorization,'Bearer private-key');
  assert.doesNotMatch(request.body,/owner|session-id|guild|private history|Test person/);
  assert.match(request.body,/speaker1/);
  assert.doesNotMatch(readFileSync(routing.file,'utf8'),/private-key/);
  options.store.profileRevoked=()=>true;
  assert.equal((await extract()).ok,false);
  options.store.profileRevoked=()=>false;
  batch.context_only.push({speaker:'other',text:'unapproved'});
  assert.equal((await extract()).ok,false);
  assert.equal(calls.length,1);
  options.conversationApi.active.model='other';
  assert.equal(routing.view().brain,false);
  assert.equal(routing.toolsEnabled(),false);
});

test('legacy API tools preserved on upgrade, new provider cannot inherit on restart',t=>{
  const {options}=setup(t);
  options.conversationApi.active={provider:'9router',model:'example'};
  const previous=new TaskRouting(options);
  assert.equal(previous.toolsEnabled(),true);
  assert.equal(previous.view().brain,false);
  assert.equal(previous.beforeProviderChange().ok,true);
  options.conversationApi.active={provider:'openrouter',model:'example'};
  assert.equal(new TaskRouting(options).toolsEnabled(),false);
});

test('Lab needs a verified Brain role and incomplete responses never produce proposals',async t=>{
  const {options,routing,select,extract}=setup(t);
  const lab=options.labBackbone;
  lab.active=role=>role==='dialog';
  lab.voices.labVerified=['dialog'];
  assert.equal(select('brain',true).ok,false);
  lab.voices.labVerified.push('brain');
  assert.equal(select('brain',true).ok,true);
  lab.voices.labChat=async(_,role)=>{assert.equal(role,'brain');return 'invalid';};
  assert.equal((await extract()).ok,false);
  lab.voices.labChat=async()=>'{"candidates":[],"overflow":false}';
  assert.ok((await extract()).choices);
  assert.equal(select('brain',false).ok,true);
  lab.separateBrain=()=>routing.saved.brainExplicit && !routing.saved.brain;
  assert.deepEqual(lab.supported(),['dialog']);
  assert.deepEqual(await extract(),{dedicated:true});
  routing.audioDialog=true;
  assert.equal(select('tools',true).ok,false);
  routing.audioDialog=false;
  routing.brainManaged=false;
  assert.equal(select('brain',true).ok,false);
});

test('internal Brain capability and ordinary control credentials cannot substitute for one another',async t=>{
  const {options}=setup(t);
  const bridge=startControlBridge({port:0,dataDir:options.dataDir,extractKey:'extract-only',log:()=>{},
    handlers:{'/api/brain/extract':()=>({ok:true}),'/api/conversation':()=>({ok:true})}});
  await once(bridge.server,'listening');
  t.after(()=>bridge.close());
  const post=async(path,key)=>(await fetch('http://127.0.0.1:'+bridge.port+'/api/'+path,
    {method:'POST',headers:{authorization:'Bearer '+key},body:'{}'})).status;
  assert.equal(await post('brain/extract',readFileSync(bridge.tokenFile,'utf8')),401);
  assert.equal(await post('conversation','extract-only'),401);
  assert.equal(await post('brain/extract','extract-only'),200);
});
