// Protocol tests only. No weights, API credentials, audio files or running services.
import test from 'node:test';
import assert from 'node:assert/strict';
import {EventEmitter} from 'node:events';
import {PassThrough} from 'node:stream';
import {setImmediate as tick} from 'node:timers/promises';
import {mkdtempSync, mkdirSync, rmSync, writeFileSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join, basename} from 'node:path';
import {TtsVoices} from '../src/tts-voices.js';
import {Cascade} from '../src/cascade.js';
import {LiveModelChanges} from '../src/live-model-changes.js';
import {PIPER_VOICES} from '../src/models/piper-voices.js';
import {KOKORO_MODELS} from '../src/models/kokoro-tts.js';
import {QWEN_TTS_MODELS} from '../src/models/qwen-tts.js';

const piper = ['amy','lessac','thorsten',...PIPER_VOICES.map(v=>v.voiceId)];
const workers = new Map([
  ...piper.map(id=>[id,'piper']),
  ...KOKORO_MODELS.map(v=>[v.voiceId,'kokoro']),
  ...QWEN_TTS_MODELS.map(v=>[v.voiceId,'qwen_tts']),
  ['moss','moss'],['zipvoice','zipvoice'],['voxcpm2','voxcpm2'],
  ['chatterbox-turbo','chatterbox'],['drama-3','drama3'],['s2-pro','s2pro'],
]);
const lines = ['The blue train left at noon.', 'I found two apples.', 'The blue train left at noon.'];
const collect = async (v,text,options={})=>Buffer.concat(await Array.fromAsync(v.synthesize(text,options)));

function fixture(t,{reply,fetchImpl=()=>assert.fail('Unexpected API request')}={}) {
  const root=mkdtempSync(join(tmpdir(),'kiku-tts-protocol-'));
  const jobs=[], launches=[];
  const spawnImpl=(exe,args)=>{
    const child=Object.assign(new EventEmitter(),{
      stdin:new PassThrough(),stdout:new PassThrough(),stderr:new PassThrough(),
      kill(){this.killed=true;},
    });
    const script=args.find(s=>s.endsWith('_worker.py'));
    const worker=script && basename(script).replace('_worker.py','');
    launches.push({worker,child,args});
    child.stdin.on('data',data=>{
      const req=worker ? JSON.parse(String(data)) : {text:String(data).trimEnd()};
      const job={req,worker,child,args,send:msg=>child.stdout.write(JSON.stringify(msg)+'\n')};
      jobs.push(job);
      if (reply) return reply(job);
      // A stale packet must never be accepted for a later request. Distinct,
      // constant PCM markers survive all current sample-rate conversions.
      const packet=(id,value)=>({id,pcm:Buffer.alloc(4096,value).toString('base64'),
        ...(worker==='voxcpm2'?{seq:0,rate:48000}:['drama3','s2pro'].includes(worker)?{device:'cuda',rate:44100}:{})});
      job.send(packet(req.id-1,90));
      job.send(packet(req.id,req.id));
      if(worker==='voxcpm2') job.send({id:req.id,done:true});
    });
    return child;
  };
  const v=new TtsVoices({root,dataDir:root,python:'local',piperPython:'piper-python',
    piperExe:'piper-cli',qwenPython:'qwen',chatterPython:'chatter',voxPython:'vox',
    apiKeys:{KIKU_FISH_API_KEY:'synthetic-fish',KIKU_ELEVENLABS_API_KEY:'synthetic-eleven',KIKU_OPENROUTER_API_KEY:'synthetic-router'},
    fetchImpl,spawnImpl});
  t.after(()=>{v.stopWorker();rmSync(root,{recursive:true,force:true});});
  v.available=()=>true;
  v.piperWorkerAvailable=()=>true;
  Object.assign(v.drama,{issue:()=>'',python:'drama',paths:[]});
  Object.assign(v.s2pro,{issue:()=>'',python:'s2pro',paths:[]});
  mkdirSync(v.dir);
  const reference=(model,tag)=>{
    const id=model+'-'+tag;
    if(!v.state.references.some(r=>r.id===id)){
      writeFileSync(join(v.dir,id+'.wav'),'fixture');
      v.state.references.push({model,id,name:id,file:id+'.wav',text:'Reference '+tag+'.'});
    }
    v.selectReference(id,model);
    return join(v.dir,id+'.wav');
  };
  return {v,jobs,launches,reference};
}

test('every local voice routes the current sentence and rejects packets from a previous request', async t=>{
  const {v,jobs,launches,reference}=fixture(t);
  const local=v.view().models.filter(m=>!m.api);
  assert.deepEqual(local.map(m=>m.id).sort(),[...workers.keys()].sort());
  for(const {id,reference:needsRef,languages} of local){
    const worker=workers.get(id);
    v.selectModel(id);
    const language=languages[0];
    const start=jobs.length;
    for(const [index,text] of lines.entries()){
      const tag=index===1?'second':'first';
      const path=needsRef?reference(id,tag):null;
      if(id==='qwen-design')v.savePrompt(id,'Preset '+index,'Speak '+tag+'.');
      const audio=await collect(v,text,{language});
      const job=jobs.at(-1),req=job.req;
      assert.equal(job.worker,worker,id);
      assert.equal(req.id,start+index+1,id);
      assert.equal(req.text,text,id);
      assert.ok(audio.length>0 && audio.every(b=>b===req.id),id);
      if(path)assert.equal(req.path,path,id);
      if(worker==='piper')assert.equal(job.args.at(-1),v.modelPath(id));
      if(worker==='kokoro')assert.equal(job.args.at(-1),String(v.kokoroSpec(id).sid));
      if(worker==='qwen_tts'||worker==='voxcpm2')assert.equal(req.language,language);
      if(worker==='qwen_tts')assert.ok(job.args.includes(join(v.root,'models',v.qwenSpec(id).dir)));
      if(id==='qwen-design')assert.equal(req.prompt,'Speak '+tag+'.');
      if(id==='zipvoice'||(worker==='qwen_tts'&&needsRef))assert.equal(req.transcript,'Reference '+tag+'.');
    }
    assert.equal(jobs.length-start,lines.length,id);
  }
  assert.equal(launches.length,local.length);
  assert.ok(launches.slice(0,-1).every(p=>p.child.killed));
});

test('each speech API model and voice gets fresh input, including a return to the first sentence',async t=>{
  const requests=[];
  const {v,launches}=fixture(t,{fetchImpl:async(url,request)=>{
    if(url.endsWith('/audio/speech/models'))return Response.json({data:[{id:'demo/tts',output_modalities:[
      {type:'speech',supported_parameters:{response_format:{values:['pcm']},voice:{values:['demo-0','demo-1']}}}]}]});
    requests.push({url,headers:request.headers,body:JSON.parse(request.body)});
    return new Response(Buffer.alloc(1920,requests.length),{headers:{'content-type':'audio/pcm'}});
  }});
  await v.speechCatalog('api-openrouter');
  const providers=v.view().models.filter(m=>m.api);
  assert.deepEqual(providers.map(p=>p.id).sort(),['api-elevenlabs','api-fish','api-openrouter']);
  for(const {id,api} of providers){
    for(const model of api.models){
      for(const [i,text] of lines.entries()){
        const voice='demo-'+(i%2);
        v.selectApi(id,{model,voice});
        const expected=requests.length+1;
        const audio=await collect(v,text,{language:'en'});
        assert.equal(requests.length,expected);
        const {url,headers,body}=requests.at(-1);
        assert.equal(body.text??body.input,text);
        if(id==='api-openrouter'){
          assert.equal(body.model,model);
          assert.equal(body.voice,voice);
        }else if(id==='api-fish'){
          assert.equal(headers.model,model);
          assert.equal(body.reference_id,voice);
        }else{
          assert.equal(body.model_id,model);
          assert.equal(new URL(url).pathname,'/v1/text-to-speech/'+voice+'/stream');
        }
        assert.deepEqual(audio,Buffer.alloc(1920,expected));
      }
    }
  }
  assert.equal(launches.length,0);
});

test('a late MOSS packet after interruption cannot become the next Piper or MOSS reply',async t=>{
  const {v,jobs,reference}=fixture(t,{reply:()=>{}});
  reference('moss','first');
  v.selectModel('moss');
  const controller=new AbortController();
  const first=collect(v,lines[0],{signal:controller.signal});
  await tick();
  controller.abort();
  await assert.rejects(first,/aborted/);
  v.selectModel('amy');
  const second=collect(v,lines[1]);
  await tick();
  const send=(job,value)=>job.send({id:job.req.id,pcm:Buffer.alloc(40,value).toString('base64')});
  send(jobs[0],9);
  send(jobs[1],2);
  assert.deepEqual(await second,Buffer.alloc(40,2));
  v.selectModel('moss');
  const third=collect(v,'A new topic.');
  await tick();
  send(jobs[0],9);
  send(jobs[2],3);
  assert.deepEqual(await third,Buffer.alloc(40,3));
  assert.deepEqual(jobs.map(j=>[j.worker,j.req.text]),
    [['moss',lines[0]],['piper',lines[1]],['moss','A new topic.']]);
});

test('Piper CLI fallback always receives the failing sentence and no previous output',async t=>{
  const {v,jobs}=fixture(t,{reply:job=>{
    if(job.worker)return job.send({id:job.req.id,error:'fixture worker unavailable'});
    job.child.stdout.end(Buffer.alloc(100,jobs.length));
    job.child.emit('exit',0);
  }});
  v.selectModel('amy');
  for(const [i,text] of lines.entries()){
    const output=await collect(v,text);
    assert.ok(output.length && output.every(b=>b===(i+1)*2));
    assert.deepEqual(jobs.slice(-2).map(j=>j.req.text),[text,text]);
  }
});

test('a live voice change drains the cancelled turn and forwards only the new dialogue to playback',async t=>{
  const started=Promise.withResolvers();
  const {v,jobs,reference}=fixture(t,{reply:job=>{
    if(job.worker==='moss')started.resolve(job);
    else job.send({id:job.req.id,pcm:Buffer.alloc(960,4).toString('base64')});
  }});
  reference('moss','active');
  v.selectModel('moss');
  const played=[];
  let count=0;
  const cascade=new Cascade({
    dialog:{fetchImpl:async()=>Response.json({choices:[{message:{content:lines[count++]}}]})},
    tts:v, audience:()=>[{id:'1'}], scopeFor:()=> '2:1',
    play:async (pcm,meta)=>{meta.onFirstPlayout?.();played.push(pcm);},
  });
  cascade.beginSession({sessionId:'test',ownerId:'1'});
  t.after(()=>cascade.close());
  const session={pipeline:'cascade',output:{clear(){played.length=0;}}};
  const changes=new LiveModelChanges({live:{lease:{current:session}},cascade,tts:v});
  cascade.onTranscript({userId:'1',text:'When did the train leave?'});
  const delayed=await started.promise;
  await changes.selectVoice(session,()=>v.selectModel('amy'));
  delayed.send({id:delayed.req.id,pcm:Buffer.alloc(960,9).toString('base64')});
  cascade.onTranscript({userId:'1',text:'What fruit did you find?'});
  await cascade.drain();
  assert.deepEqual(jobs.map(j=>[j.worker,j.req.text]),[['moss',lines[0]],['piper',lines[1]]]);
  assert.deepEqual(played,[Buffer.alloc(960,4)]);
  assert.deepEqual(cascade.history.filter(m=>m.role==='assistant').map(m=>m.content),[lines[1]]);
});

test('a provider response that arrives after changing to local TTS yields no stale packets',async t=>{
  const delayed=Promise.withResolvers();
  const {v,jobs}=fixture(t,{fetchImpl:()=>delayed.promise});
  v.selectApi('api-fish',{model:'s2-pro',voice:'demo'});
  const old=collect(v,lines[0]);
  await tick();
  v.selectModel('amy');
  const fresh=await collect(v,lines[1]);
  delayed.resolve(new Response(Buffer.alloc(960,9),{headers:{'content-type':'audio/pcm'}}));
  assert.deepEqual(await old,Buffer.alloc(0));
  assert.deepEqual(fresh,Buffer.alloc(4096,1));
  assert.equal(jobs[0].req.text,lines[1]);
});
