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

export function createBrainRetrieval(client,embedding){
  return async (args,{savedClock=false,savedFacts=false,recentSpeech=[],signal}={})=>{
    signal?.throwIfAborted();
    const request=signal?{...args,signal}:args;
    // A natural question about a partner rarely contains the partner's
    // actual name. Resolve it in the authorized snapshot even without E5.
    const partnerQuestion = /\b(?:mit wem bin ich zusammen|wer ist mein(?:e)? partner(?:in)?|wie hei(?:ßt|sst) mein(?:e)? partner(?:in)?|who am i (?:dating|with)|who(?: is|'s) my (?:partner|spouse))\b/iu.test(args.query);
    if(partnerQuestion && args.users?.length===1 && args.scope && args.limit!==0){
      try{
        const snapshot=await client.snapshot({scope:args.scope,users:args.users,...(signal?{signal}:{})});
        signal?.throwIfAborted();
        const matches=candidates(snapshot).filter(n=>n.subject===args.users[0] &&
          ['partner','partner_name','romantic_partner','spouse'].includes(n.predicate));
        if(matches.length)return {memories:matches.slice(0,args.limit??10).map(({subject,predicate,label})=>
          ({subject,predicate,value:label}))};
      }catch{signal?.throwIfAborted();}
    }
    if(embedding.enabled&&args.users?.length){
      if(!embedding.readyForSearch){
        // Serve the scoped keyword lookup while the embedding worker starts.
        void embedding.warm().catch(()=>{});
        return client.retrieve(request);
      }
      try{
        const snapshot=await client.snapshot({scope:args.scope,users:args.users,...(signal?{signal}:{})});
        signal?.throwIfAborted();
        const eligible=candidates(snapshot);
        // Exact vocabulary matches precede approximate embedding matches.
        const words=s=>' '+(s.toLowerCase().match(/[\p{L}\p{N}]+/gu)??[]).join(' ')+' ';
        const query=words(args.query);
        const exact=eligible.filter(n=>['slang','inside_joke'].includes(n.predicate) &&
          n.label.includes(' = ') && query.includes(words(n.label.split(' = ')[0])));
        const nodes=[...new Set([...exact,...eligible])].slice(0,50);
        if(nodes.length){
          const count = Math.min(args.limit ?? nodes.length,nodes.length);
          const notes = nodes.map(node=>node.label);
          const selected = await embedding.select(args.query,notes,count,signal);
          signal?.throwIfAborted();
          if (Array.isArray(selected) && selected.length===count &&
              selected.every(row=>Number.isInteger(row?.index) && nodes[row.index] && Number.isFinite(row.score)) &&
              new Set(selected.map(row=>row.index)).size===count) {
            const hits=new Map(selected.map(row=>[row.index,row]));
            const order=[...new Set([...exact.slice(0,count).map((_,i)=>i),...hits.keys()])].slice(0,count);
            const memories=order.map(index=>{
              const {label,subject,predicate}=nodes[index];
              const score=hits.get(index)?.score;
              return {value:label,...(score!=null?{score}:{}),...(subject?{subject}:{}),
                ...(typeof predicate==='string' && /^[a-z][a-z0-9_]{0,63}$/i.test(predicate)?{predicate}:{})};
            });
            let directReply;
            if((savedClock||savedFacts)&&args.users.length===1&&snapshot.has_more===false&&eligible.length<=50){
              const ranked=memories.map(memory=>memory.value);
              directReply=verifiedReply(args.query,notes,ranked,{savedClock,savedFacts,recentSpeech});
            }
            return directReply ? {memories,directReply} : {memories};
          }
        }
      }catch{/* Scoped keyword fallback below. */}
    }
    signal?.throwIfAborted();
    return client.retrieve(request);
  };
}
