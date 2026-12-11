import {spawn} from 'node:child_process';
import {existsSync,readFileSync,mkdirSync,writeFileSync} from 'node:fs';
import {join} from 'node:path';
import {createInterface} from 'node:readline';
import {safeChildEnv} from '../safe-child-env.js';
export const E5_MODEL={id:'embedding-e5-small',label:'Multilingual E5 Small',short:'E5 Small',role:'embedding',component:true,backend:'CPU embeddings',quantization:'fp32',languages:['en','de'],pipelines:['cascade','semi-full-duplex'],vramEstimateMb:0,capabilities:{embedding:true},support:{status:'experimental',reason:'CPU semantic reranking of the first 50 authorized active memory nodes; falls back to keyword search.'}};
export class EmbeddingSearch{
  constructor({root,python,dataDir,spawnImpl=spawn,backend='auto'}){if(!['auto','onnx','torch'].includes(backend))throw new Error('Unsupported embedding backend.');Object.assign(this,{root,python,dataDir,spawnImpl,backend});this.runtime=null;this.modelDir=join(root,'Brain_Cascade_Starter','models','embedding','e5-small');this.worker=null;this.queued=[];this.activeRequest=null;this.seq=0;this.file=join(dataDir,'embedding-model.json');try{this.enabled=JSON.parse(readFileSync(this.file,'utf8')).enabled===true;}catch{this.enabled=this.available();}}
  available(){return [this.python,join(this.root,'setup','embedding_worker.py'),...['config.json','model.safetensors','tokenizer.json'].map(f=>join(this.modelDir,f))].every(x=>x&&existsSync(x));}
  list(bench={}){return [{...E5_MODEL,backend:this.runtime==='onnx'?'ONNX Runtime CPU':this.runtime==='torch'?'Transformers CPU':E5_MODEL.backend,path:this.modelDir,installed:this.available(),active:this.enabled,loaded:!!this.worker,benchmark:bench[E5_MODEL.id]??null}];}
  async load(id){if(id!==E5_MODEL.id||!this.available())throw new Error('The E5 model or its Python runtime is missing.');await this.warm();this.enabled=true;mkdirSync(this.dataDir,{recursive:true});writeFileSync(this.file,JSON.stringify({enabled:true}));return {selected:true,id};}
  warm(){
    if(this.ready)return this.ready;
    if(!this.available())return Promise.reject(new Error('Embedding model or runtime is missing.'));
    const child=this.spawnImpl(this.python,['-u',join(this.root,'setup','embedding_worker.py'),this.modelDir,this.backend],{stdio:['pipe','pipe','pipe'],windowsHide:true,env:safeChildEnv()});this.worker=child;child.stderr.on('data',()=>{});child.stdin.on('error',()=>{});
    this.ready=new Promise((resolve,reject)=>{
      let ready=false;const lines=createInterface({input:child.stdout});const timer=setTimeout(()=>{if(!ready){reject(new Error('Embedding model startup timed out.'));this.stop();}},30000);
      lines.on('line',line=>{
        if(this.worker!==child)return;
        let m;try{m=JSON.parse(line)}catch{return}
        if(m.ready&&!ready){ready=true;this.runtime=m.backend??null;clearTimeout(timer);resolve();return;}
        const request=this.activeRequest;
        if(!request||request.id!==m.id)return;
        this.activeRequest=null;
        clearTimeout(request.timer);
        request.cleanup();
        if(m.error)request.reject(new Error(m.error));
        else request.resolve(m[request.resultField]);
        this.sendNext();
      });
      const stopped=()=>{clearTimeout(timer);if(!ready)reject(new Error('Embedding worker stopped during startup.'));lines.close();if(this.worker===child){this.worker=null;this.ready=null;this.runtime=null;this.rejectPending();}};
      child.once('error',stopped);child.once('exit',stopped);
    });this.ready.catch(()=>{});return this.ready;
  }
  get readyForSearch(){return this.runtime !== null && this.worker !== null;}

  rank(query,passages){return this.request({query,passages},'scores');}
  select(query,passages,limit,signal){return this.request({query,passages,limit},'selection',{signal});}
  prime(passages,isCurrent,signal){return this.request({prime:true,passages},'primed',{isCurrent,signal});}

  async request(body,resultField,{isCurrent=()=>true,signal}={}){
    if(!this.enabled)throw new Error('Embeddings are disabled.');
    signal?.throwIfAborted();
    const ready=this.warm();
    const child=this.worker;
    await ready;
    signal?.throwIfAborted();
    if(!this.enabled||!child||this.worker!==child)throw new Error('Embedding worker stopped.');
    return await new Promise((resolve,reject)=>{
      const request={body,resultField,isCurrent,resolve,reject,cleanup:()=>signal?.removeEventListener('abort',cancel)};
      const cancel=()=>{
        const index=this.queued.indexOf(request);
        if(index!==-1)this.queued.splice(index,1);
        request.cleanup();
        reject(signal.reason);
      };
      this.queued.push(request);
      signal?.addEventListener('abort',cancel,{once:true});
      this.sendNext();
    });
  }

  sendNext(){
    const child=this.worker;
    if(!child||this.activeRequest)return;
    // Keep requests in JS until the worker is ready for one. A turn that has
    // already been cancelled can then be removed without running inference.
    while(this.queued.length){
      const request=this.queued.shift();
      try{
        if(!request.isCurrent()){
          request.cleanup();
          request.resolve(0);
          continue;
        }
        request.id=++this.seq;
        const line=JSON.stringify({id:request.id,...request.body})+'\n';
        request.body=null;
        request.timer=setTimeout(()=>this.stop(new Error('Embedding inference timed out.')),30000);
        this.activeRequest=request;
        child.stdin.write(line,error=>{
          if(error&&this.activeRequest===request)this.stop(error);
        });
        return;
      }catch(error){
        request.cleanup();
        request.reject(error);
        if(this.activeRequest===request){this.stop(error);return;}
      }
    }
  }
  async benchmark(manager){const start=Date.now(),scores=await this.rank('I like coffee',['I enjoy drinking coffee.','My bicycle is blue.']);if(!Array.isArray(scores)||scores.length!==2)throw new Error('Embedding benchmark returned invalid scores.');const result={wallSec:(Date.now()-start)/1000,semanticScore:scores[0],unrelatedScore:scores[1],measuredAt:new Date().toISOString()};const all=await manager.benchmarks();all[E5_MODEL.id]=result;mkdirSync(this.dataDir,{recursive:true});writeFileSync(manager.benchFile,JSON.stringify(all,null,2));return result;}
  disable(){this.enabled=false;this.stop();mkdirSync(this.dataDir,{recursive:true});writeFileSync(this.file,JSON.stringify({enabled:false}));return {enabled:false};}
  rejectPending(error=new Error('Embedding worker stopped.')){
    if(this.activeRequest){
      clearTimeout(this.activeRequest.timer);
      this.queued.unshift(this.activeRequest);
      this.activeRequest=null;
    }
    for(const request of this.queued){request.cleanup();request.reject(error);}
    this.queued.length=0;
  }
  stop(error){const child=this.worker;this.worker=null;this.ready=null;this.runtime=null;this.rejectPending(error);if(child)try{child.kill()}catch{};}
}
