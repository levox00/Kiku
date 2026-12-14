import { LAB, labVoice, labEnv, labPhrases } from './models/kiku-lab-voice.js';
// Cascade voice selection. Local reference recordings are converted
// into the app's data directory, never mixed with Haru S2S voice profiles.
import { randomUUID } from 'node:crypto';
import { existsSync, mkdirSync, readFileSync, readdirSync, renameSync, statSync, unlinkSync, writeFileSync } from 'node:fs';
import { mkdtemp, rm } from 'node:fs/promises';
import { basename, extname, join } from 'node:path';
import { spawn } from 'node:child_process';
import { createInterface } from 'node:readline';
import { prepareLocalReference } from './audio.js';
import { PiperTts, resamplePcm16 } from './cascade.js';
import { AUDIBLE_RMS } from './live-audio.js';
import { VOXCPM2, VOXCPM2_DEFAULT_PROMPT, streamVoxCPM2 } from './models/voxcpm2-tts.js';
import { QWEN_TTS_MODELS } from './models/qwen-tts.js';
import { PIPER_VOICES } from './models/piper-voices.js';
import { KOKORO_MODELS } from './models/kokoro-tts.js';
import { DRAMA3, S2PRO, dramaRuntime, dramaEnv } from './models/drama3-tts.js';
import { CHATTERBOX_TURBO } from './models/chatterbox-tts.js';
import { safeChildEnv } from './safe-child-env.js';
import { apiVoiceLanguages, isApiVoice, SpeechApis } from './models/api-tts.js';

const clean = v => String(v ?? '').trim();
// Inspect up to 400 ms from either edge. Leave silence in place when
// the scan cannot find the adjacent speech.
function piperPadding(pcm, sampleRate, framesToKeep, fromEnd = false) {
  const samples = Math.floor(sampleRate / 100);
  const frameBytes = samples * 2;
  const frames = Math.min(Math.floor(pcm.length / frameBytes), 40);
  const threshold = samples * (32768 * AUDIBLE_RMS) ** 2;
  for (let frame = 0; frame < frames; frame++) {
    const offset = fromEnd ? pcm.length - (frame + 1) * frameBytes : frame * frameBytes;
    let power = 0;
    for (let i = offset; i < offset + frameBytes; i += 2) power += pcm.readInt16LE(i) ** 2;
    if (power >= threshold) return Math.max(0, frame - framesToKeep) * frameBytes;
  }
  return 0;
}

export class TtsVoices {
  #apis;
  constructor({ root, dataDir, python, qwenPython = '', voxPython = '', chatterPython = '', piperPython = '', ffmpeg = 'ffmpeg', ffprobe = 'ffprobe', piperExe, spawnImpl = spawn, probeImpl, apiKeys = {}, fetchImpl }) {
    this.drama = dramaRuntime(root, dataDir);
    this.s2pro = dramaRuntime(root, dataDir, S2PRO);
    this.#apis = new SpeechApis(apiKeys, fetchImpl, dataDir);
    Object.assign(this, { root, dataDir, python, qwenPython, voxPython, chatterPython, piperPython, ffmpeg, ffprobe, piperExe, spawnImpl, probeImpl });
    this.voxPython ||= join(root, '.venv-voxcpm2', process.platform === 'win32' ? 'Scripts/python.exe' : 'bin/python');
    this.dir = join(dataDir, 'tts-references');
    this.file = join(dataDir, 'tts-voices.json');
    this.sampleRate = 24000;
    this.worker = null;
    this.workerDevice = null;
    this.workerErrorTail = '';
    this.workerLines = null;
    this.workerPendingCancel = null;
    this.workerQueue = Promise.resolve();
    this.workerRequestId = 0;
    this.transientWorker = null;
    this.transientWorkerModel = '';
    this.workerBusy = false;
    this.stopAfterSentence = false;
    try { this.state = JSON.parse(readFileSync(this.file, 'utf8')); } catch { this.state = {}; }
    if (!Array.isArray(this.state.references)) this.state.references = [];
    if (!Array.isArray(this.state.promptPresets)) this.state.promptPresets = [];
    if (!this.state.activePrompts || typeof this.state.activePrompts !== 'object') this.state.activePrompts = {};
    if (!this.state.model && !existsSync(this.file) && this.available(VOXCPM2.voiceId)) this.state.model = VOXCPM2.voiceId;
    if (this.state.model !== LAB && !isApiVoice(this.state.model) && ![DRAMA3.voiceId,S2PRO.voiceId, VOXCPM2.voiceId, 'amy', 'lessac', 'thorsten', 'zipvoice', 'moss', ...QWEN_TTS_MODELS.map(m=>m.voiceId), ...PIPER_VOICES.map(m=>m.voiceId), ...KOKORO_MODELS.map(m=>m.voiceId), CHATTERBOX_TURBO.voiceId].includes(this.state.model)) this.state.model = 'amy';
    if (!this.state.activeReference) this.state.activeReference = '';
    if (!this.state.activeReferences || typeof this.state.activeReferences !== 'object') this.state.activeReferences = {};
    if (this.state.activeReference && !this.state.activeReferences[this.state.model]) this.state.activeReferences[this.state.model] = this.state.activeReference;
  }
  get zipDir() { return join(this.root, 'models', 'tts', 'sherpa-onnx-zipvoice-distill-int8-zh-en-emilia'); }
  get mossDir() { return join(this.root, 'models', 'tts', 'moss'); }
  modelPath(id) {
    const piper = PIPER_VOICES.find(m => m.voiceId === id);
    if (piper) return join(this.root, 'models', piper.dir, piper.files[0].name);
    if (id === 'thorsten') return join(this.root, 'Brain_Cascade_Starter', 'models', 'tts', 'de_DE-thorsten-medium.onnx');
    return id === 'amy' ? join(this.root, 'models', 'tts', 'amy.onnx') : join(this.root, 'Brain_Cascade_Starter', 'models', 'tts', 'en_US-lessac-medium.onnx');
  }
  qwenSpec(id) { return QWEN_TTS_MODELS.find(m=>m.voiceId===id); }
  kokoroSpec(id) { return KOKORO_MODELS.find(m=>m.voiceId===id); }
  chatterSpec(id) { return id === CHATTERBOX_TURBO.voiceId ? CHATTERBOX_TURBO : null; }
  isPiper(id) { return id !== LAB && !isApiVoice(id) && ![DRAMA3.voiceId,S2PRO.voiceId,VOXCPM2.voiceId,'zipvoice','moss','chatterbox-turbo',...QWEN_TTS_MODELS.map(m=>m.voiceId)].includes(id) && !this.kokoroSpec(id); }
  get usesApi() { return isApiVoice(this.state.model); }
  piperWorkerAvailable() { return !!this.piperPython && existsSync(this.piperPython) && existsSync(join(this.root,'setup','piper_worker.py')); }
  extraWeights(spec) {
    return !!spec && spec.files.every(f=>{try{return statSync(join(this.root,'models',spec.dir,f.name)).size===f.size;}catch{return false;}});
  }
  kokoroRuntime() {
    if (!this.python || !existsSync(this.python) || !existsSync(join(this.root,'setup','kokoro_worker.py'))) return false;
    if (process.platform !== 'win32') return true; // worker reports missing/incompatible Python packages
    const site=join(this.root,'.venv-tts','Lib','site-packages');
    try { return readdirSync(site).some(n=>/^sherpa_onnx-([2-9]\d*|[1-9]\d+)\./i.test(n)); } catch { return false; }
  }
  chatterRuntime() {
    if (!this.chatterPython || !existsSync(this.chatterPython) || !existsSync(join(this.root,'setup','chatterbox_worker.py'))) return false;
    if (process.platform !== 'win32') return true;
    return existsSync(join(this.root,'.venv-chatterbox','Lib','site-packages','chatterbox','tts_turbo.py'));
  }
  voxRuntime() {
    return existsSync(this.voxPython) && existsSync(join(this.root,'setup','voxcpm2_worker.py')) &&
      (process.platform !== 'win32' || existsSync(join(this.root,'.venv-voxcpm2','Lib','site-packages','voxcpm')));
  }
  // Existing draft audio is valid only for this exact voice and preset.
  draftVoiceKey() {
    if (this.state.model === LAB) return JSON.stringify([LAB, this.state.lab, this.labInfo()?.revision]);
    if (this.usesApi) return JSON.stringify([this.state.model,this.state.apiVoices?.[this.state.model]]);
    return JSON.stringify([this.state.model, this.state.activeReferences[this.state.model],
      this.state.activePrompts[this.state.model], this.state.voxMode, this.sampleRate]);
  }
  qwenRuntime() {
    const site=process.platform==='win32' ? join(this.root,'.venv-qwen-tts','Lib','site-packages') : join(this.root,'.venv-qwen-tts','lib');
    return !!this.qwenPython && existsSync(this.qwenPython) && existsSync(join(this.root,'setup','qwen_tts_worker.py')) && existsSync(join(site,'qwen_tts'));
  }
  qwenWeights(spec) {
    return !!spec && spec.files.every(f=>{try{return statSync(join(this.root,'models',spec.dir,f.name)).size===f.size;}catch{return false;}});
  }
  localFish(id) {
    return id === DRAMA3.voiceId ? this.drama : id === S2PRO.voiceId ? this.s2pro : null;
  }
  reloadDrama() {
    this.drama = dramaRuntime(this.root, this.dataDir);
  }
  fishSettings(model = this.state.model) {
    const fish = this.localFish(model);
    if (!fish) return null;
    const saved = this.state.fish?.[model];
    // Both pinned speech checkpoints failed the local text checks. A preference
    // is never a capability or permission to send a prompt to a provider.
    const settings = {conversation:saved?.conversation !== false, brain:saved?.brain === true,
      sharedTextAvailable:false};
    if (model === DRAMA3.voiceId) {
      const loaded = this.worker && this.workerModel===model && this.workerDevice==='cuda';
      const stripes = fish.readyStripes();
      Object.assign(settings,{split:saved?.split===true, prepared:fish.stripeCount,
        ready:stripes.length, drives:loaded ? this.workerDrives : null,
        cacheDrives:stripes.map(p=>/^[A-Z]:/i.exec(p)?.[0].toUpperCase()).filter(Boolean)});
    }
    return settings;
  }
  setFishPreference(model, option, enabled) {
    const settings = this.fishSettings(model);
    if (!settings || model !== this.state.model || typeof enabled !== 'boolean' ||
        !['conversation','brain','split'].includes(option) ||
        (option === 'split' && (model !== DRAMA3.voiceId || (enabled && !settings.ready)))) {
      throw new Error('Check the selected local Fish voice and its storage setup.');
    }
    if (option === 'split' && (this.workerBusy || this.workerPendingCancel)) {
      throw new Error('Wait for voice generation to finish before changing drives.');
    }
    const previous = this.state.fish;
    this.state.fish = {...previous,[model]:{...previous?.[model],[option]:enabled}};
    try { this.save(); } catch (error) { this.state.fish = previous; throw error; }
    if (option === 'split' && this.workerModel===model && this.worker) this.stopWorker();
  }
  available(id) {
    if (id === LAB) return !this.configurationIssue(id);
    if (isApiVoice(id)) return !this.configurationIssue(id);
    if (this.localFish(id)) return !this.localFish(id).issue();
    if (id === VOXCPM2.voiceId) return this.voxRuntime() && this.extraWeights(VOXCPM2);
    const kokoro=this.kokoroSpec(id);
    if(kokoro)return this.kokoroRuntime() && this.extraWeights(kokoro);
    if(this.chatterSpec(id))return this.chatterRuntime() && this.extraWeights(CHATTERBOX_TURBO);
    const spec=this.qwenSpec(id);
    if(spec)return this.qwenRuntime() && this.qwenWeights(spec);
    if (id === 'zipvoice') return [this.python,join(this.root,'setup','zipvoice_worker.py'), ...['encoder.int8.onnx','decoder.int8.onnx','tokens.txt','lexicon.txt'].map(f=>join(this.zipDir,f)), ...['vocos_24khz.onnx','lexicon-en-us.txt'].map(f=>join(this.root,'models','tts',f))].every(p => p && existsSync(p));
    if (id === 'moss') {
      const tts = join(this.mossDir,'MOSS-TTS-Nano-100M-ONNX'), codec = join(this.mossDir,'MOSS-Audio-Tokenizer-Nano-ONNX');
      return [this.python,join(this.root,'setup','moss_worker.py'),join(this.root,'vendor','moss-tts-nano','onnx_tts_runtime.py'),...['browser_poc_manifest.json','tts_browser_onnx_meta.json','tokenizer.model','moss_tts_prefill.onnx','moss_tts_decode_step.onnx','moss_tts_local_decoder.onnx','moss_tts_local_cached_step.onnx','moss_tts_local_fixed_sampled_frame.onnx','moss_tts_global_shared.data','moss_tts_local_shared.data'].map(f=>join(tts,f)),...['codec_browser_onnx_meta.json','moss_audio_tokenizer_encode.onnx','moss_audio_tokenizer_encode.data','moss_audio_tokenizer_decode_full.onnx','moss_audio_tokenizer_decode_step.onnx','moss_audio_tokenizer_decode_shared.data'].map(f=>join(codec,f))].every(p=>p && existsSync(p));
    }
    const piper = PIPER_VOICES.find(m=>m.voiceId===id);
    const path = this.modelPath(id);
    return !!this.piperExe && existsSync(this.piperExe) && (piper ? piper.files.every(f=>{try{return statSync(join(this.root,'models',piper.dir,f.name)).size===f.size;}catch{return false;}}) : existsSync(path) && existsSync(path + '.json'));
  }
  speechPreview(id, voice) {
    return this.#apis.preview(id,voice,this.ffmpeg);
  }
  speechCatalog(id, force=false) {
    return this.#apis.catalog(id,force);
  }

  configurationIssue(model = this.state.model) {
    if (model === LAB) {
      try { labVoice(this.state.lab, this.voxPython); return ''; }
      catch (err) { return err.message; }
    }
    if (this.localFish(model)) return this.localFish(model).issue();
    if (isApiVoice(model)) return this.#apis.issue(model,this.state.apiVoices?.[model]);
    if (model === VOXCPM2.voiceId) {
      if (this.state.voxMode === 'reference' && !this.reference(model)) return 'Select an available VoxCPM2 reference or switch to Voice Design.';
      return '';
    }
    if (this.qwenSpec(model)?.design) return this.prompt(model) ? '' : 'Add and select a voice description for this model.';
    if (['zipvoice','moss','chatterbox-turbo',...QWEN_TTS_MODELS.filter(m=>!m.design).map(m=>m.voiceId)].includes(model)) {
      const ref = this.reference(model);
      if (!ref) return 'Add and select a reference recording for this model.';
      if ((model === 'zipvoice' || this.qwenSpec(model)) && !clean(ref.text)) return 'Add the exact transcript for the selected reference recording.';
    }
    return '';
  }
  view() {
    const active = this.state.model === LAB;
    const lab = active ? this.state.lab : null;
    const info = active && !this.configurationIssue() ? labVoice(lab,this.voxPython) : null;
    const extra = active ? [{ id:LAB, vramEstimateMb:info?.vramEstimateMb ?? null, languages:['en','de'], reference:false,
      label:info?.label ?? 'Kiku Lab (unavailable)',
      detail:'Experimental CUDA voice · Change preset in Kiku Lab' }] : [];
    return { speechError:this.#apis.error, lab, model: this.state.model, activeReference: this.state.activeReference, activeReferences: this.state.activeReferences, workerDevice: this.worker ? (this.workerDevice ?? null) : null, configurationIssue:this.configurationIssue(),
      voxMode:this.state.voxMode ?? 'design',
      fishSettings:this.fishSettings(),
      models: [...extra, ...this.#apis.views(this.state.apiVoices),
        { id:VOXCPM2.voiceId, label:VOXCPM2.label, detail:'English and German · CUDA · Voice Design or reference audio', languages:VOXCPM2.languages, reference:true, prompt:true, transcriptRequired:false, downloadId:VOXCPM2.id }, this.drama.view(), this.s2pro.view(), { id:'amy', label:'Amy', detail:'English (US) · Piper · female', reference:false }, { id:'lessac', label:'Lessac', detail:'English (US) · Piper · female', reference:false }, { id:'thorsten', label:'Thorsten', detail:'German · Piper · male', languages:['de'], reference:false }, { id:'zipvoice', label:'ZipVoice', detail:'English · CPU · reference audio and transcript', reference:true, transcriptRequired:true }, { id:'moss', label:'MOSS TTS Nano', detail:'English · CPU · reference audio', reference:true, transcriptRequired:false }, ...QWEN_TTS_MODELS.map(m=>({id:m.voiceId,label:m.label,detail:m.design?'Multilingual · voice description · sentence-level':'Multilingual · reference audio and transcript · sentence-level',languages:m.languages,reference:!m.design,transcriptRequired:!m.design,prompt:!!m.design,downloadId:m.id})), ...PIPER_VOICES.map(m=>({id:m.voiceId,label:m.label,detail:m.detail,reference:false,downloadId:m.id})), ...KOKORO_MODELS.map(m=>({id:m.voiceId,label:m.label,detail:'English (US) · Kokoro · female preset',reference:false,downloadId:m.id})), {id:CHATTERBOX_TURBO.voiceId,label:CHATTERBOX_TURBO.label,detail:'English · female reference recording over 5 seconds',reference:true,transcriptRequired:false,referenceMinSeconds:5,referenceMinExclusive:true,downloadId:CHATTERBOX_TURBO.id}].map(m => ({...m, languages:m.languages??['en'], transcriptRequired:!!m.transcriptRequired, referenceMinSeconds:m.reference ? (m.referenceMinSeconds ?? 1) : null, referenceMaxSeconds:m.reference ? 30 : null, available:this.available(m.id),configurationIssue:this.configurationIssue(m.id)})),
      references: this.state.references.map(({id,name,text,model}) => ({id,name,text,model:model || ''})), promptPresets:this.state.promptPresets, activePrompts:this.state.activePrompts };
  }
  save() { mkdirSync(this.dataDir, {recursive:true}); writeFileSync(this.file, JSON.stringify(this.state,null,2)); }
  replaceApiKey(id, value) {
    this.#apis.replaceKey(id, value);
  }

  selectApi(id, settings) {
    const profile = this.#apis.profile(id, settings);
    const issue = this.#apis.issue(id, profile);
    if (issue) throw new Error(issue);
    const before = this.state;
    this.state = {...before,model:id,activeReference:'',apiVoices:{...before.apiVoices,[id]:profile}};
    try { this.save(); } catch (error) { this.state = before; throw error; }
    if (this.workerBusy) this.stopAfterSentence = true;
    else this.stopWorker();
  }
  selectTestVoice(id) {
    if (isApiVoice(id) && this.state.model !== id)
      throw new Error('Activate this speech API in Voices before testing it.');
    const issue = this.configurationIssue(id);
    if (issue) throw new Error(issue);
    if (!isApiVoice(id)) this.selectModel(id);
  }
  selectLab(body) {
    if (body?.acknowledged !== true) throw new Error('Review the experimental voice warning in Kiku Lab first.');
    const {selection} = labVoice(body, this.voxPython);
    const before = this.state;
    this.state = {...before,model:LAB,lab:selection,activeReference:''};
    try { this.save(); } catch (error) { this.state = before; throw error; }
    if (this.workerBusy) this.stopAfterSentence = true;
    else this.stopWorker();
  }
  selectModel(id) {
    if (id === LAB && this.state.model === LAB && this.available(id)) return;
    if (![DRAMA3.voiceId,S2PRO.voiceId,VOXCPM2.voiceId,'amy','lessac','thorsten','zipvoice','moss',...QWEN_TTS_MODELS.map(m=>m.voiceId),...PIPER_VOICES.map(m=>m.voiceId),...KOKORO_MODELS.map(m=>m.voiceId),CHATTERBOX_TURBO.voiceId].includes(id) || !this.available(id)) throw new Error('This TTS model is not installed.');
    if (this.state.model !== id) { if (this.workerBusy) this.stopAfterSentence = true; else this.stopWorker(); }
    const selectedReference = this.reference(id);
    if (selectedReference) this.state.activeReferences[id] = selectedReference.id;
    this.state.model = id; this.state.activeReference = selectedReference?.id || ''; this.save();
  }
  selectReference(id, model = this.state.model) {
    const ref = this.state.references.find(r => r.id === id && (!r.model || r.model === model) && existsSync(join(this.dir, r.file)));
    if (!ref) throw new Error('Reference recording not found for this model.');
    if ((model === 'zipvoice' || (this.qwenSpec(model) && !this.qwenSpec(model).design)) && !clean(ref.text)) throw new Error('This model needs the exact transcript of the selected reference.');
    this.state.activeReferences[model] = id;
    if (model === VOXCPM2.voiceId) this.state.voxMode = 'reference';
    if (model === this.state.model) this.state.activeReference = id;
    this.save();
  }
  reference(model = this.state.model) {
    if (model === LAB || isApiVoice(model)) return undefined;
    const id = this.state.activeReferences[model] || this.state.activeReference;
    return this.state.references.find(r => r.id === id && (!r.model || r.model === model) && existsSync(join(this.dir, r.file)));
  }
  async importReference(path, transcript, name, model = this.state.model) {
    if (![VOXCPM2.voiceId,'zipvoice','moss','chatterbox-turbo',...QWEN_TTS_MODELS.filter(m=>!m.design).map(m=>m.voiceId)].includes(model)) throw new Error('This model does not support reference audio.');
    const source = clean(path), text = clean(transcript), title = clean(name) || basename(source, extname(source));
    if (title.length > 80) throw new Error('Preset name must be at most 80 characters.');
    if (text.length > 1000) throw new Error('Reference transcript must be at most 1000 characters.');
    if ((model === 'zipvoice' || this.qwenSpec(model)) && !text) throw new Error('This model needs the exact reference transcript.');
    if (this.state.references.length >= 50) throw new Error('Maximum 50 reference recordings.');
    mkdirSync(this.dir, {recursive:true, mode:0o700});
    const tmp = await mkdtemp(join(this.dir, 'import-'));
    try {
      const converted = join(tmp, 'reference.wav');
      // Reference input differs from playback. VoxCPM2 encodes at 16 kHz
      // and MOSS Nano at 48 kHz. Qwen Base, ZipVoice and Chatterbox use 24 kHz.
      const rate = model === VOXCPM2.voiceId ? 16000 : model === 'moss' ? 48000 : 24000;
      const {duration} = await prepareLocalReference(source, converted, this, rate);
      if (model === 'chatterbox-turbo' && duration <= 5) throw new Error('Chatterbox Turbo needs a reference recording longer than 5 seconds.');
      // Another selection or import can finish while the decoder is running.
      const previous = this.state;
      if (previous.references.length >= 50) throw new Error('Maximum 50 reference recordings.');
      const id = randomUUID(), file = id + '.wav', destination = join(this.dir, file);
      renameSync(converted, destination);
      this.state = {...previous,
        references:[...previous.references, {id, file, name:title, text, model}],
        activeReferences:{...previous.activeReferences, [model]:id},
      };
      if (model === VOXCPM2.voiceId) this.state.voxMode = 'reference';
      if (model === this.state.model) this.state.activeReference = id;
      try { this.save(); }
      catch (error) {
        this.state = previous;
        unlinkSync(destination);
        throw error;
      }
    } finally { await rm(tmp, {recursive:true, force:true}); }
  }
  prompt(model = this.state.model) { return this.state.promptPresets.find(p=>p.model===model && p.id===this.state.activePrompts[model]); }
  savePrompt(model, name, description) {
    if (model !== VOXCPM2.voiceId && !this.qwenSpec(model)?.design) throw new Error('This model does not support voice descriptions.');
    const title=clean(name), text=clean(description);
    if (!title || title.length>80 || !text || text.length>1000) throw new Error('Enter a preset name (up to 80 characters) and a voice description (up to 1000 characters).');
    if (this.state.promptPresets.length>=50) throw new Error('Maximum 50 voice descriptions.');
    const id=randomUUID();this.state.promptPresets.push({id,model,name:title,text});this.state.activePrompts[model]=id;
    if (model === VOXCPM2.voiceId) this.state.voxMode = 'design';
    this.save();
  }
  selectPrompt(model,id) {
    if (!this.state.promptPresets.some(p=>p.id===id&&p.model===model)) throw new Error('Voice description not found for this model.');
    this.state.activePrompts[model]=id;
    if (model === VOXCPM2.voiceId) this.state.voxMode = 'design';
    this.save();
  }
  useDefaultDesign(model) {
    if (model !== VOXCPM2.voiceId) throw new Error('No built-in design for this model.');
    delete this.state.activePrompts[model];
    this.state.voxMode = 'design';
    this.save();
  }
  stopWorker() {
    this.#apis.abort();
    this.stopAfterSentence = false;
    this.voxReadyKey = null;
    const proc = this.worker;
    this.worker = null; this.workerDevice = null;
    this.workerPendingCancel?.();
    this.workerLines?.close(); this.workerLines = null;
    if (proc) { try { proc.kill(); } catch {} }
  }
  labInfo() {
    if (this.state.model !== LAB) return null;
    try { return labVoice(this.state.lab,this.voxPython); } catch { return null; }
  }
  labRoles() { return this.labInfo()?.roles ?? []; }
  async labChat(worker,role,body,signal) {
    if (!worker || worker !== this.worker || this.workerModel !== LAB ||
        !this.labRoles().includes(role) || !this.labVerified?.includes(role) ||
        (role === 'brain' && this.workerBusy)) throw new Error('Shared role unavailable.');
    const pick=this.state.lab;
    const message={role,messages:body.messages,temperature:body.temperature,
      max_tokens:Math.min(2048,Math.max(1,Number(body.max_tokens)||220)),response_format:body.response_format};
    const job=this.workerQueue.catch(()=>{}).then(()=>{
      if (worker!==this.worker || signal?.aborted || (role==='brain' && this.workerBusy)) throw new Error('Shared request cancelled.');
      return this.generateReferenceQueued(LAB,'',pick,'auto',signal,message);
    });
    this.workerQueue=job.catch(()=>{});
    return job;
  }
  async warmLab(signal) {
    if (this.state.model !== LAB || signal?.aborted) return false;
    const pick = this.state.lab;
    const issue = this.configurationIssue();
    if (issue) throw new Error(issue);
    if (this.worker && this.labWorkerPick === pick && this.labRevision === this.labInfo()?.revision && this.workerDevice === 'cuda') return true;
    const pcm = await this.generateReference(LAB, 'Ready.', pick, signal);
    return !!pcm && !signal?.aborted && this.state.model === LAB && this.state.lab === pick;
  }
  // Lightweight Piper can start in parallel with the dialogue worker.
  async warmPiper(signal) {
    const model = this.state.model;
    if (!this.isPiper(model) || !this.piperWorkerAvailable() || !this.available(model)) return false;
    await this.generateReference(model, 'Ready.', null, signal);
    return true;
  }
  // Called only during explicit cascade setup, after loading the other models.
  // Exercise the selected conditioning and stream through the normal queue,
  // without exposing the warm-up audio to playback or conversation history.
  async warmVoxCPM2(signal) {
    const model = this.state.model;
    if (model !== VOXCPM2.voiceId || signal?.aborted || this.workerBusy || this.workerPendingCancel ||
        this.transientWorker || !this.available(model) || this.configurationIssue(model)) return false;
    const key = this.draftVoiceKey();
    if (this.worker && this.workerModel === model && this.workerDevice && this.voxReadyKey === key) return true;
    const cold = !this.worker || this.workerModel !== model;
    const requestId = this.workerRequestId + 1;
    try {
      for await (const _ of this.synthesize('Ready.', {signal})) { /* discard */ }
      return !signal?.aborted && !!this.worker && this.voxReadyKey === key && this.draftVoiceKey() === key;
    } catch (error) {
      if (!signal?.aborted) throw error;
      // Avoid retaining a new GPU worker when the caller leaves during load.
      if (cold && this.workerModel === model && this.workerRequestId === requestId) this.stopWorker();
      return false;
    }
  }
  async *synthesize(text, {signal, language='auto', firstSentence=false, clausePart} = {}) {
    // Capture the selection for the entire sentence, so changing a voice never
    // changes the sample rate half way through an utterance.
    const model = this.state.model;
    const issue = this.configurationIssue(model);
    if (issue) {
      if (isApiVoice(model)) this.#apis.notify(model,issue);
      throw new Error(issue);
    }
    const supported = isApiVoice(model) ? apiVoiceLanguages : this.view().models.find(item => item.id === model)?.languages ?? [];
    if (language !== 'auto' && !supported.includes(language)) throw new Error('The selected voice does not support the chosen language. Choose a compatible voice or use Auto.');
    if (isApiVoice(model)) {
      yield* this.#apis.synthesize(model, this.state.apiVoices[model], text, signal);
      return;
    }
    if (model === VOXCPM2.voiceId) {
      if (!this.available(model)) throw new Error('Install VoxCPM2 and run setup/install-voxcpm2.ps1 first.');
      const key = this.draftVoiceKey();
      const reference = this.state.voxMode === 'reference' ? this.reference(model) : null;
      this.workerBusy = true;
      try {
        yield* streamVoxCPM2(this, { text, language, signal,
          ...(reference ? {path:join(this.dir,reference.file)} : {prompt:this.prompt(model)?.text || VOXCPM2_DEFAULT_PROMPT}) });
        this.voxReadyKey = key;
      } finally {
        this.workerBusy = false;
        if (this.stopAfterSentence) this.stopWorker();
      }
      return;
    }
    const kokoro = this.kokoroSpec(model);
    const piper=this.isPiper(model);
    const piperFallback = async function* (self) {
      const tts = new PiperTts({exe:this.piperExe, model:this.modelPath(model), spawnImpl:this.spawnImpl, onWorker:(child,previous)=>{
        if(child){self.transientWorker=child;self.transientWorkerModel=model;}
        else if(self.transientWorker===previous){self.transientWorker=null;self.transientWorkerModel='';}
      }});
      for await (const pcm of tts.synthesize(text, {signal})) yield resamplePcm16(pcm, tts.sampleRate, self.sampleRate);
    }.bind(this);
    if (piper && !this.piperWorkerAvailable()) {
      yield* piperFallback(this);
      return;
    }
    const plain = model === LAB || kokoro || piper || !!this.localFish(model);
    const ref = plain ? null : this.qwenSpec(model)?.design ? this.prompt(model) : this.reference();
    if (!ref && !plain) throw new Error(this.qwenSpec(model)?.design ? 'Select a voice description for this model.' : 'Select a reference recording for this model.');
    this.workerBusy = true;
    try {
      if (model === LAB) {
        const pick = this.state.lab;
        const valid = () => !signal?.aborted && this.state.model === LAB && this.state.lab === pick;
        yield* labPhrases(text, phrase => this.generateReference(model, phrase, pick, signal, language), valid);
        return;
      }
      const pcm = await this.generateReference(model, text, ref, signal, language);
      if (!signal?.aborted) {
        const lead = piper && (firstSentence || clausePart === 'continuation') ? piperPadding(pcm, this.sampleRate, 2) : 0;
        const tail = piper && clausePart === 'opening' ? piperPadding(pcm, this.sampleRate, 10, true) : 0;
        yield lead || tail ? pcm.subarray(lead, pcm.length - tail) : pcm;
      }
    } catch (e) {
      if (!piper || signal?.aborted) throw e;
      this.stopWorker();
      yield* piperFallback(this);
    } finally {
      this.workerBusy = false;
      if (this.stopAfterSentence) this.stopWorker();
    }
  }
  async generateReference(model, text, ref, signal, language='auto') {
    if (signal?.aborted) throw new Error('aborted');
    // Keep a single in-flight request per worker. On cancellation the caller
    // returns immediately, while the old reply is drained before the next job.
    const job = this.workerQueue.catch(()=>{}).then(() => {
      if (signal?.aborted) throw new Error('aborted');
      return this.generateReferenceQueued(model, text, ref, language, signal);
    });
    this.workerQueue = job.catch(()=>{});
    if (!signal) return job;
    return await new Promise((resolvePromise, reject) => {
      let done=false;
      const finish=(error,value)=>{if(done)return;done=true;signal.removeEventListener('abort',abort);if(error)reject(error);else resolvePromise(value);};
      const abort=()=>finish(new Error('aborted'));
      signal.addEventListener('abort',abort,{once:true});
      if(signal.aborted)abort();
      job.then(value=>finish(null,value),error=>finish(error));
    });
  }
  async generateReferenceQueued(model, text, ref, language, signal, chat=null) {
    const lab = model === LAB;
    if (lab && (this.state.model !== LAB || ref !== this.state.lab)) throw new Error('Voice changed.');
    const fish = lab ? labVoice(ref,this.voxPython) : this.localFish(model);
    if (this.worker && (this.workerModel !== model || (lab && (this.labWorkerPick !== ref || this.labRevision !== fish.revision)))) this.stopWorker();
    if (!this.worker) {
      const spec=this.qwenSpec(model), kokoro=this.kokoroSpec(model), chatter=this.chatterSpec(model);
      const piper=this.isPiper(model);
      const args = lab ? fish.args : fish ? ['-P', '-B', fish.script, fish.weights, ...(fish.codec ? [fish.codec] : [])] : piper ? [join(this.root,'setup','piper_worker.py'),this.modelPath(model)] : kokoro ? [join(this.root,'setup','kokoro_worker.py'),join(this.root,'models',kokoro.dir),String(kokoro.sid)] : chatter ? [join(this.root,'setup','chatterbox_worker.py'),join(this.root,'models',chatter.dir)] : spec ? [join(this.root,'setup','qwen_tts_worker.py'),join(this.root,'models',spec.dir),String(spec.vramEstimateMb)] : model === 'zipvoice' ? [join(this.root,'setup','zipvoice_worker.py'),this.zipDir,join(this.root,'models','tts')] : [join(this.root,'setup','moss_worker.py'),join(this.root,'vendor','moss-tts-nano'),this.mossDir];
      if (model === DRAMA3.voiceId && this.state.fish?.[model]?.split === true) args.push(...fish.readyStripes());
      this.workerDrives = null;
      const proc = this.spawnImpl(fish ? fish.python : piper ? this.piperPython : chatter ? this.chatterPython : spec ? this.qwenPython : this.python, ['-u', ...args], {stdio:['pipe','pipe','pipe'], windowsHide:true, env:lab ? labEnv() : fish ? dramaEnv(fish.paths) : safeChildEnv()});
      this.worker = proc;
      this.labWorkerPick = lab ? ref : null;
      this.labRevision = lab ? fish.revision : '';
      this.labVerified = [];
      this.workerModel = model;
      this.workerDevice = null;
      this.workerErrorTail = '';
      this.workerLines = createInterface({input:proc.stdout});
      proc.stderr.on('data', data => { this.workerErrorTail = (this.workerErrorTail + String(data)).slice(-600); });
      proc.on('error', () => {});
      proc.stdin.on('error', () => {});
      proc.once('exit', () => { if (this.worker === proc) { this.worker = null; this.workerDevice = null; this.workerLines?.close(); this.workerLines = null; } });
    }
    const proc = this.worker;
    const lines = this.workerLines;
    const id = ++this.workerRequestId;
    return await new Promise((resolvePromise, reject) => {
      let done = false;
      const finish = (error, value) => {
        if (done) return; done = true; clearTimeout(timer); lines.off('line', onLine);
        proc.off('exit', exited); proc.off('error', failed);
        if (fish) signal?.removeEventListener('abort', abort);
        if (this.workerPendingCancel === cancel) this.workerPendingCancel = null;
        if (error) reject(error); else resolvePromise(value);
      };
      const exited = () => {
        if (fish) return finish(new Error(fish.name+' stopped. Check CUDA, available memory and the Fish Speech runtime.'));
        const detail=this.workerErrorTail.trim().split(/\r?\n/).at(-1)?.slice(0,200);
        finish(new Error(detail ? `Voice worker stopped: ${detail}` : 'Voice worker stopped. Check the model runtime.'));
      };
      const failed = e => finish(e);
      const cancel = () => finish(new Error('Voice worker stopped.'));
      const abort = () => {
        // The outer iterator already drops cancelled playback. Drain this
        // request in the serial queue instead of reloading a warm GPU worker.
        if (lab && !this.labVerified?.length && this.workerDevice==='cuda') return;
        if (lab && this.labVerified?.length) {
          // A cancelled turn must never tear down the other shared roles.
          try { proc.stdin.write(JSON.stringify({op:'cancel',id})+'\n'); } catch {}
          finish(new Error('aborted'));
          return;
        }
        finish(new Error('aborted'));
        if (this.worker === proc) this.stopWorker();
      };
      const timer = setTimeout(() => { finish(new Error(fish ? fish.name+' timed out. Try a shorter sentence.' : 'Reference voice timed out.')); if (this.worker === proc) this.stopWorker(); }, fish ? 300000 : 180000);
      this.workerPendingCancel = cancel;
      proc.once('exit', exited); proc.once('error', failed);
      const onLine = line => {
        try {
          const result = JSON.parse(line);
          if (result.id !== id) return;
          if (result.error) throw new Error(result.error);
          if (chat) {
            if (result.role !== chat.role || result.finish !== 'stop' || typeof result.content !== 'string' ||
                !result.content.trim() || result.content.length>65535) throw new Error('Invalid shared response.');
            return finish(null,result.content);
          }
          if (lab && result.split === true) return finish(null,null);
          const pcm = Buffer.from(result.pcm,'base64');
          if (fish && (result.device !== 'cuda' || result.rate !== 44100 || !pcm.length || pcm.length % 4096)) {
            throw new Error('Invalid '+fish.name+' audio.');
          }
          if (lab && Array.isArray(result.sharedRoles)) {
            this.labVerified = fish.roles.filter(role=>result.sharedRoles.includes(role));
          }
          this.workerDevice = result.device ?? 'cpu';
          if (model===DRAMA3.voiceId) this.workerDrives = [1,2,3].includes(result.ssdDrives) ? result.ssdDrives : 1;
          finish(null, result.rate ? resamplePcm16(pcm,result.rate,this.sampleRate) : pcm);
        } catch (error) {
          finish(error);
          if (fish && !chat && this.worker === proc) this.stopWorker();
        }
      };
      lines.on('line', onLine);
      if (fish) {
        signal?.addEventListener('abort', abort, {once:true});
        if (signal?.aborted) return abort();
      }
      const request=chat ? {op:'chat',...chat} : fish || this.isPiper(model) || this.kokoroSpec(model) ? {text} : this.qwenSpec(model)?.design ? {text, prompt:ref.text} : {text, path:join(this.dir,ref.file), transcript:ref.text};
      request.id=id;
      if (this.qwenSpec(model)) request.language=language;
      try { proc.stdin.write(JSON.stringify(request) + '\n'); } catch (e) { finish(e); }
    });
  }
}
