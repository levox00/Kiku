import test from 'node:test';
import assert from 'node:assert/strict';
import {replay} from '../setup/simulate-calls.mjs';
import {Cascade} from '../src/cascade.js';

test('a half hour of virtual calls keeps interruptions, identity and recovery separate',async()=>{
  for(const participants of [2,3,5,10]){
    const {ok,stats,rows}=await replay({participants});
    assert.equal(stats.simulatedMs,1800000);
    assert.equal(stats.ingested,600);
    assert.equal(stats.errors,60);
    assert.equal(stats.rejoins,30);
    assert.equal(stats.interruptions,60);
    assert.equal(stats.played,360);
    assert.ok(ok,JSON.stringify(rows.filter(row=>!row.ok).slice(0,2)));
  }
});

test('speaker tags follow identities across nicknames and reordered listeners, then clear on a new audience',async t=>{
  const a={id:'123456789012345671',name:'Alex'},b={id:'123456789012345672',name:'Alex'};
  const people=[a,b],requests=[];
  const c=new Cascade({audience:()=>people,scopeFor:id=>'test:'+id,
    fetchImpl:async(_,opts)=>{
      requests.push(JSON.parse(opts.body).messages);
      return Response.json({choices:[{message:{content:'Got it.'}}]});
    },tts:{sampleRate:24000,async *synthesize(){yield Buffer.alloc(960)}},play:async()=>{}});
  t.after(()=>c.close());
  c.beginSession({sessionId:'discord:one',group:true,ownerId:a.id});
  const say=async(p,text,listenOnly=false)=>{
    c.onTranscript({userId:p.id,name:p.name,text,listenOnly});
    await c.drain();
  };
  await say(a,'I live in Bern.');
  await say(b,'I live in Bonn.',true);
  people.reverse();
  a.name='Ari';
  await say(b,'Where do I live?');
  const prompt=requests.at(-1),last=prompt.at(-1).content;
  assert.match(prompt[0].content,/current speaker is \[P2\]/i);
  assert.doesNotMatch(JSON.stringify(prompt),/Bern/);
  assert.match(last,/\[P2\] Alex.*I live in Bonn/);
  assert.match(last,/\[P2\] Alex: Where do I live/);
  for(const p of people)assert.ok(!JSON.stringify(prompt).includes(p.id));
  // A general group question can still refer to both speakers' statements.
  await say(b,'Which cities did we mention?');
  const group=requests.at(-1);
  assert.match(group[1].content,/^\[P1\] Alex: I live in Bern/);
  assert.match(group.at(-1).content,/\[P2\] Alex.*I live in Bonn/);
  c.audienceChanged();
  await say(a,'What did I say?');
  assert.doesNotMatch(JSON.stringify(requests.at(-1)),/Bern|Bonn/);
});

test('API failure and incomplete output do not enter voice, history or secret-bearing logs',async t=>{
  const frame=x=>'data: '+JSON.stringify(x)+'\n\n';
  const fragment=frame({choices:[{delta:{content:'A partial sentence.'}}]});
  const fail={error:{message:'private-marker'}};
  const cut={choices:[{finish_reason:'length',message:{content:'A partial sentence.'}}]};
  let body;const sent=[],log=[];
  const c=new Cascade({dialog:{apiRoute:()=>({url:'http://127.0.0.1:20128/v1/chat/completions',model:'fixture'})},
    fetchImpl:async()=>typeof body==='string'?new Response(body,{headers:{'content-type':'text/event-stream'}}):Response.json(body),
    audience:()=>[{id:'1',name:'Sam'}],scopeFor:()=> 'lab:1',
    tts:{usesApi:false,sampleRate:24000,async *synthesize(text){sent.push(text);yield Buffer.alloc(960)}},
    play:async()=>{},log:x=>log.push(x)});
  t.after(()=>c.close());
  async function turn(){
    c.onTranscript({userId:'1',text:'Hi there.'});await c.drain();
  }
  for(body of [cut,fail,{choices:[]},'data: [DONE]\n\n',fragment+frame(cut),fragment+frame(fail),'data: {bad}\n\n']){
    c.beginSession({sessionId:'discord:mock',ownerId:'1'});
    await turn();
    assert.equal(c.liveTiming().phase,'failed');
    assert.equal(c.history.length,0);
    assert.deepEqual(sent,[]);
  }
  assert.doesNotMatch(log.join(' '),/private-marker/);
  body=frame({choices:[{delta:{content:'Ready.'}}]}).trim();
  await turn();
  assert.deepEqual(sent,['Ready.']);
  assert.equal(c.failureCounts.has('dialog'),false);
});

test('offline replay report quotes markup in model output as data',async()=>{
  const {callReport}=await import('../setup/call-report.mjs');
  const result=await replay({participants:3,calls:1,turns:10});
  const injected='</script><img src=x onerror=alert(1)>';
  result.rows[0].output=injected;
  const html=callReport(result,['Alex','Alex','Alex'],[]);
  assert.ok(!html.includes(injected));
  assert.equal(JSON.parse(html.match(/<script type="application\/json" id="payload">(.+?)<\/script>/u)[1]).rows[0].output,injected);
});
