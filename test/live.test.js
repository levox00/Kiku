import {test} from 'node:test';
import assert from 'node:assert/strict';
import {EventEmitter} from 'node:events';
import {PassThrough} from 'node:stream';
import {setTimeout as delay} from 'node:timers/promises';
import {downsample,upsample,PcmQueue,FRAME_BYTES,SILENCE,mixFrames,trackParticipation,createVoicePlayout} from '../src/live-audio.js';
import {LiveCalls,LiveLease,soloChannel,mayStop,liveProfile,liveCommands,isLiveCommand} from '../src/live.js';
const v2text=(p)=>p?.content??(Array.isArray(p?.components)?p.components.map((x)=>x?.content??(Array.isArray(x?.components)?x.components.map((y)=>y?.content??'').join('\n'):'')).join('\n'):'');
const mono=(v,n=FRAME_BYTES/2)=>{const b=Buffer.alloc(n*2);for(let i=0;i<n;i++)b.writeInt16LE(v,i*2);return b;};
test('mono 24k / stereo 48k conversions maintain 20ms and signed amplitudes',()=>{for(const v of [-32768,-22000,0,12000,32767]){const pcm=mono(v);const stereo=upsample(pcm);assert.equal(stereo.length,3840);assert.deepEqual(downsample(stereo),pcm);}assert.throws(()=>downsample(Buffer.alloc(6)));assert.throws(()=>upsample(Buffer.alloc(3)));});
test('downsampling averages both channels and samples; interpolation avoids a step',()=>{const a=Buffer.alloc(8);[100,-100,300,100].forEach((v,i)=>a.writeInt16LE(v,i*2));assert.equal(downsample(a).readInt16LE(),100);const b=Buffer.alloc(4);b.writeInt16LE(-100,0);b.writeInt16LE(100,2);assert.equal(upsample(b).readInt16LE(4),0);});
test('jitter queue emits silence until prebuffered, preserves partial chunks, and caps lag',()=>{const q=new PcmQueue({maxFrames:3,prebuffer:2});q.push(mono(100,240));assert.deepEqual(q.take(),SILENCE);q.push(mono(100,240));q.push(mono(200));assert.deepEqual(q.take(),mono(100));assert.deepEqual(q.take(),mono(200));assert.deepEqual(q.take(),SILENCE);for(let i=1;i<=5;i++)q.push(mono(i));assert.equal(q.dropped,2);assert.equal(q.take().readInt16LE(),3);assert.equal(q.take().readInt16LE(),4);assert.equal(q.take().readInt16LE(),5);q.clear();assert.deepEqual(q.take(),SILENCE);});

test('playback distinguishes quiet output, digital silence, gaps and full scale without changing samples', () => {
  const output=new PcmQueue(), audio={firstAt:0,underrunFrames:0};
  const session={output,audio,encoder:{encode:frame=>frame}};
  const playout=createVoicePlayout(session,error=>assert.fail(error));
  for(const sample of [0,42,38]){
    output.push(mono(sample));
    assert.deepEqual(playout.read(),upsample(mono(sample)));
    assert.equal(audio.firstAt,0);
  }
  assert.deepEqual(playout.read(),upsample(SILENCE));
  for(const sample of [40,-32768,32767,800]){
    output.push(mono(sample));
    assert.deepEqual(playout.read(),upsample(mono(sample)));
  }
  const stats=output.outputStats();
  assert.equal(stats.quietNonzeroFrames,3);
  assert.equal(stats.longestQuietMs,40);
  assert.equal(stats.zeroFrames,1);
  assert.equal(stats.fullScaleFrames,2);
  assert.equal(stats.underruns,1);
  assert.equal(audio.pulls,8);
  assert.ok(audio.firstAt>0);
  playout.destroy();
});

test('a finished reply emits its partial final Opus frame and empties the queue', () => {
  const queue = new PcmQueue({maxFrames:3,prebuffer:2});
  const tail = mono(200, 120);
  let heard = 0;
  queue.push(tail, {onPlay: () => heard++, audible:true});
  assert.equal(queue.takeFrame().kind, 'prefill');
  queue.finish();
  assert.deepEqual(queue.takeFrame().frame, Buffer.concat([tail, Buffer.alloc(FRAME_BYTES-tail.length)]));
  assert.equal(heard, 1);
  assert.equal(queue.buffer.length, 0);
  assert.equal(queue.takeFrame().kind, 'prefill');
  assert.equal(queue.underruns, 0);
  queue.push(mono(300));
  assert.equal(queue.takeFrame().kind, 'prefill');
});

test('audible playout timing skips initial silent frames and fires once', () => {
  const queue = new PcmQueue();
  let marks = 0;
  queue.push(SILENCE,{audible:true,onPlay:()=>marks++});
  queue.push(mono(200));
  queue.push(mono(200));
  queue.takeFrame();
  assert.equal(marks,0);
  queue.takeFrame();
  queue.takeFrame();
  assert.equal(marks,1);
});

test('playout markers follow their own PCM through buffering, dropping and clear',()=>{
  const q=new PcmQueue({maxFrames:3,prebuffer:2}),seen=[];
  q.push(mono(1));q.push(mono(2),{onPlay:()=>seen.push('second')});
  assert.deepEqual(seen,[]);q.takeFrame();assert.deepEqual(seen,[]);q.takeFrame();assert.deepEqual(seen,['second']);
  q.clear();q.push(mono(3),{onPlay:()=>seen.push('cleared')});q.clear();
  q.push(mono(4),{onPlay:()=>seen.push('dropped')});q.push(Buffer.alloc(FRAME_BYTES*3,1));
  q.takeFrame();assert.deepEqual(seen,['second']);
});
test('live command names unique, join has no arguments and describes microphone processing',()=>{assert.equal(new Set(liveCommands.map(x=>x.name)).size,3);assert.equal(liveCommands[0].options,undefined);assert.match(liveCommands[0].description,/microphone is processed live/);assert.equal(isLiveCommand({isChatInputCommand:()=>true,commandName:'join'}),true);assert.equal(isLiveCommand({isChatInputCommand:()=>true,commandName:'voice'}),false);});
test('one global lease and release cannot evict a newer session',()=>{const l=new LiveLease(),a=l.begin('1','2','3');assert.throws(()=>l.begin('1','4','3'));l.release(a);const b=l.begin('1','2','3');l.release(a);assert.equal(l.current,b);l.release(b);assert.equal(l.current,null);});
test('brain receives exactly one start and end update for an established call',async t=>{
  const f=fixture(t),states=[];f.calls.notifyBrain=state=>states.push(state);
  const s=await f.calls.start(f.i);await f.calls.stop(s,'test');await f.calls.stop(s,'again');
  assert.deepEqual(states,[{voiceBusy:true,callEnded:false,rememberRequested:false},{voiceBusy:false,callEnded:true}]);
});
test('a failed connection does not announce a call to the brain',async t=>{
  const f=fixture(t),states=[];f.calls.notifyBrain=state=>states.push(state);
  f.calls.voice.entersState=async()=>{throw new Error('test');};
  await assert.rejects(f.calls.start(f.i));assert.deepEqual(states,[]);
});
test('active time includes conversational pauses, excludes silence and gaps over a minute',()=>{
  const mic={};
  trackParticipation(mic,SILENCE,0);
  assert.deepEqual(mic,{});
  trackParticipation(mic,mono(1000),10000);
  trackParticipation(mic,mono(1000),40000);
  trackParticipation(mic,SILENCE,80000);
  trackParticipation(mic,mono(1000),100001);
  assert.equal(mic.activeMs,30040);
});
test('each guest earns their own time once, even when leaving early or resetting in the call',async t=>{
  const f=fixture(t),records=[];
  f.calls.studio.noteSession=(...args)=>records.push(args);
  const s=await f.calls.start(f.i,{group:true});
  const owner=s.mics.get('20');
  f.mic.write(upsample(mono(1000)));
  assert.equal(owner.activeMs,20);
  owner.activeMs=90000;
  f.ch.members.set('21',{});
  f.calls.attachMic(s,'21');
  const guest=s.mics.get('21');
  guest.activeMs=61000;
  f.calls.resetParticipation('11','22');
  f.calls.detachMic(s,'21');
  f.calls.detachMic(s,'21');
  assert.deepEqual(records,[['10','21',61]]);
  f.calls.resetParticipation('11','20');
  assert.equal(owner.lastVoiceMs,undefined);
  assert.equal(owner.activeMs,0);
  f.calls.attachMic(s,'21');
  owner.activeMs=10000;
  await f.calls.stop(s,'test');
  assert.deepEqual(records,[['10','21',61],['10','20',10]]);
});
test('a microphone outside the listening filter earns no friendship time',async t=>{
  const f=fixture(t,{canListen:()=>false});
  const s=await f.calls.start(f.i);
  f.mic.write(upsample(mono(1000)));
  assert.equal(s.mics.get('20').activeMs,undefined);
  await f.calls.stop(s,'test');
});
test('voice packets carry locally captured UTC and monotonic times into ASR',async t=>{
  const received=[];const asr={tap:(...args)=>received.push(args),resume:()=>true,detach:()=>{}};
  const f=fixture(t,{asr});const s=await f.calls.start(f.i);const before=Date.now();
  f.mic.write(upsample(mono(1111)));await delay(5);
  assert.equal(received.length,1);const capture=received[0][3];
  assert.ok(capture.utcMs>=before&&capture.utcMs<=Date.now());assert.ok(Number.isFinite(capture.monotonicMs));
  await f.calls.stop(s,'test');
});
test('private call access checks reject another participant, foreign guild and unrelated stop request',()=>{const ch={members:new Map([['owner',{}],['bot',{}]])};assert.ok(soloChannel(ch,'owner','bot'));ch.members.set('other',{});assert.equal(soloChannel(ch,'owner','bot'),false);assert.equal(soloChannel({members:new Map()},'owner','bot'),false);const s={guildId:'g',owner:'owner'};assert.ok(mayStop(s,{guildId:'g',user:{id:'owner'}},()=>false));assert.equal(mayStop(s,{guildId:'g',user:{id:'other'}},()=>false),false);assert.equal(mayStop(s,{guildId:'other',user:{id:'owner'}},()=>true),false);});
const snap=()=>({character:{name:'Miku',language:'de'},voice:{name:'Voice',reference:'a.wav',consent:{confirmed:true}},reference:Buffer.from('voice'),preferences:{mode:'hybrid',stable:{humor:'dry'}},memories:[{content:'private memory'}]});
test('live profile names the caller in a private call and never leaks the name into a group call',()=>{
  const s=snap();
  const p=liveProfile(s,false,'mikuudes');
  assert.equal(p.card.otherName,'mikuudes');
  assert.equal(s.character.otherName,undefined);
  const kept=liveProfile({...s,character:{...s.character,otherName:'given'}},false,'mikuudes');
  assert.equal(kept.card.otherName,'given');
  const g=liveProfile({...s,character:{...s.character,otherName:'private'}},true,'mikuudes');
  assert.equal(g.card.otherName,'');
});
test('live profile uses active character and voice independently and excludes memories',()=>{const s=snap(),p=liveProfile(s);assert.equal(p.card.name,'Miku');assert.equal(p.voice.name,'Voice');assert.equal(p.personality.stable.humor,'dry');assert.equal(p.memories,undefined);assert.throws(()=>liveProfile({...s,voice:null}),/No active voice/);assert.throws(()=>liveProfile({...s,voice:{reference:'a.wav'}}),/No active voice/);});
function fixture(t,{snapshot=snap(),sessionWait,previewBusy=()=>false,autoHandshake=true,directWorker=false,activateModel,asr,cascade,canListen,onConsent}={}){
  const client=new EventEmitter();client.user={id:'99'};
  const ch={id:'30',members:new Map([['20',{}]])};
  const mic=new PassThrough({objectMode:true});const microphones=new Map();const conn=new EventEmitter();conn.receiver={subscribe(id){assert.ok(ch.members.has(id));assert.notEqual(id,'99');const stream=id==='20'&&!microphones.has(id)?mic:new PassThrough({objectMode:true});microphones.set(id,stream);return stream;}};conn.subscribe=()=>true;conn.destroy=()=>{conn.destroyed=true;conn.emit('destroyed');};
  const player=new EventEmitter();player.play=r=>player.resource=r;player.stop=()=>{player.stopped=true;};
  let joinOpts,received=[],sessionArgs,child;
  const voice={joinVoiceChannel(o){joinOpts=o;return conn;},VoiceConnectionStatus:{Ready:'ready',Disconnected:'disconnected',Destroyed:'destroyed'},entersState:async()=>{},EndBehaviorType:{Manual:0},createAudioPlayer:()=>player,createAudioResource:(stream,options)=>({stream,options}),StreamType:{Opus:'opus'},AudioPlayerStatus:{Idle:'idle'}};
  class Opus {static Application={VOIP:2048};setBitrate(){} decode(packet){return packet;}encode(pcm,size){assert.equal(size,960);assert.equal(pcm.length,3840);return pcm;}delete(){this.deleted=true;}}
  const studio={store:{bootstrap:()=>{},prefs:()=>({autoMemory:false})},sessionInputs:async()=>snapshot,haru:{ready:async()=>({ready:true}),session:async args=>{sessionArgs=args;if(sessionWait)await sessionWait;return directWorker?{bridge:spawnImpl()}:{webSocket:'ws://127.0.0.1:8998/api/chat?session_id=test'};}}};
  const spawnImpl=()=>{child=new EventEmitter();Object.assign(child,{stdin:new PassThrough(),stdout:new PassThrough(),stderr:new PassThrough(),exitCode:null,signalCode:null});child.stdin.on('data',v=>received.push(Buffer.from(v)));child.kill=()=>{if(child.exitCode===null){child.exitCode=0;child.emit('exit',0);}};if(autoHandshake)setImmediate(()=>child.stderr.write('HARU_LIVE_READY\n'));return child;};
  const calls=new LiveCalls({client,studio,voice,OpusScript:Opus,python:'python',previewBusy,channelFor:()=>ch,spawnImpl,...(activateModel?{activateModel}:{}),...(asr?{asr}:{}),...(cascade?{cascade}:{}),...(canListen?{canListen}:{}),...(onConsent?{onConsent}:{}),log:()=>{}});t.after(()=>calls.shutdown());
  const i={guildId:'10',guild:{voiceAdapterCreator:()=>{}},user:{id:'20'},isChatInputCommand:()=>true,commandName:'join',deferReply:async()=>{},editReply:async v=>{i.response=v;}};
  return {calls,client,ch,mic,microphones,conn,player,i,received,get child(){return child;},get sessionArgs(){return sessionArgs;},get joinOpts(){return joinOpts;}};
}
test('simulated join streams mic and silence to Haru, streams Haru audio back, and leaves',async t=>{const f=fixture(t);const s=await f.calls.start(f.i);assert.equal(s.state,'Listening and speaking');assert.equal(f.joinOpts.selfDeaf,false);assert.equal(f.sessionArgs.card.name,'Miku');assert.equal(f.sessionArgs.voice.name,'Voice');assert.equal(f.player.resource.options.inputType,'opus');f.mic.write(upsample(mono(1111)));f.mic.write(upsample(mono(2222)));f.child.stdout.write(mono(3333,480*9));await delay(100);assert.ok(f.received.some(b=>b.readInt16LE()===1111));assert.ok(f.received.some(b=>b.readInt16LE()===2222));assert.ok(f.received.some(b=>b.equals(SILENCE)));const packet=f.player.resource.stream.read();assert.equal(packet.readInt16LE(),3333);await f.calls.stop(s,'test');assert.equal(f.conn.destroyed,true);assert.equal(f.player.stopped,true);assert.equal(f.calls.busy,false);const count=f.received.length;await delay(50);assert.equal(f.received.length,count);});
test('voice rule notices appear before subscribing, after joining and in call status only with transcription',async t=>{
  const asr={enabled:true};
  const f=fixture(t,{asr});
  f.calls.moderation={notice:id=>id==='10'?'Voice moderation is in preview.':''};
  const notices=[];
  await f.calls.handle({...f.i,editReply:async response=>notices.push(v2text(response))});
  assert.equal(notices.length,2);
  for(const notice of notices)assert.match(notice,/Voice moderation is in preview/);
  await f.calls.handle({...f.i,commandName:'callstatus'});
  assert.match(v2text(f.i.response),/Voice moderation is in preview/);
  asr.enabled=false;
  await f.calls.handle({...f.i,commandName:'callstatus'});
  assert.doesNotMatch(v2text(f.i.response),/Voice moderation/);
});
test('another participant joins: stop immediately and release lease',async t=>{const f=fixture(t);const s=await f.calls.start(f.i);f.client.emit('voiceStateUpdate',{channelId:null},{guild:{id:'10'},id:'21',channelId:'30'});await s.stopPromise;assert.equal(f.calls.busy,false);assert.equal(f.conn.destroyed,true);});
test('native ASR allows only the targeted caller in a populated room and explains the group alternative',async t=>{
  const consent=[];
  const f=fixture(t,{asr:{backend:'nemotron-stream',enabled:true},cascade:{enabled:true},
    canListen:id=>id==='20',onConsent:value=>consent.push(value.userId)});
  f.ch.members.set('21',{});
  const messages=[];
  await f.calls.handle({...f.i,editReply:async v=>messages.push(v2text(v))});
  const s=f.calls.lease.current;
  assert.ok(s.group);
  assert.deepEqual([...f.microphones.keys()],['20']);
  assert.equal(messages.length,2);
  for(const text of messages)assert.match(text,/Nemotron.*Parakeet/);
  const guest=f.calls.status('10','21');
  assert.equal(guest.canJoin,false);
  assert.match(guest.conversation,/Nemotron.*Parakeet/);
  const replies=[];
  await f.calls.handle({...f.i,user:{id:'21'},editReply:async v=>replies.push(v2text(v))});
  assert.equal(replies.length,1);
  assert.match(replies[0],/Nemotron.*Parakeet/);
  assert.deepEqual(consent,['20']);
  assert.deepEqual([...s.mics.keys()],['20']);
  assert.equal(f.microphones.has('21'),false);
  assert.equal(f.calls.lease.current,s);
});
test('native ASR never converts a private session into a group session on room change',async t=>{
  const f=fixture(t,{asr:{backend:'nemotron-stream',enabled:true},cascade:{enabled:true}});
  const s=await f.calls.start(f.i);
  f.ch.members.set('21',{});
  f.client.emit('voiceStateUpdate',{channelId:null},{guild:{id:'10'},id:'21',channelId:'30'});
  await s.stopPromise;
  assert.equal(f.calls.busy,false);
  assert.equal(f.microphones.has('21'),false);
});
test('a disabled native ASR side channel does not block duplex guests, activation is rechecked after notice',async t=>{
  const asr={backend:'nemotron-stream',enabled:false};
  const f=fixture(t,{asr});
  f.ch.members.set('21',{});
  await f.calls.handle(f.i);
  const s=f.calls.lease.current;
  const guest={...f.i,user:{id:'21'}};
  assert.equal(f.calls.status('10','21').canJoin,true);
  await assert.rejects(f.calls.join(guest,async()=>{asr.enabled=true;}),/Nemotron.*Parakeet/);
  assert.equal(f.microphones.has('21'),false);
  asr.enabled=false;
  await f.calls.join(guest,async()=>{});
  assert.deepEqual([...s.mics.keys()],['20','21']);
  const tapped=[];
  asr.tap=id=>tapped.push(id);
  asr.enabled=true;
  f.microphones.get('21').write(upsample(mono(1000)));
  f.mic.write(upsample(mono(2000)));
  assert.deepEqual(tapped,['20']);
});
test('voice upload missing or preview busy rejects join without starting a bridge',async t=>{const f=fixture(t,{snapshot:{...snap(),voice:null}});await assert.rejects(f.calls.start(f.i),/No active voice/);assert.equal(f.calls.busy,false);assert.equal(f.child,undefined);const g=fixture(t,{previewBusy:()=>true});await assert.rejects(g.calls.start(g.i),/busy/);assert.equal(g.child,undefined);});
test('parameter-free join sends notice before subscribing, duplicate join is harmless, owner-bound leave',async t=>{const f=fixture(t);const messages=[];await f.calls.handle({...f.i,editReply:async v=>{if(!messages.length)assert.equal(f.microphones.size,0);messages.push(v2text(v));}});assert.match(messages[0],/microphone is processed live/);assert.match(messages[1],/connected/);const s=f.calls.lease.current;assert.equal(s.limit,undefined);await f.calls.handle(f.i);assert.match(v2text(f.i.response),/already talking/);assert.equal(f.calls.lease.current,s);await f.calls.handle({...f.i,commandName:'leave',user:{id:'21'},editReply:async v=>{assert.match(v2text(v),/Only the caller/);}});assert.equal(f.calls.lease.current,s);await f.calls.handle({...f.i,commandName:'leave'});assert.equal(f.calls.busy,false);});
test('cancellation while Haru session creation pending holds lease until setup unwinds',async t=>{let release;const waiting=new Promise(r=>release=r);const f=fixture(t,{sessionWait:waiting});const pending=f.calls.start(f.i);pending.catch(()=>{});for(let i=0;i<20&&!f.sessionArgs;i++)await delay(5);assert.ok(f.sessionArgs);const s=f.calls.lease.current;await f.calls.stop(s,'cancel');assert.equal(f.calls.busy,true);await assert.rejects(f.calls.start(f.i),/busy/);release();await assert.rejects(pending,/cancelled/);assert.equal(f.calls.busy,false);assert.equal(f.child,undefined);});
test('leaving during cascade setup aborts both recognizer and dialog preparation', async t=>{
  const f=fixture(t,{cascade:{enabled:true}});
  const entered=Promise.withResolvers();
  let recognizer;
  f.calls.asr={prewarmCohere:(id,signal)=>{recognizer={id,signal};}};
  f.calls.ensureCascadeModels=async({signal})=>{
    entered.resolve(signal);
    await new Promise(resolve=>signal.addEventListener('abort',resolve,{once:true}));
  };
  const pending=f.calls.start(f.i);
  const signal=await Promise.race([entered.promise,pending.then(()=>assert.fail('The call joined before prewarm was cancelled.'))]);
  assert.deepEqual(recognizer,{id:f.i.user.id,signal});
  assert.equal(f.microphones.size,0);
  await f.calls.stop(f.calls.lease.current,'cancel');
  await assert.rejects(pending,/cancelled/i);
  assert.equal(signal.aborted,true);
  assert.equal(f.calls.busy,false);
  assert.equal(f.joinOpts,undefined);
});

test('bridge failure before handshake does not report a connected call',async t=>{const f=fixture(t,{autoHandshake:false});const pending=f.calls.start(f.i);pending.catch(()=>{});for(let i=0;i<20&&!f.child;i++)await delay(5);assert.ok(f.child);f.child.stderr.write('HARU_LIVE_ERROR RuntimeError\n');await assert.rejects(pending,/reported an error/);assert.equal(f.calls.busy,false);assert.equal(f.conn.destroyed,true);});

test('live commands reply as Components V2 without legacy content or embeds',async t=>{const f=fixture(t);let flags;const i={...f.i,commandName:'callstatus',deferReply:async o=>{flags=o.flags;},editReply:async v=>{i.response=v;}};await f.calls.handle(i);assert.equal(flags,64);assert.equal(i.response.flags,32768);assert.equal(i.response.components[0].type,17);assert.equal(i.response.content,undefined);assert.equal(i.response.embeds,undefined);assert.match(v2text(i.response),/Live call/);const g=fixture(t);const notices=[];await g.calls.handle({...g.i,editReply:async v=>{notices.push(v);}});assert.equal(notices[0].components[0].type,17);assert.match(v2text(notices[0]),/microphone is processed live/);assert.equal(notices[0].embeds,undefined);});
test('a zombie lease is cleaned up instead of blocking /join',async t=>{
  const f=fixture(t);
  const old=await f.calls.start(f.i);
  // Discord says the bot is no longer in the leased channel: the lease is stale.
  f.i.guild.voiceStates={cache:new Map([['99',{channelId:'31'}]])};
  const notices=[];
  await f.calls.handle({...f.i,editReply:async v=>notices.push(v2text(v))});
  assert.equal(old.closed,true);
  assert.notEqual(f.calls.lease.current,old);
  assert.equal(f.calls.busy,true);
  assert.doesNotMatch(notices.join('\n'),/another call/i);
  assert.match(notices.join('\n'),/Kiku is connected/);
});
test('the owner moving to another voice channel restarts the call',async t=>{
  const f=fixture(t);
  const old=await f.calls.start(f.i);
  f.calls.channelFor=()=>({id:'31',members:new Map([['20',{}]])});
  const notices=[];
  await f.calls.handle({...f.i,editReply:async v=>notices.push(v2text(v))});
  assert.equal(old.closed,true);
  assert.notEqual(f.calls.lease.current,old);
  assert.match(notices.join('\n'),/Kiku is connected/);
});
test('a guest in another channel sees the active channel instead of a vague busy message',async t=>{
  const f=fixture(t);
  await f.calls.start(f.i);
  f.calls.channelFor=()=>({id:'31',members:new Map([['21',{}]])});
  const notices=[];
  await f.calls.handle({...f.i,user:{id:'21'},editReply:async v=>notices.push(v2text(v))});
  assert.match(notices.at(-1),/<#30>/);
  assert.match(notices.at(-1),/\/leave/);
  assert.equal(f.calls.busy,true);
});
test('a failed voice connection is reported clearly and releases the lease',async t=>{
  const f=fixture(t);
  f.calls.voice.entersState=async()=>{throw new Error('The operation was aborted');};
  const notices=[];
  await f.calls.handle({...f.i,editReply:async v=>notices.push(v2text(v))});
  assert.match(notices.at(-1),/Could not connect to the voice channel/);
  assert.equal(f.calls.busy,false);
});
test('a server-muted bot stays in the call so it can be unmuted',async t=>{
  const f=fixture(t);
  f.i.guild.voiceStates={cache:new Map([['99',{channelId:'30',serverMute:true,serverDeaf:false}]])};
  const notices=[];
  await f.calls.handle({...f.i,editReply:async v=>notices.push(v2text(v))});
  assert.equal(f.calls.busy,true);
  assert.match(notices.at(-1),/server-muted/);
  assert.match(notices.at(-1),/unmute/i);
});
test('a server-deafened bot stays in the call so it can be undeafened',async t=>{
  const f=fixture(t);
  f.i.guild.voiceStates={cache:new Map([['99',{channelId:'30',serverMute:false,serverDeaf:true}]])};
  const notices=[];
  await f.calls.handle({...f.i,editReply:async v=>notices.push(v2text(v))});
  assert.equal(f.calls.busy,true);
  assert.match(notices.at(-1),/server-deafened/);
  assert.match(notices.at(-1),/undeafen/i);
});
test('a live model switch keeps the call up and reopens the audio session',async t=>{
  const switched=[];const f=fixture(t,{activateModel:async(id,opts)=>{switched.push([id,opts.reason]);return {changed:true,model:{id,label:'Haru Q6'}};}});
  const s=await f.calls.start(f.i);const old=f.child;
  const r=await f.calls.swapModel('haru-q6');
  assert.deepEqual(switched,[['haru-q6','live call']]);
  assert.equal(r.live,true);
  assert.equal(f.calls.lease.current,s);
  assert.equal(f.conn.destroyed,undefined);
  assert.notEqual(f.child,old);
  assert.equal(s.state,'Listening and speaking');
  f.child.stdout.write(mono(4444,480*9));await delay(60);
  assert.ok(f.player.resource.stream.read());
  await f.calls.stop(s,'test');
  assert.equal(f.calls.busy,false);
});
test('a call cannot start while model unload is still running',async t=>{
  const f=fixture(t);f.calls.unloadBusy=()=>true;
  await assert.rejects(f.calls.start(f.i),/unloading/);
  assert.equal(f.calls.busy,false);assert.equal(f.child,undefined);
});
test('a cascade call does not silently start without speech recognition after unload',async t=>{
  const f=fixture(t,{snapshot:{...snap(),voice:null},cascade:{enabled:true},asr:{resume:()=>false,detach:()=>{}}});
  await assert.rejects(f.calls.start(f.i),/Speech recognition is still stopping/);
  assert.equal(f.calls.busy,false);assert.equal(f.conn.destroyed,true);
});
test('unloading S2S pauses the model without leaving and a later switch resumes it',async t=>{
  const f=fixture(t,{activateModel:async id=>({changed:true,model:{id}})});
  const s=await f.calls.start(f.i),old=f.child;
  let unloaded=false;
  await f.calls.pauseModel(async()=>{assert.equal(s.swapping,true);assert.equal(old.exitCode,0);unloaded=true;});
  assert.equal(unloaded,true);assert.equal(s.modelPaused,true);assert.equal(s.bridge,null);
  assert.equal(f.conn.destroyed,undefined);assert.equal(f.calls.status().inCall,true);
  const result=await f.calls.swapModel('haru-q6');
  assert.equal(result.live,true);assert.equal(s.modelPaused,false);assert.equal(s.state,'Listening and speaking');
  assert.notEqual(f.child,old);assert.equal(f.conn.destroyed,undefined);
  await f.calls.stop(s,'test');
});
test('a failed model reload keeps the paused call connected',async t=>{
  const f=fixture(t,{activateModel:async()=>{throw new Error('load failed');}});
  const s=await f.calls.start(f.i);
  await f.calls.pauseModel(async()=>{});
  await assert.rejects(f.calls.swapModel('haru-q6'),/load failed/);
  assert.equal(s.modelPaused,true);assert.equal(s.closed,false);assert.equal(f.conn.destroyed,undefined);
  assert.equal(s.state,'Model unloaded · call connected');
  await f.calls.stop(s,'test');
});
test('a virtual speech worker bridge is cancelled before the worker unload',async t=>{
  const f=fixture(t),s=await f.calls.start(f.i),old=f.child;
  let cancelled=false,unloaded=false;
  old.finished=new Promise(()=>{});old.kill=()=>{cancelled=true;};
  await f.calls.pauseModel(async()=>{assert.equal(cancelled,true);unloaded=true;});
  assert.equal(unloaded,true);assert.equal(s.closed,false);assert.equal(f.conn.destroyed,undefined);
  await f.calls.stop(s,'test');
});
test('a failed live switch reopens the call on the rolled back model',async t=>{
  let fail=true;const f=fixture(t,{activateModel:async()=>{if(fail)throw new Error('switch failed');return {changed:true,model:{id:'haru-q8'}};}});
  const s=await f.calls.start(f.i);
  await assert.rejects(f.calls.swapModel('haru-q6'),/switch failed/);
  assert.equal(f.calls.lease.current,s);
  assert.equal(s.closed,false);
  assert.equal(s.state,'Listening and speaking');
  fail=false;
  const ok=await f.calls.swapModel('haru-q6');
  assert.equal(ok.changed,true);
  await f.calls.stop(s,'test');
});
test('failed speech handshakes leave the same call connected and allow a fresh load',async t=>{
  const f=fixture(t,{activateModel:async id=>({model:{id}})});
  const s=await f.calls.start(f.i);
  const original=f.calls.spawnImpl;
  f.calls.spawnImpl=(...args)=>{
    const child=original(...args);
    queueMicrotask(()=>child.stderr.write('HARU_LIVE_ERROR RuntimeError\n'));
    return child;
  };
  await assert.rejects(f.calls.swapModel('haru-q6'),/call is connected/i);
  assert.equal(f.conn.destroyed,undefined);
  assert.equal(s.closed,false);
  assert.equal(s.modelPaused,true);
  assert.equal(s.bridge,null);
  const failed=f.child;
  f.calls.spawnImpl=original;
  await f.calls.swapModel('haru-q6');
  failed.stdout.write(mono(4000));
  assert.equal(s.output.stats().bufferMs,0);
  assert.equal(s.modelPaused,false);
  assert.equal(f.calls.lease.current,s);
  await f.calls.stop(s,'test');
});
test('a model switch requires an active call',async t=>{
  const f=fixture(t,{activateModel:async()=>({changed:true})});
  await assert.rejects(f.calls.swapModel('haru-q6'),/No live call/);
});
test('call idle time tracks audio in both directions',async t=>{
  const f=fixture(t);
  const s=await f.calls.start(f.i);
  s.lastActivity=Date.now()-60000;
  assert.ok(f.calls.callIdleMs()>=60000);
  f.mic.write(upsample(mono(1200)));
  f.mic.write(upsample(mono(1200)));
  await delay(80);
  assert.ok(f.calls.callIdleMs()<1000,'microphone audio resets the idle timer');
  s.lastActivity=Date.now()-30000;
  f.child.stdout.write(mono(900,480*9));
  await delay(30);
  assert.ok(f.calls.callIdleMs()<1000,'model audio resets the idle timer');
  await f.calls.stop(s,'test');
  assert.equal(f.calls.callIdleMs(),0);
});

// v0.2.5 simple use and group microphone opt-in.
test('audio mixer averages overlap, preserves a single active microphone and emits silence without clipping',()=>{assert.equal(mixFrames([]),SILENCE);assert.deepEqual(mixFrames([mono(123),SILENCE]),mono(123));assert.deepEqual(mixFrames([mono(32767),mono(32767)]),mono(32767));assert.deepEqual(mixFrames([mono(-32768),mono(32767)]),mono(0));assert.throws(()=>mixFrames([Buffer.alloc(1)]));});
test('group call requires no flags; only participants who invoke join are subscribed, and their audio is mixed',async t=>{const f=fixture(t);f.ch.members.set('21',{});f.ch.members.set('22',{});await f.calls.handle(f.i);const s=f.calls.lease.current;assert.ok(s.group);assert.deepEqual([...f.microphones.keys()],['20']);assert.match(v2text(f.i.response),/Other participants/);const msgs=[];await f.calls.handle({...f.i,user:{id:'21'},editReply:async v=>{if(!msgs.length)assert.equal(f.microphones.has('21'),false);msgs.push(v2text(v));}});assert.match(msgs[0],/Everyone in the call/);assert.equal(f.microphones.has('22'),false);assert.equal(s.mics.size,2);f.mic.write(upsample(mono(1000)));f.mic.write(upsample(mono(1000)));const guest=f.microphones.get('21');guest.write(upsample(mono(3000)));guest.write(upsample(mono(3000)));await delay(80);assert.ok(f.received.some(b=>b.readInt16LE()===2000));await f.calls.handle({...f.i,commandName:'leave',user:{id:'21'}});assert.ok(guest.destroyed);assert.equal(s.mics.has('21'),false);assert.equal(f.calls.lease.current,s);await f.calls.handle({...f.i,commandName:'leave'});assert.equal(f.calls.busy,false);});
test('group guest departing or getting muted immediately drops mic but keeps host call; newcomer is not subscribed',async t=>{const f=fixture(t);f.ch.members.set('21',{});await f.calls.handle(f.i);await f.calls.handle({...f.i,user:{id:'21'}});const s=f.calls.lease.current;f.client.emit('voiceStateUpdate',{channelId:'30'},{guild:{id:'10'},id:'21',channelId:'30',serverMute:true});assert.equal(s.mics.has('21'),false);f.ch.members.set('22',{});f.client.emit('voiceStateUpdate',{channelId:null},{guild:{id:'10'},id:'22',channelId:'30'});assert.equal(s.mics.has('22'),false);assert.equal(f.calls.busy,true);f.client.emit('voiceStateUpdate',{channelId:'30'},{guild:{id:'10'},id:'20',channelId:null});await s.stopPromise;assert.equal(f.calls.busy,false);});
test('group session omits private relationship fields, situation, adaptive history, and memories',()=>{const p=liveProfile({...snap(),character:{...snap().character,relationship:'private',otherName:'private',situation:'private'},preferences:{mode:'hybrid',stable:{humor:'dry'},adaptive:{humor:'private'}}},true);assert.equal(p.card.relationship,'');assert.equal(p.card.otherName,'');assert.doesNotMatch(p.card.situation,/private/);assert.equal(p.personality.mode,'manual');assert.equal(p.personality.adaptive,undefined);assert.equal(p.memories,undefined);});
test('failed delivery of processing notice prevents microphone capture',async t=>{const f=fixture(t);await assert.rejects(f.calls.join(f.i,async()=>{throw new Error('notice failed');}),/notice failed/);assert.equal(f.calls.busy,false);assert.equal(f.microphones.size,0);});

test('direct Q8 bridge uses adaptive playout without spawning the Python bridge',async t=>{const f=fixture(t,{directWorker:true});const s=await f.calls.start(f.i);assert.equal(s.output.prebuffer,15*FRAME_BYTES);assert.equal(s.output.adaptive,true);assert.equal(s.bridge,f.child);f.child.stdout.write(mono(2222,480*16));assert.equal(f.player.resource.stream.read().readInt16LE(),2222);await delay(60);assert.ok(f.received.length>=1);await f.calls.stop(s,'test');assert.equal(f.calls.busy,false);});

test('the ASR side channel receives the per-speaker downsample output, not the mix', async t => {
  const taps=[];
  const f=fixture(t,{asr:{enabled:true,tap:(user,pcmBuf,name)=>taps.push({user,pcm:pcmBuf,name}),detach:()=>{}}});
  const s=await f.calls.start(f.i);
  f.mic.write(upsample(mono(1111)));
  await delay(50);
  assert.equal(taps.length,1);
  assert.equal(taps[0].user,'20');
  assert.equal(taps[0].pcm.length,960);
  assert.equal(taps[0].pcm.readInt16LE(),1111);
  await f.calls.stop(s,'test');
});

test('a failing ASR side channel never breaks the call', async t => {
  const f=fixture(t,{asr:{enabled:true,tap(){throw new Error('asr broke');},detach(){throw new Error('detach broke');}}});
  const s=await f.calls.start(f.i);
  assert.equal(s.state,'Listening and speaking');
  f.mic.write(upsample(mono(1111)));
  await delay(50);
  assert.equal(f.calls.lease.current,s);
  await f.calls.stop(s,'test');
  assert.equal(f.calls.busy,false);
});

test('call status describes the live session even when no user id is given', async t => {
  const f=fixture(t);
  assert.equal(f.calls.status('10','').inCall,false);
  assert.equal(f.calls.status().ready,false);
  const s=await f.calls.start(f.i);
  s.setupPending=true;
  assert.equal(f.calls.status().inCall,true);
  assert.equal(f.calls.status().ready,false,'the avatar must not switch views while connecting');
  s.setupPending=false;
  for(const userId of ['','42']){
    const st=f.calls.status('10',userId);
    assert.equal(st.ready,true);
    assert.equal(st.inCall,true,'a live session is inCall regardless of the requester');
    assert.equal(st.guildId,'10');
    assert.equal(st.channelId,'30');
    assert.equal(st.state,'Listening and speaking');
    assert.equal(typeof st.startedAt,'number');
    assert.deepEqual(st.participants,[{id:'20',name:'20'}]);
  }
  assert.equal(f.calls.status('11','').inCall,false,'another guild does not claim the session');
  assert.equal(f.calls.status('11','').ready,false);
  assert.equal(f.calls.status().inCall,true,'no guild means the only active session');
  await f.calls.stop(s,'test');
  assert.equal(f.calls.status('10','').inCall,false);
  assert.equal(f.calls.status().ready,false);
});

test('the listening allow-list mutes unlisted speakers but keeps their presence', async t => {
  const taps=[];
  const f=fixture(t,{canListen:()=>false,asr:{enabled:true,tap:()=>taps.push(1),detach:()=>{}}});
  const s=await f.calls.start(f.i);
  const logs=[];f.calls.log=(m)=>logs.push(m);
  f.mic.write(upsample(mono(1111)));
  f.mic.write(upsample(mono(2222)));
  await delay(50);
  assert.equal(logs.length,1,'logged once per user, not per frame');
  assert.match(logs[0],/allow-list/);
  assert.equal(taps.length,0,'ASR never sees filtered audio');
  assert.equal(f.received.some((b)=>b.readInt16LE()===1111),false,'filtered audio never reaches the mix');
  assert.deepEqual(f.calls.status('10','').participants,[{id:'20',name:'20'}],'presence stays known');
  await f.calls.stop(s,'test');
});

test('cascade mode joins without a Haru voice or model and plays cascade PCM', async t => {
  const events = [];
  const cascade = { enabled: true, beginSession: (info) => events.push(['begin', info]), endSession: () => events.push(['end']), onTranscript: () => {}, onSpeechStart: () => {} };
  const f = fixture(t, { snapshot: { ...snap(), voice: null }, cascade });
  const s = await f.calls.start(f.i);
  assert.equal(s.pipeline, 'cascade');
  assert.equal(s.state, 'Listening (cascade)');
  assert.equal(f.child, undefined, 'no Haru bridge is spawned');
  assert.equal(f.sessionArgs, undefined, 'no Haru session is requested');
  assert.equal(events[0][0], 'begin');
  assert.match(events[0][1].sessionId, /^discord:10:\d+$/);
  assert.equal(await f.calls.playCascade(Buffer.alloc(1920, 1)), true);
  assert.ok(s.output.stats().bufferMs > 0);
  let marker=0;
  assert.equal(await f.calls.playCascade(Buffer.alloc(1920,2),{onFirstPlayout:()=>marker++}),true);
  s.output.takeFrame();s.output.takeFrame();assert.equal(marker,0,'older buffered audio does not start the next turn');
  s.output.takeFrame();assert.equal(marker,1,'the callback follows the actual turn audio');
  f.calls.clearCascadeOutput();
  assert.equal(s.output.stats().bufferMs, 0);
  await f.calls.stop(s, 'test');
  assert.equal(events.at(-1)[0], 'end');
  assert.equal(f.calls.busy, false);
});

test('cascade privacy notice distinguishes transcription from optional memory', async t => {
  const cascade = { enabled: true, beginSession: () => {}, endSession: () => {}, onTranscript: () => {}, onSpeechStart: () => {} };
  const f = fixture(t, { snapshot: { ...snap(), voice: null }, cascade });
  const notices = [];
  await f.calls.handle({ ...f.i, editReply: async (v) => notices.push(v2text(v)) });
  assert.match(notices[0], /transcribed locally for replies/);
  assert.match(notices[0], /Brain saves eligible transcripts by default.*\/callstatus memory:false/);
  assert.match(notices[0], /no audio recording is saved/i);
  await f.calls.handle({ ...f.i, commandName: 'leave' });
});

test('attaching a microphone reports consent for the speaker scope', async t => {
  const grants = [];
  const f = fixture(t, { onConsent: (info) => grants.push(info) });
  const s = await f.calls.start(f.i);
  assert.deepEqual(grants, [{ guildId: '10', userId: '20', name: '' }]);
  await f.calls.stop(s, 'test');
});


test('cascade playout feeds long generated audio without dropping frames and aborts promptly', async t => {
  const cascade = { enabled: true, beginSession: () => {}, endSession: () => {}, onTranscript: () => {}, onSpeechStart: () => {} };
  const f = fixture(t, { snapshot: { ...snap(), voice: null }, cascade });
  const s = await f.calls.start(f.i);
  const input = Buffer.alloc(FRAME_BYTES * 100, 1);
  const drain = setInterval(() => s.output.takeFrame(), 1);
  try {
    assert.equal(await f.calls.playCascade(input), true);
    assert.equal(s.output.stats().dropped, 0);
    const controller = new AbortController();
    const task = f.calls.playCascade(Buffer.alloc(FRAME_BYTES * 1000, 1), {signal: controller.signal});
    controller.abort();
    assert.equal(await task, false);
  } finally { clearInterval(drain); await f.calls.stop(s,'test'); }
});

test('server mute pauses a joined guest until allowed, leaving or opting out cancels resume',async t=>{
  let allowed=true;
  const f=fixture(t,{canListen:id=>id==='20'||allowed});
  const guest={...f.i,user:{id:'21'}};
  const voice={channelId:'30',serverMute:false};
  f.ch.guildId='10';
  f.ch.members.set('21',{id:'21',user:{id:'21',bot:false},guild:{id:'10'},voice});
  f.client.guilds={cache:new Map([['10',{channels:{cache:new Map([['30',f.ch]])}}]])};
  const update=(serverMute,channelId='30')=>{
    const old={...voice};
    Object.assign(voice,{channelId,serverMute});
    f.client.emit('voiceStateUpdate',old,{...voice,guild:{id:'10'},id:'21'});
  };
  await f.calls.handle(f.i);
  await f.calls.handle(guest);
  const s=f.calls.lease.current;
  const first=s.mics.get('21');
  assert.ok(first);
  update(true);
  assert.ok(first.subscription.destroyed);
  allowed=false;
  update(false);
  assert.equal(s.mics.has('21'),false);
  allowed=true;
  f.calls.syncProfiles();
  assert.equal(s.mics.get('21').automatic,false);
  update(true);
  update(false);
  assert.equal(s.mics.get('21').automatic,false);
  update(true);
  update(true,null);
  update(false);
  assert.equal(s.mics.has('21'),false);
  await f.calls.handle(guest);
  update(true);
  await f.calls.handle({...guest,commandName:'leave'});
  f.calls.listenEveryone=()=>true;
  update(false);
  assert.ok(s.profileOptOut.has('21'));
  assert.equal(s.mics.has('21'),false);
  assert.ok(s.mics.has('20'));
});
