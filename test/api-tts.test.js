import {test} from 'node:test';
import assert from 'node:assert/strict';
import {mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {studioDiscord, reloadSpeechKey} from '../setup/studio-discord.mjs';
import {loadConfig, safeEnv} from '../setup/config.mjs';
import {safeChildEnv} from '../src/safe-child-env.js';
import {Cascade} from '../src/cascade.js';
import {ResidentModels} from '../src/model-resident.js';
import {activeApiVoice, localVoiceModels} from '../src/models/studio-roster.js';
import {speechApiKeys} from '../src/models/api-tts.js';
import {TtsVoices} from '../src/tts-voices.js';
import {TestStudio} from '../src/test-studio.js';

const keys = {KIKU_FISH_API_KEY:'fish-secret',KIKU_ELEVENLABS_API_KEY:'eleven-secret'};
const fish = {model:'drama-3',voice:'demo-fish'};
const eleven = {model:'eleven_flash_v2_5',voice:'demo-eleven'};
const pcm = Buffer.alloc(2400,7);
function response(data=pcm, mime='audio/pcm') {
  const body = new ReadableStream({start(controller) {
    for (const chunk of [data.subarray(0,1),data.subarray(1,1111),data.subarray(1111)])
      controller.enqueue(chunk);
    controller.close();
  }});
  return new Response(body,{headers:{'content-type':mime}});
}
function fixture(t, fetchImpl=async()=>response(), apiKeys=keys) {
  const root = mkdtempSync(join(tmpdir(),'kiku-tts-'));
  t.after(()=>rmSync(root,{recursive:true,force:true}));
  const config = {root,dataDir:root,apiKeys,fetchImpl,
    spawnImpl:()=>assert.fail('local TTS worker'),probeImpl:()=>assert.fail('local voice probe')};
  return {voices:new TtsVoices(config),root,config};
}

test('Fish fetch combines own and public voices, persists a private cache and preserves it on HTTP failure', async t=>{
  const urls=[];
  const {voices,config,root}=fixture(t,async (url,opts)=>{
    assert.equal(opts.headers.authorization,'Bearer fish-secret');
    assert.equal(opts.body,undefined);
    urls.push(url);
    if(urls.length>3)return new Response('private reply',{status:403});
    return Response.json({items:[{_id:'voice'+urls.length,title:'Demo',state:'trained'},
      {_id:'voice1',title:'duplicate'},{_id:'sk-secret',title:'invalid'}],has_more:urls.length===2,window_limited:true});
  });
  const result=await voices.speechCatalog('api-fish');
  assert.match(urls[0],/self=true/);
  assert.match(urls[2],/page_number=2/);
  assert.deepEqual(result.voices.map(v=>v.group),['Mine','Public','Public']);
  assert.equal(result.limited,true);
  assert.doesNotMatch(readFileSync(join(root,'voices-api-fish.json'),'utf8'),/secret|Bearer/);
  const reopened=new TtsVoices(config);
  assert.deepEqual(await reopened.speechCatalog('api-fish'),result);
  assert.equal(urls.length,3);
  const retry=await reopened.speechCatalog('api-fish',true);
  assert.match(retry.error,/403/);
  assert.doesNotMatch(retry.error,/private/);
  assert.deepEqual(retry.voices,result.voices);
  reopened.replaceApiKey('api-fish','');
  assert.equal((await reopened.speechCatalog('api-fish')).voices,undefined);
});

test('ElevenLabs discovers TTS engines and paged voice buttons without activating or generating audio',async t=>{
  const {voices,config}=fixture(t,async (url,opts)=>{
    assert.equal(opts.headers['xi-api-key'],'eleven-secret');
    assert.equal(opts.body,undefined);
    if(url.endsWith('/v1/models'))return Response.json([{model_id:'eleven_v3',can_do_text_to_speech:true},{model_id:'asr'}]);
    if(url.endsWith('next_page_token=a%2Bb'))return Response.json({voices:[{voice_id:'b',name:'Second'}]});
    return Response.json({voices:[{voice_id:'a',name:'First'}],has_more:true,next_page_token:'a+b'});
  });
  const before=voices.state.model;
  const result=await voices.speechCatalog('api-elevenlabs');
  assert.equal(voices.state.model,before);
  assert.deepEqual(result.models,['eleven_v3']);
  assert.equal(result.voices.length,2);
  const profile={model:result.models[0],voice:result.voices[1].id};
  voices.selectApi('api-elevenlabs',profile);
  const reopened=new TtsVoices(config);
  assert.deepEqual(reopened.state.apiVoices['api-elevenlabs'],profile);
  assert.equal(reopened.configurationIssue(),'');
});

test('empty catalogs and silent or missing PCM report actionable errors without echoing requests',async t=>{
  let count=0;
  const {voices}=fixture(t,async url=>url.includes('/model?')?Response.json({items:[]}):
    response([Buffer.alloc(960),Buffer.alloc(0),Buffer.from('{"error":"private text"}'),pcm][count++]));
  assert.match((await voices.speechCatalog('api-fish')).error,/No voices/);
  voices.selectApi('api-fish',fish);
  for(const pattern of [/silence/,/empty/,/instead of PCM/]){
    await assert.rejects(Array.fromAsync(voices.synthesize('private text')),pattern);
    const alert=voices.view().speechError;
    assert.equal(alert.id,'api-fish');
    assert.match(alert.message,pattern);
    assert.doesNotMatch(alert.message,/private|secret/);
  }
  await Array.fromAsync(voices.synthesize('ok'));
  assert.equal(voices.view().speechError,null);
});

test('OpenRouter joins anonymous price data by exact compatible ID and survives pricing outages', async t=>{
  const chars='hexgrad/kokoro-82m', tokens='google/gemini-2.5-flash-tts', seconds='bytedance-seed/seed-audio-1-5';
  const ids=[chars,tokens,seconds,'demo/free','demo/missing','demo/unknown','demo/invalid'];
  let calls=0,offline=false;
  const {voices,config,root}=fixture(t,async (url,opts)=>{
    if(url.startsWith('https://openrouter.ai/models?'))return new Response('',{status:503});
    calls++;
    assert.deepEqual(opts.headers,{});
    if(url.endsWith('/audio/speech/models'))return Response.json({data:ids.map(id=>({id,output_modalities:[
      {type:'speech',supported_parameters:{response_format:{values:['pcm']},voice:{values:['River']}}}
    ]}))});
    assert.equal(url,'https://openrouter.ai/api/v1/models?output_modalities=speech');
    if(offline)return new Response('private response',{status:503});
    const rate=(id,prompt,completion)=>({id,pricing:{prompt,completion},description:'private response'});
    return Response.json({data:[rate(seconds,'0','0.0025'),rate(chars,'0.00000099','0'),
      rate('demo/free',0,0),rate('demo/unknown','0.001',0),rate('demo/invalid',null,0),
      rate(tokens,'0.0000005','0.00001'),rate('demo/unlisted','0','0')]});
  },{});
  const provider='api-openrouter';
  const list=await voices.speechCatalog(provider);
  assert.equal(list.models.length,ids.length);
  assert.equal(Object.keys(list.prices).length,4);
  assert.equal(list.prices['demo/free'].minute,0);
  assert.equal(list.prices[chars].minute,900*0.00000099);
  assert.equal(list.prices[tokens].minute,225*0.0000005+1500*0.00001);
  assert.equal(list.prices[seconds].minute,0.15);
  const reopened=new TtsVoices(config);
  assert.deepEqual((await reopened.speechCatalog(provider)).prices,list.prices);
  assert.equal(calls,2);
  offline=true;
  const stale=await reopened.speechCatalog(provider,true);
  assert.match(stale.warning,/saved estimates/);
  assert.deepEqual(stale.prices,list.prices);
  assert.equal(stale.pricesStale,true);
  const file=join(root,'voices-api-openrouter.json');
  const raw=readFileSync(file,'utf8');
  assert.doesNotMatch(raw,/private response/);
  const legacy=JSON.parse(raw);
  delete legacy.prices;
  delete legacy.pricesUpdated;
  writeFileSync(file,JSON.stringify(legacy));
  offline=false;
  assert.deepEqual((await new TtsVoices(config).speechCatalog(provider)).prices,list.prices);
  assert.equal(calls,6);
});

test('OpenRouter merges free IDs, implicit voices and display-only batch siblings without paid substitution',async t=>{
  const id='api-openrouter', free='fish-audio/s3-pro:free', second='fish-audio/s2.1-pro-free:free';
  const base='google/gemini-3.8-flash-tts', batch=base+':batch';
  const {voices,config}=fixture(t,async(url,opts)=>{
    if(opts.method==='POST'){
      assert.equal(url,'https://openrouter.ai/api/v1/audio/speech');
      assert.deepEqual(JSON.parse(opts.body),{model:free,input:'Ready.',response_format:'pcm'});
      return response();
    }
    assert.equal(opts.headers.authorization,undefined);
    if(url.endsWith('/audio/speech/models'))return Response.json({data:[{id:base,output_modalities:[
      {type:'speech',supported_parameters:{response_format:{values:['pcm']},voice:{values:['River']}}}
    ]}]});
    if(url.startsWith('https://openrouter.ai/models?'))return new Response('[Example](https://openrouter.ai/'+batch+')',{headers:{'content-type':'text/markdown'}});
    return Response.json({data:[free,second,'demo/a:free','bad/id?key'].map(id=>({
      id,architecture:{output_modalities:['speech']},pricing:{prompt:'0',completion:'0'},
      supported_voices:id==='demo/a:free'?['Alex']:null,
    }))});
  },{KIKU_OPENROUTER_API_KEY:'router-secret'});
  const c=await voices.speechCatalog(id,true);
  assert.deepEqual(c.models,[base,batch,free,second,'demo/a:free'].sort());
  assert.equal(c.prices[free].unit,'free');
  assert.match(c.unavailable[batch],/Batch only/);
  assert.throws(()=>voices.selectApi(id,{model:batch,voice:'River'}),/unavailable/);
  assert.throws(()=>voices.selectApi(id,{model:free,voice:'River'}),/Fish Audio/);
  voices.selectApi(id,{model:second,voice:'a'.repeat(32)});
  voices.selectApi(id,{model:free,voice:''});
  const reopened=new TtsVoices(config);
  assert.equal(reopened.configurationIssue(),'');
  assert.deepEqual(Buffer.concat(await Array.fromAsync(reopened.synthesize('Ready.'))),pcm);
});

test('provider samples stay separate from TTS, reject untrusted URLs and never send API keys to media hosts',async t=>{
  const sample='https://platform.r2.fish.audio/task/example.mp3?private=123';
  const items=[{_id:'one',title:'Demo',samples:[{audio:sample}]},
    {_id:'bad',title:'Bad URL',samples:[{audio:'https://platform.r2.fish.audio.example.org/task/id.mp3'}]}];
  let downloads=0;
  const {voices,config,root}=fixture(t,async(url,opts)=>{
    assert.equal(opts.method,undefined);
    if(url.startsWith('https://api.fish.audio/model?'))return Response.json({items});
    if(url==='https://api.fish.audio/model/one')return Response.json(items[0]);
    if(url.endsWith('/v1/models'))return Response.json([]);
    if(url.includes('/v2/voices'))return Response.json({voices:[{voice_id:'two',name:'Demo',
      preview_url:'https://storage.googleapis.com/eleven-public-prod/voices/two/demo.mp3'}]});
    assert.deepEqual(opts.headers,{});
    assert.equal(opts.redirect,'error');
    downloads++;
    return new Response('private response',{status:404});
  });
  const fish=await voices.speechCatalog('api-fish');
  const eleven=await voices.speechCatalog('api-elevenlabs');
  assert.equal(eleven.voices[0].preview,true);
  assert.equal(fish.voices[0].preview,true);
  assert.equal(fish.voices[1].preview,undefined);
  assert.doesNotMatch(readFileSync(join(root,'voices-api-fish.json'),'utf8'),/private|https:/);
  await assert.rejects(voices.speechPreview('api-fish','bad'),/No preview/);
  await assert.rejects(voices.speechPreview('api-fish','one'),/preview unavailable/);
  await assert.rejects(new TtsVoices(config).speechPreview('api-fish','one'),/preview unavailable/);
  await assert.rejects(voices.speechPreview('api-elevenlabs','two'),/preview unavailable/);
  assert.equal(downloads,3);
});

test('OpenRouter only pairs catalog voices with their own PCM model and keeps the key out of discovery',async t=>{
  const {voices,config}=fixture(t,async (url,opts)=>{
    if(url.endsWith('?output_modalities=speech'))return Response.json({data:[]});
    if(url.endsWith('/models')){
      assert.deepEqual(opts.headers,{});
      const model=(id,voice,format)=>({id,output_modalities:[{type:'speech',supported_parameters:{
        response_format:{values:[format]},voice:{values:[voice]}}}]});
      return Response.json({data:[model('demo/a','en-US:Demo.1','pcm'),model('demo/b','second','pcm'),model('demo/c','third','mp3')]});
    }
    assert.equal(url,'https://openrouter.ai/api/v1/audio/speech');
    assert.equal(opts.headers.authorization,'Bearer router-secret');
    assert.deepEqual(JSON.parse(opts.body),{model:'demo/a',voice:'en-US:Demo.1',input:'Ready.',response_format:'pcm'});
    return response();
  },{KIKU_OPENROUTER_API_KEY:'router-secret'});
  const c=await voices.speechCatalog('api-openrouter');
  assert.deepEqual(c.models,['demo/a','demo/b']);
  assert.throws(()=>voices.selectApi('api-openrouter',{model:'demo/a',voice:'second'}),/select one/);
  voices.selectApi('api-openrouter',{model:'demo/a',voice:'en-US:Demo.1'});
  const reopened=new TtsVoices(config);
  assert.doesNotMatch(JSON.stringify(reopened.view()),/router-secret/);
  assert.deepEqual(Buffer.concat(await Array.fromAsync(reopened.synthesize('Ready.'))),pcm);
});

test('host receives only configured speech secrets, unrelated worker and custom bot environments do not', t=>{
  const {root} = fixture(t);
  const env = {...keys,PATH:'runtime',KIKU_UNKNOWN:'ignore'};
  assert.deepEqual(speechApiKeys({},env),keys);
  assert.deepEqual(speechApiKeys(keys,{KIKU_FISH_API_KEY:''}),{KIKU_ELEVENLABS_API_KEY:'eleven-secret'});
  assert.deepEqual(safeChildEnv(env),{PATH:'runtime',KIKU_UNKNOWN:'ignore'});
  assert.deepEqual(safeEnv(env),{PATH:'runtime'});
  mkdirSync(join(root,'setup'));
  for (const file of ['studio-host.mjs','custom.mjs']) writeFileSync(join(root,'setup',file),'');
  const sample = 'DISCORD_TOKEN=dummy\nDISCORD_GUILD_ID=10000000000000000\nKIKU_FISH_API_KEY=fish-secret\n';
  writeFileSync(join(root,'.env'),sample);
  const loaded = loadConfig(root);
  assert.equal(loaded.cascadeOverrides.KIKU_FISH_API_KEY,(process.env.KIKU_FISH_API_KEY??'fish-secret').trim()||undefined);
  writeFileSync(join(root,'.env'),sample+'BOT_ENTRY=setup/custom.mjs\n');
  assert.equal(loadConfig(root).cascadeOverrides.KIKU_FISH_API_KEY,undefined);
});

test('API voice requires explicit setup, persists only metadata and excludes local jobs and warm-up',async t=>{
  const {voices,config} = fixture(t,async()=>assert.fail('unexpected API request'));
  assert.equal(voices.usesApi,false);
  assert.equal(activeApiVoice(voices.view()).length,0);
  assert.throws(()=>voices.selectModel('api-fish'));
  assert.throws(()=>voices.selectTestVoice('api-fish'),/Activate/);
  for (const bad of [{...fish,model:'other'},{...fish,voice:'../bad'},{...fish,voice:'sk_example'},
    {...fish,voice:keys.KIKU_ELEVENLABS_API_KEY},{...fish,voice:''},eleven]) {
    assert.throws(()=>voices.selectApi('api-fish',bad));
  }
  assert.throws(()=>voices.selectApi('unknown',fish));
  let stopped=false;
  voices.worker = {kill(){stopped=true;}};
  voices.selectApi('api-fish',{...fish,key:'unwanted-secret'});
  assert.ok(stopped);
  assert.equal(voices.worker,null);
  assert.equal(voices.reference(),undefined);
  assert.equal(voices.usesApi,true);
  assert.doesNotThrow(()=>voices.selectTestVoice('api-fish'));
  assert.throws(()=>voices.selectTestVoice('api-elevenlabs'),/Activate/);
  assert.equal(voices.isPiper('api-fish'),false);
  assert.equal(await voices.warmPiper(),false);
  assert.equal(await voices.warmVoxCPM2(),false);
  assert.equal(localVoiceModels(voices.view()).some(m=>m.id.startsWith('tts-api-')),false);
  const rows=activeApiVoice(voices.view());
  assert.equal(rows.length,1);
  assert.equal(rows[0].id,'tts-api-fish');
  assert.equal(rows[0].vramEstimateMb,0);
  assert.equal(rows[0].loaded,false);
  assert.doesNotMatch(JSON.stringify(rows),/demo-fish/);
  for (const text of [readFileSync(voices.file,'utf8'),JSON.stringify(voices),JSON.stringify(voices.view()),voices.draftVoiceKey()])
    assert.doesNotMatch(text,/fish-secret|eleven-secret|unwanted-secret/);
  assert.deepEqual(new TtsVoices(config).state.apiVoices['api-fish'],fish);
  const noKey=new TtsVoices({...config,apiKeys:{}});
  assert.equal(noKey.state.model,'api-fish');
  assert.match(noKey.configurationIssue(),/KIKU_FISH_API_KEY/);
  await assert.rejects(Array.fromAsync(noKey.synthesize('Hello')),/KIKU_FISH_API_KEY/);
  assert.throws(()=>noKey.selectApi('api-elevenlabs',eleven),/KIKU_ELEVENLABS_API_KEY/);
});

test('active speech API satisfies Cascade readiness with zero TTS workers',async t=>{
  const {voices,config}=fixture(t);
  voices.selectApi('api-fish',fish);
  let tts=voices;
  const resident=new ResidentModels({
    roster:async()=>({models:[],apiVoices:activeApiVoice(tts.view())}),
    pipeline:()=> 'cascade',busy:()=>false,gpuProcesses:async()=>new Map(),
  });
  const status=await resident.snapshot();
  assert.equal(status.requirements.find(r=>r.role==='tts').state,'on_demand');
  assert.deepEqual(status.models,[]);
  tts=new TtsVoices({...config,apiKeys:{}});
  assert.equal((await resident.snapshot()).requirements.find(r=>r.role==='tts').state,'needs_voice');
});

test('Fish and ElevenLabs isolate endpoints, models and keys and stream whole 24 kHz samples',async t=>{
  const calls=[];
  const {voices}=fixture(t,async(url,request)=>{calls.push({url,...request}); return response();});
  voices.selectApi('api-fish',fish);
  const chunks=await Array.fromAsync(voices.synthesize('Guten Tag.',{language:'de'}));
  assert.equal(voices.sampleRate,24000);
  assert.deepEqual(chunks.map(c=>c.length),[960,960,480]);
  assert.deepEqual(Buffer.concat(chunks),pcm);
  assert.equal(calls[0].url,'https://api.fish.audio/v1/tts');
  assert.deepEqual(calls[0].headers,{'content-type':'application/json',authorization:'Bearer fish-secret',model:'drama-3'});
  assert.deepEqual(JSON.parse(calls[0].body),{text:'Guten Tag.',reference_id:'demo-fish',format:'pcm',sample_rate:24000});
  voices.selectApi('api-elevenlabs',eleven);
  const audio=await Array.fromAsync(voices.synthesize('Hello.',{language:'en'}));
  assert.deepEqual(Buffer.concat(audio),pcm);
  assert.equal(calls[1].url,'https://api.elevenlabs.io/v1/text-to-speech/demo-eleven/stream?output_format=pcm_24000');
  assert.deepEqual(calls[1].headers,{'content-type':'application/json','xi-api-key':'eleven-secret'});
  assert.deepEqual(JSON.parse(calls[1].body),{text:'Hello.',model_id:eleven.model});
  assert.equal(calls.length,2);
  for (const request of calls) {
    assert.equal(request.method,'POST');
    assert.equal(request.redirect,'error');
  }
});

test('failed API replies do not leak text, response bodies, keys or send fallback requests',async t=>{
  const secret='fish-secret private reply';
  const failures=[
    [()=>new Response(secret,{status:401}),/401/],
    [()=>new Response(secret,{status:429}),/quota/],
    [()=>{throw new Error(secret);},/connection failed/],
    [()=>response(Buffer.from(secret),'application/json'),/PCM/],
    [()=>response(Buffer.alloc(0)),/empty/],
    [()=>response(Buffer.alloc(3)),/incomplete/],
    [()=>response(Buffer.from('RIFF0000')),/unsupported/],
  ];
  let attempts=0;
  const {voices}=fixture(t,async()=>failures[attempts++][0]());
  voices.selectApi('api-fish',fish);
  for (const [,pattern] of failures) {
    await assert.rejects(Array.fromAsync(voices.synthesize(secret)),error=>{
      assert.match(error.message,pattern);
      assert.doesNotMatch(error.message,/secret|private reply/);
      return true;
    });
  }
  assert.equal(attempts,failures.length);
  assert.equal(voices.state.model,'api-fish');
});

test('interruption, provider changes and early playback end abort the HTTP stream', async t=>{
  const signals=[];
  const {voices}=fixture(t,async(url,request)=>{signals.push(request.signal);return response();});
  voices.selectApi('api-fish',fish);
  assert.deepEqual(await Array.fromAsync(voices.synthesize('Ignored.',{signal:AbortSignal.abort()})),[]);
  assert.equal(signals.length,0);
  for (const stop of ['barge-in','change','return']) {
    const controller=new AbortController();
    const iterator=voices.synthesize('Hello.',{signal:controller.signal});
    assert.equal((await iterator.next()).value.length,960);
    assert.equal(signals.at(-1).aborted,false);
    if(stop==='barge-in')controller.abort();
    if(stop==='change')voices.selectApi('api-elevenlabs',eleven);
    if(stop==='return')await iterator.return();
    assert.equal(signals.at(-1).aborted,true);
    assert.equal((await iterator.next()).done,true);
  }
});

test('Cascade holds local drafts and sends only the spoken reply to the API after confirmation',async t=>{
  const calls=[],played=[];
  const {voices}=fixture(t,async(url,request)=>{calls.push(JSON.parse(request.body));return response();});
  voices.selectApi('api-fish',{...fish,model:'s2-pro'});
  const cascade=new Cascade({
    dialog:{fetchImpl:async()=>new Response('data: {"choices":[{"delta":{"content":"<think>Hidden sentence.</think>Your bicycle is purple."}}]}\n\n',
      {headers:{'content-type':'text/event-stream'}})},
    tts:voices,play:async pcm=>played.push(pcm),
    audience:()=>[{id:'20',name:'Alex'}],scopeFor:id=>'10:'+id,language:()=>'en',
    draftDialog:()=>true,draftVoice:()=>!voices.usesApi,
  });
  t.after(()=>cascade.close());
  cascade.beginSession({sessionId:'call',ownerId:'20'});
  const candidate={userId:'20',name:'Alex',streamId:'worker',key:'100:800',text:'What color is my bicycle?'};
  cascade.onCandidate(candidate);
  await cascade.dialogDraft.run;
  assert.equal(calls.length,0);
  assert.equal(played.length,0);
  cascade.onTranscript({...candidate,asrDraftKey:candidate.key});
  await cascade.drain();
  assert.deepEqual(calls.map(c=>c.text),['Your bicycle is purple.']);
  assert.equal(played.length,3);
  assert.equal(voices.worker,null);
});

test('Test Center labels online timing and sends only the response',async t=>{
  const calls=[];
  const {voices}=fixture(t,async(url,request)=>{calls.push(JSON.parse(request.body));return response();});
  voices.selectApi('api-elevenlabs',eleven);
  const studio=new TestStudio({
    isBusy:()=>false,prepare:async()=>{},transcribe:async()=>({audioSec:1,transcript:'private input'}),
    reply:async()=> 'Test reply.',synthesize:(text,options)=>voices.synthesize(text,options),
  });
  studio.start({asrId:'asr-local',dialogId:'dialog-local',ttsId:'tts-api-elevenlabs'});
  for(let i=0;i<100 && studio.status().running;i++)await new Promise(r=>setTimeout(r,1));
  assert.equal(studio.status().phase,'done');
  assert.equal(studio.status().result.mode,'api-sequential');
  assert.equal(studio.status().result.outputAudioSec,0.05);
  assert.deepEqual(calls,[{text:'Test reply.',model_id:eleven.model}]);
  assert.doesNotMatch(JSON.stringify(studio.status()),/secret|private input|Test reply/);
});

test('local key changes apply to the next speech request without selecting or contacting a provider',async t=>{
  const headers=[];
  const {root,voices}=fixture(t,async (_,options)=>{headers.push(options.headers);return response();},{});
  writeFileSync(join(root,'.env.example'),'# sample\nDISCORD_TOKEN=placeholder\n');
  const apply=async(provider,value)=>{
    const request=value ? {action:'save-api-key',provider,value} : {action:'remove-api-key',provider};
    const result=await studioDiscord(request,{root,environment:{}});
    assert.equal(result.ok,true);
    assert.equal(result.providers[provider].saved,!!value);
    reloadSpeechKey(voices,provider,root);
    assert.doesNotMatch(JSON.stringify(voices.view()),/sample-key/);
  };
  const initial=voices.state.model;
  await apply('api-fish','sample-key-1');
  await apply('api-elevenlabs','sample-key-2');
  assert.equal(voices.state.model,initial);
  assert.equal(headers.length,0);
  assert.match(readFileSync(join(root,'.env'),'utf8'),/DISCORD_TOKEN=placeholder/);
  voices.selectApi('api-fish',fish);
  await apply('api-fish','sample-key-3');
  await Array.fromAsync(voices.synthesize('Simulated'));
  assert.equal(headers[0].authorization,'Bearer sample-key-3');
  await apply('api-fish');
  await assert.rejects(Array.fromAsync(voices.synthesize('Simulated')),/API keys/);
  voices.selectApi('api-elevenlabs',eleven);
  await Array.fromAsync(voices.synthesize('Simulated'));
  assert.equal(headers[1]['xi-api-key'],'sample-key-2');
  assert.equal(headers.length,2);
  assert.throws(()=>reloadSpeechKey(voices,'DISCORD_TOKEN',root),/invalid-request/);
});
