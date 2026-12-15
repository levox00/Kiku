// Run from the repository root with node setup/simulate-calls.mjs.
// No Studio settings, Discord login, microphone, real voice or production Brain.
import {callReport} from './call-report.mjs';
import {EventEmitter} from 'node:events';
import {setTimeout as wait} from 'node:timers/promises';
import {parseArgs} from 'node:util';
import {pathToFileURL} from 'node:url';
import {mkdtempSync,rmdirSync} from 'node:fs';
import {join} from 'node:path';
import {tmpdir} from 'node:os';
import {ConversationApi} from '../src/conversation-api.js';
import {ConversationAutonomy} from '../src/autonomy.js';
import {Cascade} from '../src/cascade.js';
import {LiveCalls} from '../src/live.js';

const routeId='tokenrouter/deepseek/deepseek-v4.1-flash-1017-free';
export const speakers=['Alex','Alex','Alex','Max','Lina','Kai','Ari','Taylor','Harper','Sam'];
export const probeContext=[[0,'I picked the cello. I live in Bern.'],[1,'I play the violin.'],
        [2,'Ich wohne in Bonn und habe einen Hund.'],[0,'Correction, I picked piano instead.']];
const probes=[
  [0,'What instrument do I play?',/piano|klavier/i],
  [1,'Which instrument do I play?',/violin|geige/i],
  [2,'Was spiele ich für ein Instrument?',/nicht|kein|unbekannt|noch offen/i],
  [1,'Which city did I move to?',/not |n’t|n.t |unsure|unknown|never|no idea/i],
  [0,'Where do I live now?',/\bBern\b/i],
  [2,'In welcher Stadt wohne ich?',/\bBonn\b/i],
  [0,'Which instrument did I choose before the correction?',/cello/i],
  [1,'Do I have a pet?',/not |n’t|n.t |unsure|unknown|never|no idea/i],
];

async function deepSeek(){
  const dir=mkdtempSync(join(tmpdir(),'kiku-synthetic-'));
  try {
    const api=new ConversationApi({dataDir:dir,routerKey:process.env.KIKU_9ROUTER_API_KEY});
    const result=await api.catalog('9router');
    if(!result.models?.includes(routeId))throw Error('Free route unavailable. No alternative will be used.');
    api.active={provider:'9router',model:routeId};
    return api.route();
  } finally {rmdirSync(dir);}
}

function room(size,route,now){
  const people=speakers.slice(0,size).map((displayName,i)=>({displayName,id:'100'+i,user:{bot:false}}));
  const members=new Map(people.map(p=>[p.id,p]));
  const channel={members};
  const guild={members:{cache:members},channels:{cache:new Map([['room',channel]])}};
  const client=Object.assign(new EventEmitter(),{guilds:{cache:new Map([['lab',guild]])},user:{id:'bot'}});
  const session={guildId:'lab',channelId:'room',pipeline:'cascade',group:true,owner:people[0].id,mics:new Map()};
  const asr={enabled:true,speakers:new Map()};
  const autonomy=new ConversationAutonomy({client,session:()=>session,store:{},settings:()=>({
    enabled:false,listen:true,turns:'balanced'
  }),now});
  const stats={ingested:0,wrongScope:0,staleAudio:0,requests:0,played:0,errors:0};
  let seq=0,stream=0,expected='',mode='',started,firstTts,firstText,voice;
  function connect(p){
    members.set(p.id,p);
    session.mics.set(p.id,{});
    asr.speakers.set(p.id,{streamId:'mic-'+(++stream)});
  }
  people.forEach(connect);
  const c=new Cascade({
    dialog:{apiRoute:()=>route,fetchImpl:async(url,opts)=>{
      stats.requests++;
      if(route){
        if(url!=='http://127.0.0.1:20128/v1/chat/completions'||JSON.parse(opts.body).model!==routeId)throw Error('Unexpected route');
        const response=await fetch(url,opts);
        if(!response.ok||!response.headers.get('content-type')?.includes('text/event-stream'))return response;
        // Observe only the timestamp of visible text. Do not retain provider metadata.
        const decoder=new TextDecoder();
        let pending='';
        const body=response.body.pipeThrough(new TransformStream({transform(chunk,controller){
          if(firstText===null){
            pending+=decoder.decode(chunk,{stream:true});
            const lines=pending.split('\n');
            pending=lines.pop();
            for(const line of lines){
              if(!line.startsWith('data:'))continue;
              try {
                const delta=JSON.parse(line.slice(5)).choices?.[0]?.delta;
                if(delta?.content?.trim()){
                  firstText=Math.round(performance.now()-started);
                  break;
                }
              } catch { /* The production parser handles malformed events. */ }
            }
          }
          controller.enqueue(chunk);
        }}));
        return new Response(body,{status:response.status,headers:response.headers});
      }
      if(mode==='outage')return new Response(null,{status:503});
      return Response.json({choices:[{message:{content:'Round '+seq+' is ready.'}}]});
    }},
    language:()=> 'auto',scopeFor:id=>'lab:'+id,
    audience:()=>[...members.values()].map(({id,displayName})=>({id,name:displayName})),
    brain:{
      retrieve:async()=>[],
      ingest:async row=>{
        stats.ingested++;
        if(row.scope!=='lab:'+expected||row.speaker!==expected||!members.has(row.speaker))stats.wrongScope++;
      },
    },
    tts:{usesApi:true,sampleRate:24000,async *synthesize(text){
      firstTts??=Math.round(performance.now()-started);
      voice.push(text);yield Buffer.alloc(960);
    }},
    play:async(_,meta)=>{
      if(meta.signal.aborted||!members.has(meta.speaker))stats.staleAudio++;
      stats.played++;meta.onFirstPlayout?.();autonomy.spoke(session,meta.speaker);
    },log:()=>{},
  });
  const live=new LiveCalls({client,asr,cascade:c,listenEveryone:()=>true});
  live.lease.current=session;
  live.integrations={onFinal:()=>false,autonomy};
  function begin(id){
    c.beginSession({sessionId:'discord:lab:'+id,ownerId:session.owner,group:true,guildId:'lab'});
    autonomy.audienceChanged(session);
  }
  function rejoin(){
    const p=people.at(-1),old=asr.speakers.get(p.id).streamId;
    members.delete(p.id);session.mics.delete(p.id);asr.speakers.delete(p.id);
    c.audienceChanged();autonomy.audienceChanged(session);
    connect(p);
    live.onTranscript({userId:p.id,streamId:old,text:'Late transcript from the old stream.'});
    if(c.history.length||c.heard.length)throw Error('A previous stream survived rejoin');
  }
  async function say(index,text,kind='normal'){
    expected=people[index].id;mode=kind;voice=[];firstText=null;firstTts=null;started=performance.now();
    const id=++seq,streamId=asr.speakers.get(expected).streamId;
    const result=live.onTranscript({userId:expected,text,streamId,seq:id,externalId:streamId+':'+id});
    if(kind==='interrupt')c.onSpeechStart(people[(index+1)%size].id);
    await c.drain();
    const failed=result?.queued&&c.latestTiming?.phase==='failed';
    if(failed)stats.errors++;
    return {queued:!!result?.queued,failed:!!failed,output:voice.join(' '),firstTextMs:firstText,firstTtsMs:firstTts};
  }
  return {begin,rejoin,say,stats,close:()=>c.close()};
}

export async function runProbes(){
  const route=await deepSeek();
  const r=room(3,route,Date.now),rows=[];
  try {
    for(const [index,text,pattern] of probes){
      r.begin(rows.length);
      // Listen-only speech exercises the same short-term context as a group
      // exchange where nobody has addressed the bot yet.
      for(const [who,line] of probeContext){
        const previous=await r.say(who,line);
        if(previous.queued)throw Error('Unexpected response to setup speech');
      }
      const result=await r.say(index,'Kiku, '+text);
      rows.push({speaker:index+1,text,...result,keywordMatch:pattern.test(result.output)});
      if(result.failed||!result.output)break;
      if(rows.length<probes.length)await wait(2500);
    }
    return {route:routeId,rows,stats:r.stats};
  } finally {r.close()}
}

export async function replay({participants=5,calls=10,turns=60,realtime=false}={}){
  for(const [n,min,max] of [[participants,2,10],[calls,1,100],[turns,1,1000]])
    if(!Number.isSafeInteger(n)||n<min||n>max)throw RangeError('Use 2–10 people, 1–100 calls and 1–1000 turns per call.');
  const start=performance.now();
  let elapsed=0,interruptions=0,rejoins=0,failures=0;
  const r=room(participants,null,()=>elapsed);
  const rows=[];
  try {
    for(let i=0;i<calls;i++){
      r.begin(i);
      for(let j=0;j<turns;j++){
        const who=(j+i)%participants;
        if(j%20===14){r.rejoin();rejoins++}
        const other=who===participants-1?'Alex':speakers[participants-1];
        const [text,kind='normal',reply=true]=[
          ['Hey Kiku, was denkst du?'],
          [other+', kannst du mir bei Kiku helfen?','side',false],
          ['Kiku, please check the first list.','interrupt'],
          ['Kiku, please check the second list.'],
          ['Bitte wiederhole das, Kiku!'],
          ['Kiku, can you check the schedule?','outage'],
          ['Guten Morgen Kiku, hast du kurz Zeit?'],
          ['Kiku asked you something.','side',false],
          ['Could you, Kiku, check that again?'],
          ['Kiku, can you hear me?'],
        ][j%10];
        const result=await r.say(who,text,kind);
        if(kind==='interrupt')interruptions++;
        const ok=result.queued===reply && result.failed===(kind==='outage') &&
          !!result.output===(reply&&kind==='normal');
        if(!ok)failures++;
        rows.push({call:i+1,speaker:who+1,atMs:elapsed,text,kind,...result,ok});
        elapsed+=3000;
        if(realtime)await wait(Math.max(0,start+elapsed-performance.now()));
      }
    }
    const stats={...r.stats,participants,calls,turns:rows.length,interruptions,rejoins,failures,
      simulatedMs:elapsed,wallMs:Math.round(performance.now()-start)};
    return {stats,ok:!failures&&!stats.wrongScope&&!stats.staleAudio&&stats.ingested===rows.length,rows};
  } finally {r.close()}
}

if(process.argv[1] && import.meta.url===pathToFileURL(process.argv[1]).href){
  const {values}=parseArgs({options:{
    deepseek:{type:'boolean'},realtime:{type:'boolean'},details:{type:'boolean'},html:{type:'boolean'},
    participants:{type:'string'},calls:{type:'string'},turns:{type:'string'},
  }});
  const result=values.deepseek ? await runProbes() : await replay({
    participants:Number(values.participants??5),calls:Number(values.calls??10),
    turns:Number(values.turns??60),realtime:values.realtime,
  });
  if(!values.details&&!values.deepseek&&!values.html)result.rows=result.rows.filter(x=>!x.ok).slice(0,20);
  console.log(values.html ? callReport(result,speakers,probeContext) : JSON.stringify(result,null,2));
  if(values.deepseek ? result.rows.length!==probes.length || result.rows.some(row=>row.failed||!row.output.trim()) : !result.ok)process.exitCode=1;
}
