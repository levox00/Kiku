import {readFileSync,statSync} from 'node:fs';
import {join} from 'node:path';
import {safeChildEnv} from './safe-child-env.js';

export const PARAKEET_BACKEND = 'parakeet-torch';

export function parakeetRuntime(root,env=process.env) {
  // Both workers use the same pinned Torch / Transformers distribution.
  const dir=join(root,'.venv-nemotron');
  const python=join(dir,'Scripts','python.exe'),worker=join(root,'setup','parakeet_asr.py');
  const device=String(env.KIKU_PARAKEET_DEVICE||'auto').toLowerCase();
  if(!['auto','cpu','cuda'].includes(device))return null;
  try {
    if(!statSync(python).isFile() || !statSync(worker).isFile() ||
      readFileSync(join(dir,'kiku-runtime.txt'),'utf8').trim()!=='nemotron-1')return null;
  }catch{return null;}
  return {python,worker,device};
}

export function parakeetArgs(runtime,path,wav) {
  return ['-I','-B','-X','utf8','-u',runtime.worker,'--model',path,'--device',runtime.device,
    ...(wav?['--wav',wav]:[])];
}

// One child owns the weights. PCM, timing and recognition state stay separate
// by monotonically assigned stream number, never a Discord ID or display name.
export class ParakeetPool {
  constructor(hub) {
    this.hub=hub;
    this.streams=new Map();
    this.seq=0;
    this.ready=false;
    const runtime=hub.parakeet;
    const child=this.child=hub.spawnImpl(runtime.python,parakeetArgs(runtime,hub.model),
      {stdio:['pipe','pipe','pipe'],windowsHide:true,shell:false,env:safeChildEnv()});
    const fail=()=>{
      if(hub.parakeetPool!==this)return;
      for(const sp of [...this.streams.values()])hub.fail(sp,'worker stopped');
    };
    this.timer=setTimeout(fail,120000);
    this.timer.unref?.();
    child.once('error',fail);
    child.once('exit',fail);
    child.stdin.on('error',fail);
    child.stdin.on('drain',()=>{for(const sp of this.streams.values())hub.pump(sp);});
    child.stderr.on('data',()=>{});
    let tail='';
    child.stdout.on('data',data=>{
      if(hub.parakeetPool!==this)return;
      tail+=String(data);
      let i;
      while((i=tail.indexOf('\n'))>=0){
        const line=tail.slice(0,i);
        tail=tail.slice(i+1);
        try{
          const msg=JSON.parse(line);
          if(msg.type==='ready'){
            clearTimeout(this.timer);
            this.ready=true;
            this.device=msg.device==='cuda'?'cuda':'cpu';
          }else{
            const sp=this.streams.get(msg.stream);
            if(sp && hub.speakers.get(sp.userId)===sp)hub.message(sp,line);
          }
        }catch{}
      }
      if(tail.length>65536)fail();
    });
  }
  attach(sp){
    sp.child=this.child;
    sp.parakeet=this;
    sp.slot=++this.seq;
    this.streams.set(sp.slot,sp);
  }
  write(sp,data){
    const header=Buffer.alloc(8);
    header.writeUInt32LE(sp.slot);
    header.writeUInt32LE(data.length,4);
    this.child.stdin.write(Buffer.concat([header,data]));
  }
  detach(sp){
    if(!this.streams.delete(sp.slot))return;
    sp.child=null;
    sp.parakeet=null;
    if(this.streams.size){
      try{this.write(sp,Buffer.alloc(0));}catch{}
      return;
    }
    clearTimeout(this.timer);
    this.hub.parakeetPool=null;
    this.hub.trackRetiring(this.child);
    try{this.child.kill();}catch{}
  }
}
