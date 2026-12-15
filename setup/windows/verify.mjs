// Isolated installer check. The fixture never logs into Discord or starts a microphone.
import {spawn,execFileSync} from 'node:child_process';
import {mkdtempSync,readFileSync,writeFileSync,mkdirSync,existsSync,renameSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {resolve,join} from 'node:path';
import {createServer} from 'node:net';
import {once} from 'node:events';
import {setTimeout as delay} from 'node:timers/promises';
import {randomBytes} from 'node:crypto';
import assert from 'node:assert/strict';
import {safeEnv} from '../config.mjs';

const exe=resolve(process.argv[2]);
const dir=join(mkdtempSync(join(tmpdir(),'KikuSetup-')),'Test installation');
const file=path=>join(dir,path);
const run=(...options)=>execFileSync(exe,['--dir',dir,'--no-start','--quiet','--no-shortcut',...options],
  {windowsHide:true,timeout:600000,stdio:'inherit'});
run();
const version=JSON.parse(readFileSync(file('package.json'),'utf8')).version;
const marker=file('setup/installed-package.txt');
const gateway=file('bot/target/release/kiku-bot.exe');
for(const name of ['control/target/debug/kiku-studio.exe','Brain_Cascade_Starter/target/release/brain-cascade.exe','setup/tools.json'])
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
writeFileSync(marker,'0.1.0');
renameSync(gateway,gateway+'.fixture');
run('--update');
assert.equal(readFileSync(file('.env'),'utf8'),'KIKU_INSTALL_TEST=yes\n');
assert.equal(readFileSync(file('data/state.txt'),'utf8'),'retained');
assert.equal(readFileSync(marker,'utf8'),version);
assert.ok(existsSync(gateway));
console.log('PASS upgrade, settings, data, restored gateway');
renameSync(gateway,gateway+'.offline');
const portProbe=createServer().listen(0,'127.0.0.1');
await once(portProbe,'listening');
const port=portProbe.address().port;
await new Promise(r=>portProbe.close(r));
const session=randomBytes(16).toString('hex');
const child=spawn(process.execPath,['setup/studio-host.mjs'],{cwd:dir,windowsHide:true,
  env:{...safeEnv(),KIKU_LOCAL_HOST:'1',HARU_CONTROL_PORT:String(port),KIKU_STUDIO_SESSION:session,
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
