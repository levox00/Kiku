import {providerLabel} from './conversation-api.js';
import { expressionPrompt } from './brain-expressions.js';
import { supplement } from './brain-self-reports.js';
import {existsSync,mkdirSync,readFileSync,renameSync,unlinkSync,writeFileSync} from 'node:fs';
import {createHash} from 'node:crypto';
import {join} from 'node:path';
import {personaTarget} from './persona-editor.js';
import {callMemoryOn} from './store.js';

const failed = error => ({ok:false,error});
const roles = ['tools','brain'];
function setIndependent(row,role,pick){
  row[role]=false;
  row[role+'Target']=null;
  row[role+'Model']=pick;
  if(role==='brain')row.brainExplicit=true;
}

// Hosted extraction gets JSON mode but no per-transcript llama.cpp grammar.
// Make all required fields explicit, including the empty relationship target.
const hostedFormat = 'Exact JSON shape: {"candidates":[{"transcript_id":1,"subject":"speaker1","kind":"fact","predicate":"city","value":"literal value from source","object_user":"","quote":"exact entire source utterance"}],"overflow":false}. Every key is required. No extra keys. Always include object_user as the empty string for self-reports. Use the actual numeric transcript ID. Allowed kinds: preference, interest, project, goal, experience, fact, communication. Keep the original inflection in the value. Check every new line separately, including short German and English self-reports. An explicit self-introduction, a stable interest, or a favorite can be enough on its own. Never fill gaps using another speaker or context_only. Empty results use {"candidates":[],"overflow":false}.';

// Only shared picks follow Conversation. Sending a different provider or model
// additional data always needs a new opt-in. Preserve existing tool routing
// on upgrade, including a previously selected hosted model.
export class TaskRouting {
  constructor({dataDir,textModels,conversationApi,cascade,labBackbone,brainManaged,externalBrain,audioDialog,store}) {
    Object.assign(this,{dataDir,textModels,conversationApi,cascade,labBackbone,brainManaged,externalBrain,audioDialog,store});
    this.file=join(dataDir,'conversation-tasks.json');
    try {
      const row=JSON.parse(readFileSync(this.file,'utf8'));
      if (!roles.every(role=>typeof row[role]==='boolean')) throw Error();
      this.saved=row;
    } catch (e) {
      this.saved={tools:false,brain:false};
      if(e.code==='ENOENT') {
        const target=this.target();
        this.saved={tools:true,brain:false,toolsTarget:target?.external ? target.key : null};
        this.initial=true;
      } else this.readError=true;
    }
  }
  target() {
    if(this.audioDialog)return null;
    const target=personaTarget(this.textModels,this);
    if(target?.external && this.conversationApi.locked) {
      // The endpoint may change even if the configured model name does not.
      const id=createHash('sha256').update(this.cascade.dialog.url).digest('hex');
      target.key+=':'+id;
    }
    return target;
  }
  persist(row) {
    const tmp=this.file+'.tmp';
    try {
      mkdirSync(this.dataDir,{recursive:true});
      writeFileSync(tmp,JSON.stringify(row),{mode:0o600});
      renameSync(tmp,this.file);
    } catch {
      try { unlinkSync(tmp); } catch {}
      return failed('Could not save model tasks. Check the Studio data folder.');
    }
    this.saved=row;
    this.initial=this.readError=false;
    return {ok:true};
  }
  beforeProviderChange() {
    return this.initial ? this.persist(this.saved) : {ok:true};
  }
  // A dedicated assignment takes precedence even if its key or files are
  // missing. Never fall back to a model the user did not choose for the task.
  assignment(role) {
    const pick=this.saved[role+'Model'];
    if(!pick)return null;
    const {provider,model,thinking}=pick;
    const local=provider==='local';
    const spec=local && this.textModels.spec(model);
    const label=local ? spec?.label||'Unavailable local model' :
      providerLabel(provider)+' · '+model;
    let issue='';
    if(local) {
      if(!spec || !this.textModels.installed(spec))issue='Install the selected model or choose another.';
      else if(!existsSync(this.textModels.runtimePath('cpu')))issue='Install the local llama.cpp runtime.';
    } else {
      try { this.conversationApi.route(pick); } catch(e) { issue=e.message; }
    }
    const loaded=local && this.textModels.running.get('task-'+role)?.id===model;
    return {provider,model,thinking,label,loaded,external:!local,issue};
  }
  choice({provider,model,thinking}) {
    if(provider!=='local')return this.conversationApi.taskChoice({provider,model,thinking});
    const spec=this.textModels.spec(model);
    if(!spec || !this.textModels.installed(spec))throw Error('Choose an installed local text model.');
    if(!existsSync(this.textModels.runtimePath('cpu')))throw Error('Install the local llama.cpp runtime.');
    return {provider,model};
  }
  assign(body) {
    return this.assignIndependent([body.role],body);
  }
  assignIndependent(tasks,body) {
    if(!tasks.length||tasks.some(role=>!roles.includes(role)))return failed('Invalid task choice.');
    if(tasks.includes('brain') && !this.brainManaged)return failed('Start Brain through Studio first.');
    let pick;
    try { pick=this.choice(body); } catch(e){return failed(e.message);}
    const next={...this.saved};
    for(const role of tasks)setIndependent(next,role,pick);
    const result=this.persist(next);
    if(!result.ok)return result;
    if(tasks.includes('brain'))this.warning='';
    return {ok:true,...this.conversationApi.view(),routing:this.view()};
  }
  async apply(body,changes) {
    const {tasks,provider,model}=body;
    if(!Array.isArray(tasks)||!tasks.length||new Set(tasks).size!==tasks.length||
        tasks.some(role=>role!=='dialog'&&!roles.includes(role)))return failed('Select one or more tasks.');
    if(!tasks.includes('dialog'))return this.assignIndependent(tasks,body);
    if(tasks.includes('brain')&&!this.brainManaged)return failed('Start Brain through Studio first.');
    const local=body.action==='local';
    if(local && tasks.length!==1)return failed('Select a local reply model separately.');
    if(!local && provider==='local')return failed('Select a local reply model under Conversation.');
    const before=this.saved;
    const current=this.view();
    const previous=this.conversationApi.view().active;
    const next={...before};
    for(const role of roles){
      if(tasks.includes(role)){
        // One explicit confirmation authorizes this exact provider for each checked role.
        next[role]=true;
        next[role+'Model']=null;
        next[role+'Target']='api:'+provider+':'+model;
        if(role==='brain')next.brainExplicit=true;
      }else if(!current.dedicated[role]){
        // An unchecked role keeps its previous model, even if it used to
        // share Conversation. Never grant a new provider implicit access.
        if(current[role] && previous){
          setIndependent(next,role,previous);
        }else if(current[role] && current.target?.key.startsWith('local:') && !current.target.missing){
          setIndependent(next,role,{provider:'local',model:current.target.key.slice(6)});
        }else if(current[role] && current.target?.key.startsWith('lab:')){
          return failed('Choose a separate model for the shared Lab task first, or include it in this change.');
        }else if(!current[role] || !current.target || current.target.missing){
          next[role]=false;
          next[role+'Target']=null;
        }
      }
    }
    const result=await this.conversationApi.select({...body,action:local?'local':'use'},{
      changes,textModels:this.textModels,labBackbone:this.labBackbone,
      commitTasks:()=>{
        if(this.saved!==before || !this.persist(next).ok)throw Error('Could not save tasks.');
        return ()=>this.persist(before);
      },
    });
    if(!result.ok)return result;
    if(tasks.includes('brain'))this.warning='';
    return {...result,routing:this.view()};
  }
  async endpoint(role) {
    const pick=this.saved[role+'Model'];
    if(!pick)throw Error('Task selection changed.');
    if(pick.provider!=='local')return this.conversationApi.route(pick);
    const slot='task-'+role;
    await this.textModels.load(pick.model,slot);
    if(this.saved[role+'Model']!==pick)throw Error('Task selection changed.');
    return {model:'local',localTask:true,url:'http://127.0.0.1:'+this.textModels.port(slot)+'/v1/chat/completions'};
  }
  view() {
    const target=this.target();
    const enabled=role=>this.saved[role] && !this.audioDialog &&
      (!target?.external || this.saved[role+'Target']===target.key);
    let issue=this.audioDialog ? 'Choose a text model to use these tasks.' :
      !target || target.missing ? 'Select an installed text model or open API models.' : '';
    if (this.conversationApi.active) {
      try { this.conversationApi.route(); } catch { issue='Check the API key for replies.'; }
    }
    const lab=target?.key.startsWith('lab:');
    const inherited=lab && !this.readError && !this.saved.brainExplicit && this.labBackbone.active('brain');
    const brainIssue=!this.brainManaged ? 'Start Brain through Studio to share Conversation.' :
      lab && !this.labBackbone.voices.labVerified?.includes('brain') ?
        'This voice has no verified Brain role.' : '';
    const dedicated={brain:this.assignment('brain'),tools:this.assignment('tools')};
    return {externalBrain:this.externalBrain,audioDialog:this.audioDialog,target,dedicated,
      tools:!!dedicated.tools||enabled('tools'),brain:this.brainManaged && !!(dedicated.brain || enabled('brain') || inherited),
      brainManaged:this.brainManaged,issue,brainIssue,
      warning:this.readError ? 'Saved task choices are unreadable. Both are off.' : this.warning || ''};
  }
  select({role,enabled,modelKey}) {
    if(!roles.includes(role) || typeof enabled!=='boolean')return failed('Invalid task choice.');
    const current=this.view();
    if(modelKey!==(current.target?.key??null))return failed('Conversation changed. Refresh Studio before choosing again.');
    if(enabled && (current.issue || (role==='brain' && current.brainIssue)))
      return failed(current.issue || current.brainIssue);
    const result=this.persist({...this.saved,[role]:enabled,[role+'Model']:null,
      ...(role==='brain' && {brainExplicit:true}),
      [role+'Target']:enabled && current.target?.external ? current.target.key : null});
    if(!result.ok)return result;
    if(role==='brain')this.warning='';
    return {ok:true,...this.conversationApi.view(),routing:this.view()};
  }
  ready(view=this.view(),role='brain') {
    if(view.dedicated[role])return !view.dedicated[role].issue;
    if(!view.target || view.issue)return false;
    if(view.target.external || view.target.key.startsWith('lab:'))return true;
    const record=this.textModels.running.get('dialog');
    return !!record?.process && record.process.exitCode===null && record.process.signalCode==null &&
      view.target.key==='local:'+record.id;
  }
  toolsEnabled() {
    const view=this.view();
    return view.tools && this.ready(view,'tools');
  }
  async extract({body,res}) {
    const state=this.view();
    if(!state.brain)return {dedicated:true};
    const dedicated=state.dedicated.brain;
    const issue=dedicated?dedicated.issue:state.brainIssue;
    if(this.busy || issue || !this.ready(state)){
      this.warning=issue || 'Brain builder needs the selected Conversation model. Load it and retry.';
      return failed(this.warning);
    }
    const controller=new AbortController();
    const abort=()=>controller.abort();
    res.once('close',abort);
    this.busy=true;
    try {
      const signal=AbortSignal.any([controller.signal,AbortSignal.timeout(105000)]);
      const {response_format}=body;
      const messages=body.messages.slice();
      // Older local hosts may still supply a prompt without communication terms.
      if(!messages[0].content.includes('inside_joke'))messages[0]={...messages[0],content:messages[0].content+'\n'+expressionPrompt};
      const batch=JSON.parse(messages[1].content);
      let choice;
      const selected=this.saved.brainModel;
      const stillCurrent=()=>!signal.aborted && this.view().brain && selected===this.saved.brainModel &&
        (dedicated || this.target()?.key===state.target.key);
      if(!dedicated && state.target.key.startsWith('lab:')) {
        const voices=this.labBackbone.voices;
        const content=await voices.labChat(voices.worker,'brain',{...body,messages},signal);
        choice={finish_reason:'stop',message:{content}};
      } else {
        const external=(dedicated??state.target).external;
        const api=dedicated ? await this.endpoint('brain') : undefined;
        if(!stillCurrent())throw Error();
        const outgoing=external ? privateBatch(batch,this.store) : null;
        const request=external ? [{role:'system',content:messages[0].content+'\n'+hostedFormat},{role:'user',content:JSON.stringify(outgoing.batch)}] : messages;
        const result=await this.cascade.requestDialog(request,{api,signal,stream:false,temperature:0.1,maxTokens:2048,
          responseFormat:external ? {type:'json_object'} : response_format});
        choice=(await result.json()).choices?.[0];
        if(external) {
          privateBatch(batch,this.store);
          choice={finish_reason:choice.finish_reason,message:{content:outgoing.restore(choice.message.content)}};
        }
      }
      if(!stillCurrent() || choice?.finish_reason!=='stop' || typeof choice.message?.content!=='string' ||
          Buffer.byteLength(choice.message.content)>=65536)throw Error();
      const proposal=JSON.parse(choice.message.content);
      if(!Array.isArray(proposal?.candidates) || typeof proposal.overflow!=='boolean')throw Error();
      supplement(batch,proposal);
      const content=JSON.stringify(proposal);
      if(Buffer.byteLength(content)>=65536)throw Error();
      this.warning='';
      return {choices:[{finish_reason:'stop',message:{content}}]};
    } catch (error) {
      this.warning=error?.status===429 ? 'Brain builder hit the API limit (HTTP 429). Check quota or select another model. Transcripts are still pending.' :
        [401,403].includes(error?.status) ? 'Brain builder API access denied. Check the provider key and model access.' :
        error?.status>=500 ? 'Brain builder provider unavailable. Transcripts are still pending.' :
        ['AbortError','TimeoutError'].includes(error?.name) ? 'Brain builder timed out or was interrupted. Transcripts are still pending.' :
        'Brain builder could not validate the request or reply. Check consent and model support.';
      return failed(this.warning);
    } finally {
      this.busy=false;
      res.off('close',abort);
    }
  }
}

// Recheck call consent for queued work. Omit server/session IDs, names,
// timestamps and memory history. The Rust transaction still validates every
// returned subject, quote, transcript, permission epoch and cursor.
function privateBatch(batch,store) {
  const speaker=batch.new_transcripts[0].speaker;
  if(!speaker || !batch.scope.endsWith(':'+speaker) || !callMemoryOn(store.prefs(batch.scope)) ||
      store.profileRevoked(batch.scope,speaker) || !batch.people.some(p=>p.id===speaker))throw Error();
  const project=rows=>rows.map(({id,speaker:idOwner,text})=>{
    if(idOwner!==speaker)throw Error();
    return {id,speaker:'speaker1',text};
  });
  return {batch:{people:[{id:'speaker1'}],new_transcripts:project(batch.new_transcripts),
    context_only:project(batch.context_only),existing_memories:[]},
    restore(content) {
      if(typeof content!=='string' || Buffer.byteLength(content)>=65536)throw Error();
      const proposal=JSON.parse(content);
      for(const row of proposal.candidates) {
        if(row.subject!=='speaker1' || row.object_user!=='')throw Error();
        row.subject=speaker;
      }
      return JSON.stringify(proposal);
    }};
}
