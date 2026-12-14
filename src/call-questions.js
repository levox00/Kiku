// Narrow, self-contained checks about the live call. Do not treat arbitrary
// second-person questions as an invitation to join a group conversation.
const normalize = text => String(text).normalize('NFKC').toLowerCase().replace(/[^\p{L}\p{M}\p{N}]+/gu,' ').trim();
const greeting = /^(?:hi|hey|hello|hallo|ok|okay|yo) /u;
export function callQuestion(text, assistant = '') {
  let line = normalize(text).replace(greeting,'');
  const name = normalize(assistant);
  if (name && line.startsWith(name+' ')) line = line.slice(name.length+1).replace(greeting,'');
  else if (name && line.endsWith(' '+name)) line = line.slice(0,-name.length-1);
  if (/^(?:hörst du mich|kannst du mich(?: jetzt| noch)? hören|kommt mein (?:ton|mikro|mikrofon) an)$/u.test(line)) return 'audio-de';
  if (/^(?:(?:can|do) you hear me(?: now)?|is my mic working|am i audible)$/u.test(line)) return 'audio-en';
  if (/^wer hat (?:gerade |eben |zuletzt |als letztes )?(?:mit dir (?:gesprochen|geredet)|dich angesprochen)$/u.test(line) ||
      /^wer hat (?:gerade|eben|als letztes|zuletzt) gesprochen$/u.test(line)) return 'speaker-de';
  if (/^who (?:was (?:just )?(?:talking|speaking) to you|(?:just )?spoke to you|spoke last|just spoke)$/u.test(line)) return 'speaker-en';
  return '';
}

export function callAnswer({question, language, current, previous, listeners, scopeFor, assistant}) {
  if (!question || !current || !['auto','de','en'].includes(language)) return;
  const de = language==='de' || (language==='auto' && question.endsWith('-de'));
  if (question.startsWith('audio-')) return de ? 'Ja, ich höre dich.' : 'Yes, I can hear you.';
  const unsure = de ? 'Das kann ich gerade nicht sicher zuordnen.' : "I'm not sure who spoke last.";
  // Only the immediately preceding finalized speech is evidence. Never
  // search older messages, saved memories or the roster for a likely guess.
  if (!previous?.heard || previous.audience!==current.audience || current.at-previous.at>90000 ||
      previous.scope!==scopeFor(previous.userId)) return unsure;
  const name = listeners.find(person=>person.id===previous.userId)?.name;
  if (previous.userId===current.userId) return de ? 'Zuletzt habe ich dich gehört.' : 'I heard you last.';
  if (!name || !/^[\p{L}][\p{L}\p{M}0-9 _'-]{0,31}$/u.test(name) || /\d{6}/u.test(name) ||
      normalize(name)===normalize(assistant) || listeners.filter(person=>normalize(person.name)===normalize(name)).length!==1) return unsure;
  return de ? 'Zuletzt habe ich '+name+' gehört.' : 'I heard '+name+' last.';
}
