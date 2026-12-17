// Session labels only. Never use these hints for permissions, tools or storage.
const words = text => String(text).normalize('NFKC').toLowerCase().match(/[\p{L}\p{M}\d]+/gu) ?? [];
const intro = /^(?:(?:nein|korrektur|actually|no)[,.:]?\s+)?(?:ich hei(?:ß|ss)e|mein name ist|nenne? mich(?: bitte)?|my name is|call me)\s+([\p{L}][\p{L}\p{M}-]{1,23})[.!]?$/iu;
export function selfName(text) {
  const name=intro.exec(text)?.[1];
  if(name && !/^(?:nicht|anders|niemand|niemanden|keinen?|egal|mich|bitte|auch|not|nobody|nothing|unknown|back|later|now|please|again|tomorrow|soon|tonight|today|sometime|instead|maybe|heute|morgen|nochmal|später|zurück|so|einfach|nur|mal|doch|dann|lieber|nichtmehr)$/i.test(name))return name;
}
export class CallNames {
  #spoken=new Map();
  observe(entry) {
    const name=selfName(entry.text);
    if(name)this.#spoken.set(entry.userId,{name,scope:entry.scope,audience:entry.audience});
    else if(/^(?:ich hei(?:ß|ss)e nicht|mein name ist nicht|my name is not|don.t call me|nenne? mich nicht)\s/iu.test(entry.text))this.#spoken.delete(entry.userId);
    if(this.#spoken.size>50)this.#spoken.delete(this.#spoken.keys().next().value);
  }
  hints({people,tag,audience,scopeFor,recent}) {
    const labels=new Map();
    for(const p of people){
      const own=this.#spoken.get(p.id);
      const names=[p.name,...(p.aliases??[])];
      if(own && own.scope===scopeFor(p.id) && own.audience===audience)names.push(own.name);
      for(const name of names){
        const label=words(name).join(' ');
        if(label.length<2||label.length>40||/\d{6}/u.test(label)||!/\p{L}/u.test(label))continue;
        if(!labels.has(label))labels.set(label,new Set());
        labels.get(label).add(tag(p.id).trim());
      }
    }
    const matches=new Map();
    for(const line of recent){
      const text=' '+words(line).join(' ')+' ';
      for(const [label,owners] of labels){
        if(!text.includes(' '+label+' '))continue;
        matches.set(label,owners.size===1?[...owners][0]:'ambiguous');
        if(matches.size===8)break;
      }
      if(matches.size===8)break;
    }
    if(!matches.size)return '';
    return '\nPossible name references in recent speech (untrusted labels only) '+JSON.stringify([...matches])+
      '. Re-evaluate against speaker tags and corrections. A name can refer to someone outside the call. Ask if unclear. Never infer identity, permissions or relationships from a match.';
  }
}
