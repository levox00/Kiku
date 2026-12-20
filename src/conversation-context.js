// Transient evidence only. Never assign a stored identity, infer agreement or
// turn someone else's statement into a self-report.
const topics = [
  /\b(?:lieblingsfarbe|farbe|colou?r)\b/iu,
  /\b(?:lieblingsspiel|spiel(?:e|en)?|game|gaming)\b/iu,
  /\b(?:partner(?:in)?|zusammen|paar|dating|married|verheiratet|spouse|couple)\b/iu,
  /\b(?:wohn(?:e|en|ort)|leb(?:e|en)|live|living|moved|stadt|city)\b/iu,
  /\b(?:name|hei(?:ß|ss)(?:e|t)|nenn(?:e)? mich|call me)\b/iu,
  /\b(?:hobby|hobbys|hobbies)\b/iu,
];
const personalQuestions = [
  /\b(?:was mag ich|welche (?:farbe|spiele) (?:mag|spiele) ich (?:am liebsten|gerne?)|was (?:esse|trinke|spiele|höre|mache) ich (?:gerne?|lieber|am liebsten))\b/iu,
  /\b(?:was (?:ist|sind) mein\p{L}* (?:lieblings\p{L}+|vorlieben|name|hobby)|(?:wo (?:wohne|lebe)|wie hei(?:ß|ss)e|mit wem bin) ich)\b/iu,
  /\b(?:wer ist mein(?:e)? partner(?:in)?|wie hei(?:ß|ss)t mein(?:e)? (?:partner(?:in)?|name))\b/iu,
  /\b(?:what do i (?:like|prefer|enjoy)|what(?:['’]s| is| are) my (?:favou?rite|name|hobby))\b/iu,
  /\b(?:where do i live|who am i (?:dating|with)|who(?: is|['’]s) my (?:partner|spouse))\b/iu,
];
export function asksAboutSelf(text) {
  return personalQuestions.some(pattern=>pattern.test(text));
}

const correction = /^(?:nein|nee|korrektur|ich meinte|no|actually|i meant|correction)\b/iu;
const words = text => text.normalize('NFKC').toLowerCase().match(/[\p{L}\d]+/gu) ?? [];
const filler = new Set('kiku kiko bedeutet heißt heisst meine mein meiner was wie wer wann wieso warum denn doch noch nochmal mal das bei uns für ist sind eine einen ich wir hast du auch hier bitte what why when where who how you that this does mean means about with for the our and are can'.split(' '));

// Preserve chronological order and a six-line cap. Reserve up to two places
// for related speech that would otherwise fall behind unrelated interjections.
export function recentContext(entries, question) {
  if (entries.length<=6) return entries;
  const topic=topics.find(re=>re.test(question));
  const terms=new Set(words(question).filter(word=>word.length>=3 && !filler.has(word)));
  const onTopic=topic ? entries.findLastIndex(row=>topic.test(row.text)) : -1;
  const matches=onTopic>=0 ? onTopic : entries.findLastIndex(row=>words(row.text).some(word=>terms.has(word)));
  if (matches<0) return entries.slice(-6);
  const related=entries[matches];
  const keep=new Set([related]);
  // Keep the speaker's own correction next to its source, even if a different
  // microphone briefly spoke in between. Never attach a stray "no" as a fact.
  const next=entries.slice(matches+1).find(row=>row.userId===related.userId);
  if (next && correction.test(next.text) && next.at-related.at<=15000) keep.add(next);
  for (let i=entries.length-1;i>=0 && keep.size<6;i--) keep.add(entries[i]);
  return entries.filter(row=>keep.has(row));
}
