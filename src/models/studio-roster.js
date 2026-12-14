// The model library, loaded-worker list and recommendations share this snapshot.
// Reading the roster does not start inference or make requests to model servers.
import {existsSync} from 'node:fs';
import {effectiveLanguage} from '../power-settings.js';
import {runtimeRows} from '../recommendation-service.js';
import {mergeModelRoster} from './cascade.js';
import {LOCAL_FISH} from './drama3-tts.js';
import {VOXCPM2} from './voxcpm2-tts.js';
import {QWEN_TTS_MODELS} from './qwen-tts.js';
import {PIPER_VOICES} from './piper-voices.js';
import {KOKORO_MODELS} from './kokoro-tts.js';
import {CHATTERBOX_TURBO} from './chatterbox-tts.js';

// The job registry needs these IDs before the first async roster request.
export function localVoiceModels(voices) {
  return voices.models.filter(m=>!m.downloadId && !m.api).map(m=>({
    id:'tts-'+m.id,voiceId:m.id,label:m.label,short:m.label,role:'tts',component:true,
    backend:m.reference?'CPU':'Piper',quantization:'',languages:m.languages??['en'],
    pipelines:['cascade'],vramEstimateMb:0,capabilities:{tts:true,voiceCloning:m.reference},
    ...(m.id === 'kiku-lab' ? {
      backend:'Kiku Lab',deviceLabel:'CUDA',manualSelection:true,vramEstimateMb:m.vramEstimateMb,
      capabilities:{tts:true,voiceCloning:true},
    } : {}),
    installed:m.available,support:{status:m.available?'supported':'missing',reason:m.detail},
  }));
}

// Only the explicitly selected API is eligible in Test Center. Never include a
// provider in local downloads, recommendations, resident models or benchmarks.
export function activeApiVoice(voices) {
  const m = voices.models.find(m=>m.id===voices.model && m.api);
  if (!m) return [];
  return [{
    id:'tts-'+m.id,voiceId:m.id,label:m.label+' · '+m.api.model,short:m.label,role:'tts',component:true,
    backend:'API',deviceLabel:'API',quantization:'',languages:m.languages,pipelines:['cascade'],
    active:true,loaded:false,installed:m.available,runtimeReady:m.available,vramEstimateMb:0,
    capabilities:{tts:true},configurationIssue:m.configurationIssue,
    support:{status:m.available?'supported':'missing',reason:m.configurationIssue||m.detail},
  }];
}

export async function studioRoster({manager,power,asrModels,textModels,ttsVoices,embedding,labBackbone}) {
  const [speechModels,bench] = await Promise.all([manager.list(),manager.benchmarks()]);
  const voices = ttsVoices.view();
  const speech = speechModels.map(m=>({
    id:m.id,label:m.label,short:m.short,backend:m.backend,tool:m.tool,quantization:m.quantization,
    languages:m.languages,installed:m.installed,active:m.active,loaded:m.loaded,
    vramEstimateMb:m.vramEstimateMb??null,pipelines:m.pipelines??[],capabilities:m.capabilities??null,
    support:m.support,benchmark:m.benchmark??null,manualDownload:m.manualDownload===true,license:m.license,
  }));
  function voice(m,installed,runtimeReady) {
    return {...m,files:undefined,short:m.label,installed,runtimeReady,
      active:voices.model===m.voiceId,loaded:!!ttsVoices.worker && ttsVoices.workerModel===m.voiceId,
      benchmark:bench[m.id]??null,configurationIssue:ttsVoices.configurationIssue(m.voiceId),
      ...(m.dir ? {path:manager.dirFor(m)} : {})};
  }
  const local = localVoiceModels(voices).map(m=>voice(m,m.installed));
  const qwenReady = ttsVoices.qwenRuntime();
  const piperReady = !!ttsVoices.piperExe && existsSync(ttsVoices.piperExe);
  const kokoroReady = ttsVoices.kokoroRuntime();
  const textRows = textModels.list(bench);
  const labVoice = voices.models.find(m=>m.id==='kiku-lab' && voices.model===m.id);
  if (labVoice) {
    const row=local.find(m=>m.voiceId==='kiku-lab');
    if(row && labBackbone?.status) {
      row.resources={...row.resources,labRouting:labBackbone.status()};
    }
    for (const role of ['dialog','brain']) {
      if (!labBackbone?.active(role)) continue;
      for (const item of textRows) if (item.role===role) item.active=false;
      const label=labVoice.label.split(' · ')[0]+' · Shared';
      textRows.push({id:'lab-shared-'+role,role,component:true,active:true,loaded:true,
        installed:true,runtimeReady:true,manualSelection:true,backend:'Kiku Lab',deviceLabel:'CUDA',
        label,short:label,pipelines:['cascade'],languages:labVoice.languages,vramEstimateMb:0,
        support:{status:'supported',reason:'Uses the active voice worker.'}});
    }
  }
  const rows = mergeModelRoster(speech,[
    ...asrModels.list(bench),
    voice(VOXCPM2,ttsVoices.extraWeights(VOXCPM2),ttsVoices.voxRuntime()),
    ...LOCAL_FISH.map(model=>{
      const worker=ttsVoices.localFish(model.voiceId);
      return {...voice(model,worker.installed(),worker.runtimeReady()),
        path:worker.weights,manualDownload:worker.external,external:worker.external};
    }),
    ...local,
    ...QWEN_TTS_MODELS.map(m=>voice({...m,support:qwenReady ? m.support :
      {status:'experimental',reason:'Install the Qwen-TTS Python runtime to use this downloaded model.'}},
      ttsVoices.qwenWeights(m),qwenReady)),
    ...PIPER_VOICES.map(m=>voice(m,manager.installed(m),piperReady)),
    ...KOKORO_MODELS.map(m=>voice(m,manager.installed(m),kokoroReady)),
    voice(CHATTERBOX_TURBO,manager.installed(CHATTERBOX_TURBO),ttsVoices.chatterRuntime()),
    ...textRows,...embedding.list(bench),
  ]);
  return {mode:power.languageMode,apiVoices:activeApiVoice(voices),models:runtimeRows(rows,{
    speechExe:manager.exe,moshiDir:manager.moshiDir,asrDevice:asrModels.hub.device,
    speechDevice:manager.device,moshiDevice:manager.moshiDevice,voiceDevice:voices.workerDevice,
    nemotronDevice:asrModels.env.KIKU_NEMOTRON_DEVICE||'auto',
    languageFor:id=>effectiveLanguage(power,id),dialogBackend:m=>textModels.backendFor(m),
  })};
}
