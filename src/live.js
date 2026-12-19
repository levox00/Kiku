import { spawn } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { performance } from 'node:perf_hooks';
import { callMemoryOn, ensure, scope, UserError } from './store.js';
import { createVoicePlayout, downsample, PcmQueue, FRAME_BYTES, mixFrames, trackParticipation } from './live-audio.js';
import { EPHEMERAL, IS_COMPONENTS_V2, render, renderNote } from './ui.js';
import { PARAKEET_BACKEND } from './parakeet.js';
import { NEMOTRON_BACKEND } from './nemotron.js';
import { LOCAL_SPEAKER } from './local-call.js';
const script=fileURLToPath(new URL('../bridge/live_audio.py',import.meta.url));
const NEMOTRON_CALL_NOTICE = 'Native Nemotron supports only the caller’s microphone. For multiple speakers, select Parakeet under Models → Speech recognition, then use /join again.';
export const liveCommands=[
  {name:'join',description:'Talk to Kiku. Your microphone is processed live; no audio recording is saved.'},
  {name:'leave',description:'Stop your participation or disconnect Kiku if you started the call'},
  {name:'callstatus',description:'Show the status of the live voice conversation',options:[
    {type:5,name:'memory',description:'Save my future call transcripts for Brain on this server (on by default, false to stop)'},
    {type:5,name:'debug',description:'Allow or stop local text logs of my speech and Kiku replies for this connection (7 days)'}
  ]},
];
const liveNames=new Set(liveCommands.map(x=>x.name));
export function isLiveCommand(i){return i.isChatInputCommand?.()&&liveNames.has(i.commandName);}
// A solo session must not silently become a group session. Group audio is opt-in per person.
export function soloChannel(channel,owner,bot){return !!channel?.members?.has(owner)&&[...channel.members.keys()].every(id=>id===owner||id===bot);}
export function mayStop(session,i,isOperator){return i.guildId===session.guildId&&(i.user.id===session.owner||isOperator(i)||i.memberPermissions?.has('Administrator')===true);}
export function liveProfile(snapshot,group=false,callerName=''){
  ensure(snapshot.character,'Create or select a character in /character.');
  ensure(snapshot.voice?.reference&&snapshot.voice?.consent?.confirmed&&Buffer.isBuffer(snapshot.reference),'No active voice. Open /voice studio, upload a voice, and try /join again.');
  const card=group?{...snapshot.character,otherName:'',relationship:'',situation:snapshot.character.language==='de'?'Ein gemeinsames Gespräch in einem Sprachkanal.':'A group conversation in a voice channel.'}:{...snapshot.character};
  // The card can name the person the model talks with. Without it the model
  // tends to talk about 'the other person' instead of addressing them.
  if(!group&&!card.otherName&&callerName)card.otherName=String(callerName).slice(0,80);
  // Group calls receive only memories each participant marked as group-visible.
  const personality=group?{mode:'manual',group:true,banter:false,stable:snapshot.preferences?.stable??{},memoryBrief:snapshot.memoryBrief??'',languageMode:snapshot.languageMode??'auto'}:{...snapshot.preferences,memoryBrief:snapshot.memoryBrief??'',languageMode:snapshot.languageMode??'auto'};
  return {card,voice:snapshot.voice,bytes:snapshot.reference,personality};
}
// Testable, explicit lease: only one live conversation; released after teardown.
export class LiveLease {
  constructor(){this.current=null;}
  begin(guildId,owner,channelId,group=false){ensure(!this.current,'Kiku is already in a call.');const s={guildId,owner,channelId,group,mics:new Map(),profileOptOut:new Set(),pausedGuests:new Set(),state:'Connecting',startedAt:Date.now(),closed:false};this.current=s;return s;}
  release(s){if(this.current===s)this.current=null;}
}
export class LiveCalls {
  constructor({client,studio,voice,OpusScript,python,isOperator=()=>false,previewBusy=()=>false,unloadBusy=()=>false,channelFor,spawnImpl=spawn,activateModel=null,asr=null,cascade=null,moderation=null,brainContext=null,ensureCascadeModels=null,ensureSharedBrain=null,canListen=()=>true,listenEveryone=()=>false,channelDebug=null,onConsent=null,onProfilesChanged=null,notifyBrain=null,log=console.log}){
    Object.assign(this,{client,studio,voice,OpusScript,python,isOperator,previewBusy,unloadBusy,channelFor,spawnImpl,activateModel,asr,cascade,moderation,brainContext,ensureCascadeModels,ensureSharedBrain,canListen,listenEveryone,channelDebug,onConsent,onProfilesChanged,notifyBrain,log});this.lease=new LiveLease();this.closing=false;
    this.onVoiceState=(old,next)=>{const s=this.lease.current;if(!s||s.local||s.closed||next.guild.id!==s.guildId)return;
      if(next.id===s.owner&&(next.channelId!==s.channelId||next.serverMute)){this.stop(s,'Caller left or was server-muted.');return;}
      if(next.id===this.client.user.id){
        // Log the raw transition: a stale disconnect echo from an earlier session
        // must not tear down a healthy new call, so only act on a real move,
        // server mute/deafen, or a self-deafen once the connection is ready.
        const status=s.connection?.state?.status;
        this.log(`[Live] Bot voice state: ${old.channelId??'-'} -> ${next.channelId??'-'} serverMute=${next.serverMute} serverDeaf=${next.serverDeaf} selfMute=${next.selfMute} selfDeaf=${next.selfDeaf} connection=${status??'-'}`);
        if(s.setupPending)return;
        // A server mute/deafen is reversible by the user, so keep the call and
        // let them fix it; only a real move means the connection is elsewhere.
        const moved=old.channelId===s.channelId&&next.channelId!==null&&next.channelId!==s.channelId;
        if(moved)this.stop(s,'Bot voice connection was moved.');
        return;
      }
      if(old.channelId!==next.channelId&&(old.channelId===s.channelId||next.channelId===s.channelId)){
        this.cascade?.audienceChanged?.();
        this.integrations?.autonomy?.audienceChanged?.(s);
      }
      if(!s.group&&next.id!==s.owner&&next.channelId===s.channelId){
        if(!this.listenEveryone() || s.pipeline!=='cascade' || this.callerOnlyAsr || s.setupPending || s.modelPaused){
          this.stop(s,'Another participant joined a private call. '+(this.callerOnlyAsr?NEMOTRON_CALL_NOTICE:'Start /join again for a group call.'));
          return;
        }
        // Never carry private turn state or buffered private audio into a group.
        s.group=true;
        s.output?.clear();
        this.asr?.detach?.(s.owner);
        this.cascade.beginSession({sessionId:'discord:'+s.guildId+':'+s.startedAt+':group',
          guildId:s.guildId,ownerId:s.owner,group:true,participants:[]});
      }
      // A server mute pauses an explicit /join only while the guest stays in this channel.
      if(next.channelId!==s.channelId)s.pausedGuests.delete(next.id);
      if(s.mics.has(next.id)&&(next.channelId!==s.channelId||next.serverMute)){
        if(s.group&&next.channelId===s.channelId&&!s.mics.get(next.id).automatic)s.pausedGuests.add(next.id);
        this.detachMic(s,next.id);
      }
      if(s.group&&next.channelId===s.channelId&&!next.serverMute&&
        (old.channelId!==next.channelId||old.serverMute))this.syncProfiles(s,undefined,next.id);
    };
    this.client.on('voiceStateUpdate',this.onVoiceState);
  }
  get busy(){return !!this.lease.current;}
  // The host explicitly enables automatic guest audio for Listen to everyone.
  // Memory still follows the separate per-person preference and revocations.
  syncProfiles(s=this.lease.current,channel,arrival){
    if(!s||s.local||s!==this.lease.current||s.closed||s.setupPending)return;
    const auto=s.group && this.listenEveryone() && !this.callerOnlyAsr;
    for(const [id,mic] of s.mics){
      if(mic.automatic && (!auto || !this.canListen(id) || s.profileOptOut.has(id)))this.detachMic(s,id);
    }
    const ch=channel??this.client.guilds?.cache?.get(s.guildId)?.channels?.cache?.get(s.channelId);
    if(ch?.id!==s.channelId||ch.guildId!==s.guildId)return;
    const members=ch.members;
    if(!members)return;
    let changed=false;
    for(const [id,member] of arrival?[[arrival,members.get(arrival)]]:members){
      if((!s.group&&id!==s.owner)||id===this.client.user.id||s.profileOptOut.has(id)||
        member?.id!==id||member.user?.id!==id||member.user.bot!==false||member.user.system||
        member.guild?.id!==s.guildId||member.voice?.channelId!==s.channelId||member.voice.serverMute)continue;
      try{
        const mic=s.mics.get(id);
        if(!this.canListen(id)){
          if(mic)mic.profileActive=false;
          continue;
        }
        const resume=s.group&&!this.callerOnlyAsr&&s.pausedGuests?.has(id);
        if(!mic && (auto||resume) && id!==s.owner && s.connection?.receiver && !this.studio.store.profileRevoked?.(s.guildId+':'+id,id)){
          this.attachMic(s,id,!resume);
          continue;
        }
        if(mic&&!mic.profileActive)this.activateMicProfile(s,id,mic,true);
        else if(!mic&&this.studio.store.ensureCallProfile(s.guildId,id,member.displayName||member.user.username))changed=true;
      }catch{this.log('[Live] Could not initialize a participant profile.');}
    }
    if(changed)this.onProfilesChanged?.(s.guildId);
  }
  callProfiles(scope){
    const current=this.lease.current;
    return this.studio.store.callProfiles(scope).filter(({userId})=>this.canListen(userId)&&
      !((current?.brainGuildId??current?.guildId)===scope.split(':')[0]&&current.profileOptOut.has(userId)));
  }
  activateMicProfile(s,user,mic,resumed=false){
    const guildId=s.brainGuildId??s.guildId;
    const scope=`${guildId}:${user}`;
    if((this.canListen&&!this.canListen(user))||this.studio.store.profileRevoked?.(scope,user))return;
    const {name}=mic;
    try{this.studio.store.notePerson(scope,{userId:user,name,transcript:null});this.onProfilesChanged?.(guildId);}
    catch{this.log('[Live] Could not record the participant.');}
    // The host checks personal memory settings before any service consent grant.
    try{this.onConsent?.({guildId,userId:user,name,...(resumed?{resumed:true}:{})});}catch{}
    mic.profileActive=true;
  }
  // Only ASR finals enter this path. Never wait for Discord before dialogue,
  // and never use generated text, memory, or a spoken name to pick a target.
  onTranscript(segment){
    const session=this.lease.current;
    if(segment.userId===LOCAL_SPEAKER && !session?.local)return;
    if(session?.local){
      if(!session.closed && !session.setupPending && !session.modelPaused && segment.userId===session.owner &&
          segment.streamId && this.asr.speakers.get(session.owner)?.streamId===segment.streamId) {
        if(segment.text?.trim()) session.lastTranscript=Date.now();
        const isCurrent=()=>this.lease.current===session && !session.closed && !session.setupPending &&
          !session.modelPaused && this.asr.speakers.get(session.owner)?.streamId===segment.streamId;
        return this.cascade.onTranscript({...segment,isCurrent});
      }
      return;
    }
    // The ASR process can finish a queued segment after a leave/rejoin.
    // Reject the old stream before any tool, trace, memory or dialogue hook.
    if(segment.streamId && this.asr?.speakers && (!session || session.closed ||
      this.asr.speakers.get(segment.userId)?.streamId!==segment.streamId)){
      if (this.cascade?.listeningPause?.userId===segment.userId)
        this.cascade.cancel('listener stream changed');
      return;
    }
    if(session && !session.local && segment.userId){
      const mic=session.mics.get(segment.userId);
      const member=this.client.guilds?.cache?.get(session.guildId)?.members?.cache?.get(segment.userId);
      const name=member?.displayName || member?.user?.globalName || member?.user?.username || mic?.name || segment.name;
      if(name){
        if(mic)mic.name=name;
        segment={...segment,name};
      }
    }
    if(this.channelDebug && session && !session.local && !session.closed && !session.setupPending &&
        segment.streamId && this.asr?.enabled && this.canListen(segment.userId) &&
        this.asr.speakers?.get(segment.userId)?.streamId===segment.streamId){
      const trace=this.channelDebug.begin(session,segment);
      if(trace)segment={...segment,trace};
    }
    if((this.moderation||this.integrations) && session && segment.text && segment.streamId){
      const {userId,streamId,text}=segment;
      const mic=session.mics.get(userId);
      const isCurrent=()=>!!mic && this.lease.current===session && !session.closed && !session.setupPending
        && session.mics.get(userId)===mic && this.asr.enabled && this.canListen(userId)
        && this.asr.speakers.get(userId)?.streamId===streamId;
      segment={...segment,isCurrent};
      const final={session,userId,text,isCurrent,eventId:segment.moderationId??segment.externalId};
      this.moderation?.onFinal(final)
        .catch(()=>this.log('[Moderation] Rule check failed.'));
      if(this.integrations?.onFinal(final)){
        segment.trace?.('integration');
        if(this.cascade?.listeningPause)this.cascade.cancel('Discord action');
        this.cascade?.cancelDialogDraft?.();
        return {queued:false,integration:true};
      }
      if(this.integrations?.autonomy?.listenOnly({...final,trace:segment.trace})){
        return this.cascade?.onTranscript({...segment,listenOnly:true});
      }
    }
    return this.cascade?.onTranscript(segment);
  }
  moderationNotice(guildId){
    return this.cascadeActive||this.asr?.enabled ?
      [this.moderation?.notice(guildId),this.integrations?.notice(guildId)].filter(Boolean).join(' ') : '';
  }
  // Cascade is the default architecture; Haru S2S remains behind duplex=true.
  // During a call the session's own pipeline wins over a later setting change.
  get cascadeActive(){
    const s=this.lease.current;
    if(s&&!s.closed&&s.pipeline)return s.pipeline==='cascade';
    try{return this.cascade?.enabled===true;}catch{return false;}
  }
  // Channel membership is not permission to capture a participant. Studio
  // can target one caller in a populated room, even with a single ASR worker.
  get callerOnlyAsr(){
    return this.asr?.backend===NEMOTRON_BACKEND && (this.cascadeActive || this.asr.enabled===true);
  }
  // Milliseconds since the last audio in either direction (used by the idle timeout).
  callIdleMs(){const s=this.lease.current;return s&&!s.closed?Date.now()-(s.lastActivity??s.startedAt):0;}
  // Cascade audio out: the same 24 kHz mono queue the Haru bridge writes into,
  // so Discord playback (upsample -> Opus) is shared. Never throws into TTS.
  async playCascade(pcm,{signal,onFirstPlayout,speaker}={}){
    const s=this.lease.current;
    if(!s||s.closed||!s.output||signal?.aborted)return false;
    // TTS may return an entire sentence at once. Feed the bounded jitter queue
    // as it drains instead of dropping everything except its last 800 ms.
    const marker=onFirstPlayout && (()=> {
      if(!signal?.aborted && s===this.lease.current && !s.closed && s.group)
        this.integrations?.autonomy?.spoke?.(s,speaker);
      onFirstPlayout();
    });
    const bytes=Buffer.from(pcm);
    for(let offset=0;offset<bytes.length;){
      if(signal?.aborted||s.closed||this.lease.current!==s)return false;
      const available=Math.max(0,s.output.max-s.output.buffer.length);
      if(available<FRAME_BYTES){
        await new Promise(resolve=>setTimeout(resolve,10));
        continue;
      }
      const count=Math.min(available,bytes.length-offset);
      s.output.push(bytes.subarray(offset,offset+count),offset===0?{onPlay:marker,audible:true}:undefined);
      offset+=count;
      s.lastAudible=s.lastActivity=Date.now();
    }
    return true;
  }
  finishCascadeOutput(){
    const s=this.lease.current;
    if(s&&!s.closed)s.output?.finish();
  }
  // The audio clock keeps producing silence while the caller has the floor.
  // A replaced microphone, queue, session or permission cannot release audio.
  pauseCascadeOutput(event){
    const s=this.lease.current;
    if(!s||s.closed||s.setupPending||s.modelPaused||(!event&&s.group)||s.pipeline!=='cascade')return null;
    const id=event?.userId??s.owner;
    const mic=s.mics.get(id),speaker=this.asr?.speakers?.get(id),output=s.output;
    if(!mic||!speaker||speaker.dead||!this.asr.enabled||!this.canListen(id)||
       (event && (event.streamId!==speaker.streamId || (event.tail && !output?.buffer.length))))return null;
    const streamId=speaker.streamId;
    const resume=output?.pause?.();
    if(!resume)return null;
    return ()=>this.lease.current===s&&!s.closed&&!s.modelPaused&&s.output===output&&s.mics.get(id)===mic&&
      this.asr.enabled&&!speaker.dead&&this.asr.speakers.get(id)===speaker&&speaker.streamId===streamId&&
      this.canListen(id)&&resume();
  }
  // Barge-in: drop frames that are already buffered for playback.
  clearCascadeOutput(){
    const output = this.lease.current?.output;
    if (!output) return false;
    this.cascade?.avatar?.reset();
    const hadAudio = output.buffer.length > 0;
    try { output.clear(); return hadAudio; } catch { return false; }
  }
  // Describes the bot's real live session. inCall never depends on who asked:
  // the control UI can join by server/channel with no user id.
  status(guildId,userId){
    const s=this.lease.current;
    const base={inCall:false,ready:false,voiceChannel:'Not connected',channelId:null,guildId:null,participants:[],state:'idle',startedAt:null,conversation:'Ready for /join',canJoin:true,pipeline:this.cascadeActive?'cascade':'semi-full-duplex'};
    if(!s)return base;
    if(s.local){
      if(guildId)return base;
      const failures=this.cascade.failureCounts;
      const audioStatus=s.modelPaused?'Switching models…':
        Date.now()-s.lastOutput<500?'Sending audio to playback device':
        failures?.get('tts')?'Voice failed. Check Voices and the selected preset or API key.':
        failures?.get('dialog')?'Reply failed. Check the Conversation model.':
        s.lastTranscript>(s.lastOutput??0)?'Speech recognized · No reply audio yet':
        s.lastOutput?'Reply sent · Listening': 'Listening · Waiting for speech recognition';
      return {...base,local:true,level:s.level,outputLevel:s.outputLevel??0,audioStatus,inCall:!s.closed,ready:!s.closed&&!s.setupPending,
        voiceChannel:'Local microphone',participants:[{id:s.owner,name:'You'}],state:s.state,
        startedAt:s.startedAt,conversation:s.state,canJoin:false,pipeline:'cascade'};
    }
    const same=!guildId||s.guildId===guildId,joined=!!userId&&(s.owner===userId||s.mics.has(userId));
    const participants=[...s.mics.entries()].map(([id,m])=>({id,name:m.name||id}));
    return {
      inCall:same&&!s.closed,
      ready:same&&!s.closed&&!s.setupPending,
      pipeline:s.pipeline??(this.cascadeActive?'cascade':'semi-full-duplex'),
      voiceChannel:same?(s.group?'Group voice call':joined?'Your private voice call':`Kiku is in <#${s.channelId}>`):'Kiku is busy on another server',
      channelId:same?s.channelId:null,
      guildId:s.guildId,
      participants,
      state:s.state,
      startedAt:s.startedAt??null,
      conversation:same?(s.setupPending?'Connecting':(s.group&&!joined?(this.callerOnlyAsr?NEMOTRON_CALL_NOTICE:'Use /join to participate'):s.state)):'Another session is active',
      canJoin:same&&s.group&&!s.closed&&!s.setupPending&&!s.swapping&&!joined&&!this.callerOnlyAsr,
    };
  }
  async personalMemoryStatus(i,requested){
    const {store}=this.studio;
    const c={i,guild:i.guildId,user:i.user.id,s:scope(i.guildId,i.user.id)};
    const revoked=store.profileRevoked?.(c.s,c.user);
    let update='';
    if(typeof requested==='boolean' && callMemoryOn(store.prefs(c.s))!==requested){
      ensure(!requested||!revoked,'Your Brain profile is revoked. Memory stays off.');
      store.setPrefs(c.s,{autoMemory:requested});
      // Reuse Memory Studio's per-microphone consent boundary, even during a call.
      update=await this.studio.changed(c,'autoMemory');
    }
    if(revoked)return 'Off. Your Brain profile is revoked.';
    const enabled=callMemoryOn(store.prefs(c.s));
    return [enabled?'On for you on this server.':'Off for you on this server. Listening alone does not save Brain memories.',
      'Brain saves eligible transcripts by default. Use /callstatus memory:false to stop or memory:true to resume on this server.',update].filter(Boolean).join(' ');
  }
  async handle(i){
    if(!isLiveCommand(i))return false;
    // The live commands use the same Components V2 envelope as the Studio
    // pages: one container, separated fields and no legacy content/embeds.
    // Only the ephemeral flag is valid on a deferred response; the Components V2
    // flag is set on the edit that carries the components.
    await i.deferReply({flags:EPHEMERAL});
    const notify=content=>i.editReply({...renderNote(content),flags:IS_COMPONENTS_V2});
    try{
      if(i.commandName==='join')await notify(await this.join(i,notify));
      else if(i.commandName==='leave')await notify(await this.leave(i));
      else{
        const x=this.status(i.guildId,i.user.id);
        const session=this.lease.current;
        const debug=this.channelDebug;
        const requested=i.options?.getBoolean?.('debug');
        const memory=i.options?.getBoolean?.('memory');
        ensure(typeof memory!=='boolean'||typeof requested!=='boolean','Change memory and debugging separately with /callstatus.');
        const personal=await this.personalMemoryStatus(i,memory);
        if(typeof requested==='boolean'){
          ensure(session?.guildId===i.guildId && session.channelId===i.member?.voice?.channelId &&
            debug?.consent(session,i.user.id,requested),'Join a Cascade call with channel debugging enabled first.');
        }
        const logging=session?.guildId===i.guildId && debug?.enabled && session.pipeline==='cascade';
        const notice=this.moderationNotice(i.guildId);
        await i.editReply({...render({title:'Live call',description:x.voiceChannel,fields:[
          {name:'Conversation',value:x.conversation},{name:'In call',value:x.inCall?'Yes':'No'},
          {name:'Can join',value:x.canJoin?'Yes':'No'},
          {name:'Your automatic memory',value:personal},
          ...(logging?[{name:'Local text debugging',value:(debug.allowed(session,i.user.id)?'On for you. ':'Off for you. ')+
            'The host can review your transcript and Kiku’s replies for 7 days. Use /callstatus debug:true or debug:false.'}]:[]),
          {name:'Pipeline',value:x.pipeline==='cascade'?'3-layer cascade (ASR -> brain -> TTS)':'Semi-full-duplex (Haru speech model)'},
          {name:'Microphone',value:this.cascadeActive||this.asr?.enabled?'Transcribed locally. Brain memory is on by default. No audio recording is saved.':'Processed live; no recording or transcript is saved'},
          ...(notice?[{name:'Voice moderation',value:notice}]:[]),
        ]}),flags:IS_COMPONENTS_V2});
      }
    }catch(e){if(!(e instanceof UserError))this.log('[Live] Operation failed:',e?.name??'Error',e?.rawError?JSON.stringify(e.rawError).slice(0,400):(e?.message??''));await notify(e instanceof UserError?e.message:'Could not start or control the live conversation. Try /callstatus, or check the local Kiku console.').catch(()=>{});}
    return true;
  }
  // A lease can outlive its audio (failed setup, dropped connection, the bot was
  // moved by Discord). Detect that before telling the caller "another call".
  staleSession(i){
    const s=this.lease.current;if(!s||s.local)return false;
    if(s.closed||s.stopPromise)return true;
    const status=s.connection?.state?.status;
    if(status==='destroyed'||status==='disconnected')return true;
    if(s.setupPending)return Date.now()-s.startedAt>120000;
    const channel=i.guild?.voiceStates?.cache?.get(this.client.user.id)?.channelId;
    return channel!==undefined&&channel!==s.channelId;
  }
  async join(i,notify){
    ensure(!this.closing&&!i.user.bot,'Kiku is unavailable.');
    const ch=this.channelFor(i);ensure(ch?.members?.has(i.user.id),'Join a voice channel where Kiku can connect and speak.');
    const notice=this.moderationNotice(i.guildId);
    const debugNotice=this.channelDebug?.enabled?' Local text debugging is available. See /callstatus to check or change your setting.':'';
    const moderation=debugNotice+' Your friendship score grows with active call time across servers using this Kiku. Use /personality bond to reset it or disable banter everywhere.'+(notice?' '+notice:'');
    if(this.staleSession(i)){await this.stop(this.lease.current,'Stale live session cleaned up.');}
    let current=this.lease.current;
    if(current){
      ensure(current.guildId===i.guildId,'Kiku is still in a call on another server. Use /callstatus or ask an administrator to end it.');
      if(current.channelId!==ch.id){
        // The owner moving to another channel should not leave a zombie call behind.
        ensure(current.owner===i.user.id&&!current.group,`Kiku is still connected in <#${current.channelId}>. Use /leave there first, or /callstatus to see the session.`);
        await this.stop(current,'Caller moved to another voice channel.');
        current=this.lease.current;
      }
    }
    if(current){
      if(current.mics.get(i.user.id)?.automatic)current.mics.get(i.user.id).automatic=false;
      if(current.owner===i.user.id||current.mics.has(i.user.id))return current.setupPending?'Kiku is connecting.':'You are already talking to Kiku. Use /leave to stop.';
      ensure(current.group&&!current.setupPending,'Kiku is connecting or in a private call. Try /join again shortly.');
      ensure(!current.swapping,'Wait for the model change to finish, then use /join again.');
      ensure(!this.callerOnlyAsr,NEMOTRON_CALL_NOTICE);
      await notify('Joining the conversation. '+this.privacyNotice()+moderation+' Everyone in the call can hear Kiku.');
      const again=this.channelFor(i);
      ensure(this.lease.current===current&&!current.closed&&again?.id===current.channelId&&again.members.has(i.user.id),'The call changed. Use /join again.');
      ensure(!current.swapping,'Wait for the model change to finish, then use /join again.');
      ensure(!again.members.get(i.user.id)?.voice?.serverMute,'You are server-muted. Try /join after you are unmuted.');
      if(!current.mics.has(i.user.id))this.attachMic(current,i.user.id);
      return 'Kiku can hear you now. Use /leave to stop sharing your microphone.'+moderation;
    }
    const group=!soloChannel(ch,i.user.id,this.client.user.id);
    const groupNotice=()=>this.callerOnlyAsr?' '+NEMOTRON_CALL_NOTICE:this.listenEveryone()?
      ' Kiku listens to eligible channel members automatically. Tell everyone before starting. Guests can use /leave to opt out.':' Other participants can use /join to let Kiku hear them.';
    await notify('Connecting Kiku. '+this.privacyNotice()+moderation+(group?' Everyone in the call can hear Kiku.'+groupNotice():''));
    const again=this.channelFor(i);
    ensure(again?.id===ch.id&&again.members.has(i.user.id)&&(group||soloChannel(again,i.user.id,this.client.user.id)),'Your voice channel changed. Use /join again.');
    const started=await this.start(i,{group});
    const me=i.guild?.voiceStates?.cache?.get(this.client.user.id);
    const warn=[me?.serverMute?'Kiku is server-muted, so it cannot speak until you unmute it (right-click the bot in the member list).':'' ,me?.serverDeaf?'Kiku is server-deafened, so it cannot hear you until you undeafen it.':''].filter(Boolean).join(' ');
    return 'Kiku is connected. Just talk naturally! Use /leave to disconnect.'+moderation+(group?groupNotice():'')+(warn?' '+warn:'')+(started?.degradedNote?' '+started.degradedNote:'');
  }  async leave(i){
    const s=this.lease.current;if(!s||s.local)return 'Kiku is not in a call.';
    if(s.guildId===i.guildId&&s.owner!==i.user.id&&(s.mics.has(i.user.id)||s.pausedGuests.has(i.user.id)||
      (!mayStop(s,i,this.isOperator)&&s.group&&i.member?.voice?.channelId===s.channelId))){
      s.pausedGuests.delete(i.user.id);
      s.profileOptOut.add(i.user.id);
      this.detachMic(s,i.user.id);
      this.onProfilesChanged?.(s.guildId);
      return 'Kiku no longer listens to your microphone.';
    }
    ensure(mayStop(s,i,this.isOperator),'Only the caller or an authorized administrator can stop this conversation.');
    await this.stop(s,'Call ended by request.');return 'Kiku has disconnected.';
  }
  // Only claim a transcript is processed when the ASR side channel or the
  // cascade is on. Nothing here promises audio is not recorded unless it is true.
  privacyNotice(){
    if(this.cascadeActive || this.asr?.enabled)return 'Your microphone is transcribed locally for replies. Brain saves eligible transcripts by default for each participant. Use /callstatus memory:false to stop saving yours or /leave to stop listening. No audio recording is saved.';
    return 'Your microphone is processed live. No recording or transcript is saved.';
  }
  attachMic(s,user,automatic=false){
    if(s.mics.has(user))return;
    // Recheck synchronously after a guest's asynchronous privacy notice.
    ensure(user===s.owner||!this.callerOnlyAsr,NEMOTRON_CALL_NOTICE);
    const Opus=this.OpusScript;
    const m={decoder:new Opus(48000,2,Opus.Application.VOIP),input:new PcmQueue({maxFrames:10,prebuffer:2}),errors:0};
    try{m.subscription=s.connection.receiver.subscribe(user,{end:{behavior:this.voice.EndBehaviorType.Manual}});}catch(e){try{m.decoder.delete();}catch{}throw e;}
    s.mics.set(user,m);
    // The per-user audio stream is now active. The person is recorded with transcript null first; a finalized ASR transcript updates the same person row by Discord id.
    const member=this.client.guilds?.cache?.get(s.guildId)?.members?.cache?.get(user),account=this.client.users?.cache?.get(user),name=member?.displayName||account?.globalName||account?.username||'';
    m.name=name;
    m.automatic=automatic;
    s.pausedGuests?.delete(user);
    s.profileOptOut?.delete(user);
    try{this.activateMicProfile(s,user,m);}catch{this.log('[Live] Participant profile unavailable.');}
    const failed=()=>{if(s.closed||s.mics.get(user)!==m)return;if(user===s.owner)this.stop(s,'Discord microphone stream failed.');else this.detachMic(s,user);};
    // Tap the per-speaker 24 kHz mono PCM for the ASR side channel. The voice
    // path is untouched: tap() is best-effort and never awaited.
    m.subscription.on('data',packet=>{
      if(s.closed||s.mics.get(user)!==m)return;
      const capture={utcMs:Date.now(),monotonicMs:performance.now()};
      // The listening filter is re-read per packet, so changing it applies without a restart.
      let allowed=false;try{allowed=!!this.canListen(user);}catch{}
      if(!allowed){m.lastVoiceMs=undefined;if(!m.filtered){m.filtered=true;this.log('[Live] Not listening to '+user+': the listening allow-list does not include this user.');}return;}
      try{
        m.filtered=false;
        const pcm=downsample(Buffer.from(m.decoder.decode(packet)));
        s.lastActivity=Date.now();
        if(!s.setupPending){
          trackParticipation(m,pcm,capture.monotonicMs);
          if(m.lastVoiceMs===capture.monotonicMs)s.lastAudible=capture.utcMs;
          try{if(this.asr?.enabled)this.integrations?.safety.audio(s,user,pcm);}catch{}
        }
        // A duplex call can enable its ASR side channel after guests have
        // already joined. Preserve their live audio without giving a guest
        // the native worker just because their next packet arrived first.
        try{if(user===s.owner||!this.callerOnlyAsr)this.asr?.tap?.(user,pcm,m.name,capture);}catch{}
        if(s.pipeline!=='cascade')m.input.push(pcm);
      }catch{if(++m.errors>20)failed();}
    });
    m.subscription.on('error',failed);m.subscription.on('close',failed);
  }
  resetParticipation(_guildId,user){
    // The command can be issued on another server during a Studio call.
    const mic=this.lease.current?.mics.get(user);
    if(mic){mic.activeMs=0;mic.lastVoiceMs=undefined;}
  }
  detachMic(s,user){
    const m=s.mics.get(user);if(!m)return;s.mics.delete(user);
    if(!s.local)this.integrations?.chat?.voiceChanged(s.guildId,s.channelId);
    try{this.asr?.detach?.(user);}catch{}
    try{m.subscription.destroy();}catch{}try{m.decoder.delete();}catch{}m.input.clear();
    // Guests can leave before the caller. Commit each mic once on detach.
    const seconds=Math.floor((m.activeMs??0)/1000);
    if(seconds>0)try{
      const guildId=s.brainGuildId??s.guildId;
      if(!this.studio.store?.profileRevoked?.(guildId+':'+user,user))this.studio.noteSession?.(guildId,user,seconds);
    }catch{this.log('[Live] Could not update friendship.');}
  }
  async start(i,{group=false}={}){
    ensure(!this.unloadBusy(),'Models are unloading. Try again when it finishes.');
    ensure(!this.closing&&!this.previewBusy()&&!this.busy,'Kiku is busy with another operation. Use /leave if a call is active.');
    const ch=this.channelFor(i);ensure(ch?.members?.has(i.user.id),'Join a voice channel where Kiku can connect and speak.');
    ensure(group||soloChannel(ch,i.user.id,this.client.user.id),'The channel is no longer private. Use /join again.');
    const s=this.lease.begin(i.guildId,i.user.id,ch.id,group);s.setupPending=true;s.setupAbort=new AbortController();s.lastActivity=Date.now();
    const check=()=>{ensure(!s.closed,'Call cancelled.');ensure(ch.members.has(s.owner)&&(s.group||soloChannel(ch,s.owner,this.client.user.id)),'Your voice channel changed.');};
    try{
      this.studio.store.bootstrap(`${s.guildId}:${s.owner}`);
      const callerName=i.member?.displayName||i.user.globalName||i.user.username||'';
      const participants=[...ch.members.entries()].filter(([id])=>id!==this.client.user.id).map(([id,m])=>({id,name:String(m?.displayName||m?.user?.username||'').slice(0,80)}));
      // Cascade needs the character card and memory brief but no Haru voice
      // reference; the duplex path still validates the voice profile.
      const cascade=this.cascadeActive;
      // Freeze architecture for the lifetime of this session; settings
      // changed during the call take effect for the next one.
      s.pipeline=cascade?'cascade':'semi-full-duplex';
      if(cascade&&(!s.group||this.asr?.backend===PARAKEET_BACKEND)){
        try{if(this.canListen(s.owner)!==false)this.asr?.prewarmCohere?.(s.owner,s.setupAbort.signal);}catch{}
      }
      if(cascade&&this.ensureCascadeModels){await this.ensureCascadeModels({name:callerName,signal:s.setupAbort.signal});check();}
      if(!cascade)this.ensureSharedBrain?.();
      const inputs=await this.studio.sessionInputs(s.guildId,s.owner,{group:s.group,participants});
      // Both architectures read the same Brain service. Keep group context
      // empty here: a duplex model's prompt cannot be revoked mid-session.
      if(!cascade && this.brainContext) {
        inputs.memoryBrief = s.group ? '' : await this.brainContext({guildId:s.guildId,ownerId:s.owner,participants});
      }
      let args=null;
      if(cascade)s.args={snapshot:inputs,callerName,participants};
      else{args=liveProfile(inputs,s.group,callerName);s.args=args;}
      check();
      // Connect before requesting a model session. Recheck after each awaited operation.
      const v=this.voice;
      s.connection=v.joinVoiceChannel({channelId:ch.id,guildId:s.guildId,adapterCreator:i.guild.voiceAdapterCreator,selfDeaf:false,selfMute:false});
      s.connection.on('error',()=>this.stop(s,'Discord voice connection error.'));
      s.connection.on(v.VoiceConnectionStatus.Disconnected,()=>this.stop(s,'Discord voice connection lost.'));
      s.connection.on(v.VoiceConnectionStatus.Destroyed,()=>this.stop(s,'Discord voice connection closed.'));
      try{await v.entersState(s.connection,v.VoiceConnectionStatus.Ready,20000);}catch{throw new UserError('Could not connect to the voice channel. Check that Kiku may Connect and Speak there, then try again.');}check();

      let session=null;
      if(!cascade){
        // Automatic fallback happens here, before audio starts. Never mid-call.
        if(typeof this.studio.haru?.ensureHeadroom==='function'){
          try{const r=await this.studio.haru.ensureHeadroom('join');check();if(r?.changed&&r.degraded&&r.model){s.degradedNote=`The GPU was busy, so ${r.model.label} was loaded for this call.`;this.log('[Live] '+s.degradedNote);}else if(r?.changed)this.log('[Live] Restored the saved model before the call.');}
          catch{this.log('[Live] GPU headroom check failed; keeping the loaded model.');}
        }
        ensure((await this.studio.haru.ready()).ready===true,'Haru model is not ready.');check();
        try{session=await this.openBridge(s,args);check();}catch(e){s.bridge?.kill();throw e;}
      }
      const Opus=this.OpusScript;
      s.encoder=new Opus(48000,2,Opus.Application.VOIP);s.encoder.setBitrate(48000);
      s.output=new PcmQueue({maxFrames:40,prebuffer:cascade?2:(session.bridge?15:8),adaptive:!cascade&&!!session.bridge});s.audio={underrunFrames:0,firstAt:0,startedAt:Date.now()};
      check();
      let asrReady=true;
      try{if(this.asr?.resume?.()===false)asrReady=false;}catch{asrReady=false;}
      if(!asrReady&&cascade)throw new UserError('Speech recognition is still stopping. Retry after the model unload finishes.');
      if(!asrReady)this.log('[ASR] Could not resume transcription.');
      this.attachMic(s,s.owner);
      // Constant 20 ms clock, drift-corrected. Input never depends on model frames;
      // silence keeps a conversational model advancing while the caller pauses.
      // The cascade has no Haru input stream: ASR consumes the mic taps directly.
      if(!cascade)this.startClock(s);
      s.player=v.createAudioPlayer({behaviors:{maxMissedFrames:25}});s.player.on('error',()=>this.stop(s,'Discord playback failed.'));
      s.playout=createVoicePlayout(s,()=>this.stop(s,'Kiku audio encoding failed.'), frame=>{
        this.cascade?.avatar?.sample(frame.rms);
      });
      s.playout.on('error',()=>this.stop(s,'Kiku playback stream failed.'));
      ensure(s.connection.subscribe(s.player),'Could not connect the Discord audio player.');
      s.player.play(v.createAudioResource(s.playout,{inputType:v.StreamType.Opus}));
      s.player.on(v.AudioPlayerStatus.Idle,()=>this.stop(s,'Discord playback stopped.'));
      s.metrics=setInterval(()=>{if(s.closed)return;const q=s.output.stats(),inputDrops=this.studio.haru?.inputDrops??0,first=s.audio.firstAt?`${s.audio.firstAt-s.audio.startedAt} ms to first audio`:'no audio yet';this.log(`[Audio] ${first}, buffer=${q.bufferMs}/${q.targetMs} ms, underruns=${q.underruns}, dropped=${q.dropped} frames, played=${q.played} (silent model frames=${q.silentFrames}), inputDrops=${inputDrops}`);},30000);s.metrics.unref?.();
      check();
      s.state=cascade?'Listening (cascade)':'Listening and speaking';
      // Every live session gets an id, even on the Haru path: the ASR side
      // channel may still feed the brain and must never reuse one session id.
      try{this.cascade?.beginSession?.({sessionId:`discord:${s.guildId}:${s.startedAt}`,guildId:s.guildId,ownerId:s.owner,group:s.group,participants});}catch{}
      s.brainVoiceStarted=true;
      try{this.notifyBrain?.({voiceBusy:true,callEnded:false,rememberRequested:false});}catch{}
      this.log(cascade?'[Live] Cascade conversation connected.':'[Live] Conversation connected.');
      return s;
    }catch(e){await this.stop(s,'Call setup failed.');throw e;}
    finally{
      s.lastAudible=Date.now();s.setupPending=false;s.setupAbort=null;
      if(s.closed)this.lease.release(s);
      else {
        this.syncProfiles(s,ch);
        // Retry a dropped guest subscription on their next Discord speech event.
        s.onSpeaking=id=>{
          if(s.group && !s.mics.has(id) && this.listenEveryone() && !s.profileOptOut.has(id))
            this.syncProfiles(s,undefined,id);
        };
        s.connection?.receiver?.speaking?.on?.('start',s.onSpeaking);
      }
    }
  }
  async openBridge(s,args){
    const session=await this.studio.haru.session(args);
    if(s.closed)try{session.bridge?.kill();}catch{}
    ensure(!s.closed,'Call cancelled.');
    if(session.bridge)s.bridge=session.bridge;
    s.bridge??=this.spawnImpl(this.python,['-u',script,session.webSocket],{stdio:['pipe','pipe','pipe'],windowsHide:true,shell:false});
    const bridge=s.bridge;
    const streamFailure=reason=>{
      if(s.bridge!==bridge||s.closed)return;
      if(s.openingBridge===bridge)s.cancelHandshake?.();
      else this.stop(s,reason);
    };
    bridge.stdin.on('error',()=>streamFailure('Kiku audio input closed.'));
    bridge.stdout.on('error',()=>streamFailure('Kiku audio output closed.'));
    bridge.stdout.on('data',chunk=>{if(!s.closed&&s.bridge===bridge&&s.output){s.lastActivity=Date.now();s.output.push(chunk);}});
    await this.handshake(s);
    return session;
  }
  // Constant 20 ms clock, drift-corrected. Input never depends on model frames;
  // silence keeps a conversational model advancing while the caller pauses.
  startClock(s){
    let nextTick=performance.now()+20;
    const tick=()=>{
      if(s.closed)return;
      nextTick+=20;
      const now=performance.now();
      // After an extreme stall, drop missed time instead of sending a burst.
      if(nextTick<now-100)nextTick=now+20;
      s.clock=setTimeout(tick,Math.max(0,nextTick-now));
      try{
        if(s.bridge.stdin.destroyed||s.bridge.stdin.writableLength>FRAME_BYTES*60){this.stop(s,'Kiku audio input cannot keep up.');return;}
        const frame=mixFrames([...s.mics.values()].map(m=>m.input.take()));
        if(frame.some((b)=>b!==0))s.lastActivity=Date.now();
        s.bridge.stdin.write(frame);
      }catch{this.stop(s,'Kiku microphone transport failed.');}
    };
    s.clock=setTimeout(tick,Math.max(0,nextTick-performance.now()));
  }
  // Pause the S2S audio bridge while keeping the Discord connection alive.
  // The caller supplies the actual unload operation; the session switch lock
  // stays held until it finishes so a concurrent model switch cannot race it.
  async pauseModel(unload){
    const s=this.lease.current;
    ensure(s&&!s.closed&&!s.setupPending,'No ready live call is active.');
    ensure(s.pipeline==='semi-full-duplex','The cascade does not use a Haru audio bridge.');
    ensure(!s.swapping,'A model switch is already in progress.');
    ensure(typeof unload==='function','No unload operation was provided.');
    s.swapping=true;
    try{
      clearTimeout(s.clock);s.clock=null;
      s.output?.clear();
      for(const mic of s.mics.values())mic.input?.clear();
      const old=s.bridge;s.bridge=null;
      s.modelPaused=true;s.state='AI paused · call connected';
      if(old){
        // The bridge is no longer the active source; late stream errors must
        // not tear down the still-connected Discord call.
        try{old.removeAllListeners?.();old.stdin?.removeAllListeners?.();old.stdout?.removeAllListeners?.();old.stderr?.removeAllListeners?.();}catch{}
        old.on?.('error',()=>{});old.stdin?.on?.('error',()=>{});old.stdout?.on?.('error',()=>{});old.stderr?.on?.('error',()=>{});
        try{old.stdin?.end();}catch{}
        if(old.finished && typeof old.finished.then==='function'){
          // speech.cpp exposes an in-process bridge, not an OS child. Cancel
          // it here; the unload callback stops its underlying model worker.
          try{old.kill();}catch(e){throw e;}
        }else if(old.exitCode===null&&old.signalCode===null){
          await new Promise((ok,bad)=>{
            let done=false;
            const finish=(error)=>{if(done)return;done=true;clearTimeout(timer);old.off('exit',onExit);error?bad(error):ok();};
            const onExit=()=>finish();
            const timer=setTimeout(()=>finish(new UserError('Audio bridge did not stop; model was not unloaded.')),2000);
            old.once('exit',onExit);
            try{old.kill('SIGTERM');}catch(e){finish(e);}
          });
        }
      }
      await unload();
      if(!s.closed)s.state='Model unloaded · call connected';
      return {paused:true};
    }finally{s.swapping=false;}
  }
  // Swap the model under an active call: the Discord connection, player and
  // microphone stay up while the backend restarts and the audio session is
  // reopened, so a model change or GPU-pressure downgrade never ends the call.
  async swapModel(id,{onProgress,auto=false}={}){
    const s=this.lease.current;
    ensure(s&&!s.closed&&!s.setupPending,'No live call is active.');
    ensure(!this.cascadeActive,'The cascade pipeline does not use the Haru speech model. Switch the voice architecture to semi-full-duplex first.');
    ensure(!s.swapping,'A model switch is already in progress.');
    ensure(typeof this.activateModel==='function','Model switching is not connected to this runtime.');
    s.swapping=true;
    const previous=s.state;
    s.state='Switching model';
    const retire=()=>{
      const old=s.bridge;s.bridge=null;
      try{old?.stdin?.end();}catch{}
      try{old?.kill?.();}catch{}
      s.output?.clear();
      for(const mic of s.mics.values())mic.input?.clear();
    };
    try{
      clearTimeout(s.clock);s.clock=null;
      retire();
      const result=await this.activateModel(id,{onProgress,auto,reason:'live call'});
      ensure(!s.closed,'Call ended during the model switch.');
      await this.openBridge(s,s.args);
      ensure(!s.closed,'Call ended during the model switch.');
      try{if(!s.pausedRoles?.has('asr')&&this.asr?.resume?.()===false)this.log('[ASR] Could not resume transcription.');}catch{this.log('[ASR] Could not resume transcription.');}
      for(const mic of s.mics.values())mic.input?.clear();
      this.startClock(s);
      s.state=s.modelPaused?'Listening and speaking':previous;
      s.modelPaused=false;
      s.modelId=result?.model?.id??id;
      this.log('[Live] Model switched during the call: '+(result?.model?.label??id));
      return {...(result??{}),changed:true,live:true};
    }catch(e){
      this.log('[Live] Model switch failed: '+(e?.message??e));
      // The manager rolls back on failure; reopen the call on the loaded backend.
      if(!s.closed)retire();
      if(!s.closed&&!s.modelPaused){
        try{
          await this.openBridge(s,s.args);
          ensure(!s.closed,'Call ended during recovery.');
          for(const mic of s.mics.values())mic.input?.clear();
          this.startClock(s);
          s.state=previous;
        }catch{
          if(!s.closed){
            retire();
            s.modelPaused=true;
            s.state='AI paused · call connected';
            throw new UserError('Could not reopen the speech model. The call is connected. Load a speech model to resume.');
          }
        }
      } else if (!s.closed) { s.state='Model unloaded · call connected'; }
      throw e;
    }finally{s.swapping=false;}
  }
  handshake(s){return new Promise((resolve,reject)=>{
    const bridge=s.openingBridge=s.bridge;
    let buffer='',settled=false;
    const finish=e=>{if(settled)return;settled=true;clearTimeout(timer);s.openingBridge=null;s.cancelHandshake=null;e?reject(e):resolve();};
    const timer=setTimeout(()=>{finish(new UserError('Kiku did not open the live audio session. Check the model console.'));},45000);
    s.cancelHandshake=()=>finish(new UserError('Live audio session ended.'));
    const fail=reason=>{
      if(s.closed||s.bridge!==bridge)return;
      if(!settled)finish(new UserError(reason));
      else this.stop(s,reason);
    };
    bridge.on('error',()=>fail('Could not launch the Kiku audio bridge.'));
    bridge.once('exit',()=>fail('Kiku closed the live audio session.'));
    bridge.stderr.on('data',chunk=>{
      if(s.closed||s.bridge!==bridge)return;
      buffer+=chunk.toString('utf8');
      if(buffer.length>16384)buffer=buffer.slice(-4096);
      let end;
      while((end=buffer.indexOf('\n'))!==-1){
        const line=buffer.slice(0,end).trim();
        buffer=buffer.slice(end+1);
        if(line==='HARU_LIVE_READY')finish();
        else if(line.startsWith('HARU_LIVE_ERROR')){fail('Kiku live audio bridge reported an error.');return;}
      }
    });
  });}
  stop(s,reason){
    if(s.stopPromise)return s.stopPromise;
    s.closed=true;s.state='Disconnecting';
    if(s.onSpeaking)s.connection?.receiver?.speaking?.off?.('start',s.onSpeaking);
    s.audioPipe?.close();
    this.cascade?.avatar?.reset();
    s.setupAbort?.abort();
    if(s.brainVoiceStarted){s.brainVoiceStarted=false;try{this.notifyBrain?.({voiceBusy:false,callEnded:true});}catch{}}
    // Set promise before disposing event emitters to avoid recursive teardown.
    s.stopPromise=Promise.resolve().then(async()=>{
      if(this.cascade?.endSession){try{this.cascade.endSession();}catch{}}
      clearTimeout(s.clock);clearInterval(s.metrics);s.cancelHandshake?.();
      const participants=[...s.mics.keys()];
      for(const user of participants)this.detachMic(s,user);try{s.playout?.destroy();}catch{}try{s.player?.stop(true);}catch{}
      try{s.connection?.destroy();}catch{}
      try{s.encoder?.delete();}catch{}s.output?.clear();
      const p=s.bridge;if(p){try{p.stdin.end();}catch{}if(p.exitCode===null&&p.signalCode===null){await new Promise(ok=>{let done=false;const finish=()=>{if(done)return;done=true;clearTimeout(t);p.off('exit',finish);ok();};const t=setTimeout(()=>{try{p.kill('SIGKILL');}catch{}finish();},1500);p.once('exit',finish);try{p.kill('SIGTERM');}catch{finish();}});}}
      this.log('[Live] '+reason);
    }).finally(()=>{if(!s.setupPending)this.lease.release(s);});
    return s.stopPromise;
  }
  async shutdown(){this.closing=true;this.client.off('voiceStateUpdate',this.onVoiceState);if(this.lease.current)await this.stop(this.lease.current,'Bot shutting down.');try{this.asr?.close?.();}catch{}}
}
