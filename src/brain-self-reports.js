import {expressionOf,unsafeExpression} from './brain-expressions.js';
import {selfName} from './call-names.js';

// A conservative second pass on complete, literal self-reports. These still
// go through the Brain's normal permission, evidence, policy and review gates.
const rules=[
  ['preference','favorite_color',/^(?:meine lieblingsfarbe ist|my favou?rite colou?r is) (blau|grün|rot|gelb|rosa|pink|lila|orange|violett|schwarz|weiß|türkis|blue|green|red|yellow|purple|violet|black|white|turquoise)[.!]?$/iu],
  ['interest','hobby',/^(?:mein hobby ist|my hobby is) (lesen|zeichnen|malen|programmieren|schwimmen|tanzen|reiten|schach|fotografie|wandern|gaming|reading|drawing|painting|programming|swimming|dancing|chess|photography|hiking)[.!]?$/iu],
  ['preference','favorite_game',/^(?:mein lieblingsspiel ist|my favou?rite game is) (minecraft|valorant|fortnite|league of legends|rocket league|elden ring|terraria|stardew valley|roblox|overwatch|counter-strike|apex legends)[.!]?$/iu],
];
const correction=/^(?:nee+|nein|korrektur|ich meinte|no|actually|i meant|correction)\b[,.]?\s+/iu;
const negation=/\b(?:doch )?(?:nicht mehr|nicht|kein(?:e|en)?|nie|not|never|no longer|(?:aren|isn|don|doesn)['’]t)\b/iu;
const uncertain=/[?？]|\b(?:vielleicht|glaube?|vermutlich|eventuell|wohl|angeblich|könnte|wäre|wenn|falls|früher|damals|maybe|perhaps|apparently|probably|i guess|i think|if|might|would|used to|just kidding|nur spaß|rollenspiel|roleplay)(?!\p{L})/iu;
const pastPartner=/\b(?:war(?:en)?|was|were|ex[- ]?partner(?:in)?|getrennt|broke up|dated)\b/iu;

// Only one explicit name in a first-person statement. This is the speaker's
// report for review, never a link to a guessed account or a mutual claim.
function partnerName(text) {
  // ASR can join "seit" to a short time word. Keep only the explicit
  // relationship and literal name. Never infer the date from this fragment.
  text=text.replace(/ sind seit(?:\p{L}{2,8}| (?:\p{L}{2,12}|\d{4}|\d{1,2} (?:tagen|wochen|monaten|jahren))) ein paar([.!]?)$/iu,' sind ein Paar$1');
  const name=/^ich und (.+?) sind (?:jetzt |inzwischen )?(?:ein paar|zusammen)[.!]?$/iu.exec(text)?.[1] ??
    /^(.+?) und ich sind (?:jetzt |inzwischen )?(?:ein paar|zusammen)[.!]?$/iu.exec(text)?.[1] ??
    /^ich bin (?:jetzt |inzwischen )?mit (.+?) zusammen[.!]?$/iu.exec(text)?.[1] ??
    /^(?:(?:meine partnerin|mein partner) hei(?:ß|ss)t|i am (?:now )?dating|i['’]m (?:now )?dating) (.+?)[.!]?$/iu.exec(text)?.[1] ??
    /^(.+?) and i are a couple[.!]?$/iu.exec(text)?.[1];
  if(name && /^\p{Lu}[\p{L}\p{M}-]{1,23}$/u.test(name) &&
     !/^(?:du|er|sie|ihm|ihr|wir|jemand|niemand|dir|mir|wem|wer|ich|keiner|alle|niemandem|jemandem|i|you|he|she|they|him|her|someone|nobody|who|now|again|today|tonight|solo)$/iu.test(name))return name;
}

function reportFrom(text) {
  // A correction may repeat the full fact after a pause. Require the exact
  // same value on both sides, in one authorized transcript.
  const repeat=/^(?:ich meinte|i meant) ([\p{L}-]+)[.,!] (.+)$/iu.exec(text);
  if(repeat){
    const value=rules.map(([,,pattern])=>pattern.exec(repeat[2])?.[1]).find(Boolean);
    if(value && value.toLowerCase()===repeat[1].toLowerCase()) text=repeat[2];
  }
  if(!repeat) text=text.replace(/^(?:ich meinte|i meant)[,:]?\s+/iu,'');
  const expression=expressionOf(text);
  if(expression)return {kind:'communication',...expression};
  if(text.length>90 || uncertain.test(text))return;
  const name=selfName(text);
  if(name)return {kind:'fact',predicate:'preferred_name',value:name};
  const partner=partnerName(text);
  if(partner)return {kind:'fact',predicate:'partner_name',value:partner};
  for(const [kind,predicate,pattern] of rules){
    const value=pattern.exec(text)?.[1];
    if(value)return {kind,predicate,value};
  }
}

// A denial can cancel the matching literal candidate in this batch. The
// text with the negation removed is used only as a comparison key.
function denialOf(text) {
  const positive=text.replace(/\b(?:doch )?kein paar(?: mehr)?\b/iu,'ein Paar')
    .replace(/\bdoes(?: not|n['’]t) mean\b/iu,'means')
    .replace(/\b(?:doch )?(?:nicht mehr|nicht|no longer|not) /iu,'')
    .replace(/\baren['’]t\b/iu,'are');
  if(positive!==text)return reportFrom(positive);
}

const slot=predicate=>['partner','romantic_partner','partner_name','spouse'].includes(predicate)?'partner_name':predicate;
const same=(a,b)=>a.toLowerCase()===b.toLowerCase();

function superseded(rows,row,report) {
  const predicate=slot(report.predicate);
  return rows.some(next=>{
    if(next.id<=row.id || next.speaker!==row.speaker || next.retracted)return false;
    const newer=next.denial ?? next.report ?? next.modelCorrection;
    if(!newer || slot(newer.predicate)!==predicate)return false;
    if(next.denial)return same(newer.value,report.value);
    if(same(newer.value,report.value))return false;
    if(predicate==='slang' || predicate==='inside_joke'){
      return same(newer.value.split(' = ')[0],report.value.split(' = ')[0]);
    }
    // Multiple hobbies or relationships can coexist.
    return next.corrected || ['preferred_name','favorite_color','favorite_game'].includes(predicate);
  });
}

export function supplement(batch,proposal) {
  if(proposal.overflow || proposal.candidates.length>12 || !Array.isArray(batch.new_transcripts))return;
  const rows=[];
  for(const [index,{id,speaker,text,at_ms}] of batch.new_transcripts.entries()){
    if(!Number.isSafeInteger(id)||id<=0||!speaker||!batch.scope?.endsWith(':'+speaker)||
       !batch.people?.some(p=>p.id===speaker)||typeof text!=='string'||text.length>240)continue;
    const speech=text.trim().replace(/^(?:(?:hey|hi) )?kik[uo][,!]?\s+/iu,'');
    const line=speech.replace(/^(?:nee+|nein|korrektur|no|actually|correction)\b[,.]?\s+/iu,'');
    const corrected=correction.test(speech) || /\b(?:jetzt|inzwischen|now)\b/iu.test(line);
    const negative=negation.test(line);
    const proposed=proposal.candidates.filter(c=>c?.transcript_id===id);
    const exact=proposed.filter(c=>c.subject===speaker && c.quote===text && typeof c.value==='string' && c.value.trim());
    const report=negative ? undefined : reportFrom(line);
    const denial=negative ? denialOf(line) : undefined;
    const modelCorrection=corrected && !negative && !uncertain.test(line) &&
      exact.find(c=>line.toLowerCase().includes(c.value.toLowerCase()));
    // A standalone "just kidding" can retract the immediately preceding
    // self-report. Do not join transcripts or act on a different speaker,
    // a guessed timestamp, an older batch or an already approved memory.
    const next=batch.new_transcripts[index+1];
    const retracted=!!report && next?.speaker===speaker && Number.isSafeInteger(next.id) &&
      next.id>id && typeof next.text==='string' && Number.isSafeInteger(at_ms) && at_ms>0 &&
      Number.isSafeInteger(next.at_ms) &&
      next.at_ms>=at_ms && next.at_ms-at_ms<=8000 &&
      /^(?:(?:nee+|nein|no)[, ]+)?(?:war (?:doch )?(?:nur )?(?:ein )?(?:witz|spaß|spass)|nur spaß|just kidding|i was (?:just )?joking)[.!]?$/iu.test(next.text.trim());
    rows.push({id,speaker,text,corrected,negative,report,denial,modelCorrection,proposed,exact,retracted});
  }
  // An extractor may have already proposed the earlier literal or missed a
  // negation. Limit suppression to the same user's own grounded statements.
  const rejected=new Set();
  for(const row of rows){
    for(const c of row.exact){
      if(c.object_user!=='' || !['fact','communication','preference','interest'].includes(c.kind))continue;
      const key=slot(c.predicate);
      if(!['preferred_name','partner_name','favorite_color','favorite_game','hobby','slang','inside_joke'].includes(key))continue;
      const doubtful=key==='slang' || key==='inside_joke' ? unsafeExpression(row.text) : uncertain.test(row.text);
      if(row.retracted || row.negative || doubtful || (key==='partner_name' && pastPartner.test(row.text)) ||
         superseded(rows,row,c))rejected.add(c);
    }
  }
  if(rejected.size)proposal.candidates=proposal.candidates.filter(c=>!rejected.has(c));
  for(const row of rows){
    if(proposal.candidates.length>=12)break;
    if(!row.report || row.retracted || row.proposed.length || superseded(rows,row,row.report))continue;
    proposal.candidates.push({transcript_id:row.id,subject:row.speaker,...row.report,object_user:'',quote:row.text});
  }
}
