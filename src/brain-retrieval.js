import {readSavedClock} from './saved-clock.js';
import {readSavedFact} from './saved-fact.js';

// Search only data the Brain service returned for the complete current audience.
// Semantic ranking is optional and never replaces the scoped FTS fallback.
function candidates(snapshot){
  return (snapshot?.nodes??[])
    .filter(node=>node.kind==='memory'&&node.status==='active'&&typeof node.label==='string'&&node.label.trim());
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
        const nodes=eligible.slice(0,50);
        if(nodes.length){
          const count = Math.min(args.limit ?? nodes.length,nodes.length);
          const selected = await embedding.select(args.query,nodes.map(node=>node.label),count,signal);
          signal?.throwIfAborted();
          if (Array.isArray(selected) && selected.length===count &&
              selected.every(row=>Number.isInteger(row?.index) && nodes[row.index] && Number.isFinite(row.score)) &&
              new Set(selected.map(row=>row.index)).size===count) {
            const memories=selected.map(({index,score})=>({value:nodes[index].label,score}));
            let directReply;
            if((savedClock||savedFacts)&&args.users.length===1&&snapshot.has_more===false&&eligible.length<=50){
              const notes=nodes.map(node=>node.label), ranked=memories.map(memory=>memory.value);
              if(savedClock)directReply=readSavedClock(args.query,notes,ranked);
              if(!directReply&&savedFacts)directReply=readSavedFact(args.query,notes,ranked,recentSpeech);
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
