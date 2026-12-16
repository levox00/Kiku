// Isolated integration check with preinstalled local weights. No Discord,
// external providers, profile settings, microphone or model downloads.
import assert from 'node:assert/strict';
import {mkdtempSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join,resolve} from 'node:path';
import {randomBytes} from 'node:crypto';
import {spawn} from 'node:child_process';
import {once} from 'node:events';
import {setTimeout as delay} from 'node:timers/promises';
import {Cascade} from '../src/cascade.js';
import {BrainClient} from '../src/brain-client.js';
import {TextModels} from '../src/models/text-manager.js';
import {TaskRouting} from '../src/task-routing.js';
import {safeEnv} from './config.mjs';
import {startControlBridge} from './control-bridge.mjs';

const root=resolve(process.argv[2]||'.');
const dataDir=mkdtempSync(join(tmpdir(),'KikuRouting-'));
const textModels=new TextModels({root,backend:'cpu',manager:{dataDir,dirFor:m=>join(root,'models',m.dir)},
  spawnImpl:(exe,args,opts)=>spawn(exe,args,{...opts,env:safeEnv()})});
const key=randomBytes(32).toString('hex');
const options={dataDir,textModels,conversationApi:{view:()=>({active:null})},cascade:new Cascade(),
  labBackbone:{active:()=>false},brainManaged:true};
let routing=new TaskRouting(options);
let extractions=0;
const control=startControlBridge({dataDir,extractKey:key.slice(0,32),handlers:{
  '/api/brain/extract':req=>{
    if(req.body.probe)return {proof:key.slice(32),shared:routing.view().brain};
    extractions++;
    return routing.extract(req);
  }
}});
let child;
try {
  await once(control.server,'listening');
  const port=18766;
  const brain=new BrainClient({baseUrl:'http://127.0.0.1:'+port,timeoutMs:120000});
  assert.equal(await brain.available(),false);
  child=spawn(resolve('Brain_Cascade_Starter/target/release/brain-cascade.exe'),
    [join(dataDir,'test.sqlite'),'serve','--port',String(port),'--no-scheduler'],
    {env:{...safeEnv(),KIKU_EXTRACT_KEY:key},windowsHide:true,stdio:'ignore'});
  for(let n=0;n<40 && !(await brain.available());n++)await delay(150);
  assert.equal(child.exitCode,null);
  assert.ok(await brain.available());
  const scope='demo:tester',session='discord:example';
  await brain.grant({scope,userId:'tester',name:'Test'});
  await textModels.load('dialog-qwen35-4b-q6');
  const choose=enabled=>assert.equal(routing.select({role:'brain',enabled,modelKey:routing.target().key}).ok,true);
  choose(true);
  routing=new TaskRouting(options);
  assert.equal(routing.view().brain,true);
  for(const [index,text] of ['Ich wohne in Berlin.','Mein Lieblingsessen ist Pizza.'].entries()){
    if(index) {
      choose(false);
      await textModels.load('brain-qwen35-2b-q6');
    }
    await brain.ingest({scope,session,speaker:'tester',externalId:'test-'+index,text});
    const result=await brain.process({scope,session});
    console.log(index?'Dedicated Brain':'Conversation',JSON.stringify(result.results));
    assert.equal(result.results[0].commit?.cursor,index+1);
    assert.equal(extractions,1);
  }
} finally {
  child?.kill();
  await control.close();
  await textModels.unload('dialog');
  await textModels.unload('brain');
}
