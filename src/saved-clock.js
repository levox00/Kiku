const months = 'januar februar märz april mai juni juli august september oktober november dezember'.split(' ');
const hours = 'null ein zwei drei vier fünf sechs sieben acht neun zehn elf zwölf dreizehn vierzehn fünfzehn sechzehn siebzehn achtzehn neunzehn zwanzig einundzwanzig zweiundzwanzig dreiundzwanzig'.split(' ');
const datePattern = new RegExp(String.raw`\bam (\d{1,2})\.\s*(${months.join('|')})(?: (\d{4}))?(?![\p{L}\p{N}])`, 'gu');
const questionPattern = /^wann (beginnt|startet|fährt|landet|endet|öffnet|schließt|kommt) (mein(?:e)? .+)\?$/u;
const qualified = /(?<!\p{L})(?:und|oder|aber|nicht|kein\p{L}*|vielleicht|circa|etwa|ungefähr|gegen|wenn|falls|zwischen|frühestens|spätestens|voraussichtlich|abgesagt|verschoben|wohl|eventuell|geplant|vorläufig|ursprünglich|heute|morgen|gestern|danach|davor|statt|meines|meiner|meinem|meinen)(?!\p{L})/u;
const eventPattern = /^(?:[\p{L}]+(?:-[\p{L}]+)*)(?: [\p{L}]+(?:-[\p{L}]+)*){0,7}$/u;
const timePattern = /^(\d{1,2}|[\p{L}]+)(?::(\d{2}))? uhr$/u;
const normalize = text => text.toLocaleLowerCase('de-DE').normalize('NFC').trim().replace(/\s+/gu, ' ');

function parseDates(text) {
  return [...text.matchAll(datePattern)].map(([, day, month, year]) => ({
    day:Number(day), month:months.indexOf(month)+1, year:year ? Number(year) : null,
  }));
}

function removeDates(text) {
  return text.replace(datePattern, ' ').replace(/ +/g, ' ').trim().replace(/ +([?.])$/u, '$1');
}

function relatedDate(a, b) {
  return a.day === b.day && a.month === b.month && (a.year === b.year || a.year === null || b.year === null);
}

export function readSavedClock(question, notes, selected) {
  if (!notes.length || notes.length > 50) return null;
  const text = normalize(question);
  const [date, additional] = parseDates(text);
  if (!date || additional || date.day < 1 || date.day > new Date(Date.UTC(date.year ?? 2000,date.month,0)).getUTCDate()) return null;
  const match = removeDates(text).match(questionPattern);
  if (!match) return null;
  const [, action, event] = match;
  const topic = event.slice(event.indexOf(' ')+1);
  if (!eventPattern.test(topic) || qualified.test(topic)) return null;

  const actions = action === 'beginnt' || action === 'startet' ? ['beginnt', 'startet'] : [action];
  const prefixes = actions.flatMap(verb => [`mein ${topic} ${verb} um `, `meine ${topic} ${verb} um `]);
  let answer = null;
  let retrieved = false;
  for (const raw of notes) {
    const note = normalize(raw);
    const dates = parseDates(note);
    if (dates.length && dates.every(value => !relatedDate(value,date))) continue;
    const content = removeDates(note);
    const words = content.replace(/[^\p{L}\p{N}-]+/gu,' ').trim();
    if (!(` ${words} `).includes(` ${topic} `)) continue;
    const prefix = prefixes.find(value => content.startsWith(value));
    if (dates.length !== 1 || dates[0].year !== date.year || !prefix || qualified.test(content)) return null;
    const time = content.slice(prefix.length).replace(/\.$/u,'').match(timePattern);
    if (!time) return null;
    const [, clock, minutes] = time;
    const hour = /^\d+$/.test(clock) ? Number(clock) : clock === 'eins' ? 1 : hours.indexOf(clock);
    const minute = Number(minutes ?? 0);
    if (hour < 0 || hour > 23 || minute > 59) return null;
    const candidate = `Um ${hour} Uhr${minute ? ` ${minutes}` : ''}.`;
    if (answer !== null && answer !== candidate) return null;
    answer = candidate;
    retrieved ||= selected.includes(raw);
  }
  return retrieved ? answer : null;
}
