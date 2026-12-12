// Save the next call's selections without invoking load(), starting a worker,
// changing the Brain model or modifying any of the user's voice presets.
import {lstatSync, mkdirSync, readFileSync, renameSync, statSync, unlinkSync, writeFileSync} from 'node:fs';
import {randomUUID} from 'node:crypto';
import {isDeepStrictEqual} from 'node:util';
import {ASR_MODELS} from './models/asr-catalog.js';

const changed = 'Model availability changed. Refresh recommendations and try again.';
const selectionChanged = 'Saved settings changed. Restart Studio and refresh recommendations.';
function executable(path) {
  try { return !!path && statSync(path).isFile(); } catch { return false; }
}

function read(path) {
  const info = lstatSync(path,{throwIfNoEntry:false});
  if (!info) return null;
  if (!info.isFile() || info.nlink !== 1) throw new Error(selectionChanged);
  return readFileSync(path,'utf8');
}

function asrSnapshot({statePath:path,savedId}) {
  const before = read(path);
  if (before === null ? savedId !== null :
      typeof savedId !== 'string' || !isDeepStrictEqual(JSON.parse(before),{id:savedId})) {
    throw new Error(selectionChanged);
  }
  return {path,before};
}

function snapshot(path,current,{voice=false}={}) {
  const before = read(path);
  const saved = before === null ? {} : JSON.parse(before);
  if (!saved || typeof saved !== 'object' || Array.isArray(saved)) throw new Error(selectionChanged);
  if (voice) {
    // TtsVoices migrates the former single reference into a per-model map
    // on startup. Compare the same migration while keeping the original bytes.
    saved.activeReference ??= '';
    saved.activeReferences ??= {};
    const model = saved.model ?? current.model;
    if (saved.activeReference && !saved.activeReferences[model]) {
      saved.activeReferences[model] = saved.activeReference;
    }
  }
  // Managers may have populated defaults missing from older settings files.
  if (Object.keys(saved).some(k => !isDeepStrictEqual(saved[k],current[k]))) {
    throw new Error(selectionChanged);
  }
  return {path,before};
}

function replace(path,expected,next) {
  if (next === null) {
    if (read(path) !== expected) throw new Error(selectionChanged);
    unlinkSync(path);
    return;
  }
  const temp = path + '.' + randomUUID() + '.tmp';
  try {
    writeFileSync(temp,next,{flag:'wx',mode:0o600,flush:true});
    if (read(path) !== expected) throw new Error(selectionChanged);
    renameSync(temp,path);
  } catch (error) {
    if (error.code !== 'EEXIST') {
      try { unlinkSync(temp); } catch { /* No temporary file was created. */ }
    }
    throw error;
  }
}

// The host checks a fresh ranking, overrides, and call/job locks before entry.
// Keep this operation synchronous so no other Studio request can interleave.
export function applyCascadeSelection({ids,asrModels,textModels,ttsVoices,roster}) {
  const rows = Array.isArray(roster) ? roster : roster?.models;
  const roles = ['asr','dialog','tts'];
  if (!Array.isArray(rows) || !Array.isArray(ids) || ids.length !== roles.length ||
      !roles.every((role,i) => {
        const matches = rows.filter(m => m.id === ids[i]);
        const m = matches[0];
        return matches.length === 1 && m.role === role && m.pipelines?.includes('cascade') &&
          ['supported','experimental'].includes(m.support?.status) && m.installed === true &&
          m.runtimeReady !== false && !m.configurationIssue;
      })) throw new Error(changed);

  const [asrId,dialogId,ttsId] = ids;
  const {hub} = asrModels;
  const asr = ASR_MODELS.find(m=>m.id===asrId);
  const path = asr && asrModels.path(asr);
  const dialog = textModels.spec(dialogId);
  const voice = ttsVoices.view().models.find(v=>(v.downloadId ?? 'tts-'+v.id) === ttsId);
  const voiceId = rows.find(m=>m.id===ttsId).voiceId;
  if (!path || dialog?.role !== 'dialog' || !textModels.installed(dialog) ||
      !voice?.available || voice.configurationIssue || (voiceId && voice.id !== voiceId)) throw new Error(changed);
  const runtime = asrModels.runtime(asr);
  const backend = textModels.backendFor(dialog);
  if ((!runtime && !executable(asr.backend === 'transcribe.cpp' ? hub.reduxExe : asrModels.exe)) ||
      !executable(textModels.runtimePath(backend)) || (backend === 'cuda' && textModels.cpuOnlyRuntime())) {
    throw new Error('Install the missing runtime listed in Models and refresh recommendations.');
  }
  if (hub.speakers.size || hub.retiring.size || ttsVoices.workerBusy ||
      ttsVoices.transientWorker || ttsVoices.workerPendingCancel) {
    throw new Error('Wait until speech recognition and voice playback have stopped.');
  }
  const running = textModels.running.get('dialog');
  if ((running && running.id !== dialogId) || (ttsVoices.worker && ttsVoices.workerModel !== voice.id)) {
    throw new Error('Unload the previous conversation or voice model in Loaded models, then refresh recommendations.');
  }

  // Mirror TtsVoices.selectModel's preset mapping without stopping a worker.
  const previous = {dialog:textModels.selection,voice:ttsVoices.state,
    hub:{model:hub.model,backend:hub.backend,nemotron:hub.nemotron}};
  const selected = ttsVoices.reference(voice.id);
  const nextVoice = {...previous.voice,model:voice.id,activeReference:selected?.id || '',
    activeReferences:{...previous.voice.activeReferences}};
  if (selected) nextVoice.activeReferences[voice.id] = selected.id;
  const nextDialog = {...previous.dialog,dialog:dialogId};
  const committed = [];
  try {
    mkdirSync(asrModels.manager.dataDir,{recursive:true});
    const updates = [
      {...asrSnapshot(asrModels),after:JSON.stringify({id:asrId})},
      {...snapshot(textModels.statePath,previous.dialog),after:JSON.stringify(nextDialog,null,2)},
      {...snapshot(ttsVoices.file,previous.voice,{voice:true}),after:JSON.stringify(nextVoice,null,2)},
    ];
    for (const update of updates) {
      if (update.before === update.after) continue;
      replace(update.path,update.before,update.after);
      committed.push(update);
    }
    asrModels.select(asr,path,runtime);
    textModels.selection = nextDialog;
    ttsVoices.state = nextVoice;
    asrModels.savedId = asrId;
    return {selected:true,models:[...ids]};
  } catch (error) {
    Object.assign(hub,previous.hub);
    textModels.selection = previous.dialog;
    ttsVoices.state = previous.voice;
    let restored = true;
    for (const {path,before,after} of committed.reverse()) {
      try { replace(path,after,before); } catch { restored = false; }
    }
    // Filesystem errors can contain private paths. Do not send them over the bridge.
    if (!restored) throw new Error('Could not restore every selection. Check Models and Voices before starting a call.');
    if (error.message === selectionChanged) throw error;
    throw new Error('Could not save this recommendation. The previous selections were kept.');
  }
}
