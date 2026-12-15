import {readFileSync, writeFileSync, renameSync, mkdirSync, unlinkSync} from 'node:fs';
import {join} from 'node:path';

const providers = {
  '9router': {label:'9Router', base:'http://127.0.0.1:20128/v1'},
  openrouter: {label:'OpenRouter', base:'https://openrouter.ai/api/v1'},
};
export const API_DIALOG = 'conversation-api';
const valid = id => typeof id === 'string' && /^[a-z0-9_~][a-z0-9_~.\/:+@-]{0,199}$/i.test(id);
const rank = id => /^tokenrouter\/.*deepseek.*[-:]free$/i.test(id) ? 0
  : /[-:]free$/i.test(id) ? 1 : 2;
const failed = error => ({ok:false,error});
const label = id => providers[id].label;

export class ConversationApi {
  #keys;
  #catalogs = new Map();
  #requests = new Map();
  constructor({dataDir, routerKey='', openRouterKey='', fetchImpl=fetch, locked=false}) {
    this.file=join(dataDir,'conversation-api.json');
    this.dataDir=dataDir;
    this.#keys={'9router':routerKey,openrouter:openRouterKey};
    this.fetch=fetchImpl;
    this.locked=locked;
    this.active=null;
    try {
      const row=JSON.parse(readFileSync(this.file,'utf8'));
      if (!locked && Object.hasOwn(providers,row.provider) && valid(row.model))
        this.active={provider:row.provider,model:row.model};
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
    return {active:this.active,locked:this.locked};
  }
  route() {
    if (!this.active) return null;
    const {provider,model}=this.active;
    const apiKey=this.#keys[provider];
    if (provider==='openrouter' && !apiKey) throw Error('Add an OpenRouter key in Settings → API keys.');
    return {url:providers[provider].base+'/chat/completions',model,apiKey,
      ...(provider==='9router' && /^tokenrouter\/.*deepseek.*[-:]free$/i.test(model)?{deepSeekFree:true}:{})};
  }
  async catalog(provider) {
    if(!Object.hasOwn(providers,provider))return failed('Choose a conversation provider.');
    const key=this.#keys[provider];
    const request=Symbol();
    this.#requests.set(provider,request);
    this.#catalogs.delete(provider);
    try {
      const res=await this.fetch(providers[provider].base+'/models',{
        headers:key?{authorization:'Bearer '+key}:{},redirect:'error',signal:AbortSignal.timeout(12000),
      });
      if ([401,403].includes(res.status)) return failed(provider==='9router'
        ? '9Router requires a gateway key. Set KIKU_9ROUTER_API_KEY and restart Studio.'
        : 'Check your OpenRouter key in Settings → API keys.');
      if(!res.ok)return failed(label(provider)+' returned HTTP '+res.status+'. Retry Fetch models.');
      const {data}=await res.json();
      if (this.#requests.get(provider)!==request) return failed('This model list has expired. Use the latest fetch.');
      const ids=[...new Set((Array.isArray(data)?data:[]).filter(m=>valid(m?.id) &&
        !Object.values(this.#keys).includes(m.id) &&
        (!Array.isArray(m.architecture?.output_modalities)||m.architecture.output_modalities.includes('text')) &&
        !m.capabilities?.imageOutput && !m.capabilities?.audioOutput && !m.capabilities?.videoOutput &&
        !['embedding','embeddings','tts','image','audio','speech','transcription','asr','rerank','video'].includes(String(m.type??'').trim().toLowerCase()))
        .map(m=>m.id))].sort((a,b)=>rank(a)-rank(b)||a.localeCompare(b));
      if(!ids.length)return failed('No conversation models reported. Connect a provider and fetch again.');
      this.#catalogs.set(provider,new Set(ids));
      return {ok:true,...this.view(),models:ids};
    }catch{
      return failed(provider==='9router'?'Start 9Router on localhost:20128 and connect TokenRouter, then fetch again.'
        :'Could not fetch OpenRouter models. Check the connection and retry.');
    }
  }
  async select({action,provider,model}, {textModels,labBackbone,changes}) {
    if(this.locked)return failed('An environment override controls conversation. Remove the override and restart first.');
    const local=action==='local';
    if (!local && (action!=='use'||!this.#catalogs.get(provider)?.has(model)))
      return failed('Fetch the models again and select a model from the list.');
    if (!local && provider==='openrouter' && !this.#keys.openrouter)
      return failed('Add an OpenRouter key in Settings → API keys.');
    const next=local?null:{provider,model};
    const temporary=this.file+'.tmp';
    const catalog=this.#catalogs.get(provider);
    try {
      mkdirSync(this.dataDir,{recursive:true});
      writeFileSync(temporary,JSON.stringify(next??{}),{mode:0o600});
      if(next){
        await textModels.unload('dialog');
        await labBackbone.release('dialog');
        if(this.#catalogs.get(provider)!==catalog)throw Error('Model list changed');
      }
      renameSync(temporary,this.file);
    }catch{
      try {unlinkSync(temporary)} catch {}
      return failed('Could not switch conversation. Check the running models and Studio data folder.');
    }
    this.active=next;
    labBackbone.externalDialog=changes.externalDialog=!!next;
    return {ok:true,...this.view()};
  }
  roster(roster) {
    if (!this.active) return roster;
    const {provider,model}=this.active;
    const issue=provider==='openrouter' && !this.#keys.openrouter?'Add an OpenRouter key in Settings → API keys.':'';
    const name=label(provider)+' · '+model;
    const models=roster.models.map(m=>m.role==='dialog'?{...m,active:false}:m);
    models.push({id:API_DIALOG,label:name,short:name,role:'dialog',component:true,backend:'API',
      deviceLabel:'API',pipelines:['cascade'],active:true,installed:true,loaded:false,manualSelection:true,
      configurationIssue:issue,runtimeReady:!issue,vramEstimateMb:0,languages:[],
      support:{status:'supported',reason:'Uses the selected conversation provider.'}});
    return {...roster,models};
  }
}
