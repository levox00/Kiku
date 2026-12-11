const colorSubjects = new Set('fahrrad auto motorrad roller helm rucksack sofa jacke mantel'.split(' '));
const nameSubjects = new Set('bruder schwester mutter vater oma opa tochter sohn hund katze kater pferd papagei'.split(' '));
const colors = 'rot blau grün gelb orange violett lila rosa pink türkis braun beige grau weiß schwarz silber gold dunkelrot dunkelblau dunkelgrün hellblau hellgrün'.split(' ');
const colorValue = new RegExp(`^(?:${colors.join('|')})$`, 'u');
const colorMarker = new RegExp(String.raw`(?<!\p{L})(?:${colors.join('|')}|farbe|farben|anstrich|lackiert|umlackiert|gefärbt|umgefärbt)(?!\p{L})`, 'u');
const nameMarker = /(?<!\p{L})(?:name|namen|heißt|hieß|heissen|heißen|genannt|benannt|umbenannt)(?!\p{L})/u;
const nameValue = /^\p{Lu}\p{Ll}{1,23}(?:-\p{Lu}\p{Ll}{1,23})?$/u;
const unverifiedNames = new Set(['Unbekannt','Anonym','Niemand','Unklar','Offen','Vorläufig']);
const normalize = text => text.normalize('NFC').trim().replace(/\s+/gu,' ');
const lower = text => text.toLocaleLowerCase('de-DE');

function valueAfter(note, prefix, color) {
  if (!lower(note).startsWith(prefix)) return null;
  const value = note.slice(prefix.length);
  if (color) return colorValue.test(lower(value)) ? lower(value) : null;
  return nameValue.test(value) && !unverifiedNames.has(value) ? value : null;
}

export function readSavedFact(question, notes, selected, recentSpeech=[]) {
  if (!notes.length || notes.length > 50) return null;
  const text = lower(normalize(question));
  const color = text.match(/^welche farbe hat (mein(?:e)?) (\p{L}+)\?$/u);
  const name = text.match(/^wie heißt (mein(?:e)?) (\p{L}+)\?$/u);
  const match = color ?? name;
  if (!match) return null;
  const [, owner, subject] = match;
  if (!(color ? colorSubjects : nameSubjects).has(subject)) return null;
  const topic = new RegExp(String.raw`(?<!\p{L})${subject}(?:es|s|n)?(?!\p{L})`, 'u');
  const marker = color ? colorMarker : nameMarker;
  const prefix = `${owner} ${subject} ${color ? 'ist' : 'heißt'} `;

  let correction = null;
  for (const utterance of recentSpeech.toReversed()) {
    const recent = normalize(utterance).replace(/^[^:]+:\s*/u,'');
    const folded = lower(recent);
    if (folded === text || !topic.test(folded) || !marker.test(folded)) continue;
    correction = valueAfter(recent.replace(/\.$/u,''),prefix+'jetzt ',color);
    if (!correction) return null;
    break;
  }
  let answer = null;
  let ranked = false;
  for (const raw of notes) {
    const note = normalize(raw).replace(/\.$/u,'');
    const folded = lower(note);
    if (!topic.test(folded) || !marker.test(folded)) continue;
    const value = valueAfter(note,prefix,color);
    if (!value) return null;
    if (answer !== null && lower(answer) !== lower(value)) return null;
    answer = value;
    ranked ||= selected.includes(raw);
  }
  const finalValue = correction ?? answer;
  return ranked && finalValue ? `${finalValue[0].toLocaleUpperCase('de-DE')+finalValue.slice(1)}.` : null;
}
