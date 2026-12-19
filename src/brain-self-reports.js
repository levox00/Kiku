import {expressionOf} from './brain-expressions.js';
import {selfName} from './call-names.js';

// A conservative second pass on complete, literal self-reports. These still
// go through the Brain's normal permission, evidence, policy and review gates.
const rules=[
  ['preference','favorite_color',/^(?:meine lieblingsfarbe ist|my favou?rite colou?r is) (blau|grün|rot|gelb|rosa|pink|lila|orange|violett|schwarz|weiß|türkis|blue|green|red|yellow|purple|violet|black|white|turquoise)[.!]?$/iu],
  ['interest','hobby',/^(?:mein hobby ist|my hobby is) (lesen|zeichnen|malen|programmieren|schwimmen|tanzen|reiten|schach|fotografie|wandern|gaming|reading|drawing|painting|programming|swimming|dancing|chess|photography|hiking)[.!]?$/iu],
  ['preference','favorite_game',/^(?:mein lieblingsspiel ist|my favou?rite game is) (minecraft|valorant|fortnite|league of legends|rocket league|elden ring|terraria|stardew valley|roblox|overwatch|counter-strike|apex legends)[.!]?$/iu],
];
export function supplement(batch,proposal) {
  if(proposal.overflow || !Array.isArray(batch.new_transcripts))return;
  for(const {id,speaker,text} of batch.new_transcripts){
    if(proposal.candidates.length>=12)break;
    if(!Number.isSafeInteger(id)||!speaker||!batch.scope?.endsWith(':'+speaker)||
       !batch.people?.some(p=>p.id===speaker)||typeof text!=='string'||
       proposal.candidates.some(c=>c.transcript_id===id))continue;
    const add=(kind,predicate,value)=>proposal.candidates.push({transcript_id:id,subject:speaker,
      kind,predicate,value,object_user:'',quote:text});
    const expression=expressionOf(text);
    if(expression){
      add('communication',expression.predicate,expression.value);
      continue;
    }
    if(text.length>90)continue;
    const name=selfName(text);
    if(name && !/^(?:no|nein|actually|korrektur)\b/iu.test(text)){
      add('fact','preferred_name',name);
      continue;
    }
    for(const [kind,predicate,pattern] of rules){
      const value=pattern.exec(text)?.[1];
      if(value){
        // A later correction accepted by the model must not be undone by
        // this literal fallback. Never transfer evidence across speakers.
        const corrected=proposal.candidates.some(c=>{
          if(c.subject!==speaker || c.predicate!==predicate || c.transcript_id<=id ||
             typeof c.value!=='string' || !c.value.trim())return false;
          const source=batch.new_transcripts.find(t=>t.id===c.transcript_id && t.speaker===speaker);
          if(!source || typeof c.quote!=='string' || source.text!==c.quote || !c.quote.toLowerCase().includes(c.value.toLowerCase()))return false;
          return /^(?:nee|nein|korrektur|ich meinte|no|actually|i meant|correction)\b/iu.test(c.quote) ||
            (predicate!=='hobby' && pattern.test(c.quote));
        });
        if(!corrected)add(kind,predicate,value);
        break;
      }
    }
  }
}
