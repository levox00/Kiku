import {test} from 'node:test';
import assert from 'node:assert/strict';
import {SpeechEvidence} from '../src/speech-evidence.js';

function signal(ms,sample) {
  const pcm=Buffer.alloc(48*ms);
  for(let i=0;i<pcm.length/2;i++)pcm.writeInt16LE(Math.round(6500*sample(i,i/24000)),2*i);
  return pcm;
}
const tone=(ms,hz)=>signal(ms,(_,t)=>Math.sin(2*Math.PI*hz*t));
const ring=ms=>signal(ms,(i,t)=>(Math.sin(i*.22)+Math.sin(i*.35))*Math.sin(Math.PI*t*1000/ms));
const vowel=signal(280,(_,t)=>Math.sin(850*t)+.6*Math.sin((3000+500*t)*t)+.25*Math.sin(7900*t));

test('Parakeet rejects hum and ringing by acoustic evidence, not by alphabet',()=>{
  for(const pcm of [tone(1500,140),tone(320,270),ring(160),ring(240),Buffer.concat([tone(300,140),tone(500,195)])]){
    const evidence=new SpeechEvidence();
    evidence.push(Buffer.alloc(6*960));
    evidence.push(pcm.subarray(0,342));
    evidence.push(pcm.subarray(342));
    for(const text of ['Oh.','Uh', '谢谢', 'ありがとう', 'สวัสดี', 'Danke.']){
      assert.equal(evidence.reject(text,0,120+pcm.length/48),true,text);
    }
    assert.ok(evidence.noiseOnly());
  }
});

test('Parakeet rejects a short unvoiced burst but keeps a following word',()=>{
  let seed=13;
  const noise=signal(300,()=>((seed=Math.imul(seed,1664525)+1013904223>>>0)/2147483648-1));
  const evidence=new SpeechEvidence();
  evidence.push(noise);
  assert.ok(evidence.noiseOnly());
  evidence.push(vowel);
  for(const text of ['Ja.', 'Nein!', 'Stopp!', '八', 'はい', 'ใช่', 'Uh, nein.']){
    assert.equal(evidence.reject(text,300,580),false,text);
    assert.equal(evidence.reject(text,0,580),false,text);
  }
  assert.ok(evidence.reject('Ähm.',300,580));
  assert.ok(evidence.reject('Uh',null,null));
});

test('Expired frames cannot reject a later utterance or a different speaker',()=>{
  const a=new SpeechEvidence(15), b=new SpeechEvidence(15);
  a.push(tone(300,200));
  b.push(vowel);
  assert.ok(a.reject('Danke',0,300));
  assert.equal(b.reject('Danke',0,280),false);
  a.push(vowel);
  assert.equal(a.reject('Danke',0,300),false);
  assert.equal(a.reject('Danke',300,580),false);
});
