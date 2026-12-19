// Studio host with opt-in Haru live calls; no recording persistence.
import { LabBackbone } from '../src/models/lab-backbone.js';
import { Client, Events, GatewayIntentBits, ChannelType, PermissionFlagsBits, Options, Partials, Status } from 'discord.js';
import { discordGatewayOptions } from './discord-gateway.mjs';
import * as voice from '@discordjs/voice';
import { Opus } from '../src/opus.js';
const {AudioPlayerStatus, VoiceConnectionStatus, joinVoiceChannel, getVoiceConnection, createAudioPlayer, createAudioResource, StreamType, entersState}=voice;
import { Readable } from 'node:stream';
import { once } from 'node:events';
import { setTimeout as delay } from 'node:timers/promises';
import { Studio, commands, UserError } from '../src/index.js';
import { LiveCalls, liveCommands, isLiveCommand, soloChannel } from '../src/live.js';
import { VoiceModeration } from '../src/moderation.js';
import { DiscordIntegrations } from '../src/integrations.js';
import { TaskRouting } from '../src/task-routing.js';
import { IntegrationDialog } from '../src/integration-dialog.js';
import { resolve } from 'node:path';
import { readFileSync, writeFileSync, renameSync, existsSync } from 'node:fs';
import { ModelLatency } from '../src/model-latency.js';
import { OpenCodeRouter } from '../src/opencode-router.js';
import { ConversationApi, API_DIALOG } from '../src/conversation-api.js';
import { improvePersona, personaTarget } from '../src/persona-editor.js';
import { startControlBridge } from './control-bridge.mjs';
import { DramaStorage } from './drama3-storage.mjs';
import { connectStudioBot, takeStudioSession, studioLifecycle, startupStatus, studioMarker } from './studio-session.mjs';
import { createServiceBrainEventStream } from './brain-service-stream.mjs';
import { ModelManager } from '../src/models/manager.js';
import { AsrHub } from '../src/asr.js';
import { localCohereConfig, localVadConfig } from '../src/streaming-vad.js';
import { sovOmniDialog } from '../src/models/sov-omni.js';
import { ensurePipeline, isUsable } from '../src/models/catalog.js';
import { createRecommendationHandler } from '../src/recommendation-service.js';
import { applyCascadeSelection } from '../src/apply-recommendation.js';
import { powerSettings, mergePowerSettings, effectiveLanguage } from '../src/power-settings.js';
import { gpuStats, modelState, controlCallStatus } from '../src/control-api.js';
import { studioProfile } from '../src/studio-personality.js';
import { languageDirective } from '../src/brain.js';
import { LiveModelChanges } from '../src/live-model-changes.js';
import { createModelUnloader } from '../src/model-unload.js';
import { ModelJobs } from '../src/model-jobs.js';
import { ResidentModels } from '../src/model-resident.js';
import { TestStudio } from '../src/test-studio.js';
import { LOCAL_FISH } from '../src/models/drama3-tts.js';
import { VOXCPM2 } from '../src/models/voxcpm2-tts.js';
import { QWEN_TTS_MODELS } from '../src/models/qwen-tts.js';
import { PIPER_VOICES } from '../src/models/piper-voices.js';
import { KOKORO_MODELS } from '../src/models/kokoro-tts.js';
import { CHATTERBOX_TURBO } from '../src/models/chatterbox-tts.js';
import { TEXT_MODELS } from '../src/models/text-catalog.js';
import { TextModels } from '../src/models/text-manager.js';
import { ASR_MODELS } from '../src/models/asr-catalog.js';
import { AsrModels } from '../src/models/asr-manager.js';
import { EmbeddingSearch, E5_MODEL } from '../src/models/embedding.js';
import { searchMembers } from '../src/members.js';
import { discordAvatars } from './discord-avatars.mjs';
import { projectGraph } from '../src/brain-graph.js';
import { callMemory } from '../src/call-memory.js';
import { callMemoryOn } from '../src/store.js';
import { startLocal, localIdentity, LOCAL_SERVER, LOCAL_SPEAKER } from '../src/local-call.js';
import { localVoiceModels, studioRoster } from '../src/models/studio-roster.js';
import { BrainClient } from '../src/brain-client.js';
import { createBrainRetrieval, prepareBrainRetrieval } from '../src/brain-retrieval.js';
import { Cascade } from '../src/cascade.js';
import { AvatarDrive } from '../src/avatar-drive.js';
import { TtsVoices } from '../src/tts-voices.js';
import { reloadSpeechKey } from './studio-discord.mjs';
import { ChannelDebug } from '../src/channel-debug.js';
import { spokenReply } from '../src/spoken-reply.js';
import { speechApiKeys } from '../src/models/api-tts.js';
import { brainLive } from './brain-live.mjs';
import { brainBridgeHandlers } from './brain-bridge.mjs';
import { characterOptions } from '../src/haru.js';
const { DISCORD_TOKEN:token, DISCORD_GUILD_ID:discordGuild, DISCORD_OPERATOR_IDS:ids='', HARU_PYTHON:python, HARU_SPEECH_EXE:speechExe, HARU_MODEL_DEVICE:modelDevice='gpu', FFMPEG_PATH:ffmpeg='ffmpeg', FFPROBE_PATH:ffprobe='ffprobe', HARU_DATA_DIR, HARU_HF_TOKEN:hfToken='' }=process.env;
const dataDir=HARU_DATA_DIR||resolve(process.cwd(),'data/companion-studio');
const studioSession=takeStudioSession();
const extractKey=process.env.KIKU_EXTRACT_KEY||'';
delete process.env.KIKU_EXTRACT_KEY;
const localOnly=process.env.KIKU_LOCAL_HOST==='1';
const guildId=localOnly?LOCAL_SERVER:discordGuild;
// The Studio does not need the token in FFmpeg/Python child processes.
delete process.env.DISCORD_TOKEN;
let apiKeys = speechApiKeys({});
delete process.env.KIKU_FISH_API_KEY;
delete process.env.KIKU_ELEVENLABS_API_KEY;
delete process.env.KIKU_OPENROUTER_API_KEY;
if((!localOnly&&(!token||!guildId))||!dataDir){
  studioMarker(studioSession,!token?'token':'guild');
  console.error('Run START.cmd instead of starting the host directly.');process.exit(1);
}
const sovOmni = sovOmniDialog(process.env.KIKU_SOV_OMNI_URL,process.env.KIKU_SOV_OMNI_KEY);
const manager=new ModelManager({root:process.cwd(),dataDir,exe:speechExe,device:modelDevice,python,ffmpeg,hfToken,env:process.env,log:console.log});
// Idle power policy (Settings → Idle & Power in the Rune app):
// - no call and no activity for N minutes → unload the model, freeing VRAM
// - a call with no audio in either direction for N minutes → leave it and unload
const powerFile=resolve(dataDir,'control-settings.json');
function readPowerFile(){try{return JSON.parse(readFileSync(powerFile,'utf8'));}catch{return {};}}
function writePower(v){
  const temp=powerFile+'.tmp';
  try {
    writeFileSync(temp,JSON.stringify(v,null,2));
    renameSync(temp,powerFile);
    return true;
  } catch(e) {
    console.log('[Power] Could not save settings: '+(e?.message??e));
    return false;
  }
}
// Idle/power plus the automatic-downgrade knobs read by ModelManager.enforceHeadroom.
let power=powerSettings(readPowerFile(),manager.pressureSettings());
// The duplex model is unnecessary in cascade mode: do not occupy VRAM on startup.
try{await manager.init({autoLoad:!localOnly&&power.duplex,power});}catch(e){console.error('[Models]',e.message);}
let unloadController;
manager.applyPowerSettings(power);
let lastSeen=Date.now();
const touch=()=>{lastSeen=Date.now();};
const powerTimer=setInterval(async()=>{
  if(closing||active||manager.switching||unloadController?.status().running)return;
  try{
    if(live?.busy){
      const s=live.lease.current;
      if(!s||s.setupPending||s.closed)return;
      const limit=(power.callIdleMinutes??0)*60000;
      if(limit>0&&live.callIdleMs()>=limit){
        await live.stop(s,`Idle timeout: no audio for ${power.callIdleMinutes} minutes.`);
        if(manager.client){await manager.unload();console.log('[Power] Call was idle: left the call and released VRAM.');}
        lastSeen=Date.now();
      }
      return;
    }
    if(power.idleUnloadMinutes>0&&manager.client&&Date.now()-lastSeen>=power.idleUnloadMinutes*60000){
      await manager.unload();
      console.log(`[Power] No activity for ${power.idleUnloadMinutes} minutes: model unloaded and VRAM released.`);
    }
  }catch(e){console.log('[Power] Idle check failed: '+(e?.message??e));}
},30000);powerTimer.unref?.();
// Automatic fallback check. Idle only: a live call or a preview always wins.
const headroom=setInterval(()=>{
  if(closing||active||manager.switching||unloadController?.status().running)return;
  if(live?.busy){
    // A call no longer blocks the VRAM check: it downgrades by swapping the
    // model under the running call instead of ending it.
    live.autoHeadroom?.().then(r=>{
      if(r?.changed)console.log('[Models] Automatic fallback during the call: '+(r.model?.label??'model')+' ('+(r.reason??'GPU pressure')+'). The saved selection is unchanged.');
    }).catch(e=>console.log('[Models] Live fallback check failed: '+(e?.message??e)));
    return;
  }
  manager.enforceHeadroom({busy:false,reason:'heavy GPU load',restore:false}).then(r=>{
    if(r?.changed)console.log('[Models] Automatic fallback: '+(r.model?.label??'model')+' ('+(r.reason??'GPU pressure')+'). The saved selection is unchanged.');
  }).catch(e=>console.log('[Models] Automatic fallback check failed: '+(e?.message??e)));
},15000);headroom.unref?.();
const backend={
  async ready(){const h=await manager.health();return {ready:h.ready,...(h.active.info??{})};},
  // Called by the live engine right before a session: switch down before audio starts, never mid-call.
  async ensureHeadroom(reason){
    if(unloadController?.status().running)throw new UserError('Models are unloading. Try again when it finishes.');
    // An idle unload may have freed the model; a new call loads it again first.
    if(!manager.client&&!manager.switching){const id=manager.preferredId??manager.activeId;if(id)await manager.activate(id,{reason:'reload for a new call'});}
    return manager.enforceHeadroom({immediate:true,reason:reason==='join'?'GPU busy before the call':String(reason||'GPU busy')});
  },
  session(args){return manager.requireClient().session(args);},
  preview(args){return manager.requireClient().preview(args);},
  get inputDrops(){return manager.client?.inputDrops??0;},
};
const intents=[GatewayIntentBits.Guilds,GatewayIntentBits.GuildVoiceStates,GatewayIntentBits.GuildMessages,GatewayIntentBits.GuildExpressions];
if(process.env.KIKU_DISCORD_PRESENCES==='1')intents.push(GatewayIntentBits.GuildPresences);
if(process.env.KIKU_DISCORD_CONTENT==='1')intents.push(GatewayIntentBits.MessageContent);
const client=new Client({intents,...discordGatewayOptions({localOnly,onFailure:()=>{
  console.error('[Discord] Rust gateway stopped. Reconnect the bot from Studio.');
  void shutdown(1);
}}),allowedMentions:{parse:[]},partials:[Partials.Message],
  makeCache:Options.cacheWithLimits({...Options.DefaultMakeCacheSettings,MessageManager:0})});
const operators=new Set(ids.split(',').map(id=>id.trim()).filter(Boolean));let active=false,closing=false,previewConnection=null,directModelOperations=0;
async function directModelOperation(run){
  if(active||directModelOperations)throw new UserError('Wait until the current voice operation finishes.');
  directModelOperations++;
  try{return await run();}finally{directModelOperations--;}
}
const inflight=new Set();
function authorizedChannel(i,allowExisting=false){
  // Bridge-driven joins may target any server the bot is in; Discord interactions stay guild-bound.
  if((i.controlBridge!==true&&i.guildId!==guildId)||!i.guild?.available)return null;
  const channel=i.guild.voiceStates.cache.get(i.user.id)?.channel;
  if(channel?.type!==ChannelType.GuildVoice)return null;
  const p=channel.permissionsFor(i.guild.members.me??client.user.id);
  if(!p?.has([PermissionFlagsBits.ViewChannel,PermissionFlagsBits.Connect,PermissionFlagsBits.Speak]))return null;
  if(getVoiceConnection(i.guildId)&&!allowExisting)return null;
  return channel;
}
async function play(i,wav){
  const ch=authorizedChannel(i);if(!ch)throw new UserError('Join an authorized, available voice channel and try again.');
  const connection=joinVoiceChannel({channelId:ch.id,guildId:i.guildId,adapterCreator:i.guild.voiceAdapterCreator,selfDeaf:true,selfMute:false});
  const player=createAudioPlayer();let timer;
  let completed=false;
  const abort=()=>{if(!completed){player.stop(true);try{connection.destroy();}catch{}}};
  const preview={guildId:i.guildId,channelId:ch.id,abort,aborted:false};previewConnection=preview;
  const moved=(old,next)=>{if(next.guild.id===i.guildId&&next.id===i.user.id&&next.channelId!==ch.id)abort();};
  const disconnected=()=>abort();
  client.on(Events.VoiceStateUpdate,moved);connection.on(VoiceConnectionStatus.Disconnected,disconnected);
  try{
    await entersState(connection,VoiceConnectionStatus.Ready,20000);
    if(i.guild.voiceStates.cache.get(i.user.id)?.channelId!==ch.id)throw new UserError('You left the selected voice channel.');
    if(!connection.subscribe(player))throw new UserError('Could not subscribe to the voice player.');
    await new Promise((ok,bad)=>{
      let playing=false;
      player.once('error',()=>bad(new UserError('Voice audio playback failed. Check FFmpeg and the Discord voice connection.')));
      player.once(AudioPlayerStatus.Playing,()=>playing=true);
      player.once(AudioPlayerStatus.Idle,()=>{if(!playing||i.guild.voiceStates.cache.get(i.user.id)?.channelId!==ch.id||connection.state.status!==VoiceConnectionStatus.Ready)bad(new UserError('Playback was interrupted.'));else ok();});
      timer=setTimeout(()=>bad(new UserError('Voice playback timed out.')),45000);
      try{player.play(createAudioResource(Readable.from([wav]),{inputType:StreamType.Arbitrary}));}catch{bad(new UserError('Could not prepare voice playback.'));}
    });completed=true;
  }finally{if(previewConnection===preview)previewConnection=null;clearTimeout(timer);client.off(Events.VoiceStateUpdate,moved);connection.off(VoiceConnectionStatus.Disconnected,disconnected);player.stop(true);try{connection.destroy();}catch{}}
}
let live;
const localSettings=()=>({targetUserId:power.targetUserId,guildId:localOnly?process.env.KIKU_LOCAL_BRAIN_GUILD:guildId});
const scopeFor=userId=>{
  const session=live?.lease.current;
  if(session?.local && userId!==session.owner)return '';
  return `${session?.brainGuildId??session?.guildId??guildId}:${userId}`;
};
const runtime={
  liveVoice:true,
  languageMode:()=>power.languageMode,
  voiceMode:()=>cascadeOn()?'cascade':'speech-to-speech',
  async joinCall(i,notify){return live.join(i,notify);},
  async leaveCall(i){return live.leave(i);},
  resetParticipation:(guildId,userId)=>live?.resetParticipation(guildId,userId),
  changed: info => voiceMemory.changed(info),
  async status({guildId,userId}={}){
    const h=await manager.health();
    const label=h.active.label??'None';
    return {audioModel:h.ready?label+' ('+(h.active.info?.device??'GPU')+')':label+' (not loaded)',pipeline:power.duplex?'semi-full-duplex':'cascade',llm:power.duplex?'Single full-duplex speech-to-speech model':sovOmni?'SOV-Omni · external vLLM + local TTS':'3-layer cascade (ASR -> brain -> TTS)',...(h.gpu?{gpu:`${h.gpu.used} / ${h.gpu.total} MiB VRAM used (${Math.round(h.gpu.used/h.gpu.total*100)}%)`,vram:`${h.gpu.free} MiB free · ${h.gpu.util}% GPU load`}:{gpu:'Not reported',vram:'Not reported'}),loading:h.switching?'Switching model':h.ready?'Loaded':(h.active.lastError??'Not loaded'),...(active?{voiceChannel:'Preview operation',conversation:'Voice preview'}:live.status(guildId,userId))};
  },
  async canPlayInVoice(i){return !active&&!live.busy&&!unloadController?.status().running&&!!authorizedChannel(i);},
  async preview(args){if(active||closing||live.busy||unloadController?.status().running)throw new UserError('Kiku is busy. End the live call or wait for model unloading before previewing.');active=true;try{const result=await backend.preview(args);if(args.playInChannel){await play(args.interaction,result.wav);result.played=true;}return result;}finally{active=false;}},
  models:{
    list:async()=>(await manager.list()).filter(m=>m.support.status!=='download-only'),
    current:async()=>{const h=await manager.health();return {...h.active,gpu:h.gpu,switching:h.switching};},
    install:(id,onProgress)=>directModelOperation(()=>manager.install(id,{onProgress})),
    // Switching during a call swaps the backend under the live session; the call itself stays up.
    activate:(id,opts)=>directModelOperation(async()=>{if(modelJobs?.status().running)throw new UserError('A model operation is running.');if(unloadController?.status().running)throw new UserError('Models are unloading. Try again when it finishes.');if(live?.busy)return live.swapModel(id,opts);await textModels.unload('dialog');ttsVoices.stopWorker();return manager.activate(id,opts);}),
    setAutoDegrade:(on)=>manager.setAutoDegrade(on),
    remove:(id)=>directModelOperation(()=>manager.remove(id)),
    benchmark:(id,args)=>directModelOperation(()=>manager.benchmark(id,args)),
  },
};
const studio=new Studio({dataDir,runtime,audioOptions:{python,ffmpeg,ffprobe},isOperator:i=>operators.has(i.user.id),liveStats:true,log:entry=>console.warn('[Studio]',typeof entry==='string'?entry:JSON.stringify(entry))});
studio.haru=backend;
const moderation=new VoiceModeration({dataDir,client,operators,store:studio.store});
// Architecture switch: cascade is the default (duplex=false); Haru S2S stays
// available with duplex=true. ASR is required by the cascade and stays an
// opt-in side channel in duplex mode. Native Nemotron may use CUDA.
// Cascade never waits on the brain in the audio path.
const cascadeOn=()=>{const session=live?.lease?.current;return session?.pipeline?session.pipeline==='cascade':localOnly||!power.duplex;};
const continuationEndpoint = process.env.KIKU_VOICE_ENDPOINT === 'continuation';
const openCode=new OpenCodeRouter();
const conversationApi=new ConversationApi({dataDir,openCode,routerKey:process.env.KIKU_9ROUTER_API_KEY,
  openRouterKey:apiKeys.KIKU_OPENROUTER_API_KEY,locked:!!(sovOmni||process.env.HARU_DIALOG_URL)});
const latency=new ModelLatency(conversationApi,{blocked:()=>closing || live.busy || active ||
  !!previewConnection || controlJoin.pending || manager.switching || changes.busy || directModelOperations>0 ||
  modelJobs.status().running || testStudio.status().running || cascade.active});
delete process.env.KIKU_9ROUTER_API_KEY;
const externalDialog=()=>!!(conversationApi.active || conversationApi.locked);
const cohereEndpoint = !sovOmni && process.env.KIKU_VOICE_ENDPOINT === 'cohere';
const cohereDraftRequested = () => cohereEndpoint && process.env.KIKU_VOICE_DIALOG_DRAFT === '1' &&
  !externalDialog() && localBrain && power.languageMode==='de';
const cohereDialogDraft = () => cohereDraftRequested() && textModels.running.get('dialog')?.id==='dialog-qwen35-4b-q6';
// Only Kiku-owned local dialogue workers may process unconfirmed speech.
const nerveDraft = () => asrHub.backend === 'nemotron-stream' && !sovOmni &&
  !externalDialog() && localBrain && !!textModels.running.get('dialog')?.id &&
  process.env.KIKU_NERVE_DRAFT !== '0';
const soloCascade = userId => {
  const session = live?.lease?.current;
  if (session?.pipeline !== 'cascade' || session.group || session.owner !== userId) return false;
  if (session.local) return true;
  const channel=client.guilds.cache.get(session.guildId)?.channels.cache.get(session.channelId);
  return soloChannel(channel, userId, client.user?.id);
};
let missingContinuationVadLogged = false;
const continuationVadFor = continuationEndpoint ? userId => {
  if (!soloCascade(userId)) return null;
  const vad = localVadConfig({root:process.cwd(),python,exe:speechExe});
  if (!vad && !missingContinuationVadLogged) {
    missingContinuationVadLogged = true;
    console.warn('[ASR] Continuation requires Python and the cached Silero model; using the standard endpoint.');
  }
  return vad;
} : null;
let lastCohereAvailability;
const cohereLanguage = () => power.languageMode==='auto' ? 'de' : power.languageMode;
const cohereFor = cohereEndpoint ? userId => {
  if (!soloCascade(userId)) return null;
  const session = live.lease.current;
  const config = localCohereConfig({root:process.cwd(),exe:speechExe,language:cohereLanguage()});
  if (lastCohereAvailability !== !!config) {
    lastCohereAvailability = !!config;
    console.log(config ? '[ASR] Using the local Cohere Nano profile.' :
      '[ASR] Cohere Nano needs German mode, its installed runtime and cached Silero. Using Parakeet.');
  }
  const draft = cohereDraftRequested() && textModels.selected.dialog==='dialog-qwen35-4b-q6';
  return config && {...config,draft,isCurrent:()=>live.lease.current===session && cohereLanguage()==='de' && soloCascade(userId)};
} : null;
const brainClient=new BrainClient({baseUrl:process.env.HARU_BRAIN_URL||'http://127.0.0.1:8766',token:process.env.HARU_BRAIN_TOKEN||'',timeoutMs:Number(process.env.HARU_BRAIN_TIMEOUT_MS)||2000,log:console.log});
const localBrain = URL.canParse(brainClient.url) &&
  ['localhost','127.0.0.1','[::1]'].includes(new URL(brainClient.url).hostname);
// Serialize lifecycle updates so a slow start request cannot arrive after the
// corresponding call-end request. Neither request blocks Discord audio.
let brainVoiceQueue=Promise.resolve();
const notifyBrain=state=>{brainVoiceQueue=brainVoiceQueue.catch(()=>{}).then(()=>brainClient.voiceState(state)).catch(()=>{console.log('[Brain] Voice state update unavailable.');});};
const piperExe=process.env.HARU_PIPER_EXE||resolve(process.cwd(),'.venv',process.platform==='win32'?'Scripts':'bin',process.platform==='win32'?'piper.exe':'piper');
const ttsVoices=new TtsVoices({apiKeys,root:process.cwd(),dataDir,piperExe,ffmpeg,ffprobe,piperPython:resolve(process.cwd(),'.venv',process.platform==='win32'?'Scripts':'bin',process.platform==='win32'?'python.exe':'python'),python:resolve(process.cwd(),'.venv-tts',process.platform==='win32'?'Scripts':'bin',process.platform==='win32'?'python.exe':'python'),qwenPython:resolve(process.cwd(),'.venv-qwen-tts',process.platform==='win32'?'Scripts':'bin',process.platform==='win32'?'python.exe':'python'),chatterPython:resolve(process.cwd(),'.venv-chatterbox',process.platform==='win32'?'Scripts':'bin',process.platform==='win32'?'python.exe':'python')});
apiKeys = undefined; // Only the active provider store retains the credentials.
const embeddingPython=resolve(process.cwd(),'.venv-embedding',process.platform==='win32'?'Scripts':'bin',process.platform==='win32'?'python.exe':'python');
const embedding=new EmbeddingSearch({root:process.cwd(),dataDir,python:existsSync(embeddingPython)
  ? embeddingPython
  : resolve(process.cwd(),'.venv-qwen-tts',process.platform==='win32'?'Scripts':'bin',process.platform==='win32'?'python.exe':'python')});
const voiceMemory=callMemory({current:()=>live,store:studio.store,client:brainClient,
  liveProcessing:localBrain,ready:()=>routing.view().brain ? routing.ready() : textModels.healthy(8082)});
const captions=brainLive({current:()=>live,client:brainClient,scopeFor,defaultScope:()=>defaultBrainScope(),
  grantFor:voiceMemory.grantFor,audience:()=>cascade.audienceList(),assistantName:()=>cascade.assistantName(),
  replyModel:()=>{
    if(sovOmni)return 'API · SOV-Omni';
    if(conversationApi.locked)return 'Configured endpoint';
    if(conversationApi.active)return 'API · '+personaTarget(textModels,{conversationApi}).label;
    if(labBackbone.active('dialog'))return 'Local · Kiku Lab';
    const id=textModels.running.get('dialog')?.id;
    const label=textModels.spec(id)?.label;
    return label?'Local · '+label:'Local model';
  }});
const cascadeBrain={
  retrieve:createBrainRetrieval(brainClient,embedding),
  async ingest(args){
    const call=live?.lease.current;
    const result=await voiceMemory.ingest(args);
    captions.ingested(args,result,call);
    return result;
  },
};
const avatar=new AvatarDrive();
const cascade=new Cascade({
  avatar,
  brain:cascadeBrain,onSpoken:captions.spoke,
  callGame:id=>integrations.social.callGame(id),
  onCallQuestion:event=>integrations.autonomy.onCallQuestion(event),
  assistantName:()=>runtime.serverName?.(live?.lease?.current?.guildId) || studio.store.identity().name,
  tts:ttsVoices,
  dialog:sovOmni??{apiRoute:()=>conversationApi.route(),url:process.env.HARU_DIALOG_URL||'http://127.0.0.1:8081/v1/chat/completions',model:process.env.HARU_DIALOG_MODEL||'local',apiKey:process.env.HARU_DIALOG_KEY||'',timeoutMs:30000,draftProgress:!process.env.HARU_DIALOG_URL},
  reuseDialogContext:()=>!externalDialog() &&
    ['dialog-qwen35-4b-q4','dialog-qwen35-4b-q6'].includes(textModels.running.get('dialog')?.id),
  enabled:cascadeOn,
  localDialogId:()=>!externalDialog() ? textModels.running.get('dialog')?.id : null,
  draftDialog:()=>nerveDraft() || cohereDialogDraft(),
  draftVoice:()=>ttsVoices.state.model!=='kiku-lab' && !ttsVoices.usesApi && !ttsVoices.localFish(ttsVoices.state.model) && nerveDraft(),
  draftIdentity:()=>JSON.stringify([asrHub.backend, asrHub.model, power.languageMode,
    runtime.serverName?.(live?.lease?.current?.guildId),
    textModels.running.get('dialog')?.id, ttsVoices.draftVoiceKey()]),
  savedClock:()=>(process.env.KIKU_VOICE_SAVED_CLOCK==='1'||process.env.KIKU_VOICE_DIRECT_MEMORY==='1') && cohereDialogDraft(),
  savedFacts:()=>process.env.KIKU_VOICE_DIRECT_MEMORY==='1' && cohereDialogDraft(),
  mergeContinuations:segment=>!sovOmni && segment.continuationProfile,
  splitOpeningClause:()=>process.env.KIKU_VOICE_SENTENCE==='clause' && ttsVoices.state.model==='thorsten' && ttsVoices.piperWorkerAvailable() && !externalDialog(),
  language:()=>sovOmni?'en':power.languageMode,
  scopeFor,
  audience:()=>{
    // Include every human listener, even if their microphone is not selected.
    const s=live?.lease?.current;if(!s)return [];
    if(s.local)return [{id:s.owner,name:s.mics.get(s.owner)?.name||'You'}];
    const guild=client.guilds.cache.get(s.guildId);
    if(!client.isReady() || !guild?.available || guild.shard?.status!==Status.Ready ||
        guild.voiceStates.cache.get(client.user.id)?.channelId!==s.channelId)return [];
    // Resolve every voice state or fail closed. Partial rosters could cause
    // both wrong answers and accidental solo memory retrieval.
    const people=[];
    for(const [id,state] of guild.voiceStates.cache){
      if(state.channelId!==s.channelId || id===client.user.id)continue;
      const m=state.member;
      if(!m?.user || !/^\d{17,20}$/.test(id))return [];
      if(!m.user.bot)people.push({id,name:m.displayName||'',aliases:[m.user.username,m.user.globalName]});
    }
    return people.length<=50 ? people : [];
  },
  personality:async({scope,userId,language,utterance,group})=>{
    const p=studio.store.voicePrefs(scope);
    let character=null;try{if(p.character)character=studio.store.get(scope,'character',p.character);}catch{}
    const server=live?.lease?.current?.guildId;
    const local=server===LOCAL_SERVER;
    const serious=!local && !!server && scope===`${server}:${userId}` && moderation.seriousTone(server,utterance,live.lease.current.channelId);
    const name=scope===`${server}:${userId}` && runtime.serverName?.(server);
    if(name) character={...character,name};
    const persona=characterOptions(character??{},language==='auto'?(character?.language||'en'):language,
      {...p,group,serious,banter:p.banter !== false && (local || integrations.autonomy.allowBanter(server,userId,utterance)),
        includeLanguageDirective:false},false,studio.store.identity().name).persona;
    if(local)return persona;
    const extra=integrations.persona({guildId:server,userId,group,serious,utterance});
    return extra ? persona.slice(0,1199-extra.length)+' '+extra : persona;
  },
  play:(pcm,meta)=>live?.playCascade?.(pcm,meta),
  finishPlayback:()=>live?.finishCascadeOutput(),
  onBargeIn:()=>live?.clearCascadeOutput?.(),
  pausePlayback:opts=>live?.pauseCascadeOutput?.(opts),
  log:console.log,
});
// The dialog adapter retained its own copy. Workers do not need API credentials.
delete process.env.HARU_DIALOG_KEY;
delete process.env.KIKU_SOV_OMNI_KEY;
const asrHub=new AsrHub({exe:speechExe,language:()=>power.languageMode,continuationVadFor,cohereFor,captureTurnAudio:()=>!!sovOmni&&live?.lease?.current?.pipeline==='cascade',model:process.env.HARU_ASR_MODEL||'parakeet-tdt-0.6b-v3:q8_0',device:process.env.HARU_ASR_DEVICE||'cpu',store:studio.store,
  scopeFor,enabled:()=>cascadeOn()||!!power.asrSidecar,onFinal:seg=>{captions.input(seg);return live.onTranscript(seg);},
  onCaption:seg=>captions.input(seg,!seg.emptyFinal),
  onCandidate:candidate=>{
    captions.input(candidate,true);
    return cascade.onCandidate(live?.lease.current?.local?candidate:integrations.candidate(candidate));
  },
  onSpeechStart:(userId,itemKey)=>{
    captions.input({userId,itemKey,streamId:asrHub.speakers.get(userId)?.streamId},true);
  },
  onDiscarded:event=>cascade.onDiscarded(event),
  onInterruption:(userId,_key,event)=>{
    if(!live?.lease.current?.local){integrations.autonomy.interrupt();integrations.tools.interrupt();integrationDialog.interrupt();}
    cascade.onSpeechStart(userId,event);
  },log:console.log});
const duplexBrainContext=async({guildId:g,ownerId,participants})=>{
  const users=participants.map(p=>String(p.id));
  if(users.length!==1||users[0]!==String(ownerId))return '';
  try {
    const snapshot=await brainClient.snapshot({scope:`${g}:${ownerId}`,users});
    const lines=(snapshot?.nodes??[]).filter(n=>n.kind==='memory'&&n.status==='active'&&n.subject===String(ownerId)).map(n=>String(n.label??'').trim()).filter(Boolean).slice(0,6);
    return lines.join('\n').slice(0,900);
  } catch { return ''; }
};
const ensureCascadeModels=async({name,signal})=>{
  if((ttsVoices.usesApi || ttsVoices.localFish(ttsVoices.state.model)) && ttsVoices.configurationIssue()) throw new UserError(ttsVoices.configurationIssue());
  const session=live?.lease?.current;
  const scope=session?scopeFor(session.owner):'';
  if(sovOmni){
    if(power.languageMode!=='en')throw new UserError('Set the voice language to English for SOV-Omni.');
    if(!speechExe || !existsSync(speechExe) || asrHub.backend!=='speech.cpp'){
      throw new UserError('Select a speech.cpp ASR model to delimit SOV-Omni audio turns.');
    }
    const selected=ttsVoices.view();
    if(!selected.models.some(voice=>voice.id===selected.model&&voice.available&&voice.languages.includes('en'))){
      throw new UserError('Select an available English TTS voice for SOV-Omni.');
    }
    const models=await fetch(sovOmni.modelsUrl,{
      signal:AbortSignal.any([signal,AbortSignal.timeout(5000)]),redirect:'error',
      headers:sovOmni.apiKey?{authorization:'Bearer '+sovOmni.apiKey}:{},
    }).then(response=>response.ok?response.json():null).catch(()=>null);
    if(!Array.isArray(models?.data)||!models.data.some(item=>item?.id===sovOmni.model)){
      throw new UserError('Start vLLM with the documented SOV-Omni model name and check KIKU_SOV_OMNI_URL.');
    }
    if(manager.client)await manager.unload();
    await textModels.unload('dialog');
  }
  if(embedding.enabled){
    const isCurrent=()=>{
      if(!session||signal.aborted||session.closed||session.group||live?.lease?.current!==session)return false;
      const listeners=cascade.audienceList();
      return listeners.length===1 && listeners[0].id===session.owner && callMemoryOn(studio.store.prefs(scope));
    };
    void embedding.warm().then(async()=>{
      if(embedding.runtime==='onnx'&&isCurrent()){
        await prepareBrainRetrieval(brainClient,embedding,{scope,users:[session.owner],isCurrent,signal});
      }
    }).catch(()=>{});
  }
  const voiceWarm=ttsVoices.warmPiper(signal).catch(error=>{
    if(!signal.aborted)console.warn('[Voice] Prewarm unavailable: '+error.message);
  });
  if (labBackbone.supported().length && manager.client) await manager.unload();
  await labBackbone.sync(signal);
  if(!externalDialog() && !labBackbone.active('dialog')){
    const id=textModels.selected.dialog;
    if(id&&textModels.running.get('dialog')?.id!==id){if(manager.client)await manager.unload();await textModels.load(id);}
    else if(!id&&!await textModels.healthy(8081))throw new UserError('Load a dialogue model on the Models page before joining the cascade.');
    if(session&&!session.group&&!signal.aborted){
      await cascade.prepareDialogContext({scope,userId:session.owner,name,signal}).catch(()=>{
        if(!signal.aborted)console.warn('[Cascade] Dialog context prewarm unavailable.');
      });
    }
  }
  await voiceWarm;
  if (asrHub.backend==='parakeet-torch' && asrHub.speakers.has(session?.owner)) {
    const speaker=asrHub.speakers.get(session.owner);
    const deadline=Date.now()+90000;
    while (!speaker.parakeet?.ready && !speaker.dead && Date.now()<deadline) {
      await delay(100,undefined,{signal});
    }
    if (!speaker.parakeet?.ready || speaker.dead) {
      throw new UserError('Parakeet could not start. Check its runtime and available memory in Models.');
    }
  }
  if (!signal.aborted && [VOXCPM2.voiceId,'kiku-lab'].includes(ttsVoices.state.model)) {
    // A native recognizer can still be loading into the same CUDA device.
    // Wait for this call's worker before the voice checks the remaining VRAM.
    const speaker = asrHub.speakers.get(session?.owner);
    if (speaker?.nemotron) {
      const deadline = Date.now() + 90000;
      while (!speaker.nemotron.ready && !speaker.dead && Date.now() < deadline &&
             asrHub.speakers.get(session.owner) === speaker) {
        await delay(100, undefined, {signal});
      }
      if (!speaker.nemotron.ready || speaker.dead) {
        throw new UserError('Nemotron could not start. Check its runtime or select Parakeet in Models.');
      }
    }
    if (ttsVoices.state.model === 'kiku-lab') {
      const ready=await ttsVoices.warmLab(signal).catch(error=>{
        if(signal.aborted)return false;
        const memory=/needs \d+ MiB free VRAM and \d+ MiB free RAM/i.exec(error.message);
        throw new UserError(memory ? 'Kiku Lab '+memory[0]+'. Free memory or choose a smaller preset.' :
          'Kiku Lab could not start. Check free RAM, VRAM and the selected reference in Voices.');
      });
      if (!ready && !signal.aborted) {
        throw new UserError('Check the Kiku Lab voice or choose another voice in Live voices.');
      }
    } else if (!await ttsVoices.warmVoxCPM2(signal) && !signal.aborted) {
      throw new UserError('Check the VoxCPM2 installation and selected voice in Voices before joining.');
    }
  }
  if(!signal.aborted)ensureSharedBrain();
};
const ensureSharedBrain=()=>{
  if (routing.view().brain || labBackbone.active('brain')) return;
  const brain=textModels.selected.brain;
  if(brain&&textModels.running.get('brain')?.id!==brain)void textModels.load(brain).catch(e=>console.warn('[Brain] CPU model unavailable: '+e.message));
};
const onProfilesChanged=g=>brainEvents.refreshProfiles(g);
const channelDebug=new ChannelDebug(dataDir,{
  guild:localOnly?'':guildId,operator:!localOnly && operators.size===1?[...operators][0]:'',
  models:()=>({asr:asrHub.model,dialog:textModels.running.get('dialog')?.id??'external',
    voice:ttsVoices.state.model,engine:ttsVoices.state.apiVoices?.[ttsVoices.state.model]?.model})
});
setInterval(()=>{try{channelDebug.prune();}catch{channelDebug.error='Check the debug directory permissions.';}},3600000).unref();
live=new LiveCalls({channelDebug,client,studio,voice,OpusScript:Opus,python,brainContext:duplexBrainContext,ensureCascadeModels,ensureSharedBrain,notifyBrain,isOperator:i=>operators.has(i.user.id),previewBusy:()=>active||!!modelJobs?.status().running,unloadBusy:()=>!!unloadController?.status().running,channelFor:i=>authorizedChannel(i,true),activateModel:(id,opts)=>manager.activate(id,opts),asr:asrHub,cascade,moderation,onProfilesChanged,listenEveryone:()=>power.listenAll,canListen:userId=>localOnly||live?.lease?.current?.local ? userId===microphoneIdentity().owner : power.listenAll||power.listenUserIds.includes(String(userId)),onConsent:voiceMemory.onConsent});
function trackIntegration(work) {
  const running=Promise.resolve(work).catch(()=>console.warn('[Discord] Integration request failed.'));
  inflight.add(running);
  running.finally(()=>inflight.delete(running));
}
const integrationDialog=new IntegrationDialog({live,cascade,tts:ttsVoices,client,touch});
const integrations=new DiscordIntegrations({
  client,store:studio.store,operators,dataDir,session:()=>live.lease.current?.local?null:live.lease.current,moderation,
  hostedDialog:()=>routing.view().dedicated.tools?.external??externalDialog(),
  plan:request=>integrationDialog.ask(request,routing.saved.toolsModel?()=>routing.endpoint('tools'):undefined),
  toolsEnabled:()=>routing.toolsEnabled(),
  toolsReady:()=>!closing && !cascade.active && !integrationDialog.busy && !integrationDialog.playing &&
    !live.lease.current?.output?.buffer?.length && !unloadController?.status().running,
  joinCall:{guildId,join:(interaction,notify)=>live.join(interaction,notify)},
  ask:request=>integrationDialog.ask(request),speak:request=>integrationDialog.speak(request),
  serious:(...args)=>moderation.seriousMatch(...args),track:trackIntegration,
});
live.integrations=integrations;
runtime.serverName=id=>id===LOCAL_SERVER?'':integrations.profiles.name(id);
moderation.safety=integrations.safety;
moderation.recovery=integrations.recovery;
const textModels=new TextModels({root:process.cwd(),manager,log:console.log,backend:power.dialogBackend,
  dialogOptions:{gpuLayers:power.dialogGpuLayers,multiTokenPrediction:process.env.KIKU_DIALOG_MTP==='1'&&!process.env.HARU_DIALOG_URL}});
const labBackbone=new LabBackbone(ttsVoices,textModels,{externalBrain:!localBrain,externalDialog:externalDialog()});
const routing=new TaskRouting({dataDir,textModels,conversationApi,cascade,labBackbone,store:studio.store,
  brainManaged:localBrain && !!extractKey,externalBrain:!localBrain,audioDialog:!!sovOmni});
labBackbone.dedicatedBrain=()=>!!routing.saved.brainModel;
labBackbone.separateBrain=()=>routing.brainManaged && routing.saved.brainExplicit && !routing.saved.brain;
const asrModels=new AsrModels({root:process.cwd(),manager,hub:asrHub,exe:speechExe});
let testStudio, residentModels;
const existingTts=localVoiceModels(ttsVoices.view());
const changes=new LiveModelChanges({live,cascade,asr:asrHub,asrModels,tts:ttsVoices,textModels,labBackbone,
  externalDialog:externalDialog(),sovOmni:!!sovOmni,
  interrupt:()=>{integrations.autonomy.interrupt();integrations.tools.interrupt();integrationDialog.interrupt();}});
unloadController=createModelUnloader({root:process.cwd(),manager,live,cascade,changes,tts:ttsVoices,asr:asrHub,textModels,embedding,
  previewActive:()=>active,blocked:()=>active||closing||changes.busy||directModelOperations>0||!!testStudio?.status().running||!!residentModels?.status().running});
const modelJobs=new ModelJobs({manager,extraModels:[VOXCPM2,...LOCAL_FISH,...QWEN_TTS_MODELS,...PIPER_VOICES,...KOKORO_MODELS,CHATTERBOX_TURBO,...TEXT_MODELS,...ASR_MODELS,...existingTts,E5_MODEL],isBusy:action=>active||closing||changes.busy||(action!=='load'&&live.busy)||!!unloadController?.status().running,blockAll:()=>!!testStudio?.status().running||!!residentModels?.status().running||directModelOperations>0,
  installExtra:async(model,onProgress)=>{
    const fish=ttsVoices.localFish(model.voiceId);
    if (fish?.external) {
      if (!fish.installed()) throw new UserError(fish.issue());
      return {installed:true};
    }
    if (fish) await manager.checkDownloadSpace(model);
    await manager.downloadFiles(model,{onProgress});
    return {installed:true};
  },
  disableExtra:async(model)=>{if(model.role!=='embedding')throw new Error('Only embeddings can be disabled here.');return embedding.disable();},
  loadExtra:async(model)=>{
    const call=changes.session;
    if(model.role==='embedding')return embedding.load(model.id);
    if(model.role==='asr')return call?changes.selectAsr(call,model):asrModels.load(model.id);
    if(model.role==='brain' && routing.view().brain)throw new UserError('Choose Local builder under Models → Brain builder first.');
    if(labBackbone.active(model.role)) throw new UserError('Switch to a different voice to release its shared role first.');
    if(model.role==='dialog'){
      if(conversationApi.active)throw new UserError('Choose Use local replies under Models → Conversation first.');
      if(call)return changes.selectDialog(call,model.id);
      if(manager.client)await manager.unload();
    }
    return textModels.load(model.id);
  },
  benchmark:async(id)=>{
    if(active||live.busy||unloadController?.status().running)throw new UserError('End the call or preview before benchmarking.');
    active=true;
    try {
      if(id===E5_MODEL.id)return await embedding.benchmark(manager);
      if(ASR_MODELS.some(m=>m.id===id))return await asrModels.benchmark(id);
      if(TEXT_MODELS.some(m=>m.id===id))return await textModels.benchmark(id);
      const ttsModel=[VOXCPM2,...LOCAL_FISH,...QWEN_TTS_MODELS].find(m=>m.id===id)??PIPER_VOICES.find(m=>m.id===id)??KOKORO_MODELS.find(m=>m.id===id)??(CHATTERBOX_TURBO.id===id?CHATTERBOX_TURBO:null)??existingTts.find(m=>m.id===id);
      if(ttsModel){
        const voiceId=ttsModel.voiceId??ttsModel.id.slice(4);
        if(ttsVoices.state.model!==voiceId||!ttsVoices.available(voiceId))throw new UserError('Select the installed voice in Voices and complete its setup first.');
        const start=Date.now();let first=null,bytes=0;
        for await(const pcm of ttsVoices.synthesize('Hello there. It is nice to hear your voice today.')){if(first===null)first=Date.now()-start;bytes+=pcm.length;}
        const audioSec=bytes/(2*ttsVoices.sampleRate),wallSec=(Date.now()-start)/1000;
        if(!audioSec)throw new UserError('The voice model produced no audio.');
        const result={rtf:wallSec/audioSec,firstAudioMs:first,wallSec,audioSec,device:ttsVoices.workerDevice??null,measuredAt:new Date().toISOString()};
        const all=await manager.benchmarks();all[id]=result;
        writeFileSync(manager.benchFile,JSON.stringify(all,null,2));
        return result;
      }
      const owner=[...operators][0]??client.user?.id;
      if(!owner)throw new UserError('No operator profile is available.');
      const scope=`${guildId}:${owner}`,prefs=studio.store.prefs(scope);
      if(!prefs.voice)throw new UserError('Choose an authorized reference voice in the Discord voice studio first.');
      const voice=studio.store.get(scope,'voice',prefs.voice);
      if(!voice.reference||!voice.consent?.confirmed)throw new UserError('The reference voice needs recorded consent.');
      const card=prefs.character?studio.store.get(scope,'character',prefs.character):null;
      return await manager.benchmark(id,{bytes:await studio.audio.bytes(voice.reference),card,personality:prefs,voice});
    } finally {active=false;}
  },
});
const globalCallStatus=()=>controlCallStatus(live,previewConnection);
testStudio=new TestStudio({
  isBusy:()=>active||live.busy||closing||manager.switching||directModelOperations>0||modelJobs.status().running||!!unloadController?.status().running,
  reserve:()=>{active=true;},release:()=>{active=false;},
  withAudio:(wavPath,run)=>asrModels.withTestAudio(wavPath,run),
  prepare:async({asrId,dialogId,ttsId})=>{
    const asr=ASR_MODELS.find(m=>m.id===asrId),dialog=TEXT_MODELS.find(m=>m.id===dialogId&&m.role==='dialog');
    const asrExe=asr?.backend==='transcribe.cpp'?asrHub.reduxExe:speechExe;
    if(asr?.backend==='parakeet-torch')asrModels.runtime(asr);
    else if(asr?.backend==='nemotron-stream'){
      if(!asrModels.list().find(m=>m.id===asrId)?.runtimeReady)throw new Error('Install Nemotron with setup/install-nemotron.ps1.');
    } else if(!asrExe || !existsSync(asrExe))throw new Error(asr?.backend==='transcribe.cpp'?'Install the Redux runtime: run setup/install-redux.ps1.':'speech.cpp runtime is unavailable.');
    const voiceId=ttsId.startsWith('tts-')?ttsId.slice(4):'';
    if(!asr||!asrModels.path(asr))throw new Error('Download the selected speech recognition model first.');
    if(conversationApi.active && dialogId!==API_DIALOG)throw new Error('Choose the active API model or switch to local models first.');
    if(dialogId===API_DIALOG && conversationApi.active)conversationApi.route();
    else if(!dialog||!textModels.installed(dialog))throw new Error('Download the selected conversation model first.');
    // This switches the same active conversation model and voice used by calls.
    // Prepare is excluded from the measured response time.
    ttsVoices.selectTestVoice(voiceId);
    if(manager.client)await manager.unload();
    if(dialogId!==API_DIALOG)await textModels.load(dialogId);
  },
  transcribe:(id,options)=>asrModels.transcribeTest(id,options),
  reply:async transcript=>{
    if(conversationApi.active){
      const res=await cascade.requestDialog([{role:'system',content:'Respond briefly and naturally to the speaker. '+languageDirective()},{role:'user',content:transcript}],
        {signal:AbortSignal.timeout(45000),stream:false,maxTokens:400});
      return spokenReply((await res.json())?.choices?.[0]?.message?.content);
    }
    const res=await fetch('http://127.0.0.1:8081/v1/chat/completions',{method:'POST',headers:{'content-type':'application/json'},body:JSON.stringify({model:'local',messages:[{role:'system',content:'Respond briefly and naturally to the speaker. '+languageDirective()},{role:'user',content:transcript}],max_tokens:120,temperature:0.7,stream:false,chat_template_kwargs:{enable_thinking:false}}),signal:AbortSignal.timeout(120000)});
    if(!res.ok)throw new Error(`Conversation model returned HTTP ${res.status}.`);
    return spokenReply((await res.json())?.choices?.[0]?.message?.content);
  },
  synthesize:(text,options)=>ttsVoices.synthesize(text,options),sampleRate:ttsVoices.sampleRate,
});
let controlJoin={pending:false,error:'',message:''};
live.autoHeadroom=()=>manager.enforceHeadroom({busy:false,restore:false,reason:'GPU pressure during the call',switchModel:(id,opts)=>live.swapModel(id,opts)});
const modelRoster=async()=>conversationApi.roster(await studioRoster({manager,power,asrModels,textModels,ttsVoices,embedding,labBackbone}));
residentModels=new ResidentModels({changes,roster:modelRoster,manager,textModels,tts:ttsVoices,asr:asrHub,embedding,live,cascade,
  pipeline:()=>cascadeOn()?'cascade':'semi-full-duplex',
  busy:()=>active||changes.busy||closing||manager.switching||directModelOperations>0||modelJobs.status().running||!!testStudio?.status().running||!!unloadController?.status().running,
  reserve:()=>{active=true;},release:()=>{active=false;},
});
  // Local control bridge for the Rust/Rune interface (control/docs/BRIDGE.md).
// Snapshots, polling and SSE all use the same scoped Rust service cursor.
function microphoneIdentity(){
  const session=live?.lease.current;
  return session?.local?session:localIdentity(localSettings());
}
const defaultBrainScope=()=>{
  if(!localOnly&&!live.lease.current?.local)return `${guildId}:${[...operators][0]??''}`;
  const {brainGuildId,owner}=microphoneIdentity();
  return brainGuildId+':'+owner;
};
function localMemoryStatus(){
  const {brainGuildId,owner}=microphoneIdentity();
  const userId=owner===LOCAL_SPEAKER?'':owner;
  const scope=brainGuildId+':'+owner;
  if(brainGuildId!==LOCAL_SERVER)return {userId,available:false,enabled:false,
    reason:'Manage personal memory with /callstatus in Discord.'};
  if(studio.store.profileRevoked(scope,owner))return {userId,available:false,enabled:false,
    reason:'Memory permission has been revoked for this profile.'};
  return {userId,available:true,enabled:studio.store.prefs(scope).autoMemory===true,
    reason:owner!==localIdentity(localSettings()).owner?
      'The new user ID applies to the next microphone call.':''};
}
const brainEvents=createServiceBrainEventStream({client:brainClient,defaultScope:defaultBrainScope,log:console.log});
function refreshListening(previous){
  if(previous.listenAll===power.listenAll&&previous.listenUserIds.join(',')===power.listenUserIds.join(','))return;
  live.syncProfiles();
  onProfilesChanged(guildId);
}
const modelRecommendations = createRecommendationHandler({
  modelRoster,probe:()=>manager.gpuProbe(),
  snapshot:()=>({
    pipeline:cascadeOn()?'cascade':'semi-full-duplex',
    language:power.languageMode,overrides:power.modelLanguages,reserveMb:manager.vramReserveMb,
    backend:power.dialogBackend,layers:power.dialogGpuLayers,voice:ttsVoices.draftVoiceKey(),
    external:!!(externalDialog()||process.env.HARU_ASR_MODEL),
  }),
  busy:()=>closing||active||live.busy||!!previewConnection||controlJoin.pending||inflight.size>0||
    manager.switching||directModelOperations>0||modelJobs.status().running||testStudio.status().running||
    residentModels.status().running||unloadController.status().running||ttsVoices.workerBusy,
  apply:(ids,roster)=>applyCascadeSelection({ids,roster,asrModels,textModels,ttsVoices}),
  activate:id=>{
    const model=manager.catalog.find(m=>m.id===id);
    if(!model || !isUsable(model) || !manager.installed(model))throw new UserError('Select an installed speech model.');
    ensurePipeline(model,'semi-full-duplex');
    runtime.models.activate(id,{pipeline:'semi-full-duplex'}).catch(error=>console.warn('[Control] Model switch failed: '+error.message));
  },
});
function ensureLocalRequest(method,auth){
  if(method!=='POST'||!auth)throw new UserError('Authenticated POST required.');
}
const discord=studioLifecycle({
  session:studioSession,shutdown,localOnly,
  // The client's aggregate status can remain Ready while a shard reconnects.
  connected:()=>localOnly || (client.isReady()&&client.ws.shards.size>0&&client.ws.shards.every(shard=>shard.status===Status.Ready)),
  busy:()=>closing||active||live.busy||!!previewConnection||controlJoin.pending||inflight.size>0||
    manager.switching||directModelOperations>0||modelJobs.status().running||testStudio.status().running||
    residentModels.status().running||unloadController.status().running||integrations.actions.pending.size>0,
});
const dramaStorage=new DramaStorage(ttsVoices);
const control=startControlBridge({dataDir,extractKey:extractKey.slice(0,32),port:Number(process.env.HARU_CONTROL_PORT)||8765,onRequest:touch,handlers:discord.handlers({
  '/api/waifu/drive':({method,auth})=>{
    if(method!=='POST'||!auth)throw new UserError('Authenticated POST required.');
    const call=live.lease.current;
    return avatar.poll(call&&!call.closed&&!call.setupPending);
  },
  '/api/moderation':request=>moderation.control(request),
  '/api/integrations':request=>integrations.control(request),
  '/api/tts':async({method,body,auth})=>{
    if(!auth)throw new Error('Unauthorized.');
    if(method==='POST' && body?.action==='voice-preview'){
      if(closing || live.busy)throw new UserError('Leave the call before playing a sample.');
      return {ok:true,pcm:await ttsVoices.speechPreview(body.id,body.voice)};
    }
    if(method==='POST' && body?.action==='catalog')
      return {ok:true,catalog:await ttsVoices.speechCatalog(body.id,body.force===true)};
    if(method==='POST' && body?.action==='reload-key'){
      if(typeof body.id!=='string')throw new Error('Unknown speech provider.');
      reloadSpeechKey(ttsVoices,body.id);
      if(body.id==='api-openrouter')reloadSpeechKey(conversationApi,body.id);
      if(ttsVoices.state.model===body.id)cascade.resetFailure('tts');
    }else if(method==='POST'){
      if(closing||changes.busy||directModelOperations||modelJobs.status().running||unloadController.status().running||testStudio.status().running||residentModels.status().running)throw new Error('Wait until the current voice or model operation finishes.');
      const updateVoice=async()=>{
        const hadShared=labBackbone.routes.size>0;
        if(body?.action==='model')ttsVoices.selectModel(String(body.id??''));
        else if(body?.action==='lab')ttsVoices.selectLab(body);
        else if(body?.action==='fish-preference'){
          if(body.option==='split' && (live.lease.current || active || previewConnection || inflight.size))
            throw new Error('Finish the call or preview before changing drives.');
          ttsVoices.setFishPreference(body.model,body.option,body.enabled);
          return;
        }
        else if(body?.action==='api')ttsVoices.selectApi(body.id,{model:body.model,voice:body.voice});
        else if(body?.action==='reference')ttsVoices.selectReference(String(body.id??''),String(body.model||ttsVoices.state.model));
        else if(body?.action==='import')await ttsVoices.importReference(body.path,body.text,body.name,String(body.model||ttsVoices.state.model));
        else if(body?.action==='default-design')ttsVoices.useDefaultDesign(String(body.model??''));
        else if(body?.action==='prompt-save')ttsVoices.savePrompt(String(body.model??''),body.name,body.text);
        else if(body?.action==='prompt-select')ttsVoices.selectPrompt(String(body.model??''),String(body.id??''));
        else throw new Error('Unknown TTS action.');
        cascade.cancelDialogDraft();
        if (['model','api','lab'].includes(body.action) &&
            (hadShared || labBackbone.supported().length)) {
          const inCall=changes.session?.pipeline==='cascade';
          if(inCall || hadShared || textModels.running.size) await labBackbone.sync(undefined,inCall);
        }
        cascade.resetFailure('tts');
      };
      if(body?.action==='drama-storage'){
        if(ttsVoices.state.model!=='drama-3')throw new Error('Select local Drama 3 first.');
        if(body.choice==='scan')void dramaStorage.scan();
        else if(body.choice==='later')dramaStorage.dismiss();
        else if(body.choice==='prepare'){
          if(live.busy||active||previewConnection||controlJoin.pending||inflight.size||manager.switching)
            throw new Error('Finish the call or preview before preparing extra storage.');
          if(!dramaStorage.view()?.offers.some(offer=>offer.letter===body.letter))
            throw new Error('Check SSDs again before creating a cache.');
          void directModelOperation(()=>dramaStorage.approve(body.letter))
            .catch(()=>console.warn('[Drama 3] SSD setup failed. The model drive remains available.'));
        }else throw new Error('Unknown storage action.');
      }else await directModelOperation(()=>['model','api','lab'].includes(body?.action)?changes.selectVoice(changes.session,updateVoice):updateVoice());
    }
    const view=ttsVoices.view();
    view.sharedLabRoles=['dialog','brain'].filter(role=>labBackbone.active(role));
    if(view.model==='kiku-lab')view.labRouting=labBackbone.status();
    if(view.fishSettings){
      if(view.model==='drama-3')view.fishSettings.storage=dramaStorage.view();
      for(const role of ['dialog','brain']){
        const external=role==='dialog' ? externalDialog() : !localBrain;
        const task=role==='brain' && routing.view().brain ? routing.view() : null;
        const running=textModels.running.get(role)?.id;
        const selected=textModels.selected[role];
        const label=textModels.spec(running || selected)?.label;
        view.fishSettings[role+'Status']=task ? (task.dedicated.brain?.label??task.target?.label??'Conversation') : external ? 'Configured endpoint' :
          label ? label+(running?' · Loaded':' · Selected') : 'No Studio model selected';
      }
    }
    return {ok:true,...view};
  },
  // Brain service proxy for the Rune graph workspace. Mutations go through the
  // bridge's bearer-token check (control-token); the service itself stays on 127.0.0.1.
  '/api/brain/live':({auth,method,url})=>{
    if(!auth || method!=='GET'||url.search)throw new Error('Authenticated local call view required.');
    return {ok:true,...captions.read()};
  },
  ...brainBridgeHandlers({client:brainClient,defaultScope:defaultBrainScope,avatarFor:discordAvatars(client),
    profilesFor:scope=>live.callProfiles(scope),onProfilesChanged,log:console.log}),
  // Only private local scopes can grant consent from Studio. Never change a
  // Discord user's server preference, even if a stale UI submits an old ID.
  '/api/brain/local-memory':async({method,body})=>{
    const status=localMemoryStatus();
    if(method==='GET')return {ok:true,localMemory:status};
    if(method!=='POST'||typeof body?.enabled!=='boolean')throw new UserError('Choose whether to remember local speech.');
    if(!status.available)throw new UserError(status.reason);
    if(body.userId!==status.userId)throw new UserError('The microphone owner changed. Refresh Settings.');
    const userId=status.userId||LOCAL_SPEAKER,scope=LOCAL_SERVER+':'+userId;
    studio.store.setPrefs(scope,{autoMemory:body.enabled});
    const localMemory=localMemoryStatus();
    if(live.lease.current?.local){
      try{
        const {applied}=await voiceMemory.changed({domain:'autoMemory',scope,guildId:LOCAL_SERVER,userId});
        if(!applied)localMemory.reason='Saved. Start a new microphone call to apply the change.';
      }catch{localMemory.reason='Saved. Brain is unavailable. Try a new microphone call.';}
    }
    return {ok:true,localMemory};
  },
  '/api/status':async({auth})=>{
    const h=await manager.health();
    const call=globalCallStatus();
    if(!auth)delete call.level;
    const owner=[...operators][0]??client.user?.id,scopeId=localOnly||call.local?defaultBrainScope():`${guildId}:${owner}`;
    let voice=null;try{const p=studio.store.prefs(scopeId);voice=p.voice?studio.store.get(scopeId,'voice',p.voice):null;}catch{}
    return {ok:true,localOnly,brainBuilding:!!routing.busy,uptime:Math.round(process.uptime()),voice:voice?{configured:true,name:voice.name}:{configured:false},model:{id:h.active.id??null,label:h.active.label??null,loaded:h.ready,switching:h.switching,autoDegrade:h.active.autoDegrade,preferred:h.active.preferredLabel??null,degraded:h.active.degraded,lastError:h.active.lastError??null},gpu:h.gpu?{total:h.gpu.total,used:h.gpu.used,free:h.gpu.free,util:h.gpu.util}:null,gpuStats:gpuStats(h.gpu),modelState:modelState({health:h,manager}),join:controlJoin,call};
  },
  '/api/language':async({method,body})=>{
    if(method==='POST'){
      const patch={};
      if(Object.hasOwn(body??{},'mode'))patch.languageMode=body.mode;
      if(Object.hasOwn(body??{},'perModel'))patch.modelLanguages=body.perModel;
      power=mergePowerSettings(power,patch);writePower(power);lastSeen=Date.now();
    }
    return {ok:true,mode:power.languageMode,perModel:power.modelLanguages};
  },
  '/api/channel-debug':async request=>channelDebug.handle(live.lease.current,request),
  '/api/listen':async({method,body})=>{
    if(method==='POST'){
      const patch={};
      if(Object.hasOwn(body??{},'all'))patch.listenAll=body.all;
      if(Object.hasOwn(body??{},'ids'))patch.listenUserIds=body.ids;
      const previous=power;
      power=mergePowerSettings(power,patch);writePower(power);lastSeen=Date.now();
      refreshListening(previous);
    }
    return {ok:true,all:power.listenAll,ids:power.listenUserIds};
  },
  '/api/members':async({url})=>({ok:true,members:await searchMembers(client,url.searchParams.get('q')??'')}),
  '/api/target-user':async({method,body,auth})=>{
    if(method==='POST'){power=mergePowerSettings(power,{targetUserId:body?.userId});writePower(power);lastSeen=Date.now();}
    return {ok:true,userId:power.targetUserId??'',...(auth?{localMemory:localMemoryStatus()}:{})};
  },
  '/api/identity':async({method,body})=>{
    if(method==='POST')return {ok:true,...studio.store.setIdentity({name:body?.name})};
    return {ok:true,...studio.store.identity()};
  },
  '/api/personality':async({method,auth,body})=>{
    if(!auth)throw new UserError('Connect Studio to view this profile.');
    return {ok:true,...studioProfile(studio.store,microphoneIdentity(),method==='POST'?body??{}:undefined)};
  },
  '/api/brain/extract':request=>request.body?.probe===true ?
    {proof:extractKey.slice(32),shared:routing.view().brain} : routing.extract(request),
  '/api/conversation':async({method,body,auth})=>{
    ensureLocalRequest(method,auth);
    if(['latency-start','latency-poll','latency-stop'].includes(body?.action))return latency.handle(body);
    if(body?.action==='fetch'){
      if(body.provider==='local' && ['brain','tools'].includes(body.role)){
        const installed=textModels.list().filter(m=>m.installed);
        return {ok:true,models:installed.map(m=>m.id),labels:Object.fromEntries(installed.map(m=>[m.id,m.label])),
          ...conversationApi.view()};
      }
      return conversationApi.catalog(body.provider);
    }
    if(!['use','local','route','assign','apply'].includes(body?.action))throw new UserError('Unknown model action.');
    if(closing || live.busy || active || previewConnection || controlJoin.pending || manager.switching ||
       changes.busy || directModelOperations || modelJobs.status().running || testStudio.status().running ||
       residentModels.status().running || unloadController.status().running || integrationDialog.busy || cascade.active)
      return {ok:false,error:'Finish the current call or model operation before changing conversation.'};
    if(routing.busy)return {ok:false,brainBuilding:true,error:'Brain is checking saved transcripts in the background. Model change not applied.'};
    return directModelOperation(async()=>{
      const single=body.action==='route'||body.action==='assign';
      const tasks=single?[body.role]:body.action==='apply'?body.tasks:['dialog'];
      const result=single?(body.action==='assign'?routing.assign(body):routing.select(body))
        :await routing.apply({...body,tasks},changes);
      if(!result.ok)return result;
      if(tasks.includes('dialog') || tasks.includes('tools'))integrations.tools.clear();
      for(const role of tasks)if(role!=='dialog')await textModels.unload('task-'+role);
      if(tasks.includes('brain')){
        if(body.action!=='route'||(!body.enabled && labBackbone.active('dialog')))await labBackbone.release('brain');
        if(result.routing.brain)await textModels.unload('brain');
        else ensureSharedBrain();
      }
      return {...result,routing:routing.view()};
    });
  },
  '/api/personality/improve':async({method,body,auth})=>{
    ensureLocalRequest(method,auth);
    if(closing || live.busy || active || previewConnection || controlJoin.pending || manager.switching ||
       changes.busy || directModelOperations || modelJobs.status().running || testStudio.status().running ||
       residentModels.status().running || unloadController.status().running || integrationDialog.busy || cascade.active)
      return {ok:false,code:'busy',error:'Finish the current call or model operation before improving the prompt.'};
    return directModelOperation(()=>improvePersona(textModels,body?.text,{
      conversationApi,labBackbone,cascade,expected:body?.modelKey ?? null,
    }));
  },
  '/api/personality/revert':async({method,auth,body})=>{
    ensureLocalRequest(method,auth);
    return {ok:true,...studioProfile(studio.store,microphoneIdentity(),body??{},true)};
  },
  '/api/servers':async()=>({ok:true,servers:[...client.guilds.cache.values()].map(g=>({
    id:g.id,name:g.name,icon:typeof g.iconURL==='function'?g.iconURL({size:128}):null,members:g.memberCount??g.members?.cache?.size??0,
    voiceChannels:[...g.channels.cache.values()].filter(c=>c.type===ChannelType.GuildVoice).map(c=>({
      id:c.id,name:c.name,
      members:[...c.members.values()].filter(m=>!m.user?.bot).map(m=>({id:m.id,name:m.displayName??m.user?.username??m.id})),
    })),
  }))}),
  '/api/call/local':({method,body,auth})=>{
    ensureLocalRequest(method,auth);
    if(closing || live.busy || active || previewConnection || controlJoin.pending || manager.switching ||
       directModelOperations || modelJobs.status().running || testStudio.status().running ||
       residentModels.status().running || unloadController.status().running)
      throw new UserError('Finish the current call or model operation first.');
    const report=error=>{controlJoin={pending:false,error,message:''};};
    controlJoin={pending:true,error:'',message:'Preparing local conversation…'};
    void startLocal(live,{device:body?.device,output:body?.output,pid:body?.pid,identity:localSettings(),report}).then(session=>{
      if(controlJoin.pending)controlJoin={pending:false,error:'',message:session?'Microphone connected.':''};
    }).catch(error=>report(error instanceof UserError ? error.message : 'Local call failed. Check Models, Voices and microphone access.'));
    return {ok:true,pending:true,call:globalCallStatus()};
  },
  '/api/call/local/end':async({method,body,auth})=>{
    ensureLocalRequest(method,auth);
    const session=live.lease.current;
    if(session?.local && (!body?.pid || session.studioPid===body.pid))await live.stop(session,'Local call ended.');
    return {ok:true,call:globalCallStatus()};
  },
  '/api/call/join':async({method,body})=>{
    if(method!=='POST')throw new Error('Use POST.');
    const userId=String(body?.userId??'').slice(0,20),guildIdIn=String(body?.guildId??'').slice(0,20),channelId=String(body?.channelId??'').slice(0,20);
    let guild,channel,target=userId;
    if(userId){
      for(const g of client.guilds.cache.values()){
        const vs=g.voiceStates.cache.get(userId);
        if(vs?.channelId){guild=g;channel=vs.channel;break;}
      }
      if(!guild)throw new UserError('That user is not in a voice channel right now. Pick a server and channel instead.');
    }else{
      guild=client.guilds.cache.get(guildIdIn);if(!guild)throw new UserError('Unknown server.');
      channel=guild.channels.cache.get(channelId);if(!channel)throw new UserError('Unknown voice channel.');
      target=[...channel.members.values()].find(m=>!m.user?.bot)?.id;
      if(!target)throw new UserError('Nobody is in that voice channel; the bot needs a member to join for.');
    }
    const member=await guild.members.fetch(target).catch(()=>null);
    if(!member || member.user.bot || member.user.system)throw new UserError('Choose a person in this server’s voice channel.');
    const fake={guildId:guild.id,guild,user:{id:target},member,controlBridge:true,isChatInputCommand:()=>false,isButton:()=>false,isModalSubmit:()=>false};
    if(controlJoin.pending)throw new UserError('A call is already starting.');
    controlJoin={pending:true,error:'',message:'Loading models and joining the call…'};
    const notify=async text=>{
      if(member.voice.channelId!==channel.id)throw new UserError('The voice channel changed. Try again.');
      await integrations.announce(guild,channel,text);
    };
    Promise.resolve().then(()=>live.join(fake,notify)).then(message=>{
      controlJoin={pending:false,error:'',message:String(message)};
    }).catch(error=>{
      controlJoin={pending:false,error:String(error?.message??error).slice(0,300),message:''};
      console.warn('[Control] Call join failed: '+controlJoin.error);
    });
    return {ok:true,pending:true,notices:['Loading models and joining the call…'],call:globalCallStatus()};
  },
  '/api/call/leave':async({method})=>{
    if(method!=='POST')throw new Error('Use POST.');
    const s=live.lease.current;
    if(!s && previewConnection && !previewConnection.aborted){previewConnection.aborted=true;previewConnection.abort();return {ok:true,notices:['Left voice preview.'],call:globalCallStatus()};}
    if(!s)return {ok:true,notices:['Not in a call.'],call:globalCallStatus()};
    await live.stop(s,'Call ended from the control app.');
    return {ok:true,notices:['Left the call.'],call:globalCallStatus()};
  },
  '/api/power':async({method,body})=>{
    if(method==='POST'){
      const patch=body??{};
      let next=mergePowerSettings(power,patch);
      const backendChanged=next.dialogBackend!==power.dialogBackend;
      const layersChanged=next.dialogGpuLayers!==power.dialogGpuLayers;
      if(backendChanged||layersChanged){
        const requireIdle=()=>{
          if(live.busy||active||textModels.running.size||directModelOperations||
              modelJobs.status().running||testStudio?.status().running||residentModels?.status().running||
              unloadController?.status().running){
            throw new UserError('Unload the dialog and Brain models and wait for voice or model operations to finish.');
          }
        };
        requireIdle();
        if(backendChanged){
          await textModels.validateBackend(next.dialogBackend);
          requireIdle();
          next=mergePowerSettings(power,patch);
        }
      }
      if(!writePower(next))throw new UserError('Could not save the power settings.');
      const previous=power;
      power=next;
      refreshListening(previous);
      textModels.backend=power.dialogBackend;
      textModels.dialogOptions.gpuLayers=power.dialogGpuLayers;
      manager.applyPowerSettings(power);
      // Keep model-state.json in sync with the same switch the /model page uses.
      if(Object.hasOwn(body??{},'autoDowngrade'))await manager.setAutoDegrade(power.autoDowngrade).catch(()=>{});
      lastSeen=Date.now();
    }
    // The /model page can toggle auto-fallback directly on the manager; reflect it here unless this request sets it.
    if(!Object.hasOwn(body??{},'autoDowngrade'))power.autoDowngrade=manager.autoDegrade;
    return {ok:true,...power,...(localOnly?{duplex:false,cascadeEnabled:true}:{}),callIdleMs:live?.callIdleMs?.()??0,modelLoaded:!!manager.client};
  },
  '/api/settings':async({auth})=>{
    const [server,owner]=defaultBrainScope().split(':');
    let ds={};try{ds=await runtime.settingDescriptors?.({guildId:server,userId:owner||client.user?.id})??{};}catch{}
    const values=studio.store.globals(guildId);
    return {ok:true,values,...(auth?{localMemory:localMemoryStatus()}:{}),settings:Object.entries(ds).map(([key,d])=>({key,type:d.type??'string',scope:d.scope??'bot',reload:!!d.reload,choices:d.choices??null,current:d.current??values[key]??null}))};
  },
  '/api/brain/events/stream':async({url,req,res})=>brainEvents.handle({url,req,res}),
  '/api/brain/graph':async({url})=>({ok:true,...projectGraph(studio.store,{scope:url.searchParams.get('scope')||null})}),
  '/api/models/activate':async({body})=>{
    const id=String(body?.id??'').slice(0,80);
    if(!id)throw new Error('Model id required.');
    const pipeline=body?.pipeline==null?null:String(body.pipeline);
    const m=manager.catalog.find((x)=>x.id===id);
    if(!m)throw new Error('Unknown model.');
    if(!isUsable(m))throw new Error(m.support.reason);
    if(pipeline)ensurePipeline(m,pipeline);
    const language=effectiveLanguage(power,id);
    if(language!=='auto'&&!(m.languages??[]).includes(language))throw new Error(`${m.label} does not support ${language}.`);
    // The load can take a minute, so the request only starts it; the UI polls
    // /api/status (switching, lastError) for the outcome.
    runtime.models.activate(id, pipeline?{pipeline}:{}).catch((e) => console.warn('[Control] Model switch failed: ' + (e?.message ?? e)));
    return {ok:true,started:id,...(pipeline?{pipeline}:{})};
  },
  '/api/models/resident':async({method,auth})=>{
    if(!auth)throw new Error('Unauthorized.');
    if(method!=='GET')throw new Error('Use GET.');
    return {ok:true,...await residentModels.snapshot()};
  },
  '/api/models/resident/resume':async({method,auth})=>{
    if(!auth)throw new Error('Unauthorized.');
    if(method!=='POST')throw new Error('Use POST.');
    return {ok:true,...residentModels.resume()};
  },
  '/api/models/resident/unload':async({method,body,auth})=>{
    if(!auth)throw new Error('Unauthorized.');
    if(method!=='POST')throw new Error('Use POST.');
    return {ok:true,...residentModels.start(body?.id)};
  },
  '/api/models/jobs':async({method,body})=>{
    if(method==='POST')return {ok:true,...modelJobs.start(String(body?.action??''),String(body?.id??''))};
    return {ok:true,...modelJobs.status()};
  },
  '/api/live-timing':async({auth})=>{
    if(!auth)throw new Error('Unauthorized.');
    const session=live.lease.current;
    const playback=session&&!session.closed?session.output?.outputStats():null;
    return {ok:true,timing:cascade.liveTiming(),playback:playback??null};
  },
  '/api/test-studio':async({method,body})=>{
    if(method==='POST')return {ok:true,...testStudio.start(body)};
    let defaultWav='',defaultWavExists=false;try{defaultWav=asrModels.benchmarkWav();defaultWavExists=existsSync(defaultWav);}catch{}
    return {ok:true,...testStudio.status(),defaultWav,defaultWavExists};
  },
  '/api/models/unload':async({method})=>{
    if(method!=='POST')throw new Error('Use POST.');
    if(modelJobs.status().running)throw new UserError('A model operation is running.');
    return unloadController.start();
  },
  '/api/models/unload/status':async()=>({ok:true,...unloadController.status()}),
  '/api/models/recommend':modelRecommendations,
  '/api/models':async()=>{const {mode,models,apiVoices}=await modelRoster();return {ok:true,mode,routing:routing.view(),conversation:conversationApi.view(),personaModel:personaTarget(textModels,{conversationApi,labBackbone,cascade}),models:models.concat(apiVoices).filter(m=>m.manualDownload||m.support?.status==='download-only'||!m.language||m.language==='auto'||(m.languages??[]).includes(m.language))};},
  '/api/log':async({url})=>{
    const n=Math.min(200,Math.max(1,Number(url.searchParams.get('lines'))||40));
    let text='';try{text=readFileSync(resolve(process.cwd(),'data/run.log'),'utf8');}catch{}
    return {ok:true,lines:text.split(/\r?\n/).filter(Boolean).slice(-n)};
  },
})});
client.on(Events.MessageCreate,message=>{
  if(!closing)trackIntegration(integrations.message(message));
});
function forgetMessage(message) {
  integrations.chat.forgetMessage(message);
  integrations.tools.forget(message);
}
client.on(Events.MessageDelete,forgetMessage);
client.on(Events.MessageUpdate,(_,message)=>forgetMessage(message));
client.on(Events.MessageBulkDelete,messages=>messages.forEach(forgetMessage));
client.on(Events.VoiceStateUpdate,(before,after)=>{
  if(closing || before.channelId===after.channelId)return;
  for(const state of [before,after]){
    if(state.channelId)integrations.chat.voiceChanged(state.guild.id,state.channelId);
  }
  const call=live.lease.current;
  if(call?.guildId===before.guild.id && [before.channelId,after.channelId].includes(call.channelId)){
    integrations.autonomy.interrupt();
    integrations.tools.interrupt(true);
    integrationDialog.interrupt();
  }
});
client.on(Events.InteractionCreate,i=>{
  touch();
  if(!closing && i.isButton() && i.customId.startsWith('kiku-act:'))return trackIntegration(integrations.actions.interaction(i));
  if(closing||i.guildId!==guildId)return;
  const p=(isLiveCommand(i)?live.handle(i):studio.handle(i)).catch(()=>console.warn('[Discord] Interaction failed.'));inflight.add(p);p.finally(()=>inflight.delete(p));
});
async function shutdown(code=0){
  if(closing)return;
  closing=true;
  latency.stop();
  discord.closing();
  clearInterval(headroom);clearInterval(powerTimer);
  openCode.close();brainEvents.close();integrations.close();integrationDialog.close();
  await labBackbone.close();
  try{cascade.close();ttsVoices.stopWorker();embedding.stop();}catch{}
  await textModels.unloadAll().catch(()=>{});
  await control.close().catch(()=>{});
  await live.shutdown().catch(()=>{});
  await brainVoiceQueue;
  await manager.unload().catch(()=>{});
  await client.destroy().catch(()=>{});
  if(inflight.size)await Promise.race([Promise.allSettled([...inflight]),new Promise(r=>setTimeout(r,2000))]);
  if(!inflight.size)studio.close();
  process.exitCode=code;
}
process.on('SIGINT',()=>void shutdown());process.on('SIGTERM',()=>void shutdown());
client.on(Events.Error,()=>console.warn('[Discord] Gateway error.'));

async function startDiscord(){
  // An owned bot must have its authenticated stop endpoint before login.
  // A manual START.cmd retains its independent Discord-only fallback.
  if(studioSession&&!control.server.listening){
    control.server.ref();
    try { await once(control.server,'listening'); }
    catch { studioMarker(studioSession,'port');return shutdown(1); }
    finally { control.server.unref(); }
  }
  if(localOnly){
    control.server.ref();
    discord.ready();
    console.log('[Studio] Local microphone mode ready. No Discord connection.');
    return;
  }
  discord.login();
  if(closing)return;
  try{
    await connectStudioBot({client,events:Events,token,guildId,commands:[...commands,...liveCommands],lifecycle:discord});
    if(closing)return;
    integrations.start();
    console.log(`[Discord] Studio online; ${commands.length+liveCommands.length} guild commands registered. Use /dashboard.`);
    console.log('[Discord] Live voice mode: /join and /leave. In a group, each participant can use /join to opt in.');
  }catch(error){
    if(closing)return;
    const reason=startupStatus(error,'network');
    studioMarker(studioSession,reason);
    console.error(reason==='guild'?'[Discord] Command registration failed. Check guild ID and bot invitation.':
      '[Discord] Login failed. Check your bot token, gateway intents and network.');
    await shutdown(1);
  }
}
// A close while the gateway connects may deliberately prevent ClientReady.
// The pending event promise must not hold module evaluation open on shutdown.
void startDiscord();
