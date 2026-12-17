// Isolated installer check. The fixture never logs into Discord or starts a microphone.
import {spawn,execFileSync} from 'node:child_process';
import {mkdtempSync,readFileSync,writeFileSync,mkdirSync,existsSync,renameSync,readdirSync,realpathSync} from 'node:fs';
import {DatabaseSync} from 'node:sqlite';
import {tmpdir} from 'node:os';
import {resolve,join} from 'node:path';
import {createServer} from 'node:net';
import {once} from 'node:events';
import {setTimeout as delay} from 'node:timers/promises';
import {randomBytes} from 'node:crypto';
import assert from 'node:assert/strict';
import {safeEnv} from '../config.mjs';
import {verifyProfile} from '../studio-profile.mjs';

const exe=resolve(process.argv[2]);
const base=mkdtempSync(join(tmpdir(),'KikuSetup-'));
const dir=join(base,'Test installation');
const file=path=>join(dir,path);
const install=(root,...options)=>execFileSync(exe,['--dir',root,'--no-start','--quiet','--no-shortcut',...options],
  {windowsHide:true,timeout:600000,stdio:'inherit'});
install(dir);
const version=JSON.parse(readFileSync(file('package.json'),'utf8')).version;
const marker=file('setup/installed-package.txt');
const gateway=file('bot/target/release/kiku-bot.exe');
for(const name of ['control/target/debug/kiku-studio.exe','Brain_Cascade_Starter/target/release/brain-cascade.exe','setup/tools.json',
  'setup/studio-update.mjs','setup/studio-profile.mjs'])
  assert.ok(existsSync(file(name)),name);
assert.ok(existsSync(gateway));
assert.equal(readFileSync(marker,'utf8'),version);
assert.ok(!existsSync(file('.git')));
assert.ok(!existsSync(file('control/src')));
assert.ok(!existsSync(file('bot/src')));
assert.deepEqual(readFileSync(file('.env')),readFileSync(file('.env.example')));
console.log('PASS fresh install',version);
writeFileSync(file('.env'),'KIKU_INSTALL_TEST=yes\n');
mkdirSync(file('data'),{recursive:true});
writeFileSync(file('data/state.txt'),'retained');
const tasks=file('data/companion-studio/conversation-tasks.json');
mkdirSync(file('data/companion-studio'),{recursive:true});
const previousTasks={tools:false,brain:false,brainModel:{provider:'9router',model:'fixture',thinking:'off'},
  toolsModel:{provider:'local',model:'dialog-qwen35-4b-q6'}};
writeFileSync(tasks,JSON.stringify(previousTasks));
writeFileSync(file('data/companion-studio/conversation-api.json'),JSON.stringify({provider:'9router',model:'test-only'}));
writeFileSync(marker,'0.1.0');
renameSync(gateway,gateway+'.fixture');
const updater=file('setup/studio-update.mjs');
renameSync(updater,updater+'.fixture');
install(dir,'--update');
assert.equal(readFileSync(file('.env'),'utf8'),'KIKU_INSTALL_TEST=yes\n');
assert.equal(readFileSync(file('data/state.txt'),'utf8'),'retained');
assert.deepEqual(JSON.parse(readFileSync(tasks,'utf8')),previousTasks);
assert.equal(readFileSync(marker,'utf8'),version);
assert.ok(existsSync(gateway));
assert.deepEqual(readFileSync(updater),readFileSync(updater+'.fixture'));
console.log('PASS upgrade, settings, data, restored gateway and updater');

const source=join(base,'Fixture checkout'),migrated=join(base,'Migrated Studio');
const dbName='data/companion-studio/studio.sqlite';
const weights='Brain_Cascade_Starter/models';
const engine='Brain_Cascade_Starter/target/release/brain-cascade.exe';
for(const name of ['data/companion-studio',weights,'Brain_Cascade_Starter/target/release','setup','.git']){
  mkdirSync(join(source,name),{recursive:true});
}
writeFileSync(join(source,'.env'),'KIKU_INSTALL_TEST=migrated\n');
writeFileSync(join(source,weights,'test.gguf'),'model fixture');
writeFileSync(join(source,engine),'outdated binary');
writeFileSync(join(source,'setup/studio-update.mjs'),'outdated updater');
const db=new DatabaseSync(join(source,dbName));
try{
  db.exec("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0; CREATE TABLE memories(status TEXT); INSERT INTO memories VALUES('review'),('active');");
  install(migrated,'--migrate-from',source);
}finally{db.close();}
function checkMigration(rows){
  assert.equal(readFileSync(join(migrated,'.env'),'utf8'),'KIKU_INSTALL_TEST=migrated\n');
  assert.deepEqual(readFileSync(join(migrated,engine)),readFileSync(file(engine)));
  assert.deepEqual(readFileSync(join(migrated,'setup/studio-update.mjs')),readFileSync(updater));
  assert.equal(realpathSync(join(migrated,weights)),realpathSync(join(source,weights)));
  const active=new DatabaseSync(join(migrated,dbName));
  try{
    assert.equal(active.prepare('SELECT count(*) n FROM memories').get().n,rows);
    assert.equal(active.prepare("SELECT count(*) n FROM memories WHERE status='review'").get().n,1);
    if(rows===2)active.exec("INSERT INTO memories VALUES('active')");
  }finally{active.close();}
}
checkMigration(2);
writeFileSync(join(migrated,'setup/installed-package.txt'),'0.1.0');
install(migrated,'--update');
checkMigration(3);
const snapshots=join(migrated,'data/studio-snapshots');
assert.equal(readdirSync(snapshots).length,2);
for(const name of readdirSync(snapshots))await verifyProfile(join(snapshots,name));
console.log('PASS migration, WAL, model junction, independent upgrades, both verified snapshots');
if(process.argv.includes('--profiles-only'))process.exit(0);
renameSync(gateway,gateway+'.offline');
const portProbe=createServer().listen(0,'127.0.0.1');
await once(portProbe,'listening');
const port=portProbe.address().port;
await new Promise(r=>portProbe.close(r));
const session=randomBytes(16).toString('hex');
// Supply a deterministic catalog without contacting a user's gateway.
const fixture=file('task-catalog-fixture.mjs');
writeFileSync(fixture,`
  const original=globalThis.fetch;
  globalThis.fetch=(url,...args)=>{
    if(String(url)==='http://127.0.0.1:20128/v1/models')
      return Response.json({data:['a','b','c'].map(id=>({id:'demo/'+id}))});
    if(String(url)==='http://127.0.0.1:20128/v1/chat/completions'){
      const body=JSON.parse(args[0].body);
      if(body.stream!==true || body.messages.length!==1 || body.messages[0].role!=='user')throw Error('Unexpected probe');
      if(body.model==='demo/c')return new Response('limited',{status:429});
      return Response.json({choices:[{finish_reason:'stop',message:{content:'OK'}}]});
    }
    if(String(url).startsWith('http://127.0.0.1:20128/'))throw Error('Unexpected generation');
    return original(url,...args);
  };
`);
const child=spawn(process.execPath,['--import','./task-catalog-fixture.mjs','setup/studio-host.mjs'],{cwd:dir,windowsHide:true,
  env:{...safeEnv(),KIKU_LOCAL_HOST:'1',KIKU_EXTRACT_KEY:randomBytes(32).toString('hex'),HARU_CONTROL_PORT:String(port),KIKU_STUDIO_SESSION:session,
    KIKU_STUDIO_PARENT:String(process.pid)},stdio:['ignore','ignore','inherit']});
try {
  let ready=false;
  for(let i=0;i<80&&child.exitCode===null;i++){
    await delay(250);
    const token=file('data/companion-studio/control-token');
    if(!existsSync(token))continue;
    const url='http://127.0.0.1:'+port+'/api/discord';
    const headers={'authorization':'Bearer '+readFileSync(token,'utf8').trim(),'x-kiku-session':session,'content-type':'application/json'};
    const state=await fetch(url,{headers}).then(r=>r.json()).catch(()=>null);
    if(!state?.owned||!state.ready)continue;
    assert.equal(state.localOnly,true);
    const api='http://127.0.0.1:'+port+'/api/';
    const get=async()=> (await (await fetch(api+'models',{headers})).json()).routing;
    const initial=await get();
    assert.equal(initial.tools,true);
    assert.equal(initial.brain,true);
    assert.equal(initial.dedicated.tools.model,previousTasks.toolsModel.model);
    assert.match(initial.dedicated.tools.issue,/install/i);
    assert.equal(initial.dedicated.brain.model,previousTasks.brainModel.model);
    assert.equal(initial.dedicated.brain.thinking,'off');
    assert.equal(initial.target.label,'9Router · test-only');
    for(const role of ['brain','tools']){
      const response=await fetch(api+'conversation',{method:'POST',headers,
        body:JSON.stringify({action:'route',role,enabled:true,modelKey:initial.target.key})});
      assert.equal((await response.json()).ok,true);
      const updated=await get();
      assert.equal(updated[role],true);
      assert.equal(updated.dedicated[role],null);
      if(role==='brain')assert.equal(updated.dedicated.tools.model,previousTasks.toolsModel.model);
      assert.equal(JSON.parse(readFileSync(tasks,'utf8'))[role],true);
    }
    console.log('PASS upgraded task settings and authenticated model switches without provider calls');
    const choose=async(body)=>(await fetch(api+'conversation',{method:'POST',headers,body:JSON.stringify({provider:'9router',...body})})).json();
    assert.ok((await choose({action:'fetch'})).ok);
    const beforeLatency=await get();
    let probe=await choose({action:'latency-start',query:'demo/',free:false,count:3});
    assert.ok(probe.ok);
    for(let i=0;probe.running && i<30;i++){
      await delay(50);
      probe=await choose({action:'latency-poll',id:probe.id});
    }
    assert.equal(probe.running,false);
    assert.equal(probe.rows.filter(row=>row.totalMs>0).length,2);
    assert.equal(probe.rows.find(row=>row.model==='demo/c').error,'HTTP 429');
    assert.deepEqual(await get(),beforeLatency);
    console.log('PASS isolated latency test, rate limit and unchanged assignments');
    const apply=(model,...tasks)=>choose({action:'apply',model,tasks,thinking:'auto'});
    assert.equal((await apply('demo/a')).ok,false);
    assert.ok((await apply('demo/a','brain')).ok);
    assert.equal((await get()).target.label,initial.target.label);
    assert.equal((await get()).dedicated.brain.model,'demo/a');
    assert.equal((await get()).dedicated.tools,null);
    assert.ok((await apply('demo/b','tools','brain')).ok);
    assert.equal((await get()).target.label,initial.target.label);
    assert.equal((await get()).dedicated.tools.model,'demo/b');
    assert.ok((await apply('demo/c','dialog','brain','tools')).ok);
    assert.equal((await get()).target.label,'9Router · demo/c');
    assert.deepEqual((await get()).dedicated,{brain:null,tools:null});
    assert.ok((await apply('demo/b','dialog')).ok);
    assert.ok((await apply('demo/a','brain')).ok);
    const distinct=await get();
    assert.equal(distinct.target.label,'9Router · demo/b');
    assert.equal(distinct.dedicated.brain.model,'demo/a');
    assert.equal(distinct.dedicated.tools.model,'demo/c');
    console.log('PASS isolated Brain change, shared assignments and three independent API routes');
    const stopped=await fetch(url+'/stop',{method:'POST',headers,body:JSON.stringify({session})});
    assert.ok(stopped.ok);
    ready=true;
    break;
  }
  assert.ok(ready);
  if(child.exitCode===null)await once(child,'exit',{signal:AbortSignal.timeout(10000)});
  assert.equal(child.exitCode,0);
  console.log('PASS microphone host starts independently without Discord gateway');
} finally {
  if(child.exitCode===null)child.kill();
  renameSync(gateway+'.offline',gateway);
}
