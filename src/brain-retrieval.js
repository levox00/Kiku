// Search only data the Brain service returned for the complete current audience.
// Semantic ranking is optional and never replaces the scoped FTS fallback.
export function createBrainRetrieval(client,embedding){
  return async args=>{
    if(embedding.enabled&&args.users?.length){
      try{
        const snapshot=await client.snapshot({scope:args.scope,users:args.users});
        const nodes=(snapshot?.nodes??[]).filter(n=>n.kind==='memory'&&n.status==='active'&&typeof n.label==='string'&&n.label.trim()).slice(0,50);
        if(nodes.length){
          const scores=await embedding.rank(args.query,nodes.map(n=>n.label));
          if(Array.isArray(scores)&&scores.length===nodes.length&&scores.every(Number.isFinite)){
            return {memories:nodes.map((n,i)=>({value:n.label,score:scores[i]})).sort((a,b)=>b.score-a.score).slice(0,args.limit)};
          }
        }
      }catch{/* Scoped keyword fallback below. */}
    }
    return client.retrieve(args);
  };
}
