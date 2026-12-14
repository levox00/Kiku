// Private per-provider cache. Retain only picker fields, never audio, headers,
// account identifiers, source URLs, descriptions or raw provider errors.
import { createHash, randomUUID } from 'node:crypto';
import { mkdirSync, readFileSync, writeFileSync, renameSync, unlinkSync } from 'node:fs';
import { join } from 'node:path';

const valid = v=>typeof v==='string' && /^[a-zA-Z0-9_-]{1,40}$/.test(v) && !/^sk[_-]/i.test(v);
const validModel = v=>typeof v==='string' && /^[a-zA-Z0-9_.-]{1,64}$/.test(v) && !/^sk[_-]/i.test(v);
const router='api-openrouter';
const publicKey='public-speech-catalog';
const routerModel=v=>typeof v==='string' && /^[a-z0-9._-]+\/[a-z0-9._-]{1,90}$/i.test(v);
const routerVoice=v=>typeof v==='string' && /^[a-z0-9._:-]{1,128}$/i.test(v) && !/^sk[-_]/i.test(v);
const failure = status => [401,403].includes(status) ? 'Check the API key and voice read permissions.' :
  [429,402].includes(status) ? 'Check your quota and retry later.' : 'The voice catalog is unavailable. Try Fetch again.';
const stamp = key => createHash('sha256').update('kiku-voice-list\0'+key).digest('hex');

export class SpeechCatalog {
  #cache=new Map();
  #jobs=new Map();
  constructor(dir,fetchImpl) {
    this.dir=dir;
    this.fetch=fetchImpl;
  }
  file(id) {
    if (!['api-fish','api-elevenlabs',router].includes(id)) throw new Error('Unknown speech provider.');
    return join(this.dir,'voices-'+id+'.json');
  }
  forget(id) {
    this.#jobs.get(id)?.abort();
    this.#cache.delete(id);
    if (this.dir) try { unlinkSync(this.file(id)); } catch {}
  }
  get(id,key) {
    if(id===router)key=publicKey;
    if(!key) return null;
    if(!this.#cache.has(id)) {
      let value=null;
      try {
        const saved=JSON.parse(readFileSync(this.file(id),'utf8'));
        if(saved.version===1 && saved.account===stamp(key) && Array.isArray(saved.voices) &&
           saved.voices.every(v=>typeof v.name==='string' && (id===router ?
             routerVoice(v.id)&&routerModel(v.model) : valid(v.id))) &&
           Array.isArray(saved.models) && saved.models.every(id===router?routerModel:validModel)) {
          const {account,version,...data}=saved;
          value=data;
        }
      } catch {}
      this.#cache.set(id,value);
    }
    return this.#cache.get(id);
  }
  async list(provider,key,force=false) {
    const {id,label}=provider;
    const openrouter=id===router;
    if(openrouter)key=publicKey;
    const cached=this.get(id,key);
    if(!key)return {error:label+' · Add an API key in Settings first.'};
    if(cached && !force)return cached;
    if(this.#jobs.has(id))return {...cached,error:label+' · Fetch already in progress.'};
    const controller=new AbortController();
    this.#jobs.set(id,controller);
    const signal=AbortSignal.any([controller.signal,AbortSignal.timeout(90000)]);
    const fish=id==='api-fish';
    const headers=openrouter?{}:fish ? {authorization:'Bearer '+key} : {'xi-api-key':key};
    let reason='Could not reach the provider. Check your connection.';
    const request=async (path,optional=false)=>{
      const response=await this.fetch((openrouter?'https://openrouter.ai':fish?'https://api.fish.audio':'https://api.elevenlabs.io')+path,
        {headers,redirect:'error',signal:AbortSignal.any([signal,AbortSignal.timeout(15000)])});
      if(!response.ok){
        if(optional && response.status===403) {
          await response.body?.cancel();
          return null;
        }
        reason='HTTP '+response.status+'. '+failure(response.status);
        await response.body?.cancel();
        throw new Error();
      }
      reason='The provider returned an invalid catalog.';
      const value=await response.json();
      reason='Could not reach the provider. Check your connection.';
      return value;
    };
    try {
      const voices=new Map();
      const add=(id,name,group)=>{
        if (!valid(id) || id===key || typeof name!=='string' || name.includes(key) || /sk[-_]/i.test(name)) return;
        const clean=name.replace(/[\p{Cc}\p{Cf}]/gu,' ').trim().slice(0,90);
        if (clean && !voices.has(id)) voices.set(id,{id,name:clean,group});
      };
      let models=provider.models.slice(), limited=false, warning='';
      if(openrouter){
        const result=await request('/api/v1/audio/speech/models');
        if(!Array.isArray(result?.data)){reason='Invalid speech model list.';throw new Error();}
        const discovered=new Set();
        for(const m of result.data){
          const p=m.output_modalities?.find(item=>item.type==='speech')?.supported_parameters;
          if(!routerModel(m.id) || !p?.response_format?.values?.includes('pcm') || !Array.isArray(p.voice?.values))continue;
          for(const voice of p.voice.values){
            if(!routerVoice(voice))continue;
            discovered.add(m.id);
            voices.set(m.id+'/'+voice,{model:m.id,id:voice,name:voice,group:m.id.split('/')[0]});
          }
        }
        models=[...discovered].sort();
      }else if(fish){
        for(const own of [true,false]){
          for(let page=1;page<=100;page++){
            const data=await request('/model?page_size=100&page_number='+page+(own?'&self=true':''));
            if(!Array.isArray(data?.items)){reason='Invalid voice list.';throw new Error();}
            for(const v of data.items) if(!v.dmca_taken_down && (!v.state || v.state==='trained' || v.state==='ready'))
              add(v._id,v.title,own?'Mine':'Public');
            limited ||= !!data.window_limited;
            if(!data.items.length || data.has_more===false || page*100 >= (data.accessible_upper_bound ?? data.total ?? Infinity) ||
                (!data.has_more && data.items.length<100)) break;
            if(page===100)limited=true;
          }
        }
      } else {
        const engines=await request('/v1/models',true) ?? [];
        if(!Array.isArray(engines)){reason='Invalid model list.';throw new Error();}
        const usable=engines.filter(m=>m.can_do_text_to_speech && validModel(m.model_id) && m.model_id!==key).map(m=>m.model_id);
        if(usable.length)models=[...new Set(usable)];
        else warning='ElevenLabs · No speech models returned. Check model read access. Using built-in choices.';
        let next='';
        for(let page=0;page<100;page++){
          const data=await request('/v2/voices?page_size=100'+(next?'&next_page_token='+encodeURIComponent(next):''));
          if(!Array.isArray(data?.voices)){reason='Invalid voice list.';throw new Error();}
          for(const v of data.voices)add(v.voice_id,v.name,v.category==='premade'?'Default':'Library');
          if(!data.has_more)break;
          if(!data.next_page_token || next===data.next_page_token || page===99){limited=true;break;}
          next=data.next_page_token;
        }
      }
      if(!voices.size){reason='No voices returned. Check your library and read permissions.';throw new Error();}
      const data={voices:[...voices.values()],models,limited,updated:Date.now()};
      signal.throwIfAborted();
      if(this.dir){
        reason='Could not save voice list. Check the Studio data folder.';
        mkdirSync(this.dir,{recursive:true});
        const file=this.file(id),tmp=file+'.'+randomUUID()+'.tmp';
        try{
          writeFileSync(tmp,JSON.stringify({version:1,account:stamp(key),...data}),{flag:'wx',mode:0o600});
          renameSync(tmp,file);
        }finally{try{unlinkSync(tmp);}catch{}}
      }
      this.#cache.set(id,data);
      return warning ? {...data,warning} : data;
    } catch (error) {
      if(signal.aborted || error?.name==='TimeoutError')reason='Voice fetch timed out or was cancelled.';
      return {...cached,error:label+' · '+reason};
    } finally {this.#jobs.delete(id);}
  }
}
