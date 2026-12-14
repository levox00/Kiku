// Private per-provider cache. Retain only picker fields, never audio, headers,
// account identifiers, source URLs, descriptions or raw provider errors.
import { createHash, randomUUID } from 'node:crypto';
import { mkdirSync, readFileSync, writeFileSync, renameSync, unlinkSync } from 'node:fs';
import { join } from 'node:path';
import { sampleUrl, previewPcm } from './voice-preview.js';

const valid = v=>typeof v==='string' && /^[a-zA-Z0-9_-]{1,40}$/.test(v) && !/^sk[_-]/i.test(v);
const validModel = v=>typeof v==='string' && /^[a-zA-Z0-9_.-]{1,64}$/.test(v) && !/^sk[_-]/i.test(v);
const router='api-openrouter';
const publicKey='public-speech-catalog';
const routerModel=v=>typeof v==='string' && /^[a-z0-9._-]+\/[a-z0-9._-]{1,90}(?::[a-z0-9_-]+)?$/i.test(v);
const routerVoice=v=>typeof v==='string' && /^[a-z0-9._:-]{1,128}$/i.test(v) && !/^sk[-_]/i.test(v);
const failure = status => [401,403].includes(status) ? 'Check the API key and voice read permissions.' :
  [429,402].includes(status) ? 'Check your quota and retry later.' : 'The voice catalog is unavailable. Try Fetch again.';
const stamp = key => createHash('sha256').update('kiku-voice-list\0'+key).digest('hex');

// The public price feed has no unit field. Map reviewed model IDs to the
// units on openrouter.ai/collections/text-to-speech-models and model pages.
// A new ID or changed billing shape must not look artificially cheap.
const characterModels = new Set([
  'assemblyai/assemblyai-tts-1','assemblyai/assemblyai-tts-1-1','bytedance-seed/seed-tts-3-0',
  'canopylabs/orpheus-3b-0.1-ft','deepgram/aura-2','deepgram/flux-tts',
  'elevenlabs/eleven-flash-v2','elevenlabs/eleven-flash-v2.5','elevenlabs/eleven-multilingual-v2',
  'elevenlabs/eleven-turbo-v2','elevenlabs/eleven-turbo-v2.5','elevenlabs/eleven-v3',
  'elevenlabs/eleven-v3-conversational','elevenlabs/eleven-v4','elevenlabs/eleven-v4-turbo',
  'hexgrad/kokoro-82m','heygen/heygen-voice-1','heygen/heygen-voice-1-turbo',
  'microsoft/mai-voice-2','microsoft/mai-voice-2-flash','microsoft/mai-voice-2.1','microsoft/mai-voice-2.1-flash',
  'minimax/speech-2.8-hd','minimax/speech-2.8-turbo','mistralai/voxtral-mini-tts-2603','mistralai/voxtral-mini-tts-3-0',
  'qwen/qwen-audio-3.0-tts-flash','qwen/qwen-audio-3.0-tts-plus','qwen/qwen-audio-3.1-tts-plus',
  'qwen/qwen3-tts-1.7b','sesame/csm-1b','speechify/simba-3.5','x-ai/grok-voice-tts-1.0',
]);
const tokenModels = new Set([
  'google/gemini-2.5-pro-tts','google/gemini-2.5-flash-tts','google/gemini-3.1-flash-tts-preview',
  'google/gemini-3.8-flash-lite-tts','google/gemini-3.8-flash-tts',
  'qwen/qwen-audio-3.1-tts-flash','qwen/qwen-audio-3.1-tts-next',
]);
function speechPrice(id, pricing) {
  const validRate=v=>(typeof v==='number'||(typeof v==='string' && /^\d+(?:\.\d+)?(?:e-?\d+)?$/i.test(v))) &&
    Number.isFinite(+v*1e6) && +v>=0;
  if (!validRate(pricing?.prompt) || !validRate(pricing?.completion)) return;
  if (Object.entries(pricing).some(([k,v])=>!['prompt','completion'].includes(k) && v!=='0' && v!==0))return;
  const input=+pricing.prompt, output=+pricing.completion;
  // Illustrative one-minute workload, not metered usage.
  if (!input && !output) return {unit:'free',minute:0};
  if (id.startsWith('fish-audio/') && !output) return {unit:'bytes',input,minute:input*900};
  if (characterModels.has(id) && !output) return {unit:'characters',input,minute:input*900};
  if (tokenModels.has(id) && output) return {unit:'tokens',input,output,minute:input*225+output*1500};
  if (id==='bytedance-seed/seed-audio-1-5' && !input) return {unit:'seconds',output,minute:output*60};
}

export class SpeechCatalog {
  #cache=new Map();
  #samples=new Map();
  async preview(id,key,voice,ffmpeg){
    if(!['api-fish','api-elevenlabs'].includes(id) || !key || !valid(voice) ||
       !this.get(id,key)?.voices.some(v=>v.id===voice && v.preview===true))
      throw new Error('No preview available. Refresh voices.');
    try{
      let url=this.#samples.get(id)?.get(voice);
      if(!url){
        // A saved catalog contains only availability, never a signed URL.
        const fish=id==='api-fish';
        const response=await this.fetch((fish?'https://api.fish.audio/model/':'https://api.elevenlabs.io/v1/voices/')+voice,{
          headers:fish?{authorization:'Bearer '+key}:{'xi-api-key':key},redirect:'error',signal:AbortSignal.timeout(4500)});
        if(!response.ok)throw new Error();
        const item=await response.json();
        if((fish?item._id:item.voice_id)!==voice)throw new Error();
        url=sampleUrl(id,item);
      }
      if(!url)throw new Error();
      return await previewPcm(this.fetch,url,ffmpeg);
    }catch{
      this.#samples.get(id)?.delete(voice);
      throw new Error('Voice preview unavailable. Refresh voices and try again.');
    }
  }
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
    this.#samples.delete(id);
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
    if(cached && !force && (!openrouter ? cached.previewSupport : cached.pricesUpdated && cached.defaults))return cached;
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
      const samples=new Map();
      const add=(id,name,group,item)=>{
        const url=sampleUrl(provider.id,item);
        if (!valid(id) || id===key || typeof name!=='string' || name.includes(key) || /sk[-_]/i.test(name)) return;
        const clean=name.replace(/[\p{Cc}\p{Cf}]/gu,' ').trim().slice(0,90);
        if (clean && !voices.has(id)) voices.set(id,{id,name:clean,group});
        if(url && voices.has(id) && !samples.has(id)){
          voices.get(id).preview=true;
          samples.set(id,url);
        }
      };
      let models=provider.models.slice(), limited=false, warning='';
      let rates;
      if(openrouter){
        const discovered=new Set(), blocked=new Set(), prices={};
        const defaults=[], unavailable={};
        const addVoices=(id,values)=>{
          if(!Array.isArray(values))return;
          for(const voice of values){
            if(routerVoice(voice))voices.set(id+'/'+voice,{model:id,id:voice,name:voice,group:id.split('/')[0]});
          }
        };
        // The parameter endpoint omits free routes. The model endpoint
        // includes them and advertises voices separately, sometimes as null.
        let speech,feed;
        try {speech=(await request('/api/v1/audio/speech/models'))?.data;}catch{}
        try {feed=(await request('/api/v1/models?output_modalities=speech'))?.data;}catch{}
        if(!Array.isArray(speech) && !Array.isArray(feed))throw new Error();
        if(cached?.defaults && (!Array.isArray(feed) || !feed.length || !Array.isArray(speech) || !speech.length)){
          return {...cached,pricesStale:true,warning:'OpenRouter · A feed is unavailable. Showing saved estimates and models.'};
        }
        for(const m of Array.isArray(speech)?speech:[]){
          if(!routerModel(m?.id))continue;
          const params=row=>row?.output_modalities?.find?.(o=>o?.type==='speech')?.supported_parameters;
          const p=params(m);
          if(!p)continue;
          if(!p.response_format?.values?.includes('pcm')){blocked.add(m.id);continue;}
          discovered.add(m.id);
          addVoices(m.id,p.voice?.values);
          for(const ep of m.endpoints??[]){
            const spec=params(ep);
            if(spec?.response_format?.values?.includes('pcm'))addVoices(m.id,spec.voice?.values);
          }
        }
        for(const m of Array.isArray(feed)?feed:[]){
          if(!routerModel(m?.id)||blocked.has(m.id))continue;
          if(!discovered.has(m.id) && !m.architecture?.output_modalities?.includes('speech') &&
              !m.endpoints?.includes('/api/v1/audio/speech'))continue;
          discovered.add(m.id);
          addVoices(m.id,m.supported_voices);
          const rate=speechPrice(m.id,m.pricing);
          if(rate)prices[m.id]=rate;
        }
        // The public model page also lists offline batch variants absent
        // from both API feeds. Only display verified siblings of live IDs.
        if([...discovered].some(id=>id.startsWith('google/'))){
          try{
            const page=await this.fetch('https://openrouter.ai/models?output_modalities=speech',{
              headers:{accept:'text/markdown'},redirect:'error',signal:AbortSignal.any([signal,AbortSignal.timeout(4500)])});
            if(page.ok && page.headers.get('content-type')?.includes('text/markdown')){
              for(const [,id] of (await page.text()).matchAll(/https:\/\/openrouter\.ai\/([a-z0-9._-]+\/[a-z0-9._-]+:batch)\)/gi)){
                if(routerModel(id)&&discovered.has(id.slice(0,-6)))discovered.add(id);
              }
            }else await page.body?.cancel();
          }catch{} // The live API remains usable without the website.
        }
        if(!discovered.size){reason='No speech models returned.';throw new Error();}
        const named=new Set([...voices.values()].map(v=>v.model));
        for(const model of discovered){
          if(model.endsWith(':batch'))unavailable[model]='Batch only · unavailable in live calls';
          else if(!named.has(model)){
            if(model.startsWith('fish-audio/') || ['qwen/qwen-audio-3.1-tts-next','bytedance-seed/seed-audio-1-0'].includes(model)){
              defaults.push(model);
            }else unavailable[model]='No compatible voice published';
          }
        }
        models=[...discovered].sort();
        rates={prices,defaults,unavailable,pricesUpdated:Date.now()};
        if(!Object.keys(prices).length){
          const saved=Object.fromEntries(models.filter(id=>cached?.prices?.[id]).map(id=>[id,cached.prices[id]]));
          Object.assign(rates,{prices:saved,pricesUpdated:cached?.pricesUpdated??0,pricesStale:true});
          warning='OpenRouter · Could not refresh prices. '+(Object.keys(saved).length?'Showing saved estimates.':'Models and voices are still available.');
        }
      }else if(fish){
        for(const own of [true,false]){
          for(let page=1;page<=100;page++){
            const data=await request('/model?page_size=100&page_number='+page+(own?'&self=true':''));
            if(!Array.isArray(data?.items)){reason='Invalid voice list.';throw new Error();}
            for(const v of data.items) if(!v.dmca_taken_down && (!v.state || v.state==='trained' || v.state==='ready'))
              add(v._id,v.title,own?'Mine':'Public',v);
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
          for(const v of data.voices)add(v.voice_id,v.name,v.category==='premade'?'Default':'Library',v);
          if(!data.has_more)break;
          if(!data.next_page_token || next===data.next_page_token || page===99){limited=true;break;}
          next=data.next_page_token;
        }
      }
      if(!voices.size&&!openrouter){reason='No voices returned. Check your library and read permissions.';throw new Error();}
      const data={voices:[...voices.values()],models,limited,...rates,previewSupport:true,updated:Date.now()};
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
      this.#samples.set(id,samples);
      this.#cache.set(id,data);
      return warning ? {...data,warning} : data;
    } catch (error) {
      if(signal.aborted || error?.name==='TimeoutError')reason='Voice fetch timed out or was cancelled.';
      return {...cached,error:label+' · '+reason};
    } finally {this.#jobs.delete(id);}
  }
}
