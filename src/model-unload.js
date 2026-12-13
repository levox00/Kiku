import { execFile } from 'node:child_process';
import { connect } from 'node:net';
import { promisify } from 'node:util';
import { join } from 'node:path';
import { readFileSync } from 'node:fs';

const execFileAsync = promisify(execFile);

// Only an explicitly registered, identity-checked process may be stopped by
// the PowerShell helper. A listening unregistered server is reported, not killed.
async function unloadRegistered(root) {
  if (process.platform !== 'win32') return {unloaded:[],warnings:['Cascade model process control is only available on Windows.']};
  const {stdout} = await execFileAsync('powershell.exe', ['-NoProfile','-NonInteractive','-ExecutionPolicy','Bypass','-File',join(root,'setup','unload-cascade-models.ps1'),'-ProjectRoot',root], {windowsHide:true,timeout:15000,maxBuffer:65536});
  return JSON.parse(stdout.trim());
}
function portOpen(port) {
  return new Promise(resolve => {
    const socket = connect({host:'127.0.0.1',port});
    const finish = value => { socket.destroy(); resolve(value); };
    socket.setTimeout(300,()=>finish(false)); socket.once('connect',()=>finish(true)); socket.once('error',()=>finish(false));
  });
}

export function cascadeServerPorts(root) {
  let cfg={};try { cfg=JSON.parse(readFileSync(join(root,'Brain_Cascade_Starter','config','default.json'),'utf8')); } catch {}
  const valid=(value,fallback)=>Number.isInteger(Number(value))&&Number(value)>0&&Number(value)<65536?Number(value):fallback;
  return [[valid(cfg.dialog?.port,8081),'Dialog'],[valid(cfg.brain?.port,8082),'Brain']];
}

export function createModelUnloader({root,manager,live,cascade,changes,tts,asr,textModels,embedding,previewActive=()=>false,blocked=()=>false,unloadServers=unloadRegistered,probePort=portOpen}) {
  let state = {running:false,done:false,message:'',warnings:[],unloaded:[]};
  const status = () => ({...state,warnings:[...state.warnings],unloaded:[...state.unloaded]});
  async function run() {
    const warnings=[], unloaded=[];
    try {
      const session = live?.lease?.current;
      if (session?.setupPending) throw new Error('Call is still connecting. Try again when it has finished.');
      if (manager.switching) throw new Error('A model switch is in progress. Try again when it finishes.');
      if (session?.pipeline === 'cascade') {
        cascade?.cancelAll?.();
        if (cascade && !changes) cascade.dead = true;
        warnings.push(changes?'Call connected. Resume models in Loaded models.':'The call stays connected; the cascade is paused until a new call.');
      }
      if (asr?.pause) {
        try {
          const result = await asr.pause();
          if (result?.stopped) unloaded.push('ASR workers');
          if (result?.unconfirmed) warnings.push('Some ASR workers did not confirm termination.');
        } catch(e) { warnings.push(`ASR workers: ${e.message}`); }
      }
      if (manager.client) {
        if (previewActive()) warnings.push('A model is in use by a voice preview. End the preview and retry.');
        else {
          try {
            const worker = manager.client.p;
            if (session && !session.closed && session.pipeline !== 'cascade') {
              if (!live.pauseModel) throw new Error('The active call cannot safely pause its model.');
              await live.pauseModel(async () => { await manager.unload(); });
              warnings.push('The call stays connected; its speech model is paused until a model is loaded again.');
            } else await manager.unload();
            if (worker && worker.exitCode == null && worker.signalCode == null) warnings.push('Speech worker termination could not be confirmed.');
            else unloaded.push('speech model');
            if (manager.lastUnload?.released === false) warnings.push('VRAM release could not be confirmed; other GPU applications may still be using memory.');
          } catch (e) { warnings.push(`Speech model: ${e.message}`); }
        }
      }
      if (tts?.worker) { tts.stopWorker(); unloaded.push('TTS worker'); }
      if (embedding?.worker) { embedding.stop(); unloaded.push('Embedding worker'); }
      if (textModels?.unloadAll) { const result=await textModels.unloadAll(); unloaded.push(...result.unloaded); warnings.push(...result.warnings); }
      try {
        const result=await unloadServers(root);
        unloaded.push(...(Array.isArray(result.unloaded)?result.unloaded:[]));
        warnings.push(...(Array.isArray(result.warnings)?result.warnings:[]));
      } catch (e) { warnings.push(`Cascade model registry: ${e.message}`); }
      for (const [port,label] of cascadeServerPorts(root)) {
        if (await probePort(port)) warnings.push(`${label} server is still running and could not be verified as app-managed; it was not stopped.`);
      }
      state = {running:false,done:true,message:warnings.length?'Unload finished with notices.':unloaded.length?'App-managed models unloaded.':'No app-managed models were loaded.',warnings,unloaded};
    } catch (e) { state = {running:false,done:true,message:'Could not unload models.',warnings:[...warnings,e.message],unloaded}; }
  }
  return {status,start(){
    if (blocked()) throw new Error('Wait until the voice test finishes.');
    if (state.running) throw new Error('Model unload is already in progress.');
    state={running:true,done:false,message:'Unloading models…',warnings:[],unloaded:[]};
    const s=live?.lease?.current;
    if(changes && s?.pipeline==='cascade'){
      void changes.change(s,['asr','dialog','tts'],run,true).catch(e=>{
        state={running:false,done:true,message:'Call model operation stopped.',warnings:[e.message],unloaded:[]};
      });
    }else void run();
    return {ok:true,started:true};
  }};
}
