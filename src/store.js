import { DatabaseSync } from 'node:sqlite';
import { randomUUID, createHash } from 'node:crypto';
import { mkdirSync } from 'node:fs';
import { join } from 'node:path';
import {MEMORY_KINDS,memoryMeta,normalizeMemory,rankMemories,memoryBrief,peopleBrief,shouldMerge,mergeInto,extractMemories,normalizeBond,bondAfterSession,bondAfterIdle,familiarityLabel,moodAfterIdle,preset,reconcile,supersedePatch,linkCandidates,coreMemories,reinforce,retrievability,reflect,evictionCandidates,baseStrength} from './brain.js';
export class UserError extends Error {}
export const fail = s => { throw new UserError(s); };
export const ensure = (condition, msg) => { if (!condition) fail(msg); };
export const text = (v, max=500, required=false) => {
  ensure(typeof v==='string' && v.length<=max && (!required || v.trim()), `Enter ${required?'1–':'up to '}${max} characters.`);
  return v.trim();
};
export const fields = {
  character: { name:80, description:650, traits:350, speakingStyle:350, humor:250, expression:250, behavior:350, interests:250, dislikes:250, relationship:350, situation:350, gender:40, backchannel:10, language:10, otherName:80 },
  personality: { traits:350, expression:250, humor:250, formality:200, socialStyle:200, initiative:200, responseLength:200, habits:300, vocabulary:300, boundaries:450, spontaneity:200 },
  voice: { name:80, description:500, language:10, speakingStyle:250, emotion:250 },
  memory: { category:80, content:1000 },
  person: { name:80 }
};
export const languages=['de','en','es','pt','fr','zh','ja','ru','ko'];
const kinds = ['character','voice','memory','proposal','memoryCandidate','person'];
function memoryBody(input,partial=false){
  const base=clean('memory',input,partial);
  ensure(!/<\|(?:im_start|im_end|endoftext)\|>/.test(base.content??''),'Reserved model tokens are not allowed.');
  try{return {...base,...memoryMeta(input,partial)};}catch(e){fail(e.message);}
}
const memoryPatch=r=>{const o={category:r.category,content:r.content,kind:r.kind,importance:r.importance,confidence:r.confidence,pinned:r.pinned,source:r.source,about:r.about??'',visibility:r.visibility??'private',expiresAt:r.expiresAt,lastUsed:r.lastUsed,useCount:r.useCount,strength:r.strength,validFrom:r.validFrom,validTo:r.validTo??null,supersededBy:r.supersededBy??null,links:r.links??[],keywords:r.keywords??[],cluster:r.cluster??''};for(const k of Object.keys(o))if(o[k]===undefined)delete o[k];return o;};
const parse = x => JSON.parse(x);
const now = () => Date.now();
function clean(kind,input,partial=false){
  ensure(input && typeof input==='object' && !Array.isArray(input),'Invalid profile.');
  const out={};
  for(const [key,max] of Object.entries(fields[kind]??{})) {
    if(Object.hasOwn(input,key)) out[key]=text(input[key],max,['name','category','content'].includes(key));
    else if(!partial) out[key]='';
  }
  if(!partial && ['character','voice'].includes(kind)) ensure(out.name,'Name required.');
  if(!partial && kind==='memory') ensure(out.category && out.content,'Category and content required.');
  if(['voice','character'].includes(kind) && out.language) ensure(languages.includes(out.language),'Unsupported language.');
  if(kind==='character' && out.gender) ensure(['female','male'].includes(out.gender),'Native gender field: female, male, or empty; other identities can be described in the persona.');
  if(kind==='character' && out.backchannel) ensure(['low','mid','high'].includes(out.backchannel),'Backchannels: low, mid, high, or empty.');
  return out;
}
export function scope(guild,user){ensure(/^\d{1,20}$/.test(guild??'') && /^\d{1,20}$/.test(user??''),'Open Studio in a server.');return `${guild}:${user}`;}
// Discord IDs must stay strings. Bot profiles and other custom scopes never
// participate in the account-wide friendship lookup.
// Voice defaults must not start collecting messages in unrelated text flows.
export const callMemoryOn = prefs => (prefs.callMemory ?? prefs.autoMemory) === true;
const accountOf = s => /^\d{1,20}:(\d{1,20})$/.exec(s)?.[1];
const changesBond = patch => Object.hasOwn(patch,'bond') || Object.hasOwn(patch,'banter');

function speakerName(value, userId) {
  const label = typeof value === 'string' ? value.trim() : '';
  return !label || label === userId || label === 'User ' + userId || /\d{17,}/.test(label)
    ? 'Unknown speaker' : label;
}

function checkDiscordId(value) {
  ensure(typeof value === 'string' && /^\d{1,20}$/.test(value), 'Invalid Discord ID.');
}
const unsigned = value => Number.isSafeInteger(value) && value >= 0;
function moderationCutoff(resetMinutes, nowMs) {
  ensure(unsigned(nowMs), 'Invalid moderation timestamp.');
  ensure(unsigned(resetMinutes) && Number.isSafeInteger(resetMinutes * 60000), 'Invalid moderation reset interval.');
  return resetMinutes === 0 ? -1 : nowMs - resetMinutes * 60000;
}

function mergeBonds(a,b) {
  // Align older balances to the newest call. Decay since that call is still
  // applied once on read, the same as for a brand new account.
  const lastAt = Math.max(a.lastAt,b.lastAt) || null;
  const score = bondAfterIdle(a,lastAt).familiarity + bondAfterIdle(b,lastAt).familiarity;
  return {
    sessions: Math.min(Number.MAX_SAFE_INTEGER,a.sessions+b.sessions),
    seconds: Math.min(Number.MAX_SAFE_INTEGER,a.seconds+b.seconds),
    familiarity: +Math.min(100,score).toFixed(1), lastAt,
  };
}

export class Store {
  constructor(root){mkdirSync(root,{recursive:true,mode:0o700});this.db=new DatabaseSync(join(root,'studio.sqlite'));this.db.exec(`PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON; PRAGMA busy_timeout=5000;
  CREATE TABLE IF NOT EXISTS items (id TEXT PRIMARY KEY, scope TEXT NOT NULL, kind TEXT NOT NULL, body TEXT NOT NULL, rev INTEGER NOT NULL, updated INTEGER NOT NULL);
  CREATE INDEX IF NOT EXISTS items_scope ON items(scope,kind,updated);
  CREATE TABLE IF NOT EXISTS history (id TEXT NOT NULL REFERENCES items(id) ON DELETE CASCADE, rev INTEGER NOT NULL, body TEXT NOT NULL, updated INTEGER NOT NULL, PRIMARY KEY(id,rev));
  CREATE TABLE IF NOT EXISTS prefs (scope TEXT PRIMARY KEY, body TEXT NOT NULL);
  CREATE TABLE IF NOT EXISTS personality_history (scope TEXT NOT NULL, id TEXT PRIMARY KEY, body TEXT NOT NULL, updated INTEGER NOT NULL);
  CREATE TABLE IF NOT EXISTS globals (guild TEXT PRIMARY KEY, body TEXT NOT NULL);
  CREATE TABLE IF NOT EXISTS observations (scope TEXT NOT NULL, fingerprint TEXT NOT NULL, body TEXT NOT NULL, updated INTEGER NOT NULL, PRIMARY KEY(scope,fingerprint));
  CREATE TABLE IF NOT EXISTS brain_event (seq INTEGER PRIMARY KEY AUTOINCREMENT, id TEXT NOT NULL UNIQUE, type TEXT NOT NULL, at INTEGER NOT NULL, scope TEXT, payload TEXT NOT NULL);
  CREATE INDEX IF NOT EXISTS brain_event_scope ON brain_event(scope,seq);
  CREATE TABLE IF NOT EXISTS account_bonds (user_id TEXT PRIMARY KEY, bond TEXT NOT NULL, banter INTEGER NOT NULL);
  CREATE TABLE IF NOT EXISTS moderation_scores (
    guild_id TEXT NOT NULL, user_id TEXT NOT NULL, reset_key TEXT NOT NULL UNIQUE,
    points INTEGER NOT NULL CHECK(points BETWEEN 1 AND 1000000), last_hit INTEGER NOT NULL,
    PRIMARY KEY(guild_id,user_id)
  );
  CREATE INDEX IF NOT EXISTS moderation_recent ON moderation_scores(guild_id,last_hit DESC,user_id);`);
    try { this.tx(()=>this.#migrateBonds()); }
    catch(error) { this.db.close(); throw error; }
  }
  #migrateBonds(){
    // Removing the old keys in the same transaction makes the import one-shot.
    // Keep only a local sighting for the guild's recent-speaker list.
    const legacy=this.db.prepare(`SELECT scope, body FROM prefs WHERE scope GLOB '[0-9]*:[0-9]*'
      AND json_valid(body) AND (json_type(body,'$.bond') IS NOT NULL OR json_type(body,'$.banter') IS NOT NULL)`).all();
    const accounts=new Map();
    const update=this.db.prepare('UPDATE prefs SET body=? WHERE scope=?');
    for(const row of legacy){
      const user=accountOf(row.scope);
      if(!user)continue;
      const {bond,banter,...local}=parse(row.body);
      const previous=normalizeBond(bond);
      if(previous.sessions) local.lastVoiceAt=previous.lastAt || 0;
      const account=accounts.get(user) ?? {bonds:[],banter:true};
      account.bonds.push(previous);
      if(banter===false)account.banter=false;
      accounts.set(user,account);
      update.run(JSON.stringify(local),row.scope);
    }
    const insert=this.db.prepare(`INSERT INTO account_bonds VALUES (?,?,?)
      ON CONFLICT(user_id) DO UPDATE SET banter=MIN(account_bonds.banter,excluded.banter)`);
    for(const [user,{bonds,banter}] of accounts){
      const bond=bonds.sort((a,b)=>a.lastAt-b.lastAt).reduce(mergeBonds);
      insert.run(user,JSON.stringify(bond),Number(banter));
    }
  }
  // Transactional outbox for the live brain (control/docs/LIVE_BRAIN.md).
  // Call inside the same transaction as the mutation: a rollback removes the
  // event too, so the UI can never show a write that did not persist.
  emit(type,payload={}){
    const id='evt_'+randomUUID().replace(/-/g,'');
    const info=this.db.prepare('INSERT INTO brain_event(id,type,at,scope,payload) VALUES (?,?,?,?,?)').run(id,type,now(),payload.scope??null,JSON.stringify(payload));
    const seq=Number(info.lastInsertRowid);
    if(seq%512===0)this.db.prepare('DELETE FROM brain_event WHERE seq<=?').run(seq-5000);
    return {seq,id};
  }
  eventsSince(seq=0,{limit=200,scope=null}={}){
    const n=Math.max(1,Math.min(1000,Number(limit)||200)),from=Number(seq)||0;
    const rows=scope
      ?this.db.prepare('SELECT * FROM brain_event WHERE seq>? AND (scope=? OR scope IS NULL) ORDER BY seq LIMIT ?').all(from,scope,n)
      :this.db.prepare('SELECT * FROM brain_event WHERE seq>? ORDER BY seq LIMIT ?').all(from,n);
    return rows.map(r=>({seq:r.seq,id:r.id,type:r.type,at:r.at,...parse(r.payload)}));
  }
  eventHead(){return this.db.prepare('SELECT COALESCE(MAX(seq),0) seq FROM brain_event').get().seq;}
  close(){this.db.close();}
  #inTransaction=false;
  tx(fn){
    // A Studio save can edit a character and its personality together. Let
    // the outer transaction own rollback, including both history entries.
    if(this.#inTransaction)return fn();
    this.db.exec('BEGIN IMMEDIATE');
    this.#inTransaction=true;
    try{const r=fn();this.db.exec('COMMIT');return r;}
    catch(e){this.db.exec('ROLLBACK');throw e;}
    finally{this.#inTransaction=false;}
  }
  prefs(s){
    const user=accountOf(s);
    const row=this.db.prepare('SELECT body FROM prefs WHERE scope=?').get(s);
    const saved=row?parse(row.body):{};
    const p={character:null,voice:null,mode:'manual',stable:{},adaptive:{},adaptiveMeta:{},autoMemory:false,confirmMemory:true,memoryLimit:8,memoryChars:900,mood:null,bond:normalizeBond(),...saved};
    if (/^[1-9]\d{16,19}:[1-9]\d{16,19}$/.test(s) && !Object.hasOwn(saved,'callMemory')) {
      // Old guest session accounting serialized the old false default along
      // with lastVoiceAt. A configured profile or evidence of prior Brain use
      // makes that old value ambiguous, so keep it off in those cases.
      const legacyGuest = saved.autoMemory===false && !saved.initialized && saved.lastVoiceAt>0 &&
        !saved.character && !saved.voice && !saved.mood && saved.mode==='manual' &&
        !Object.keys(saved.stable??{}).length && !Object.keys(saved.adaptive??{}).length &&
        !(this.hasBrainPeople() && this.db.prepare('SELECT 1 FROM people WHERE scope=? AND user_id=?').get(s,user));
      p.callMemory = !Object.hasOwn(saved,'autoMemory') || saved.autoMemory===true || legacyGuest;
    }
    if(user){
      const account=this.db.prepare('SELECT bond,banter FROM account_bonds WHERE user_id=?').get(user);
      if(account)p.bond=parse(account.bond);
      p.banter=account?.banter!==0;
    }
    return p;
  }
  pinCallDefault(s){
    this.db.prepare(`UPDATE prefs SET body=json_set(body,'$.callMemory',json('true'))
      WHERE scope=? AND json_type(body,'$.callMemory') IS NULL AND json_type(body,'$.autoMemory')='false'`).run(s);
  }
  setPrefs(s,patch){
    if(accountOf(s) && changesBond(patch))return this.tx(()=>this.#writePrefs(s,patch));
    return this.#writePrefs(s,patch);
  }
  #writePrefs(s,patch,previous=this.prefs(s)){
    const user=accountOf(s);
    const p={...previous,...patch};
    if(Object.hasOwn(patch,'autoMemory') && !Object.hasOwn(patch,'callMemory'))p.callMemory=patch.autoMemory===true;
    if(patch.autoMemory===false)this.purgeCandidates(s);
    const local={...p};
    if(user){
      delete local.bond;
      delete local.banter;
      if(changesBond(patch)){
        p.bond=normalizeBond(p.bond);
        p.banter=p.banter!==false;
        if(patch.bond && p.bond.sessions)local.lastVoiceAt=p.bond.lastAt || 0;
        this.db.prepare(`INSERT INTO account_bonds VALUES (?,?,?) ON CONFLICT(user_id)
          DO UPDATE SET bond=excluded.bond,banter=excluded.banter`).run(user,JSON.stringify(p.bond),Number(p.banter));
      }
    }
    this.db.prepare('INSERT INTO prefs VALUES (?,?) ON CONFLICT(scope) DO UPDATE SET body=excluded.body').run(s,JSON.stringify(local));
    return p;
  }
  row(r){return r?{id:r.id,kind:r.kind,rev:r.rev,updated:r.updated,...parse(r.body)}:null;}
  get(s,k,id){ensure(kinds.includes(k),'Unknown profile kind.');const r=this.db.prepare('SELECT * FROM items WHERE scope=? AND kind=? AND id=?').get(s,k,id);ensure(r,'Profile not found or access denied.');return this.row(r);}
  list(s,k,{offset=0,limit=25,query='',category=''}={}){ensure(kinds.includes(k),'Unknown profile kind.');if(k==='memoryCandidate')this.db.prepare("DELETE FROM items WHERE scope=? AND kind='memoryCandidate' AND updated<?").run(s,now()-86400000); const rows=this.db.prepare('SELECT * FROM items WHERE scope=? AND kind=? ORDER BY updated DESC,id LIMIT 1000').all(s,k).map(r=>this.row(r));const q=query.toLowerCase();return rows.filter(r=>(!q||JSON.stringify(r).toLowerCase().includes(q))&&(!category||r.category===category)).slice(offset,offset+limit);}
  create(s,k,input,extra={}){ensure(kinds.includes(k),'Unknown profile kind.');ensure(this.db.prepare('SELECT count(*) n FROM items WHERE scope=? AND kind=?').get(s,k).n< (k==='memory'?1000:100),'Profile limit reached.'); const body=['proposal','memoryCandidate'].includes(k)?extra:(k==='memory'?{...memoryBody(input),by:String(s).split(':')[1],...extra}:{...clean(k,input),...extra});const id=randomUUID();this.db.prepare('INSERT INTO items VALUES (?,?,?,?,?,?)').run(id,s,k,JSON.stringify(body),1,now());const refs=k==='memory'?{memoryId:id,...(String(s).includes(':')?{personId:String(s).split(':')[1]}:{}),about:body.about??'',topics:body.keywords??[]}:{};this.emit(k==='memory'?'MemoryCreated':'EntityCreated',{scope:s,kind:k,id,changed:Object.keys(body),...refs});return this.get(s,k,id);}
  bootstrap(s){const p=this.prefs(s);if(p.initialized)return p;return this.tx(()=>{const profile=p.character?this.get(s,'character',p.character):this.list(s,'character',{limit:1})[0]??this.create(s,'character',{name:'Kiku',description:'Warm, friendly, conversational and respectful.',language:'en'});return this.setPrefs(s,{initialized:true,character:profile.id});});}
  update(s,k,id,patch,expected,extra={}){return this.tx(()=>{const old=this.get(s,k,id);ensure(old.rev===expected,'Profile changed; reopen the page.');const {id:_i,kind:profileKind,rev,updated,...body}=old;const next={...body,...(k==='memory'?{kind:MEMORY_KINDS.includes(profileKind)?profileKind:'fact',...memoryBody(patch,true)}:clean(k,patch,true)),...extra};if(k==='character'||k==='voice'){this.db.prepare('INSERT INTO history VALUES (?,?,?,?)').run(id,rev,JSON.stringify(body),updated);this.db.prepare('DELETE FROM history WHERE id=? AND rev<=?').run(id,rev-25);}this.db.prepare('UPDATE items SET body=?,rev=rev+1,updated=? WHERE id=? AND scope=?').run(JSON.stringify(next),now(),id,s);const archived=k==='memory'&&(Number(patch.validTo)>0||Number(patch.expiresAt)>0);const refs=k==='memory'?{memoryId:id,...(String(s).includes(':')?{personId:String(s).split(':')[1]}:{}),topics:next.keywords??[]}:{};this.emit(k==='memory'?(archived?'MemoryArchived':'MemoryUpdated'):'EntityUpdated',{scope:s,kind:k,id,changed:[...new Set([...Object.keys(patch),...Object.keys(extra)])],...refs});return this.get(s,k,id);});}
  history(s,k,id){this.get(s,k,id);return this.db.prepare('SELECT rev,updated,body FROM history WHERE id=? ORDER BY rev DESC LIMIT 25').all(id).map(r=>({...r,body:parse(r.body)}));}
  revert(s,k,id,rev){const current=this.get(s,k,id);const old=this.history(s,k,id).find(r=>r.rev===rev);ensure(old,'Version not available.');return this.update(s,k,id,old.body,current.rev);}
  activate(s,k,id){ensure(['character','voice'].includes(k),'Not an active profile type.');this.get(s,k,id);return this.setPrefs(s,{[k]:id});}
  duplicate(s,k,id){const old=this.get(s,k,id);return this.create(s,k,{...old,name:(old.name.slice(0,68)+' (copy)')},k==='voice'?{reference:old.reference,quality:old.quality,native:old.native??{},post:old.post??{},consent:old.consent}:{});}
  remove(s,k,id,expected){return this.tx(()=>{const old=this.get(s,k,id);ensure(old.rev===expected,'Profile changed; reopen the page.');this.db.prepare('DELETE FROM items WHERE id=? AND scope=?').run(id,s);this.emit(k==='memory'?'MemoryDeleted':'EntityDeleted',{scope:s,kind:k,id,...(k==='memory'?{memoryId:id,...(String(s).includes(':')?{personId:String(s).split(':')[1]}:{})}:{})});const p=this.prefs(s);if(p[k]===id)this.setPrefs(s,{[k]:null});return old;});}
  clearAllMemories(s){return this.tx(()=>{const ids=this.db.prepare("SELECT id FROM items WHERE scope=? AND kind IN ('memory','memoryCandidate')").all(s).map(r=>r.id);const n=this.db.prepare("DELETE FROM items WHERE scope=? AND kind='memory'").run(s).changes;const c=this.db.prepare("DELETE FROM items WHERE scope=? AND kind='memoryCandidate'").run(s).changes;if(ids.length)this.emit('MemoryDeleted',{scope:s,kind:'memory',ids,count:ids.length,reason:'all memories cleared'});return n+c;});}
  clearMemory(s,category){ensure(category,'Select a category.');return this.tx(()=>{const rows=this.list(s,'memory',{category,limit:1000});for(const r of rows)this.db.prepare('DELETE FROM items WHERE id=? AND scope=?').run(r.id,s);if(rows.length)this.emit('MemoryDeleted',{scope:s,kind:'memory',ids:rows.map(r=>r.id),count:rows.length,reason:'category cleared'});return rows.length;});}
  globals(guild){const r=this.db.prepare('SELECT body FROM globals WHERE guild=?').get(guild);return r?parse(r.body):{};}
  setGlobal(guild,key,value){const data={...this.globals(guild),[key]:value};this.db.prepare('INSERT INTO globals VALUES (?,?) ON CONFLICT(guild) DO UPDATE SET body=excluded.body').run(guild,JSON.stringify(data));return data;}
  personality(s,patch){return this.tx(()=>{const p=this.prefs(s);this.db.prepare('INSERT INTO personality_history VALUES (?,?,?,?)').run(s,randomUUID(),JSON.stringify({mode:p.mode,stable:p.stable,adaptive:p.adaptive}),now());this.db.prepare('DELETE FROM personality_history WHERE scope=? AND id NOT IN (SELECT id FROM personality_history WHERE scope=? ORDER BY updated DESC,rowid DESC LIMIT 25)').run(s,s);if(patch.mode==='manual'){this.db.prepare("DELETE FROM items WHERE scope=? AND kind='proposal'").run(s);this.db.prepare('DELETE FROM observations WHERE scope=?').run(s);}return this.setPrefs(s,{...patch,...(patch.stable?{stable:{...p.stable,...clean('personality',patch.stable,true)}}:{})});});}
  personalityHistory(s){return this.db.prepare('SELECT id,body,updated FROM personality_history WHERE scope=? ORDER BY updated DESC,rowid DESC LIMIT 25').all(s).map(r=>({...r,body:parse(r.body)}));}
  revertPersonality(s,id){const r=this.personalityHistory(s).find(x=>x.id===id);ensure(r,'History not found.');return this.tx(()=>{const p=this.prefs(s);this.db.prepare('INSERT INTO personality_history VALUES (?,?,?,?)').run(s,randomUUID(),JSON.stringify({mode:p.mode,stable:p.stable,adaptive:p.adaptive}),now());this.db.prepare('DELETE FROM personality_history WHERE scope=? AND id NOT IN (SELECT id FROM personality_history WHERE scope=? ORDER BY updated DESC,rowid DESC LIMIT 25)').run(s,s);return this.setPrefs(s,r.body);});}
  propose(s,patch,reason){const p=this.prefs(s);if(p.mode==='manual')return null;const changes=clean('personality',patch,true);ensure(Object.keys(changes).length,'No changes proposed.');return this.create(s,'proposal',{}, {changes,reason:text(reason,500,true)});}
  resolveProposal(s,id,approve){return this.tx(()=>{const r=this.get(s,'proposal',id);const p=this.prefs(s);if(approve){ensure(p.mode!=='manual','Adaptation is disabled.');this.db.prepare('INSERT INTO personality_history VALUES (?,?,?,?)').run(s,randomUUID(),JSON.stringify({mode:p.mode,stable:p.stable,adaptive:p.adaptive}),now());this.db.prepare('DELETE FROM personality_history WHERE scope=? AND id NOT IN (SELECT id FROM personality_history WHERE scope=? ORDER BY updated DESC,rowid DESC LIMIT 25)').run(s,s);const adaptiveMeta={...(p.adaptiveMeta??{})};const updated=now();for(const k of Object.keys(r.changes))adaptiveMeta[k]={confidence:+(r.confidence??0.6),evidence:r.evidence??r.reason,updated};this.setPrefs(s,{adaptive:{...p.adaptive,...r.changes},adaptiveMeta});}this.db.prepare('DELETE FROM items WHERE id=? AND scope=?').run(id,s);return this.prefs(s);});}
  collectMemory(s,input,{confirmed=false,important=false}={}){const p=this.prefs(s);if(!p.autoMemory || ((p.confirmMemory||important) && !confirmed))return null;return this.remember(s,input,{source:'automatic'}).memory;}
  offerMemory(s,input,{important=false}={}){const p=this.prefs(s);if(!p.autoMemory)return {state:'disabled'};const data=memoryBody(input);if(this.list(s,'memory',{limit:1000,category:data.category}).some(r=>shouldMerge(r,data)))return {state:'duplicate'};if(!p.confirmMemory&&!important)return {state:'saved',memory:this.remember(s,data,{source:'automatic'}).memory};this.db.prepare("DELETE FROM items WHERE scope=? AND kind='memoryCandidate' AND updated<?").run(s,now()-86400000);return {state:'pending',candidate:this.create(s,'memoryCandidate',{}, {candidate:data,important:!!important})};}
  resolveMemory(s,id,approve){return this.tx(()=>{const c=this.get(s,'memoryCandidate',id);ensure(c.updated>=now()-86400000,'Memory proposal expired.');let result=null;if(approve){ensure(this.prefs(s).autoMemory,'Automatic memory is disabled.');result=this.remember(s,c.candidate,{source:c.candidate.source??'candidate'}).memory;}this.db.prepare('DELETE FROM items WHERE scope=? AND id=?').run(s,id);this.emit('EntityDeleted',{scope:s,kind:'memoryCandidate',id,changed:approve?['approved']:['rejected']});return result;});}
  observeAdaptation(s,{interactionId,patch,reason}){const p=this.prefs(s);if(p.mode==='manual')return {state:'disabled'};const changes=clean('personality',patch,true);ensure(Object.keys(changes).length,'No changes proposed.');ensure(typeof interactionId==='string'&&interactionId.length>0&&interactionId.length<=128,'Invalid observation ID.');text(reason,500,true);const canonical=JSON.stringify(Object.entries(changes).sort(([a],[b])=>a.localeCompare(b)));const fingerprint=createHash('sha256').update(canonical).digest('hex');return this.tx(()=>{this.db.prepare('DELETE FROM observations WHERE scope=? AND updated<?').run(s,now()-30*86400000);const old=this.db.prepare('SELECT body FROM observations WHERE scope=? AND fingerprint=?').get(s,fingerprint);if(!old&&this.db.prepare('SELECT count(*) n FROM observations WHERE scope=?').get(s).n>=100)return {state:'limit'};const body=old?parse(old.body):{ids:[],proposed:false};if(body.proposed||body.ids.includes(interactionId))return {state:'duplicate'};body.ids.push(interactionId);const threshold=p.mode==='hybrid'?5:3;let proposal=null;if(body.ids.length>=threshold){proposal=this.propose(s,changes,reason);body.proposed=true;}this.db.prepare('INSERT INTO observations VALUES (?,?,?,?) ON CONFLICT(scope,fingerprint) DO UPDATE SET body=excluded.body,updated=excluded.updated').run(s,fingerprint,JSON.stringify(body),now());return proposal?{state:'pending',proposal}:{state:'observed',count:body.ids.length,threshold};});}
  purgeCandidates(s){this.db.prepare("DELETE FROM items WHERE scope=? AND kind='memoryCandidate'").run(s);}

  // Mem0-style write path: reconcile against neighbours, then link the result.
  // Exact duplicates are a NOOP, close paraphrases merge, and a real change of a
  // person-linked fact supersedes the old row instead of leaving both active.
  remember(s,input,{source='manual'}={}){
    const data=memoryBody({...input,source:input.source??source});
    const existing=this.list(s,'memory',{limit:1000,category:data.category});
    const decision=reconcile(existing,{...data,supersedes:input.supersedes});
    if(decision.action==='noop'&&decision.target)return {state:'duplicate',memory:decision.target};
    if(decision.action==='merge'&&decision.target){const merged=mergeInto(decision.target,data);const {id,kind,rev,updated,...patch}=merged;return {state:'merged',memory:this.update(s,'memory',id,memoryPatch(patch),rev)};}
    const links=linkCandidates(this.list(s,'memory',{limit:1000}),{...data,id:'pending'});
    const created=this.create(s,'memory',{...data,validFrom:data.validFrom??now(),links});
    if(decision.action==='supersede'&&decision.target){
      this.update(s,'memory',decision.target.id,supersedePatch(decision.target,created.id),decision.target.rev);
      return {state:'superseded',memory:created,replaced:decision.target.id};
    }
    return {state:'created',memory:created};
  }
  retrieve(s,{query='',category='',kind='',about='',visibility='',limit=8,now=Date.now(),touch=true}={}){let rows=this.list(s,'memory',{limit:1000});if(category)rows=rows.filter(r=>r.category===category);if(kind)rows=rows.filter(r=>r.kind===kind);if(about)rows=rows.filter(r=>r.about===about);if(visibility)rows=rows.filter(r=>(r.visibility??'private')===visibility);const {ranked}=rankMemories(rows,{query,now,limit});if(touch&&ranked.length){const stmt=this.db.prepare('UPDATE items SET body=? WHERE id=? AND scope=?');for(const m of ranked){const {score,id,kind,rev:_r,updated:_u,...rest}=m;const body={...rest,kind};const next=reinforce(body,now);stmt.run(JSON.stringify({...body,...next}),id,s);Object.assign(m,next);}}if(ranked.length)this.emit('MemoryRetrieved',{scope:s,ids:ranked.map(m=>m.id),count:ranked.length,query,category});return ranked;}
  memoryBriefing(s,{query='',category='',kind='',about='',visibility='',language='en',limit,maxChars,touch=true}={}){const p=this.prefs(s);const n=Math.max(1,Math.min(20,Number(limit??p.memoryLimit??8)));const rows=this.retrieve(s,{query,category,kind,about,visibility,limit:n,touch});const core=coreMemories(this.list(s,'memory',{limit:1000}),{limit:4});return {text:memoryBrief(rows,{language,limit:n,maxChars:Math.max(200,Math.min(1600,Number(maxChars??p.memoryChars??900))),core}),ids:rows.map(r=>r.id),coreIds:core.map(r=>r.id),rows,core};}
  // Group calls only ever receive memories a person explicitly marked as group-visible.
  groupBriefing(guildId,participants=[],{language='en',limit=6,maxChars=900}={}){const groups=[];for(const p of (Array.isArray(participants)?participants:[]).slice(0,8)){const s=guildId+':'+p.id;const rows=this.list(s,'memory',{limit:1000}).filter(r=>(r.visibility??'private')==='group').sort((a,b)=>((b.pinned?1:0)-(a.pinned?1:0))||((b.importance??3)-(a.importance??3))||(b.updated-a.updated));if(rows.length)groups.push({name:p.name,rows});}return {text:peopleBrief(groups,{language,limit,maxChars,participants}),groups:groups.map(g=>g.name),count:groups.reduce((n,g)=>n+g.rows.length,0)};}
  memoryStats(s){
    const rows=this.list(s,'memory',{limit:1000}),now=Date.now();
    const categories={},kinds={},visibility={private:0,group:0};
    let pinned=0,importance=0,strength=0,ret=0,linked=0,superseded=0,expired=0,insights=0;
    for(const r of rows){
      categories[r.category]=(categories[r.category]??0)+1;
      kinds[r.kind??'fact']=(kinds[r.kind??'fact']??0)+1;
      if(r.pinned)pinned++;
      if(r.supersededBy)superseded++;
      if(r.expiresAt&&r.expiresAt<=now)expired++;
      if(r.kind==='insight')insights++;
      if((r.links??[]).length)linked++;
      importance+=r.importance??3;
      strength+=Number(r.strength)>0?Number(r.strength):baseStrength(r);
      ret+=retrievability(r,now);
      visibility[(r.visibility??'private')]++;
    }
    const active=rows.length-superseded-expired;
    return {total:rows.length,active:Math.max(0,active),pinned,kinds,categories,visibility,linked,superseded,expired,insights,averageImportance:rows.length?+(importance/rows.length).toFixed(1):0,averageStrength:rows.length?+(strength/rows.length).toFixed(1):0,averageRetrievability:rows.length?+(ret/rows.length).toFixed(2):0,candidates:this.list(s,'memoryCandidate',{limit:100}).length};
  }
  // Generative-Agents reflection without an LLM: repeated category+person
  // patterns become reviewable insight candidates. Nothing is auto-trusted.
  reflect(s,{minCluster=3,maxInsights=4,language='en'}={}){
    const {candidates,clusters}=reflect(this.list(s,'memory',{limit:1000}),{minCluster,maxInsights,language});
    const pending=this.list(s,'memoryCandidate',{limit:100}).map(r=>r.candidate?.cluster).filter(Boolean);
    let created=0;
    for(const c of candidates){
      if(pending.includes(c.cluster))continue;
      this.create(s,'memoryCandidate',{},{candidate:memoryBody(c),important:true});
      created++;
    }
    return {clusters,candidates:candidates.length,created};
  }
  // Consolidation pass: merge near-duplicates, reflect on clusters and report the
  // weakest active rows. Eviction is only ever a suggestion, never automatic.
  consolidate(s,{language='en'}={}){
    const rows=[...this.list(s,'memory',{limit:1000})].sort((a,b)=>a.updated-b.updated);
    const kept=[];let merged=0;
    for(const r of rows){
      if(r.supersededBy||(r.expiresAt&&r.expiresAt<=now()))continue;
      const target=kept.find(x=>x.category===r.category&&shouldMerge(x,r));
      if(!target){kept.push(r);continue;}
      const next=mergeInto(target,r);
      const {id:_i,kind:_k,rev,updated:_u,...patch}=next;
      this.update(s,'memory',target.id,memoryPatch(patch),target.rev);
      this.remove(s,'memory',r.id,r.rev);merged++;
    }
    const insight=this.reflect(s,{language});
    const weak=evictionCandidates(this.list(s,'memory',{limit:1000}),{limit:8}).map(r=>({id:r.id,content:r.content,category:r.category,heat:r.heat,importance:r.importance,lastUsed:r.lastUsed}));
    return {merged,insights:insight.created,clusters:insight.clusters,weak};
  }
  forgetMemory(s,id){const r=this.get(s,'memory',id);const at=now();return this.update(s,'memory',id,{expiresAt:at,validTo:at},r.rev);}
  pinMemory(s,id,pinned){const r=this.get(s,'memory',id);return this.update(s,'memory',id,{pinned:!!pinned},r.rev);}
  // One global AI identity shared by every surface. It lives in the '@bot'
  // prefs scope so it is not tied to a guild or a person.
  identity(){
    const p=this.prefs('@bot');
    return {name:String(p.identity?.name??'').trim().slice(0,60)||'Kiku',traits:String(p.stable?.traits??p.adaptive?.traits??'').slice(0,350),mood:p.mood?.label??null};
  }
  setIdentity({name}={}){
    const value=text(name,60,true);
    this.setPrefs('@bot',{identity:{...(this.prefs('@bot').identity??{}),name:value}});
    return this.identity();
  }
  // A local profile is just a name under the speaker's own guild:user key.
  // The Brain service alone owns consent, transcripts and its event cursor.
  hasBrainPeople(){
    return !!this.db.prepare("SELECT 1 FROM sqlite_master WHERE type='table' AND name='people'").get();
  }
  profileRevoked(scope,userId){
    if(!this.hasBrainPeople())return false;
    return !!this.db.prepare('SELECT 1 FROM people WHERE scope=? AND user_id=? AND allowed=0').get(scope,userId);
  }
  ensureCallProfile(guildId,userId,name){
    if(![guildId,userId].every(id=>typeof id==='string'&&/^\d{17,20}$/.test(id)))return false;
    const scope=`${guildId}:${userId}`;
    if(this.profileRevoked(scope,userId))return false;
    if(this.db.prepare("SELECT 1 FROM items WHERE scope=? AND kind='person' AND json_valid(body) AND json_extract(body,'$.userId')=? LIMIT 1").get(scope,userId))return false;
    this.notePerson(scope,{userId,name,transcript:null});
    return true;
  }
  callProfiles(scope){
    if(!/^\d{17,20}:\d{17,20}$/.test(scope))return [];
    const guild=scope.split(':')[0];
    // Keep excerpts, facts, UUIDs and all other per-user data out of the
    // desktop roster. A matching guild prefix alone is not proof of identity.
    const hasPeople=this.hasBrainPeople();
    const permitted=hasPeople?`AND NOT EXISTS (
      SELECT 1 FROM people WHERE people.scope IN (items.scope,?)
      AND people.user_id=json_extract(items.body,'$.userId') AND people.allowed=0)`:'';
    const rows=this.db.prepare(`SELECT scope,json_extract(body,'$.userId') AS userId,
      json_extract(body,'$.name') AS name FROM items WHERE scope GLOB ?
      AND kind='person' AND json_valid(body) ${permitted} ORDER BY updated DESC`)
      .all(guild+':*',...(hasPeople?[scope]:[]));
    const people=new Map();
    for(const row of rows){
      const {userId,name}=row;
      if(typeof userId!=='string'||!/^\d{17,20}$/.test(userId)||row.scope!==guild+':'+userId||
        typeof name!=='string'||!name.trim()||people.has(userId))continue;
      people.set(userId,{userId,name:name.slice(0,80)});
    }
    return [...people.values()];
  }
  // One person row per Discord user in a scope. The same user id always
  // updates the existing row, so a later transcript never duplicates a person.
  // Transcripts are capped at 500 chars in the row and 160 in the event; an
  // identical consecutive transcript is a repeat and emits no second event.
  notePerson(s,{userId,name='',transcript=null}={}){
    ensure(typeof s==='string'&&s.length>0&&s.length<=64,'Invalid scope.');
    const uid=String(userId??'').trim().slice(0,40);
    ensure(uid,'A Discord user id is required.');
    const label=String(name??'').trim().slice(0,80)||('User '+uid);
    const said=transcript==null?null:(String(transcript).replace(/\s+/g,' ').trim().slice(0,500)||null);
    return this.tx(()=>{
      // Resolve by stable Discord ID across the entire scope, not just the
      // latest 100 people; otherwise an older person is inserted again.
      const row=this.row(this.db.prepare("SELECT * FROM items WHERE scope=? AND kind='person' AND json_valid(body) AND json_extract(body, '$.userId')=? ORDER BY updated DESC LIMIT 1").get(s,uid));
      if(!row){
        const id=randomUUID(),body={userId:uid,name:label,transcript:said??'',lastTranscript:said??'',seen:1,firstSeen:now(),lastSeen:now()};
        this.db.prepare('INSERT INTO items VALUES (?,?,?,?,?,?)').run(id,s,'person',JSON.stringify(body),1,now());
        const person=this.get(s,'person',id);
        const event=this.emit('PersonSeen',{scope:s,personId:id,userId:uid,label:person.name,name:person.name,transcript:said?said.slice(0,160):null});
        return {person,event,repeated:false};
      }
      if(said!=null&&said===row.lastTranscript)return {person:row,event:null,repeated:true};
      const next={...row,name:label,seen:(row.seen??1)+1,lastSeen:now(),...(said!=null?{transcript:said,lastTranscript:said}:{})};
      const {id:_i,kind:_k,rev:_r,updated:_u,...body}=next;
      this.db.prepare('UPDATE items SET body=?,rev=rev+1,updated=? WHERE id=? AND scope=?').run(JSON.stringify(body),now(),row.id,s);
      const person=this.get(s,'person',row.id);
      const event=this.emit('PersonSeen',{scope:s,personId:row.id,userId:uid,label:person.name,name:person.name,transcript:said?said.slice(0,160):null});
      return {person,event,repeated:false};
    });
  }
  captureText(s,text,{name=''}={}){
    const p=this.prefs(s),userId=String(s).split(':')[1]??'';
    // A person is an entity, not a memory: note who spoke even when automatic
    // memory is off, but only keep a transcript excerpt when it is on.
    if(userId)this.notePerson(s,{userId,name,transcript:p.autoMemory?text:null});
    if(!p.autoMemory)return {state:'disabled',saved:0,pending:0};const found=extractMemories(text);let saved=0,pending=0;for(const m of found){const r=this.offerMemory(s,m,{important:(m.importance??3)>=5});if(r.state==='saved')saved++;else if(r.state==='pending')pending++;}return {state:'captured',saved,pending};}
  // Points belong to one member on one server, outside preferences and
  // personal backups. Viewing or previewing a rule never rewrites its totals.
  moderationScore(guildId, userId, resetMinutes, nowMs = now()) {
    checkDiscordId(guildId);
    checkDiscordId(userId);
    const cutoff = moderationCutoff(resetMinutes, nowMs);
    return this.db.prepare(`SELECT points FROM moderation_scores
      WHERE guild_id=? AND user_id=? AND last_hit>?`).get(guildId, userId, cutoff)?.points ?? 0;
  }
  discardExpiredModerationScores(guildId, resetMinutes, nowMs = now()) {
    checkDiscordId(guildId);
    const cutoff = moderationCutoff(resetMinutes, nowMs);
    this.db.prepare('DELETE FROM moderation_scores WHERE guild_id=? AND last_hit<=?').run(guildId, cutoff);
  }
  setModerationScore(guildId, userId, points, nowMs = now()) {
    checkDiscordId(guildId);
    checkDiscordId(userId);
    ensure(unsigned(nowMs), 'Invalid moderation timestamp.');
    ensure(unsigned(points), 'Invalid moderation points.');
    if (points === 0) {
      this.db.prepare('DELETE FROM moderation_scores WHERE guild_id=? AND user_id=?').run(guildId, userId);
      return 0;
    }
    const total = Math.min(points, 1000000);
    this.db.prepare(`INSERT INTO moderation_scores(guild_id,user_id,reset_key,points,last_hit)
      VALUES (?,?,?,?,?) ON CONFLICT(guild_id,user_id) DO UPDATE SET
      points=excluded.points,last_hit=excluded.last_hit`).run(guildId, userId, randomUUID(), total, nowMs);
    return total;
  }
  moderationScores(guildId, resetMinutes, nowMs = now()) {
    checkDiscordId(guildId);
    const cutoff = moderationCutoff(resetMinutes, nowMs);
    const rows = this.db.prepare(`
      SELECT s.reset_key AS key, s.user_id, s.points,
        (SELECT json_extract(body,'$.name') FROM items
         WHERE scope=s.guild_id || ':' || s.user_id AND kind='person' AND json_valid(body)
           AND json_extract(body,'$.userId')=s.user_id
         ORDER BY updated DESC LIMIT 1) AS name
      FROM moderation_scores s WHERE s.guild_id=? AND s.last_hit>?
      ORDER BY s.last_hit DESC, s.user_id LIMIT 100
    `).all(guildId, cutoff);
    return rows.map(row => ({key:row.key, name:speakerName(row.name, row.user_id), points:row.points}));
  }
  resetModerationScore(guildId, key) {
    checkDiscordId(guildId);
    if (typeof key !== 'string' || key.length !== 36) return false;
    return this.db.prepare('DELETE FROM moderation_scores WHERE guild_id=? AND reset_key=?').run(guildId, key).changes === 1;
  }
  friendship(guildId,userId) {
    const p = this.prefs(scope(guildId,userId));
    return {score: bondAfterIdle(p.bond).familiarity, banter: p.banter !== false};
  }
  friendships(guildId) {
    ensure(/^\d{1,20}$/.test(guildId ?? ''), 'Open Studio in a server.');
    const prefix = `${guildId}:`, pattern = prefix + '[0-9]*';
    const at = now();
    // Include new speakers before their first completed session and older
    // session records without a matching person. SQLite's single MAX picks
    // the name from the latest matching row. No transcript leaves SQLite.
    const rows = this.db.prepare(`
      WITH speakers AS (
        SELECT scope, json_extract(body,'$.name') AS name, updated AS seen
        FROM items
        WHERE scope GLOB ? AND kind='person' AND json_valid(body)
          AND scope = ? || json_extract(body,'$.userId')
        UNION ALL
        SELECT scope, NULL, 0 FROM prefs
        WHERE scope GLOB ? AND json_valid(body) AND json_type(body,'$.lastVoiceAt')='integer'
      ), latest AS (
        SELECT scope, name, MAX(seen) AS seen FROM speakers
        WHERE length(scope) <= ? AND substr(scope, ?) NOT GLOB '*[^0-9]*'
        GROUP BY scope
      )
      SELECT l.scope, l.name, a.bond, a.banter
      FROM latest l LEFT JOIN prefs p ON p.scope=l.scope AND json_valid(p.body)
      LEFT JOIN account_bonds a ON a.user_id=substr(l.scope,?)
      ORDER BY MAX(l.seen, COALESCE(json_extract(p.body,'$.lastVoiceAt'),0)) DESC, l.scope LIMIT 50
    `).all(pattern, prefix, pattern, prefix.length + 20, prefix.length + 1, prefix.length + 1);
    return rows.map(row => {
      const {familiarity: score, sessions, seconds} = bondAfterIdle(row.bond?parse(row.bond):null, at);
      const name = speakerName(row.name, row.scope.slice(prefix.length));
      return {name, score, level: familiarityLabel(score), sessions, seconds, banter: row.banter !== 0};
    });
  }
  recordSession(s,seconds){
    return this.tx(()=>{
      const p=this.prefs(s);
      return this.#writePrefs(s,{bond:bondAfterSession(p.bond,seconds)},p);
    });
  }
  setMood(s,mood){if(mood==null){this.setPrefs(s,{mood:null});return null;}ensure(typeof mood==='object','Invalid mood.');const label=text(mood.label,40,true),note=text(mood.note??'',200),energy=Math.round(Number(mood.energy??50)),warmth=Math.round(Number(mood.warmth??50));ensure(Number.isFinite(energy)&&energy>=0&&energy<=100&&Number.isFinite(warmth)&&warmth>=0&&warmth<=100,'Mood values must be 0-100.');const next={label,note,energy,warmth,updated:Date.now()};this.setPrefs(s,{mood:next});return next;}
  // Learned traits fade like memories. Only traits with no new evidence for
  // maxAgeDays are pruned; the stable foundation and the voice never change.
  personalityDecay(s,{maxAgeDays=45}={}){
    return this.tx(()=>{
      const p=this.prefs(s),now=Date.now(),adaptive={...p.adaptive},meta={...p.adaptiveMeta};
      let removed=0;
      for(const [k,m] of Object.entries(meta)){
        if(!adaptive[k])continue;
        const age=(now-Number(m?.updated??0))/86400000;
        if(age>maxAgeDays){delete adaptive[k];delete meta[k];removed++;}
      }
      if(removed){
        this.db.prepare('INSERT INTO personality_history VALUES (?,?,?,?)').run(s,randomUUID(),JSON.stringify({mode:p.mode,stable:p.stable,adaptive:p.adaptive}),now);
        this.db.prepare('DELETE FROM personality_history WHERE scope=? AND id NOT IN (SELECT id FROM personality_history WHERE scope=? ORDER BY updated DESC,rowid DESC LIMIT 25)').run(s,s);
        this.setPrefs(s,{adaptive,adaptiveMeta:meta});
      }
      return {removed,remaining:Object.keys(adaptive).length};
    });
  }
  // Edit or clear one learned trait. The stable foundation is a separate layer
  // and is never touched here; confidence is stored with the evidence date so
  // the decay pass can tell fresh observations from stale ones.
  setLearnedTrait(s,key,value,{confidence=0.7}={}){
    ensure(typeof key==='string'&&Object.hasOwn(fields.personality,key),'Unknown personality trait.');
    const p=this.prefs(s),adaptive={...p.adaptive},meta={...p.adaptiveMeta},next=String(value??'').trim().slice(0,400);
    if(!next){delete adaptive[key];delete meta[key];}
    else{adaptive[key]=next;meta[key]={confidence:Math.min(1,Math.max(0,Number(confidence)||0.7)),updated:Date.now()};}
    return this.personality(s,{adaptive,adaptiveMeta:meta});
  }
  personalityPreset(s,name){let values;try{values=preset(name);}catch(e){fail(e.message);}return this.tx(()=>{const p=this.prefs(s);this.db.prepare('INSERT INTO personality_history VALUES (?,?,?,?)').run(s,randomUUID(),JSON.stringify({mode:p.mode,stable:p.stable,adaptive:p.adaptive}),now());this.db.prepare('DELETE FROM personality_history WHERE scope=? AND id NOT IN (SELECT id FROM personality_history WHERE scope=? ORDER BY updated DESC,rowid DESC LIMIT 25)').run(s,s);return this.setPrefs(s,{stable:clean('personality',values)});});}
  resetBond(s){return this.setPrefs(s,{bond:{sessions:0,seconds:0,familiarity:0,lastAt:null}});}
  expireMemories(s){const now=Date.now(),rows=this.list(s,'memory',{limit:1000});const old=rows.filter(r=>r.expiresAt&&r.expiresAt<=now);for(const r of old)this.db.prepare('DELETE FROM items WHERE id=? AND scope=?').run(r.id,s);return old.length;}
  export(s,k,id){const r=this.get(s,k,id);return {schema:1,kind:k,data:clean(k,r)};}
  import(s,k,doc){ensure(doc?.schema===1 && doc.kind===k,'Invalid export format.');ensure(k==='character'||k==='memory','Voice imports require an authorized reference upload.');return this.create(s,k,doc.data);}
  importMemories(s,doc){ensure(doc?.schema===1&&doc.kind==='memories'&&Array.isArray(doc.data)&&doc.data.length<=1000,'Invalid memory export.');return this.tx(()=>doc.data.map(x=>this.create(s,'memory',x)));}
  exportMemories(s){return {schema:1,kind:'memories',data:this.list(s,'memory',{limit:1000}).map(r=>memoryPatch(r))};}
  exportPersonal(s){const p=this.prefs(s),rows=this.list(s,'memory',{limit:1000});return {schema:1,kind:'personalBackup',data:{characters:this.list(s,'character',{limit:100}).map(r=>({key:r.id,data:clean('character',r)})),activeCharacter:p.character,memories:rows.map(r=>memoryPatch(r)),personality:{mode:p.mode,stable:p.stable,adaptive:p.adaptive,adaptiveMeta:p.adaptiveMeta??{},mood:p.mood??null,bond:p.bond??null,memoryLimit:p.memoryLimit??8,memoryChars:p.memoryChars??900},privacy:{autoMemory:p.autoMemory,callMemory:callMemoryOn(p),confirmMemory:p.confirmMemory}}};}
  // Backups are user-editable. Keep the locally earned bond and banter
  // preference even when a backup includes these fields.
  importPersonal(s,doc){ensure(doc?.schema===1&&doc.kind==='personalBackup'&&doc.data&&typeof doc.data==='object','Invalid personal backup.');const d=doc.data;ensure(Array.isArray(d.characters)&&d.characters.length<=100&&Array.isArray(d.memories)&&d.memories.length<=1000,'Invalid backup limits.');ensure(['manual','adaptive','hybrid'].includes(d.personality?.mode)&&typeof d.privacy?.autoMemory==='boolean'&&typeof d.privacy?.confirmMemory==='boolean','Invalid backup settings.');const stable=clean('personality',d.personality.stable,true),adaptive=clean('personality',d.personality.adaptive,true);const mood=d.personality.mood&&typeof d.personality.mood==='object'?{label:text(d.personality.mood.label??'',40),note:text(d.personality.mood.note??'',200),energy:Math.round(Number(d.personality.mood.energy??50)),warmth:Math.round(Number(d.personality.mood.warmth??50)),updated:now()}:null;return this.tx(()=>{const ids=new Map();for(const item of d.characters){ensure(typeof item.key==='string'&&!ids.has(item.key),'Invalid character identifier.');ids.set(item.key,this.create(s,'character',item.data).id);}for(const item of d.memories)this.create(s,'memory',item);this.setPrefs(s,{stable,adaptive,mode:d.personality.mode,autoMemory:d.privacy.autoMemory,callMemory:d.privacy.autoMemory || d.privacy.callMemory===true,confirmMemory:d.privacy.confirmMemory,...(d.personality.adaptiveMeta&&typeof d.personality.adaptiveMeta==='object'?{adaptiveMeta:d.personality.adaptiveMeta}:{}),...(mood?{mood}:{}),...(['number'].includes(typeof d.personality.memoryLimit)?{memoryLimit:Math.max(1,Math.min(20,d.personality.memoryLimit))}:{}),...(['number'].includes(typeof d.personality.memoryChars)?{memoryChars:Math.max(200,Math.min(1600,d.personality.memoryChars))}:{}),...(ids.has(d.activeCharacter)?{character:ids.get(d.activeCharacter)}:{})});return {characters:d.characters.length,memories:d.memories.length};});}
  // Apply the Studio prompt at call time only. Never copy it into a user's
  // saved preferences or import the bot's mood, history or learned traits.
  voicePrefs(s){
    const p=this.prefs(s);
    if(s==='@bot'||Object.hasOwn(p.stable,'traits'))return p;
    const traits=this.prefs('@bot').stable?.traits;
    return traits?{...p,stable:{...p.stable,traits}}:p;
  }
  snapshot(s){const p=this.voicePrefs(s);return {preferences:p,character:p.character?this.get(s,'character',p.character):null,voice:p.voice?this.get(s,'voice',p.voice):null,memories:this.list(s,'memory',{limit:1000})};}
}
