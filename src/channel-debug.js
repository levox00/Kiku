// Discord Cascade diagnostics. Never feed these files into prompts, Brain,
// public status, stdout or uploaded bug reports. Session grants follow mics.
import {randomUUID} from 'node:crypto';
import {openSync,closeSync,readSync,appendFileSync,readFileSync,writeFileSync,mkdirSync,readdirSync,lstatSync,renameSync,unlinkSync} from 'node:fs';
import {join} from 'node:path';

const days=7;
const pattern=/^voice-\d{4}-\d\d-\d\d-[a-f0-9-]{36}\.jsonl$/;
const clean=(value,n=1600)=>String(value??'')
  .replace(/\b(?:sk[-_]|Bearer\s+)[^\s]+/gi,'[redacted]')
  .replace(/\b(?:api[_ -]?key|password|token)\s*[:=]\s*\S+/gi,'[redacted]')
  .replace(/[\p{Cc}\p{Cf}]/gu,' ').trim().slice(0,n);

export class ChannelDebug {
  enabled=false;
  epoch=0;
  grants=new WeakMap();
  recent=[];
  error='';
  constructor(dataDir,{operator='',guild='',models=()=>({}),now=Date.now}={}){
    this.dir=join(dataDir,'channel-debug');
    this.config=join(dataDir,'channel-debug.json');
    this.operator=operator;
    this.guild=guild;
    this.models=models;
    this.now=now;
    try{
      const data=JSON.parse(readFileSync(this.config,'utf8'));
      this.enabled=data.enabled===true;
      this.personal=!!operator && !!guild && data.user===operator && data.guild===guild;
    }catch{this.personal=false;}
    try{this.prune();this.restore();}catch{this.error='Check the debug directory permissions.';}
  }
  files(){
    try{
      const dir=lstatSync(this.dir);
      if(!dir.isDirectory()||dir.isSymbolicLink())throw new Error();
      return readdirSync(this.dir).filter(name=>pattern.test(name));
    }catch(e){if(e.code==='ENOENT')return [];throw e;}
  }
  restore(){
    // Read a bounded tail of the newest file, never arbitrary user paths.
    const latest=this.files().map(name=>{
      const file=join(this.dir,name),stat=lstatSync(file);
      return {file,stat};
    }).filter(({stat})=>stat.isFile() && stat.nlink===1)
      .sort((a,b)=>b.stat.mtimeMs-a.stat.mtimeMs)[0];
    if(!latest)return;
    const size=latest.stat.size,bytes=Buffer.alloc(Math.min(size,256*1024));
    const fd=openSync(latest.file,'r');
    try{readSync(fd,bytes,0,bytes.length,size-bytes.length);}finally{closeSync(fd);}
    for(const line of bytes.toString('utf8').trimEnd().split('\n').slice(-25)){
      try{
        const row=JSON.parse(line);
        if(Number.isFinite(Date.parse(row.at)) && typeof row.event==='string')this.recent.push(row);
      }catch{}
    }
  }
  prune(clear=false){
    const cutoff=this.now()-days*86400000;
    for(const name of this.files()){
      const file=join(this.dir,name),stat=lstatSync(file);
      if(stat.isFile() && (clear || stat.mtimeMs<cutoff))unlinkSync(file);
    }
    this.recent=clear?[]:this.recent.filter(row=>Date.parse(row.at)>=cutoff);
  }
  save(enabled,personal=this.personal){
    if(typeof enabled!=='boolean'||typeof personal!=='boolean'||(personal&&(!this.operator||!this.guild)))throw new Error('Invalid debug settings.');
    mkdirSync(this.dir,{recursive:true});
    this.prune();
    const tmp=this.config+'.'+randomUUID()+'.tmp';
    const data={enabled,...(personal?{user:this.operator,guild:this.guild}:{})};
    try{
      writeFileSync(tmp,JSON.stringify(data),{flag:'wx',mode:0o600});
      renameSync(tmp,this.config);
    }finally{try{unlinkSync(tmp);}catch{}}
    if(!enabled)this.grants=new WeakMap();
    this.epoch++;
    this.enabled=enabled;
    this.personal=personal;
    this.error='';
  }
  allowed(s,user){
    const mic=s?.mics?.get(user);
    if(!mic || !this.enabled || s.closed || s.local || s.pipeline!=='cascade' || s.guildId!==this.guild ||
        s.profileOptOut?.has(user))return false;
    return this.grants.get(mic)??(this.personal && this.operator===user);
  }
  consent(s,user,value){
    const mic=s?.mics?.get(user);
    if(!mic||s.closed||s.local||s.pipeline!=='cascade'||s.guildId!==this.guild||!this.enabled||typeof value!=='boolean')return false;
    this.grants.set(mic,value);
    if(!value)mic.debugRev=(mic.debugRev??0)+1;
    return true;
  }
  view(s,show=false){
    const active=s?[...s.mics.keys()].filter(id=>this.allowed(s,id)).length:0;
    return {ok:true,enabled:this.enabled,personal:!!this.personal,canBind:!!this.operator&&!!this.guild,
      active,error:this.error,days,...(show?{recent:this.recent.slice(-25).reverse()}:{} )};
  }
  handle(s,{auth,method,body}){
    if(!auth)throw new Error('Unauthorized.');
    if(method==='POST'){
      if(body?.action==='save')this.save(body.enabled,body.personal);
      else if(body?.action==='clear' && body.confirm===true){
        this.epoch++;
        this.prune(true);
        this.error='';
      }else if(body?.action==='recent')return this.view(s,true);
      else throw new Error('Invalid channel debug action.');
    }
    return this.view(s);
  }
  begin(s,segment){
    const {userId:id}=segment;
    if(!this.allowed(s,id)||!segment.text?.trim())return;
    const mic=s.mics.get(id),revision=mic.debugRev,epoch=this.epoch;
    const session=s.debugSession??=randomUUID();
    const turn=s.debugTurn=(s.debugTurn??0)+1;
    const speaker=clean(segment.name||mic.name,64)||'Speaker';
    const record=(event,text='',stats={})=>{
      if(this.epoch!==epoch||!this.allowed(s,id)||s.mics.get(id)!==mic||revision!==mic.debugRev)return;
      try{
        const at=new Date(this.now()).toISOString();
        const day=at.slice(0,10);
        if(this.day!==day){
          mkdirSync(this.dir,{recursive:true});
          this.prune();
          this.day=day;
        }
        const file=join(this.dir,'voice-'+day+'-'+session+'.jsonl');
        const dir=lstatSync(this.dir);
        if(!dir.isDirectory()||dir.isSymbolicLink())throw new Error();
        try{
          const info=lstatSync(file);
          if(!info.isFile()||info.nlink!==1||info.size>16*1024*1024)throw new Error();
        }catch(e){if(e.code!=='ENOENT')throw e;}
        const row={at,session,turn,speaker,event};
        if(text)row.text=clean(text);
        if(event==='input'){
          const models=this.models();
          for(const k of ['asr','dialog','voice','engine'])if(models[k])row[k]=clean(models[k],100);
        }
        for(const k of ['brainLookupMs','brainHits','firstTokenMs','firstAudioMs','firstPlayoutMs','repeatRetry','duplicatesSkipped'])
          if(Number.isFinite(stats[k])||typeof stats[k]==='boolean')row[k]=stats[k];
        appendFileSync(file,JSON.stringify(row)+'\n',{mode:0o600});
        this.recent.push(row);
        if(this.recent.length>25)this.recent.shift();
        this.error='';
      }catch{this.error='Could not write the local trace. Check available disk space and permissions.';}
    };
    record('input',segment.text);
    return record;
  }
}
