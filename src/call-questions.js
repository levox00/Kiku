import {correctedSubject} from './call-names.js';

// Narrow, self-contained checks about the live call. Do not treat arbitrary
// second-person questions as an invitation to join a group conversation.
const normalize = text => String(text).normalize('NFKC').toLowerCase().replace(/[^\p{L}\p{M}\p{N}]+/gu,' ').trim();
const greeting = /^(?:hi|hey|hello|hallo|ok|okay|yo) /u;
function questionBody(text, assistant) {
  let line = normalize(text).replace(greeting,'');
  for (const name of [normalize(assistant), 'kiku', 'kiko']) {
    if (!name) continue;
    if (line.startsWith(name+' ')) return line.slice(name.length+1).replace(greeting,'');
    if (line.endsWith(' '+name)) return line.slice(0,-name.length-1);
  }
  return line;
}

export function callQuestion(text, assistant = '') {
  const line = questionBody(text, assistant);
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
  const person = listeners.find(person=>person.id===previous.userId);
  if (previous.userId===current.userId) return de ? 'Zuletzt habe ich dich gehört.' : 'I heard you last.';
  const name = person && spokenName(person,listeners,assistant);
  if (!name) return unsure;
  return de ? 'Zuletzt habe ich '+name+' gehört.' : 'I heard '+name+' last.';
}

// Only identify questions about this room in the present tense. Never turn
// arbitrary references to a person into a guild-wide or historical lookup.
export function liveCallQuestion(text, assistant = '', previousGame = false) {
  const line = questionBody(text,assistant)
    .replace(/^(?:(?:warum|wieso) )?(?:(?:kannst|könntest|willst) du (?:uns |mir )?(?:bitte |denn |eigentlich |nicht |mal )*(?:sagen|verraten)|sag(?: mir| uns)?(?: mal| bitte)*|weißt du) +/u,'')
    .replace(/^(?:why )?(?:(?:can|could|would)(?: t|n t)? you (?:please )?tell (?:me|us)|tell me|do you know) /u,'')
    .replace(/ (?:bitte|please)$/u,'');
  const room = line.replace(/\b(?:mit (?:uns|mir|dir)|bei (?:uns|mir)|mit) (?=im |in )/u,'')
    .replace(/\b(?:jetzt|gerade|aktuell|momentan|denn|eigentlich|noch|alles|hier|right now|currently|now|else|all)\b +/gu,'')
    .replace(/ (?:drin|anwesend|gerade|right now|now)$/u,'')
    .replace(/ (call|voice|anruf) dabei$/u,' $1');
  if (/^(?:wer|wie viele(?: leute| personen| menschen| teilnehmer)?)(?: ist| sind(?: wir)?)? (?:im |in (?:diesem |dem |unserem |dieser |der ))?(?:discord ?)?(?:call|voice(?: chat)?|channel|sprachkanal|sprachchat|anruf|gespräch|runde)(?: ist| sind)?$/u.test(room) ||
      /^wer (?:ist hier|ist da|ist dabei|ist mit dabei|ist im discord|ist online im call|hier ist)$/u.test(room) ||
      /^(?:nenn(?:e)? (?:mir )?|wer sind (?:die )?)(?:die )?teilnehmer (?:im|in diesem|des) (?:discord )?calls?$/u.test(room)) {
    return {kind:'roster', language:'de', count:room.startsWith('wie viele')};
  }
  if (/^(?:who|how many (?:people|participants|members))(?: is| s| are)? (?:in|on) (?:(?:our|the|this|my) )?(?:discord )?(?:call|voice(?: chat| channel)?|channel)(?: with (?:me|us))?$/u.test(room) ||
      /^who (?:is|s) here$/u.test(room) ||
      /^list (?:the )?(?:people|participants|members) in (?:the|this) (?:discord )?call$/u.test(room)) {
    return {kind:'roster', language:'en', count:room.startsWith('how many')};
  }
  const game = line.replace(/ (?:gerade|grade|denn|eigentlich|jetzt|aktuell|im moment|momentan|zurzeit|right now|currently|now)(?= |$)/gu,'');
  const de = /^(?:was|welches spiel|was für ein spiel) (?:spielt|zockt|spiele|zocke|spiel|zock) (.+?)(?: für ein spiel)?$/u.exec(game) ||
    /^(?:was|welches spiel) (.+?) (?:spielt|zockt|spiele|zocke)$/u.exec(game);
  const en = /^(?:what|what game|which game) (?:is|s|am|are) (.+?) playing$/u.exec(game);
  if (de || en) {
    const target = (de || en)[1];
    if (/^(?:du|you|ihr|wir|we|man|man so|ihr zusammen|wir zusammen)$/u.test(target) ||
        /\b(?:morgen|später|gestern|heute abend|als nächstes|gerne?|sonst|normalerweise|usually|tomorrow|next|later|yesterday|tonight)\b/u.test(target) ||
        /\b(?:für|instrument|musik|rolle|film|theater|konzert|gitarre|klavier|radio)\b/u.test(target)) return;
    return {kind:'game', language:de?'de':'en', target};
  }
  if (previousGame) {
    const corrected = correctedSubject(game);
    // Keep ordinary replies ("I mean we could play later") in the dialogue.
    if (corrected && /^[\p{L}][\p{L}\p{M}0-9]{0,31}(?: [\p{L}][\p{L}\p{M}0-9]{0,31})?$/u.test(corrected) &&
        !/^(?:du|you|ihr|wir|we|man|morgen|gestern|heute|später|yesterday|tomorrow|later)\b/u.test(corrected)) {
      return {kind:'game', language:/\b(?:i mean|i meant|not)\b/u.test(game)?'en':'de', target:corrected, correction:true};
    }
    const follow = /^(und|and|what about|how about|was ist mit) (.+)$/u.exec(game);
    if (follow && !/^(?:du|you|ihr|wir|we|was|wie|warum|what|how|why|then|dann|jetzt)\b/u.test(follow[2])) {
      return {kind:'game', language:['und','was ist mit'].includes(follow[1])?'de':'en', target:follow[2], follow:true};
    }
  }
}

function spokenName(person, listeners, assistant) {
  const raw = String(person.name??'').normalize('NFKC');
  // Drop decorative glyphs. Never turn mentions, URLs or an ID into audio.
  if (/[\p{Cc}\p{Cf}<>@]|https?:\/\/|\d{6}/iu.test(raw)) return;
  const name = raw.replace(/[^\p{L}\p{M}0-9_'-]+/gu,' ').trim();
  if (!/^[\p{L}][\p{L}\p{M}0-9 _'-]{0,31}$/u.test(name) ||
      ['kiku','kiko',normalize(assistant)].includes(normalize(name)) ||
      listeners.some(other=>other.id!==person.id && normalize(other.name)===normalize(name))) return;
  return name;
}

const nameLists = {de:new Intl.ListFormat('de'),en:new Intl.ListFormat('en')};

// Aliases are for local comparison only. Return public display names,
// never raw IDs, saved nicknames or a guessed match based on a substring.
export function liveCallAnswer({query, language, userId, listeners, assistant, callGame, previousTarget}) {
  const de = (language==='auto'?query.language:language)==='de';
  const self = listeners.find(p=>p.id===userId);
  if (!self) return {text:de?'Die aktuelle Besetzung kann ich gerade nicht prüfen.':"I can’t verify who’s here right now."};
  if (query.kind==='roster') {
    const count = listeners.length;
    const names = listeners.filter(p=>p!==self).map(p=>spokenName(p,listeners,assistant));
    if (count===1) return {text:de?'Nur du und ich sind im Call.':"It’s just you and me in the call."};
    if (query.count || count>8 || names.some(name=>!name)) {
      return {text:de?'Außer mir sind '+count+' Personen im Call.':'There are '+count+' people in the call besides me.'};
    }
    const list = nameLists[de?'de':'en'].format([de?'Du':'You',...names]);
    return {text:de?list+' seid mit mir im Call.':list+' are in the call with me.'};
  }
  const target = query.target;
  const personal = /^(?:ich|i|me|mir)$/u.test(target);
  const pronoun = /^(?:er|sie|he|she|they|him|her|ihm|ihr)$/u.test(target);
  const matches = listeners.filter(person=>{
    if (personal) return person===self;
    if (pronoun) return !query.correction && person!==self && person.id===previousTarget;
    // Allow a unique spoken first name as well as a complete display name.
    // Never choose between two participants sharing that name.
    const first = normalize(person.name).split(' ')[0];
    return (first.length>=3 && first===target) ||
      [person.name,...(person.aliases??[])].some(label=>label && normalize(label)===target);
  });
  if (matches.length!==1) {
    if (query.follow && !matches.length && !pronoun) return;
    return {text:de?'Wen im Call meinst du genau?':'Who in this call do you mean?'};
  }
  const [person] = matches;
  const targetId = person.id;
  const name = person===self ? (de?'dir':'you') : spokenName(person,listeners,assistant);
  if (!name) return {text:de?'Der Anzeigename ist nicht eindeutig.':'That display name is ambiguous.'};
  let title;
  try { title = callGame?.(targetId); } catch { /* Treat unavailable data as unknown. */ }
  if (!title) return {targetId, text:de?'Für '+name+' sehe ich gerade kein freigegebenes Spiel.':
    'I can’t see a game shared by '+name+' right now.'};
  return {targetId, text:de?'Discord zeigt bei '+name+' gerade „'+title+'“ an.':
    'Discord shows '+title+' for '+name+' right now.'};
}
