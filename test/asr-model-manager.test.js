import {execFileSync} from 'node:child_process';
import {existsSync, readFileSync, readdirSync} from 'node:fs';
import {inspectAudio} from '../src/audio.js';
import {TestStudio} from '../src/test-studio.js';
import {test} from 'node:test';
import {ASR_MODELS as speechRecognitionCatalog} from '../src/models/asr-catalog.js';
import assert from 'node:assert/strict';
import {mkdtempSync,mkdirSync,writeFileSync,rmSync,truncateSync} from 'node:fs';
import {join} from 'node:path';
import {tmpdir} from 'node:os';
import {AsrModels} from '../src/models/asr-manager.js';

// A real PCM WAV with an odd-length metadata chunk exercises RIFF padding.
function pcmWav({seconds=1,rate=16000,channels=1,bits=16}={}){
 const fmt=Buffer.alloc(24);fmt.write('fmt ',0);fmt.writeUInt32LE(16,4);fmt.writeUInt16LE(1,8);fmt.writeUInt16LE(channels,10);
 fmt.writeUInt32LE(rate,12);fmt.writeUInt32LE(rate*channels*bits/8,16);fmt.writeUInt16LE(channels*bits/8,20);fmt.writeUInt16LE(bits,22);
 const metadata=Buffer.from([0x4a,0x55,0x4e,0x4b,1,0,0,0,0x58,0]);
 const size=Math.round(seconds*rate)*channels*bits/8,data=Buffer.alloc(8+size);data.write('data');data.writeUInt32LE(size,4);
 const body=Buffer.concat([Buffer.from('WAVE'),metadata,fmt,data]);const header=Buffer.alloc(8);header.write('RIFF');header.writeUInt32LE(body.length,4);
 return Buffer.concat([header,body]);
}
function fixture(t){
 const root=mkdtempSync(join(tmpdir(),'kiku-asr-model-'));t.after(()=>rmSync(root,{recursive:true,force:true}));
 mkdirSync(join(root,'assets'),{recursive:true});const exe=join(root,'speech.exe');writeFileSync(exe,'stub');
 const manager={dataDir:join(root,'data'),benchFile:join(root,'data','bench.json'),dirFor:m=>join(root,m.dir),benchmarks:async()=>({})};
 const hub={model:'old',speakers:new Map(),retiring:new Set()};const calls=[];
 const models=new AsrModels({root,manager,hub,exe,exec:async(file,args,options)=>{calls.push({file,args,options});return {stdout:JSON.stringify({text:'Hello there'})};},env:{}});
 models.path=()=>join(root,'model.gguf');return {root,exe,manager,hub,models,calls};
}
test('switching across all ASR entries routes the selected model to exactly one correct backend',async t=>{
  const {root,hub,models,exe}=fixture(t);
  hub.reduxExe=exe;
  models.path=m=>join(root,m.id,m.files[0].name);
  models.runtime=m=>['nemotron-stream','parakeet-torch'].includes(m.backend)?{device:'cpu'}:null;
  for(const entry of [...speechRecognitionCatalog,speechRecognitionCatalog[0]]){
    await models.load(entry.id);
    assert.equal(hub.backend,entry.backend);
    assert.equal(hub.model,models.path(entry));
    assert.equal(!!hub.nemotron,entry.backend==='nemotron-stream');
    assert.equal(!!hub.parakeet,entry.backend==='parakeet-torch');
    assert.deepEqual(models.list().filter(m=>m.active).map(m=>m.id),[entry.id]);
  }
});
test('ASR selection persists and default benchmark uses WAV duration on CPU',async t=>{
 const f=fixture(t),wav=join(f.root,'assets','benchmark-english.wav');writeFileSync(wav,pcmWav({seconds:0.25}));
 await f.models.load('asr-nemotron35');assert.equal(f.hub.model,join(f.root,'model.gguf'));
 const result=await f.models.benchmark('asr-nemotron35');assert.equal(result.transcript,'Hello there');assert.equal(result.audioSec,0.25);assert.equal(result.rtf,result.wallSec/0.25);
 assert.equal(f.calls[0].args.at(-1),wav);assert.equal(f.calls[0].args[f.calls[0].args.indexOf('--device')+1],'cpu');
 f.hub.retiring.add({});await assert.rejects(f.models.load('asr-qwen3-0.6b'),/stopping/);
});
test('configured WAV is resolved locally, wins over legacy default and uses its real duration',async t=>{
 const f=fixture(t),wav=join(f.root,'custom.wav');writeFileSync(wav,pcmWav({seconds:2.5,rate:16000,channels:2}));
 writeFileSync(join(f.root,'assets','benchmark-english.wav'),pcmWav({seconds:1}));mkdirSync(f.manager.dataDir,{recursive:true});
 writeFileSync(join(f.manager.dataDir,'asr-benchmark.json'),JSON.stringify({wavPath:'custom.wav'}));
 const result=await f.models.benchmark('asr-nemotron35');assert.equal(result.audioSec,2.5);
 assert.notEqual(f.calls[0].args.at(-1),wav);
 assert.equal(existsSync(f.calls[0].args.at(-1)),false);
 assert.equal(existsSync(wav),true);
});
test('one-off test WAV overrides configuration without changing it',async t=>{
 const f=fixture(t),wav=join(f.root,'chosen.wav');writeFileSync(wav,pcmWav({seconds:3}));
 mkdirSync(f.manager.dataDir,{recursive:true});const config=join(f.manager.dataDir,'asr-benchmark.json');
 const original=JSON.stringify({wavPath:'other.wav'});writeFileSync(config,original);
 const result=await f.models.transcribeTest('asr-nemotron35',{wavPath:'chosen.wav'});
 assert.equal(result.audioSec,3);assert.equal(f.calls[0].args.at(-1),wav);
 assert.equal(readFileSync(config,'utf8'),original);
 await assert.rejects(f.models.transcribeTest('asr-nemotron35',{wavPath:'missing.wav'}),/selected audio file does not exist/);
});
test('missing or malformed WAV/config gives an actionable error before invoking ASR',async t=>{
 const f=fixture(t);
 await assert.rejects(f.models.benchmark('asr-nemotron35'),/Benchmark audio is missing.*wavPath/);
 mkdirSync(f.manager.dataDir,{recursive:true});const config=join(f.manager.dataDir,'asr-benchmark.json');
 writeFileSync(config,'{broken');await assert.rejects(f.models.benchmark('asr-nemotron35'),/Invalid asr-benchmark\.json/);
 writeFileSync(config,JSON.stringify({wavPath:'invalid.wav'}));writeFileSync(join(f.root,'invalid.wav'),'not a wave');
 await assert.rejects(f.models.benchmark('asr-nemotron35'),/Invalid benchmark WAV/);
 const truncated=pcmWav({seconds:1}).subarray(0,100);writeFileSync(join(f.root,'invalid.wav'),truncated);
 await assert.rejects(f.models.benchmark('asr-nemotron35'),/truncated/);
 const invalid=pcmWav({seconds:1});invalid.writeUInt32LE(3,12+10+16);writeFileSync(join(f.root,'invalid.wav'),invalid);
 await assert.rejects(f.models.benchmark('asr-nemotron35'),/inconsistent/);
 await assert.rejects(f.models.transcribeTest('asr-nemotron35',{wavPath:'//server/share/test.mp3'}),/local audio/);
 await assert.rejects(f.models.transcribeTest('asr-nemotron35',{wavPath:'https://example.invalid/a.mp3'}),/local audio/);
 assert.equal(f.calls.length,0);
});

test('Redux uses its own runtime and refuses selection when it is missing',async t=>{
 const f=fixture(t),before=f.hub.model;
 const row=f.models.list().find(m=>m.id==='asr-parakeet-redux');
 assert.equal(row.support.status,'experimental');assert.equal(row.runtimeReady,false);
 await assert.rejects(f.models.load('asr-parakeet-redux'),/install-redux/);
 await assert.rejects(f.models.transcribeTest('asr-parakeet-redux'),/install-redux/);
 assert.equal(f.hub.model,before);assert.equal(f.calls.length,0);
 const reduxExe=join(f.root,'redux.exe');writeFileSync(reduxExe,'stub');f.hub.reduxExe=reduxExe;
 const wav=join(f.root,'test.wav');writeFileSync(wav,pcmWav({seconds:1}));
 await f.models.load('asr-parakeet-redux');assert.equal(f.hub.backend,'transcribe.cpp');
 await f.models.transcribeTest('asr-parakeet-redux',{wavPath:wav});
 assert.equal(f.calls[0].file,reduxExe);assert.deepEqual(f.calls[0].args,[join(f.root,'model.gguf'),'--wav',wav]);assert.deepEqual(f.calls[0].options.env,{});
 await f.models.load('asr-nemotron35');assert.equal(f.hub.backend,'speech.cpp');
});

function compressed(f,seconds=2){
 const source=join(f.root,'Test 音声');
 execFileSync('ffmpeg',['-v','error','-f','lavfi','-i','sine=frequency=330:sample_rate=44100:duration='+seconds,
   '-ac','2','-f','flac',source],{windowsHide:true,timeout:15000});
 return source;
}
test('all ASR runtimes receive mono 16 kHz PCM for extensionless audio, including cleanup on error',async t=>{
 const f=fixture(t),source=compressed(f),bytes=readFileSync(source);
 f.hub.reduxExe=f.exe;
 f.models.runtime=m=>m.backend==='nemotron-stream'?{python:f.exe,worker:'test.py',device:'cpu'}:null;
 const paths=[];
 f.models.exec=async(file,args)=>{
   const wav=args.at(-1);paths.push(wav);
   assert.notEqual(wav,source);
   const info=await inspectAudio(wav,'ffprobe',{durationRange:null});
   assert.deepEqual([info.format,info.channels,info.sampleRate,info.codec,info.duration],['wav',1,16000,'pcm_s16le',2]);
   return {stdout:'{"text":"ok"}'};
 };
 for(const id of ['asr-nemotron35','asr-parakeet-redux','asr-nemotron35-stream']){
   const result=await f.models.transcribeTest(id,{wavPath:source});
   assert.equal(result.audioSec,2);
   assert.equal(existsSync(paths.at(-1)),false);
 }
 assert.equal(new Set(paths).size,3);
 f.models.exec=async()=>{throw new Error('test failure');};
 await assert.rejects(f.models.transcribeTest('asr-nemotron35',{wavPath:source}),/test failure/);
 assert.equal(readdirSync(f.manager.dataDir).some(x=>x.startsWith('asr-input-')),false);
 assert.deepEqual(readFileSync(source),bytes);
});
test('8-bit WAV is converted and decoded lengths above 120 seconds fail before ASR',async t=>{
 const f=fixture(t);
 const wavPath=join(f.root,'8bit.wav');
 writeFileSync(wavPath,pcmWav({bits:8,rate:8000}));
 await f.models.transcribeTest('asr-nemotron35',{wavPath});
 assert.notEqual(f.calls[0].args.at(-1),wavPath);
 await assert.rejects(f.models.transcribeTest('asr-nemotron35',{wavPath:compressed(f,120.2)}),/120 seconds/);
 assert.equal(f.calls.length,1);
 assert.equal(readdirSync(f.manager.dataDir).some(x=>x.startsWith('asr-input-')),false);
});
test('Test Center prepares once before timing and removes the private copy even when model setup fails',async t=>{
 const f=fixture(t),wavPath=compressed(f);
 const original=f.models.withTestAudio.bind(f.models);
 let count=0,time=0,temp,fail=false;
 f.models.withTestAudio=(source,run)=>{count++;return original(source,a=>{time+=3000;temp=a.wav;return run(a);});};
 const studio=new TestStudio({isBusy:()=>false,now:()=>time,
   withAudio:(path,run)=>f.models.withTestAudio(path,run),
   prepare:async()=>{assert.equal(existsSync(temp),true);if(fail)throw new Error('setup failed');},
   transcribe:(id,opts)=>{time+=500;return f.models.transcribeTest(id,opts);},
   reply:async()=>'reply',synthesize:async function*(){yield Buffer.alloc(20);}
 });
 for(const setupFails of [false,true]){
   fail=setupFails;
   studio.start({wavPath,asrId:'asr-nemotron35',dialogId:'dialog',ttsId:'tts'});
   for(let i=0;i<1500&&studio.status().running;i++)await new Promise(r=>setTimeout(r,10));
   assert.equal(studio.status().running,false);
   if(fail)assert.match(studio.status().error,/setup failed/);
   else {
     assert.equal(studio.status().result.asrSec,0.5);
     assert.equal(f.calls[0].args.at(-1),temp);
   }
   assert.equal(existsSync(temp),false);
 }
 assert.equal(count,2);
 assert.equal(f.calls.length,1);
});

test('configured benchmark uses the same decoder for a local recording without an extension',async t=>{
 const f=fixture(t),source=compressed(f);
 mkdirSync(f.manager.dataDir,{recursive:true});
 writeFileSync(join(f.manager.dataDir,'asr-benchmark.json'),JSON.stringify({wavPath:source}));
 const result=await f.models.benchmark('asr-nemotron35');
 assert.equal(result.audioSec,2);
 assert.notEqual(f.calls[0].args.at(-1),source);
 assert.equal(existsSync(f.calls[0].args.at(-1)),false);
 assert.equal(existsSync(source),true);
});

test('Parakeet v3 F16 and Q8 use distinct cached weights and preserve the selected precision after restart',async t=>{
  const {root,manager,hub,exe}=fixture(t);
  const cache=join(root,'speech.cpp','models','hash');
  mkdirSync(cache,{recursive:true});
  const reopen=()=>new AsrModels({root,manager,hub,exe,env:{LOCALAPPDATA:root}});
  const q8='asr-parakeet-v3',f16=q8+'-f16';
  const spec=id=>speechRecognitionCatalog.find(m=>m.id===id);
  const add=id=>{
    const f=spec(id).files[0],file=join(cache,f.name);
    writeFileSync(file,'');truncateSync(file,f.size);
    return file;
  };
  const full=add(f16),pool=reopen();
  assert.equal(pool.path(spec(q8)),null);
  assert.equal(pool.path(spec(f16)),full);
  assert.equal(spec(f16).quantization,'F16');
  const quantized=add(q8);
  assert.equal(pool.path(spec(q8)),quantized);
  await pool.load(f16);
  hub.model='';
  const restored=reopen();
  assert.equal(hub.model,full);
  assert.deepEqual(restored.list().filter(m=>m.active).map(m=>m.id),[f16]);
  truncateSync(full,4);
  assert.equal(restored.path(spec(f16)),null);
  assert.equal(restored.path(spec(q8)),quantized);
});

test('Parakeet uses the shared offline Python runtime for all three real catalog entries',async t=>{
  const {root,models,calls,hub}=fixture(t);
  const entries=speechRecognitionCatalog.filter(m=>m.backend==='parakeet-torch');
  assert.equal(entries.length,3);
  assert.deepEqual(entries.filter(m=>m.languages.includes('de')).map(m=>m.id),['asr-parakeet-ultra']);
  await assert.rejects(models.load(entries[0].id),/install-parakeet/);
  const dir=join(root,'.venv-nemotron');
  mkdirSync(join(dir,'Scripts'),{recursive:true});
  mkdirSync(join(root,'setup'));
  writeFileSync(join(dir,'kiku-runtime.txt'),'nemotron-1');
  writeFileSync(join(dir,'Scripts','python.exe'),'');
  writeFileSync(join(root,'setup','parakeet_asr.py'),'');
  models.path=m=>join(root,m.dir);
  for(const m of entries){
    await models.load(m.id);
    assert.ok(hub.parakeet);
    assert.equal(models.list().find(row=>row.id===m.id).runtimeReady,true);
    await models.transcribeTest(m.id,{prepared:{wav:'fixture.wav',audioSec:1}});
    const {file,args}=calls.at(-1);
    assert.equal(file,hub.parakeet.python);
    assert.equal(args[args.indexOf('--model')+1],models.path(m));
    assert.deepEqual(args.slice(-2),['--wav','fixture.wav']);
  }
});
