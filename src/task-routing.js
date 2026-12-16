import {mkdirSync,readFileSync,renameSync,unlinkSync,writeFileSync} from 'node:fs';
import {createHash} from 'node:crypto';
import {join} from 'node:path';
import {personaTarget} from './persona-editor.js';
import {callMemoryOn} from './store.js';

const failed = error => ({ok:false,error});
const roles = ['tools','brain'];

// Local picks follow Conversation. Sending a different provider or model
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
  view() {
    const target=this.target();
    const enabled=role=>this.saved[role] && !this.audioDialog &&
      (!target?.external || this.saved[role+'Target']===target.key);
    let issue=this.audioDialog ? 'Choose a text model to use these tasks.' :
      !target || target.missing ? 'Select an installed text model or a Conversation API.' : '';
    if (this.conversationApi.active) {
      try { this.conversationApi.route(); } catch { issue='Check your Conversation API key.'; }
    }
    const lab=target?.key.startsWith('lab:');
    const inherited=lab && !this.readError && !this.saved.brainExplicit && this.labBackbone.active('brain');
    const brainIssue=!this.brainManaged ? 'Start Brain through Studio to share Conversation.' :
      lab && !this.labBackbone.voices.labVerified?.includes('brain') ?
        'This voice has no verified Brain role.' : '';
    return {externalBrain:this.externalBrain,audioDialog:this.audioDialog,target,
      tools:enabled('tools'),brain:this.brainManaged && !!(enabled('brain') || inherited),
      brainManaged:this.brainManaged,issue,brainIssue,
      warning:this.readError ? 'Saved task choices are unreadable. Both are off.' : this.warning || ''};
  }
  select({role,enabled,modelKey}) {
    if(!roles.includes(role) || typeof enabled!=='boolean')return failed('Invalid task choice.');
    const current=this.view();
    if(modelKey!==(current.target?.key??null))return failed('Conversation changed. Refresh Studio before choosing again.');
    if(enabled && (current.issue || (role==='brain' && current.brainIssue)))
      return failed(current.issue || current.brainIssue);
    const result=this.persist({...this.saved,[role]:enabled,
      ...(role==='brain' && {brainExplicit:true}),
      [role+'Target']:enabled && current.target?.external ? current.target.key : null});
    if(!result.ok)return result;
    if(role==='brain')this.warning='';
    return {ok:true,...this.conversationApi.view(),routing:this.view()};
  }
  ready(view=this.view()) {
    if(!view.target || view.issue)return false;
    if(view.target.external || view.target.key.startsWith('lab:'))return true;
    const record=this.textModels.running.get('dialog');
    return !!record?.process && record.process.exitCode===null && record.process.signalCode==null &&
      view.target.key==='local:'+record.id;
  }
  toolsEnabled() {
    const view=this.view();
    return view.tools && this.ready(view);
  }
  async extract({body,res}) {
    const state=this.view();
    if(!state.brain)return {dedicated:true};
    if(this.busy || state.brainIssue || !this.ready(state)){
      this.warning=state.brainIssue || 'Brain builder needs the selected Conversation model. Load it and retry.';
      return failed(this.warning);
    }
    const controller=new AbortController();
    const abort=()=>controller.abort();
    res.once('close',abort);
    this.busy=true;
    try {
      const signal=AbortSignal.any([controller.signal,AbortSignal.timeout(105000)]);
      const {messages,response_format}=body;
      const batch=JSON.parse(messages[1].content);
      let choice;
      const stillCurrent=()=>!signal.aborted && this.view().brain && this.target()?.key===state.target.key;
      if(state.target.key.startsWith('lab:')) {
        const voices=this.labBackbone.voices;
        const content=await voices.labChat(voices.worker,'brain',body,signal);
        choice={finish_reason:'stop',message:{content}};
      } else {
        const external=state.target.external;
        const outgoing=external ? privateBatch(batch,this.store) : null;
        const request=external ? [messages[0],{role:'user',content:JSON.stringify(outgoing.batch)}] : messages;
        const result=await this.cascade.requestDialog(request,{signal,stream:false,temperature:0.1,maxTokens:2048,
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
      this.warning='';
      return {choices:[{finish_reason:'stop',message:{content:choice.message.content}}]};
    } catch {
      this.warning='Brain builder could not validate the request or reply. Check consent and model support.';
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
