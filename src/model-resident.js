import { execFile } from 'node:child_process';
import { promisify } from 'node:util';
const execFileAsync = promisify(execFile);

// WDDM/Vulkan often reports N/A; a missing entry never means zero usage.
export function parseGpuProcesses(stdout) {
  const values = new Map();
  for (const line of String(stdout ?? '').split(/\r?\n/)) {
    const [pidText, mbText] = line.split(',').map(s => s.trim());
    if (!/^\d+$/.test(pidText ?? '')) continue;
    const pid = Number(pidText), mb = /^\d+(?:\.\d+)?$/.test(mbText ?? '') ? Number(mbText) : null;
    if (values.has(pid)) {
      const previous = values.get(pid);
      values.set(pid, previous == null || mb == null ? null : previous + mb);
    } else values.set(pid, mb);
  }
  return values;
}
export async function gpuProcessMemory() {
  try {
    const { stdout } = await execFileAsync('nvidia-smi', ['--query-compute-apps=pid,used_gpu_memory', '--format=csv,noheader,nounits'], { timeout: 900, windowsHide: true, maxBuffer: 131072 });
    return parseGpuProcesses(stdout);
  } catch { return new Map(); }
}
const alive = p => !!p && p.exitCode == null && p.signalCode == null;
const roleOf = (m,id='') => m?.component ? String(m.role ?? '') : m ? 'speech-to-speech' : id.startsWith('asr-') ? 'asr' : id.startsWith('tts-') ? 'tts' : id.startsWith('embedding-') ? 'embedding' : 'speech-to-speech';
const cpu = device => String(device ?? '').toLowerCase().includes('cpu');
async function waitForExit(child, ms = 3000) {
  if (!alive(child)) return true;
  return await new Promise(resolve => {
    let done=false;
    const finish = value => { if(done)return; done=true;clearTimeout(timer);child.off?.('exit',onExit);resolve(value); };
    const onExit = () => finish(true);
    const timer = setTimeout(()=>finish(!alive(child)),ms); timer.unref?.();
    child.once?.('exit',onExit);
  });
}

// Only child handles owned by this host are managed. External ports and other
// programs are never stopped or assigned to a model by inference or filename.
export class ResidentModels {
  constructor({ roster, manager, textModels, tts, asr, embedding, live, cascade, pipeline, busy, reserve, release, changes, gpuProcesses=gpuProcessMemory }) {
    this.changes=changes;
    Object.assign(this,{roster,manager,textModels,tts,asr,embedding,live,cascade,pipeline,busy,reserve,release,gpuProcesses});
    this.job={running:false};
    this.retiring=new Map();
  }
  status() { return {...this.job}; }
  handles(models) {
    const entries = [];
    const rowFor = id => models.find(m => m.id === id);
    const add = (id, processes, device, reason='') => {
      if (!id) return;
      const liveChildren=[...new Set(processes.filter(alive))];
      const row=rowFor(id);
      entries.push({id,label:row?.label ?? (id==='asr-worker'?'Speech recognition worker (model unknown)':id),role:roleOf(row,id),device:device ?? 'unknown',estimateMb:Number.isFinite(row?.vramEstimateMb)?row.vramEstimateMb:null,
        _children:liveChildren,reason});
    };
    if (alive(this.manager?.client?.p)) add(this.manager.activeId,[this.manager.client.p],this.manager.info?.device ?? 'unknown');
    for (const [role,rec] of this.textModels?.running ?? []) {
      if (!alive(rec?.process)) continue;
      if(role==='task-brain'||role==='task-tools'){
        // A task can run the same file as Conversation in its own CPU process.
        const label=role==='task-brain'?'Brain builder':'Discord tools';
        entries.push({id:role+'-'+rec.id,role,label:label+' · '+(rowFor(rec.id)?.label??rec.id),
          device:'cpu',estimateMb:0,_children:[rec.process],reason:''});
      }else add(rec.id,[rec.process],role==='brain'?'cpu':rec.device ?? 'unknown');
    }
    if (this.tts?.workerModel && alive(this.tts?.worker)) add('tts-'+this.tts.workerModel,[this.tts.worker],this.tts.workerDevice ?? 'unknown');
    if (this.tts?.transientWorkerModel && alive(this.tts?.transientWorker)) add('tts-'+this.tts.transientWorkerModel,[this.tts.transientWorker],'cpu');
    const asrChildren=[...this.asr?.speakers?.values?.() ?? []].map(s=>s.child).concat([...this.asr?.retiring ?? []]).filter(alive);
    if(asrChildren.length){const selected=models.find(m=>m.component&&m.role==='asr'&&m.active);add(selected?.id ?? 'asr-worker',asrChildren,this.asr?.backend==='transcribe.cpp'?'cpu':this.asr?.parakeetPool?.device ?? this.asr?.device ?? 'unknown');}
    if(alive(this.embedding?.worker)) add('embedding-e5-small',[this.embedding.worker],'cpu');
    for(const [id,rec] of this.retiring) if(alive(rec.child)) { const existing=entries.find(x=>x.id===id); if(existing) { if(!existing._children.includes(rec.child))existing._children.push(rec.child); existing.reason='Stopping; termination not yet confirmed.'; } else add(id,[rec.child],rec.device,'Stopping; termination not yet confirmed.'); }
    return entries;
  }
  async snapshot() {
    // The active speech API satisfies the voice stage without a local process.
    const catalog=await this.roster(), models=(catalog.models ?? []).concat(catalog.apiVoices ?? []);
    const entries=this.handles(models), usage=await this.gpuProcesses();
    const owners=new Map();
    for(const e of entries)for(const p of e._children)if(Number.isInteger(p.pid)) owners.set(p.pid,(owners.get(p.pid) ?? 0)+1);
    const busy=this.busy() || this.job.running || this.changes?.busy;
    const residents=entries.map(e=>{
      const pids=e._children.map(p=>p.pid);
      const measured=pids.length>0 && pids.every(pid=>Number.isInteger(pid)&&owners.get(pid)===1&&usage.has(pid)&&usage.get(pid)!=null);
      const isCpu=cpu(e.device), memorySource=isCpu?'cpu':measured?'measured':'unknown';
      const memoryMb=isCpu?0:measured?pids.reduce((sum,pid)=>sum+usage.get(pid),0):null;
      const shared=pids.some(pid=>Number.isInteger(pid)&&owners.get(pid)>1);
      return {id:e.id,label:e.label,role:e.role,device:e.device,memoryMb,memorySource,estimateMb:e.estimateMb,
        unloadable:!busy && !e.reason && !shared,reason:e.reason || (shared?'This worker is shared by multiple models.':busy?'Wait for the current operation to finish.':'')};
    });
    const current=this.live?.lease?.current, callActive=!!current&&!current.closed;
    const pipeline=current?.pipeline ?? this.pipeline();
    const roles=pipeline==='cascade'?['asr','dialog','tts']:['speech-to-speech'];
    // The text route shares the voice process and cannot be unloaded separately.
    const sharedLab=models.some(m=>m.active && m.loaded && m.id==='tts-kiku-lab' &&
      m.resources?.labRouting?.dialog==='shared') &&
      models.some(m=>m.active && m.loaded && m.id==='lab-shared-dialog');
    const requirements=roles.filter(role=>role!=='dialog'||!sharedLab).map(role=>{
      const selected=models.filter(m=>roleOf(m)===role&&m.active);
      if(selected.length!==1)return {role,id:null,label:null,state:'missing_selection'};
      const m=selected[0];
      let state;
      if(m.backend==='API' && m.configurationIssue)state='needs_voice';
      else if(!m.installed)state='missing_files';
      else if(m.runtimeReady===false || (role==='asr' && m.runtimeReady!==true && typeof this.asr?.exe==='string' && !this.asr.exe))state='missing_runtime';
      else if(m.support?.status && !['supported','experimental'].includes(m.support.status))state='unsupported';
      else if(m.configurationIssue)state='needs_voice';
      else if(callActive && (current.pausedRoles?.has(role)||(role==='asr'&&this.asr?.paused)||(pipeline==='cascade'&&this.cascade?.dead)||(role==='speech-to-speech'&&current?.modelPaused)))state='paused';
      else if(residents.some(e=>e.id===m.id))state='loaded';
      else if(role==='asr'||role==='tts'||m.backend==='API')state='on_demand';
      else state='not_loaded';
      return {role,id:m.id,label:m.label,state};
    });
    let state='configured';
    if(requirements.some(r=>['missing_selection','missing_files','missing_runtime','unsupported','needs_voice'].includes(r.state)))state='blocked';
    else if(requirements.some(r=>r.state==='paused'))state='paused';
    else if(current?.setupPending)state='warming';
    else if(requirements.some(r=>r.state==='not_loaded'))state=callActive?'blocked':'standby';
    const pausedRoles=callActive?[...(current.pausedRoles??[])]:[];
    return {pipeline,callActive,state,requirements,models:residents,unloadJob:this.status(),
      pausedRoles,canResume:!!this.changes && pausedRoles.length>0 && !busy};
  }
  start(id) {
    if(typeof id!=='string'||!id||id.length>120)throw new Error('Choose a loaded model.');
    return this.begin(id,false);
  }
  resume() { return this.begin(null,true); }
  begin(id,resuming) {
    if(this.job.running||this.busy()||this.changes?.busy)throw new Error('Wait for the current operation to finish.');
    const session=this.live?.lease?.current;
    if(resuming && (!this.changes || !session?.pausedRoles?.size))throw new Error('No call models are paused.');
    this.reserve();
    const job=this.job={running:true,phase:resuming?'resuming':'unloading',id,started:Date.now()};
    Promise.resolve().then(()=>resuming?this.changes.resume(session):this.unload(id,session)).then(result=>Object.assign(job,{running:false,phase:'done',result,finished:Date.now()}))
      .catch(error=>Object.assign(job,{running:false,phase:'error',error:String(error?.message ?? error).slice(0,300),finished:Date.now()}))
      .finally(()=>this.release());
    return this.status();
  }
  async stopAndConfirm(id,child,device,stop) {
    this.retiring.set(id,{child,device});
    child.once?.('exit',()=>{if(this.retiring.get(id)?.child===child)this.retiring.delete(id);});
    stop();
    if(!await waitForExit(child))throw new Error('Worker shutdown could not be confirmed; VRAM release is unknown.');
    this.retiring.delete(id);
  }
  async unload(id,session=this.live?.lease?.current) {
    const models=(await this.roster()).models ?? [];
    const entries=this.handles(models), target=entries.find(e=>e.id===id);
    if(!target)throw new Error('This model is no longer loaded by Kiku. Refresh the list.');
    if(target.reason)throw new Error(target.reason);
    const ids=new Set(target._children.map(p=>p.pid).filter(Number.isInteger));
    if(entries.some(e=>e!==target && e._children.some(p=>target._children.includes(p)||ids.has(p.pid))))throw new Error('This worker is shared by multiple models and cannot be unloaded separately.');
    if(session!==this.live?.lease?.current || session?.closed)throw new Error('Call changed. Refresh Loaded models.');
    const stop=()=>this.stopTarget(id,models,target);
    if(session && this.changes && !target.role.startsWith('task-'))return this.changes.offload(session,target.role,stop);
    return stop();
  }
  async stopTarget(id,models,target) {
    if(this.manager?.client && id===this.manager.activeId) {
      const child=this.manager.client.p;
      if(alive(child)){this.retiring.set(id,{child,device:'unknown'});child.once?.('exit',()=>{if(this.retiring.get(id)?.child===child)this.retiring.delete(id);});}
      await this.manager.unload();
      if(alive(child) && !await waitForExit(child))throw new Error('Speech worker shutdown could not be confirmed; VRAM release is unknown.');
      this.retiring.delete(id);
      return {message:'Speech model unloaded; selection is preserved.'};
    }
    for(const [role,rec] of this.textModels?.running ?? []) if((role.startsWith('task-')?role+'-'+rec.id:rec.id)===id) {
      await this.textModels.unload(role);
      return {message:'Text model unloaded; selection is preserved.'};
    }
    if(this.tts?.worker && id==='tts-'+this.tts.workerModel) {
      const child=this.tts.worker, device=this.tts.workerDevice ?? 'unknown';
      await this.stopAndConfirm(id,child,device,()=>this.tts.stopWorker());
      return {message:'Voice worker unloaded.'};
    }
    if(this.tts?.transientWorker && id==='tts-'+this.tts.transientWorkerModel) {
      const child=this.tts.transientWorker;
      await this.stopAndConfirm(id,child,'cpu',()=>child.kill());
      return {message:'Voice worker unloaded.'};
    }
    if(id==='embedding-e5-small' && this.embedding?.worker) {
      const child=this.embedding.worker;
      await this.stopAndConfirm(id,child,'cpu',()=>this.embedding.stop());
      return {message:'Embedding worker unloaded; it starts again when needed.'};
    }
    if((id==='asr-worker'||models.some(m=>m.id===id&&m.role==='asr'&&m.active)) && (this.asr?.speakers?.size || this.asr?.retiring?.size)) {
      const result=await this.asr.pause();
      if(result?.unconfirmed)throw new Error('Some ASR workers did not confirm shutdown; memory release is unknown.');
      return {message:'Speech recognition workers unloaded.'};
    }
    // Aborting a speaking turn may already have stopped its worker.
    if(target.role==='tts'){
      for(const child of target._children)await this.stopAndConfirm(id,child,target.device,()=>{});
      return {message:'Voice worker unloaded.'};
    }
    throw new Error('This model is no longer loaded by Kiku. Refresh the list.');
  }
}
