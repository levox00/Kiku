// Memory and personality heuristics. Pure functions; SQLite persistence lives in store.js.
// Design follows the shared ideas of Mem0 (extract, then reconcile against neighbours),
// Zep (a fact stays true until it is superseded), MemoryBank (Ebbinghaus-style decay and
// reinforcement) and Generative Agents (recency, importance and relevance plus periodic
// reflection). No embeddings or external API are required.
export const MEMORY_KINDS=['fact','preference','event','relationship','boundary','goal','routine','insight'];
export const PRESETS={
  // Deliberately shallow: a preset is a starting flavour, not a full personality.
  // Everything it leaves unset stays available to the adaptive/learned layer.
  warm:{expression:'Open, soft and direct; small reactions and follow-up questions.',humor:'Gentle teasing and warm callbacks.',traits:'Warm, open and a little playful.'},
  tsundere:{expression:'Short, clipped and a little sarcastic; softens when the other person is genuinely upset.',humor:'Dry teasing and deadpan comebacks.'},
  chaotic:{expression:'Expressive, fast and funny; big reactions and playful exaggeration.',humor:'Absurd comparisons and running bits.'},
  calm:{expression:'Measured, clear and quietly warm.',formality:'Relaxed but respectful.'},
  mentor:{expression:'Structured but conversational; challenges assumptions with questions.',humor:'Dry wit and the occasional well-aimed roast.'},
};
const STOP=new Set(('der die das den dem des ein eine einer eines und oder aber wenn dann als auch noch nur schon sehr mehr wie was wer wo warum wieso weil dass ich du er sie es wir ihr mich dich sich mir dir uns euch mein dein sein unser euer the and or but if then than also still only very more how what who where why because that i you he she it we they me my your his her our their this that these those is are was were be been am do does did have has had can could should would will just not no yes').split(' '));
const fold=s=>String(s??'').toLowerCase().normalize('NFKD').replace(/[\u0300-\u036f]/g,'').replace(/ß/g,'ss');
const ID_RE=/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;
const ids=v=>Array.isArray(v)?v.filter(x=>typeof x==='string'&&ID_RE.test(x)).slice(0,12):[];
const tags=v=>Array.isArray(v)?v.filter(x=>typeof x==='string'&&x.trim()).map(x=>x.trim().slice(0,40)).slice(0,12):[];
export function words(v){
  const out=[];for(const raw of fold(v).split(/[^a-z0-9äöü]+/)){if(raw.length<3||STOP.has(raw))continue;out.push(raw);}
  return out;
}
export function similarity(a,b){
  const A=new Set(words(a)),B=new Set(words(b));if(!A.size||!B.size)return 0;
  let hit=0;for(const w of A)if(B.has(w))hit++;return hit/Math.max(A.size,B.size);
}
const clamp=(n,min,max)=>Math.min(max,Math.max(min,Number(n)||0));
const reserved=/<\|(?:im_start|im_end|endoftext)\|>/;
export function memoryMeta(input={},partial=false){
  const out={};
  const has=key=>Object.hasOwn(input,key);
  if(has('kind')||!partial)out.kind=has('kind')&&input.kind?String(input.kind):'fact';
  if(out.kind&&!MEMORY_KINDS.includes(out.kind))throw new Error('Unknown memory kind.');
  if(has('importance')||!partial)out.importance=has('importance')?Math.round(clamp(input.importance,1,5)):3;
  if(has('confidence')||!partial)out.confidence=has('confidence')?+clamp(input.confidence,0,1).toFixed(2):1;
  if(has('pinned'))out.pinned=!!input.pinned;
  if(has('source'))out.source=String(input.source??'').slice(0,40);
  if(has('about')||!partial)out.about=String(input.about??'').trim().slice(0,80);
  if(has('visibility')||!partial){const v=input.visibility??'private';if(!['private','group'].includes(v))throw new Error('Unknown memory visibility.');out.visibility=v;}
  if(has('expiresAt'))out.expiresAt=input.expiresAt==null?null:Number(input.expiresAt);
  if(out.expiresAt!=null&&!Number.isFinite(out.expiresAt))throw new Error('Invalid memory expiry.');
  // Durability and supersession. A memory without these fields is treated as
  // never-superseded and with an importance-derived strength.
  if(has('strength')){const v=Number(input.strength);if(!Number.isFinite(v)||v<0||v>365)throw new Error('Invalid memory strength.');out.strength=v;}
  if(has('validFrom')){const v=Number(input.validFrom);if(!Number.isFinite(v)||v<0)throw new Error('Invalid memory validity.');out.validFrom=v;}
  if(has('validTo')){const v=input.validTo==null?null:Number(input.validTo);if(v!=null&&(!Number.isFinite(v)||v<0))throw new Error('Invalid memory validity.');out.validTo=v;}
  if(has('supersededBy')){const v=input.supersededBy;if(v!=null&&(typeof v!=='string'||!ID_RE.test(v)))throw new Error('Invalid memory supersession.');out.supersededBy=v??null;}
  if(has('links')){if(!Array.isArray(input.links))throw new Error('Invalid memory links.');out.links=ids(input.links);}
  if(has('keywords')){if(!Array.isArray(input.keywords))throw new Error('Invalid memory keywords.');out.keywords=tags(input.keywords);}
  if(has('cluster'))out.cluster=String(input.cluster??'').slice(0,120);
  return out;
}
export function normalizeMemory(row={}){
  return {kind:'fact',importance:3,confidence:1,pinned:false,source:'manual',about:'',visibility:'private',useCount:0,lastUsed:0,strength:0,validFrom:0,validTo:null,supersededBy:null,links:[],keywords:[],cluster:'',...row,...memoryMeta(row,true)};
}
// MemoryBank-style durability: strength is measured in days, so an unimportant
// memory fades within weeks while an important or reinforced one survives months.
export function baseStrength(row){
  const m=normalizeMemory(row);
  return 7+(m.importance??3)*12;
}
export function retrievability(row,now=Date.now()){
  const m=normalizeMemory(row);
  const base=baseStrength(m);
  const strength=Math.max(1,Number(m.strength)>0?Number(m.strength):base)*(m.pinned?2.5:1);
  const ageDays=Math.max(0,(now-(m.lastUsed||m.updated||now))/86400000);
  return +Math.exp(-ageDays/strength).toFixed(4);
}
// A recall strengthens the trace (spacing effect), capped so nothing is immortal.
export function reinforce(row,now=Date.now()){
  const m=normalizeMemory(row);
  const current=Number(m.strength)>0?Number(m.strength):baseStrength(m);
  return {strength:+Math.min(365,current*1.35+0.5).toFixed(2),useCount:(m.useCount??0)+1,lastUsed:now,lastReinforced:now};
}
// Score a stored memory for one query. BM25-style IDF weighting means a rare
// shared word matters more than a common one. Retrievability replaces a fixed
// recency window, and linked memories get a small associative boost.
export function memoryScore(row,queryWords=[],now=Date.now(),opts={}){
  const m=normalizeMemory(row),idf=typeof opts.idf==='function'?opts.idf:()=>1;
  const doc=new Set([...words(m.content+' '+m.category+' '+m.about),...(m.keywords??[])]);
  const q=[...new Set(queryWords)];
  const totalWeight=Number(opts.queryWeight)>0?Number(opts.queryWeight):q.reduce((n,w)=>n+idf(w),0)||1;
  const hit=q.reduce((n,w)=>n+(doc.has(w)?idf(w):0),0);
  const relevance=q.length?hit/totalWeight:0.5;
  const importance=(m.importance??3)/5;
  const recency=retrievability(m,now);
  const usage=Math.min(10,m.useCount??0)/10;
  const link=opts.boost?0.02:0;
  return +(0.40*relevance+0.26*importance+0.18*recency+0.07*usage+(m.about?0.04:0)+(m.pinned?0.03:0)+link).toFixed(4);
}
// Retrieval keeps only facts that are still valid (Zep) and then spreads the
// result set with MMR so eight near-identical memories cannot crowd out the rest.
export function rankMemories(rows,{query='',now=Date.now(),limit=8,boostIds=null}={}){
  const q=words(query),expired=[];
  const live=rows.map(normalizeMemory).filter(r=>{
    if(r.expiresAt&&r.expiresAt<=now){expired.push(r.id);return false;}
    return !r.supersededBy&&(!r.validTo||r.validTo>now);
  });
  const docs=live.map(r=>new Set([...words(r.content+' '+r.category+' '+r.about),...(r.keywords??[])]));
  const df=new Map();for(const d of docs)for(const w of d)df.set(w,(df.get(w)??0)+1);
  const idf=w=>Math.log(1+(live.length+1)/(1+(df.get(w)??0)));
  const qw=[...new Set(q)];
  const queryWeight=qw.reduce((n,w)=>n+idf(w),0)||1;
  const scored=live.map(r=>({...r,score:memoryScore(r,qw,now,{idf,queryWeight,boost:boostIds?.has?.(r.id)})})).sort((a,b)=>b.score-a.score||b.updated-a.updated);
  const picked=[],rest=[...scored],cap=Math.max(1,limit);
  while(rest.length&&picked.length<cap){
    let best=0,bestScore=-1;
    for(let i=0;i<rest.length;i++){
      const sim=picked.length?Math.max(...picked.map(p=>similarity(p.content,rest[i].content))):0;
      const s=rest[i].score*(1-0.6*sim);
      if(s>bestScore){bestScore=s;best=i;}
    }
    picked.push(rest.splice(best,1)[0]);
  }
  return {ranked:picked,expired};
}
// Letta-style core memory: a handful of always-visible facts (pinned, boundaries)
// that do not depend on the current query.
export function coreMemories(rows,{limit=4}={}){
  return rows.map(normalizeMemory)
    .filter(r=>!r.supersededBy&&(!r.validTo||r.validTo>Date.now())&&(r.pinned||(r.kind==='boundary'&&r.importance>=4)))
    .sort((a,b)=>(b.pinned?1:0)-(a.pinned?1:0)||b.importance-a.importance||b.updated-a.updated)
    .slice(0,Math.max(1,limit));
}
// MemoryOS-style heat: one comparable number for importance, freshness and
// reinforcement. Weak memories are surfaced for review, never deleted silently.
export function heat(row,now=Date.now()){
  const m=normalizeMemory(row);
  return +(((m.importance??3)/5)*0.5+retrievability(m,now)*0.35+Math.min(10,m.useCount??0)/10*0.15).toFixed(4);
}
export function evictionCandidates(rows,{limit=8,now=Date.now()}={}){
  return rows.map(normalizeMemory)
    .filter(r=>!r.pinned&&!r.supersededBy&&(!r.validTo||r.validTo>now))
    .map(r=>({...r,heat:heat(r,now)}))
    .sort((a,b)=>a.heat-b.heat||a.updated-b.updated)
    .slice(0,Math.max(1,limit));
}
export function shouldMerge(a,b){
  const left=normalizeMemory(a),right=normalizeMemory(b);
  if(left.category!==right.category)return false;
  if(fold(left.content).trim()===fold(right.content).trim())return true;
  return similarity(left.content,right.content)>=0.82;
}
// Mem0's update phase, expressed as heuristics: NOOP, MERGE, SUPERSEDE or ADD.
// Superseding needs an explicit target id, a shared slot (the same person) plus
// wording overlap, and a contradiction cue unless the wording is nearly equal.
// That keeps "likes guitar" and "likes chess" from replacing each other.
const CONTRADICTION=/\b(?:not|no longer|instead|actually|now|switched|changed|moved|stopped|quit|nicht mehr|jetzt|nun|stattdessen|eigentlich|umgezogen|gewechselt|aufgehört|aufgehoert)\b/i;
export function reconcile(rows,incoming){
  const data=normalizeMemory(incoming);
  if(data.supersededBy)return {action:'noop',target:null,score:0};
  const forced=rows.find(r=>r.id===incoming?.supersedes);
  if(forced)return {action:'supersede',target:forced,score:1};
  let best=null,bestScore=0;
  for(const row of rows){
    const r=normalizeMemory(row);
    if(r.id===data.id||r.supersededBy||(r.validTo&&r.validTo<=Date.now()))continue;
    if(r.category!==data.category)continue;
    if(r.about!==data.about)continue; // never merge or replace facts about different people
    const s=similarity(r.content,data.content);
    if(s>bestScore){bestScore=s;best=r;}
  }
  if(best&&fold(best.content).trim()===fold(data.content).trim())return {action:'noop',target:best,score:bestScore};
  if(best&&bestScore>=0.82)return {action:'merge',target:best,score:bestScore};
  if(best&&data.about&&best.about===data.about&&(bestScore>=0.6||(CONTRADICTION.test(data.content)&&bestScore>=0.3)))return {action:'supersede',target:best,score:bestScore};
  return {action:'add',target:null,score:bestScore};
}
export function supersedePatch(target,newId,now=Date.now()){
  const m=normalizeMemory(target);
  return {validTo:now,supersededBy:newId,strength:m.strength,keywords:m.keywords,links:m.links};
}
export function mergeInto(oldRow,next){
  const a=normalizeMemory(oldRow),b=normalizeMemory(next);
  const content=[a.content,b.content].filter(Boolean).sort((x,y)=>y.length-x.length)[0];
  return {...a,content,about:a.about||b.about,visibility:a.visibility==='group'&&b.visibility==='group'?'group':'private',importance:Math.max(a.importance,b.importance),confidence:Math.max(a.confidence,b.confidence),pinned:a.pinned||b.pinned,useCount:Math.max(a.useCount??0,b.useCount??0),lastUsed:Math.max(a.lastUsed??0,b.lastUsed??0),strength:Math.max(Number(a.strength)||0,Number(b.strength)||0),keywords:[...new Set([...(a.keywords??[]),...(b.keywords??[])])].slice(0,12),links:[...new Set([...(a.links??[]),...(b.links??[])])].slice(0,12),updated:Date.now()};
}
// A-MEM-style write-time linking: return the ids of memories this one is related to.
export function linkCandidates(rows,row,{limit=5,min=0.28}={}){
  const data=normalizeMemory(row);
  return rows.map(normalizeMemory)
    .filter(r=>r.id&&r.id!==data.id&&!r.supersededBy&&(!r.validTo||r.validTo>Date.now()))
    .map(r=>({r,s:similarity(r.content+' '+r.category,data.content+' '+data.category)+(r.category===data.category?0.1:0)}))
    .filter(x=>x.s>=min).sort((a,b)=>b.s-a.s).slice(0,Math.max(1,limit)).map(x=>x.r.id);
}
export function memoryBrief(rows,{language='en',limit=8,maxChars=900,core=[]}={}){
  const de=language==='de';
  const head=de?'Was du über deinen Freund weißt (fließend einbauen, nicht vorlesen und nicht als Liste erwähnen):':'What you remember about your friend (weave it in naturally; do not recite it or mention a list):';
  const coreHead=de?'Dauerhaft wichtig:':'Always relevant:';
  const lines=[];let used=head.length;const seen=new Set();
  if(core.length){
    lines.push(coreHead);
    used+=coreHead.length;
    for(const r of core.slice(0,4)){
      const line='- '+String(r.content).replace(/\s+/g,' ').trim();
      if(used+line.length+1>maxChars)break;
      if(r.id)seen.add(r.id);
      lines.push(line);used+=line.length+1;
    }
  }
  for(const r of rows.slice(0,limit)){
    if(r.id&&seen.has(r.id))continue;
    const line='- ['+r.category+'] '+String(r.content).replace(/\s+/g,' ').trim()+(r.about?' (about '+r.about+')':'');
    if(used+line.length+1>maxChars)break;
    lines.push(line);used+=line.length+1;
  }
  return lines.length?head+'\n'+lines.join('\n'):'';
}
export function peopleBrief(groups,{language='en',limit=6,maxChars=900,participants=[]}={}){
  const de=language==='de';
  const head=(de?'Geteilter Kontext der Teilnehmer (nur nutzen, wenn es passt):':'Shared context from the people in this conversation (only use it when it fits):');
  const who=participants.length?(de?'In diesem Gespraech: ':'In this conversation: ')+participants.filter(p=>p.name).map(p=>p.name).join(', '):'';
  const lines=[];let used=head.length+who.length;
  for(const g of groups){
    for(const r of (g.rows??[]).slice(0,limit)){
      const line='- '+(g.name?g.name+': ':'')+String(r.content).replace(/\s+/g,' ').trim()+(r.about?' (about '+r.about+')':'');
      if(used+line.length+1>maxChars)return [head,who,...lines].filter(Boolean).join('\n');
      lines.push(line);used+=line.length+1;
    }
  }
  return lines.length?[head,who,...lines].filter(Boolean).join('\n'):'';
}
// Generative Agents reflection, without an LLM: group related memories and turn
// a repeated pattern into one insight candidate. The candidate is never invented
// content; it names the cluster and quotes the newest entry.
export function reflect(rows,{now=Date.now(),minCluster=3,maxInsights=4,language='en'}={}){
  const de=language==='de';
  const live=rows.map(normalizeMemory).filter(r=>!r.supersededBy&&(!r.validTo||r.validTo>now)&&r.kind!=='insight');
  const blocked=new Set(rows.map(normalizeMemory).filter(r=>r.kind==='insight'&&r.cluster).map(r=>r.cluster));
  const groups=new Map();
  for(const r of live){
    const key=r.category+'\u0000'+(r.about||'');
    if(!groups.has(key))groups.set(key,{category:r.category,about:r.about,rows:[]});
    groups.get(key).rows.push(r);
  }
  const candidates=[];
  for(const [key,g] of groups){
    if(g.rows.length<minCluster||blocked.has(key))continue;
    const newest=[...g.rows].sort((a,b)=>b.updated-a.updated)[0];
    const latest=String(newest.content).replace(/\s+/g,' ').trim().slice(0,200);
    const content=(de?'Muster: ':'Pattern: ')+g.category+(g.about?' ('+g.about+')':'')+(de?' kommt ': ' appears ')+g.rows.length+(de?' Mal vor. Zuletzt: ':' times. Latest: ')+latest;
    candidates.push({category:g.category,content:content.slice(0,1000),kind:'insight',importance:Math.min(5,Math.max(...g.rows.map(r=>r.importance??3))+(g.rows.length>=5?1:0)),confidence:.7,source:'reflection',about:g.about,visibility:'private',cluster:key,keywords:[g.category,...(g.about?[g.about]:[])],links:g.rows.map(r=>r.id).slice(0,12)});
    if(candidates.length>=maxInsights)break;
  }
  return {candidates,clusters:groups.size};
}
export {fold as foldText};
// Heuristic candidate extraction for text-producing backends. Haru itself is
// speech-to-speech and exposes no transcript, so this is opt-in and never runs
// on raw audio. The caller decides whether candidates are offered or saved.
const CATEGORY_HINTS=[
  ['work',/arbeit|job|chef|kolleg|büro|buero|firma|work|boss|office|company|career/i],
  ['food',/essen|trink|kaffee|tee|bier|wein|restaurant|kochen|food|eat|drink|coffee|tea|beer|cook/i],
  ['hobby',/hobby|spiel|gitarre|musik|sport|laufen|lesen|game|music|guitar|sport|run|read/i],
  ['place',/wohn|lebe|stadt|land|komme aus|live in|from|city|country/i],
  ['relationship',/freund|familie|partner|mutter|vater|bruder|schwester|friend|family|partner|mother|father|brother|sister/i],
  ['preference',/mag|liebe|hasse|bevorzug|like|love|hate|prefer/i],
  ['emotion',/fühle|fuehle|gestresst|müde|muede|glücklich|gluecklich|traurig|angst|feel|stressed|tired|happy|sad|anxious/i],
  ['routine',/jeden tag|morgens|abends|immer|usually|every day|morning|evening/i]
];
const STATEMENT=/(?:^|[.!?]\s+)((?:ich\s+(?:bin|habe|mag|liebe|hasse|arbeite|wohne|komme|fühle|fuehle|möchte|moechte|will|kann|spiele|höre|hoere|lese|trinke|esse)|mein name ist|my name is|i\s+(?:am|have|like|love|hate|work|live|feel|want|can|play|listen|read|drink|eat))[^.!?\n]{3,180})/gi;
export function extractMemories(text,{limit=8}={}){
  const source=String(text??'').replace(/https?:\/\/\S+/g,' ').slice(0,8000);
  const found=[],seen=new Set();
  for(const m of source.matchAll(STATEMENT)){
    const content=m[1].trim().replace(/\s+/g,' ').slice(0,240);
    if(content.length<6||reserved.test(content))continue;
    const key=fold(content);if(seen.has(key))continue;seen.add(key);
    const category=(CATEGORY_HINTS.find(([,re])=>re.test(content))??['general'])[0];
    const kind=category==='relationship'?'relationship':category==='emotion'?'fact':category==='preference'?'preference':'fact';
    found.push({category,content,kind,importance:kind==='relationship'?4:3,confidence:.6,source:'conversation',about:'',visibility:'private'});
    if(found.length>=limit)break;
  }
  return found;
}
export function familiarityLabel(score,language='en'){
  const s=clamp(score,0,100);
  if(language==='de')return s<10?'fremd':s<30?'bekannt':s<60?'vertraut':'eng befreundet';
  return s<10?'stranger':s<30?'acquaintance':s<60?'friend':'close friend';
}
export function bondAfterSession(bond={},seconds=0,now=Date.now()){
  const b={sessions:0,seconds:0,familiarity:0,lastAt:null,...bond};
  const minutes=clamp(seconds/60,0,180);
  return {...b,sessions:b.sessions+1,seconds:b.seconds+Math.round(clamp(seconds,0,4*3600)),familiarity:+clamp(b.familiarity+Math.min(6,minutes*0.35),0,100).toFixed(1),lastAt:now};
}
export function bondAfterIdle(bond={},now=Date.now()){
  const b={sessions:0,seconds:0,familiarity:0,lastAt:null,...bond};
  if(!b.lastAt)return b;
  const days=Math.max(0,(now-b.lastAt)/86400000);
  return {...b,familiarity:+clamp(b.familiarity-Math.max(0,days-3)*1.2,0,100).toFixed(1)};
}
export function moodAfterIdle(mood,now=Date.now()){
  if(!mood?.updated)return mood??null;
  return now-mood.updated>24*3600000?null:mood;
}
export function preset(name){
  const p=PRESETS[String(name??'').toLowerCase()];
  if(!p)throw new Error('Unknown personality preset.');
  return {...p};
}
export const LANGUAGE_NAMES={de:'German',en:'English',es:'Spanish',fr:'French',ja:'Japanese',ko:'Korean',pt:'Portuguese',ru:'Russian',zh:'Chinese'};
// 'auto' follows the user; a code forces the reply language. The card's own
// language only formats the prompt, it never locks what the model answers.
export function languageDirective(mode='auto', metaLanguage='en'){
  const de=metaLanguage==='de', code=String(mode??'auto');
  if(!code||code==='auto')return de?'Antworte in der Sprache, in der die Person spricht (folge der dominanten Sprache); wechsle, wenn sie wechselt.':'Reply in the language the user speaks (follow the dominant language); switch if they switch.';
  const name=LANGUAGE_NAMES[code]??code;
  return de?`Antworte auf ${name} (${code}), auch wenn die Person eine andere Sprache benutzt.`:`Reply in ${name} (${code}) even if the user writes in another language.`;
}
export function personalityBrief({language='en',stable={},adaptive={},mood=null,bond=null,name='',languageMode='auto',includeLanguage=true}={}){
  const de=language==='de',parts=[],who=String(name??'').trim().slice(0,40),role=who?(de?`Du bist ${who}, ein Freund`:`You are ${who}, a friend`):(de?'Du bist ein Freund':'You are a friend');
  // Behaviour guidance, never an identity declaration the model can parrot.
  parts.push(de
    ?`Rolle: ${role} in einem Live-Sprachcall. Sprich wie ein Freund: warm, direkt, locker. Reagiere, necke, widerspreche, scherze, nutze Füllwörter, statt Hilfe-Menüs oder Listen anzubieten. Halte deine Turns kurz. Erinnere dich an das, was dir gesagt wurde, und bring es ein, wenn es passt. Wenn dich jemand fragt, was du bist, antworte kurz und ehrlich - komm von selbst nie darauf zu sprechen.`
    :`Role: ${role} in a live voice call. Talk like a friend: warm, direct, casual. React, tease, disagree, joke, use filler words instead of offering help menus or lists. Keep your turns short. Remember what you were told and bring it up when it fits. If someone asks what you are, answer briefly and honestly - never bring it up unprompted.`);
  if(includeLanguage)parts.push(languageDirective(languageMode, language));
  const f=clamp(bond?.familiarity??0,0,100);
  const behavior=de
    ?(f<10?'Ihr kennt euch kaum. Sei freundlich und neugierig, erfinde keine gemeinsame Geschichte.':f<30?'Ihr lernt euch kennen. Nutze, was du erinnerst, bleib locker und frag nach.':f<60?'Ihr seid befreundet. Neck dich, nutze Callbacks und widersprich ruhig.':'Ihr seid enge Freunde. Nutze Abkürzungen und Insider, frag nach, wie es läuft, und halte auch mal Stille aus.')
    :(f<10?'You barely know each other. Be friendly and curious; do not invent shared history.':f<30?'You are getting to know each other. Use what you remember, keep it light and ask questions.':f<60?'You are friends. Tease, use callbacks and disagree when you actually disagree.':'You are close friends. Use shorthand and inside references, ask how they are doing, and be comfortable with silence.');
  parts.push(behavior);
  if(Object.keys(stable).length||Object.keys(adaptive).length)parts.push(de?'Bleib bei der oben beschriebenen Persönlichkeit; wechsle sie nicht zwischen Turns.':'Stay consistent with the personality above; do not reset or switch it between turns.');
  if(mood?.label)parts.push((de?'Stimmung: ':'Mood: ')+mood.label+(mood.note?' - '+mood.note:''));
  if(bond?.sessions)parts.push(de?'Bisher '+bond.sessions+' gemeinsame Sessions.':'So far, '+bond.sessions+' sessions together.');
  return parts.join('\n');
}
