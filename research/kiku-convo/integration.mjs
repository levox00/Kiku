// Isolated end-to-end check of the real Cascade, Brain, Convo and action parser.
// No live Discord, 9Router, Studio profile or personal Brain database.
import {spawn,execFileSync} from 'node:child_process';
import {once} from 'node:events';
import {randomBytes} from 'node:crypto';
import {mkdtempSync, rmSync} from 'node:fs';
import {join,resolve} from 'node:path';
import {tmpdir} from 'node:os';
import {fileURLToPath} from 'node:url';
import {createInterface} from 'node:readline';
import {DatabaseSync} from 'node:sqlite';
import assert from 'node:assert/strict';
import {Cascade} from '../../src/cascade.js';
import {BrainClient} from '../../src/brain-client.js';
import {createBrainRetrieval} from '../../src/brain-retrieval.js';
import {IntegrationDialog} from '../../src/integration-dialog.js';
import {proposeAction} from '../../src/integration-action-tools.js';
import {safeEnv} from '../../setup/config.mjs';

const [checkpoint,brainExe,python='python']=process.argv.slice(2);
if(!checkpoint||!brainExe)throw Error('Pass checkpoint, brain executable and optionally Python.');
const work=mkdtempSync(join(tmpdir(),'kiku-convo-test-'));
const db=join(work,'synthetic.sqlite');
const children=[];
const key=randomBytes(32).toString('hex');
const env=safeEnv();
async function start(exe,args,opts={}){
  const child=spawn(exe,args,{env,windowsHide:true,stdio:['ignore','pipe','inherit'],...opts});
  children.push(child);
  const lines=createInterface({input:child.stdout});
  const first=await Promise.race([
    once(lines,'line',{signal:AbortSignal.timeout(15000)}).then(([line])=>line),
    once(child,'exit').then(()=>{throw Error('Test worker stopped early');})
  ]);
  assert.match(first,/http:\/\/127\.0\.0\.1:\d+/);
  return first.match(/http:\/\/127\.0\.0\.1:\d+[^ ]*/)[0];
}
try{
  const args=[db,'grant','10:20','20','Sam'];
  execFileSync(resolve(brainExe),args,{env,windowsHide:true});
  const seed=new DatabaseSync(db);
  seed.prepare("INSERT INTO memories(scope,subject,kind,predicate,value,status,origin,created_ms) VALUES(?,?,?,?,?,'active','self_report',?)")
    .run('10:20','20','preference','Lieblingsgetränk','Ingwertee',Date.now());
  seed.close();
  const baseUrl=await start(resolve(brainExe),[db,'serve','--port','0','--no-scheduler']);
  const url=await start(python,[fileURLToPath(new URL('./serve.py',import.meta.url)),resolve(checkpoint)],
    {env:{...env,HARU_DIALOG_KEY:key}});
  const brain=new BrainClient({baseUrl});
  const retrieve=createBrainRetrieval(brain,{enabled:false});
  const sam={id:'20',name:'Sam'},guest={id:'30',name:'Sam'};
  let listeners=[sam];
  const cascade=new Cascade({dialog:{url,model:'kiku-convo',apiKey:key},
    language:()=>'de',audience:()=>listeners,scopeFor:id=>'10:'+id,brain:{retrieve}});
  async function reply(text,people){
    listeners=people;
    cascade.beginSession({sessionId:'discord:synthetic',guildId:'10',ownerId:sam.id,
      group:people.length>1,participants:people});
    const turn={controller:new AbortController()};
    const {messages}=await cascade.dialogInput(turn,{userId:'20',name:'Sam',text});
    let speech='';
    await cascade.streamDialog(messages,turn,delta=>speech+=delta);
    return speech;
  }
  const question='Was ist mein Lieblingsgetränk?';
  assert.match(await reply(question,[sam]),/Ingwertee/);
  await assert.rejects(brain.retrieve({scope:'10:20',users:['20','30'],query:question}),e=>e.status===403);
  assert.match(await reply(question,[sam,guest]),/weiß ich.*nicht/);
  assert.match(await reply(question,[sam]),/Ingwertee/);
  assert.doesNotMatch(await reply('Wie geht es dir?',[sam]),/Ingwertee/);
  console.log('PASS Brain solo, denied group, solo again and unrelated question');
  const times=[];
  for(let i=0;i<32;i++){
    const t=performance.now();
    assert.match(await reply(question,[sam]),/Ingwertee/);
    times.push(performance.now()-t);
  }
  times.sort((a,b)=>a-b);
  console.log('Cascade + local Brain + loopback model, ms', {n:times.length,
    median:((times[15]+times[16])/2).toFixed(2),p95:times[30].toFixed(2)});

  const dialog=new IntegrationDialog({cascade});
  let asks=0;
  const propose=text=>proposeAction({text,allowed:['poll'],ask:args=>{asks++;return dialog.ask(args)},now:Date.now()});
  const poll=await propose('Kiku, mach bitte eine Umfrage: Köln oder Bonn?');
  assert.ok(asks>0);
  assert.deepEqual(poll?.answers,['Köln','Bonn']);
  assert.equal(await propose('Erstelle keine Umfrage: Köln oder Bonn'),null);
  const ask=async (text,tools)=>{
    const res=await fetch(url,{method:'POST',headers:{authorization:'Bearer '+key,'content-type':'application/json'},
      body:JSON.stringify({messages:[{role:'user',content:text}],tools:tools.map(name=>({type:'function',function:{name}}))})});
    return (await res.json()).choices[0].message;
  };
  const msg=await ask('Erstelle eine Umfrage: Tee oder Kaffee?',['poll']);
  assert.equal(msg.tool_calls[0].function.name,'poll');
  assert.deepEqual(JSON.parse(msg.tool_calls[0].function.arguments).options,['Tee','Kaffee']);
  assert.equal((await ask('Erstelle eine Umfrage: Tee oder Kaffee?',['join'])).tool_calls,undefined);
  assert.equal((await fetch(url,{method:'POST',body:'{}'})).status,403);
  console.log('PASS proposal parser, negation, function arguments, denied tool and missing key');
  if(process.platform==='win32'){
    const pid=children.at(-1).pid;
    // A Windows virtual environment may have a small launcher plus the actual interpreter.
    const measure='$ids=@('+pid+') + @(Get-CimInstance Win32_Process -Filter "ParentProcessId='+pid+'" | Select-Object -ExpandProperty ProcessId); (Get-Process -Id $ids | Measure-Object WorkingSet64 -Sum).Sum';
    const rss=execFileSync('powershell.exe',['-NoProfile','-Command',measure],
      {env,encoding:'utf8',windowsHide:true});
    console.log('Model server working set in MiB', (Number(rss.trim())/1048576).toFixed(1));
  }
  cascade.close();dialog.close();
}finally{
  await Promise.all(children.map(async child=>{
    if(child.exitCode!==null||child.signalCode!==null||!child.pid)return;
    const stopped=once(child,'exit');
    child.kill();
    await stopped;
  }));
  rmSync(work,{force:true,recursive:true,maxRetries:3});
}
