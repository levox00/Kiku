// Run from the project root. Only reads already installed catalog weights.
import {spawn} from 'node:child_process';
import {existsSync, mkdirSync, mkdtempSync, rmdirSync, unlinkSync, writeFileSync} from 'node:fs';
import {join,resolve} from 'node:path';
import {createServer} from 'node:net';
import {once} from 'node:events';
import {tmpdir} from 'node:os';
import {createHash} from 'node:crypto';
import {ModelManager} from '../src/models/manager.js';
import {TextModels} from '../src/models/text-manager.js';
import {safeChildEnv} from '../src/safe-child-env.js';
import {Cascade} from '../src/cascade.js';
import scenarios from './conversation-scenarios.json' with {type:'json'};

const [id, output] = process.argv.slice(2);
if (!id || !output) throw Error('Run node setup/evaluate-conversation.mjs <dialog-id> <results-directory>');
const root=process.cwd();
const dataDir=mkdtempSync(join(tmpdir(),'kiku-dialog-eval-'));
process.once('exit',()=>{
  try { unlinkSync(join(dataDir,'cascade-text-models.json')); } catch {}
  try { rmdirSync(dataDir); } catch {}
});
const manager=new ModelManager({root,dataDir});
const service=new TextModels({root,manager,backend:'cuda',spawnImpl:(exe,args,opts)=>
  spawn(exe,args,{...opts,env:safeChildEnv()})});
const model=service.spec(id);
if (model?.role!=='dialog' || !service.installed(model)) throw Error('Install the requested Conversation model first.');
const target=join(resolve(output),id+'.json');
if (existsSync(target)) throw Error('A result already exists. Choose a fresh directory.');
const file=model.files[0];
if (await manager.hashFile(service.path(model))!==file.sha256) throw Error('Weights failed SHA-256 verification.');
const probe=createServer();
probe.listen(0,'127.0.0.1');
await once(probe,'listening');
const port=probe.address().port;
await new Promise(r=>probe.close(r));
service.port=()=>port;
const audience=['Sam','Alex','Riley'].map(name=>({name,id:name.toLowerCase()}));
const seed=42;
const suite=createHash('sha256').update(JSON.stringify(scenarios)).digest('hex');
const result={id,sha256:file.sha256,suite,seed,temperature:0.1,maxTokens:220,conversations:[]};
const gpu=await manager.gpuProbe();
if (!(gpu?.free>=model.vramEstimateMb+1400)) throw Error('Not enough free GPU memory with the benchmark reserve.');
try {
  await service.load(id);
  for (const {topic,turns} of scenarios) {
    const data={topic,turns:[]};
    result.conversations.push(data);
    const cascade=new Cascade({
      language:()=> 'en', audience:()=>audience, scopeFor:()=> 'test',
      dialog:{url:'http://127.0.0.1:'+port+'/v1/chat/completions',
        temperature:result.temperature,maxTokens:result.maxTokens},
      fetchImpl:(url,opts)=>fetch(url,{...opts,body:JSON.stringify({...JSON.parse(opts.body),seed})}),
    });
    cascade.sessionId='discord:synthetic';
    cascade.group=true;
    for (const {name,text} of turns) {
      const turn={controller:new AbortController()};
      const {messages,userText}=await cascade.dialogInput(turn,{userId:name.toLowerCase(),name,text});
      let answer='';
      await cascade.streamDialog(messages,turn,delta=>{answer+=delta;});
      answer=answer.trim();
      data.turns.push({name,text,answer});
      // Carry every fixed user turn forward even if the previous answer was empty.
      cascade.history.push({role:'user',content:userText});
      if (answer) cascade.history.push({role:'assistant',content:answer.slice(0,2000)});
    }
  }
  mkdirSync(resolve(output),{recursive:true});
  writeFileSync(target,JSON.stringify(result,null,2)+'\n',{flag:'wx'});
  console.log(id, result.conversations.flatMap(c=>c.turns).filter(t=>t.answer).length, 'nonempty replies');
} finally {
  await service.unload('dialog');
}
