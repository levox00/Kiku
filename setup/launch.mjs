import { spawn, spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { resolve } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import { existsSync, readFileSync, readdirSync } from 'node:fs';
import { loadConfig, loadTools, safeEnv } from './config.mjs';
import { acquireLauncherLock, takeStudioSession, studioHostEnv, studioMarker, startupStatus, watchStudioParent } from './studio-session.mjs';
import { ModelManager, fmtMb } from '../src/models/manager.js';
import { DEFAULT_S2S_MODEL_ID, migrateS2sModelId, modelById, isUsable } from '../src/models/catalog.js';
import { brainSchemaReady } from './brain-runtime.mjs';
const root=fileURLToPath(new URL('../',import.meta.url));
const dataDir=resolve(root,'data/companion-studio');
const children=new Set();let stopping=false,unlock=null;
const startup=new AbortController();
let session, parent, hostExited=false;
function child(exe,args,env,{hidden=false}={}){
  if(stopping)throw new Error('Startup cancelled.');
  const p=spawn(exe,args,{cwd:root,env,stdio:'inherit',windowsHide:hidden||!!session,shell:false});children.add(p);
  const result=new Promise((ok,bad)=>{p.once('error',bad);p.once('exit',(code,signal)=>ok({code,signal}));});
  result.catch(()=>{});result.finally(()=>children.delete(p)).catch(()=>{});
  return {p,result};
}
function stop(){if(stopping)return;stopping=true;startup.abort();for(const p of children){try{p.kill('SIGTERM');}catch{}}}
process.on('SIGINT',stop);process.on('SIGTERM',stop);
function readState(){
  try{return JSON.parse(readFileSync(resolve(dataDir,'model-state.json'),'utf8'));}catch{return {};}
}
async function ensureModel(t,env,hfToken){
  const state=readState();
  const id=migrateS2sModelId(state.active ?? state.preferred ?? DEFAULT_S2S_MODEL_ID);
  const m=modelById(id);
  if(!m){console.log(`[Models] Saved selection "${String(id).slice(0,64)}" is not in this catalog. The bot will start; use /model to choose a supported model.`);return;}
  if(!isUsable(m)){console.log(`[Models] ${m.label} is not usable here: ${m.support.reason} The bot will start; use /model to choose another model.`);return;}
  const manager=new ModelManager({root,dataDir,exe:process.env.HARU_SPEECH_EXE,device:process.env.HARU_MODEL_DEVICE||'gpu',python:t.python,ffmpeg:t.ffmpeg,hfToken,env,log:console.log});
  if(manager.installed(m)){console.log(`[Models] ${m.label} is installed.`);return;}
  if(m.manualDownload){console.log('[Models] Download this model explicitly in Models or /model. The bot will start without it.');return;}
  const total=(m.files??[]).reduce((n,f)=>n+(f.size??0),0);
  console.log(`[Models] Downloading ${m.label} (${fmtMb(total)}) from Hugging Face. Existing files are reused.`);
  let last=0;
  try{
    await manager.install(m.id,{signal:startup.signal,onProgress:p=>{
      if(p.phase!=='download')return;
      const now=Date.now();if(now-last<2000)return;last=now;
      const pct=Math.round((p.percent??0)*100);
      console.log(`[Models] ${p.file??m.label}: ${pct}% · ${fmtMb(p.received??0)} / ${fmtMb(p.total??total)}${p.speed?` · ${(p.speed/1048576).toFixed(1)} MB/s`:''}`);
    }});
    console.log(`[Models] ${m.label} downloaded and SHA-256 verified.`);
  }catch(e){
    if(stopping)return;
    console.error(`[Models] ${e.message}`);
    console.error('[Models] The bot will start without a loaded model. Use /model in Discord to retry the download or choose another model.');
  }
}
// Only launch against the already migrated shared DB. Never run a migration
// or create an unrelated empty database as a side effect of starting the bot.
async function ensureBrainService(env){
  const base=(process.env.HARU_BRAIN_URL||'http://127.0.0.1:8766').replace(/\/+$/,'');
  const available=async()=>{try{return (await fetch(base+'/health',{signal:AbortSignal.timeout(700)})).ok;}catch{return false;}};
  if(await available())return;
  if(stopping)return;
  if(base!=='http://127.0.0.1:8766'){console.log('[Brain] The configured service is unavailable; start it separately.');return;}
  const exe=resolve(root,'Brain_Cascade_Starter/target/release/brain-cascade.exe');
  const dbPath=resolve(dataDir,'studio.sqlite');
  if(!existsSync(exe)||!existsSync(dbPath)){console.log('[Brain] Service or migrated database missing; start the Brain service after setup.');return;}
  if(process.env.HARU_BRAIN_TOKEN){console.log('[Brain] Token-protected service must already be running.');return;}
  if(!brainSchemaReady(dbPath)){console.log('[Brain] Database migration is incomplete or unreadable; the service was not started.');return;}
  const service=child(exe,[dbPath,'serve','--port','8766'],env,{hidden:true});
  for(let i=0;i<30&&!stopping;i++){if(await available()){console.log('[Brain] Local service is ready.');return;}if(service.p.exitCode!==null)break;await sleep(200);}
  console.log('[Brain] Service did not become ready; the bot will run without it.');
}
function findSpeechExe(){
  if(process.env.HARU_SPEECH_EXE)return process.env.HARU_SPEECH_EXE;
  const vendor=resolve(root,'vendor/speech.cpp-0.12.0');
  if(!existsSync(vendor))return '';
  const stack=[vendor];
  while(stack.length){const dir=stack.pop();for(const e of readdirSync(dir,{withFileTypes:true})){const p=resolve(dir,e.name);if(e.isDirectory())stack.push(p);else if(e.name.toLowerCase()==='speech.exe')return p;}}
  return '';
}
async function main(){
  session=takeStudioSession();
  studioMarker(session,'starting');
  parent=watchStudioParent(session,()=>{if(!stopping)studioMarker(session,'stopping');stop();});
  parent.check();
  if(stopping)return;
  const local=process.env.KIKU_LOCAL_HOST==='1';
  const c=loadConfig(root,{local}),studioEnv=studioHostEnv(root,c.entry,session),t=loadTools(root),env=safeEnv();
  unlock=acquireLauncherLock(root);
  if(process.env.HARU_SPEECH_EXE&&!existsSync(process.env.HARU_SPEECH_EXE))throw new Error('The speech.cpp runtime is missing. Run START.cmd again to restore it.');
  process.env.HARU_SPEECH_EXE=findSpeechExe();
  if(!process.env.HARU_SPEECH_EXE)console.log('[Model] speech.cpp not found yet. START.cmd downloads it; the bot will start without a loaded model.');
  let duplex=false;
  try { const p=JSON.parse(readFileSync(resolve(dataDir,'control-settings.json'),'utf8')); duplex=typeof p.duplex==='boolean'?p.duplex:p.cascadeEnabled===false; } catch {}
  if(duplex&&!local) await ensureModel(t,env,c.hf);
  if(stopping)return;
  await ensureBrainService(env);
  parent.check();
  if(stopping)return;
  // From here the host owns cancellation and can check calls and jobs.
  parent.close();
  const botEnv={...env,DISCORD_TOKEN:c.token,DISCORD_GUILD_ID:c.guild,DISCORD_OPERATOR_IDS:c.operators.join(','),HARU_PYTHON:t.python,HARU_SPEECH_EXE:process.env.HARU_SPEECH_EXE||'',HARU_MODEL_DEVICE:process.env.HARU_MODEL_DEVICE||'gpu',FFMPEG_PATH:t.ffmpeg,FFPROBE_PATH:t.ffprobe,HARU_DATA_DIR:dataDir,HARU_HF_TOKEN:c.hf,HARU_BRAIN_URL:process.env.HARU_BRAIN_URL||'',HARU_BRAIN_TOKEN:process.env.HARU_BRAIN_TOKEN||'',KIKU_VOICE_ENDPOINT:process.env.KIKU_VOICE_ENDPOINT??c.voiceEndpoint,KIKU_VOICE_SENTENCE:process.env.KIKU_VOICE_SENTENCE??c.voiceSentence,KIKU_VOICE_DIALOG_DRAFT:process.env.KIKU_VOICE_DIALOG_DRAFT??c.voiceDialogDraft,KIKU_DIALOG_MTP:process.env.KIKU_DIALOG_MTP??c.dialogMtp,
    KIKU_SOV_OMNI_URL:c.sovOmniUrl,KIKU_SOV_OMNI_KEY:c.sovOmniKey,
    ...c.discordOptions,
    ...c.cascadeOverrides,
    ...studioEnv,
    KIKU_LOCAL_HOST:local?'1':'0',
    KIKU_LOCAL_BRAIN_GUILD:c.localBrainGuild,
    KIKU_NERVE_DRAFT:process.env.KIKU_NERVE_DRAFT??c.nerveDraft,
    KIKU_NEMOTRON_DEVICE:process.env.KIKU_NEMOTRON_DEVICE??c.nemotronDevice,
    KIKU_VOICE_SAVED_CLOCK:process.env.KIKU_VOICE_SAVED_CLOCK??c.voiceSavedClock,
    KIKU_VOICE_DIRECT_MEMORY:process.env.KIKU_VOICE_DIRECT_MEMORY??c.voiceDirectMemory};
  const rustBot=!local&&process.env.KIKU_RUST_BOT==='1';
  let bot;
  if(rustBot){
    const release=resolve(root,'bot/target/release/kiku-bot.exe');
    const debug=resolve(root,'bot/target/debug/kiku-bot.exe');
    const exe=existsSync(release)?release:debug;
    if(!existsSync(exe))throw new Error('The Rust bot is not built. Run cargo build --release --manifest-path bot/Cargo.toml.');
    console.log('[Discord] Starting the Rust bot (KIKU_RUST_BOT=1).');
    bot=child(exe,['run'],botEnv);
  }else{
    console.log(local?'[Studio] Starting microphone mode.':'[Discord] Starting the JavaScript bot. The selected voice architecture controls which models are loaded.');
    bot=child(t.node,[c.entry],botEnv);
  }
  const r=await bot.result;
  hostExited=true;
  if(!stopping&&r.code!==0)throw new Error('Discord bot stopped unexpectedly ('+(r.code??r.signal)+'). See the output above.');
}
try{await main();}catch(e){if(!stopping){
  // The host prints its own specific failure marker. Do not mask it here.
  if(!hostExited)studioMarker(session??(e.studioStatus==='config'),startupStatus(e,unlock?'startup':'config'));
  console.error('[Start]',e.message);process.exitCode=1;
}}finally{
  parent?.close();
  stop();
  for(let i=0;i<40&&children.size;i++)await sleep(250);
  for(const p of children){try{spawnSync('taskkill',['/PID',String(p.pid),'/T','/F'],{stdio:'ignore',windowsHide:true});}catch{try{p.kill('SIGKILL');}catch{}}}
  unlock?.();
}
