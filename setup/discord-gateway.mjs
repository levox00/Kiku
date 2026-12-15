// discord.js IShardingStrategy. One gateway per shard, one shared Studio client.
import {spawn} from 'node:child_process';
import {existsSync} from 'node:fs';
import {fileURLToPath} from 'node:url';
import {safeEnv} from './config.mjs';

const binary=fileURLToPath(new URL('../bot/target/release/kiku-bot'+(process.platform==='win32'?'.exe':''),import.meta.url));
const idle=0, connecting=1, resuming=2, ready=3;

export function discordGatewayOptions({localOnly,onFailure,enabled=process.env.KIKU_RUST_BOT==='1',
  available=existsSync,launch=spawn,warn=console.warn}){
  if(localOnly||!enabled)return {};
  if(!available(binary)){
    warn('[Discord] Rust gateway binary missing. Using the built-in gateway.');
    return {};
  }
  return {ws:{buildStrategy:manager=>new RustGateway(manager,launch,onFailure)}};
}

class RustGateway {
  workers=new Map();
  constructor(manager,launch,onFailure){
    this.manager=manager;
    this.launch=launch;
    this.onFailure=onFailure;
  }
  async spawn(ids){
    this.ids=ids;
    this.controller=new AbortController();
  }
  async connect(){
    const {signal}=this.controller;
    const queue=await this.manager.options.buildIdentifyThrottler(this.manager);
    try{
      await Promise.all(this.ids.map(async id=>{
        await queue.waitForIdentify(id,signal);
        signal.throwIfAborted();
        await this.start(id);
      }));
    }catch(error){
      await this.destroy();
      throw error;
    }
  }
  async destroy(){
    this.controller?.abort();
    const stops=[...this.workers.values()].map(worker=>worker.stop());
    this.workers.clear();
    await Promise.all(stops);
  }
  async fetchStatus(){
    return new Map(this.ids.map(id=>[id,this.workers.get(id)?.status??idle]));
  }
  async send(id,packet){
    this.workers.get(id)?.write(packet);
  }
  start(shardId){
    const manager=this.manager;
    const {token,intents,shardCount,largeThreshold,initialPresence,updateSessionInfo}=manager.options;
    const child=this.launch(binary,['--studio-gateway-v1'],{
      env:safeEnv(),windowsHide:true,stdio:['pipe','pipe','ignore']
    });
    const login=Promise.withResolvers();
    const exited=Promise.withResolvers();
    const timeout=setTimeout(()=>fail(),45000);
    let stopped=false,handshake=false,session=null,buffer='';
    const stop=()=>{
      if(!stopped){
        stopped=true;
        clearTimeout(timeout);
        login.reject(new Error('Discord gateway stopped before READY.'));
        updateSessionInfo(shardId,null);
        child.stdin.end();
        const kill=setTimeout(()=>child.kill(),2000).unref();
        exited.promise.then(()=>clearTimeout(kill));
      }
      return exited.promise;
    };
    const fail=()=>{
      if(stopped)return;
      stop();
      if(session)this.onFailure();
    };
    const write=packet=>{
      if(stopped)return;
      const line=JSON.stringify(packet)+'\n';
      if(Buffer.byteLength(line)>65536||child.stdin.writableLength>1024*1024)return fail();
      child.stdin.write(line);
    };
    const worker={stop,write,status:connecting};
    this.workers.set(shardId,worker);
    const emit=(event,fields)=>manager.emit(event,{shardId,...fields});
    const receive=frame=>{
      if(!handshake){
        if(frame.protocol!==1)return fail();
        handshake=true;
        write({token,intents,shardCount,shardId,largeThreshold});
        return;
      }
      if(frame.hello){
        worker.status=session?resuming:connecting;
        return emit('hello');
      }
      if(Number.isInteger(frame.closed)){
        worker.status=connecting;
        return emit('closed',{code:frame.closed});
      }
      if(Number.isFinite(frame.latency)){
        const ackAt=Date.now();
        return emit('heartbeat',{ackAt,latency:frame.latency,heartbeatAt:ackAt-frame.latency});
      }
      const data=frame.packet;
      if(data?.op!==0||typeof data.t!=='string')return fail();
      if(data.t==='READY'){
        session={shardId,shardCount,sessionId:data.d.session_id,resumeURL:data.d.resume_gateway_url};
      }
      if(!session)return fail();
      session={...session,sequence:data.s};
      updateSessionInfo(shardId,session);
      if(data.t==='READY'||data.t==='RESUMED'){
        worker.status=ready;
        if(data.t==='READY'){
          emit('ready',{data:data.d});
          if(initialPresence)write({op:3,d:initialPresence});
        }else emit('resumed');
      }
      emit('dispatch',{data});
      clearTimeout(timeout);
      login.resolve();
    };
    child.once('close',()=>{exited.resolve();fail();});
    for(const stream of [child,child.stdin,child.stdout])stream.on('error',fail);
    child.stdout.setEncoding('utf8');
    child.stdout.on('data',chunk=>{
      buffer+=chunk;
      let end;
      while(!stopped&&(end=buffer.indexOf('\n'))>=0){
        const line=buffer.slice(0,end);
        buffer=buffer.slice(end+1);
        try{receive(JSON.parse(line));}catch{return fail();}
      }
      if(buffer.length>16*1024*1024)fail();
    });
    return login.promise;
  }
}
