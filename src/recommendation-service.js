// The desktop asks for a fresh ranking before committing a specific choice.
// These decisions must not download models or start any benchmark workers.
import {createHash} from 'node:crypto';
import {existsSync} from 'node:fs';
import {join} from 'node:path';
import {recommend} from './recommend.js';
import {LANGUAGE_MODES} from './power-settings.js';

const fields = {
  pipeline:['cascade','semi-full-duplex'],
  profile:['balanced','responsive','voice','gaming'],
  voiceMode:['any','design','reference','both'],
  speakers:['solo','group'],
  language:LANGUAGE_MODES,
};

function preferences(query, current) {
  function pick(key, fallback) {
    const value = query.get(key) ?? fallback;
    if (!fields[key].includes(value)) throw new Error('Invalid recommendation ' + key + '.');
    return value;
  }
  function toggle(key) {
    const value = query.get(key) ?? '0';
    if (value !== '0' && value !== '1') throw new Error('Invalid recommendation filter.');
    return value === '1';
  }
  const preferred = query.get('preferred') || null;
  if (preferred && !/^[a-zA-Z0-9._-]{1,120}$/.test(preferred)) throw new Error('Invalid pinned model.');
  const pipeline = pick('pipeline',current.pipeline);
  const cascade = pipeline === 'cascade';
  return {pipeline,profile:pick('profile','balanced'),preferred,
    language:pick('language',current.language),
    speakers:cascade ? pick('speakers','solo') : 'solo',
    voiceMode:cascade ? pick('voiceMode','any') : 'any',
    installedOnly:toggle('installedOnly'),gpuVoiceOnly:cascade && toggle('gpuVoiceOnly')};
}

// Resolve effective devices without launching a model or probing every card.
// CPU ASR is distinct from a missing estimate for a custom GPU device.
export function runtimeRows(rows,{speechExe,moshiDir,asrDevice,nemotronDevice,languageFor,dialogBackend,
  speechDevice,moshiDevice,voiceDevice,hasFile=existsSync}) {
  nemotronDevice = String(nemotronDevice).trim().toLowerCase();
  const speechReady = !!speechExe && hasFile(speechExe);
  return rows.map(source=>{
    const row = {...source,language:languageFor(source.id)};
    if (row.backend === 'speechcpp' || row.backend === 'speech.cpp') row.runtimeReady = speechReady;
    if (row.backend === 'moshi') row.runtimeReady = !!moshiDir && hasFile(join(moshiDir,(row.tool || 'personaplex')+'.exe'));
    if (row.backend === 'speechcpp' || row.backend === 'moshi') {
      const device = row.backend === 'moshi' ? moshiDevice : speechDevice;
      row.deviceLabel = String(device || 'GPU').toUpperCase();
      if (row.deviceLabel === 'CPU') row.vramEstimateMb = 0;
    } else if (row.role === 'asr') {
      if (row.backend === 'nemotron-stream') {
        row.vramEstimateMb = nemotronDevice === 'cpu' ? 0 : Math.max(2350,row.vramEstimateMb || 0);
        row.deviceLabel = nemotronDevice === 'cpu' ? 'CPU' : nemotronDevice === 'cuda' ? 'CUDA' : 'Auto · CUDA budget';
      } else if (row.backend === 'speech.cpp') {
        row.deviceLabel = (asrDevice || 'cpu').toUpperCase();
        if (row.deviceLabel !== 'CPU' && !row.vramEstimateMb) row.vramEstimateMb = null;
      } else if (row.backend === 'transcribe.cpp') row.deviceLabel = 'CPU';
    } else if (row.role === 'dialog') {
      row.deviceLabel = String(dialogBackend(row)||'auto').toUpperCase();
    } else if (row.role === 'tts') {
      if (row.loaded && voiceDevice && /^cpu$/i.test(voiceDevice)) {
        row.deviceLabel = 'CPU';
        row.vramEstimateMb = 0;
      } else if (['tts-voxcpm2','tts-drama-3','tts-s2-pro'].includes(row.id)) row.deviceLabel = 'CUDA';
      else if (row.vramEstimateMb === 0) row.deviceLabel = 'CPU';
      else if (row.id.startsWith('tts-qwen-') || row.id === 'tts-chatterbox-turbo') {
        row.deviceLabel = row.loaded && /^cuda(:\d+)?$/i.test(voiceDevice) ? 'CUDA' : 'GPU preferred';
      }
    }
    return row;
  });
}

// Never publish a path, stored transcript or voice description with a suggestion.
function revision(current,options,rows) {
  const state = rows.filter(m=>m.active||m.loaded).map(m=>[m.id,!!m.active,!!m.loaded,m.deviceLabel]);
  return createHash('sha256').update(JSON.stringify([current,options,state])).digest('hex');
}

export function createRecommendationHandler({snapshot,modelRoster,probe,busy,apply,activate,now=Date.now}) {
  const wait = 'Finish the call, model operation or preview first. Then refresh recommendations.';
  const changed = 'Model choices, settings or free VRAM changed. Refresh recommendations.';
  return async ({url,method,auth,body})=>{
    if (method !== 'GET' && method !== 'POST') throw new Error('Use GET or POST.');
    const saving = method === 'POST';
    if (saving && !auth) throw new Error('Unauthorized.');
    if (saving && busy()) throw new Error(wait);
    const start = now();
    const before = snapshot();
    const options = preferences(url.searchParams,before);
    const cascade = options.pipeline === 'cascade';
    const ids = body?.models;
    if (saving && (!Array.isArray(ids) || ids.length !== (cascade ? 3 : 1) ||
        ids.some(id=>typeof id !== 'string'||id.length>120) || typeof body?.revision !== 'string')) {
      throw new Error('Select a complete recommendation.');
    }
    const gpu = await Promise.resolve().then(probe).catch(()=>null);
    const {models} = await modelRoster();
    const current = snapshot();
    const key = revision(current,options,models);
    if (saving && (now()-start>1500 || key !== body.revision ||
        JSON.stringify(before)!==JSON.stringify(current))) throw new Error(changed);
    let restriction = '';
    if (options.pipeline !== current.pipeline) restriction = 'Switch architecture in Studio to use this setup.';
    else if (current.language !== 'auto' && options.language !== current.language) restriction = 'Match the language in Settings before selecting this setup.';
    else if (cascade && current.external) restriction = 'An external speech or dialogue override is active. These local setups are for comparison only.';
    else if (busy()) restriction = wait;
    const result = recommend({...options,gpu,catalog:models,installed:models.filter(m=>m.installed).map(m=>m.id),
      reserveMb:current.reserveMb});
    const choices = result.choices ?? [];
    for (const choice of choices) {
      for (const part of choice.parts) {
        const m = models.find(row=>row.id === part.id);
        part.device = m?.deviceLabel ?? '';
        part.installed = !!m?.installed;
        part.loaded = !!m?.loaded;
      }
      const conflict = cascade && models.some(m=>m.loaded && ['asr','dialog','tts'].includes(m.role) && !choice.models.includes(m.id));
      choice.unavailable = restriction || (conflict ? 'Unload the previous models in Loaded models, then refresh.' : '');
      if (choice.unavailable) choice.ready = false;
    }
    if (!saving) {
      return {ok:true,...result,revision:key,restriction,
        totalMb:Number.isFinite(gpu?.total) && gpu.total>0 ? gpu.total : null};
    }
    if (restriction) throw new Error(restriction);
    const choice = choices.find(c=>c.models.length===ids.length && c.models.every((id,i)=>id===ids[i]));
    if (!choice?.ready || choice.selected || now()-start>1500) throw new Error(choice?.unavailable || changed);
    if (busy()) throw new Error(wait);
    if (cascade) return {ok:true,...apply(ids,models)};
    activate(ids[0]);
    return {ok:true,started:ids[0]};
  };
}
