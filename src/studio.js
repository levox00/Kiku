import { randomBytes } from 'node:crypto';
import { mkdtemp, readFile, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { callMemoryOn, Store, UserError, ensure, fail, fields, scope, text, languages } from './store.js';
import { AudioFiles, downloadAttachment, REFERENCE_FORMATS } from './audio.js';
import { HaruClient } from './haru.js';
import { EPHEMERAL, IS_COMPONENTS_V2, render, renderNote } from './ui.js';
import { MEMORY_KINDS, PRESETS, similarity, retrievability, heat, bondAfterIdle, familiarityLabel, evictionCandidates, coreMemories, personalityBrief } from './brain.js';
const E=EPHEMERAL; // Discord MessageFlags.Ephemeral
const names=['dashboard','character','voice','personality','memory','settings','model'];
const titles={dashboard:'Companion Dashboard',character:'Character Studio',voice:'Voice Studio',personality:'Personality Studio',memory:'Memory Studio',settings:'Companion Settings',model:'Model Studio'};
const gb=n=>n>=1024**3?`${(n/1024**3).toFixed(2)} GB`:`${Math.max(1,Math.round(n/1024**2))} MB`;
const label=k=>({gpu:'VRAM',vram:'GPU',speakingStyle:'Speaking style',otherName:'Other person’s name',responseLength:'Response length',socialStyle:'Introversion / extroversion',autoMemory:'Automatic memory',confirmMemory:'Confirm memory before saving',guidanceScale:'Reference guidance',backchannel:'Native backchannel frequency'}[k]??k.replace(/([A-Z])/g,' $1').replace(/^./,s=>s.toUpperCase()));
const cut=(v,n=100)=>String(v??'').slice(0,n);
const opt=(name,description,type=3,required=false)=>({name,description,type,required});
const sub=(name,description,options=[])=>({type:1,name,description,options});
const choice=(name,description,values,required=false)=>({name,description,type:3,required,choices:values.map(v=>typeof v==='string'?{name:v,value:v}:v)});
const num=(name,description,min,max,required=false)=>({name,description,type:4,required,min_value:min,max_value:max});
const cmd=(name,options)=>({name,description:titles[name],...(options?{options}:{})});
export const commands=[cmd('dashboard',[opt('restore','Restore a personal backup JSON attachment',11,false)]),cmd('character',[opt('import_file','Import an exported character JSON attachment',11,false)]),cmd('personality',[
  sub('studio','Open Personality Studio'),
  sub('preset','Apply a personality preset',[choice('preset','Stable starting point; voice and memory stay unchanged',['warm','tsundere','chaotic','calm','mentor'],true)]),
  sub('mode','Choose how learned behavior is proposed',[choice('mode','Manual never adapts; adaptive needs 3 observations; hybrid 5',['manual','adaptive','hybrid'],true)]),
  sub('mood','Set or clear the current mood',[opt('label','Short label; leave empty to clear',3,false),opt('note','Optional detail',3,false),num('energy','Energy 0-100',0,100),num('warmth','Warmth 0-100',0,100)]),
  sub('bond','View or reset your bond and manage banter across all servers on this Kiku installation.',[choice('action','Bond action',[{name:'Show',value:'show'},{name:'Reset across all servers',value:'reset'}],false)])
]),cmd('settings'),cmd('voice',[
  sub('studio','Open Voice Studio'),sub('upload','Create a voice from a reference recording',[opt('audio',REFERENCE_FORMATS+' · Audio only',11,true),opt('permission','I have permission and the recording contains one speaker',5,true),opt('name','Name for this voice',3,false)]),
  sub('preview','Preview the active voice',[opt('channel','Play in your current voice channel (audible to others)',5,false)]),sub('compare','Compare two saved voice profiles'),sub('describe','Save a voice design description (metadata, not voice synthesis)'),sub('import','Import voice metadata with a newly authorized audio file',[opt('configuration','Exported voice JSON file',11,true),opt('audio','Authorized reference recording',11,true),opt('permission','I have permission and this is one speaker',5,true)])]),cmd('memory',[
  sub('studio','Open Memory Studio'),
  sub('add','Save one private memory',[opt('content','What to remember',3,true),opt('category','Group such as work, food or hobby',3,false),choice('kind','Memory type',MEMORY_KINDS,false),num('importance','Importance 1-5',1,5),opt('about','Name of the person this is about',3,false),choice('visibility','Who may receive it in group calls',[{name:'Private (default)',value:'private'},{name:'Shared with group calls',value:'group'}],false)]),
  sub('search','Search your memories',[opt('query','Words to match',3,false),opt('category','Exact category',3,false),opt('about','Only memories about this person',3,false)]),
  sub('review','Review pending automatic memories'),
  sub('reflect','Find repeated patterns and propose insights'),
  sub('consolidate','Merge near-duplicates and reflect'),
  sub('stats','Show memory statistics'),
  sub('settings','Memory limits, budgets and capture rules'),
  sub('people','Browse memories grouped by person'),
  sub('core','Pinned and always-injected memories'),
  sub('categories','Browse memory categories'),
  sub('briefing','Preview the context used in calls',[opt('query','Optional retrieval query',3,false),opt('category','Optional category filter',3,false)]),
  sub('export','Export your private memories'),
  sub('import','Import your private memories',[opt('file','Exported memory JSON file',11,true)]),
  sub('clear','Delete memories by category, about, or all',[opt('category','Category to clear',3,false),opt('about','Only memories about this person',3,false)])
]),cmd('model',[opt('model','Model id or name; leave empty to browse',3,false)])];
// Stateless navigation: a button whose custom id carries the page route keeps
// working in old messages after a restart or expiry. Only read-only pages are
// routable; anything that mutates stays on the in-memory action table.
const ROUTES=new Set(['dashboard','voiceStudio','voiceManage','profiles','personality','memories','settings','modelStudio','modelDetail','modelCompare','diagnostics','detail','memoryDetail','memoryStatsPage','memoryContext','memoryPeople','coreMemoriesPage','categories','memoryBriefPage','memoryCandidates','weakMemories','moodEditor','bondPage','friendBriefPage','personalityHistory','relatedMemories','compare','previewActiveVoice','previewProfile','manageProfiles','modelActiveDetails','exportPersonalBackup','exportMemories','activateProfile','memoryReflect','memoryConsolidate','retrievalTest','clearMemories','callAction','callJoin','voiceUploadModal','confirmVoicePreview','modelRemove','modelFallback','modelAction','memoriesPage','acceptProposal','rejectProposal','acceptCandidate','rejectCandidate','togglePin','toggleShare','toggleAutoMemory','toggleConfirmMemory','createCharacterModal','importCharacterModal','addMemoryModal','searchMemoriesModal','clearMemoryModal','editMemoryModal','runAction','confirmClearLearned','confirmPruneLearned','confirmResetBond','importHelp']);
const SELECTABLE=new Set(['detail','activateVoice','profileAction','editFieldModal','restoreVersionConfirm','pickCompare','setAdaptationMode','editStableModal','personalityPreset','learnedTrait','proposal','setMemoryLimit','setMemoryChars','memoryDetail','openPerson','confirmRestorePersonality','memoryCandidate','browseCategory','settings','modelPick']);
const CONFIRMABLE=new Set(['clearLearned','pruneLearned','forgetMemory','applyPreset','restorePersonality','clearMemorySelection','clearEverything','consolidateMemories']);
const row=(...components)=>({type:1,components});
const embed=(title,description,fs=[])=>{const t=cut(title,256),d=cut(description||' ',4000);let budget=3700-t.length-d.length;const fields=[];for(const [name,value] of fs.slice(0,20)){const n=cut(name,256);if(budget<=n.length+1)break;const v=cut(value||'—',Math.min(1000,budget-n.length));fields.push({name:n,value:v});budget-=n.length+v.length;}return {title:t,description:d,color:0x7878ba,fields};};
const jsonFile=(name,value)=>({attachment:Buffer.from(JSON.stringify(value,null,2)),name});
const empty={allowedMentions:{parse:[]}};
const page=(e,components=[],files=[])=>({...empty,embeds:[e],components,files});
const note=t=>({...empty,content:cut(t,1900)});
const settingKeys={Conversation:['proactive','spontaneousReactions','responseFrequency','silenceTolerance','interruptionSensitivity','cooldown','groupParticipation'],Audio:['inputSensitivity','outputVolume','buffering','noiseReduction','bargeInSensitivity','maxSpeakingDuration'],Behavior:['personalityAdaptation','memoryCollection','emotionalState','initiative'],Performance:['llm','audioModel','quantization','gpuUsage','cpuOffloading','contextLength','temperature','topK','seed'],Privacy:['memoryCollection','recordingPersistence','userPreferences','dataRetention']};
// Runtime-provided setting descriptors are trusted code, never data imported from Discord.
function parseSetting(d,input){if(d.type==='boolean'){ensure(['true','false'].includes(input),'Enter true or false.');return input==='true';}if(d.type==='number'){ensure(input.trim()!==''&&Number.isFinite(Number(input)),'Enter a number.');const n=Number(input);ensure(n>=d.min&&n<=d.max&&(!d.integer||Number.isInteger(n)),`Allowed: ${d.min}–${d.max}${d.integer?' (integer)':''}.`);return n;}if(d.type==='enum'){ensure(d.choices?.includes(input),'Select a listed value.');return input;}fail('Setting is not supported by this runtime.');}
export class Studio {
  constructor({dataDir,runtime={},audioOptions={},haruOptions={},isAdmin,isOperator,log=()=>{},liveStats=false,liveInterval=15000}){ensure(dataDir,'A persistent data directory is required.');this.store=new Store(dataDir);this.audio=new AudioFiles(join(dataDir,'voices'),audioOptions);this.haru=new HaruClient(haruOptions);this.runtime=runtime;this.isAdmin=isAdmin??(i=>i.memberPermissions?.has('Administrator')===true);this.isOperator=isOperator??(()=>false);this.log=log;this.actions=new Map();this.busy=new Set();this.pageBusy=new Set();this.liveStats=liveStats;this.liveInterval=liveInterval;this.liveViews=new Map();}
  close(){for(const key of [...this.liveViews.keys()])this.stopLive(key);this.actions.clear();this.store.close();}
  context(i){return {i,user:i.user.id,guild:i.guildId,s:scope(i.guildId,i.user.id),admin:this.isAdmin(i)===true,operator:this.isOperator(i)===true,fromMessage:!!(i.isButton?.()||i.isStringSelectMenu?.()||(i.isModalSubmit?.()&&i.isFromMessage?.())),group:randomBytes(12).toString('hex'),sourceGroup:null,authorized:false};}
  invalidate(group){if(group)for(const [id,a] of this.actions)if(a.group===group)this.actions.delete(id);}
  // A route is a method name plus plain arguments; it survives restarts because
  // nothing has to be remembered on the bot side.
  go(method,...args){const fn=c=>this[method](c,...args);fn.route=[method,...args];return fn;}
  goSelect(method,...args){const fn=(c,v)=>this[method](c,...args,v);fn.select=[method,...args];return fn;}
  routeId([method,...args]){return this.encodeRoute('hst:r:',ROUTES,[method,...args]);}
  selectId([method,...args]){return this.encodeRoute('hst:s:',SELECTABLE,[method,...args]);}
  encodeRoute(prefix,allow,[method,...args]){
    if(!allow.has(method)||args.length>4||args.some(a=>a===null||a===undefined||['object','function'].includes(typeof a)||String(a).length>40))return null;
    // JSON keeps the type of each argument (a decoded "false" string would be truthy).
    const id=prefix+method+(args.length?':'+args.map(a=>encodeURIComponent(JSON.stringify(a))).join(':'):'');
    return id.length<=100?id:null;
  }
  routeFrom(id){return this.decodeRoute('hst:r:',ROUTES,id);}
  selectFrom(id){return this.decodeRoute('hst:s:',SELECTABLE,id);}
  decodeRoute(prefix,allow,id){
    if(!id.startsWith(prefix))return null;
    const parts=id.split(':');if(parts.length<3||!allow.has(parts[2]))return null;
    try{const args=parts.slice(3).map(x=>JSON.parse(decodeURIComponent(x)));if(args.length>4||args.some(a=>a===null||!['string','number','boolean'].includes(typeof a)||String(a).length>40))return null;return [parts[2],...args];}catch{return null;}
  }
  register(ctx,fn,group=ctx.group){const time=Date.now();for(const [k,v] of this.actions){if(v.expires<time)this.actions.delete(k);}while(this.actions.size>=2000)this.actions.delete(this.actions.keys().next().value);const id='hst:'+randomBytes(12).toString('hex');this.actions.set(id,{user:ctx.user,guild:ctx.guild,group,fn,expires:time+10*60*1000});return id;}
  button(ctx,title,fn,style=2){return {type:2,style,label:cut(title,80),custom_id:(fn?.route&&this.routeId(fn.route))||this.register(ctx,fn)};}
  select(ctx,placeholder,items,fn){ensure(items.length>0&&items.length<=25,'Invalid menu.');const routed=fn?.select&&this.selectId(fn.select);return {type:3,custom_id:routed||this.register(ctx,async(c)=>{const v=c.i.values?.[0];ensure(items.some(x=>x.value===v),'Invalid selection.');return fn(c,v);}),placeholder:cut(placeholder,150),min_values:1,max_values:1,options:items.map(x=>({label:cut(x.label,100)||'Unnamed',value:x.value,...(x.description?{description:cut(x.description,100)}:{}),...(x.default===true?{default:true}:{})}))};}
  nav(c){return row(this.button(c,'Dashboard',this.go('dashboard')));}
  recoveryNav(c){return row(this.button(c,'Dashboard',this.go('dashboard')),this.button(c,'Voice Studio',this.go('voiceStudio')));}
  // Each click edits its source message. Explicitly clear old content, embeds,
  // components and attachments; omitted fields would survive an edit.
  // Live pages: the newest Studio message of each user is refreshed in place so
  // VRAM, model and call state stay current no matter which page is open.
  liveKey(c){return c.guild+':'+c.user;}
  stopLive(key){const v=this.liveViews.get(key);if(v){clearInterval(v.timer);this.liveViews.delete(key);}}
  trackLive(c,entry){
    const key=this.liveKey(c);
    this.stopLive(key);
    if(!this.liveStats||typeof this.runtime.status!=='function'||entry.files?.length)return;
    const view={i:c.i,guild:c.guild,user:c.user,...entry,busy:false,started:Date.now()};
    view.timer=setInterval(()=>{this.refreshLive(key,view).catch(()=>{});},this.liveInterval);
    view.timer.unref?.();
    this.liveViews.set(key,view);
  }
  async refreshLive(key,entry){
    if(entry.busy||this.liveViews.get(key)!==entry)return;
    // Interaction tokens live about 15 minutes; stop before edits start failing.
    if(Date.now()-entry.started>14*60*1000){this.stopLive(key);return;}
    entry.busy=true;
    try{
      const st=await this.runtime.status({guildId:entry.guild,userId:entry.user})??{};
      const line=[st.gpu,st.vram,st.audioModel,st.voiceChannel?'Call: '+st.voiceChannel:''].filter(Boolean).join(' · ');
      if(!line)return;
      const view=entry.view??{};
      const next={...view,fields:[{name:'📡 Live',value:line},...(Array.isArray(view.fields)?view.fields:[])]};
      const payload=render(next,entry.controls,entry.files??[],{note:entry.note??''});
      await entry.i.editReply({...payload,attachments:[]});
    }catch{
      // Expired token or deleted message: stop quietly, the page stays readable.
      this.stopLive(key);
    }finally{entry.busy=false;}
  }  // Persistent action targets: the custom id carries only the method name and
  // plain arguments, so these buttons keep working from old messages.
  async callJoin(c){const p=this.store.prefs(c.s);const status=await (this.runtime.status?.({guildId:c.guild,userId:c.user})??{});return p.voice||status.voiceChannel==='Group voice call'?this.callAction(c,'join'):this.voiceStudio(c);}
  exportPersonalBackup(c){return this.send(c,page(embed('Personal backup','Includes character profiles, memory, adaptation and privacy. Voice references are exported separately from Voice Studio. Restore using /dashboard restore.'),[],[jsonFile('personal-backup.json',this.store.exportPersonal(c.s))]));}
  exportMemories(c){return this.send(c,page(embed('Private memory export','Only your own memories are included.'),[],[jsonFile('memories.json',this.store.exportMemories(c.s))]));}
  async modelActiveDetails(c){const m=(await this.modelApi().list()).find(x=>x.active);return m?this.modelDetail(c,m.id):this.modelStudio(c);}
  manageProfiles(c,k){return k==='voice'?this.voiceManage(c):this.profiles(c,k);}
  previewActiveVoice(c){return this.preview(c,[this.active(c,'voice')],false);}
  previewProfile(c,k,id){return this.preview(c,[this.store.get(c.s,k,id)],false);}
  async activateProfile(c,k,id){this.store.activate(c.s,k,id);const msg=await this.changed(c,k);return this.detail(c,k,id,msg);}
  memoriesPage(c,offset=0,query='',category='',about=''){return this.memories(c,{offset:Number(offset)||0,query,category,about});}
  async toggleAutoMemory(c){this.store.setPrefs(c.s,{autoMemory:!callMemoryOn(this.store.prefs(c.s))});return this.memories(c,{},await this.changed(c,'autoMemory'));}
  toggleConfirmMemory(c){this.store.setPrefs(c.s,{confirmMemory:!this.store.prefs(c.s).confirmMemory});return this.memories(c);}
  async acceptProposal(c,id){this.store.resolveProposal(c.s,id,true);return this.send(c,note(await this.changed(c,'personality')));}
  rejectProposal(c,id){this.store.resolveProposal(c.s,id,false);return this.personality(c);}
  acceptCandidate(c,id){this.store.resolveMemory(c.s,id,true);return this.memories(c);}
  rejectCandidate(c,id){this.store.resolveMemory(c.s,id,false);return this.memories(c);}
  togglePin(c,id){const r=this.store.get(c.s,'memory',id);this.store.pinMemory(c.s,id,!r.pinned);return this.memoryDetail(c,id,r.pinned?'Unpinned.':'Pinned.');}
  toggleShare(c,id){const r=this.store.get(c.s,'memory',id);this.store.update(c.s,'memory',id,{visibility:r.visibility==='group'?'private':'group'},r.rev);return this.memoryDetail(c,id,r.visibility==='group'?'Now private.':'Shared with group calls.');}
  // Persistent modal openers: the modal is short-lived, but the button that
  // opens it can be rebuilt from its custom id after a restart.
  createCharacterModal(c,k){return this.modal(c,'Create character',[{key:'name',max:80,required:true},{key:'description',max:650,long:true}],async(y,v)=>{const p=this.store.create(y.s,k,v);return this.detail(y,k,p.id);});}
  importCharacterModal(c,k){return this.modal(c,'Import character',[{key:'json',max:4000,long:true,required:true}],async(y,v)=>{let doc;try{doc=JSON.parse(v.json);}catch{fail('Invalid JSON.');}const p=this.store.import(y.s,k,doc);return this.detail(y,k,p.id);});}
  addMemoryModal(c){return this.modal(c,'Add a memory',[{key:'category',max:80,required:true,value:'general'},{key:'content',max:1000,required:true,long:true},{key:'kind',max:20,value:'fact',placeholder:MEMORY_KINDS.join(', ')},{key:'importance',max:1,value:'3',placeholder:'1-5'},{key:'about',max:80,placeholder:'Optional: name of the person this is about'}],async(y,v)=>{const importance=Number(v.importance);ensure(Number.isInteger(importance)&&importance>=1&&importance<=5,'Importance must be 1-5.');ensure(MEMORY_KINDS.includes(v.kind.trim()),'Type: '+MEMORY_KINDS.join(', ')+'.');const r=this.store.remember(y.s,{category:v.category,content:v.content,importance,kind:v.kind.trim(),about:v.about,visibility:'private',source:'manual'});return this.memoryDetail(y,r.memory.id,r.state==='merged'?'Merged with a similar memory.':r.state==='superseded'?'Saved and replaced an older fact about this person.':r.state==='duplicate'?'Already known; nothing changed.':'Saved. Toggle Share in group to include it in group calls.');});}
  searchMemoriesModal(c){return this.modal(c,'Search memories',[{key:'query',max:150},{key:'category',max:80,placeholder:'Exact category, or leave empty'},{key:'about',max:80,placeholder:'Only memories about this person'}],(y,v)=>this.memories(y,v));}
  clearMemoryModal(c){return this.modal(c,'Clear memory category',[{key:'category',max:80,required:true},{key:'about',max:80,placeholder:'Optional: only this person'}],(y,v)=>this.clearMemories(y,v.category,v.about));}
  editMemoryModal(c,id){const r=this.store.get(c.s,'memory',id);return this.modal(c,'Edit memory',[{key:'category',max:80,required:true,value:r.category},{key:'content',max:1000,required:true,long:true,value:r.content},{key:'importance',max:1,value:String(r.importance??3),placeholder:'1-5'},{key:'about',max:80,value:r.about??'',placeholder:'Person this is about'},{key:'visibility',max:7,value:r.visibility??'private',placeholder:'private or group'}],async(y,v)=>{const importance=Number(v.importance);ensure(Number.isInteger(importance)&&importance>=1&&importance<=5,'Importance must be 1-5.');ensure(['private','group'].includes(v.visibility.trim()),'Visibility: private or group.');this.store.update(y.s,'memory',id,{category:v.category,content:v.content,importance,about:v.about,visibility:v.visibility.trim()},r.rev);return this.memoryDetail(y,id,'Saved.');});}  // Confirmed actions reached from a persistent Confirm button. Only methods
  // listed here can be executed through a custom id, and each one still runs
  // against the caller's own scope.
  async runAction(c,method,...args){
    ensure(CONFIRMABLE.has(method),'This action is no longer available.');
    return this[method](c,...args);
  }
  clearLearned(c){this.store.personality(c.s,{adaptive:{}});return this.changed(c,'personality').then(msg=>this.send(c,note(msg)));}
  pruneLearned(c){const r=this.store.personalityDecay(c.s,{maxAgeDays:45});return this.personality(c,r.removed?'Removed '+r.removed+' stale trait(s); '+r.remaining+' remain.':'No stale learned traits.');}
  forgetMemory(c,id){this.store.forgetMemory(c.s,id);return this.memories(c,{},'Memory forgotten.');}
  applyPreset(c,name){this.store.personalityPreset(c.s,name);return this.changed(c,'personality').then(msg=>this.personality(c,msg));}
  restorePersonality(c,id){this.store.revertPersonality(c.s,id);return this.changed(c,'personality').then(msg=>this.send(c,note(msg)));}  confirmClearLearned(c){return this.confirm(c,'Clear learned personality','Stable personality is retained.',this.go('clearLearned'));}
  confirmPruneLearned(c){return this.confirm(c,'Prune learned personality','Removes learned traits with no new evidence for 45 days. Stable personality, voice and memories stay.',this.go('pruneLearned'));}
  confirmResetBond(c){
    return this.confirm(c,'Reset bond','Reset your friendship score, sessions and minutes to zero across all servers on this Kiku installation? This cannot be undone. Your banter preference and the memories and personality on each server stay the same.',async x=>{
      this.store.resetBond(x.s);
      this.runtime.resetParticipation?.(x.guild,x.user);
      await this.changed(x,'personality');
      return this.bondPage(x);
    },x=>this.bondPage(x));
  }
  importHelp(c,offset=0){return this.voiceStudio(c,Number(offset)||0,'Use /voice import with a voice configuration JSON and an authorized audio recording.');}  clearMemorySelection(c,category='',about=''){let n=0;const rs=this.store.list(c.s,'memory',{limit:1000,category});for(const r of rs)if(!about||r.about===about){this.store.remove(c.s,'memory',r.id,r.rev);n++;}return this.memories(c,{},'Deleted '+n+' memories.');}
  clearEverything(c){const n=this.store.clearAllMemories(c.s);return this.memories(c,{},'Deleted '+n+' memories.');}
  consolidateMemories(c){const r=this.store.consolidate(c.s,{language:this.memoryLanguage(c)});return this.memoryStatsPage(c,'Merged '+r.merged+', created '+r.insights+' insight suggestion(s). '+r.weak.length+' weak memories can be reviewed.');}
  modelPick(c,id){return this.modelApi().list().then(ms=>{const m=ms.find(v=>v.id===id);return m&&!['supported','experimental'].includes(m.support.status)?this.modelDetail(c,id):this.modelAction(c,id,'switch');});}
  activateVoice(c,offset,id){this.store.activate(c.s,'voice',id);return this.changed(c,'voice').then(()=>this.voiceStudio(c,Number(offset)||0,'Voice activated. Your character is unchanged.'));}
  async profileAction(c,k,id,v){
    const p=this.store.get(c.s,k,id);
    switch(v){
      case 'edit':return this.editFields(c,k,id);
      case 'copy':{const r=this.store.duplicate(c.s,k,id);return this.detail(c,k,r.id);}
      case 'export':{const fresh=this.store.get(c.s,k,id);return this.send(c,page(embed('Export','Configuration only. Audio is not embedded.'),[],[jsonFile(`${k}.json`,k==='voice'?{schema:1,kind:'voice',data:Object.fromEntries(Object.keys(fields.voice).map(key=>[key,fresh[key]??''])),native:fresh.native??{},post:fresh.post??{}}:this.store.export(c.s,k,id))]));}
      case 'history':return this.history(c,k,id);
      case 'preview':return this.preview(c,[this.store.get(c.s,k,id)],false);
      case 'channel':return this.confirm(c,'Voice channel preview','Anyone in your current voice channel can hear this recording.',y=>this.preview(y,[this.store.get(y.s,k,id)],true));
      case 'guidance':return this.modal(c,'Native reference guidance',[{key:'scale',max:8,value:String(p.native?.guidanceScale??1.5),required:true}],async(y,v)=>{const n=Number(v.scale);ensure(v.scale.trim()&&Number.isFinite(n)&&n>=1&&n<=2,'Enter a number from 1 to 2.');this.store.update(y.s,k,id,{},p.rev,{native:{guidanceScale:n}});return this.detail(y,k,id,await this.changed(y,k));});
      case 'audio':return this.confirm(c,'Export private reference','Only export recordings you have permission to share.',async y=>{const r=this.store.get(y.s,k,id);return this.send(y,page(embed('Reference recording','Private attachment. Discord stores uploaded files.'),[],[{attachment:await this.audio.bytes(r.reference),name:'reference.wav'}]));});
      case 'delete':return this.confirm(c,'Delete profile',`Delete ${p.name}? This removes its history and active selection.`,async y=>{this.admin(y);const old=this.store.remove(y.s,k,id,p.rev);if(k==='voice'&&old.reference&&!this.store.list(y.s,'voice',{limit:100}).some(r=>r.reference===old.reference))await this.audio.delete(old.reference);const msg=await this.changed(y,k);return k==='voice'?this.voiceStudio(y,0,msg):this.profiles(y,k);});
    }
  }
  editFieldModal(c,k,id,key){const p=this.store.get(c.s,k,id);return this.modal(c,'Edit '+label(key),[{key,max:fields[k][key],long:fields[k][key]>100,value:p[key],required:key==='name',placeholder:key==='language'?languages.join(', '):key==='backchannel'?'low / mid / high':key==='gender'?'female / male / empty':undefined}],async(y,v)=>{this.store.update(y.s,k,id,v,p.rev);const msg=await this.changed(y,k);return this.detail(y,k,id,msg);});}
  restoreVersionConfirm(c,k,id,v){const p=this.store.get(c.s,k,id);return this.confirm(c,'Restore version',`Restore version ${v}?`,async y=>{ensure(this.store.get(y.s,k,id).rev===p.rev,'Profile changed; reopen history.');this.store.revert(y.s,k,id,Number(v));return this.send(y,note(await this.changed(y,k)));});}
  pickCompare(c,first,id){return first?this.preview(c,[this.store.get(c.s,'voice',first),this.store.get(c.s,'voice',id)],false):this.compare(c,id);}
  setAdaptationMode(c,v){this.store.personality(c.s,{mode:v});return this.changed(c,'personality').then(msg=>this.send(c,note(msg)));}
  editStableModal(c,k){const p=this.store.prefs(c.s);return this.modal(c,'Edit '+label(k),[{key:k,max:fields.personality[k],value:p.stable[k],long:true}],async(y,v)=>{this.store.personality(y.s,{stable:v});return this.send(y,note(await this.changed(y,'personality')));});}
  setMemoryLimit(c,v){this.store.setPrefs(c.s,{memoryLimit:Number(v)});return this.memoryContext(c);}
  setMemoryChars(c,v){this.store.setPrefs(c.s,{memoryChars:Number(v)});return this.memoryContext(c);}
  openPerson(c,name){return this.memories(c,{about:name});}
  confirmRestorePersonality(c,id){return this.confirm(c,'Restore personality','The active character and voice are retained.',this.go('restorePersonality',id));}  async send(c,p){
    const {i}=c;
    // Callers keep the old page()/note() shape: the first embed is the view
    // model and content is a status note. Only Components V2 is sent.
    const view=p.embeds?.[0]??(p.content?{description:p.content}:null);
    const note=p.embeds?.length&&p.content?p.content:'';
    const controls=p.components?.length?p.components:[this.recoveryNav(c)];
    const payload=render(view??{},controls,p.files,{note});
    let result;
    // Discord only accepts the ephemeral flag when deferring; the Components V2
    // flag belongs on the message edit that actually carries the components.
    if(i.deferred||i.replied)result=await i.editReply({...payload,attachments:[],flags:IS_COMPONENTS_V2});
    else if(c.fromMessage)result=await i.update({...payload,attachments:[]});
    else result=await i.reply({...payload,flags:E|IS_COMPONENTS_V2});
    this.invalidate(c.sourceGroup);c.sourceGroup=null;
    this.trackLive(c,{view:view??{},controls,files:p.files,note});
    return result;
  }
  async defer(c){if(!c.i.deferred&&!c.i.replied){if(c.fromMessage)await c.i.deferUpdate();else await c.i.deferReply({flags:E});}}
  // Long running operations may acknowledge via deferUpdate before editing the source.
  // A slash command without an originating message still gets a private reply.
  admin(c){ensure(c.admin,'Administrator permission required.');}
  settingScope(c,k,d){return (d.scope??(settingKeys.Performance.includes(k)?'bot':'guild'))==='bot'?'@bot':c.guild;}
  mayEdit(c,k,d){const scopeType=d.scope??(settingKeys.Performance.includes(k)?'bot':'guild');return ['bot','guild'].includes(scopeType)&&c.admin&&(scopeType!=='bot'||c.operator);}
  authorizeSetting(c,k,d){ensure(this.mayEdit(c,k,d),'Authorized bot operator or server administrator required.');}
  async sessionInputs(guildId,userId,{group=false,participants=[]}={}){
    const s=scope(guildId,userId),snap=this.store.snapshot(s);
    const inherited=this.runtime.serverName?.(guildId);
    const language=snap.character?.language??'en';
    const brief=group?this.store.groupBriefing(guildId,participants,{language}):this.store.memoryBriefing(s,{language});
    return {
      ...snap,character:inherited&&snap.character?{...snap.character,name:inherited}:snap.character,
      memoryBrief:brief.text,memoryIds:brief.ids??[],participants:group?participants:[],
      reference:snap.voice?.reference?await this.audio.bytes(snap.voice.reference):null,
      serverSettings:this.store.globals(guildId),botSettings:this.store.globals('@bot'),
      botName:inherited||this.store.identity().name,languageMode:this.runtime.languageMode?.()??'auto'
    };
  }
  noteSession(guildId,userId,seconds){return this.store.recordSession(scope(guildId,userId),seconds);}
  captureText(guildId,userId,text,name=''){return this.store.captureText(scope(guildId,userId),text,{name});}
  offerMemory(guildId,userId,input,options){return this.store.offerMemory(scope(guildId,userId),input,options);}
  observeAdaptation(guildId,userId,observation){return this.store.observeAdaptation(scope(guildId,userId),observation);}
  async locked(c,key,fn){ensure(!this.busy.has(key),'An operation is already in progress. Try again shortly.');this.busy.add(key);try{return await fn();}finally{this.busy.delete(key);}}
  async changed(c,domain){await this.defer(c);if(!this.runtime.changed)return 'Saved. Applied on the next session after host integration.';try{const result=await this.runtime.changed({scope:c.s,guildId:c.guild,userId:c.user,domain,snapshot:()=>this.store.snapshot(c.s)});return result?.applied===true?'Saved and applied.':'Saved; runtime application pending (next session or reload).';}catch{return 'Saved; the runtime could not apply the change. Reopen or restart the session.';}}
  modal(c,title,spec,submit){ensure(spec.length<=5,'A modal may have at most 5 inputs.');const id=this.register(c,async x=>{await this.defer(x);const vals=Object.fromEntries(spec.map(f=>[f.key,x.i.fields.getTextInputValue(f.key)]));return submit(x,vals);},c.sourceGroup??c.group);return c.i.showModal({title:cut(title,45),custom_id:id,components:spec.map(f=>row({type:4,custom_id:f.key,label:cut(f.label??label(f.key),45),style:f.long?2:1,required:f.required??false,max_length:f.max??500,...(f.value?{value:cut(f.value,f.max??500)}:{}),...(f.placeholder?{placeholder:cut(f.placeholder,100)}:{})}))});}
  confirm(c,title,description,fn,cancel=this.go('dashboard')){const ok=fn?.route?this.go('runAction',...fn.route):async x=>{await this.defer(x);return fn(x);};return this.send(c,page(embed(title,description),[row(this.button(c,'Confirm',ok,4),this.button(c,'Cancel',cancel))]));}
  async handle(i){const slash=i.isChatInputCommand?.()&&names.includes(i.commandName);const component=(i.isButton?.()||i.isStringSelectMenu?.()||i.isModalSubmit?.())&&i.customId?.startsWith('hst:');if(!slash&&!component)return false;let c,lockedGroup;try{c=this.context(i);if(component){
    const selection=this.selectFrom(i.customId);
    if(selection){
      const [method,...args]=selection,value=i.values?.[0];
      ensure(typeof value==='string','Invalid selection.');
      lockedGroup='select:'+(i.message?.id??i.customId);
      ensure(!this.pageBusy.has(lockedGroup),'This menu is already processing an action.');
      this.pageBusy.add(lockedGroup);c.authorized=true;c.sourceGroup=null;
      this.store.bootstrap(c.s);
      await this[method](c,...args,value);
      return true;
    }
    const route=this.routeFrom(i.customId);
    if(route){
      const [method,...args]=route;
      lockedGroup='route:'+(i.message?.id??i.customId);
      ensure(!this.pageBusy.has(lockedGroup),'This menu is already processing an action.');
      this.pageBusy.add(lockedGroup);c.authorized=true;c.sourceGroup=null;
      // A routed click can be the first interaction after a restart, so make
      // sure this user's scope is initialized before the page reads it.
      this.store.bootstrap(c.s);
      await this[method](c,...args);
      return true;
    }
    const a=this.actions.get(i.customId);ensure(a&&a.expires>Date.now()&&a.user===c.user&&a.guild===c.guild,'This control has expired or belongs to another user. Reopen Studio with /dashboard.');ensure(!this.pageBusy.has(a.group),'This menu is already processing an action.');lockedGroup=a.group;this.pageBusy.add(lockedGroup);c.sourceGroup=a.group;c.authorized=true;if(i.isModalSubmit?.())this.actions.delete(i.customId);await a.fn(c);return true;
  }c.authorized=true;this.store.bootstrap(c.s);switch(i.commandName){case 'dashboard':if(i.options.getAttachment('restore')){await this.defer(c);const doc=await this.readJSON(i.options.getAttachment('restore'));await this.confirm(c,'Restore personal backup','Merge imported characters and memories and restore personality and privacy settings. The current voice stays unchanged.',async x=>{const r=this.store.importPersonal(x.s,doc);return this.send(x,note(`Imported ${r.characters} characters and ${r.memories} memories. `+await this.changed(x,'restore')));});}else await this.dashboard(c);break;case 'character':if(i.options.getAttachment('import_file')){await this.defer(c);const doc=await this.readJSON(i.options.getAttachment('import_file'));const r=this.store.import(c.s,'character',doc);await this.detail(c,'character',r.id);}else await this.profiles(c,'character');break;case 'personality':await this.personalityCommand(c);break;case 'settings':await this.settings(c);break;case 'memory':await this.memoryCommand(c);break;case 'voice':await this.voiceCommand(c);break;case 'model':await this.modelStudio(c,i.options.getString('model')??'');break;}return true;}catch(e){if(!(e instanceof UserError))this.log({event:'studio-error',type:e?.name??'Error',message:String(e?.rawError?JSON.stringify(e.rawError):e?.message??'').slice(0,300),command:i.commandName??i.customId??''});const p=note(e instanceof UserError?e.message:'Operation failed. Check the local bot log and try again.');try{if(c?.authorized)await this.send(c,p);else await i.reply({...render({description:p.content??'Operation failed.'}),flags:E|IS_COMPONENTS_V2});}catch{}return true;}finally{if(lockedGroup)this.pageBusy.delete(lockedGroup);}}
  async readJSON(a){const dir=await mkdtemp(join(tmpdir(),'haru-json-'));try{const p=join(dir,'input.json');await downloadAttachment(a,p,8*1024*1024);try{return JSON.parse(await readFile(p,'utf8'));}catch{fail('Invalid JSON export file.');}}finally{await rm(dir,{recursive:true,force:true});}}
  async callAction(c,action){
    const fn=action==='join'?this.runtime.joinCall:this.runtime.leaveCall;
    ensure(typeof fn==='function','Live voice is not connected to this bot runtime.');
    await this.defer(c);
    const notify=content=>c.i.editReply({...render({description:content}),attachments:[],flags:IS_COMPONENTS_V2});
    const message=await fn.call(this.runtime,c.i,notify);
    return this.dashboard(c,message);
  }
  async dashboard(c,message=''){
    await this.defer(c);const p=this.store.prefs(c.s);let status={};
    try{status=await this.runtime.status?.({guildId:c.guild,userId:c.user})??{};}catch{}
    let ready='Unknown';try{ready=(await this.haru.ready()).ready?'Ready':'Loading / unavailable';}catch{ready='Backend unreachable';}
    const name=k=>p[k]?this.store.get(c.s,k,p[k]).name:'Not selected';
    const safe=['llm','audioModel','voiceChannel','conversation','gpu','vram','loading'].map(k=>[label(k),typeof status[k]==='string'||typeof status[k]==='number'?String(status[k]):'Not reported']);
    const rows=[];
    if(this.runtime.liveVoice){
      if(status.inCall&&this.runtime.leaveCall)rows.push(row(this.button(c,'Leave call',this.go('callAction','leave'),4)));
      else if(this.runtime.joinCall&&status.canJoin!==false)rows.push(row(this.button(c,p.voice||status.voiceChannel==='Group voice call'?'Join call':'Set up voice',this.go('callJoin'),1)));
    }
    rows.push(row(this.button(c,'Voice',this.go('voiceStudio')),this.button(c,'Character',this.go('profiles','character')),this.button(c,'Personality',this.go('personality'))),row(this.button(c,'Memory',this.go('memories')),this.button(c,'Settings',this.go('settings')),this.button(c,'Model Studio',this.go('modelStudio')),this.button(c,'Diagnostics',this.go('diagnostics'))),row(this.button(c,'Personal backup',this.go('exportPersonalBackup'))));
    return this.send(c,{...page(embed(titles.dashboard,'Personal profile • Private Discord controls'+(this.runtime.liveVoice?'\nJoin a voice channel and click **Join call** or type **/join**. Kiku processes your microphone live without saving recordings. Use **/leave** to stop.':''),[['Character',name('character')],['Voice',name('voice')],['Memory',callMemoryOn(p)?'Voice memory on':'Voice memory off'],['Adaptation',p.mode],['Speech backend',ready],...safe]),rows),...(message?{content:cut(message,1500)}:{})});
  }
  modelApi(){ensure(this.runtime.models,'Model Studio is not connected to the model runtime. Start the bot with START.cmd.');return this.runtime.models;}
  modelSize(m){return (m.files??[]).reduce((n,f)=>n+(f.size??0),0);}
  modelState(m){return m.support.status==='blocked'?'unavailable':m.active?'active':m.loaded?'loaded':m.installed?'installed':'download';}
  async modelStudio(c,requested='',status=''){
    await this.defer(c);
    if(!this.runtime.models)return this.send(c,page(embed(titles.model,'Model switching is not connected to this bot runtime. Start the bot with START.cmd.'),[this.nav(c)]));
    const api=this.modelApi();let models;
    try{models=await api.list();}catch{return this.send(c,page(embed(titles.model,'The model runtime did not report its catalog. Open /model again after the bot finishes starting.'),[this.nav(c)]));}
    if(requested){const q=requested.trim().toLowerCase();const m=models.find(x=>x.id===q||x.short.toLowerCase()===q||x.label.toLowerCase()===q);ensure(m,'Unknown model "'+cut(requested,40)+'". Open /model to browse available models.');return this.modelDetail(c,m.id);}
    let current={label:'Unknown',loaded:false};try{current=await api.current();}catch{}
    const active=models.find(m=>m.active);
    const options=[...models].sort((a,b)=>(Number(b.active)-Number(a.active))||(Number(b.installed)-Number(a.installed))).slice(0,25).map(m=>({label:cut((m.active?'✓ ':'')+m.label,100),value:m.id,description:cut(m.quantization+' · '+this.modelState(m)+(m.support.status==='blocked'?' — no verified runtime':''),100),default:m.active===true}));
    const rows=[];
    if(options.length)rows.push(row(this.select(c,'Choose a model',options,this.goSelect('modelPick'))));
    const acts=[];
    if(active?.loaded)acts.push(this.button(c,'Reload',this.go('modelAction',active.id,'reload')),this.button(c,'Benchmark',this.go('modelAction',active.id,'benchmark')));
    if(models.some(m=>m.installed&&!m.active))acts.push(this.button(c,'Remove model',this.go('modelRemove')));
    acts.push(this.button(c,'Refresh',this.go('modelStudio')));
    rows.push(row(...acts.slice(0,5)));
    rows.push(row(this.button(c,current.autoDegrade===false?'Enable auto-fallback':'Disable auto-fallback',this.go('modelFallback',current.autoDegrade===false)),this.button(c,'Compare',this.go('modelCompare')),this.button(c,'Details',this.go('modelActiveDetails')),this.button(c,'Dashboard',this.go('dashboard'))));
    const bench=active?.benchmark;
    const measured=bench?'RTF '+(bench.rtf??'?')+' · first audio '+(bench.firstAudioMs??'?')+' ms · P95 '+(bench.frameMs?.p95??'?')+' ms · GPU peak '+(bench.gpuPeak?.usedMax??'?')+' MiB':'Not measured yet';
    const fields=[
      ['Current',current.label??active?.label??'None'],
      ['State',current.loaded?'Loaded':current.lastError?'Not loaded — '+current.lastError:'Not loaded'],
      ['Switching',current.switching?'Yes — one switch at a time':'No'],
      ['Backend',active?active.backend+' · '+active.quantization:'—'],
      ['VRAM',current.gpu?current.gpu.used+' / '+current.gpu.total+' MiB used ('+Math.round(current.gpu.used/current.gpu.total*100)+'%) · '+current.gpu.free+' MiB free · '+current.gpu.util+'% GPU load':'Not reported'],
      ['Benchmark',measured],
      ['Capabilities',active?'Full duplex: '+(active.capabilities?.fullDuplex?'yes':'no')+' · Voice cloning: '+(active.capabilities?.voiceCloning?'yes':'no')+' · Character cards: '+(active.capabilities?.characterCards?'yes':'no'):'—'],
      ['Languages',active?.languages?.join(', ')??'—'],
      ['Licence',active?.license??'—']
    ];
    const degraded=current.degraded;
    if(degraded)fields.push(['Fallback active',(degraded.toLabel??degraded.to)+' is loaded instead of '+(degraded.fromLabel??degraded.from)+'. '+degraded.reason]);
    fields.push(['Automatic fallback',(current.autoDegrade===false?'Off':'On')+' - '+(current.autoDegrade===false?'the saved selection stays loaded':'uses the saved model or a smaller installed quantization when VRAM is low; never a larger one')]);

    const blocked=models.filter(m=>m.support.status==='blocked');
    if(blocked.length)fields.push(['Not usable on this PC',blocked.map(m=>m.short+': '+m.support.reason).join('\n')]);
    const summary=models.map(m=>(m.active?'▶':m.installed?'•':'○')+' '+m.label+' — '+this.modelState(m)).join('\n');
    const description='One model is loaded at a time. Switching unloads the current model, verifies GPU memory release, loads the new model, and restores the previous model if loading fails. Characters, voices, memories and personality profiles are never changed by a model switch.'+(status?'\n\n'+status:'');
    return this.send(c,page(embed(titles.model,description,[['Catalogue',summary||'No models reported'],...fields]),rows));
  }
  async modelCompare(c){
    await this.defer(c);
    const api=this.modelApi();
    let models;try{models=await api.list();}catch{return this.send(c,page(embed('Compare installed models','The model runtime did not report its catalog. Open /model again after the bot finishes starting.'),[this.nav(c)]));}
    const all=models.filter(m=>m.installed&&['supported','experimental'].includes(m.support.status));
    ensure(all.length,'No installed model is available to compare.');
    const lines=all.map(m=>{
      const b=m.benchmark;
      const measured=b?'RTF '+(b.rtf??'?')+' · first audio '+(b.firstAudioMs??'?')+' ms · P50/P95/P99 '+(b.frameMs?.p50??'?')+'/'+(b.frameMs?.p95??'?')+'/'+(b.frameMs?.p99??'?')+' ms · GPU peak '+(b.gpuPeak?.usedMax??'?')+' MiB':'not measured yet';
      return m.label+(m.active?' (active)':'')+'\n'+m.quantization+' · '+gb(m.sizeOnDisk)+' on disk · estimated '+(m.vramEstimateMb?m.vramEstimateMb+' MiB':'-')+'\n'+measured;
    });
    return this.send(c,page(embed('Compare installed models',lines.join('\n\n'),[['Note','Estimates come from the catalog. Measurements are local runs with the authorized reference recording; they are not vendor claims.']]),[row(this.button(c,'Back to Model Studio',this.go('modelStudio')),this.button(c,'Dashboard',this.go('dashboard')))]));
  }
  async modelDetail(c,id){
    await this.defer(c);const api=this.modelApi();const models=await api.list();const m=models.find(x=>x.id===id);ensure(m,'Unknown model.');
    const usable=['supported','experimental'].includes(m.support.status);const size=this.modelSize(m);
    const fs=[['Status',m.support.status==='blocked'?'Unavailable on this PC':m.active&&m.loaded?'Active and loaded':m.installed?'Installed, not loaded':'Download required'],['Why',m.support.reason],['Download size',size?gb(size):'—'],['Quantization',m.quantization],['Backend',m.backend],['Licence',m.license],['Languages',m.languages?.join(', ')??'—'],['Full duplex',m.capabilities?.fullDuplex?'Yes':'No'],['Voice cloning',m.capabilities?.voiceCloning?'Yes — a reference recording is required':'No'],['Character cards',m.capabilities?.characterCards?'Yes':'No'],['German',m.capabilities?.german?'Yes':'No'],['Estimated VRAM',m.vramEstimateMb?(m.vramEstimateMb/1024).toFixed(1)+' GB':'—']];
    if(m.benchmark)fs.push(['Measured','RTF '+(m.benchmark.rtf??'?')+' · first audio '+(m.benchmark.firstAudioMs??'?')+' ms · P50/P95/P99 '+(m.benchmark.frameMs?.p50??'?')+'/'+(m.benchmark.frameMs?.p95??'?')+'/'+(m.benchmark.frameMs?.p99??'?')+' ms · GPU peak '+(m.benchmark.gpuPeak?.usedMax??'?')+' MiB']);
    const rows=[];
    if(usable){
      if(!m.installed)rows.push(row(this.button(c,'Download '+gb(size),this.go('modelAction',id,'install'),1)));
      else if(!m.active)rows.push(row(this.button(c,'Switch to this model',this.go('modelAction',id,'switch'),1)));
      else rows.push(row(this.button(c,'Reload',this.go('modelAction',id,'reload')),this.button(c,'Benchmark',this.go('modelAction',id,'benchmark'))));
    }
    rows.push(row(this.button(c,'Back to Model Studio',this.go('modelStudio')),this.button(c,'Dashboard',this.go('dashboard'))));
    return this.send(c,page(embed(m.label,usable?m.support.reason:'This model cannot run here yet. No download or load control is shown.',fs),rows));
  }
  async modelProgress(c,title,m,fn){
    let last=0;
    const report=async p=>{
      if(p.phase==='download'){const now=Date.now();if(now-last<1500)return;last=now;}
      const total=(m.files??[]).reduce((n,f)=>n+(f.size??0),0);
      const text=p.phase==='download'?title+': '+Math.round((p.percent??0)*100)+'% · '+gb(p.received??0)+' / '+gb(p.total||total)+(p.speed?' · '+(p.speed/1048576).toFixed(1)+' MB/s':''):
        p.phase==='unload'?'Unloading the previous model and verifying GPU memory release…':
        p.phase==='load'?'Loading '+(p.label??m.label)+'…':
        p.phase==='ready'?(p.label??m.label)+' is ready.':
        p.phase==='rollback'?'The new model failed. Restoring the previous model…':
        p.phase==='installed'?m.label+' downloaded and verified.':'Preparing the model…';
      await c.i.editReply({...renderNote(text),attachments:[],flags:IS_COMPONENTS_V2}).catch(()=>{});
    };
    await report({phase:'start'});
    return fn(report);
  }
  async modelAction(c,id,action){
    // Acknowledge before the slow model work so Discord never reports a timeout.
    await this.defer(c);
    ensure(c.operator||c.admin,'Authorized bot operator or server administrator required to change the model.');
    const api=this.modelApi();
    return this.locked(c,'model:switch',async()=>{
      const m=(await api.list()).find(x=>x.id===id);ensure(m,'Unknown model.');
      ensure(['supported','experimental'].includes(m.support.status),m.label+' cannot run on this PC: '+m.support.reason);
      if(action==='benchmark'){
        ensure(m.active&&m.loaded,'Load this model before benchmarking.');
        const p=this.store.prefs(c.s);ensure(p.voice,'Upload a voice first. The benchmark uses your active voice for realistic conditioning.');
        const v=this.store.get(c.s,'voice',p.voice);ensure(v.reference&&v.consent?.confirmed,'The active voice has no authorized reference recording.');
        const result=await api.benchmark(id,{bytes:await this.audio.bytes(v.reference),card:this.active(c,'character'),personality:p,voice:v});
        return this.modelStudio(c,'','Benchmark saved: RTF '+(result.rtf??'?')+' · first audio '+(result.firstAudioMs??'?')+' ms · P50/P95/P99 '+(result.frameMs?.p50??'?')+'/'+(result.frameMs?.p95??'?')+'/'+(result.frameMs?.p99??'?')+' ms · GPU peak '+(result.gpuPeak?.usedMax??'?')+' MiB · '+result.audioSec+'s audio in '+result.wallSec+'s.');
      }
      if(action==='reload')ensure(m.active&&m.loaded,'Only the loaded model can be reloaded.');
      if(!m.installed){
        await this.modelProgress(c,'Downloading '+m.label,m,p=>api.install(id,p));
        if(action==='install')return this.modelStudio(c,'',m.label+' downloaded and verified. Select it to switch.');
      }
      const result=await this.modelProgress(c,'Loading '+m.label,m,p=>api.activate(id,{onProgress:p,force:action==='reload'}));
      return this.modelStudio(c,'',result?.degraded?m.label+' did not fit in the free VRAM. '+(result.model?.label??'A smaller model')+' is loaded for now; the saved selection stays '+m.label+'. Automatic fallback restores it when the GPU has headroom and never switches above it.':m.label+' is active. Characters, voices, memories and personality profiles are unchanged.');
    });
  }
  async modelFallback(c,on){
    await this.defer(c);ensure(c.operator||c.admin,'Authorized bot operator or server administrator required to change the model.');
    const api=this.modelApi();ensure(api.setAutoDegrade,'Automatic fallback is not available in this runtime.');
    await api.setAutoDegrade(!!on);
    return this.modelStudio(c,'','Automatic fallback '+(on?'enabled. It only ever uses the saved model or a smaller installed quantization.':'disabled. The saved selection stays loaded whenever it fits.'));
  }
  async modelRemove(c){
    await this.defer(c);const api=this.modelApi();const models=(await api.list()).filter(m=>m.installed&&!m.active);
    if(!models.length)return this.modelStudio(c,'','No downloaded model can be removed while it is active.');
    return this.send(c,page(embed('Remove model','Only downloaded, inactive models are listed. Character and voice data are not affected; model files can be downloaded again later.'),[row(this.select(c,'Choose a downloaded model to remove',models.slice(0,25).map(m=>({label:m.label,value:m.id,description:gb(m.sizeOnDisk)})),(x,id)=>{const m=models.find(v=>v.id===id);return this.confirm(x,'Remove model','Delete '+m.label+' ('+gb(m.sizeOnDisk)+') from disk?',async y=>{await api.remove(id);return this.modelStudio(y,'',m.label+' removed.');});})),this.nav(c)]));
  }
  async diagnostics(c){await this.defer(c);let info={};try{info=await this.runtime.status?.({guildId:c.guild,userId:c.user})??{};}catch{}return this.send(c,page(embed('Diagnostics','Only allowlisted status values are displayed. No tokens, raw logs or private configuration.',[['Runtime integration',this.runtime.changed?'Host callback registered':'Host callback missing'],['Voice preview',this.runtime.preview?'Host preview registered':'Not connected'],['GPU',cut(info.gpu??'Not reported',200)],['VRAM',cut(info.vram??'Not reported',200)]]),[this.nav(c)]));}
  async profiles(c,k,offset=0){
    if(k==='voice')return this.voiceStudio(c,offset);
    const active=this.store.prefs(c.s)[k],items=this.store.list(c.s,k,{offset,limit:25});
    const rows=[this.nav(c)];
    if(items.length)rows.push(row(this.select(c,'Open saved profile',items.map(p=>({label:(p.id===active?'✓ ':'')+p.name,value:p.id})),this.goSelect('detail',k))));
    rows.push(row(this.button(c,'Create',this.go('createCharacterModal',k),1),this.button(c,'Import',this.go('importCharacterModal',k))));
    if(offset||items.length===25)rows.push(row(...(offset?[this.button(c,'Previous',this.go('profiles',k,Math.max(0,offset-25)))]:[]),...(items.length===25?[this.button(c,'Next page',this.go('profiles',k,offset+25))]:[])));
    return this.send(c,page(embed(titles[k],`Saved profiles: page ${offset/25+1}. Character selection is independent of voice.\nActive: ${active?this.store.get(c.s,k,active).name:'Not selected'}`),rows));
  }
  voiceList(c){return this.store.list(c.s,'voice',{limit:100}).filter(v=>v.reference&&v.consent?.confirmed);}
  async voiceStudio(c,offset=0,status=''){
    const activeId=this.store.prefs(c.s).voice,all=this.voiceList(c),active=all.find(v=>v.id===activeId),items=all.slice(offset,offset+25);
    if(offset&&!items.length)return this.voiceStudio(c,Math.max(0,offset-25),status);
    const rows=[];
    if(items.length)rows.push(row(this.select(c,'Select active voice',items.map(v=>({label:v.name,value:v.id,description:v.id===activeId?'Currently active':'Activate this voice',default:v.id===activeId})),this.goSelect('activateVoice',offset))));
    rows.push(row(this.button(c,'Upload voice',this.go('voiceUploadModal'),active?2:1),...(active?[...(this.runtime.joinCall?[this.button(c,'Join call',this.go('callAction','join'),1)]:[]),this.button(c,'Preview',this.go('previewActiveVoice')),this.button(c,'Preview in call',this.go('confirmVoicePreview'))]:[])));
    if(all.length)rows.push(row(this.button(c,'Manage profiles',this.go('voiceManage')),...(all.length>=2?[this.button(c,'Compare voices',this.go('compare'))]:[]),this.button(c,'Import help',this.go('importHelp',offset))));
    if(offset||offset+25<all.length)rows.push(row(...(offset?[this.button(c,'Previous',this.go('voiceStudio',offset-25))]:[]),...(offset+25<all.length?[this.button(c,'Next page',this.go('voiceStudio',offset+25))]:[])));
    rows.push(this.nav(c));
    const liveHint=this.runtime.liveVoice?'\nFor a real conversation, click **Join call** or use **/join**. Previews only play a short sample.':'';
    const architectureHint=this.runtime.voiceMode?.()==='cascade'?'\nThese profiles are for speech-to-speech. Cascade uses the TTS voice and presets selected in the desktop app under **Voices**.':'';
    const description=all.length?(active?`**Active voice: ${active.name}**\nSelect a different voice, listen to a private preview, or play a preview in your current voice channel.`:'**No active voice.**\nChoose a saved voice from the dropdown above the buttons.'):'**No voice profiles yet.**\nClick **Upload voice**, choose a clean recording of one speaker ('+REFERENCE_FORMATS+' · Audio only · 3–180 seconds), then confirm permission. Your first voice is activated automatically.\nIf the upload dialog is unavailable, use /voice upload.';
    return this.send(c,{...page(embed(titles.voice,description+architectureHint+liveHint,[['Saved voices',String(all.length)],['Character','Unchanged when switching voices']]),rows),...(status?{content:cut(status,1500)}:{})});
  }
  async voiceManage(c,offset=0){
    const all=this.voiceList(c),items=all.slice(offset,offset+25),rows=[];
    if(items.length)rows.push(row(this.select(c,'Open saved profile',items.map(v=>({label:v.name,value:v.id})),this.goSelect('detail','voice'))));
    if(offset||offset+25<all.length)rows.push(row(...(offset?[this.button(c,'Previous',this.go('voiceManage',offset-25))]:[]),...(offset+25<all.length?[this.button(c,'Next page',this.go('voiceManage',offset+25))]:[])));
    rows.push(row(this.button(c,'Back to Voice Studio',this.go('voiceStudio')),this.button(c,'Dashboard',this.go('dashboard'))));
    return this.send(c,page(embed('Manage voices','Select a profile to rename, edit, duplicate, export or delete it. Your active voice is not changed by opening a profile.'),rows));
  }
  async voiceUploadModal(c){
    const id=this.register(c,async x=>{
      const files=x.i.fields.getUploadedFiles?.('audio',true);
      ensure(files?.size===1,'Select exactly one reference recording. You can also use /voice upload.');
      const a=files.first();
      const consent=x.i.fields.getCheckbox?.('permission')===true;
      const name=x.i.fields.getTextInputValue('name').trim()||cut(a.name.replace(/\.[^.]+$/,''),80);
      return this.upload(x,a,consent,{name,language:''});
    },c.sourceGroup??c.group);
    try{return await c.i.showModal({title:'Upload a voice',custom_id:id,components:[
      {type:18,label:'Voice name (optional)',component:{type:4,custom_id:'name',style:1,required:false,max_length:80,placeholder:'e.g. Amy'}},
      {type:18,label:'Reference recording',description:REFERENCE_FORMATS+' · Audio only · 3–180 seconds · 20 MB max',component:{type:19,custom_id:'audio',required:true,min_values:1,max_values:1}},
      {type:18,label:'Voice permission',description:'I have permission from the voice owner and this recording contains only one speaker.',component:{type:23,custom_id:'permission',default:false}}
    ]});}catch(e){this.actions.delete(id);if(c.i.replied||c.i.deferred)throw e;return this.voiceStudio(c,0,'Upload dialog unavailable. Use /voice upload with an audio file and permission confirmation.');}
  }
  async confirmVoicePreview(c){
    if(!this.store.prefs(c.s).voice)return this.voiceStudio(c,0,'Upload or select a voice first.');
    return this.confirm(c,'Play voice in your call','The bot will join your current voice channel, play one sample, and leave. Everyone in the call can hear it.',x=>this.preview(x,[this.active(x,'voice')],true),this.go('voiceStudio'));
  }
  active(c,k){const id=this.store.prefs(c.s)[k];ensure(id,`Select an active ${k} first.`);return this.store.get(c.s,k,id);}
  async detail(c,k,id,status=''){const p=this.store.get(c.s,k,id),active=this.store.prefs(c.s)[k]===id;const fs=Object.keys(fields[k]).map(key=>[label(key),p[key]||'—']);if(k==='voice')fs.push(['Reference',p.reference?`${p.quality?.seconds??'?'} seconds · permission confirmed`:'Missing'],['Voice language', 'Recording metadata only; conversation language is set in Character Studio.'],['Native guidance scale',String(p.native?.guidanceScale??1.5)],['Quality warnings',(p.quality?.warnings??[]).join('\n')||'None reported'],['Pitch and speed','No native controls; external processing not enabled.']);const actions=[{label:'Edit profile fields',value:'edit'},{label:'Duplicate',value:'copy'},{label:'Export configuration',value:'export'}];if(k==='character')actions.push({label:'Version history / revert',value:'history'});if(k==='voice')actions.push({label:'Preview as audio attachment',value:'preview'},{label:'Preview in your voice channel',value:'channel'},{label:'Reference guidance scale (native)',value:'guidance'},{label:'Export reference recording',value:'audio'});if(c.admin)actions.push({label:'Delete profile',value:'delete'});const rows=[this.nav(c),row(this.button(c,active?'Active':'Activate',this.go('activateProfile',k,id),active?2:1),this.button(c,'Back',this.go('manageProfiles',k)),...(k==='voice'?[this.button(c,'Preview',this.go('previewProfile',k,id))]:[])),row(this.select(c,'Profile actions',actions,async(x,v)=>{switch(v){case 'edit':return this.editFields(x,k,id);case 'copy':{const r=this.store.duplicate(x.s,k,id);return this.detail(x,k,r.id);}case 'export':{const fresh=this.store.get(x.s,k,id);return this.send(x,page(embed('Export','Configuration only. Audio is not embedded.'),[],[jsonFile(`${k}.json`,k==='voice'?{schema:1,kind:'voice',data:Object.fromEntries(Object.keys(fields.voice).map(key=>[key,fresh[key]??''])),native:fresh.native??{},post:fresh.post??{}}:this.store.export(x.s,k,id))]));}case 'history':return this.history(x,k,id);case 'preview':return this.preview(x,[this.store.get(x.s,k,id)],false);case 'channel':return this.confirm(x,'Voice channel preview','Anyone in your current voice channel can hear this recording.',y=>this.preview(y,[this.store.get(y.s,k,id)],true));case 'guidance':return this.modal(x,'Native reference guidance',[{key:'scale',max:8,value:String(p.native?.guidanceScale??1.5),required:true}],async(y,v)=>{const n=Number(v.scale);ensure(v.scale.trim()&&Number.isFinite(n)&&n>=1&&n<=2,'Enter a number from 1 to 2.');this.store.update(y.s,k,id,{},p.rev,{native:{guidanceScale:n}});return this.detail(y,k,id,await this.changed(y,k));});case 'audio':return this.confirm(x,'Export private reference','Only export recordings you have permission to share.',async y=>{const r=this.store.get(y.s,k,id);return this.send(y,page(embed('Reference recording','Private attachment. Discord stores uploaded files.'),[],[{attachment:await this.audio.bytes(r.reference),name:'reference.wav'}]));});case 'delete':return this.confirm(x,'Delete profile',`Delete ${p.name}? This removes its history and active selection.`,async y=>{this.admin(y);const old=this.store.remove(y.s,k,id,p.rev);if(k==='voice'&&old.reference&&!this.store.list(y.s,'voice',{limit:100}).some(r=>r.reference===old.reference))await this.audio.delete(old.reference);const msg=await this.changed(y,k);return k==='voice'?this.voiceStudio(y,0,msg):this.profiles(y,k);});}}))];return this.send(c,{...page(embed(p.name,active?'Active profile':'Saved profile',fs),rows),...(status?{content:status}:{})});}
  async editFields(c,k,id){const p=this.store.get(c.s,k,id);return this.send(c,page(embed('Edit '+p.name,'Choose an individual field to edit. Other fields and the active voice/character are not changed.'),[row(this.select(c,'Choose field',Object.keys(fields[k]).map(key=>({label:label(key),value:key})),this.goSelect('editFieldModal',k,id))),row(this.button(c,'Back to profile',this.go('detail',k,id)),this.button(c,'Dashboard',this.go('dashboard')))]));}
  async history(c,k,id){const p=this.store.get(c.s,k,id),history=this.store.history(c.s,k,id);return this.send(c,page(embed('Version history',history.length?'Select a version to restore; the current version is retained in history.':'No earlier versions.'),[...(history.length?[row(this.select(c,'Restore version',history.map(r=>({label:`Version ${r.rev} · ${new Date(r.updated).toISOString().slice(0,16)}`,value:String(r.rev)})),(x,v)=>this.confirm(x,'Restore version',`Restore version ${v}?`,async y=>{ensure(this.store.get(y.s,k,id).rev===p.rev,'Profile changed; reopen history.');this.store.revert(y.s,k,id,Number(v));return this.send(y,note(await this.changed(y,k)));})))]:[]),this.nav(c)]));}
  async voiceCommand(c){const o=c.i.options;switch(o.getSubcommand()){case 'studio':return this.profiles(c,'voice');case 'upload':return this.upload(c,o.getAttachment('audio'),o.getBoolean('permission'),{name:o.getString('name')||o.getAttachment('audio').name.replace(/\.[^.]+$/,'').slice(0,80),language:'en'});case 'import':{await this.defer(c);const doc=await this.readJSON(o.getAttachment('configuration'));ensure(doc?.schema===1&&doc.kind==='voice'&&doc.data&&typeof doc.data==='object','Invalid voice export.');const n=doc.native?.guidanceScale??1.5;ensure(typeof n==='number'&&Number.isFinite(n)&&n>=1&&n<=2,'Invalid guidance scale.');ensure(Object.keys(doc.post??{}).length===0,'Unsupported external audio processing settings.');return this.upload(c,o.getAttachment('audio'),o.getBoolean('permission'),doc.data,{guidanceScale:n});}case 'preview':if(!this.store.prefs(c.s).voice)return this.voiceStudio(c,0,'Upload or select a voice first.');if(o.getBoolean('channel')===true)return this.confirmVoicePreview(c);return this.preview(c,[this.active(c,'voice')],false);case 'compare':return this.compare(c);case 'describe':if(!this.store.prefs(c.s).voice)return this.voiceStudio(c,0,'Upload or select a voice first. A text description alone does not create a voice.');return this.modal(c,'Describe a voice',[{key:'description',max:500,long:true,required:true}],async(x,v)=>{const p=this.active(x,'voice');this.store.update(x.s,'voice',p.id,v,p.rev);return this.send(x,note('Description saved as metadata only. A reference recording is required; this description does not synthesize or change the voice.'));});}}
  async upload(c,a,consent,data,native={guidanceScale:1.5}){await this.defer(c);return this.locked(c,'upload:'+c.s,async()=>{const result=await this.audio.import(a,consent);let p;const autoActivate=!this.store.prefs(c.s).voice;try{p=this.store.tx(()=>{const v=this.store.create(c.s,'voice',data,{...result,native,post:{}});if(autoActivate)this.store.activate(c.s,'voice',v.id);return v;});}catch(e){await this.audio.delete(result.reference);throw e;}if(autoActivate)await this.changed(c,'voice');return this.voiceStudio(c,0,autoActivate?`Voice saved and activated: ${p.name}.`:`Voice saved: ${p.name}. Your existing active voice is unchanged.`);});}
  async compare(c,first){const vs=this.store.list(c.s,'voice',{limit:100}).filter(v=>v.reference&&v.id!==first);if(vs.length<(first?1:2))return this.voiceStudio(c,0,'Create at least two voice profiles to compare them.');const rows=[];for(let i=0;i<Math.min(vs.length,100);i+=25){rows.push(row(this.select(c,first?'Choose B':'Choose A',vs.slice(i,i+25).map(v=>({label:v.name,value:v.id})),this.goSelect('pickCompare',first))));}return this.send(c,page(embed('A/B voice comparison','Both previews use the same character. Exact wording is not guaranteed for speech-to-speech models.'),[...rows,row(this.button(c,'Back to Voice Studio',this.go('voiceStudio')))]));}
  async preview(c,voices,channel){await this.defer(c);ensure(this.runtime.preview,'Voice preview is not connected to the selected runtime.');if(channel)ensure(await this.runtime.canPlayInVoice?.(c.i)===true,'Join an authorized voice channel first.');return this.locked(c,'preview:gpu',async()=>{const base=this.active(c,'character'),inherited=this.runtime.serverName?.(c.guild),character=inherited?{...base,name:inherited}:base,p=this.store.prefs(c.s),files=[];for(let n=0;n<voices.length;n++){const v=this.store.get(c.s,'voice',voices[n].id);ensure(v.reference&&v.consent?.confirmed,'Voice has no authorized reference.');const result=await this.runtime.preview({guildId:c.guild,userId:c.user,interaction:c.i,character,personality:{...p,languageMode:this.runtime.languageMode?.()??'auto'},voice:v,reference:await this.audio.bytes(v.reference),haru:this.haru,seconds:12,playInChannel:channel,botName:inherited||this.store.identity().name});ensure(result&&Buffer.isBuffer(result.wav)&&result.wav.length>44&&result.wav.length<=8*1024*1024&&result.wav.toString('ascii',0,4)==='RIFF'&&result.wav.toString('ascii',8,12)==='WAVE','Runtime did not return valid preview audio.');if(channel)ensure(result.played===true,'Runtime did not confirm voice channel playback.');files.push({attachment:result.wav,name:`preview-${String.fromCharCode(65+n)}.wav`});}return this.send(c,page(embed('Voice preview',voices.map((v,i)=>`${String.fromCharCode(65+i)}: ${v.name}`).join('\n')+(channel?'\nPlayback confirmed by host.':'')),[row(this.button(c,'Back to Voice Studio',this.go('voiceStudio'),1),this.button(c,'Dashboard',this.go('dashboard')))],files));});}
  async personality(c,status=''){
    const p=this.store.prefs(c.s),proposals=this.store.list(c.s,'proposal',{limit:25});
    const rows=[this.nav(c),row(this.select(c,'Adaptation mode',['manual','adaptive','hybrid'].map(v=>({label:label(v),value:v})),this.goSelect('setAdaptationMode'))),row(this.select(c,'Edit stable personality',Object.keys(fields.personality).map(k=>({label:label(k),value:k})),this.goSelect('editStableModal'))),row(this.button(c,'Change history',this.go('personalityHistory')),this.button(c,'Clear learned layer',this.go('confirmClearLearned')),this.button(c,'Prune stale',this.go('confirmPruneLearned')))];
    const learnedKeys=Object.keys(p.adaptive).filter(k=>p.adaptive[k]);
    const presetSelect=this.select(c,'Apply personality preset',Object.entries(PRESETS).map(([name,v])=>({label:label(name),value:name,description:cut(Object.values(v).join(' '),100)})),this.goSelect('personalityPreset'));
    const traitSelect=learnedKeys.length?this.select(c,'Edit learned trait',learnedKeys.map(k=>({label:label(k),value:k,description:cut(p.adaptive[k],100)})),this.goSelect('learnedTrait')):null;
    rows.push(row(...[presetSelect,traitSelect,this.button(c,'Bond',this.go('bondPage')),this.button(c,'Memory limits',this.go('memoryContext'))].filter(Boolean)));
    if(proposals.length)rows.push(row(this.select(c,'Review proposed change',proposals.map(r=>({label:cut(r.reason,100),value:r.id})),this.goSelect('proposal'))));
    const summary=layer=>Object.entries(layer).filter(([,v])=>v).map(([k,v])=>label(k)+': '+v).join('\n')||'Not configured';
    const learned=Object.entries(p.adaptive).filter(([,v])=>v).map(([k,v])=>{const m=p.adaptiveMeta?.[k];const age=m?.updated?Math.round((Date.now()-m.updated)/86400000):null;return label(k)+': '+v+(m?' ('+Math.round((m.confidence??0.6)*100)+'%'+(age!=null?', '+age+'d':'')+')':'');}).join('\n')||'Not configured';
    const bond=bondAfterIdle(p.bond),mood=p.mood??{},ms=this.store.memoryStats(c.s);
    const brain=[['Role','Friend in a live call: warm, direct, casual'],['Active memories',String(ms.active)+' ('+ms.insights+' insights, '+ms.superseded+' superseded)'],['Recall strength',String(ms.averageRetrievability)+' average retrievability'],['Bond',bond.sessions?`Across all servers · ${bond.sessions} sessions · ${Math.round(bond.seconds/60)} min · ${familiarityLabel(bond.familiarity)} · ${bond.familiarity} / 100`:'No sessions recorded'],['Mood',mood.label?mood.label+(mood.note?' - '+mood.note:''):'Neutral']];
    const view=embed(titles.personality,`Mode: ${p.mode}. Adaptive: 3 distinct observations; hybrid: 5. All learned changes require approval; the stable foundation always takes precedence. Manual mode excludes the learned layer.`,[['Stable foundation',summary(p.stable)],['Learned layer',learned],['Pending proposals',String(proposals.length)],...brain]);
    return this.send(c,{...page(view,[...rows,row(this.button(c,'Memory brain',this.go('memoryStatsPage')),this.button(c,'Mood',this.go('moodEditor')),this.button(c,'Friend prompt',this.go('friendBriefPage')))]),...(status?{content:status}:{})});
  }
  async personalityCommand(c){
    const o=c.i.options,sub=typeof o.getSubcommand==='function'?o.getSubcommand():'studio';
    if(sub==='preset')return this.personalityPreset(c,o.getString('preset'));
    if(sub==='mode'){const mode=o.getString('mode');ensure(['manual','adaptive','hybrid'].includes(mode),'Unknown adaptation mode.');this.store.personality(c.s,{mode});return this.personality(c,await this.changed(c,'personality'));}
    if(sub==='mood')return this.moodCommand(c,o);
    if(sub==='bond')return o.getString('action')==='reset'?this.confirmResetBond(c):this.bondPage(c);
    return this.personality(c);
  }
  async personalityPreset(c,name){
    ensure(Object.hasOwn(PRESETS,String(name??'').toLowerCase()),'Unknown personality preset.');
    return this.confirm(c,'Apply '+name+' preset','Replaces every stable personality field. Voice, memories, mood and learned behavior stay unchanged.',async y=>{this.store.personalityPreset(y.s,name);return this.personality(y,await this.changed(y,'personality'));});
  }
  async friendBriefPage(c){
    const p=this.store.prefs(c.s),language=this.memoryLanguage(c);
    const identity=this.store.identity();let name=identity.name;try{if(p.character)name=this.store.get(c.s,'character',p.character).name||identity.name;}catch{}
    name=this.runtime.serverName?.(c.guild)||name;
    const role=personalityBrief({language,name,stable:p.stable,adaptive:p.mode==='manual'?{}:p.adaptive,mood:p.mood??null,bond:p.bond,banter:p.banter,languageMode:this.runtime.languageMode?.()??'auto'});
    const brief=this.store.memoryBriefing(c.s,{language});
    return this.send(c,page(embed('Friend brief','This is the context that turns the model from an assistant into a friend in the call. It is rebuilt from the character, bond, mood and remembered facts for every session.',[['Role and behavior',role],['Memory',brief.text||'No memory yet.'],['Rule','No service tone, no help menu, no invented shared history']]),[row(this.button(c,'Personality',this.go('personality')),this.button(c,'Memory Studio',this.go('memories'))),this.nav(c)]));
  }
  async bondPage(c){
    const p=this.store.prefs(c.s),bond=bondAfterIdle(p.bond),banter=p.banter!==false;
    const view=embed('Familiarity bond','Your friendship score, call totals and banter preference follow your Discord account across all servers on this Kiku installation. Conversations and moderation rules stay separate on each server.\n\nYour score grows with active call time and starts falling after three days away. At 30 points Kiku may tease you if you play along. The bot operator can see your score, call totals and banter setting in Studio.',[
      ['Score',`${bond.familiarity} / 100`],['Level',familiarityLabel(bond.familiarity)],
      ['Sessions',String(bond.sessions)],['Minutes',String(Math.round(bond.seconds/60))],
      ['Last session',bond.lastAt?`<t:${Math.floor(bond.lastAt/1000)}:f>`:'Never'],
      ['Banter across all servers',`${banter?'On':'Off'} for you. Turning it off blocks Funny actions and asks Kiku to avoid teasing. Rejoin a Duplex call to update the voice prompt. Serious rules still apply.`],
    ]);
    // Store the displayed choice explicitly so two open pages cannot invert it twice.
    const toggle=this.button(c,banter?'Disable banter':'Enable banter',async x=>{
      this.store.setPrefs(x.s,{banter:!banter});
      await this.changed(x,'personality');
      return this.bondPage(x);
    },banter?2:1);
    return this.send(c,page(view,[row(toggle,this.button(c,'Reset bond',this.go('confirmResetBond'),4),this.button(c,'Personality',this.go('personality'))),this.nav(c)]));
  }
  async learnedTrait(c,key){
    const p=this.store.prefs(c.s);ensure(Object.hasOwn(fields.personality,key),'Unknown personality trait.');
    const value=p.adaptive[key]??'',confidence=Math.round((p.adaptiveMeta?.[key]?.confidence??0.7)*100);
    return this.modal(c,'Edit learned trait',[{key:'value',max:400,value,long:true,placeholder:'Leave empty to remove this trait'},{key:'confidence',max:3,value:String(confidence),placeholder:'Confidence 0-100'}],async(y,v)=>{const conf=Number(v.confidence);ensure(Number.isInteger(conf)&&conf>=0&&conf<=100,'Confidence must be 0-100.');this.store.setLearnedTrait(y.s,key,v.value,{confidence:conf/100});return this.personality(y,v.value.trim()?'Learned trait saved.':'Learned trait removed.');});
  }
  async moodEditor(c){
    const mood=this.store.prefs(c.s).mood??{};
    return this.modal(c,'Current mood',[{key:'label',max:40,value:mood.label,placeholder:'Leave empty to clear the mood'},{key:'note',max:200,value:mood.note,long:true},{key:'energy',max:3,value:String(mood.energy??50),placeholder:'Energy 0-100'},{key:'warmth',max:3,value:String(mood.warmth??50),placeholder:'Warmth 0-100'}],async(y,v)=>{const labelText=v.label.trim();if(!labelText){this.store.setMood(y.s,null);return this.personality(y,'Mood cleared.');}const energy=Number(v.energy),warmth=Number(v.warmth);ensure(Number.isInteger(energy)&&energy>=0&&energy<=100,'Energy must be 0-100.');ensure(Number.isInteger(warmth)&&warmth>=0&&warmth<=100,'Warmth must be 0-100.');this.store.setMood(y.s,{label:labelText,note:v.note,energy,warmth});return this.personality(y,'Mood saved.');});
  }
  async moodCommand(c,o){
    const labelText=(o.getString('label')??'').trim();
    if(!labelText){this.store.setMood(c.s,null);return this.personality(c,await this.changed(c,'personality'));}
    const energy=o.getInteger?.('energy')??50,warmth=o.getInteger?.('warmth')??50;
    this.store.setMood(c.s,{label:labelText,note:o.getString('note')??'',energy,warmth});
    return this.personality(c,await this.changed(c,'personality'));
  }
  async memoryContext(c){
    const p=this.store.prefs(c.s);
    const view=embed('Memory context','Controls how much of your private memory is injected into a call. Group calls only receive entries marked Shared, labelled by participant. Character and voice cards are unaffected.',[['Memory limit',(p.memoryLimit??8)+' entries'],['Character budget',(p.memoryChars??900)+' characters'],['Retrieval','Relevance, importance, recency and usage; pinned and person-linked memories get a small bonus'],['Private call','Your full briefing and your caller name'],['Group call','Only Shared entries, labelled with the participant they belong to']]);
    const rows=[row(this.select(c,'Memory limit per call',[4,6,8,10,12,16].map(n=>({label:n+' entries',value:String(n)})),this.goSelect('setMemoryLimit'))),row(this.select(c,'Character budget',[400,600,900,1200].map(n=>({label:n+' characters',value:String(n)})),this.goSelect('setMemoryChars'))),row(this.button(c,'Memory Studio',this.go('memories')),this.button(c,'Back to Personality',this.go('personality')),this.nav(c))];
    return this.send(c,page(view,rows));
  }
  async memoryCommand(c){
    const o=c.i.options,sub=typeof o.getSubcommand==='function'?o.getSubcommand():'studio';
    switch(sub){
      case 'add':{const kind=o.getString('kind')||'fact';ensure(MEMORY_KINDS.includes(kind),'Unknown memory type.');const r=this.store.remember(c.s,{content:o.getString('content'),category:o.getString('category')||'general',kind,importance:o.getInteger?.('importance')??3,about:o.getString('about')??'',visibility:o.getString('visibility')||'private',source:'manual'},{source:'manual'});return this.memoryDetail(c,r.memory.id,r.state==='merged'?'Merged with a similar memory.':'Saved as a private memory. Toggle Share in group to include it in group calls.');}
      case 'search':return this.memories(c,{query:o.getString('query')??'',category:o.getString('category')??'',about:o.getString('about')??''});
      case 'review':return this.memoryCandidates(c);
      case 'reflect':return this.memoryReflect(c);
      case 'consolidate':return this.memoryConsolidate(c);
      case 'stats':return this.memoryStatsPage(c);
      case 'settings':return this.memoryContext(c);
      case 'people':return this.memoryPeople(c);
      case 'core':return this.coreMemoriesPage(c);
      case 'categories':return this.categories(c);
      case 'briefing':return this.memoryBriefPage(c,o.getString('query')??'',o.getString('category')??'');
      case 'export':return this.send(c,page(embed('Private memory export','Only your own memories are included; they stay in this attachment.'),[],[jsonFile('memories.json',this.store.exportMemories(c.s))]));
      case 'import':{await this.defer(c);const doc=await this.readJSON(o.getAttachment('file'));const rs=this.store.importMemories(c.s,doc);return this.memories(c,{},'Imported '+rs.length+' memories into your own profile.');}
      case 'clear':return this.clearMemories(c,o.getString('category')??'',o.getString('about')??'');
      default:return this.memories(c);
    }
  }
  async clearMemories(c,category,about=''){
    const boundary=' This only changes Discord Memory Studio entries; separate Cascade Brain memories are not deleted.';
    if(category||about)return this.confirm(c,'Clear memories','Delete your memories matching '+(category?'category '+category:'')+(category&&about?' and ':'')+(about?'person '+about:'')+'?'+boundary,this.go('clearMemorySelection',category,about));
    return this.confirm(c,'Clear all memories','Delete every private memory and pending suggestion in Discord Memory Studio? This cannot be undone. Personality and voice stay.'+boundary,this.go('clearEverything'));
  }
  async memoryStatsPage(c,status=''){
    const stats=this.store.memoryStats(c.s);
    const cats=Object.entries(stats.categories).sort((a,b)=>b[1]-a[1]).slice(0,12).map(([k,n])=>k+': '+n).join('\n')||'No memories yet';
    const view=embed('Memory brain','Counts are private to you. Facts are reconciled on write, decay without recall, and strengthen when recalled. Superseded rows stay as history and never enter a briefing.',[['Active',String(stats.active)+' of '+stats.total],['Insights',String(stats.insights)+' learned patterns'],['Superseded / expired',String(stats.superseded)+' / '+String(stats.expired)],['Linked',String(stats.linked)+' associated memories'],['Recall now',String(stats.averageRetrievability)+' average retrievability'],['Strength',String(stats.averageStrength)+' average days'],['Shared',String(stats.visibility?.group??0)+' marked for group calls'],['Pinned',String(stats.pinned)],['Average importance',String(stats.averageImportance)],['By type',Object.entries(stats.kinds).map(([k,n])=>k+': '+n).join('\n')||'None'],['By category',cats],['Pending suggestions',String(stats.candidates)]]);
    const rows=[row(this.button(c,'Reflect',this.go('memoryReflect')),this.button(c,'Consolidate',this.go('memoryConsolidate')),this.button(c,'Weak',this.go('weakMemories')),this.button(c,'Pending',this.go('memoryCandidates'))),row(this.button(c,'Briefing',this.go('memoryBriefPage')),this.button(c,'Settings',this.go('memoryContext')),this.button(c,'People',this.go('memoryPeople')),this.button(c,'Core',this.go('coreMemoriesPage')),this.button(c,'Categories',this.go('categories'))),row(this.button(c,'Back',this.go('memories'))),this.nav(c)];
    return this.send(c,{...page(view,rows),...(status?{content:status}:{})});
  }
  memoryLanguage(c){try{const p=this.store.prefs(c.s);return p.character?this.store.get(c.s,'character',p.character).language||'en':'en';}catch{return'en';}}
  async memoryReflect(c){
    const r=this.store.reflect(c.s,{language:this.memoryLanguage(c)});
    return this.memoryStatsPage(c,r.created?r.created+' insight suggestion(s) across '+r.clusters+' cluster(s). Review them under Pending.':'No new cluster reached the threshold; existing insight candidates already cover this pattern.');
  }
  async memoryConsolidate(c){
    return this.confirm(c,'Consolidate memory','Merges near-duplicate memories and proposes insight candidates. Nothing is deleted; weak memories are only listed for review.',this.go('consolidateMemories'));
  }
  async coreMemoriesPage(c){
    const rs=coreMemories(this.store.list(c.s,'memory',{limit:1000}),{limit:25});
    const picker=rs.length?this.select(c,'Open a core memory',rs.map(r=>({label:cut(r.content,100),value:r.id,description:cut((r.pinned?'Pinned':'Boundary')+' · '+r.category+' · '+(r.kind??'fact'),100)})),this.goSelect('memoryDetail')):null;
    return this.send(c,page(embed('Core memory','Pinned rows and high-importance boundaries are always injected into the briefing, ahead of relevance-ranked recall. Keep this list short: it costs context in every call.',[['Core entries',String(rs.length)],['Rule','Pinned or boundary (importance 4+)'],['Budget','First 4 are injected']]),[...(picker?[row(picker)]:[]),row(this.button(c,'Memory Studio',this.go('memories')),this.button(c,'Back',this.go('memoryStatsPage'))),this.nav(c)]));
  }
  async memoryPeople(c){
    const map=new Map();
    for(const r of this.store.list(c.s,'memory',{limit:1000})){
      if(!r.about)continue;
      const g=map.get(r.about)??{name:r.about,count:0,shared:0,pinned:0,updated:0,last:''};
      g.count++;if((r.visibility??'private')==='group')g.shared++;if(r.pinned)g.pinned++;
      if(r.updated>g.updated){g.updated=r.updated;g.last=r.content;}
      map.set(r.about,g);
    }
    const people=[...map.values()].sort((a,b)=>b.count-a.count||b.updated-a.updated).slice(0,25);
    const picker=people.length?this.select(c,'Open a person',people.map(p=>({label:cut(p.name,100),value:p.name,description:cut(p.count+' memories'+(p.shared?' · '+p.shared+' shared':'')+(p.pinned?' · '+p.pinned+' pinned':'')+' · '+p.last,100)})),this.goSelect('openPerson')):null;
    return this.send(c,page(embed('People in your memory','Rows linked to a person through the About field. This is how the brain can recall someone when their name comes up. Group calls still receive only Shared rows, always labelled.',[['People',String(people.length)],['Most mentioned',people.slice(0,5).map(p=>p.name+' ('+p.count+')').join(', ')||'None'],['Rule','Private rows never reach group calls']]),[...(picker?[row(picker)]:[]),row(this.button(c,'Memory Studio',this.go('memories')),this.button(c,'Back',this.go('memoryStatsPage'))),this.nav(c)]));
  }
  async weakMemories(c){
    const rs=evictionCandidates(this.store.list(c.s,'memory',{limit:1000}),{limit:25});
    const picker=this.select(c,'Open a weak memory',rs.map(r=>({label:cut(r.category+': '+r.content,100),value:r.id,description:'Heat '+r.heat+' · importance '+r.importance+'/5'})),this.goSelect('memoryDetail'));
    return this.send(c,page(embed('Weak memories','Ranked by heat: importance, freshness and reinforcement. These fade first. Review one to pin it, edit it or forget it.'),[...(rs.length?[row(picker)]:[]),row(this.button(c,'Back',this.go('memoryStatsPage'))),this.nav(c)]));
  }
  async memoryBriefPage(c,query='',category=''){
    let language='en';const p=this.store.prefs(c.s);
    if(p.character)try{language=this.store.get(c.s,'character',p.character).language||'en';}catch{}
    const brief=this.store.memoryBriefing(c.s,{query,category,language});
    const list=brief.rows.map(r=>'- '+(r.score*100).toFixed(0)+'% ['+r.kind+'] '+r.content+(r.about?' (about '+r.about+')':'')).join('\n')||'No memory fits this query.';
    return this.send(c,page(embed('Memory briefing','Private calls receive your full briefing. Group calls receive only entries marked Shared, labelled with the participant they belong to; no raw memories are shared.',[['Private briefing',brief.text||'Empty; no suitable memory.'],['Selected entries',String(brief.ids.length)],['Ranked',list.slice(0,900)],['Group rule','Only Shared entries, only in group calls, always labelled']],[row(this.button(c,'Test retrieval',this.go('retrievalTest',query,category)),this.button(c,'Back',this.go('memories')))])));
  }
  async retrievalTest(c,query='',category=''){
    return this.modal(c,'Test memory retrieval',[{key:'query',max:200,value:query,placeholder:'What would the user say?'},{key:'category',max:80,value:category}],(y,v)=>this.memoryBriefPage(y,v.query,v.category));
  }

  async proposal(c,id){const r=this.store.get(c.s,'proposal',id);return this.send(c,page(embed('Review adaptation',r.reason,Object.entries(r.changes).map(([k,v])=>[label(k),v])),[row(this.button(c,'Approve learned change',this.go('acceptProposal',id),3),this.button(c,'Reject',this.go('rejectProposal',id),4))]));}
  async personalityHistory(c){const hist=this.store.personalityHistory(c.s);return this.send(c,page(embed('Personality history',hist.length?'Choose a previous snapshot to restore.':'No changes recorded.'),[...(hist.length?[row(this.select(c,'Restore personality snapshot',hist.map((r,n)=>({label:`${n+1}. ${new Date(r.updated).toISOString().slice(0,16)} · ${r.body.mode}`,value:r.id})),this.goSelect('confirmRestorePersonality')))]:[]),this.nav(c)]));}
  async memories(c,{offset=0,query='',category='',about=''}={},status=''){
    const p=this.store.prefs(c.s);
    let rs=this.store.list(c.s,'memory',{offset:0,limit:1000,query,category});
    if(about)rs=rs.filter(r=>r.about===about);
    const pageRows=rs.slice(offset,offset+25);
    const stats=this.store.memoryStats(c.s);
    const rows=[this.nav(c)];
    if(pageRows.length)rows.push(row(this.select(c,'Open a memory',pageRows.map(r=>({label:cut((r.kind??'fact')+' - '+r.category+': '+r.content,100),value:r.id,description:'Importance '+(r.importance??3)+'/5'+(r.about?' - about '+r.about:'')+(r.visibility==='group'?' - shared':'')+(r.pinned?' - pinned':'')})),this.goSelect('memoryDetail'))));
    rows.push('🧠 **Memory**',row(this.button(c,'Add',this.go('addMemoryModal'),1),this.button(c,'Search',this.go('searchMemoriesModal')),this.button(c,'Briefing',this.go('memoryBriefPage'))));
    rows.push('📊 **Overview**',row(this.button(c,'Stats',this.go('memoryStatsPage')),this.button(c,'Pending',this.go('memoryCandidates')),this.button(c,'People',this.go('memoryPeople')),this.button(c,'Core',this.go('coreMemoriesPage')),this.button(c,'Categories',this.go('categories'))));
    rows.push('⚙️ **Settings**',row(this.button(c,'Settings',this.go('memoryContext')),this.button(c,callMemoryOn(p)?'Auto memory: ON':'Auto memory: OFF',this.go('toggleAutoMemory'),callMemoryOn(p)?3:2),this.button(c,'Confirm saving: '+(p.confirmMemory?'ON':'OFF'),this.go('toggleConfirmMemory'))));
    rows.push('🧹 **Cleanup**',row(this.button(c,'Export',this.go('exportMemories')),this.button(c,'Clear category',this.go('clearMemoryModal')),this.button(c,'Clear all',this.go('clearMemories',''),4)));
    if(offset||rs.length>25)rows.push(row(...(offset?[this.button(c,'Previous',this.go('memoriesPage',Math.max(0,offset-25),query,category,about))]:[]),...(rs.length>offset+25?[this.button(c,'Next',this.go('memoriesPage',offset+25,query,category,about))]:[])));
    const boundary=this.runtime.voiceMode?.()==='cascade'?'\nThis Discord Memory Studio is separate from Cascade Brain. Entries here are not automatically used or deleted by the Brain.':'';
    const view=embed(titles.memory,'Private per server and user. '+(callMemoryOn(p)?'Automatic voice memory is on':'Automatic voice memory is off')+'; confirmation '+(p.confirmMemory?'on':'off')+'. Only entries marked Shared are visible to other participants in group calls; nothing else leaves your profile.'+boundary+(query?'\nSearch: '+query:'')+(category?'\nCategory: '+category:'')+(about?'\nAbout: '+about:'')+'\nPage '+(offset/25+1)+'.',[['Active',String(stats.active)+' of '+stats.total],['Insights',String(stats.insights)],['Superseded',String(stats.superseded)],['Shared',String(stats.visibility?.group??0)],['Pinned',String(stats.pinned)],['Recall now',String(stats.averageRetrievability)],['Pending suggestions',String(stats.candidates)],['Types',Object.entries(stats.kinds).map(([k,n])=>k+' '+n).join(', ')||'None']]);
    return this.send(c,{...page(view,rows),...(status?{content:status}:{})});
  }

  async memoryCandidates(c){const rs=this.store.list(c.s,'memoryCandidate',{limit:25}).filter(r=>r.updated>=Date.now()-86400000);return this.send(c,page(embed('Pending memories','Approve or reject suggested memories. Suggestions expire after 24 hours. Insight suggestions are patterns found across at least three memories and are never trusted automatically.'),[...(rs.length?[row(this.select(c,'Review suggestion',rs.map(r=>({label:cut((r.candidate.kind??'fact')+' - '+r.candidate.category+': '+r.candidate.content,100),value:r.id,description:r.candidate.source==='reflection'?'Reflection insight':'Suggested fact'})),this.goSelect('memoryCandidate')))]:[]),this.nav(c)]));}
  async memoryCandidate(c,id){const r=this.store.get(c.s,'memoryCandidate',id),m=r.candidate;return this.send(c,page(embed(m.kind==='insight'?'Save this insight?':'Save this memory?',m.content,[['Category',m.category],['Type',m.kind??'fact'],['Source',m.source??'candidate'],['Importance',(m.importance??3)+'/5'],['Confidence',Math.round((m.confidence??1)*100)+'%'],['Cluster',m.cluster||'None'],['Linked',String((m.links??[]).length)+' memories']]),[row(this.button(c,'Save',this.go('acceptCandidate',id),3),this.button(c,'Reject',this.go('rejectCandidate',id),4))]));}
  async categories(c){const groups=new Map();for(const r of this.store.list(c.s,'memory',{limit:1000}))groups.set(r.category,(groups.get(r.category)??0)+1);const list=[...groups].slice(0,25);return this.send(c,page(embed('Memory categories',list.length?'Select a category. Use Search / category for additional categories.':'No memories yet.'),[...(list.length?[row(this.select(c,'Browse category',list.map(([k,n])=>({label:`${k} (${n})`,value:k})),this.goSelect('browseCategory')))]:[]),this.nav(c)]));}
  async memoryDetail(c,id,status=''){
    const r=this.store.get(c.s,'memory',id),now=Date.now();
    const shared=(r.visibility??'private')==='group';
    const valid=r.supersededBy?'Superseded':(r.validTo&&r.validTo<=now)||(r.expiresAt&&r.expiresAt<=now)?'Expired':r.validTo?'Valid until '+new Date(r.validTo).toISOString().slice(0,10):'Active';
    const fs=[['Category',r.category],['Type',r.kind??'fact'],['Importance',(r.importance??3)+'/5'],['Confidence',Math.round((r.confidence??1)*100)+'%'],['About',r.about||'Not linked to a person'],['Visibility',shared?'Shared with group calls':'Private'],['Pinned',r.pinned?'Yes':'No'],['Source',r.source??'manual'],['Recall now',Math.round(retrievability(r,now)*100)+'%'],['Strength',r.strength?Number(r.strength).toFixed(1)+' days':'default'],['Usage',String(r.useCount??0)+' recalls'],['Links',String((r.links??[]).length)+' associated'],['Keywords',(r.keywords??[]).join(', ')||'None'],['Valid',valid],['Updated',new Date(r.updated).toISOString().slice(0,16)]];
    const rows=[row(this.button(c,r.pinned?'Unpin':'Pin',this.go('togglePin',id),3),this.button(c,'Edit',this.go('editMemoryModal',id)),this.button(c,shared?'Make private':'Share in group',this.go('toggleShare',id),shared?2:3),this.button(c,'Related',this.go('relatedMemories',id))),row(...(r.supersededBy?[this.button(c,'Open replacement',this.go('memoryDetail',r.supersededBy))]:[]),this.button(c,'Forget',x=>this.confirm(x,'Forget memory','It stops appearing in Discord Memory Studio briefings and remains as expired history. Separate Cascade Brain memories are not deleted. Personality and voice stay unchanged.',this.go('forgetMemory',id)),4),this.button(c,'Back',this.go('memories')))];
    return this.send(c,{...page(embed(r.supersededBy?'Previous memory (superseded)':'Private memory',r.content,fs),rows),...(status?{content:status}:{})});
  }
  async relatedMemories(c,id){
    const base=this.store.get(c.s,'memory',id);
    const rs=this.store.list(c.s,'memory',{limit:1000})
      .filter(r=>r.id!==id&&((base.links??[]).includes(r.id)||r.category===base.category||(base.about&&r.about===base.about)))
      .map(r=>({...r,score:(base.links??[]).includes(r.id)?1:Math.max(similarity(base.content,r.content),base.about&&r.about===base.about?0.6:0)}))
      .sort((a,b)=>b.score-a.score).slice(0,25);
    const picker=this.select(c,'Open related memory',rs.map(r=>({label:cut(r.content,100),value:r.id,description:Math.round(r.score*100)+'%'+(r.about?' - about '+r.about:'')})),this.goSelect('memoryDetail'));
    return this.send(c,page(embed('Related memories',rs.length?'Same category or same person, ranked by wording overlap.':'No related memories yet.'),[...(rs.length?[row(picker)]:[]),row(this.button(c,'Back',this.go('memoryDetail',id)),this.nav(c))]));
  }

  async settings(c,category='Conversation'){await this.defer(c);const keys=settingKeys[category];ensure(keys,'Invalid settings page.');const ds=await this.runtime.settingDescriptors?.({guildId:c.guild,userId:c.user})??{};const p=this.store.prefs(c.s);const personal={personalityAdaptation:p.mode,memoryCollection:callMemoryOn(p),userPreferences:'Private, per server and user'};const rows=[this.nav(c),row(this.select(c,'Settings category',Object.keys(settingKeys).map(k=>({label:k,value:k})),this.goSelect('settings')))];const fs=keys.map(k=>[label(k),Object.hasOwn(personal,k)?String(personal[k]):ds[k]?`${String(this.store.globals(this.settingScope(c,k,ds[k]))[k]??ds[k].current??'Not reported')}${ds[k].reload?' · reload required':''}`:'Not connected / unsupported']);const opts=keys.filter(k=>ds[k]&&this.mayEdit(c,k,ds[k])&&!Object.hasOwn(personal,k)).map(k=>({label:label(k),value:k}));if(opts.length)rows.push(row(this.select(c,'Edit supported global setting',opts,(x,k)=>this.editSetting(x,k,ds[k]))));if(keys.includes('memoryCollection')||keys.includes('personalityAdaptation'))rows.push(row(this.button(c,'Personal behavior',this.go('personality')),this.button(c,'Memory settings',this.go('memories'))));return this.send(c,page(embed(titles.settings+' · '+category,c.admin?'Only runtime-supported controls can be changed. Bot-wide model changes also require operator authorization.':'Global changes require an administrator. Personal settings remain available.',fs),rows));}
  async editSetting(c,k,d){this.authorizeSetting(c,k,d);const details=d.type==='enum'?`Choices: ${d.choices?.join(', ')}`:d.type==='boolean'?'Enter true or false.':`Range: ${d.min}–${d.max}`;return this.modal(c,'Edit '+label(k),[{key:'value',max:150,required:true,value:String(this.store.globals(this.settingScope(c,k,d))[k]??d.current??''),placeholder:cut(details,100)}],async(x,v)=>{this.admin(x);const fresh=(await this.runtime.settingDescriptors?.({guildId:x.guild,userId:x.user}))?.[k];ensure(fresh,'Setting is no longer supported.');this.authorizeSetting(x,k,fresh);const val=parseSetting(fresh,v.value);ensure(this.runtime.planSetting&&this.runtime.applySetting,'Runtime cannot change this setting safely.');const plan=await this.runtime.planSetting({guildId:x.guild,key:k,value:val,scope:this.settingScope(x,k,fresh)});ensure(plan?.supported===true&&typeof plan.description==='string','Runtime rejected the change.');return this.confirm(x,'Apply '+label(k),`${label(k)} → ${val}\n${cut(plan.description,1200)}\n${plan.reload?'A controlled model reload is required.':''}`,async y=>{this.admin(y);return this.locked(y,'settings:global',async()=>{const current=(await this.runtime.settingDescriptors?.({guildId:y.guild,userId:y.user}))?.[k];ensure(current,'Setting is no longer supported.');this.authorizeSetting(y,k,current);ensure(this.settingScope(y,k,current)===this.settingScope(x,k,fresh)&&parseSetting(current,v.value)===val,'Setting changed; review again.');const newPlan=await this.runtime.planSetting({guildId:y.guild,key:k,value:val,scope:this.settingScope(y,k,current)});ensure(newPlan?.supported===true&&newPlan.description===plan.description&&newPlan.reload===plan.reload,'Model requirements changed. Review the setting again.');const r=await this.runtime.applySetting({guildId:y.guild,key:k,value:val,scope:this.settingScope(y,k,current),plan:newPlan});ensure(r?.applied===true,'Runtime did not confirm the change; the setting was not persisted.');this.store.setGlobal(this.settingScope(y,k,current),k,val);return this.send(y,note('Applied and saved.'));});});});}
}
