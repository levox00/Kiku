import { ensure, fail, languages } from './store.js';
import { personalityBrief } from './brain.js';
// Haru server's official HTTP API, revision verified against its public server.py.
// This client accepts only a loopback service: Haru's demo has no user authentication.
export class HaruClient {
  constructor({baseURL='http://127.0.0.1:8998',fetchImpl=fetch}={}){const u=new URL(baseURL);ensure(['localhost','127.0.0.1','[::1]'].includes(u.hostname)&&['http:','https:'].includes(u.protocol)&&!u.username&&!u.password&&!u.search&&!u.hash&&u.pathname==='/','Haru must be a loopback service.');this.base=u.origin;this.fetch=fetchImpl;}
  async request(path,options={}){const r=await this.fetch(this.base+path,{...options,redirect:'error',signal:AbortSignal.timeout(30000)});if(!r.ok)fail(`Haru rejected the request (HTTP ${r.status}). Check the model and reference.`);return r.json();}
  ready(){return this.request('/api/ready');}
  config(){return this.request('/api/config');}
  async reference(bytes){const r=await this.request('/api/reference_audio',{method:'POST',headers:{'Content-Type':'application/octet-stream'},body:bytes});ensure(typeof r.id==='string'&&Number(r.seconds)>=3,'Haru did not accept the reference.');return r;}
  async session({card,voice,bytes,personality,preview=false,botName=''}){const config=await this.config();const system_prompt=renderCard(config,card,card?.language||'en',personality,preview,botName);const ref=await this.reference(bytes);const guidance=voice.native?.guidanceScale??1.5;ensure(Number.isFinite(guidance)&&guidance>=1&&guidance<=2,'Guidance scale must be 1–2.');const result=await this.request('/api/session',{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify({system_prompt,reference_audio_id:ref.id,guidance_scale:guidance})});ensure(typeof result.id==='string','Haru did not create a session.');return {id:result.id,webSocket:this.base.replace(/^http/,'ws')+'/api/chat?session_id='+encodeURIComponent(result.id)};}
}
// Render the upstream template returned by /api/config, not an invented model argument.
export function characterOptions(c={},language='en',p={},preview=false,botName=''){
  const name=String(c.name||botName||'').slice(0,80);
  ensure(languages.includes(language),'Unsupported language.');
  // Avoid conflicting preset instructions such as roasts on serious turns or after an opt-out.
  const omitHumor=p.serious || p.banter===false;
  const stable={...p.stable}, adaptive=p.mode==='manual'||p.group?{}:{...p.adaptive};
  if(omitHumor){delete stable.humor;delete adaptive.humor;}
  const base=[c.description,...['traits','speakingStyle','humor','expression','behavior','interests','dislikes'].filter(k=>k!=='humor'||!omitHumor).map(k=>c[k]?`${k}: ${c[k]}`:'')].filter(Boolean).join('\n');
  // Put the prompt before a long character card so short Cascade contexts
  // still receive the Studio default or the speaker's own override.
  const prompt=stable.traits?`traits: ${stable.traits}`:'';
  const layers=[...Object.entries(stable).filter(([k])=>k!=='traits').map(([k,v])=>v?`${k}: ${v}`:''),...Object.entries(adaptive).filter(([k,v])=>v&&!stable[k]&&!c[({expression:'expression',traits:'traits',humor:'humor',habits:'behavior',vocabulary:'speakingStyle',initiative:'behavior',spontaneity:'behavior'}[k])??k]).map(([k,v])=>`Learned ${k}: ${v}`)].filter(Boolean).join('\n');
  // Keep the speaker's boundaries inside Cascade's limited prompt even with a long card.
  const brief=personalityBrief({language,stable,adaptive,mood:p.group?null:p.mood,bond:p.bond,banter:p.banter,serious:p.serious,group:p.group,name,languageMode:p.languageMode??'auto',includeLanguage:p.includeLanguageDirective!==false});
  const context=typeof p.memoryBrief==='string'?p.memoryBrief.trim():'';
  const card={name,persona:[brief,prompt,base,layers,context].filter(Boolean).join('\n'),gender:c.gender,backchannel:c.backchannel,other_name:c.otherName,relationship:c.relationship,situation:preview?(language==='de'?'Ein kurzes Gespräch zur Stimmprobe. Haru begrüßt die andere Person zuerst.':'A short voice preview. The character greets the other person first.'):(c.situation||(language==='de'?'Ein lockeres Gespräch.':'A conversation.'))};
  ensure(!/<\|(?:im_start|im_end|endoftext)\|>/.test(Object.values(card).join(' ')),'Reserved model tokens are not allowed.');
  ensure(Object.values(card).join(' ').length<=4000,'Character and personality are too long for Haru. Shorten descriptions.');return card;
}
export function renderCard(config,c={},language='en',p={},preview=false,botName=''){
  const t=config.card_templates?.[language];ensure(t?.lead&&t.headers,'Haru does not provide a template for this language.');const card=characterOptions(c,language,p,preview,botName);
  const lines=[t.lead];for(const k of ['persona','name','gender','backchannel','other_name','relationship','situation']){let v=card[k];if(k==='gender'||k==='backchannel')v=t[k]?.[v];if(v&&t.headers[k])lines.push(t.headers[k],String(v));}const result=lines.join('\n');ensure(result.length<=Math.min(config.system_prompt_max_chars??4000,4000),'Character and personality are too long for Haru. Shorten descriptions.');ensure(!/<\|(?:im_start|im_end|endoftext)\|>/.test(result),'Reserved model tokens are not allowed.');return result;
}
