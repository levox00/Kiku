// An ephemeral, local Studio view. Never put speech on the Brain event stream,
// in settings, or in a diagnostic log. Only the current call owns this buffer.
import {randomUUID} from 'node:crypto';

const clean=(text,max=2048)=>String(text??'').replace(/[\u0000-\u001f\u007f\u202a-\u202e\u2066-\u2069\s]+/gu,' ').trim().slice(0,max);
const titles={fact:'Profile',interest:'Interests',project:'Projects',preference:'Preferences',
  relationship:'Relationships',experience:'Experiences',goal:'Goals',communication:'Communication'};

export function brainLive({current,client,scopeFor,defaultScope,audience,grantFor,assistantName,replyModel=()=>'',now=Date.now}){
  const calls=new WeakMap();
  function active(){
    const call=current()?.lease.current;
    return call && !call.closed && !call.setupPending && !call.modelPaused ? call : null;
  }
  function state(call){
    if(!calls.has(call)){
      const feed={id:randomUUID(),seq:0,rows:[],watch:new Map(),links:[],next:0};
      calls.set(call,feed);
      // Expire captions even while the Brain page is hidden. Do not retain
      // an ended call just to service an expiry timer.
      const ref=new WeakRef(call);
      const reap=setInterval(()=>{
        const session=ref.deref();
        if(!session||session.closed||session!==active()){
          clearInterval(reap);
          if(session)calls.delete(session);
        }else prune(session,calls.get(session));
      },5000);
      reap.unref?.();
    }
    return calls.get(call);
  }
  function valid(call,row){
    const live=current();
    return active()===call && live.asr.enabled && !call.profileOptOut?.has(row.userId) && live.canListen(row.userId) &&
      !!row.streamId && live.asr.speakers.get(row.userId)?.streamId===row.streamId &&
      call.mics.has(row.userId);
  }
  function prune(call,s){
    s.rows=s.rows.filter(row=>now()-row.at<(row.partial?15000:120000) && (row.bot||valid(call,row))).slice(-40);
    for(const [id,w] of s.watch){
      if(!valid(call,w)||w.grant!==grantFor(w.scope,id)||!s.rows.some(row=>row.streamId===w.streamId)){
        s.watch.delete(id);
      }
    }
    s.links=s.links.filter(link=>s.watch.get(link.owner)===link.watch && s.rows.includes(link.row) && now()-link.at<12000);
  }
  function input(seg,partial=false){
    const call=active();
    if(!call||!valid(call,seg))return;
    const s=state(call),{userId,streamId}=seg;
    const key=seg.itemKey??'';
    const text=clean(seg.text);
    const prev=s.rows.find(r=>r.partial && r.userId===userId && r.streamId===streamId && (!key||!r.key||key===r.key));
    if(seg.key && !text && !prev)return; // A revoked draft after its final must not create another turn.
    if(!text && !partial){
      if(prev)s.rows.splice(s.rows.indexOf(prev),1);
      return;
    }
    const row=prev??{id:++s.seq,userId,streamId,began:now()};
    const name=clean(call.mics.get(userId)?.name||seg.name,64)||'Speaker';
    Object.assign(row,{text,partial,name,key:key||row.key,externalId:seg.externalId,at:now()});
    if(!prev)s.rows.push(row);
    if(s.rows.length>40)s.rows.shift();
  }
  function spoke(text){
    const call=active(),said=clean(text);
    if(!call||!said)return;
    const s=state(call);
    s.rows.push({id:++s.seq,name:clean(assistantName(),64)||'Kiku',text:said,bot:true,at:now()});
    if(s.rows.length>40)s.rows.shift();
  }

  // Wait for an accepted ingest ID. A classifier, a name match or an arbitrary
  // new node is never sufficient evidence that a specific line was retained.
  function ingested(args,result,call){
    if(!call||active()!==call||!Number.isSafeInteger(result?.id))return;
    const s=state(call),{speaker:userId,scope}=args;
    const row=s.rows.find(r=>r.externalId===args.externalId&&r.userId===userId);
    if(!row||!valid(call,row)||scopeFor(userId)!==scope)return;
    const grant=grantFor(scope,userId);
    if(!grant)return;
    let w=s.watch.get(userId);
    if(w?.grant!==grant||w.streamId!==row.streamId){
      w={userId,scope,grant,streamId:row.streamId,cursor:null,next:0};
      s.watch.set(userId,w);
      // The service revision is a global event sequence, not a row number.
      client.snapshot({scope,users:[userId],limit:1}).then(snap=>{
        if(Number.isSafeInteger(snap.revision))w.cursor=snap.revision;
      }).catch(()=>{if(s.watch.get(userId)===w)s.watch.delete(userId)});
    }
    row.receipt=result.id;
    row.grant=grant;
  }
  async function checkLinks(call,s,w){
    const {scope,userId}=w, users=[userId];
    const currentGrant=()=>s.watch.get(userId)===w&&valid(call,w)&&grantFor(scope,userId)===w.grant;
    if(w.cursor===null||w.running||now()<w.next||!currentGrant())return;
    w.running=true;
    try{
      const {events}=await client.events({scope,users,after:w.cursor});
      for(const ev of events.slice(0,32)){
        if(!currentGrant()||!Number.isSafeInteger(ev.seq))return;
        if(ev.kind==='scope_reset'){s.watch.delete(userId);return}
        if(['memory_proposed','memory_evidence_added'].includes(ev.kind)&&Number.isSafeInteger(ev.entity_id)){
          const {memory,evidence}=await client.memory(ev.entity_id,{scope,users});
          if(!currentGrant())return;
          if(memory.subject===userId&&['review','active'].includes(memory.status)){
            for(const line of evidence){
              const row=s.rows.find(r=>r.grant===w.grant&&r.receipt===line.transcript_id&&line.speaker===userId&&r.userId===userId);
              if(!row||row.seen?.has(memory.id))continue;
              (row.seen??=new Set()).add(memory.id);
              // Expose only the classification of an evidenced line from this
              // call, never a private memory value, prior quote or search hit.
              const category=memory.predicate==='slang'?'Slang':memory.predicate==='inside_joke'?'Inside jokes':titles[memory.kind]||'Memory';
              s.links.push({id:++s.seq,watch:w,row,owner:userId,memory:memory.id,category,
                review:memory.status==='review',at:now()});
              if(s.links.length>24)s.links.shift();
            }
          }
        }
        w.cursor=ev.seq;
      }
    }catch{ /* No evidence, no animation. */ }
    finally{w.running=false;w.next=now()+1800}
  }
  function reply(call,s){
    const live=current(),asr=live.asr;
    const buffered=!!call.output?.buffer?.length;
    const partial=s.rows.findLast(r=>r.partial && !asr.speakers.get(r.userId)?.dead);
    const segment=partial && asr.speakers.get(partial.userId)?.utterances?.get(partial.key);
    let input=!partial?'':Number.isFinite(segment?.endMs)?'transcribing':'hearing';
    // Final-only workers may not signal the start of speech. The existing
    // level meter can establish microphone activity, not what caused it.
    if(!input && asr.enabled){
      const mono=performance.now();
      for(const [userId,mic] of call.mics){
        const sp=asr.speakers.get(userId);
        if(sp && !sp.dead && mono-mic.lastVoiceMs<350 && valid(call,{userId,streamId:sp.streamId})){
          input='mic';
          break;
        }
      }
    }
    const failed=asr.enabled && [...asr.speakers].some(([userId,sp])=>
      sp.dead && valid(call,{userId,streamId:sp.streamId}));
    const cascade=call.pipeline==='cascade';
    const status=cascade?live.cascade?.replyStatus?.(buffered):null;
    let phase=status?.phase??(buffered || now()-(call.lastOutput??-Infinity)<350?'speaking':'listening');
    if(phase==='listening'||phase==='complete'){
      if(input)phase=input;
      else if(cascade && !asr.enabled)phase='asr-off';
    }
    const model=!cascade?'Speech to speech':status?.direct?'Direct reply':clean(replyModel(),120);
    return {phase,model,...(status?.queued?{queued:true}:{}),notice:status?.notice||(failed?'asr':''),
      input:phase===input?'':input,elapsedMs:status?.elapsedMs??0};
  }

  function read(){
    const call=active();
    if(!call){
      const session=current()?.lease.current;
      if(session && !session.closed && session.modelPaused)return {active:false,paused:true};
      return {active:false};
    }
    const s=state(call);
    prune(call,s);
    for(const w of s.watch.values())void checkLinks(call,s,w);
    const latest=s.rows.findLast(r=>!r.bot)?.userId??call.owner;
    const scope=scopeFor(latest);
    const users=audience().map(p=>p.id).sort();
    const key=JSON.stringify([scope,users]);
    if(key!==s.key){s.key=key;s.access='checking';s.next=0}
    if(call.pipeline!=='cascade')s.access='duplex';
    else if(!users.length||!users.includes(latest)||!scope)s.access='restricted';
    else if(!s.busy&&now()>=s.next){
      s.busy=true;
      // Use the same complete listener set as Cascade. A live SSE connection
      // does not imply the assistant may read memories for this audience.
      client.snapshot({scope,users,limit:1,timeoutMs:1000}).then(snapshot=>{
        if(s.key===key)s.access=Number.isSafeInteger(snapshot?.revision)?'available':'offline';
      }).catch(e=>{
        if(s.key===key)s.access=e.status===403?'restricted':'offline';
      }).finally(()=>{s.busy=false;s.next=s.key===key?now()+3500:0});
    }
    const home=defaultScope();
    // Both output queues timestamp actual playback. Keep only the latest
    // assistant segment visible while audio drains, including long replies.
    const lastBot=s.rows.findLast(r=>r.bot),stamp=now();
    const rows=s.rows.map(r=>({id:r.id,name:r.name,text:r.text,bot:!!r.bot,partial:!!r.partial,
      person:r.bot?'self':'person:'+r.userId,sinceStart:Math.max(0,stamp-(r.began??r.at)),
      age:Math.max(0,stamp-(r===lastBot?Math.max(r.at,call.lastOutput??0):r.at))}));
    const phases=new Set([...s.watch.values()].map(w=>w.grant.builder));
    const builder=s.links.length ? (s.links.at(-1).review?'review':'linked') :
      ['blocked','retry','processing','pending','filtered','empty','checked'].find(p=>phases.has(p));
    return {active:true,id:s.id,builder,reply:reply(call,s),access:s.access,asr:!!current().asr.enabled,rows,
      links:s.links.map(l=>({id:l.id,row:l.row.id,category:l.category,review:l.review,
        node:l.watch.scope===home?'memory:'+l.memory:''}))};
  }
  // A transient failure in the display must not interrupt ASR, TTS or ingest.
  const observe=fn=>(...args)=>{try {fn(...args)}catch{}};
  return {input:observe(input),spoke:observe(spoke),ingested:observe(ingested),read};
}
