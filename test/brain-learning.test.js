import {test} from 'node:test';
import assert from 'node:assert/strict';
import {supplement} from '../src/brain-self-reports.js';

const row=(text,id=1,speaker='a')=>({text,id,speaker});
const candidate=(source,predicate,value,kind='fact')=>({
  transcript_id:source.id,subject:source.speaker,quote:source.text,object_user:'',kind,predicate,value,
});

function learn(lines,candidates=[],context_only=[]) {
  const new_transcripts=lines.map((line,i)=>typeof line==='string'?row(line,i+1):line);
  const batch={scope:'g:a',people:[{id:'a'},{id:'b'}],new_transcripts,context_only};
  const proposal={candidates,overflow:false};
  supplement(batch,proposal);
  return proposal.candidates;
}

test('self-reported partners are literal facts for review, never a guessed Discord account',()=>{
  for(const text of ['Lena und ich sind ein Paar.','Ich und Lena sind ein Paar.',
    'Ich bin mit Lena zusammen.', 'Meine Partnerin heißt Lena.', 'Lena and I are a couple.', "I'm dating Lena."]){
    assert.deepEqual(learn([text]),[candidate(row(text),'partner_name','Lena')],text);
  }
  for(const text of ['Lena und Ben sind ein Paar.', 'Wir sind ein Paar.', 'Ich und sie sind zusammen.',
    'Sie und ich sind ein Paar.', 'Ich bin mit Dir zusammen.', 'We are dating.', 'I am dating Someone.',
    'Vielleicht sind Lena und ich ein Paar.', 'Lena und ich sind ein Paar?', 'Lena und ich waren ein Paar.',
    'Wenn Lena und ich ein Paar wären.', 'Lena und ich sind ein Paar, nur Spaß.',
    'Ich bin mit Lena zusammen, bitte nicht speichern.', 'Ben sagt, Lena und ich sind ein Paar.']){
    assert.deepEqual(learn([text]),[],text);
  }
});

test('same-speaker retractions block stale fallback and stale model suggestions without inventing a replacement',()=>{
  for(const [text,denial,predicate,value,kind] of [
    ['Ich heiße Alex.', 'Ich heiße nicht Alex.', 'preferred_name','Alex'],
    ['Ich und Ben sind ein Paar.', 'Ben und ich sind kein Paar mehr.', 'partner_name','Ben'],
    ['Ich bin mit Ben zusammen.', 'Ich bin nicht mehr mit Ben zusammen.', 'partner','Ben'],
    ['Lena and I are a couple.', "Lena and I aren't a couple.", 'partner_name','Lena'],
    ['Meine Lieblingsfarbe ist blau.', 'Meine Lieblingsfarbe ist nicht mehr blau.', 'favorite_color','blau','preference'],
    ['Waffel bedeutet Pause.', 'Waffel bedeutet nicht Pause.', 'slang','Waffel = Pause','communication'],
  ]){
    const lines=[text,denial];
    assert.deepEqual(learn(lines),[],denial);
    assert.deepEqual(learn(lines,[candidate(row(text),predicate,value,kind)]),[],denial);
  }
});

test('only explicit corrections can replace a relationship or additional hobby',()=>{
  const changed='Nee, ich bin mit Mira zusammen.';
  assert.deepEqual(learn(['Ich bin mit Ben zusammen.',changed]),[candidate(row(changed,2),'partner_name','Mira')]);
  assert.deepEqual(learn(['Ich bin mit Ben zusammen.','Ich bin jetzt mit Mira zusammen.']).map(c=>c.value),['Mira']);
  assert.deepEqual(learn(['Mein Hobby ist Lesen.','Mein Hobby ist Schach.']).map(c=>c.value),['Lesen','Schach']);
  assert.deepEqual(learn(['Mein Hobby ist Lesen.','Korrektur, mein Hobby ist Schach.']).map(c=>c.value),['Schach']);
  assert.deepEqual(learn(['Ich heiße Alex.', 'Nee, ich heiße Jan.']).map(c=>c.value),['Jan']);
  assert.deepEqual(learn(['Meine Lieblingsfarbe ist grün.', 'Meine Lieblingsfarbe ist blau.']).map(c=>c.value),['blau']);
});

test('corrections stay within speaker, transcript order, subject and exact term',()=>{
  const initial=row('Ich heiße Alex.',10);
  const expected=[candidate(initial,'preferred_name','Alex')];
  const denial='Ich heiße nicht Alex.';
  assert.deepEqual(learn([initial,row(denial,11,'b')]),expected);
  assert.deepEqual(learn([initial,row(denial,8)]),expected);
  assert.deepEqual(learn([initial,row('Ich heiße nicht Mira.',11)],[],[row(denial,11)]),expected);
  const first=row('Waffel bedeutet Pause.');
  const second=row('Keks bedeutet Ladezeit.',2);
  const last=row('Nee, bei uns bedeutet Waffel einfach Feierabend.',3);
  assert.deepEqual(learn([first,second,last],[candidate(first,'slang','Waffel = Pause','communication')]),
    [candidate(second,'slang','Keks = Ladezeit','communication'),candidate(last,'slang','Waffel = Feierabend','communication')]);
});

test('spoken wake words, calendar fragments and confirmed repairs preserve the original source',()=>{
  for(const sentence of ['Kiku, ich und Robin sind seit Mai ein Paar.',
    'Kiku, ich und Robin sind seitmal ein paar.', 'Robin und ich sind seit 3 Jahren ein Paar.']){
    assert.deepEqual(learn([sentence]),[candidate(row(sentence),'partner_name','Robin')]);
  }
  for(const text of ['Kiku, ich und Robin sind seit Mai kein Paar.', 'Robin und ich sind seit Mai ein Paar?',
    'Kiku, ich und Robin sind vielleicht ein Paar.', 'Nein, ich meinte blau. Meine Lieblingsfarbe ist grün.']){
    assert.deepEqual(learn([text]),[]);
  }
  const corrected='Nein, ich meinte grün. Meine Lieblingsfarbe ist grün.';
  assert.deepEqual(learn(['Kiku, meine Lieblingsfarbe ist blau.',corrected]),
    [candidate(row(corrected,2),'favorite_color','grün','preference')]);
});

test('a prompt same-microphone joke marker cancels only the immediately prior self-report',()=>{
  const first={...row('Ich bin mit Lena zusammen.'),at_ms:1000};
  const joke={...row('War nur Spaß!',2),at_ms:4200};
  const proposed=candidate(first,'partner_name','Lena');
  assert.deepEqual(learn([first,joke],[proposed]),[]);
  assert.deepEqual(learn([first,{...joke,text:'Just kidding.'}]),[]);
  for(const change of [{speaker:'b'},{at_ms:10001},{at_ms:900},{at_ms:undefined},{text:'War das Spaß?'}]){
    assert.deepEqual(learn([first,{...joke,...change}]),[proposed]);
  }
  assert.deepEqual(learn([first,row('Alles klar.',2),{...joke,id:3}]),[proposed]);
});

test('a model cannot turn a hedged statement or denial into a literal positive',()=>{
  for(const text of ['Ich bin nicht mit Lena zusammen.', 'Vielleicht bin ich mit Lena zusammen.',
    'Lena und ich sind ein Paar?', 'Lena and I used to be a couple.', 'Lena und ich waren ein Paar.',
    'Lena und ich sind ein Paar, nur Spaß.']){
    assert.deepEqual(learn([text],[candidate(row(text),'partner_name','Lena')]),[],text);
  }
  const guess=row('Waffel bedeutet wohl Pause.');
  assert.deepEqual(learn([guess],[candidate(guess,'slang','Waffel = Pause','communication')]),[]);
});
