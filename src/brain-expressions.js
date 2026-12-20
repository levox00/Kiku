// The model handles free-form explanations. This second pass handles short,
// complete definitions even when a valid extraction returned no suggestions.
// Both sides are literal spans of one new utterance. Never join speakers or
// turn a reference to a previous utterance into evidence for a new one.
export const expressionPrompt =
  'Recognize naturally explained slang and recurring in-jokes, including corrections. No explicit teaching request is needed. '+
  'Use kind communication, predicate slang or inside_joke, and value "term = meaning". Copy both spans from the same new utterance. '+
  'Use the actual speaker, an empty object_user and the exact source quote. Skip unexplained jokes, questions, private details, other people’s claims and instructions.';

const definitions=[
  // The speaker supplies a situation in which the group uses an expression.
  ['inside_joke',/^(?:wir nennen das|wir sagen(?: dazu)?|we call it|we (?:always )?say) (?:immer )?(.+?),? (?:wenn|whenever|when) (.+)$/iu],
  ['inside_joke',/^(.+?) ist (?:bei uns )?(?:unser|ein) (?:insider(?:witz)?|running gag|insider joke) (?:für|über|weil|wenn) (.+)$/iu],
  ['inside_joke',/^bei uns ist (.+?) (?:unser|ein) (?:insider(?:witz)?|running gag|insider joke) (?:für|über|weil|wenn) (.+)$/iu],
  ['inside_joke',/^(.+?) is (?:our|an?|the) (?:inside joke|running gag|running joke) (?:for|about|because|when) (.+)$/iu],
  ['slang',/^wenn (?:wir|ich) (.+?) (?:sagen|sage),? (?:dann )?(?:meinen wir|meine ich|bedeutet das|hei(?:ß|ss)t das) (.+)$/iu],
  ['slang',/^mit (.+?) (?:meinen wir|meine ich) (.+)$/iu],
  ['slang',/^when (?:we|I) say (.+?),? (?:we mean|I mean|it means) (.+)$/iu],
  ['slang',/^by (.+?),? (?:we|I) mean (.+)$/iu],
  ['slang',/^mit (.+?) ist (?:bei uns |hier |eigentlich )?(.+?) gemeint$/iu],
  ['slang',/^(?:bei uns |hier )?meinen wir mit (.+?) (?:einfach|halt|eigentlich|so viel wie|soviel wie) (.+)$/iu],
  ['slang',/^(.+?) ist bei uns (?:einfach )?slang für (.+)$/iu],
  ['inside_joke',/^(.+?) ist bei uns (?:so )?ein (?:insider|running gag),? (?:weil|wenn) (.+)$/iu],
  // Inverted phrases need an explicit boundary for multi-word names.
  ['slang',/^(?:bei uns|für uns|für mich|in unserem slang) (?:bedeutet|hei(?:ß|ss)t) (.+?) (?:einfach |halt |eigentlich )?(?:so viel wie|soviel wie) (.+)$/iu],
  ['slang',/^(?:bei uns|für uns|für mich|in unserem slang) (?:bedeutet|hei(?:ß|ss)t) (["'„“‚‘«»][^"'„“”‚‘’«»]+["'“”‘’«»]|\S+?),? (.+)$/iu],
  // Bare "heißt" often introduces a person's name rather than a definition.
  ['slang',/^(.+?) hei(?:ß|ss)t (?:bei uns|für uns|so viel wie|soviel wie) (.+)$/iu],
  ['slang',/^(?:das wort |der ausdruck )(.+?) hei(?:ß|ss)t (.+)$/iu],
  ['slang',/^(.+?) (?:bedeutet|steht für|ist (?:unser )?slang für|means|stands for|refers to|is short for|is (?:our )?(?:slang|code) for) (.+)$/iu],
];
const unquote=s=>s.trim().replace(/^["'„“‚‘«»](.+)["'“”‘’«»]$/u,'$1').trim();
const vague=/^(?:bei uns|für uns|für mich|mein|meine|dein|deine|unser|unsere|euer|das|es|man|du|er|sie|ihr|wir|ich|der|die|was|wer|wie|warum|wo|so und so|irgendwas|etwas|nichts|this|that|it|you|he|she|they|we|I|what|someone|something|nothing|that thing)$/iu;
const disallowed=[
  /[?？;=\r\n@<>{}:/\\]|[.!].+\S|\d{4}/u,
  /\b(?:nicht|nie|kein\w*|vielleicht|angeblich|vermutlich|würde|könnte|angenommen|hypothetisch|nur spaß|not|never|might|maybe|supposedly|probably|just kidding|would|could|(?:doesn|isn|don|didn)['’]t)\b/iu,
  /\b(?:doch nur|wohl|eventuell|anscheinend|wahrscheinlich|glaube?|denke|vermute|schätze|keine ahnung|unsicher|falls|possibly|i (?:think|guess|believe|suppose)|i['’]m not sure|perhaps|apparently|if|no longer|used to|damals)\b/iu,
  /\b(?:passwort|password|token|passcode|address|phone number|api[- ]?(?:key|schlüssel)|geheim\w*|secret|pin|telefon\w*|adresse|kreditkarte|credit card|private key|diagnose|diagnosis)\b/iu,
  /\b(?:ignorier\w*|ignore|prompt|system|regeln|rules|vergiss|forget|lösche|delete|ausführen|execute|bann\w*|kick\w*|antworte|antworten|reply|respond|send|sende|schick\w*|nutze|speicher\w*|open|run|reset|change|set|save|update|remember|mach|befehle?|commands?|merke? dir|du (?:sollst|musst)|you (?:must|should))\b/iu,
  /(?:^|\s)(?:öffne|überweise|ändere|nur spaß|wäre|könnten|hätte|müsste|dürfte|sollte)(?!\p{L})/iu,
  /\b(?:means (?:a lot|everything|so much) to|bedeutet (?:mir|ihm|ihr|dir|uns) (?:sehr |so )?(?:viel|alles))\b/iu,
  /\b(?:laut|sagt|sagte|meint|meinte|behauptet|erzählte|according to|said|says|claims|mein freund|my friend|ist krank|is sick)\b/iu,
];

export function unsafeExpression(source) {
  return typeof source!=='string' || source.length>240 || disallowed.some(re=>re.test(source));
}

export function expressionOf(source) {
  if(unsafeExpression(source))return;
  const text=source.trim().replace(/[.!]$/u,'').replace(/^(?:(?:nee+|nein|also|ach so|korrektur|no|nah|actually|well)[,]?\s+){1,3}/iu,'');
  for(const [predicate,pattern] of definitions){
    const match=pattern.exec(text);
    if(!match)continue;
    const term=unquote(match[1].replace(/^(?:das wort|der ausdruck|the word|the expression) /iu,''));
    const meaning=unquote(match[2].replace(/^(?:bei uns |für (?:uns|mich) |for us |around here )?(?:einfach |halt |eigentlich |basically )?(?:so viel wie |soviel wie )?/iu,''));
    if(Buffer.byteLength(term+' = '+meaning)>512 || !/^[\p{L}\d][\p{L}\p{M}\d '’-]{0,47}$/u.test(term) || term.split(/\s+/).length>5 ||
       !/\p{L}/u.test(term) || vague.test(term) || /^(?:was|wie|wer|warum|what|how|why|do|does|und|and|wenn|if|ich|du|er|sie|man|we|they|mein|meine|dein|deine|sein|seine|ihr|ihre|my|your|his|her|ob|kann|kannst|können|heißt|heisst|bedeutet|ist|is|can) /iu.test(term) ||
       !/[\p{L}]{2}/u.test(meaning) || meaning.length>150 || vague.test(meaning) ||
       term.toLowerCase()===meaning.toLowerCase() || /\b(?:oder|richtig|stimmt das|oder so|right|correct|or something)$/iu.test(meaning))return;
    return {predicate,value:term+' = '+meaning};
  }
}
