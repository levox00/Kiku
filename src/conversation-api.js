import {readFileSync, writeFileSync, renameSync, mkdirSync, unlinkSync} from 'node:fs';
import {join} from 'node:path';

const providers = {
  '9router': {label:'9Router', base:'http://127.0.0.1:20128/v1'},
  opencode: {label:'OpenCode'},
  openrouter: {label:'OpenRouter', base:'https://openrouter.ai/api/v1'},
};
export const API_DIALOG = 'conversation-api';
const valid = id => typeof id === 'string' && /^[a-z0-9_~][a-z0-9_~.\/:+@-]{0,199}$/i.test(id);
const rank = id => /^tokenrouter\/.*deepseek.*[-:]free$/i.test(id) ? 0
  : /[-:]free$/i.test(id) ? 1 : 2;
const failed = error => ({ok:false,error});
export const providerLabel = id => providers[id]?.label ?? 'Unknown provider';

const strengths=['minimal','low','medium','high','xhigh','max'];
const budgets=[1024,2048,4096,8192];
const knownMode=(provider,value)=>['auto','off','on',...strengths].includes(value) ||
  (provider==='openrouter' && budgets.some(n=>value==='tokens:'+n));
const freeDeepSeek=(provider,model)=>provider==='9router' && /^tokenrouter\/.*deepseek.*[-:]free$/i.test(model);
const prefKey=(provider,model)=>provider+':'+model;

// The model list is untrusted. Neither route names nor arbitrary provider
// parameters are assembled from free-form capability strings.
function thinkingOptions(provider,row) {
  if(provider==='opencode')return row.thinking;
  const local=provider==='9router';
  const info=row.reasoning;
  const levels=local ? row.thinking_levels : info?.supported_efforts;
  if(local ? !Array.isArray(levels) || row.capabilities?.reasoning===false :
    !info || typeof info!=='object' || Array.isArray(info) ||
    !['mandatory','supported_efforts','default_enabled','supports_max_tokens'].some(k=>Object.hasOwn(info,k)))return null;
  const choices=strengths.filter(v=>levels===null || (Array.isArray(levels) && levels.includes(v)));
  const off=local ? levels.includes('none') && row.capabilities?.thinkingCanDisable!==false :
    info.mandatory!==true && (info.mandatory===false || levels===null || (Array.isArray(levels) && levels.includes('none')));
  if(local && !choices.length && !levels.includes('thinking'))return null;
  const on=choices.includes(info?.default_effort)?info.default_effort:
    choices.includes('medium')?'medium':choices[0]??'on';
  if(!local && info.supports_max_tokens===true){
    const limit=row.top_provider?.max_completion_tokens;
    for(const n of budgets)if(!Number.isFinite(limit)||n+400<=limit)choices.push('tokens:'+n);
  }
  return {off,on,levels:choices};
}
const accepts=(options,value)=>value==='auto' || !!options &&
  (value===options.on || (value==='off' && options.off) || options.levels.includes(value));

function thinkingRequest(provider,model,mode) {
  const legacy=freeDeepSeek(provider,model);
  if(!mode || mode==='auto')return legacy && !mode ? {deepSeekFree:true} : {};
  // Hidden tokens and the actual reply usually share one completion limit.
  const budget=mode.startsWith('tokens:')?Number(mode.slice(7)):0;
  const minTokens=mode==='off' ? (legacy?1280:0) : budget ? budget+400 :
    ({minimal:1024,low:1536,medium:3072,high:4096,xhigh:6144,max:8192})[mode]??3072;
  if(provider==='9router'){
    // 9Router translates catalog suffixes into each upstream's native format.
    const level=mode==='off'?'none':mode==='on'?'thinking':mode;
    return {model:model+'('+level+')',minTokens};
  }
  const reasoning=budget?{max_tokens:budget}:mode==='off'||mode==='on'?
    {enabled:mode==='on'}:{effort:mode};
  return {reasoning:{...reasoning,exclude:true},minTokens};
}

export class ConversationApi {
  #keys;
  #catalogs = new Map();
  #preferences = new Map();
  #requests = new Map();
  constructor({dataDir, routerKey='', openRouterKey='', fetchImpl=fetch, locked=false, openCode}) {
    this.file=join(dataDir,'conversation-api.json');
    this.dataDir=dataDir;
    this.#keys={'9router':routerKey,openrouter:openRouterKey};
    this.fetch=fetchImpl;
    this.openCode=openCode;
    this.locked=locked;
    this.active=null;
    try {
      const row=JSON.parse(readFileSync(this.file,'utf8'));
      for(const saved of Array.isArray(row.preferences)?row.preferences:[]){
        if(saved && Object.hasOwn(providers,saved.provider) && valid(saved.model) && knownMode(saved.provider,saved.thinking))
          this.#preferences.set(prefKey(saved.provider,saved.model),saved.thinking);
      }
      if (!locked && Object.hasOwn(providers,row.provider) && valid(row.model)) {
        const {provider,model,thinking}=row;
        this.active={provider,model};
        if(knownMode(provider,thinking)){
          this.active.thinking=thinking;
          this.#preferences.set(prefKey(provider,model),thinking);
        }
      }
    } catch {}
  }
  replaceApiKey(id,value) {
    if(id==='api-openrouter'){
      this.#keys.openrouter=value;
      this.#requests.delete('openrouter');
      this.#catalogs.delete('openrouter');
    }
  }
  view() {
    const a=this.active;
    return {...(this.openCode && {openCodeAvailable:this.openCode.available}),active:a?{...a,thinking:a.thinking??(freeDeepSeek(a.provider,a.model)?'off':'auto')}:null,locked:this.locked};
  }
  latencyModels(provider,query,free) {
    const ids=this.#catalogs.get(provider);
    const q=query.trim().toLowerCase();
    return ids ? [...ids.keys()].filter(id=>(!free || /[-:]free$/.test(id)) && id.toLowerCase().includes(q)) : [];
  }
  latencyRoute(provider,model) {
    const thinking=this.#catalogs.get(provider)?.get(model)?.off?'off':'auto';
    return this.route(this.taskChoice({provider,model,thinking}));
  }
  taskChoice({provider,model,thinking='auto'}) {
    if(!this.#catalogs.get(provider)?.has(model))
      throw Error('Fetch the models again and select a model from the list.');
    if(!accepts(this.#catalogs.get(provider).get(model),thinking))
      throw Error('Thinking option unavailable. Fetch models and choose again.');
    const pick={provider,model,thinking};
    this.route(pick);
    return pick;
  }
  route(pick=this.active) {
    if (!pick) return null;
    const {provider,model,thinking}=pick;
    if(!Object.hasOwn(providers,provider)||!valid(model)||(thinking!==undefined&&!knownMode(provider,thinking)))
      throw Error('Invalid model selection. Choose the model again.');
    if(provider==='opencode'){
      if(!this.openCode?.supports(model))throw Error('OpenCode installation unavailable. Fetch models and select again.');
      return this.openCode.route(model,thinking);
    }
    const apiKey=this.#keys[provider];
    if (provider==='openrouter' && !apiKey) throw Error('Add an OpenRouter key in Settings → API keys.');
    return {url:providers[provider].base+'/chat/completions',model,apiKey,
      ...thinkingRequest(provider,model,thinking)};
  }
  async catalog(provider) {
    if(!Object.hasOwn(providers,provider))return failed('Choose a conversation provider.');
    const key=this.#keys[provider];
    const request=Symbol();
    this.#requests.set(provider,request);
    this.#catalogs.delete(provider);
    try {
      let data;
      if(provider==='opencode'){
        if(!this.openCode)return failed('OpenCode is unavailable in this host.');
        data=await this.openCode.catalog();
      }else{
        const res=await this.fetch(providers[provider].base+'/models',{
          headers:key?{authorization:'Bearer '+key}:{},redirect:'error',signal:AbortSignal.timeout(12000),
        });
        if ([401,403].includes(res.status)) return failed(provider==='9router'
          ? '9Router requires a gateway key. Set KIKU_9ROUTER_API_KEY and restart Studio.'
          : 'Check your OpenRouter key in Settings → API keys.');
        if(!res.ok)return failed(providerLabel(provider)+' returned HTTP '+res.status+'. Retry Fetch models.');
        ({data}=await res.json());
      }
      if (this.#requests.get(provider)!==request) return failed('This model list has expired. Use the latest fetch.');
      const filtered=(Array.isArray(data)?data:[]).filter(m=>valid(m?.id) && !/:batch$/i.test(m.id) &&
        !Object.values(this.#keys).includes(m.id) &&
        (!Array.isArray(m.architecture?.output_modalities)||m.architecture.output_modalities.includes('text')) &&
        !m.capabilities?.imageOutput && !m.capabilities?.audioOutput && !m.capabilities?.videoOutput &&
        !['embedding','embeddings','tts','image','audio','speech','transcription','asr','rerank','video'].includes(String(m.type??'').trim().toLowerCase()));
      const catalog=new Map(filtered.map(m=>[m.id,thinkingOptions(provider,m)]));
      const ids=[...catalog.keys()].sort((a,b)=>rank(a)-rank(b)||a.localeCompare(b));
      if(!ids.length)return failed('No conversation models reported. Connect a provider and fetch again.');
      this.#catalogs.set(provider,catalog);
      const thinking=Object.create(null);
      for(const [id,options] of catalog){
        if(!options)continue;
        const saved=this.#preferences.get(prefKey(provider,id))??(freeDeepSeek(provider,id)?'off':'auto');
        thinking[id]={...options,saved:accepts(options,saved)?saved:'auto'};
      }
      return {ok:true,...this.view(),models:ids,thinking};
    }catch{
      if(provider==='opencode')return {...failed(this.openCode?.available
        ? 'Could not load OpenCode models. Check that your CLI supports the v2 API and has a connected text provider.'
        : 'OpenCode not found. Install OpenCode, OpenCode Dev or OpenCode Rune and fetch again.'),...this.view()};
      return failed(provider==='9router'?'Start 9Router on localhost:20128 and connect TokenRouter, then fetch again.'
        :'Could not fetch OpenRouter models. Check the connection and retry.');
    }
  }
  async select({action,provider,model,thinking}, {textModels,labBackbone,changes,commitTasks}) {
    if(this.locked)return failed('An environment override controls conversation. Remove the override and restart first.');
    const local=action==='local';
    if (!local && (action!=='use'||!this.#catalogs.get(provider)?.has(model)))
      return failed('Fetch the models again and select a model from the list.');
    if (!local && provider==='openrouter' && !this.#keys.openrouter)
      return failed('Add an OpenRouter key in Settings → API keys.');
    const options=this.#catalogs.get(provider)?.get(model);
    const preferences=new Map(this.#preferences);
    const next=local?null:{provider,model};
    if(next){
      const key=prefKey(provider,model);
      if(thinking===undefined)thinking=preferences.get(key);
      // Preserve old clients' fast TokenRouter preset. Explicit Auto always
      // leaves the provider in charge, including on this legacy route.
      if(thinking===undefined && (!freeDeepSeek(provider,model) || (options && !options.off)))thinking='auto';
      if(thinking!==undefined){
        if(!accepts(options,thinking))return failed('Thinking option unavailable. Fetch models and choose again.');
        next.thinking=thinking;
        preferences.set(key,thinking);
      }
    }
    const saved=[...preferences].map(([key,thinking])=>{
      const i=key.indexOf(':');
      return {provider:key.slice(0,i),model:key.slice(i+1),thinking};
    });
    const temporary=this.file+'.tmp';
    const catalog=this.#catalogs.get(provider);
    try {
      mkdirSync(this.dataDir,{recursive:true});
      writeFileSync(temporary,JSON.stringify({...next,preferences:saved}),{mode:0o600});
      if(next){
        await textModels.unload('dialog');
        await labBackbone.release('dialog');
        if(this.#catalogs.get(provider)!==catalog)throw Error('Model list changed');
      }
      // Commit task assignments only after the workers and catalog are checked.
      // No async gap between these two writes or while restoring the first.
      const rollback=commitTasks?.();
      try { renameSync(temporary,this.file); }
      catch(error){ rollback?.(); throw error; }
    }catch{
      try {unlinkSync(temporary)} catch {}
      return failed('Could not switch conversation. Check the running models and Studio data folder.');
    }
    this.#preferences=preferences;
    this.active=next;
    labBackbone.externalDialog=changes.externalDialog=!!next;
    return {ok:true,...this.view()};
  }
  roster(roster) {
    if (!this.active) return roster;
    const {provider,model}=this.active;
    const issue=provider==='opencode' && !this.openCode?.supports(model)?'OpenCode installation unavailable. Fetch models and select again.':
      provider==='openrouter' && !this.#keys.openrouter?'Add an OpenRouter key in Settings → API keys.':'';
    const name=providerLabel(provider)+' · '+model;
    const models=roster.models.map(m=>m.role==='dialog'?{...m,active:false}:m);
    models.push({id:API_DIALOG,label:name,short:name,role:'dialog',component:true,backend:'API',
      deviceLabel:'API',pipelines:['cascade'],active:true,installed:true,loaded:false,manualSelection:true,
      configurationIssue:issue,runtimeReady:!issue,vramEstimateMb:0,languages:[],
      support:{status:'supported',reason:'Uses the selected conversation provider.'}});
    return {...roster,models};
  }
}
