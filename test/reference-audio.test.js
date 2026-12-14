import test from 'node:test';
import assert from 'node:assert/strict';
import { execFile } from 'node:child_process';
import { promisify } from 'node:util';
import { mkdtemp, readdir, readFile, rm, truncate, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { AudioFiles, inspectAudio } from '../src/audio.js';
import { TtsVoices } from '../src/tts-voices.js';

const exec = promisify(execFile);
async function fixture(t) {
  const root = await mkdtemp(join(tmpdir(),'kiku-refs-'));
  t.after(() => rm(root,{recursive:true,force:true}));
  const voices = new TtsVoices({root,dataDir:join(root,'data')});
  const tone = async (ext,seconds=4,extra=[]) => {
    const source = join(root,'Hörprobe & test.' + ext);
    await exec('ffmpeg',['-nostdin','-v','error','-f','lavfi','-i','sine=frequency=440:sample_rate=44100:duration='+seconds,
      ...extra,'-ac','2','-threads','1','-y',source],{windowsHide:true,timeout:15000});
    return source;
  };
  return {root,voices,tone};
}

test('reference imports accept common audio containers, retain the original and persist mono PCM WAV for the chosen model', async t=>{
  const {root,voices,tone} = await fixture(t);
  const models=['voxcpm2','moss','qwen-1.7b','zipvoice','qwen-0.6b'];
  const extensions=['wav','MP3','flac','m4a','aac','ogg','oga','opus','aif','aiff','mp4','webm','wma','caf','au','wv','w64','mka','ac3','mp2','alac.m4a'];
  for (const [index,ext] of extensions.entries()) {
    const model = models[index%models.length];
    const source = await tone(ext,4,ext==='alac.m4a'?['-c:a','alac']:[]);
    const original = await readFile(source);
    const input = await inspectAudio(source);
    assert.equal(input.channels,2);
    await voices.importReference(source,'The same reference text.','',model);
    const ref=voices.reference(model);
    assert.equal(ref.model,model);
    assert.equal(ref.name,ext==='alac.m4a'?'Hörprobe & test.alac':'Hörprobe & test');
    assert.equal(ref.text,'The same reference text.');
    assert.match(ref.file,/^[a-f0-9-]{36}\.wav$/);
    const output=await inspectAudio(join(voices.dir,ref.file));
    assert.equal(output.codec,'pcm_s16le');
    assert.equal(output.channels,1);
    assert.equal(output.sampleRate,model==='voxcpm2'?16000:model==='moss'?48000:24000);
    assert.ok(Math.abs(output.duration-4)<0.1);
    assert.deepEqual(await readFile(source),original);
    assert.equal(voices.configurationIssue(model),'');
  }
  const restored = new TtsVoices({root,dataDir:join(root,'data')});
  assert.equal(restored.state.voxMode,'reference');
  for (const model of models) assert.deepEqual(restored.reference(model),voices.reference(model));
  assert.equal((await readdir(voices.dir)).length,extensions.length);
});

test('reference duration uses decoded samples and rejects overly short or long recordings without clipping', async t=>{
  const {voices,tone} = await fixture(t);
  for (const seconds of [0.8,30.2]) {
    const source = await tone('flac',seconds);
    await assert.rejects(voices.importReference(source,'','','moss'),/1 and 30/);
  }
  assert.deepEqual(await readdir(voices.dir),[]);
  // MP3 duration metadata often includes encoder padding beyond 30 seconds.
  await voices.importReference(await tone('mp3',30),'','','voxcpm2');
  await voices.importReference(await tone('wav',1),'','','moss');
  assert.equal(voices.state.references.length,2);
});

test('Discord accepts an extensionless WebM recording without duration metadata and prepares a separate mono 24 kHz voice', async t=>{
  const {root,tone} = await fixture(t);
  const source = await tone('webm',4,['-af',"volume='if(lt(mod(t,1),0.5),0,1)':eval=frame",'-live','1']);
  const bytes = await readFile(source);
  const attachment = {name:'recording',size:bytes.length,url:'https://cdn.discordapp.com/attachments/10/20/reference.webm'};
  const files = new AudioFiles(root,{
    fetchImpl:async()=>new Response(bytes),
    prepareReference:async(input,output)=>{
      await writeFile(output,await readFile(input));
      return {seconds:4};
    }
  });
  const profile = await files.import(attachment,true);
  const converted = await inspectAudio(files.path(profile.reference));
  assert.equal(converted.channels,1);
  assert.equal(converted.sampleRate,24000);
  assert.equal(converted.codec,'pcm_s16le');
  assert.ok(Math.abs(profile.quality.original.duration-4)<0.1);
});

test('reference input, transcript, model capability and file size are checked before decoding', async t=>{
  const {root,voices} = await fixture(t);
  voices.probeImpl=()=>assert.fail('unexpected media probe');
  const source=join(root,'fake.mp3');
  await writeFile(source,'#EXTM3U\nhttps://example.invalid/list\n');
  await assert.rejects(voices.importReference(source,'','','zipvoice'),/exact reference transcript/);
  await assert.rejects(voices.importReference(source,'','','qwen-1.7b'),/exact reference transcript/);
  await assert.rejects(voices.importReference(source,'','','qwen-design'),/does not support/);
  await assert.rejects(voices.importReference('https://example.invalid/voice.mp3','','','moss'),/local/);
  await assert.rejects(voices.importReference('//server/share/voice.wav','','','moss'),/local/);
  await assert.rejects(voices.importReference(source,'','','moss'),/signature/);
  await truncate(source,20*1024*1024+1);
  await assert.rejects(voices.importReference(source,'','','moss'),/20 MB/);
  await truncate(source,0);
  await assert.rejects(voices.importReference(source,'','','moss'),/non-empty/);
  assert.deepEqual(await readdir(voices.dir),[]);
  assert.deepEqual(voices.state.references,[]);
});

test('reference import rejects video and multiple tracks, cleans up failures, and keeps the selected voice', async t=>{
  const {root,voices,tone} = await fixture(t);
  const source = await tone('flac');
  await voices.importReference(source,'','Working reference','voxcpm2');
  const previous = structuredClone(voices.state);
  const files = await readdir(voices.dir);
  const video=await tone('mp4',4,['-f','lavfi','-i','color=size=16x16:rate=1:duration=4','-c:v','mpeg4']);
  const multi=await tone('m4a',4,['-map','0:a','-map','0:a']);
  for (const invalid of [video,multi]) {
    await assert.rejects(voices.importReference(invalid,'','','voxcpm2'),/single audio track/);
  }
  const missing=join(root,'no-such-tool');
  voices.ffprobe=missing;
  await assert.rejects(voices.importReference(source,'','','voxcpm2'),/FFprobe is unavailable/);
  voices.ffprobe='ffprobe';
  voices.ffmpeg=missing;
  await assert.rejects(voices.importReference(source,'','','voxcpm2'),/FFmpeg is unavailable/);
  voices.ffmpeg='ffmpeg';
  voices.save=()=>{throw new Error('test write failure');};
  await assert.rejects(voices.importReference(source,'','','voxcpm2'),/test write failure/);
  assert.deepEqual(voices.state,previous);
  assert.deepEqual(await readdir(voices.dir),files);
});

test('audio is recognized from content even with an unrelated suffix, and playlists are never imported',async t=>{
  const {root,voices,tone}=await fixture(t);
  const bytes=await readFile(await tone('wma',6));
  const path=join(root,'Sprachprobe.wav');
  await writeFile(path,bytes);
  await voices.importReference(path,'','','chatterbox-turbo');
  const output=await inspectAudio(join(voices.dir,voices.reference('chatterbox-turbo').file));
  assert.equal(output.sampleRate,24000);
  assert.deepEqual(await readFile(path),bytes);
  for(const payload of ['ffconcat version 1.0\nfile test.wav\n','[playlist]\nFile1=secret.wav\n','#EXTM3U\n#EXTINF:4,\ntest.wav\n']){
    await writeFile(path,payload);
    await assert.rejects(voices.importReference(path,'','','moss'),/playlist/);
  }
  assert.equal(voices.state.references.length,1);
});

test('compressed and floating point WAV recordings are decoded before model import',async t=>{
  const {voices,tone}=await fixture(t);
  for (const codec of ['pcm_f32le','adpcm_ima_wav','pcm_mulaw']) {
    const source=await tone('wav',4,['-c:a',codec]);
    await voices.importReference(source,'','','voxcpm2');
    const info=await inspectAudio(join(voices.dir,voices.reference('voxcpm2').file));
    assert.deepEqual([info.codec,info.channels,info.sampleRate],['pcm_s16le',1,16000]);
    assert.ok(Math.abs(info.duration-4)<0.1);
  }
});
