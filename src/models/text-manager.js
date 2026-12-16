import {spawn, execFile} from 'node:child_process';
import {promisify} from 'node:util';
import {existsSync, readFileSync, statSync, mkdirSync, writeFileSync} from 'node:fs';
import {dirname,join} from 'node:path';
import {constants as osConstants,setPriority} from 'node:os';
import {setTimeout as delay} from 'node:timers/promises';
import {DEFAULT_DIALOG_ID,TEXT_MODELS} from './text-catalog.js';

// The standalone memory planner estimates the main context only.
const MTP_VRAM_ALLOWANCE_MIB = 256;
const MTP_ARGS = ['--spec-type','draft-mtp','--spec-draft-n-max','2'];

// Owns only child processes started by this instance. Never kills a server
// already listening on a port; the user may be running it for another app.
export class TextModels {
  constructor({root,manager,spawnImpl=spawn,fetchImpl=fetch,log=()=>{},backend='auto',probeImpl=promisify(execFile),dialogOptions={}}){
    Object.assign(this,{root,manager,spawnImpl,fetchImpl,log,backend,probeImpl});
    this.dialogOptions={gpuLayers:99,...dialogOptions};
    this.running=new Map();
    this.statePath=join(manager.dataDir,'cascade-text-models.json');
    try{
      const saved=JSON.parse(readFileSync(this.statePath,'utf8'));
      if(saved&&typeof saved==='object'&&!Array.isArray(saved))this.selection=saved;
    }catch{}
    if(!this.selection){
      const brain=this.spec('brain-qwen35-2b-q6');
      this.selection=this.installed(brain)?{brain:brain.id}:{};
    }
  }
  // A fresh Studio can download its first model after this manager starts.
  // A missing model must not block an existing external dialogue server.
  get selected(){
    if(!this.selection.dialog){
      for(const id of [DEFAULT_DIALOG_ID,'dialog-qwen35-4b-q6']){
        if(this.installed(this.spec(id))){this.selection.dialog=id;break;}
      }
    }
    return this.selection;
  }
  spec(id){return TEXT_MODELS.find(m=>m.id===id);}
  cpuOnlyRuntime(){
    const dir=dirname(this.runtimePath('cpu'));
    // The pinned CPU installer marks its own runtime. Replacing it with
    // the CUDA distribution must restore automatic GPU handling.
    return existsSync(join(dir,'kiku-cpu-runtime'))&&!existsSync(join(dir,'ggml-cuda.dll'));
  }
  defaultBackend(){
    return this.backend==='auto'&&this.cpuOnlyRuntime()?'cpu':this.backend;
  }
  backendFor(model,base=this.defaultBackend()){return base==='auto'&&model.preferredBackend?model.preferredBackend:base;}
  runtimePath(backend=this.backend){
    return join(this.root,'vendor',backend==='vulkan'?'llama.cpp-vulkan-b13075':'llama.cpp','llama-server.exe');
  }
  async validateBackend(backend){return (await this.inspectBackend(backend)).exe;}
  async inspectBackend(backend){
    if(!['auto','cpu','cuda','vulkan'].includes(backend))throw new Error('Choose Auto, CPU, CUDA or Vulkan.');
    const exe=this.runtimePath(backend);
    if(!existsSync(exe)){
      if(backend==='vulkan')throw new Error('Vulkan dialog runtime is not installed. Run setup/install-llama-vulkan.ps1.');
      if(backend==='cuda')throw new Error('CUDA dialog runtime is not installed. Install the CUDA llama.cpp build in vendor/llama.cpp.');
      throw new Error('The local dialog runtime is not installed. Run setup/install-nerve-dialog.ps1.');
    }
    if(backend!=='cuda'&&backend!=='vulkan')return {exe,device:null,free:null};
    const device=backend==='cuda'?'CUDA0':'Vulkan0';
    let output;
    try{output=await this.probeImpl(exe,['--list-devices'],{timeout:10000,windowsHide:true});}
    catch{throw new Error(`Could not check the ${backend} dialog runtime.`);}
    const devices=`${output.stdout??''}\n${output.stderr??''}`;
    if(!new RegExp(`\\b${device}\\b`,'i').test(devices))throw new Error(`No ${backend} device is available in this runtime.`);
    const line=devices.split(/\r?\n/).find(value=>value.trimStart().startsWith(device+':'));
    const memory=line?.match(/(\d+) MiB free\)\s*$/);
    return {exe,device,free:memory?Number(memory[1]):null};
  }
  async supportsCpuMtp(exe){
    try{
      const {stdout,stderr}=await this.probeImpl(exe,['--help'],{timeout:10000,windowsHide:true});
      const help=(stdout??'')+'\n'+(stderr??'');
      return ['draft-mtp','--spec-draft-n-max','--spec-draft-ngl','--poll-draft'].every(flag=>help.includes(flag));
    }catch{return false;}
  }
  async dialogFits(model,runtime,args,extraMiB=0){
    const reserve=(this.manager.vramReserveMb??512)+extraMiB;
    const free=runtime.free ?? (await this.manager.gpuProbe())?.free;
    if(!Number.isFinite(free))return false;
    if(free>=model.vramEstimateMb+reserve)return true;
    if(!runtime.device||runtime.free===null||this.dialogOptions.gpuLayers===99)return false;
    const planner=join(dirname(runtime.exe),'llama-fit-params.exe');
    if(!existsSync(planner))return false;
    try{
      const {stdout}=await this.probeImpl(planner,[...args,'--fit-print','on'],{timeout:10000,windowsHide:true});
      const line=stdout?.match(new RegExp(`^${runtime.device}\\s+(\\d+)\\s+(\\d+)\\s+(\\d+)\\s*$`,'m'));
      if(!line)return false;
      const estimate=line.slice(1).map(Number).reduce((sum,value)=>sum+value,0);
      // llama-fit-params truncates each of the three buffers to whole MiB.
      return Number.isSafeInteger(estimate)&&estimate>0&&free>=estimate+3+reserve;
    }catch{return false;}
  }
  port(role){return role==='task-tools'?8096:role==='task-brain'?8095:role==='brain'?8082:8081;}
  path(m){
    const current=join(this.manager.dirFor(m),m.files[0].name);
    if(existsSync(current))return current;
    if(m.id==='brain-qwen35-2b-q8-unsloth'){
      const existing=join(this.root,'Brain_Cascade_Starter','models','brain',m.files[0].name);
      if(existsSync(existing))return existing;
    }
    if(m.id==='dialog-qwen35-heretic'){
      const existing=join(this.root,'Brain_Cascade_Starter','models','dialog',m.files[0].name);
      if(existsSync(existing))return existing;
    }
    return current;
  }
  installed(m){try{return statSync(this.path(m)).size===m.files[0].size;}catch{return false;}}
  list(bench={}){
    const selected=this.selected,base=this.defaultBackend();
    // Auto and CPU share a binary. Vulkan has a separate installation.
    // Keep device probing on load, never during the UI's periodic refresh.
    const runtimeReady=existsSync(this.runtimePath(base))&&!(base==='cuda'&&this.cpuOnlyRuntime());
    return TEXT_MODELS.map(m=>({...m,files:undefined,path:this.path(m),installed:this.installed(m),
      runtimeReady,
      vramEstimateMb:this.backendFor(m,base)==='cpu'?0:m.vramEstimateMb,
      active:selected[m.role]===m.id,loaded:this.running.get(m.role)?.id===m.id,benchmark:bench[m.id]??null}));
  }
  async healthy(port){try{return !!(await this.fetchImpl(`http://127.0.0.1:${port}/health`,{signal:AbortSignal.timeout(600)})).ok;}catch{return false;}}
  // Additional CPU workers never change the normal dialog or Brain selection.
  async load(id,slot){
    if(slot!==undefined && !['task-brain','task-tools'].includes(slot))throw Error('Unknown task worker.');
    const m=this.spec(id);if(!m)throw new Error('Unknown text model.');
    if(!this.installed(m))throw new Error('Download this model first.');
    const role=slot??m.role,port=this.port(role),old=this.running.get(role);
    const backend=slot?'cpu':this.backendFor(m);
    let runtime=await this.inspectBackend(backend);
    if(old?.id===id&&old.process.exitCode===null&&await this.healthy(port))return {loaded:true};
    if(old){
      await this.unload(role);
      if(role==='dialog'&&runtime.device)runtime=await this.inspectBackend(backend);
    }
    if(await this.healthy(port))throw new Error(`Port ${port} is already used by an external server; stop it yourself before switching.`);
    const isDialog=role==='dialog';
    const cpuDialog=isDialog&&backend==='cpu';
    const args=['-m',this.path(m),'-c','8192','-np','1','-ngl',String(isDialog&&!cpuDialog?this.dialogOptions.gpuLayers:0),'-t',isDialog?(cpuDialog?'2':'6'):'4'];
    if(cpuDialog||slot)args.push('--device','none','-tb','4','--poll','0');
    if(isDialog&&runtime.device)args.push('--device',runtime.device);
    if(isDialog&&this.manager.client)throw new Error('Unload the active speech-to-speech model before loading the dialog model.');
    const qwenMtp=this.dialogOptions.multiTokenPrediction===true && id==='dialog-qwen35-4b-q6';
    if(cpuDialog&&qwenMtp){
      if(await this.supportsCpuMtp(runtime.exe))args.push(...MTP_ARGS,'--spec-draft-ngl','0','--poll-draft','0');
      else this.log('[Dialog] This CPU runtime does not advertise multi-token prediction. Using standard decoding.');
    }
    if(isDialog&&!cpuDialog){
      const wantsMtp=qwenMtp && runtime.device==='CUDA0' && this.dialogOptions.gpuLayers===26;
      if(wantsMtp && await this.dialogFits(m,runtime,args,MTP_VRAM_ALLOWANCE_MIB)){
        args.push(...MTP_ARGS);
      }else{
        if(!await this.dialogFits(m,runtime,args))throw new Error('Not enough confirmed free VRAM for this dialog model and reserve.');
        if(wantsMtp)this.log('[Dialog] VRAM available for standard decoding. Using that profile.');
      }
    }
    args.push('--host','127.0.0.1','--port',String(port),'--sleep-idle-seconds','300');
    const child=this.spawnImpl(runtime.exe,args,{cwd:this.root,windowsHide:true,stdio:['ignore','ignore','pipe'],shell:false});
    if(cpuDialog&&child.pid){
      try{setPriority(child.pid,osConstants.priority.PRIORITY_BELOW_NORMAL);}
      catch{this.log('[Dialog] Could not lower the CPU dialog process priority.');}
    }
    let error=null,tail='';child.once('error',e=>{error=e;});child.stderr?.on('data',buf=>{tail=(tail+String(buf)).slice(-600);});
    // Record the launch choice. A later settings change does not move a live worker.
    const device=!isDialog||cpuDialog||Number(this.dialogOptions.gpuLayers)===0?'cpu':backend;
    const record={id,process:child,device};this.running.set(role,record);
    child.once('exit',()=>{if(this.running.get(role)===record)this.running.delete(role);});
    const until=Date.now()+120000;
    try{
      while(Date.now()<until){if(error)throw error;if(child.exitCode!==null||child.signalCode!==null)throw new Error(`llama.cpp stopped during startup. ${tail.slice(-200)}`);if(await this.healthy(port)){if(slot)return {loaded:true,id,role};this.selected[role]=id;mkdirSync(this.manager.dataDir,{recursive:true});writeFileSync(this.statePath,JSON.stringify(this.selected,null,2));return {loaded:true,id,role};}await delay(400);}
      throw new Error('llama.cpp did not become ready in time.');
    }catch(e){try{child.kill();}catch{}if(this.running.get(role)===record)this.running.delete(role);throw e;}
  }
  async unload(role){
    const rec=this.running.get(role);if(!rec)return false;
    const child=rec.process;if(child.exitCode===null&&child.signalCode===null){
      const exit=new Promise(resolve=>{let done=false;const finish=()=>{if(!done){done=true;resolve();}};child.once('exit',finish);setTimeout(finish,5000).unref?.();});
      child.kill();await exit;
      if(child.exitCode===null&&child.signalCode===null)throw new Error(`${role} did not confirm shutdown.`);
    }
    if(this.running.get(role)===rec)this.running.delete(role);return true;
  }
  async unloadAll(){const unloaded=[],warnings=[];for(const role of ['dialog','brain','task-brain','task-tools'])try{if(await this.unload(role))unloaded.push(role);}catch(e){warnings.push(e.message);}return {unloaded,warnings};}
  async benchmark(id){
    const m=this.spec(id),rec=m&&this.running.get(m.role);if(!rec||rec.id!==id)throw new Error('Load this text model before benchmarking.');
    const start=Date.now();const res=await this.fetchImpl(`http://127.0.0.1:${this.port(m.role)}/v1/chat/completions`,{method:'POST',headers:{'content-type':'application/json'},body:JSON.stringify({model:'local',messages:[{role:'user',content:'Reply with one short sentence about the weather.'}],max_tokens:64,temperature:0,stream:false,chat_template_kwargs:{enable_thinking:false}}),signal:AbortSignal.timeout(120000)});
    if(!res.ok)throw new Error(`Text benchmark returned HTTP ${res.status}.`);
    const data=await res.json(),seconds=(Date.now()-start)/1000,tokens=Number(data?.usage?.completion_tokens)||0;
    if(!String(data?.choices?.[0]?.message?.content??'').trim())throw new Error('Text benchmark returned no answer.');
    const result={wallSec:seconds,completionTokens:tokens,tokensPerSecond:tokens&&seconds?tokens/seconds:null,measuredAt:new Date().toISOString()};
    const all=await this.manager.benchmarks();all[id]=result;writeFileSync(this.manager.benchFile,JSON.stringify(all,null,2));return result;
  }
}
