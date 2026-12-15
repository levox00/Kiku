import {test} from 'node:test';
import assert from 'node:assert/strict';
import {SpokenReply,spokenReply} from '../src/spoken-reply.js';
import {Cascade} from '../src/cascade.js';

test('hidden reasoning stays silent at every stream split, including incomplete tags',()=>{
  for(const [input,expected] of [
    ['<think>One. Two. Three!</think>Ready.','Ready.'],
    ['Hello.<analysis>Hidden.</analysis> Done.','Hello. Done.'],
    ['<thinking>Unfinished sentence.',''],
    ['<think>One.<reasoning>Two.</reasoning>Three.</think>Four.','Four.'],
    ['<|start|>assistant<|channel|>analysis<|message|>Secret.<|end|><|start|>assistant<|channel|>final<|message|>Hi!<|return|>','Hi!'],
    ['Thinking process: Need context.\nFinal answer: Yes.','Yes.'],
    ['Okay, the user is asking for help.</think>Yes.','Yes.'],
    ['I think we should go.','I think we should go.'],
    ['What are you thinking?','What are you thinking?'],
  ]){
    assert.equal(spokenReply(input),expected);
    for(let i=0;i<=input.length;i++){
      const filter=new SpokenReply();
      const result=filter.push(input.slice(0,i))+filter.push(input.slice(i))+filter.push('',true);
      assert.equal(result.trim(),expected,'boundary '+i+' '+input);
    }
    const filter=new SpokenReply();
    assert.equal((Array.from(input,c=>filter.push(c)).join('')+filter.push('',true)).trim(),expected);
  }
});

test('both streaming and JSON responses exclude analysis and reasoning fields',async t=>{
  for(const stream of [false,true]){
    const content='<think>Internal planning. Do not speak.</think>All good.';
    const dialog=new Cascade({dialog:{fetchImpl:async()=>stream?
      new Response([...content].map(token=>'data: '+JSON.stringify({choices:[{delta:{content:token,reasoning_content:'private'}}]})+'\n\n').join(''),
        {headers:{'content-type':'text/event-stream'}}):
      Response.json({choices:[{message:{content,reasoning_content:'private'}}]})}});
    t.after(()=>dialog.close());
    let heard='';
    await dialog.streamDialog([],{controller:new AbortController()},delta=>heard+=delta);
    assert.equal(heard,'All good.');
  }
});

test('German reasoning labels stay hidden across every chunk boundary',()=>{
  for (const input of ['Überlegung: Dies ist intern.\nAntwort: Guten Tag!',
    'Gedankengang: Dies ist intern.\nFinale Antwort: Guten Tag!']){
    for(let i=0;i<=input.length;i++){
      const filter=new SpokenReply();
      assert.equal((filter.push(input.slice(0,i))+filter.push(input.slice(i))+filter.push('',true)).trim(),'Guten Tag!');
    }
  }
  assert.equal(spokenReply('The user is asking for help.'),'The user is asking for help.');
});
