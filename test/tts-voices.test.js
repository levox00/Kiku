import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, mkdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { execFile } from 'node:child_process';
import { promisify } from 'node:util';
import { pcmWav } from '../src/speech-worker.js';
import { TtsVoices } from '../src/tts-voices.js';

test('Piper prewarming discards output and skips non-Piper voices', async () => {
  const voices = new TtsVoices({root:tmpdir(),dataDir:tmpdir(),piperExe:'',piperPython:''});
  voices.piperWorkerAvailable=()=>true;
  voices.available=()=>true;
  const calls=[];
  voices.generateReference=async (...args)=>{calls.push(args);return Buffer.from('audio');};
  assert.equal(await voices.warmPiper(),true);
  assert.deepEqual(calls.map(c=>[c[0],c[1]]),[['amy','Ready.']]);
  voices.state.model='moss';
  assert.equal(await voices.warmPiper(),false);
  assert.equal(calls.length,1);
});

test('first Piper sentence drops leading silence and preserves the speech and pause', async () => {
  const voices = new TtsVoices({root:tmpdir(),dataDir:tmpdir(),piperExe:'',piperPython:''});
  voices.available = () => true;
  voices.piperWorkerAvailable = () => true;
  const silence = Buffer.alloc(4800);
  const speech = Buffer.alloc(960, 8);
  const tail = Buffer.alloc(11520);
  const pcm = Buffer.concat([silence, speech, tail]);
  voices.generateReference = async () => pcm;
  const collect = async options => {
    const chunks = [];
    for await (const chunk of voices.synthesize('Hallo.', options)) chunks.push(chunk);
    return Buffer.concat(chunks);
  };
  assert.deepEqual(await collect({firstSentence:true}), Buffer.concat([Buffer.alloc(960),speech,tail]));
  assert.deepEqual(await collect({firstSentence:false}), pcm);
  assert.deepEqual(await collect({firstSentence:true,clausePart:'opening'}), Buffer.concat([Buffer.alloc(960),speech,Buffer.alloc(4800)]));
  assert.deepEqual(await collect({clausePart:'continuation'}), Buffer.concat([Buffer.alloc(960),speech,tail]));
  voices.generateReference = async () => silence;
  assert.deepEqual(await collect({firstSentence:true}), silence);
});

test('English TTS selection and multiple references survive a restart', async () => {
  const root = mkdtempSync(join(tmpdir(), 'haru-voices-'));
  try {
    const dataDir = join(root, 'data'), models = join(root, 'models', 'tts');
    const zip = join(models, 'sherpa-onnx-zipvoice-distill-int8-zh-en-emilia');
    mkdirSync(zip, {recursive:true});
    mkdirSync(join(root,'setup'), {recursive:true});
    for (const p of [join(models,'amy.onnx'), join(models,'amy.onnx.json'), join(models,'vocos_24khz.onnx'), join(models,'lexicon-en-us.txt'), ...['encoder.int8.onnx','decoder.int8.onnx','tokens.txt','lexicon.txt'].map(f=>join(zip,f)), join(root,'setup','zipvoice_worker.py'), join(root,'python'), join(root,'piper')]) writeFileSync(p, 'fixture');
    const args = {root,dataDir,python:join(root,'python'),piperExe:join(root,'piper')};
    const voices = new TtsVoices(args);
    assert.equal(voices.view().model, 'amy');
    voices.selectModel('zipvoice');
    assert.equal(voices.view().model, 'zipvoice');
    assert.match(voices.view().configurationIssue, /reference/);
    await assert.rejects(async () => { for await (const _ of voices.synthesize('Hello')) {} }, /reference/);
    mkdirSync(voices.dir, {recursive:true});
    writeFileSync(join(voices.dir,'a.wav'), 'fixture');
    writeFileSync(join(voices.dir,'b.wav'), 'fixture');
    voices.state.references = [{id:'a',file:'a.wav',name:'First',text:'Hello.'},{id:'b',file:'b.wav',name:'Second',text:'Good morning.'}];
    voices.selectReference('a'); voices.selectModel('zipvoice'); voices.selectReference('b');
    const restored = new TtsVoices(args);
    assert.equal(restored.view().model, 'zipvoice');
    assert.equal(restored.view().activeReference, 'b');
    assert.equal(restored.view().references.length, 2);
    assert.equal(restored.view().configurationIssue, '');
    assert.equal('file' in restored.view().references[0], false);
    assert.throws(() => restored.selectReference('unknown'), /not found/);
    assert.throws(() => restored.selectModel('lessac'), /not installed/);
    assert.equal(restored.view().model, 'zipvoice');
    restored.state.references.push({id:'c',file:'c.wav',name:'No transcript',text:''});
    writeFileSync(join(restored.dir,'c.wav'), 'fixture');
    assert.throws(() => restored.selectReference('c'), /transcript/);
    assert.equal(restored.view().activeReference, 'b');
  } finally { rmSync(root, {recursive:true,force:true}); }
});

test('MOSS can be selected before its reference is configured but cannot synthesize yet', async () => {
  const root = mkdtempSync(join(tmpdir(), 'kiku-moss-select-'));
  try {
    const voices = new TtsVoices({root,dataDir:join(root,'data'),python:'',piperExe:''});
    voices.available = id => id === 'moss';
    voices.selectModel('moss');
    assert.equal(voices.state.model, 'moss');
    assert.match(voices.view().configurationIssue, /reference/);
    await assert.rejects(async () => { for await (const _ of voices.synthesize('Hello')) {} }, /reference/);
    mkdirSync(voices.dir, {recursive:true});
    writeFileSync(join(voices.dir,'moss.wav'),'fixture');
    voices.state.references.push({id:'moss',file:'moss.wav',name:'Voice',model:'moss',text:''});
    voices.selectReference('moss', 'moss');
    assert.equal(voices.view().configurationIssue, '');
  } finally { rmSync(root,{recursive:true,force:true}); }
});


test('reference presets keep independent selections for each model', () => {
  const root = mkdtempSync(join(tmpdir(), 'haru-voice-models-'));
  try {
    const voices = new TtsVoices({root,dataDir:join(root,'data'),python:'',piperExe:''});
    mkdirSync(voices.dir, {recursive:true});
    for (const id of ['one','two','three']) writeFileSync(join(voices.dir,id+'.wav'),'fixture');
    voices.state.references = [
      {id:'one',file:'one.wav',name:'First',text:'Hello',model:'zipvoice'},
      {id:'two',file:'two.wav',name:'Second',text:'Hi',model:'zipvoice'},
      {id:'three',file:'three.wav',name:'MOSS preset',text:'',model:'moss'},
    ];
    voices.selectReference('one','zipvoice');
    voices.selectReference('three','moss');
    voices.selectReference('two','zipvoice');
    assert.throws(() => voices.selectReference('three','zipvoice'), /not found/);
    const restored = new TtsVoices({root,dataDir:join(root,'data'),python:'',piperExe:''});
    assert.equal(restored.view().activeReferences.zipvoice,'two');
    assert.equal(restored.view().activeReferences.moss,'three');
    assert.equal(restored.view().references.find(r=>r.id==='three').model,'moss');
  } finally { rmSync(root,{recursive:true,force:true}); }
});


test('voice description presets are named, model-specific and persist', () => {
  const root = mkdtempSync(join(tmpdir(), 'haru-voice-prompts-'));
  try {
    const args = {root,dataDir:join(root,'data'),python:'',piperExe:''};
    const voices = new TtsVoices(args);
    assert.throws(()=>voices.savePrompt('qwen-0.6b','Wrong','A voice'),/does not support/);
    assert.throws(()=>voices.savePrompt('qwen-design','','Warm tone'),/preset name/);
    voices.savePrompt('qwen-design','Warm','A warm, relaxed voice.');
    const first = voices.prompt('qwen-design');
    voices.savePrompt('qwen-design','Bright','A bright, clear voice.');
    voices.selectPrompt('qwen-design',first.id);
    const restored = new TtsVoices(args);
    assert.equal(restored.prompt('qwen-design').name,'Warm');
    assert.equal(restored.view().promptPresets.length,2);
    assert.throws(()=>restored.selectPrompt('qwen-0.6b',first.id),/not found/);
  } finally { rmSync(root,{recursive:true,force:true}); }
});
import { EventEmitter } from 'node:events';
import { PassThrough } from 'node:stream';
import { KOKORO_MODELS } from '../src/models/kokoro-tts.js';
import { CHATTERBOX_TURBO } from '../src/models/chatterbox-tts.js';

test('new English TTS models expose honest voice capabilities and use offline worker protocols', async () => {
  const root=mkdtempSync(join(tmpdir(),'kiku-tts-adapters-'));
  try {
    const launches=[];
    const spawnImpl=(exe,args,options)=>{
      const p=new EventEmitter();p.stdin=new PassThrough();p.stdout=new PassThrough();p.stderr=new PassThrough();p.kill=()=>{p.killed=true;};
      const launch={exe,args,options,requests:[],p};launches.push(launch);
      p.stdin.on('data',data=>{const req=JSON.parse(String(data));launch.requests.push(req);setImmediate(()=>p.stdout.write(JSON.stringify({id:req.id,pcm:Buffer.from([1,0,2,0]).toString('base64'),device:'cpu'})+'\n'));});
      return p;
    };
    const voices=new TtsVoices({root,dataDir:join(root,'data'),python:'tts-python',chatterPython:'chatter-python',piperExe:'',spawnImpl});
    voices.available=()=>true;
    const modelInfo=voices.view().models;
    for (const spec of KOKORO_MODELS) {
      const info=modelInfo.find(m=>m.id===spec.voiceId);
      assert.equal(info.reference,false);assert.equal(info.transcriptRequired,false);
      assert.deepEqual(spec.languages,['en']);
    }
    const chatter=modelInfo.find(m=>m.id===CHATTERBOX_TURBO.voiceId);
    assert.equal(chatter.reference,true);assert.equal(chatter.transcriptRequired,false);assert.equal(chatter.referenceMinSeconds,5);assert.equal(chatter.referenceMaxSeconds,30);
    process.env.KIKU_TEST_TOKEN='local-test-only';
    voices.selectModel('kokoro-heart');
    const audio=[];for await(const chunk of voices.synthesize('Hello'))audio.push(chunk);
    assert.deepEqual(Buffer.concat(audio),Buffer.from([1,0,2,0]));
    assert.equal(launches[0].options.env.KIKU_TEST_TOKEN,undefined);
    assert.ok(Object.keys(launches[0].options.env).some(k=>k.toLowerCase()==='path'));
    delete process.env.KIKU_TEST_TOKEN;
    assert.equal(launches[0].exe,'tts-python');assert.match(launches[0].args[1],/kokoro_worker\.py$/);assert.equal(launches[0].args[3],'3');
    assert.deepEqual(launches[0].requests,[{text:'Hello',id:1}]);
    assert.equal(voices.workerDevice,'cpu');
    mkdirSync(voices.dir,{recursive:true});writeFileSync(join(voices.dir,'ref.wav'),'fixture');
    voices.state.references.push({id:'c',file:'ref.wav',model:'chatterbox-turbo',name:'Female',text:''});
    voices.selectReference('c','chatterbox-turbo');voices.selectModel('chatterbox-turbo');
    assert.equal(voices.workerDevice,null);
    const more=[];for await(const chunk of voices.synthesize('How are you?'))more.push(chunk);
    assert.deepEqual(Buffer.concat(more),Buffer.from([1,0,2,0]));
    assert.equal(launches[1].exe,'chatter-python');assert.match(launches[1].args[1],/chatterbox_worker\.py$/);
    assert.equal(launches[1].requests[0].text,'How are you?');assert.match(launches[1].requests[0].path,/ref\.wav$/);
    assert.equal(launches[0].p.killed,true);
    voices.stopWorker();
  } finally { rmSync(root,{recursive:true,force:true}); }
});

test('multilingual Qwen receives the requested language and leaves the voice description unchanged', async () => {
  const root=mkdtempSync(join(tmpdir(),'kiku-qwen-language-'));
  try {
    let request;
    const spawnImpl=()=>{const p=new EventEmitter();p.stdin=new PassThrough();p.stdout=new PassThrough();p.stderr=new PassThrough();p.kill=()=>{};p.stdin.on('data',data=>{request=JSON.parse(String(data));setImmediate(()=>p.stdout.write(JSON.stringify({id:request.id,pcm:Buffer.from([1,0]).toString('base64')})+'\n'));});return p;};
    const voices=new TtsVoices({root,dataDir:join(root,'data'),python:'test',qwenPython:'test',piperExe:'',spawnImpl});
    voices.available=()=>true;
    voices.savePrompt('qwen-design','Warm','A deep, calm voice.');voices.selectModel('qwen-design');
    for await(const _ of voices.synthesize('Guten Tag.',{language:'de'})) {}
    assert.deepEqual(request,{text:'Guten Tag.',prompt:'A deep, calm voice.',id:1,language:'de'});
    assert.ok(voices.view().models.find(m=>m.id==='qwen-design').languages.includes('de'));
    voices.selectModel('amy');
    await assert.rejects(async()=>{for await(const _ of voices.synthesize('Guten Tag.',{language:'de'})){}},/does not support/);
    voices.stopWorker();
  } finally { rmSync(root,{recursive:true,force:true}); }
});

test('barge-in returns immediately, drains the old response, and reuses the same worker', async () => {
  const root=mkdtempSync(join(tmpdir(),'kiku-tts-drain-'));
  try {
    const launches=[];
    const spawnImpl=()=>{const p=new EventEmitter();p.stdin=new PassThrough();p.stdout=new PassThrough();p.stderr=new PassThrough();p.killed=false;p.kill=()=>{p.killed=true;};p.requests=[];p.stdin.on('data',data=>p.requests.push(JSON.parse(String(data))));launches.push(p);return p;};
    const voices=new TtsVoices({root,dataDir:join(root,'data'),python:'test',piperExe:'',spawnImpl});
    voices.available=()=>true;voices.selectModel('kokoro-heart');
    const collect=async(text,signal)=>{const chunks=[];for await(const chunk of voices.synthesize(text,{signal}))chunks.push(chunk);return Buffer.concat(chunks);};
    const controller=new AbortController();const first=collect('First',controller.signal);
    await new Promise(resolve=>setImmediate(resolve));
    assert.equal(launches.length,1);assert.equal(launches[0].requests.length,1);
    controller.abort();await assert.rejects(first,/aborted/);
    assert.equal(launches[0].killed,false);
    const second=collect('Second');await new Promise(resolve=>setImmediate(resolve));
    assert.equal(launches[0].requests.length,1,'the next request waits for the old output to drain');
    launches[0].stdout.write(JSON.stringify({id:999,pcm:'AQAA'})+'\n');
    launches[0].stdout.write(JSON.stringify({id:1,pcm:'AQAA'})+'\n');
    await new Promise(resolve=>setImmediate(resolve));
    assert.equal(launches[0].requests.length,2);
    launches[0].stdout.write(JSON.stringify({id:2,pcm:Buffer.from([2,0]).toString('base64')})+'\n');
    assert.deepEqual(await second,Buffer.from([2,0]));
    assert.equal(launches.length,1);assert.equal(launches[0].killed,false);
    voices.stopWorker();
  } finally { rmSync(root,{recursive:true,force:true}); }
});

test('Piper falls back to its CLI if the persistent worker fails', async () => {
  const root=mkdtempSync(join(tmpdir(),'kiku-piper-fallback-'));
  try {
    const launches=[];
    const spawnImpl=(exe)=>{
      const p=new EventEmitter();p.stdin=new PassThrough();p.stdout=new PassThrough();p.stderr=new PassThrough();p.kill=()=>{};launches.push(exe);
      if(exe==='python')p.stdin.on('data',data=>{const req=JSON.parse(String(data));setImmediate(()=>p.stdout.write(JSON.stringify({id:req.id,error:'worker unavailable'})+'\n'));});
      else p.stdin.on('finish',()=>setImmediate(()=>{p.stdout.end(Buffer.from([1,0,2,0]));p.emit('exit',0);}));
      return p;
    };
    const voices=new TtsVoices({root,dataDir:join(root,'data'),python:'',piperPython:'python',piperExe:'piper',spawnImpl});
    voices.available=()=>true;voices.piperWorkerAvailable=()=>true;
    const output=[];for await(const chunk of voices.synthesize('Hello',{language:'en'}))output.push(chunk);
    assert.ok(Buffer.concat(output).length>0);assert.deepEqual(launches,['python','piper']);
    voices.stopWorker();
  } finally { rmSync(root,{recursive:true,force:true}); }
});

test('Chatterbox reference presets require over five seconds and remain model-scoped', async () => {
  const root=mkdtempSync(join(tmpdir(),'kiku-chatter-ref-'));
  try {
    let probeOptions;
    const voices=new TtsVoices({root,dataDir:join(root,'data'),python:'',piperExe:'',probeImpl:(exe,args,options)=>{probeOptions=options;return promisify(execFile)(exe,args,options);}});
    process.env.KIKU_TEST_TOKEN='local-test-only';
    const wav=join(root,'voice.wav');writeFileSync(wav,pcmWav(Buffer.alloc(5*24000*2)));
    await assert.rejects(voices.importReference(wav,'','Short','chatterbox-turbo'),/longer than 5 seconds/);
    assert.equal(probeOptions.env.KIKU_TEST_TOKEN,undefined);
    assert.ok(Object.keys(probeOptions.env).some(k=>k.toLowerCase()==='path'));
    delete process.env.KIKU_TEST_TOKEN;
    writeFileSync(wav,pcmWav(Buffer.alloc(6*24000*2)));
    await voices.importReference(wav,'','Named voice','chatterbox-turbo');
    const ref=voices.reference('chatterbox-turbo');
    assert.equal(ref.name,'Named voice');assert.equal(ref.text,'');
    assert.equal(voices.configurationIssue('chatterbox-turbo'),'');
    assert.match(voices.configurationIssue('zipvoice'),/reference/);
    const restored=new TtsVoices({root,dataDir:join(root,'data'),python:'',piperExe:''});
    assert.equal(restored.reference('chatterbox-turbo').name,'Named voice');
  } finally { delete process.env.KIKU_TEST_TOKEN; rmSync(root,{recursive:true,force:true}); }
});

test('missing TTS runtime errors expose the worker startup cause', async () => {
  const root=mkdtempSync(join(tmpdir(),'kiku-tts-error-'));
  try {
    const spawnImpl=()=>{
      const p=new EventEmitter();p.stdin=new PassThrough();p.stdout=new PassThrough();p.stderr=new PassThrough();p.kill=()=>{};
      p.stdin.on('data',()=>setImmediate(()=>{p.stderr.write("ModuleNotFoundError: No module named 'chatterbox'\n");p.emit('exit',1);}));
      return p;
    };
    const voices=new TtsVoices({root,dataDir:join(root,'data'),python:'',chatterPython:'fake',piperExe:'',spawnImpl});
    voices.available=()=>true;
    mkdirSync(voices.dir,{recursive:true});writeFileSync(join(voices.dir,'ref.wav'),'fixture');
    voices.state.references.push({id:'c',file:'ref.wav',model:'chatterbox-turbo',name:'Female',text:''});
    voices.selectReference('c','chatterbox-turbo');voices.selectModel('chatterbox-turbo');
    await assert.rejects(async()=>{for await(const _ of voices.synthesize('Hello')){}}, /No module named 'chatterbox'/);
  } finally { rmSync(root,{recursive:true,force:true}); }
});
