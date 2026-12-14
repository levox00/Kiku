import { NEMOTRON_BACKEND } from './nemotron.js';

// Pauses belong to a Discord session. Never carry them into the next call or
// re-create a session to resume an interrupted model.
export class LiveModelChanges {
  constructor({live,cascade,asr,asrModels,tts,textModels,labBackbone,externalDialog=false,sovOmni=false,interrupt=()=>{}}) {
    Object.assign(this,{live,cascade,asr,asrModels,tts,textModels,labBackbone,externalDialog,sovOmni,interrupt});
  }
  get session(){ return this.live.lease.current; }
  check(s) {
    if (!s || s!==this.session || s.closed || s.setupPending)
      throw new Error('Wait for a connected call before changing models.');
  }
  get busy() {
    const s=this.session;
    return !!s && !!(s.closed || s.setupPending || s.swapping);
  }
  async change(s, roles, run, unload=false) {
    this.check(s);
    if (s.swapping) throw new Error('Another model operation is running.');
    const speech=s.pipeline==='cascade';
    const previous=s.state;
    s.swapping=true;
    s.pausedRoles??=new Set();
    const applyPause=()=>{
      if (!speech) return;
      s.modelPaused=s.swapping || s.pausedRoles.size>0;
      this.cascade.pausedByModels=s.modelPaused;
    };
    try {
      s.state=unload?'Unloading model':'Switching model';
      applyPause();
      if (speech) {
        this.interrupt();
        this.cascade.cancelAll();
        s.output?.clear();
        this.cascade.avatar?.reset();
        // No old sentence may re-open a worker after its shutdown.
        let timer;
        try {
          await Promise.race([this.cascade.drain(),new Promise((_,reject)=>{
            timer=setTimeout(()=>reject(new Error('The previous answer is still stopping. Please retry.')),5000);
          })]);
        } finally { clearTimeout(timer); }
        this.check(s);
      }
      if (unload) for (const role of roles) s.pausedRoles.add(role);
      const result=await run();
      this.check(s);
      if (!unload) {
        for (const role of roles) {
          s.pausedRoles.delete(role);
          if (speech) this.cascade.resetFailure(role);
        }
      }
      return result;
    } finally {
      s.swapping=false;
      if (!s.closed && s===this.session) {
        applyPause();
        s.state=speech ? (s.modelPaused?'AI paused · call connected':'Listening (cascade)') : previous;
      }
    }
  }
  async offload(s,role,run) {
    if(!s)return run();
    this.check(s);
    if(role==='speech-to-speech' && s.pipeline==='semi-full-duplex'){
      let result;
      await this.live.pauseModel(async()=>{result=await run();});
      return result;
    }
    if(role!=='asr' && !(s.pipeline==='cascade' && ['dialog','tts'].includes(role)))return run();
    return this.change(s,[role],run,true);
  }
  async selectAsr(s,model) {
    if(model.backend===NEMOTRON_BACKEND && s.mics.size>1)
      throw new Error('Native Nemotron supports one microphone. Choose a multi-speaker recognizer.');
    if(this.sovOmni && model.backend!=='speech.cpp')throw new Error('SOV-Omni needs a speech.cpp recognizer.');
    this.asrModels.validate(model.id);
    return this.change(s,['asr'],async()=>{
      const wasPaused=this.asr.paused;
      let selected=false;
      try {
        const stopped=await this.asr.pause();
        this.check(s);
        if(stopped?.unconfirmed)throw new Error('Some recognition workers are still stopping. Try again.');
        const result=await this.asrModels.load(model.id);
        selected=true;
        return result;
      } finally {
        if(s===this.session && !s.closed && (!wasPaused || selected)){
          if(!this.asr.resume()) {
            s.pausedRoles.add('asr');
            throw new Error('Speech recognition is still stopping. Resume it in Loaded models.');
          }
        }
      }
    });
  }
  async selectDialog(s,id) {
    if(s.pipeline!=='cascade' || this.externalDialog)
      throw new Error('This call does not use a local Cascade conversation model.');
    return this.change(s,['dialog'],async()=>{
      const old=this.textModels.running.get('dialog')?.id;
      try { return await this.textModels.load(id); }
      catch(error) {
        if(old && !s.closed && s===this.session && !this.textModels.running.has('dialog')){
          try { await this.textModels.load(old); }
          catch { s.pausedRoles.add('dialog'); throw new Error('Conversation switch and recovery failed. Load a conversation model to resume.'); }
        }
        throw error;
      }
    });
  }
  async selectVoice(s,run) {
    if(!s || s.pipeline!=='cascade')return run();
    return this.change(s,[],async()=>{
      const result=await run();
      this.check(s);
      if(this.tts.configurationIssue()) s.pausedRoles.add('tts');
      else {
        s.pausedRoles.delete('tts');
        this.cascade.resetFailure('tts');
      }
      return result;
    });
  }
  async resume(s) {
    this.check(s);
    const roles=[...(s.pausedRoles??[])];
    if(!roles.length)throw new Error('No call models are paused.');
    return this.change(s,roles,async()=>{
      if(roles.includes('tts') && this.tts.configurationIssue())throw new Error(this.tts.configurationIssue());
      if ((roles.includes('tts') || roles.includes('dialog')) && this.labBackbone?.supported().length) {
        await this.labBackbone.sync(undefined,true);
        this.check(s);
      }
      if(roles.includes('dialog') && !this.externalDialog && !this.labBackbone?.active('dialog')) {
        const id=this.textModels.selected.dialog;
        if(id)await this.textModels.load(id);
        else if(!await this.textModels.healthy(8081))throw new Error('Select a conversation model in Models.');
      }
      this.check(s);
      if(roles.includes('asr') && !this.asr.resume())throw new Error('Speech recognition is still stopping. Please retry.');
      return {message:'Models resumed. Speech workers start on demand.'};
    });
  }
}
