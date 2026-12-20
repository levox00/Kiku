import {readSavedClock} from './saved-clock.js';
import {readSavedFact} from './saved-fact.js';

// Search only data the Brain service returned for the complete current audience.
// Semantic ranking is optional and never replaces the scoped FTS fallback.
function candidates(snapshot){
  return (snapshot?.nodes??[])
    .filter(node=>node.kind==='memory'&&node.status==='active'&&typeof node.label==='string'&&node.label.trim());
}

function verifiedReply(query, notes, ranked, {savedClock,savedFacts,recentSpeech}){
  const read = question => (savedClock && readSavedClock(question,notes,ranked)) ||
    (savedFacts && readSavedFact(question,notes,ranked,recentSpeech)) || null;
  const pair = query.trim().match(/^([^?]+\?)\s+(?:und\s+)?([^?]+\?)$/iu);
  if (!pair) return read(query);
  const first = read(pair[1]);
  const second = first && read(pair[2]);
  // One line per complete answer keeps the synthesis boundaries explicit.
  return second ? first + '\n' + second : null;
}

export async function prepareBrainRetrieval(client,embedding,{scope,users,isCurrent=()=>true,signal}){
  if(!embedding.enabled || !scope || users?.length!==1 || signal?.aborted || !isCurrent())return 0;
  const nodes=candidates(await client.snapshot({scope,users,...(signal?{signal}:{})})).slice(0,50);
  if(!nodes.length || signal?.aborted || !isCurrent())return 0;
  return embedding.prime(nodes.map(node=>node.label),isCurrent,signal);
}

// An overloaded E5 worker must leave time for a scoped keyword lookup within
// the voice turn's 2.5 s budget. Cancel queued inference, never the outer turn.
async function rankForVoice(embedding,query,notes,count,outer){
  const deadline=new AbortController();
  const signal=outer ? AbortSignal.any([outer,deadline.signal]) : deadline.signal;
  const stopped=Promise.withResolvers();
  const stop=()=>stopped.resolve(null);
  signal.addEventListener('abort',stop,{once:true});
  const timer=setTimeout(()=>deadline.abort(),350);
  try{
    return await Promise.race([embedding.select(query,notes,count,signal),stopped.promise]);
  }finally{
    clearTimeout(timer);
    signal.removeEventListener('abort',stop);
  }
}

const words=s=>(s.normalize('NFC').toLowerCase().match(/[\p{L}\p{M}\p{N}]+/gu)??[]).join(' ');

function requestedTerm(query){
  const line=query.replace(/^(?:(?:hey|hi) )?kik[uo] /u,'');
  return line.match(/^(?:was (?:bedeutet|hei(?:ß|ss)t)|wofür steht) (?:(?:bei uns|noch ?mal|eigentlich|denn) )*(.+?)(?: bei uns)?$/u)?.[1] ??
    line.match(/^what does (.+?) mean(?: again| here| to us)?$/u)?.[1];
}

function expressionTerm(node){
  if(!['slang','inside_joke'].includes(node.predicate))return '';
  const end=node.label.indexOf(' = ');
  return end>0 ? words(node.label.slice(0,end)) : '';
}

function memory({label,subject,predicate},score){
  return {value:label,...(score!=null?{score}:{}),...(subject?{subject}:{}),
    ...(typeof predicate==='string' && /^[a-z][a-z0-9_]{0,63}$/i.test(predicate)?{predicate}:{})};
}

export function createBrainRetrieval(client,embedding){
  return async (args,{savedClock=false,savedFacts=false,recentSpeech=[],signal}={})=>{
    signal?.throwIfAborted();
    if(args.limit===0)return {memories:[]};
    const request=signal?{...args,signal}:args;
    const semantic=embedding.enabled && args.users?.length;
    const ready=semantic && embedding.readyForSearch;
    if(semantic && !ready)void embedding.warm().catch(()=>{});
    // A natural question about a partner rarely contains the actual name.
    const partnerQuestion=args.users?.length===1 && args.scope &&
      /\b(?:mit wem bin ich (?:(?:denn|eigentlich|gerade|jetzt) )*zusammen|wer ist mein(?:e)? partner(?:in)?|wie hei(?:ßt|sst) mein(?:e)? partner(?:in)?|who am i (?:dating|with)|who(?: is|'s) my (?:partner|spouse))\b/iu.test(args.query);
    if(!partnerQuestion && !ready)return client.retrieve(request);

    // Share only within this lookup. Every turn rechecks the full audience.
    try{
      const snapshot=await client.snapshot({scope:args.scope,users:args.users,...(signal?{signal}:{})});
      signal?.throwIfAborted();
      const eligible=candidates(snapshot);
      if(partnerQuestion){
        const matches=eligible.filter(n=>n.subject===args.users[0] &&
          ['partner','partner_name','romantic_partner','spouse'].includes(n.predicate));
        if(matches.length)return {memories:matches.slice(0,args.limit??10).map(node=>memory(node))};
      }
      if(ready && eligible.length){
        // A question exclusively about a known expression needs no approximate
        // matches. Return attributed records, never a synthesized direct reply.
        const query=words(args.query);
        const term=requestedTerm(query);
        const padded=' '+query+' ';
        const exact=[];
        const definitions=[];
        for(const node of eligible){
          const key=expressionTerm(node);
          if(!key)continue;
          if(key===term)definitions.push(node);
          if(padded.includes(' '+key+' '))exact.push(node);
        }
        if(definitions.length)return {memories:definitions.slice(0,args.limit??10).map(node=>memory(node))};
        const nodes=[...new Set([...exact,...eligible])].slice(0,50);
        const count=Math.min(args.limit??nodes.length,nodes.length);
        if(exact.length>=count)return {memories:exact.slice(0,count).map(node=>memory(node))};
        const notes=nodes.map(node=>node.label);
        const selected=await rankForVoice(embedding,args.query,notes,count,signal);
        signal?.throwIfAborted();
        if(Array.isArray(selected) && selected.length===count &&
            selected.every(row=>Number.isInteger(row?.index) && nodes[row.index] && Number.isFinite(row.score)) &&
            new Set(selected.map(row=>row.index)).size===count){
          const hits=new Map(selected.map(row=>[row.index,row]));
          const order=[...new Set([...exact.map((_,i)=>i),...hits.keys()])].slice(0,count);
          const memories=order.map(index=>memory(nodes[index],hits.get(index)?.score));
          let directReply;
          if((savedClock||savedFacts)&&args.users.length===1&&snapshot.has_more===false&&eligible.length<=50){
            const ranked=memories.map(item=>item.value);
            directReply=verifiedReply(args.query,notes,ranked,{savedClock,savedFacts,recentSpeech});
          }
          return directReply ? {memories,directReply} : {memories};
        }
      }
    }catch(error){
      signal?.throwIfAborted();
      // A refused audience is final. Only operational failures may use FTS.
      if(error?.status===401 || error?.status===403 || error?.code==='brain_bad_argument')throw error;
    }
    signal?.throwIfAborted();
    return client.retrieve(request);
  };
}
