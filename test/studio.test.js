import {test} from 'node:test';
import assert from 'node:assert/strict';
import {mkdtemp,rm,writeFile,mkdir,readFile} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {execFile} from 'node:child_process';
import {promisify} from 'node:util';
import {Store,Studio,HaruClient,renderCard,characterOptions,commands,scope,fullBackup,fullRestore,oggPages} from '../src/index.js';
import {personalityBrief} from '../src/brain.js';
import {inspectAudio,normalizeAudio,pcmQuality,downloadAttachment,identifyContainer} from '../src/audio.js';
const exec=promisify(execFile);
const A=scope('10','20'), B=scope('10','21'), C=scope('11','20');
// Windows does not permit unlinking open SQLite files (including WAL/SHM).
// Own both the resource and its temporary directory in one ordered teardown.
async function fixture(t,create){
  const root=await mkdtemp(join(tmpdir(),'haru-test-'));
  let resource;
  t.after(async()=>{
    if(resource) await resource.close();
    await rm(root,{recursive:true,force:true,maxRetries:5,retryDelay:100});
  });
  if(!create)return root;
  resource=await create(root);
  return resource;
}
async function store(t){return fixture(t,root=>new Store(root));}
const voice=(s,name='Voice')=>s.create(A,'voice',{name,language:'de'},{reference:'00000000-0000-0000-0000-000000000001.wav',quality:{seconds:4,warnings:[]},consent:{confirmed:true},native:{guidanceScale:1.5},post:{}});
const profile=(s,name='Character')=>s.create(A,'character',{name,description:'Friendly',language:'de'});
test('bootstrap creates exactly one default profile',async t=>{const s=await store(t);const a=s.bootstrap(A),b=s.bootstrap(A);assert.equal(a.character,b.character);assert.equal(s.list(A,'character').length,1);});
test('switching voice preserves active character and stable personality',async t=>{const s=await store(t);const c=profile(s),a=voice(s,'a'),b=voice(s,'b');s.activate(A,'character',c.id);s.personality(A,{stable:{humor:'dry'}});s.activate(A,'voice',a.id);s.activate(A,'voice',b.id);assert.equal(s.prefs(A).character,c.id);assert.equal(s.prefs(A).stable.humor,'dry');assert.equal(s.prefs(A).voice,b.id);});
test('character update and switching preserve voice',async t=>{const s=await store(t),c=profile(s),v=voice(s);s.activate(A,'voice',v.id);s.activate(A,'character',c.id);s.update(A,'character',c.id,{humor:'playful'},c.rev);s.activate(A,'character',profile(s,'Second').id);assert.equal(s.prefs(A).voice,v.id);});
test('SQLite persists profiles and active IDs across reopen',async t=>{const dir=await fixture(t);let s=new Store(dir),c,v;try{c=profile(s);v=voice(s);s.activate(A,'character',c.id);s.activate(A,'voice',v.id);s.create(A,'memory',{category:'food',content:'tea'});s.setPrefs(A,{autoMemory:true});}finally{s.close();}s=new Store(dir);try{const p=s.snapshot(A);assert.equal(p.character.id,c.id);assert.equal(p.voice.id,v.id);assert.equal(p.memories[0].content,'tea');assert.equal(p.preferences.autoMemory,true);}finally{s.close();}});
test('cross-user and cross-server isolation on get, edit, activate, remove, export',async t=>{const s=await store(t),c=profile(s),m=s.create(A,'memory',{category:'private',content:'secret'});for(const who of [B,C]){assert.equal(s.list(who,'memory').length,0);assert.throws(()=>s.get(who,'memory',m.id),/access denied/);assert.throws(()=>s.update(who,'character',c.id,{name:'bad'},c.rev));assert.throws(()=>s.activate(who,'character',c.id));assert.throws(()=>s.remove(who,'memory',m.id,m.rev));assert.throws(()=>s.export(who,'memory',m.id));}});
test('stale profile edits fail without overwriting current revision',async t=>{const s=await store(t),c=profile(s);s.update(A,'character',c.id,{humor:'dry'},c.rev);assert.throws(()=>s.update(A,'character',c.id,{humor:'other'},c.rev),/changed/);assert.equal(s.get(A,'character',c.id).humor,'dry');});
test('version restore preserves current version and voice selection',async t=>{const s=await store(t),c=profile(s),v=voice(s);s.activate(A,'voice',v.id);s.update(A,'character',c.id,{description:'New'},c.rev);s.revert(A,'character',c.id,1);assert.equal(s.get(A,'character',c.id).description,'Friendly');assert.equal(s.history(A,'character',c.id).length,2);assert.equal(s.prefs(A).voice,v.id);});
test('duplication creates new ID and shares reference, without selecting',async t=>{const s=await store(t),v=voice(s);s.activate(A,'voice',v.id);const copy=s.duplicate(A,'voice',v.id);assert.notEqual(copy.id,v.id);assert.equal(copy.reference,v.reference);assert.equal(s.prefs(A).voice,v.id);});
test('deleting selected character does not clear active voice',async t=>{const s=await store(t),c=profile(s),v=voice(s);s.activate(A,'voice',v.id);s.activate(A,'character',c.id);s.remove(A,'character',c.id,c.rev);assert.equal(s.prefs(A).character,null);assert.equal(s.prefs(A).voice,v.id);});
test('character import ignores injected ID/reference and validates fields',async t=>{const s=await store(t);const r=s.import(A,'character',{schema:1,kind:'character',data:{name:'Good',reference:'../../secret',id:'evil'}});assert.notEqual(r.id,'evil');assert.equal(r.reference,undefined);assert.throws(()=>s.import(A,'character',{schema:1,kind:'character',data:{name:'',language:'invalid'}}));});
test('native language, gender and backchannel validation',async t=>{const s=await store(t);assert.throws(()=>s.create(A,'character',{name:'X',gender:'unsupported'}));assert.throws(()=>s.create(A,'character',{name:'X',language:'xx'}));assert.throws(()=>s.create(A,'character',{name:'X',backchannel:'extreme'}));assert.equal(s.create(A,'character',{name:'X',backchannel:'mid',language:'de'}).language,'de');});
test('voice configuration cannot be imported without authorized audio path',async t=>{const s=await store(t);assert.throws(()=>s.import(A,'voice',{schema:1,kind:'voice',data:{name:'X'}}),/authorized reference/);});
test('memory disabled by default, important data requires confirmation even when general flag disabled',async t=>{const s=await store(t);const m={category:'pref',content:'tea'};assert.equal(s.collectMemory(A,m),null);s.setPrefs(A,{autoMemory:true,confirmMemory:false});assert.equal(s.collectMemory(A,m,{important:true}),null);const r=s.offerMemory(A,m,{important:true});assert.equal(r.state,'pending');assert.equal(s.list(A,'memory').length,0);s.resolveMemory(A,r.candidate.id,true);assert.equal(s.list(A,'memory').length,1);});
test('disabling memory purges candidates and prevents new automatic saves',async t=>{const s=await store(t);s.setPrefs(A,{autoMemory:true});const r=s.offerMemory(A,{category:'test',content:'candidate'});s.setPrefs(A,{autoMemory:false});assert.throws(()=>s.resolveMemory(A,r.candidate.id,true));assert.equal(s.offerMemory(A,{category:'test',content:'next'}).state,'disabled');});
test('memory category clear does not touch other scopes or categories',async t=>{const s=await store(t);s.create(A,'memory',{category:'food',content:'tea'});s.create(A,'memory',{category:'other',content:'one'});s.create(B,'memory',{category:'food',content:'coffee'});assert.equal(s.clearMemory(A,'food'),1);assert.equal(s.list(A,'memory').length,1);assert.equal(s.list(B,'memory').length,1);});
test('memory import is atomic and search is case insensitive',async t=>{const s=await store(t);assert.throws(()=>s.importMemories(A,{schema:1,kind:'memories',data:[{category:'food',content:'tea'},{category:'',content:'invalid'}]}));assert.equal(s.list(A,'memory').length,0);s.importMemories(A,{schema:1,kind:'memories',data:[{category:'food',content:'Tea'}]});assert.equal(s.list(A,'memory',{query:'TEA'}).length,1);});
test('manual mode rejects adaptation; approved adaptive layer cannot overwrite stable',async t=>{const s=await store(t);assert.equal(s.propose(A,{humor:'new'},'because'),null);s.personality(A,{mode:'adaptive',stable:{humor:'dry'}});const r=s.propose(A,{humor:'warm'},'repeated requests');s.resolveProposal(A,r.id,true);assert.equal(s.prefs(A).stable.humor,'dry');assert.equal(s.prefs(A).adaptive.humor,'warm');});
test('adaptive and hybrid use three and five distinct observations',async t=>{const s=await store(t);for(const [mode,count] of [['adaptive',3],['hybrid',5]]){s.personality(A,{mode:'manual'});s.personality(A,{mode});for(let i=0;i<count;i++){const obs={interactionId:'i'+i,patch:{humor:'warm'},reason:'repeat'};const r=s.observeAdaptation(A,obs);assert.equal(r.state,i===count-1?'pending':'observed');assert.equal(s.observeAdaptation(A,obs).state,'duplicate');}}});
test('reject proposal and revert stable personality preserve active voice',async t=>{const s=await store(t),v=voice(s);s.activate(A,'voice',v.id);s.personality(A,{mode:'hybrid',stable:{humor:'dry'}});s.personality(A,{stable:{humor:'new'}});const hist=s.personalityHistory(A).find(r=>r.body.stable.humor==='dry');s.revertPersonality(A,hist.id);const p=s.propose(A,{humor:'learned'},'repeat');s.resolveProposal(A,p.id,false);assert.equal(s.prefs(A).stable.humor,'dry');assert.equal(s.prefs(A).voice,v.id);assert.equal(s.list(A,'proposal').length,0);});
test('personal backup restores only own data and leaves voice intact',async t=>{const s=await store(t),v=voice(s),c=profile(s);s.activate(A,'voice',v.id);s.activate(A,'character',c.id);s.create(A,'memory',{category:'food',content:'tea'});const d=s.exportPersonal(A);s.importPersonal(B,d);assert.equal(s.snapshot(B).character.name,c.name);assert.equal(s.prefs(B).voice,null);assert.equal(s.prefs(A).voice,v.id);assert.equal(s.list(B,'memory').length,1);});
test('full backup restores SQLite and audio file bytes; rejects tampering',async t=>{const dir=await fixture(t),root=join(dir,'live'),dest=join(dir,'backup'),restored=join(dir,'restored');const s=new Store(root);let v;try{v=voice(s);s.activate(A,'voice',v.id);}finally{s.close();}await mkdir(join(root,'voices','references'),{recursive:true});await writeFile(join(root,'voices','references',v.reference),'fixture audio');await fullBackup(root,dest);await fullRestore(dest,restored);const r=new Store(restored);try{assert.equal(r.prefs(A).voice,v.id);}finally{r.close();}assert.equal((await readFile(join(restored,'voices','references',v.reference),'utf8')),'fixture audio');await writeFile(join(dest,'voices','references',v.reference),'tampered');await assert.rejects(fullRestore(dest,join(dir,'invalid')),/integrity/);});
const template={lead:'Lead',headers:{persona:'Persona',name:'Name',gender:'Gender',backchannel:'Backchannels',other_name:'Other',relationship:'Relationship',situation:'Situation'},gender:{female:'female',male:'male'},backchannel:{mid:'moderate'}};
const config={card_templates:{en:template,de:template},system_prompt_max_chars:4000};
test('Haru prompt preserves stable core and omits conflicting learned fields',()=>{const p=renderCard(config,{name:'Haru',humor:'Dry',language:'de',backchannel:'mid'},'de',{mode:'hybrid',stable:{traits:'kind'},adaptive:{humor:'wild',traits:'cold',vocabulary:'casual'}});assert.match(p,/Dry/);assert.match(p,/kind/);assert.match(p,/casual/);assert.match(p,/moderate/);assert.doesNotMatch(p,/wild|cold/);});
test('German character cards default to a German situation',()=>{
  assert.equal(characterOptions({name:'Haru',language:'de'},'de',{}).situation,'Ein lockeres Gespräch.');
  assert.equal(characterOptions({name:'Haru',language:'en'},'en',{}).situation,'A conversation.');
});
test('Haru card refuses unsupported templates and model reserved tokens',()=>{assert.throws(()=>renderCard(config,{name:'Haru'},'ja'));assert.throws(()=>renderCard(config,{name:'<|im_start|>'},'en'));});
test('Haru client uses documented endpoint, reference ID, guidance and same character language',async()=>{const requests=[];const fetchImpl=async(url,o)=>{requests.push([url,o]);return new Response(JSON.stringify(url.endsWith('/api/config')?config:url.endsWith('/api/reference_audio')?{id:'ref1',seconds:4}:{id:'session1'}),{status:200});};const h=new HaruClient({fetchImpl});const r=await h.session({card:{name:'Haru',language:'de'},voice:{language:'en',native:{guidanceScale:1.7}},bytes:Buffer.from('test')});assert.equal(requests.length,3);assert.match(requests[1][0],/reference_audio$/);assert.deepEqual(requests[1][1].body,Buffer.from('test'));const b=JSON.parse(requests[2][1].body);assert.equal(b.reference_audio_id,'ref1');assert.equal(b.guidance_scale,1.7);assert.equal(r.id,'session1');assert.match(r.webSocket,/api\/chat\?session_id=session1/);assert.throws(()=>new HaruClient({baseURL:'https://public.example.com'}));});
test('Discord attachment URL allowlist blocks SSRF and size abuse before fetch',async()=>{await assert.rejects(downloadAttachment({size:10,url:'http://127.0.0.1/attachments/1'},'/tmp/never'),/Discord attachment/);await assert.rejects(downloadAttachment({size:999999999,url:'https://cdn.discordapp.com/attachments/1'},'/tmp/never'),/too large/);await assert.rejects(downloadAttachment({size:10,url:'https://cdn.discordapp.com.evil.example/attachments/1'},'/tmp/never'),/Discord attachment/);});
test('audio consent required before any download',async t=>{const st=await fixture(t,root=>new Studio({dataDir:root}));await assert.rejects(st.audio.import({name:'sample.wav'},false),/permission/);});
test('PCM quality rejects silence and severe clipping, estimates quality of varying signal',()=>{const n=24000*4;const b=Buffer.alloc(n*2);assert.throws(()=>pcmQuality(b),/quiet/);b.fill(0xff);for(let i=0;i<n;i++)b.writeInt16LE(32767,i*2);assert.throws(()=>pcmQuality(b),/clips/);for(let i=0;i<n;i++)b.writeInt16LE(i%24000<12000?0:Math.round(6000*Math.sin(i/15)),i*2);assert.equal(pcmQuality(b).speakerCheck,'not measured');});
test('real FFmpeg normalization and duration rejection (WAV, MP3, FLAC, M4A)',async t=>{const dir=await fixture(t);for(const ext of ['wav','mp3','flac','m4a']){const f=join(dir,'original.'+ext),out=join(dir,ext+'-norm.wav');await exec('ffmpeg',['-v','error','-f','lavfi','-i','sine=frequency=440:sample_rate=44100:duration=4','-ac','2',f]);assert.equal((await inspectAudio(f)).channels,2);await normalizeAudio(f,out);const p=await inspectAudio(out);assert.equal(p.sampleRate,24000);assert.equal(p.channels,1);}const small=join(dir,'short.wav');await exec('ffmpeg',['-v','error','-f','lavfi','-i','sine=duration=1',small]);await assert.rejects(inspectAudio(small),/3 and 180/);});
test('malformed files are rejected before invoking decoders',async t=>{const dir=await fixture(t),f=join(dir,'fake.wav');await writeFile(f,'file /etc/passwd\nfile /etc/shadow');await assert.rejects(identifyContainer(f),/Unsupported/);});
test('real Ogg page parsing detects truncation',async t=>{const dir=await fixture(t),f=join(dir,'in.ogg');await exec('ffmpeg',['-v','error','-f','lavfi','-i','anullsrc=r=24000:cl=mono','-t','4','-c:a','libopus','-page_duration','133333',f]);const b=await readFile(f),p=oggPages(b);assert.ok(p.length>10);assert.ok(p.at(-1).granule>0n);assert.throws(()=>oggPages(b.subarray(0,b.length-3)));});
// Discord interaction contract tests: fake interaction objects, not a live Discord API session.
function interaction({name='character',sub='studio',user='20',guild='10',admin=false,customId,values,fields,options={},fromMessage=true,uploads=[],permission=false}={}){
  const type=customId?(fields?'modal':values?'select':'button'):'slash';
  return {commandName:name,guildId:guild,user:{id:user},memberPermissions:{has:()=>admin},customId,values,
    fields:{getTextInputValue:k=>fields?.[k]??'',getUploadedFiles:()=>({size:uploads.length,first:()=>uploads[0]}),getCheckbox:()=>permission},
    options:{getSubcommand:()=>sub,getAttachment:k=>options[k]??null,getString:k=>options[k]??null,getBoolean:k=>options[k]??null},
    isChatInputCommand:()=>type==='slash',isButton:()=>type==='button',isStringSelectMenu:()=>type==='select',isModalSubmit:()=>type==='modal',isFromMessage:()=>type==='modal'&&fromMessage,
    calls:[],async reply(p){this.calls.push('reply');assert.ok(!this.replied&&!this.deferred);this.replied=true;this.response=derive(p);this.raw=p;},
    async deferReply(p){this.calls.push('deferReply');assert.ok(!this.replied&&!this.deferred);this.deferred=true;this.flags=p.flags;},
    async update(p){this.calls.push('update');assert.ok(!this.replied&&!this.deferred);assert.ok(type==='button'||type==='select'||this.isFromMessage());this.replied=true;this.response=derive(p);this.raw=p;},
    async deferUpdate(){this.calls.push('deferUpdate');assert.ok(!this.replied&&!this.deferred);assert.ok(type==='button'||type==='select'||this.isFromMessage());this.deferred=true;},
    async editReply(p){this.calls.push('editReply');assert.ok(this.replied||this.deferred);this.response=derive(p);this.raw=p;},
    async showModal(p){this.calls.push('showModal');assert.ok(!this.replied&&!this.deferred);this.modal=p;this.replied=true;}};
}
async function ui(t,runtime={},options={}){return fixture(t,root=>new Studio({dataDir:root,runtime,...options,haruOptions:{fetchImpl:async()=>new Response(JSON.stringify({ready:true}),{status:200})}}));}
const flatten=(list=[])=>list.flatMap(c=>[c,...flatten(c.components??[]),...(c.accessory?[c.accessory]:[])]);
// Simulate what Discord renders for Components V2, so existing tests can keep
// asserting on titles, descriptions, fields and status notes.
function derive(p){
  if(!p?.components?.length)return p;
  const texts=flatten(p.components).filter(c=>c.type===10).map(c=>c.content);
  const titleIndex=texts.findIndex(t=>t.startsWith('# '));
  const fields=[],body=[];
  if(titleIndex<0)return {...p,embeds:[],content:texts.join('\n\n')};
  const note=texts.slice(0,titleIndex).join('\n\n');
  for(const t of texts.slice(titleIndex+1)){
    const m=t.match(/^\u200B\*\*(.+?)\*\*\n([\s\S]*)$/);
    if(m){fields.push({name:m[1],value:m[2]});continue;}
    body.push(t);
  }
  return {...p,embeds:[{title:texts[titleIndex].slice(2),description:body.join('\n\n'),fields}],content:note};
}
const controls=i=>flatten(i.response?.components??[]).filter(c=>[2,3,5,6,7,8].includes(c.type));
const allComponents=i=>flatten(i.response?.components??[]);
const button=(i,l)=>controls(i).find(x=>x.label===l);
const menu=(i,l)=>controls(i).find(x=>x.placeholder===l);
async function click(st,i,control,extras={}){assert.ok(control,'control missing');const n=interaction({customId:control.custom_id,user:i.user.id,guild:i.guildId,...extras});assert.equal(await st.handle(n),true);return n;}
test('all seven slash commands render private pages within Discord limits',async t=>{const st=await ui(t);assert.equal(commands.length,7);for(const name of commands.map(x=>x.name)){const i=interaction({name,admin:true});assert.equal(await st.handle(i),true);assert.ok(i.flags===undefined||i.flags===64,`${name} must defer with the ephemeral flag only`);assert.equal((i.flags??0)|(i.response.flags??0),32832,`${name} must carry the Components V2 flag on the message`);assert.ok(i.response.embeds?.length,`${name} missing embed`);assert.equal(i.raw.components[0].type,17,`${name} is not a Components V2 container`);assert.equal(i.raw.embeds,undefined,`${name} still sends a legacy embed`);assert.equal(i.raw.content,undefined,`${name} still sends legacy content`);assert.ok(allComponents(i).length<=40);assert.ok(allComponents(i).filter(c=>c.type===1).every(r=>r.components.length<=5));}});
test('modal submits stay owner bound; cancelling a modal leaves the opener reusable',async t=>{
  const st=await ui(t),i=interaction();await st.handle(i);
  const b=button(i,'Create');
  const good=await click(st,i,b);assert.ok(good.modal);
  const bad=await click(st,i,good.modal,{fields:{name:'X'},user:'21'});assert.match(bad.response.content,/another user/);
  const reused=await click(st,i,b);assert.ok(reused.modal);
  assert.notEqual(good.modal.custom_id,reused.modal.custom_id);
  const submitted=await click(st,i,reused.modal,{fields:{name:'Example',description:'Test'}});
  assert.equal(submitted.response.embeds[0].title,'Example');
  const staleModal=await click(st,i,{...good.modal,custom_id:'hst:unknown'},{fields:{name:'Stale'}});
  assert.match(staleModal.response.content,/expired/);
});
test('actual UI path creates and activates character through modal and button',async t=>{const st=await ui(t),i=interaction();await st.handle(i);const m=await click(st,i,button(i,'Create'));const r=await click(st,i,m.modal,{fields:{name:'Miku',description:'Cheerful'}});assert.equal(r.response.embeds[0].title,'Miku');const x=await click(st,r,button(r,'Activate'));assert.match(x.response.content,/Saved/);assert.equal(st.store.snapshot(A).character.name,'Miku');});
test('admin-only profile delete is rechecked at confirmation',async t=>{const st=await ui(t),c=profile(st.store),i=interaction({admin:true});await st.handle(i);const detail=await click(st,i,menu(i,'Open saved profile'),{values:[c.id],admin:true});const confirmation=await click(st,detail,menu(detail,'Profile actions'),{values:['delete'],admin:true});const denied=await click(st,confirmation,button(confirmation,'Confirm'),{admin:false});assert.match(denied.response.content,/Administrator/);assert.equal(st.store.get(A,'character',c.id).name,c.name);});
test('unsupported settings display read-only; non-admin cannot access supported model changes',async t=>{const st=await ui(t,{settingDescriptors:()=>({llm:{type:'enum',choices:['one','two'],current:'one'}})});const i=interaction({name:'settings'});await st.handle(i);const p=await click(st,i,menu(i,'Settings category'),{values:['Performance']});assert.equal(menu(p,'Edit supported global setting'),undefined);assert.match(p.response.embeds[0].fields.find(x=>x.name==='Quantization').value,/unsupported/);});
test('Memory brain stats, reflection and weak review are reachable from /memory', async (t) => {
  const st = await ui(t);
  for (const content of ['Alex works at a bakery', 'Alex likes the morning shift', 'Alex wants more free time']) {
    st.store.remember(A, { category: 'work', content, about: 'Alex', kind: 'fact' });
  }
  const i = interaction({ name: 'memory', sub: 'stats' });
  await st.handle(i);
  assert.equal(i.response.embeds[0].title, 'Memory brain');
  assert.ok(button(i, 'Reflect'));
  const reflected = await click(st, i, button(i, 'Reflect'));
  assert.match(reflected.response.content, /insight suggestion/);
  const weak = await click(st, reflected, button(reflected, 'Weak'));
  assert.equal(weak.response.embeds[0].title, 'Weak memories');
});

test('Personality Studio shows the friend role and the exact friend prompt', async (t) => {
  const st = await ui(t);
  st.store.personality(A, { mode: 'adaptive', stable: { traits: 'Warm and playful' }, adaptive: { humor: 'dry' }, adaptiveMeta: { humor: { confidence: 0.7, updated: Date.now() } } });
  st.store.setMood(A, { label: 'relaxed', note: 'evening call', energy: 40, warmth: 70 });
  const i = interaction({ name: 'personality' });
  await st.handle(i);
  assert.equal(i.raw.components[0].type, 17);
  assert.ok(i.response.embeds[0].fields.some((f) => f.name === 'Role' && /warm, direct, casual/.test(f.value)));
  const friend = await click(st, i, button(i, 'Friend prompt'));
  assert.equal(friend.response.embeds[0].title, 'Friend brief');
  const role = friend.response.embeds[0].fields.find((f) => f.name === 'Role and behavior').value;
  assert.doesNotMatch(role, /not an assistant/i);
  assert.match(role, /talk like a friend/i);
  assert.match(role, /friend in a live voice call/i);
  assert.match(role, /relaxed/i);
});

test('renderer stays within 40 components including the container and nested buttons',async()=>{
  const {render}=await import('../src/ui.js');
  const fields=Array.from({length:12},(_,k)=>({name:`Field ${k}`,value:'x'.repeat(80)}));
  const rows=Array.from({length:4},()=>({type:1,components:Array.from({length:5},(_,k)=>({type:2,style:2,label:`Button ${k}`,custom_id:`b${k}`}))}));
  const p=render({title:'Big page',description:'d'.repeat(300),fields},rows);
  const all=flatten(p.components);
  assert.ok(all.length<=40,`sent ${all.length} components`);
  const kept=all.filter(c=>c.type===1);
  assert.equal(kept.length,4,'navigation rows must survive a long page');
  for(const row of kept)assert.equal(row.components.length,5,'a row was cut');
  assert.equal(all[0].type,17);
});
test('studio pages refresh their live stats in place',async t=>{
  let reads=0;
  const st=await ui(t,{status:async()=>{reads++;return {gpu:'9000 / 12000 MiB used',vram:'3000 MiB free · 40% util',audioModel:'Haru Q8 (Vulkan0)',voiceChannel:'Not connected'};}},{liveStats:true,liveInterval:25});
  const i=interaction({name:'dashboard'});await st.handle(i);
  await new Promise((r)=>setTimeout(r,90));
  assert.ok(reads>0,'live stats were never read');
  const field=i.response.embeds[0].fields.find((f)=>f.name==='📡 Live');
  assert.ok(field,'live field missing from the refreshed page');
  assert.match(field.value,/9000 \/ 12000 MiB used/);
  assert.match(field.value,/3000 MiB free/);
});
test('renderer gives select menus their own row',async()=>{
  const {render}=await import('../src/ui.js');
  const p=render({},[{type:1,components:[{type:3,custom_id:'s',options:[],placeholder:'x'},{type:2,style:2,label:'B',custom_id:'b'},{type:2,style:2,label:'C',custom_id:'c'}]}]);
  const rows=flatten(p.components).filter(c=>c.type===1);
  assert.equal(rows.length,2);
  assert.ok(rows.every((r)=>!(r.components.some((c)=>c.type===3)&&r.components.length>1)));
  assert.deepEqual(rows[1].components.map((c)=>c.custom_id),['b','c']);
});
test('action rows only ever contain interactive components',async()=>{
  const {render}=await import('../src/ui.js');
  const p=render({},[{type:1,components:[{type:10,content:'Haru Q4'},{type:2,style:2,label:'Switch',custom_id:'b'}]}]);
  const all=flatten(p.components);
  const rows=all.filter(c=>c.type===1);
  assert.ok(rows.length>0);
  assert.ok(rows.every((r)=>r.components.every((c)=>[2,3,5,6,7,8].includes(c.type))),'a text display stayed inside an action row');
  assert.ok(all.some((c)=>c.type===10&&c.content==='Haru Q4'),'the text moved out instead of being dropped');
});
test('Memory Studio exposes limits, people, core and categories as Components V2', async (t) => {
  const st = await ui(t);
  const first = st.store.remember(A, { category: 'work', content: 'Alex works at a bakery', about: 'Alex', kind: 'fact' });
  st.store.remember(A, { category: 'work', content: 'Alex likes the morning shift', about: 'Alex', kind: 'fact' });
  st.store.remember(A, { category: 'music', content: 'Mira plays bass', about: 'Mira', kind: 'fact' });
  st.store.pinMemory(A, first.memory.id, true);

  const i = interaction({ name: 'memory' });
  await st.handle(i);
  assert.equal(i.response.flags, 32832);
  for (const name of ['Settings', 'People', 'Core', 'Categories', 'Export']) assert.ok(button(i, name), name + ' button missing');
  assert.ok(allComponents(i).some((c) => c.type === 14), 'sections are separated');
  assert.ok(allComponents(i).every((c) => c.type !== 1 || c.components.length <= 5));

  const settings = await click(st, i, button(i, 'Settings'));
  assert.equal(settings.response.embeds[0].title, 'Memory context');
  assert.ok(menu(settings, 'Memory limit per call'));
  assert.ok(menu(settings, 'Character budget'));

  const corePage = interaction({ name: 'memory' });
  await st.handle(corePage);
  const core = await click(st, corePage, button(corePage, 'Core'));
  assert.equal(core.response.embeds[0].title, 'Core memory');

  const peoplePage = interaction({ name: 'memory' });
  await st.handle(peoplePage);
  const people = await click(st, peoplePage, button(peoplePage, 'People'));
  assert.equal(people.response.embeds[0].title, 'People in your memory');
  const picker = menu(people, 'Open a person');
  assert.ok(picker, 'person picker missing');
  const person = await click(st, people, picker, { values: ['Alex'] });
  assert.equal(person.response.embeds[0].title, 'Memory Studio');
  assert.match(person.response.embeds[0].description, /About: Alex/);
});

test('Personality Studio exposes presets, learned trait editing, bond and memory limits', async (t) => {
  const st = await ui(t);
  st.store.personality(A, { mode: 'adaptive', adaptive: { humor: 'dry' }, adaptiveMeta: { humor: { confidence: 0.7, updated: Date.now() } } });
  const i = interaction({ name: 'personality' });
  await st.handle(i);
  assert.ok(menu(i, 'Apply personality preset'));
  assert.ok(menu(i, 'Edit learned trait'));
  assert.ok(button(i, 'Bond'));
  assert.ok(button(i, 'Memory limits'));

  const editor = await click(st, i, menu(i, 'Edit learned trait'), { values: ['humor'] });
  assert.ok(editor.modal, 'learned trait modal missing');
  const saved = await click(st, i, editor.modal, { fields: { value: 'gentle', confidence: '80' } });
  assert.equal(saved.response.embeds[0].title, 'Personality Studio');
  assert.equal(st.store.prefs(A).adaptive.humor, 'gentle');
  assert.equal(st.store.prefs(A).adaptiveMeta.humor.confidence, 0.8);

  const bondPage = interaction({ name: 'personality' });
  await st.handle(bondPage);
  const bond = await click(st, bondPage, button(bondPage, 'Bond'));
  assert.equal(bond.response.embeds[0].title, 'Familiarity bond');
});

test('Discord shows one persistent score, call totals and banter preference per user across servers',async t=>{
  const command=commands.find(c=>c.name==='personality').options.find(o=>o.name==='bond');
  assert.match(command.description,/across all servers/);
  assert.match(command.options[0].choices.find(c=>c.value==='reset').name,/across all servers/);
  const reopened=await fixture(t,dataDir=>{
    const first=new Studio({dataDir});
    try{
      first.noteSession('10','20',600);
      first.noteSession('11','20',600);
      first.store.setPrefs(A,{banter:false});
    }finally{first.close();}
    return new Studio({dataDir});
  });
  const show=async(guild,user)=>{
    const i=interaction({name:'personality',sub:'bond',guild,user});
    await reopened.handle(i);
    const view=i.response.embeds[0];
    assert.match(view.description,/across all servers on this Kiku installation/);
    return Object.fromEntries(view.fields.map(f=>[f.name,f.value]));
  };
  const a=await show('10','20'),c=await show('11','20');
  for(const view of [a,c]){
    assert.equal(view.Score,'7 / 100');
    assert.equal(view.Sessions,'2');
    assert.equal(view.Minutes,'20');
  }
  assert.equal(a['Last session'],c['Last session']);
  assert.match(a['Banter across all servers'],/Off for you/);
  assert.match(c['Banter across all servers'],/Off for you/);
  const b=await show('10','21');
  assert.match(b['Banter across all servers'],/On for you/);
  assert.equal(b.Score,'0 / 100');
  assert.equal(b.Sessions,'0');
  assert.equal(b.Minutes,'0');
});

test('Discord bond and personality pages show the same current friendship score without applying decay twice', async t=>{
  const st=await ui(t),i=interaction({name:'personality',sub:'bond'});
  const bond={sessions:8,seconds:3600,familiarity:31.1,lastAt:Date.now()-4*86400000};
  st.store.setPrefs(A,{bond});
  await st.handle(i);
  assert.equal(i.raw.flags,32832);
  const view=i.response.embeds[0];
  assert.equal(view.title,'Familiarity bond');
  const values=Object.fromEntries(view.fields.map(f=>[f.name,f.value]));
  assert.equal(values.Score,'29.9 / 100');
  assert.equal(values.Level,'acquaintance');
  assert.equal(values.Sessions,'8');
  assert.equal(values.Minutes,'60');
  assert.match(view.description,/30 points/);
  assert.match(values['Banter across all servers'],/On for you.*Funny.*Serious rules still apply/);
  const profile=await click(st,i,button(i,'Personality'));
  assert.match(profile.response.embeds[0].fields.find(f=>f.name==='Bond').value,/acquaintance · 29\.9 \/ 100/);
  assert.deepEqual(st.store.prefs(A).bond,bond);
});

test('banter opt-out follows only the caller across servers and a repeated disable does not enable banter',async t=>{
  const st=await ui(t),options={name:'personality',sub:'bond',options:{action:'show'}};
  const bond={sessions:12,seconds:7200,familiarity:31.3,lastAt:Date.now()-4*86400000};
  st.store.setPrefs(A,{bond});
  const i=interaction(options),second=interaction(options);
  await st.handle(i);
  await st.handle(second);
  const disable=button(i,'Disable banter');
  for(const other of [{user:'21'},{guild:'11'}]){
    const denied=await click(st,i,disable,other);
    assert.match(denied.response.content,/another user/);
  }
  assert.notEqual(st.store.prefs(A).banter,false);
  const off=await click(st,i,disable);
  assert.equal(st.store.prefs(A).banter,false);
  assert.match(off.response.embeds[0].fields.find(f=>f.name==='Banter across all servers').value,/Off for you/);
  assert.notEqual(st.store.prefs(B).banter,false);
  assert.equal(st.store.prefs(C).banter,false);
  const repeated=await click(st,second,button(second,'Disable banter'));
  assert.equal(st.store.prefs(A).banter,false);
  const profile=await click(st,repeated,button(repeated,'Personality'));
  const brief=await click(st,profile,button(profile,'Friend prompt'));
  const role=brief.response.embeds[0].fields.find(f=>f.name==='Role and behavior').value;
  assert.equal(role,personalityBrief({name:'Kiku',bond,banter:false}).slice(0,900));
  const on=await click(st,off,button(off,'Enable banter'));
  assert.ok(button(on,'Disable banter'));
  assert.equal(st.store.prefs(A).banter,true);
  assert.equal(st.store.prefs(C).banter,true);
});

test('bond reset needs the caller’s confirmation across servers and keeps account banter and local memories',async t=>{
  const st=await ui(t);
  const resets=[];
  st.runtime.resetParticipation=(guild,user)=>resets.push([guild,user]);
  const bond={sessions:16,seconds:12000,familiarity:72,lastAt:Date.now()};
  st.store.setPrefs(A,{bond,banter:false});
  st.store.setPrefs(B,{bond});
  st.store.create(A,'memory',{category:'food',content:'Tea'});
  st.store.create(C,'memory',{category:'food',content:'Coffee'});
  const i=interaction({name:'personality',sub:'bond',options:{action:'reset'}});
  await st.handle(i);
  assert.equal(i.response.embeds[0].title,'Reset bond');
  assert.match(i.response.embeds[0].description,/across all servers on this Kiku installation/);
  const back=await click(st,i,button(i,'Cancel'));
  assert.equal(back.response.embeds[0].title,'Familiarity bond');
  assert.match((await click(st,i,button(i,'Confirm'))).response.content,/expired/);
  const confirm=await click(st,back,button(back,'Reset bond'));
  assert.match(confirm.response.embeds[0].description,/across all servers on this Kiku installation/);
  for(const other of [{user:'21'},{guild:'11'}]){
    const denied=await click(st,confirm,button(confirm,'Confirm'),other);
    assert.match(denied.response.content,/another user/);
  }
  assert.deepEqual(st.store.prefs(A).bond,bond);
  assert.deepEqual(st.store.prefs(C).bond,bond);
  const done=await click(st,confirm,button(confirm,'Confirm'));
  assert.deepEqual(resets,[['10','20']]);
  assert.equal(done.response.embeds[0].fields.find(f=>f.name==='Score').value,'0 / 100');
  assert.ok(button(done,'Enable banter'));
  for(const s of [A,C])assert.deepEqual(st.store.prefs(s).bond,{sessions:0,seconds:0,familiarity:0,lastAt:null});
  assert.equal(st.store.prefs(A).banter,false);
  assert.equal(st.store.prefs(C).banter,false);
  assert.deepEqual(st.store.list(A,'memory').map(m=>m.content),['Tea']);
  assert.deepEqual(st.store.list(C,'memory').map(m=>m.content),['Coffee']);
  assert.deepEqual(st.store.prefs(B).bond,bond);
});

test('Personality preset and memory settings are reachable without command arguments', async (t) => {
  const st = await ui(t);
  const i = interaction({ name: 'personality' });
  await st.handle(i);
  const preset = await click(st, i, menu(i, 'Apply personality preset'), { values: ['warm'] });
  assert.equal(preset.response.embeds[0].title, 'Apply warm preset');
  const applied = await click(st, preset, button(preset, 'Confirm'));
  assert.equal(applied.response.embeds[0].title, 'Personality Studio');
  assert.match(st.store.prefs(A).stable.traits, /Warm/);
  const memoryPage = interaction({ name: 'memory' });
  await st.handle(memoryPage);
  const limits = await click(st, memoryPage, button(memoryPage, 'Settings'));
  assert.equal(limits.response.embeds[0].title, 'Memory context');
});

test('model changes require confirmed plan and successful runtime acknowledgement',async t=>{let applied=0;const st=await ui(t,{settingDescriptors:()=>({llm:{type:'enum',choices:['one','two'],current:'one',reload:true,scope:'guild'}}),planSetting:()=>({supported:true,description:'Needs 8 GB',reload:true}),applySetting:()=>{applied++;return {applied:true};}});const i=interaction({name:'settings',admin:true});await st.handle(i);const p=await click(st,i,menu(i,'Settings category'),{values:['Performance'],admin:true});const m=await click(st,p,menu(p,'Edit supported global setting'),{values:['llm'],admin:true});const conf=await click(st,m,m.modal,{fields:{value:'two'},admin:true});assert.equal(applied,0);assert.match(conf.response.embeds[0].description,/8 GB/);await click(st,conf,button(conf,'Confirm'),{admin:true});assert.equal(applied,1);assert.equal(st.store.globals('10').llm,'two');});
test('preview without runtime does not fabricate audio',async t=>{const st=await ui(t),v=voice(st.store);st.store.activate(A,'voice',v.id);const i=interaction({name:'voice',sub:'preview'});await st.handle(i);assert.match(i.response.content,/not connected/);assert.equal(i.response.files,undefined);});
test('no Discord command collision: unrelated interactions ignored',async t=>{const st=await ui(t);assert.equal(await st.handle(interaction({name:'ping'})),false);});
test('guild admin cannot change shared bot model without operator authorization',async t=>{const runtime={settingDescriptors:()=>({llm:{type:'enum',choices:['one','two'],current:'one',scope:'bot'}})};const st=await ui(t,runtime);const i=interaction({name:'settings',admin:true});await st.handle(i);const p=await click(st,i,menu(i,'Settings category'),{values:['Performance'],admin:true});assert.equal(menu(p,'Edit supported global setting'),undefined);});
test('simulated Discord WAV upload persists prepared reference with real FFmpeg and explicit mock Haru preprocessor',async t=>{const dir=await fixture(t),f=join(dir,'voice.wav');const samples=24000*4,b=Buffer.alloc(samples*2);for(let i=0;i<samples;i++)b.writeInt16LE(i%24000<12000?0:Math.round(6000*Math.sin(i/15)),i*2);const raw=join(dir,'raw.pcm');await writeFile(raw,b);await exec('ffmpeg',['-v','error','-f','s16le','-ar','24000','-ac','1','-i',raw,f]);const bytes=await readFile(f);let prepared=0;const st=await ui(t,{}, {audioOptions:{fetchImpl:async()=>new Response(bytes,{status:200}),prepareReference:async(input,output)=>{prepared++;await writeFile(output,await readFile(input));return {seconds:4};}}});const i=interaction({name:'voice',sub:'upload',options:{audio:{name:'voice.wav',size:bytes.length,url:'https://cdn.discordapp.com/attachments/10/20/voice.wav'},permission:true,name:'First voice'}});await st.handle(i);assert.equal(prepared,1);assert.equal(i.response.embeds?.[0].title,'Voice Studio');assert.match(i.response.content,/saved and activated/i);const v=st.store.list(A,'voice')[0];assert.equal(v.name,'First voice');assert.equal(v.consent.confirmed,true);assert.ok(button(i,'Preview in call'));const inputs=await st.sessionInputs('10','20');assert.equal(inputs.voice.id,v.id);assert.ok(inputs.reference.length>44);});

// v0.2.3 UX regression coverage: real SQLite, mocked Discord transport.
test('dashboard navigation edits the originating private message and removes stale controls',async t=>{
  const st=await ui(t),i=interaction({name:'dashboard'});await st.handle(i);assert.deepEqual(i.calls,['deferReply','editReply']);
  const v=await click(st,i,button(i,'Voice'));assert.deepEqual(v.calls,['update']);assert.equal(v.response.embeds[0].title,'Voice Studio');
  assert.deepEqual(v.response.attachments,[]);assert.equal(v.response.content,'');assert.equal(v.response.flags,undefined);
  // Navigation is stateless now: the older dashboard message keeps working.
  const old=await click(st,i,button(i,'Character'));assert.deepEqual(old.calls,['update']);assert.ok(old.response.embeds?.length);assert.doesNotMatch(old.response.content??'',/expired/);
  const h=await click(st,v,button(v,'Dashboard'));assert.deepEqual(h.calls,['deferUpdate','editReply']);assert.equal(h.response.embeds[0].title,'Companion Dashboard');
});
test('empty Voice Studio has a working upload button and no unusable preview controls',async t=>{
  const st=await ui(t);const i=interaction({name:'voice',sub:'preview',options:{channel:true}});await st.handle(i);
  assert.equal(i.response.embeds[0].title,'Voice Studio');assert.match(i.response.content,/Upload or select/);assert.ok(button(i,'Upload voice'));assert.equal(button(i,'Preview'),undefined);assert.equal(button(i,'Preview in call'),undefined);assert.equal(menu(i,'Select active voice'),undefined);
  const m=await click(st,i,button(i,'Upload voice'));assert.deepEqual(m.calls,['showModal']);assert.equal(m.modal.components[1].component.type,19);assert.equal(m.modal.components[2].component.type,23);assert.equal(m.modal.components[2].component.default,false);
});
test('Discord voice studio explains that cascade voices are configured separately',async t=>{
  const st=await ui(t,{voiceMode:()=> 'cascade'});const i=interaction({name:'voice'});await st.handle(i);
  assert.match(i.response.embeds[0].description,/profiles are for speech-to-speech/i);
  assert.match(i.response.embeds[0].description,/desktop app under \*\*Voices\*\*/);
});
test('Discord memory studio explains the separate cascade store and deletion boundary',async t=>{
  const st=await ui(t,{voiceMode:()=> 'cascade'});const i=interaction({name:'memory',sub:'studio'});await st.handle(i);
  assert.match(i.response.embeds[0].description,/separate from Cascade Brain/);
  const clear=interaction({name:'memory',sub:'clear'});await st.handle(clear);
  assert.match(clear.response.embeds[0].description,/Cascade Brain memories are not deleted/);
});
test('upload dialog enforces consent, gives recovery navigation and never downloads without permission',async t=>{
  const st=await ui(t);let fetched=0;st.audio.fetchImpl=()=>{fetched++;throw Error('must not fetch');};
  const i=interaction({name:'voice'});await st.handle(i);const m=await click(st,i,button(i,'Upload voice'));
  const r=await click(st,i,m.modal,{fields:{name:'No consent'},uploads:[{name:'voice.wav'}],permission:false});
  assert.deepEqual(r.calls,['deferUpdate','editReply']);assert.match(r.response.content,/permission/i);assert.equal(fetched,0);assert.equal(st.store.list(A,'voice').length,0);assert.ok(button(r,'Voice Studio'));assert.deepEqual(r.response.embeds,[]);
});
test('modal upload auto-selects first voice, preserves existing selection on second and switches in one click',async t=>{
  const st=await ui(t);let prepared=0;const ch=st.store.bootstrap(A).character;
  // Mock only audio preprocessing; genuine store transactions and modal flow.
  st.audio.import=async(a,consent)=>{assert.equal(consent,true);prepared++;return {reference:crypto.randomUUID()+'.wav',quality:{seconds:4,warnings:[]},consent:{confirmed:true}};};
  const i=interaction({name:'voice'});await st.handle(i);let m=await click(st,i,button(i,'Upload voice'));
  let r=await click(st,i,m.modal,{fields:{name:'First'},uploads:[{name:'first.wav'}],permission:true});
  assert.deepEqual(r.calls,['deferUpdate','editReply']);assert.match(r.response.content,/saved and activated/i);const first=st.store.prefs(A).voice;assert.ok(first);assert.ok(button(r,'Preview in call'));
  m=await click(st,r,button(r,'Upload voice'));r=await click(st,r,m.modal,{fields:{name:''},uploads:[{name:'second.wav'}],permission:true});
  assert.match(r.response.content,/existing active voice is unchanged/);assert.equal(st.store.prefs(A).voice,first);assert.equal(prepared,2);
  const second=st.store.list(A,'voice').find(v=>v.name==='second').id;assert.equal(menu(r,'Select active voice').options.find(v=>v.value===first).default,true);
  const switched=await click(st,r,menu(r,'Select active voice'),{values:[second]});assert.deepEqual(switched.calls,['deferUpdate','editReply']);assert.equal(st.store.prefs(A).voice,second);assert.equal(st.store.prefs(A).character,ch);assert.match(switched.response.embeds[0].description,/Active voice: second/);
});
test('playing in a call asks for confirmation; cancel returns to Voice Studio in place',async t=>{
  const st=await ui(t),v=voice(st.store);st.store.activate(A,'voice',v.id);const i=interaction({name:'voice'});await st.handle(i);
  const confirmation=await click(st,i,button(i,'Preview in call'));assert.deepEqual(confirmation.calls,['update']);assert.match(confirmation.response.embeds[0].description,/Everyone/);
  const back=await click(st,confirmation,button(confirmation,'Cancel'));assert.deepEqual(back.calls,['update']);assert.equal(back.response.embeds[0].title,'Voice Studio');assert.ok(button(back,'Preview in call'));
});
test('preview result keeps navigation and old attachments are cleared on return',async t=>{
  const wav=Buffer.alloc(64);wav.write('RIFF',0);wav.write('WAVE',8);const st=await ui(t,{preview:async()=>({wav})});const v=voice(st.store);st.store.activate(A,'voice',v.id);st.audio.bytes=async()=>wav;
  const i=interaction({name:'voice'});await st.handle(i);const r=await click(st,i,button(i,'Preview'));assert.deepEqual(r.calls,['deferUpdate','editReply']);assert.equal(r.response.files[0].name,'preview-A.wav');
  const back=await click(st,r,button(r,'Back to Voice Studio'));assert.deepEqual(back.calls,['update']);assert.deepEqual(back.response.attachments,[]);assert.equal(back.response.files,undefined);assert.equal(back.response.embeds[0].title,'Voice Studio');
});
test('separate slash modal submits still create private replies',async t=>{
  const st=await ui(t),v=voice(st.store);st.store.activate(A,'voice',v.id);const i=interaction({name:'voice',sub:'describe'});await st.handle(i);assert.deepEqual(i.calls,['showModal']);
  const r=await click(st,i,i.modal,{fields:{description:'Calm'},fromMessage:false});assert.deepEqual(r.calls,['deferReply','editReply']);assert.match(r.response.content,/metadata only/);assert.equal(r.flags,64);assert.equal(r.response.flags,32768);
});
test('concurrent actions from one menu are rejected rather than updating over each other',async t=>{
  let release,entered;const pending=new Promise(r=>release=r),ready=new Promise(r=>entered=r);
  const st=await ui(t,{changed:async()=>{entered();await pending;return {applied:true};}});const a=voice(st.store),b=voice(st.store);st.store.activate(A,'voice',a.id);
  const i=interaction({name:'voice'});await st.handle(i);const select=menu(i,'Select active voice');const n=interaction({customId:select.custom_id,values:[b.id]});
  const first=st.handle(n);await ready;const n2=interaction({customId:select.custom_id,values:[a.id]});await st.handle(n2);assert.match(n2.response.content,/already processing/);release();await first;assert.equal(st.store.prefs(A).voice,b.id);
});
test('navigation buttons keep working after the in-memory action table is gone',async t=>{
  const st=await ui(t);
  const i=interaction({name:'dashboard'});await st.handle(i);
  const memory=button(i,'Memory');assert.match(memory.custom_id,/^hst:r:memories/);
  st.actions.clear(); // simulates a bot restart or the 10 minute expiry
  const page=await click(st,i,memory);
  assert.doesNotMatch(page.response.content??'',/expired/);
  assert.ok(page.response.embeds?.length);
  const settings=button(page,'Settings');assert.ok(settings.custom_id.startsWith('hst:r:'));
  st.actions.clear();
  const again=await click(st,page,settings);
  assert.ok(again.response.embeds?.length);
});

test('modal attachment downloads accept Discord ephemeral CDN paths but never external hosts',async t=>{
  const dir=await fixture(t),bytes=Buffer.from('test audio');let requests=0;
  const fetchImpl=async(url,options)=>{requests++;assert.equal(url.hostname,'cdn.discordapp.com');assert.equal(options.redirect,'error');return new Response(bytes);};
  const a={name:'sample.wav',size:bytes.length,url:'https://cdn.discordapp.com/ephemeral-attachments/10/20/sample.wav?ex=123&hm=abc'};
  const file=join(dir,'modal.wav');await downloadAttachment(a,file,100,fetchImpl);assert.deepEqual(await readFile(file),bytes);
  await assert.rejects(downloadAttachment({...a,url:'https://cdn.discordapp.com.evil.example/ephemeral-attachments/10/20/sample.wav'},join(dir,'bad'),100,fetchImpl),/Only Discord/);
  await assert.rejects(downloadAttachment({...a,url:'https://cdn.discordapp.com/ephemeral-attachments/10/20/../private'},join(dir,'bad2'),100,fetchImpl),/Only Discord/);assert.equal(requests,1);
});
test('previously uploaded but unselected voice can be activated directly from Voice Studio',async t=>{
  const st=await ui(t),saved=voice(st.store),i=interaction({name:'voice'});await st.handle(i);
  assert.match(i.response.embeds[0].description,/No active voice/);assert.ok(menu(i,'Select active voice'));assert.equal(button(i,'Preview'),undefined);
  const r=await click(st,i,menu(i,'Select active voice'),{values:[saved.id]});assert.equal(st.store.prefs(A).voice,saved.id);assert.ok(button(r,'Preview'));assert.ok(button(r,'Preview in call'));assert.equal(r.response.embeds[0].title,'Voice Studio');
});

// v0.2.5: primary call action works in the existing ephemeral dashboard.
test('dashboard primary action opens voice setup when empty, then starts and stops in-place with an active voice',async t=>{
  let inCall=false,starts=0,stops=0;
  const st=await ui(t,{liveVoice:true,status:()=>({inCall,canJoin:!inCall}),joinCall:async(i,notify)=>{await notify('Live mic processing notice');starts++;inCall=true;return 'Connected';},leaveCall:async()=>{stops++;inCall=false;return 'Disconnected';}});
  const i=interaction({name:'dashboard'});await st.handle(i);assert.ok(button(i,'Set up voice'));assert.equal(button(i,'Join call'),undefined);const setup=await click(st,i,button(i,'Set up voice'));assert.equal(setup.response.embeds[0].title,'Voice Studio');assert.ok(button(setup,'Upload voice'));
  const v=voice(st.store);st.store.activate(A,'voice',v.id);const ready=interaction({name:'dashboard'});await st.handle(ready);assert.ok(button(ready,'Join call'));const joined=await click(st,ready,button(ready,'Join call'));assert.equal(starts,1);assert.deepEqual(joined.calls,['deferUpdate','editReply','editReply']);assert.match(joined.response.content,/Connected/);assert.ok(button(joined,'Leave call'));const left=await click(st,joined,button(joined,'Leave call'));assert.equal(stops,1);assert.ok(button(left,'Join call'));assert.match(left.response.content,/Disconnected/);
});
test('voice studio separates live Join call from short preview in call',async t=>{const st=await ui(t,{liveVoice:true,joinCall:async()=> 'Connected'});const v=voice(st.store);st.store.activate(A,'voice',v.id);const i=interaction({name:'voice',sub:'studio'});await st.handle(i);assert.ok(button(i,'Join call'));assert.ok(button(i,'Preview in call'));assert.doesNotMatch(i.response.embeds[0].description,/consent:True/);});

test('Model Studio lists states and blocked models expose no download or load control',async t=>{
  const model=(o)=>({id:'haru-q8',label:'Haru-4B Q8_0',short:'Haru Q8',quantization:'Q8_0',backend:'speechcpp',installed:true,active:true,loaded:true,languages:['de','en'],license:'Apache-2.0',capabilities:{fullDuplex:true,voiceCloning:true,characterCards:true,german:true},files:[{name:'Haru-4B-Q8_0.gguf',size:6623102720}],sizeOnDisk:6623102720,benchmark:null,support:{status:'supported',reason:'speech.cpp 0.12.0 worker protocol 4 on Vulkan.'},vramEstimateMb:9200,...o});
  const models=[model(),model({id:'saturn',label:'Saturn-Duplex-5B-DE',short:'Saturn',installed:false,active:false,loaded:false,files:undefined,sizeOnDisk:0,support:{status:'blocked',reason:'Linux-only runtime and no fitting quantized file.'}})];
  const calls=[];
  const st=await ui(t,{models:{list:async()=>models,current:async()=>({id:'haru-q8',label:'Haru-4B Q8_0',loaded:true,switching:false,gpu:{used:8000,total:12227,util:42}}),install:async(...x)=>calls.push(['install',...x]),activate:async(...x)=>calls.push(['activate',...x]),remove:async(...x)=>calls.push(['remove',...x]),benchmark:async(...x)=>calls.push(['benchmark',...x])}});
  const i=interaction({name:'model',admin:true});
  await st.handle(i);
  assert.equal(i.response.embeds[0].title,'Model Studio');
  assert.match(i.response.embeds[0].fields.find(f=>f.name==='Catalogue').value,/Haru-4B Q8_0/);
  const sel=menu(i,'Choose a model');
  assert.ok(sel.options.some(o=>o.value==='saturn'));
  const detail=await click(st,i,sel,{values:['saturn']});
  assert.match(detail.response.embeds[0].description,/cannot run here yet/i);
  assert.equal(controls(detail).some(c=>/^(Download|Switch)/.test(c.label??'')),false);
  assert.equal(calls.length,0);
});
test('Model Studio reports automatic fallback and only ever switches down',async t=>{
  const model=(o)=>({id:'haru-q8',label:'Haru-4B Q8_0',short:'Haru Q8',quantization:'Q8_0',backend:'speechcpp',installed:true,active:false,loaded:false,languages:['de','en'],license:'Apache-2.0',capabilities:{fullDuplex:true,voiceCloning:true,characterCards:true,german:true},files:[{name:'Haru-4B-Q8_0.gguf',size:6623102720}],sizeOnDisk:6623102720,benchmark:null,support:{status:'supported',reason:'speech.cpp 0.12.0 worker protocol 4 on Vulkan.'},vramEstimateMb:9200,...o});
  const models=[model(),model({id:'haru-q5',label:'Haru-4B Q5_K',short:'Haru Q5',quantization:'Q5_K',active:true,loaded:true,vramEstimateMb:7600})];
  const calls=[];
  const current=async()=>({id:'haru-q5',label:'Haru-4B Q5_K',loaded:true,switching:false,preferredId:'haru-q8',preferredLabel:'Haru-4B Q8_0',autoDegrade:true,gpu:{used:8100,total:12227,util:30},degraded:{from:'haru-q8',to:'haru-q5',fromLabel:'Haru-4B Q8_0',toLabel:'Haru-4B Q5_K',reason:'Only 600 MiB VRAM was free.'}});
  const st=await ui(t,{models:{list:async()=>models,current,setAutoDegrade:async v=>calls.push(['auto',v]),install:async()=>{},activate:async()=>{},remove:async()=>{},benchmark:async()=>{}}});
  const i=interaction({name:'model',admin:true});
  await st.handle(i);
  const fields=i.response.embeds[0].fields;
  assert.match(fields.find(f=>f.name==='Fallback active').value,/Q5_K is loaded instead of Haru-4B Q8_0/);
  assert.match(fields.find(f=>f.name==='Automatic fallback').value,/never a larger one/);
  const toggle=button(i,'Disable auto-fallback');
  assert.ok(toggle);
  const after=await click(st,i,toggle,{admin:true});
  assert.deepEqual(calls,[['auto',false]]);
  const cmp=await click(st,after,button(after,'Compare'),{admin:true});
  assert.equal(cmp.response.embeds[0].title,'Compare installed models');
  assert.match(cmp.response.embeds[0].description,/Q8_0/);
});
