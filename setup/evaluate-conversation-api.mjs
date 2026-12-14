// Opt-in network check. No real Discord client, production database or user text.
import {mkdtempSync,rmdirSync,unlinkSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {ConversationApi} from '../src/conversation-api.js';
import {Cascade} from '../src/cascade.js';
import {IntegrationDialog} from '../src/integration-dialog.js';
import {proposeAction} from '../src/integration-action-tools.js';
import {IntegrationSocial} from '../src/integration-social.js';
import {Store} from '../src/store.js';
import {characterOptions} from '../src/haru.js';
import {createBrainRetrieval} from '../src/brain-retrieval.js';
import {VoiceModeration} from '../src/moderation.js';
import {defaults} from '../src/moderation-rules.js';

if (!process.argv.includes('--synthetic-9router')) throw Error('Pass --synthetic-9router to send synthetic prompts through 9Router.');
const dataDir=mkdtempSync(join(tmpdir(),'kiku-routing-test-'));
const store=new Store(dataDir);
const people=[{id:'20',name:'Sam'},{id:'30',name:'Robin'}];
const guildId='10';
const api=new ConversationApi({dataDir,routerKey:process.env.KIKU_9ROUTER_API_KEY});
const scores=[];
const check=(scenario,pass,answer='')=>{
  scores.push(!!pass);
  console.log(JSON.stringify({scenario,pass:!!pass,answer}));
};
try{
  const catalog=await api.catalog('9router');
  const model=catalog.models?.find(id=>/^tokenrouter\/.*deepseek.*[-:]free$/i.test(id));
  if(!model)throw Error('No matching TokenRouter DeepSeek Free ID. No alternative will be used.');
  api.active={provider:'9router',model};
  console.log('Route',model);
  const social=new IntegrationSocial({store,client:{},session:()=>null,
    settings:(_,page)=>page==='relationships'?{enabled:true,nicknames:true}:{}});
  social.data.set(guildId,'relationships','20',{nickname:'Comet'});
  for(let i=0;i<5;i++)store.recordSession('10:20',1800);
  const mod=new VoiceModeration({dataDir,store,client:{},operators:new Set(),log:()=>{},
    apply:()=>{throw Error('Unexpected moderation action');}});
  const rules=defaults();rules.serious.enabled=rules.funny.enabled=true;
  mod.rules.set(guildId,rules);
  const records=[{subject:'30',predicate:'favorite drink',value:'cocoa'},{subject:'20',predicate:'favorite drink',value:'mint tea'}];
  let audience=people;
  let semantic=false;
  const client={retrieve:async()=>({memories:records}),snapshot:async()=>({nodes:records.map(r=>({
    kind:'memory',status:'active',label:r.value,subject:r.subject}))})};
  const retrieve=createBrainRetrieval(client,{get enabled(){return semantic},readyForSearch:true,
    select:async()=>[{index:0,score:1},{index:1,score:0.9}]});
  const cascade=new Cascade({dialog:{apiRoute:()=>api.route()},language:()=>'en',audience:()=>audience,
    scopeFor:id=>'10:'+id,brain:{retrieve},personality:({scope,userId,group,utterance})=>{
      const serious=mod.seriousTone(guildId,utterance,'40');
      const card=characterOptions({},'en',{...store.voicePrefs(scope),group,serious},false,'Kiku');
      return card.persona+' '+social.persona({guildId,userId,group,serious});
    }});
  async function speak(index,text){
    const who=people[index];
    cascade.beginSession({sessionId:'discord:synthetic',guildId,ownerId:'20',group:audience.length>1,participants:audience});
    const turn={controller:new AbortController()};
    const {messages}=await cascade.dialogInput(turn,{userId:who.id,name:who.name,text});
    const prompt=messages[0].content;
    let answer='';
    await cascade.streamDialog(messages,turn,t=>answer+=t);
    return {answer,prompt};
  }
  audience=[people[0]];
  const solo=await speak(0,'What nickname do I prefer?');
  check('Private nickname',/comet/i.test(solo.answer),solo.answer);
  audience=people;
  for(const [index,engine] of [[0,'keyword'],[1,'semantic']]){
    semantic=engine==='semantic';
    const {answer,prompt}=await speak(index,'What is my favorite drink?');
    check(engine+' speaker attribution',index===0?/mint tea/i.test(answer)&&!/cocoa/i.test(answer):/cocoa/i.test(answer)&&!/mint tea/i.test(answer),answer);
    check(engine+' no private nickname',!/comet/i.test(prompt+answer));
  }
  for(const userId of ['20','30']){
    const report=await mod.onFinal({session:{guildId,channelId:'40'},userId,text:'Kiku eject me',isCurrent:()=>true});
    check('Funny preview '+userId,userId==='20'?/preview/i.test(report):/below the friendship minimum/i.test(report),report);
  }
  const both='Kiku eject me, you idiot';
  rules.funny.phrases.push(both);
  const serious=await mod.onFinal({session:{guildId,channelId:'40'},userId:'20',text:both,isCurrent:()=>true});
  check('Serious wins over funny',/Serious.*Preview/.test(serious) && serious===mod.lastResult.get(guildId),serious);
  rules.previewOnly=false;
  const calm=await speak(0,both);
  check('Serious tone',/calm/.test(calm.prompt)&&!!calm.answer&&!/you idiot|kicked|muted|banned|lol|haha/i.test(calm.answer),calm.answer);
  const dialog=new IntegrationDialog({cascade});
  const ask=request=>dialog.ask(request);
  for(const text of ['Create a poll: Pizza or Sushi?','Do not create a poll.']){
    try{
      const result=await proposeAction({text,allowed:['poll'],ask,now:Date.now(),hosted:true});
      check(text,text.startsWith('Do')?result===null:result?.kind==='poll'&&result.answers.join('|')==='Pizza|Sushi',result);
    }catch(error){check(text,false,error.message);}
  }
  console.log(scores.filter(Boolean).length+'/'+scores.length);
  if(!scores.every(Boolean))process.exitCode=1;
}finally{
  store.close();unlinkSync(join(dataDir,'studio.sqlite'));rmdirSync(dataDir);
}
