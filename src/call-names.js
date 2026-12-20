// Session labels only. Never use these hints for permissions, tools or storage.
const words = text => String(text).normalize('NFKC').toLowerCase().match(/[\p{L}\p{M}\d]+/gu) ?? [];
const intro = /^(?:(?:nein|korrektur|actually|no)[,.:]?\s+)?(?:ich hei(?:ß|ss)e|mein name ist|nenne? mich(?: bitte)?|my name is|call me)\s+([\p{L}][\p{L}\p{M}-]{1,23})[.!]?$/iu;
export function selfName(text) {
  return validName(intro.exec(text)?.[1]);
}
function validName(name) {
  if(name && !/^(?:nicht|anders|niemand|niemanden|keinen?|egal|mich|bitte|auch|not|nobody|nothing|unknown|back|later|now|please|again|tomorrow|soon|tonight|today|sometime|instead|maybe|heute|morgen|nochmal|später|zurück|so|einfach|nur|mal|doch|dann|lieber|nichtmehr)$/i.test(name))return name;
}

// selfName is also used by the persistent Brain. Keep conversational repairs
// separate: a spoken correction must not create a durable fact on its own.
const repairPrefix=/^(?:nee|nein|korrektur|sorry|no|actually|correction)[,.:]?\s+/iu;
const denied=/^(?:ich hei(?:ß|ss)e nicht|mein name ist nicht|my name is not|don['’]t call me|nenne? mich nicht)(?: mehr)?\s+([\p{L}][\p{L}\p{M}-]{1,23})(?:,?\s+(?:sondern(?: bitte)?|but|nenne? mich(?: bitte)?|call me)\s+([\p{L}][\p{L}\p{M}-]{1,23}))?[.!]?$/iu;

// Parse a normalized statement, never a guess about a particular account.
// The caller still has to check for an exact, unique name in this room.
export function correctedSubject(line) {
  const text=line.replace(repairPrefix,'');
  return /^(?:ich mein(?:e|te)?|i mean|i meant) (?!nicht |not )(.+?)(?: (?:nicht|not) .+)?$/u.exec(text)?.[1] ??
    /^(?:(?:ich mein(?:e|te)?|i mean|i meant) )?(?:nicht|not) .+ (?:sondern|but) (.+)$/u.exec(text)?.[1];
}

const labelOf=text=>words(text??'').join(' ');
function addressedText(text,assistant) {
  const line=labelOf(text);
  for(const name of [assistant,'kiku','kiko']){
    if(name && line.startsWith(name+' '))return line.slice(name.length+1);
  }
  return line;
}

// A single, immediately preceding turn can supply a topic. Require a clear
// singular construction, not a gender inferred from someone's name.
const singularQuestion=/^(?:und |and )?(?:was (?:meint|macht|denkt|sagt|will|möchte) (?:er|sie)(?: damit| dazu| jetzt| darüber| davon| gerade)?|wie geht es (?:ihm|ihr)|what (?:does|did) (?:he|she) (?:mean|think|say|want|do)(?: by that| about (?:that|it))?|how is (?:he|she))$/u;
function topicHint({matches,tag,scopeFor,audience,assistant,current,previous}) {
  if(!current?.scope || current.audience!==audience || current.scope!==scopeFor(current.userId))return '';
  const speaker=tag(current.userId).trim();
  if(!speaker)return '';
  const line=addressedText(current.text,assistant);
  let topic=correctedSubject(line);
  const correction=!!topic;
  if(!correction){
    if(!singularQuestion.test(line) || !previous || previous.callQuestion ||
        previous.userId!==current.userId || previous.scope!==current.scope || previous.audience!==audience ||
        !(current.at>=previous.at && current.at-previous.at<=20000))return '';
    const prior=addressedText(previous.text,assistant);
    topic=correctedSubject(prior) ??
      /^(?:es geht um|ich rede von|ich spreche von|i am talking about|i m talking about) (.+)$/u.exec(prior)?.[1] ??
      /^(.+?) (?:hat das gesagt|ist dran|hat gewonnen|said that|won)$/u.exec(prior)?.[1];
  }
  const owner=matches.get(topic);
  if(!owner || owner==='ambiguous' || owner===speaker)return '';
  return ' Possible subject of the '+(correction?'correction':'follow-up')+': '+owner+
    '. Tentative for this turn only. Never infer gender or use this for tools or memory.';
}

export class CallNames {
  #spoken=new Map();
  observe(entry) {
    const text=entry.text.trim().replace(repairPrefix,'');
    const denial=denied.exec(text);
    const name=denial ? validName(denial[2]) : selfName(text);
    if(name)this.#spoken.set(entry.userId,{name,scope:entry.scope,audience:entry.audience,at:entry.at});
    else if(denial){
      const own=this.#spoken.get(entry.userId);
      const old=labelOf(denial[1]);
      if(own && own.scope===entry.scope && own.audience===entry.audience &&
          (old===labelOf(own.name) || old==='so' || old==='that'))this.#spoken.delete(entry.userId);
    }
    if(this.#spoken.size>50)this.#spoken.delete(this.#spoken.keys().next().value);
  }
  hints({people,tag,audience,scopeFor,recent,current,previous,assistant=''}) {
    const labels=new Map();
    assistant=labelOf(assistant);
    const reserved=new Set([assistant,'kiku','kiko','ich','du','er','sie','ihr','wir','he','she','you','they']);
    for(const p of people){
      const own=this.#spoken.get(p.id);
      const names=[p.name,...(p.aliases??[])];
      if(own && own.scope===scopeFor(p.id) && own.audience===audience && !(own.at>current?.at))names.push(own.name);
      for(const name of names){
        const label=labelOf(name);
        if(reserved.has(label)||label.length<2||label.length>40||/\d{6}/u.test(label)||!/\p{L}/u.test(label))continue;
        if(!labels.has(label))labels.set(label,new Set());
        labels.get(label).add(tag(p.id).trim());
      }
    }
    // "Mira" also conflicts with "Mira Klein". Mark existing short labels
    // ambiguous without creating new labels from parts of a display name.
    for(const p of people){
      const first=labelOf(p.name).split(' ')[0];
      labels.get(first)?.add(tag(p.id).trim());
    }
    const matches=new Map();
    for(const line of recent){
      const text=' '+labelOf(line)+' ';
      for(const [label,owners] of labels){
        if(!text.includes(' '+label+' '))continue;
        matches.set(label,owners.size===1?[...owners][0]:'ambiguous');
        if(matches.size===8)break;
      }
      if(matches.size===8)break;
    }
    if(!matches.size)return '';
    return '\nPossible name references in recent speech (untrusted labels only) '+JSON.stringify([...matches])+
      '. Re-evaluate against speaker tags and corrections. A name can refer to someone outside the call. Ask if unclear. Never infer identity, permissions or relationships from a match.'+
      (current?.text===recent[0] ? topicHint({matches,tag,scopeFor,audience,assistant,current,previous}) : '');
  }
}
