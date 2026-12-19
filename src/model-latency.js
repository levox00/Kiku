import {randomUUID} from 'node:crypto';

// Keep the payload independent of all profiles, voice transcripts and tools.
// Only count a completed response to the same short instruction.
const prompt = 'Reply with exactly the word OK and nothing else.';
const fail = error => ({ok:false,error});
const ms = start => Math.max(1,Math.round(performance.now()-start));

async function measure(route,request,signal) {
  const started=performance.now();
  const response=await (route.request ?? request)(route.url,{
    method:'POST', redirect:'error', signal,
    headers:{'content-type':'application/json',...(route.apiKey && {authorization:'Bearer '+route.apiKey})},
    body:JSON.stringify({model:route.model,messages:[{role:'user',content:prompt}],stream:true,max_tokens:32,
      ...(route.reasoning && {reasoning:route.reasoning})})
  });
  if(!response.ok){
    await response.body?.cancel();
    return {error:'HTTP '+response.status};
  }
  let firstMs,content='',finish='',tail='',size=0;
  const decoder=new TextDecoder();
  const event=data=>{
    if(data.error)throw Error();
    const choice=data.choices?.[0];
    const part=choice?.delta?.content ?? choice?.message?.content;
    if(typeof part==='string' && part){
      if(part.trim() && !firstMs) firstMs=ms(started);
      content+=part;
    }
    if(choice?.finish_reason)finish=choice.finish_reason;
  };
  const line=raw=>{
    const value=raw.trim();
    if(!value.startsWith('data:'))return false;
    const data=value.slice(5).trim();
    if(data==='[DONE]')return true;
    if(data)event(JSON.parse(data));
    return false;
  };
  const json=response.headers.get('content-type')?.includes('application/json');
  let done=false;
  for await(const chunk of response.body){
    if((size+=chunk.byteLength)>131072)throw Error();
    tail+=decoder.decode(chunk,{stream:true});
    if(json)continue;
    let end;
    while((end=tail.indexOf('\n'))!==-1){
      done=line(tail.slice(0,end));
      tail=tail.slice(end+1);
      if(done)break;
    }
    if(done || finish)break;
  }
  tail+=decoder.decode();
  if(json)event(JSON.parse(tail));
  else if(!done && tail.trim())done=line(tail);
  signal.throwIfAborted();
  if((finish && finish!=='stop') || (!finish && !done) || !firstMs || !/^ok[.!]?$/i.test(content.trim()))
    return {error:'Invalid reply'};
  return {firstMs,totalMs:ms(started)};
}

// A single, leased run. Losing the picker must not leave a paid queue running.
export class ModelLatency {
  #run;
  constructor(api,{timeout=12000,lease=10000,blocked=()=>false}={}){
    Object.assign(this,{api,timeout,lease,blocked});
  }
  stop(){
    const job=this.#run;
    if(job?.running){
      job.running=false;
      job.stopped=true;
      clearTimeout(job.timer);
      job.controller.abort();
    }
  }
  handle(body){
    if(body.action==='latency-start'){
      if(this.#run?.running)return fail('A latency test is already running.');
      if(this.blocked())return fail('Finish the call or model operation before testing latency.');
      const {provider,query,free,count}=body;
      if(typeof query!=='string'||query.length>256||typeof free!=='boolean'||!Number.isSafeInteger(count)||count<1)
        return fail('Select matching models first.');
      const models=this.api.latencyModels(provider,query,free);
      if(count!==models.length)return fail('The catalog changed. Fetch models again.');
      try{this.api.latencyRoute(provider,models[0]);}catch{return fail('Check the provider key and fetch models again.');}
      const job=this.#run={id:randomUUID(),provider,total:models.length,running:true,stopped:false,
        rows:[],controller:new AbortController()};
      let next=0;
      const worker=async()=>{
        while(job.running && next<models.length){
          if(this.blocked()){this.stop();return;}
          const model=models[next++];
          let route;
          try{route=this.api.latencyRoute(provider,model);}catch{this.stop();return;}
          const timeout=AbortSignal.timeout(this.timeout);
          const signal=AbortSignal.any([timeout,job.controller.signal]);
          let result;
          try{result=await measure(route,this.api.fetch,signal);}
          catch(e){result={error:timeout.aborted?'Timeout':Number.isInteger(e?.status)?'HTTP '+e.status:'Request failed'};}
          if(job.running)job.rows.push({model,...result});
        }
      };
      Promise.all(Array.from({length:Math.min(3,models.length)},worker)).then(()=>{
        job.running=false;
        clearTimeout(job.timer);
      }).catch(()=>{if(job===this.#run)this.stop();});
    }else if(!this.#run || body.id!==this.#run.id)return fail('Latency test expired. Run it again.');
    if(body.action==='latency-stop' || this.blocked())this.stop();
    const job=this.#run;
    if(job.running){
      clearTimeout(job.timer);
      job.timer=setTimeout(()=>this.stop(),this.lease);
      job.timer.unref?.();
    }
    const {id,provider,total,running,stopped,rows}=job;
    return {ok:true,id,provider,total,running,stopped,rows:rows.slice()};
  }
}
