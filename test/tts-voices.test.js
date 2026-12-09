import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, mkdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { TtsVoices } from '../src/tts-voices.js';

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
