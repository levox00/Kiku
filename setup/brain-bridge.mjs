// Bridge routes from the Rune UI to the local brain service
// (docs/BRAIN_CASCADE_INTEGRATION.md sections 3-4, control/docs/BRIDGE.md).
//
// Read routes are GET; mutations (process/approve/revoke) are POST and are only
// reachable through the control bridge's bearer-token check (startControlBridge
// rejects every non-GET request without the token from control-token).
//
// Scope and audience are host-side arguments: the UI may ask for a scope it is
// inspecting, but the values are validated here and never come from model JSON.
import { BrainError } from '../src/brain-client.js';
import { createHash } from 'node:crypto';

const SCOPE_RE = /^\d{1,20}:\d{1,20}$/;
const SNOWFLAKE = /^\d{17,20}$/;
const SESSION_RE = /^[\w:.-]{1,180}$/;
const MAX_AUDIENCE = 50;

export function brainScope(value) {
  const scope = String(value ?? '').trim();
  if (!SCOPE_RE.test(scope)) throw new Error('Scope must look like <guildId>:<userId> (Discord snowflakes).');
  return scope;
}

export function brainAudience(value, scope) {
  const raw = Array.isArray(value) ? value : String(value ?? '').split(',');
  const ids = [...new Set(raw.map((v) => String(v ?? '').trim()).filter(Boolean))];
  if (!ids.length && scope) ids.push(scope.split(':')[1]);
  if (ids.length > MAX_AUDIENCE) throw new Error(`At most ${MAX_AUDIENCE} audience ids are allowed.`);
  for (const id of ids) if (!SNOWFLAKE.test(id)) throw new Error('Every audience id must be a 17-20 digit Discord id.');
  return ids;
}

function scopeOf({ url, body }, fallback) {
  return brainScope(body?.scope ?? url.searchParams.get('scope') ?? fallback ?? '');
}
function audienceOf({ url }, scope) {
  const repeated = url.searchParams.getAll('user');
  const value = repeated.length ? repeated : url.searchParams.get('users');
  return brainAudience(value, scope);
}
const wrap = (result) => (result && typeof result === 'object' && !Array.isArray(result) ? { ok: true, ...result } : { ok: true, data: result ?? null });
const tail = (url, prefix) => decodeURIComponent(url.pathname.slice(prefix.length));
export const serviceEvent = (event, scope) => ({...event, scope, source:'brain-service'});

// Project folders only after every authorized page is at the same revision.
// A folder is navigation, never a new fact or a source for retrieval.
export function projectBrainFolders(scope, revision, nodes, edges) {
  const graphNodes=new Map(nodes), graphEdges=[];
  for(const edge of edges.values()){
    const memory=nodes.get(edge.to);
    if(edge.kind!=='has_memory'||memory?.kind!=='memory'||!Array.isArray(memory.folder_path)||
      nodes.get(edge.from)?.kind!=='person'||edge.from!=='person:'+memory.subject){
      graphEdges.push(edge);
      continue;
    }
    // The vocabulary branch belongs to Kiku's view of this authorized
    // snapshot only. The original owner, evidence and revocation stay intact.
    let parent=edge.from;
    if(memory.memory_kind==='communication' && memory.predicate==='slang' &&
        memory.folder_path[0]==='Vocabulary' && memory.folder_path[1]==='Slang'){
      parent='self';
      if(!graphNodes.has(parent)){
        graphNodes.set(parent,{id:parent,kind:'self',label:'AI'});
        for(const node of nodes.values())if(node.kind==='person')
          graphEdges.push({id:'self:'+node.id,from:'self',to:node.id,kind:'self-person'});
      }
    }
    const root=parent;
    for(const part of memory.folder_path.slice(0,2)){
      if(typeof part!=='string')break;
      const label=part.normalize('NFKC').replace(/\s+/gu,' ').trim();
      if(!label||label.length>64||/[\u0000-\u001f\u007f\u202a-\u202e\u2066-\u2069]/u.test(label))break;
      const key=JSON.stringify([scope,parent,label.toLowerCase()]);
      const id='folder:'+createHash('sha256').update(key).digest('hex').slice(0,32);
      if(!graphNodes.has(id)){
        graphNodes.set(id,{id,kind:'topic',label,subtype:parent===root?'folder':'subfolder',weight:0});
        graphEdges.push({id:'branch:'+id,from:parent,to:id,kind:'has_folder'});
      }
      graphNodes.get(id).weight++;
      parent=id;
    }
    graphEdges.push(parent===edge.from?edge:{...edge,from:parent,kind:'folder_memory'});
  }
  return {revision,nodes:[...graphNodes.values()],edges:graphEdges};
}

// Only the desktop overview has a local profile roster. Scoped requests,
// audience filters and every service endpoint stay entirely service-backed.
export function isDesktopOverview(url){
  return !['scope','users','user'].some(key=>url.searchParams.has(key));
}

export function brainBridgeHandlers({ client, defaultScope = () => '', avatarFor, profilesFor, onProfilesChanged, log = () => {} } = {}) {
  if (!client) throw new Error('brainBridgeHandlers needs a brain client.');
  const guarded = (fn) => async (ctx) => {
    try { return wrap(await fn(ctx)); }
    catch (e) {
      // Keep the message short and free of transcript text.
      const message = e instanceof BrainError ? e.message : String(e?.message ?? e).slice(0, 300);
      log(`[Brain] ${ctx?.method ?? 'GET'} ${ctx?.url?.pathname ?? ''} failed: ${message}`);
      throw e instanceof BrainError ? new BrainError(e.code, message, { endpoint: e.endpoint, status: e.status }) : new Error(message);
    }
  };
  const profiles=(ctx,scope)=>{
    if(!profilesFor||!ctx.auth||scope!==defaultScope()||!isDesktopOverview(ctx.url))return [];
    return profilesFor(scope).filter(({userId})=>SNOWFLAKE.test(userId));
  };
  const graphSnapshot = async (ctx) => {
    const scope = scopeOf(ctx, defaultScope());
    const users = audienceOf(ctx, scope);
    // Each service page is a separate transaction. Retry if a commit lands
    // between pages, so the resulting cursor and graph share one revision.
    for (let attempt=0;attempt<3;attempt++) {
      const nodes=new Map(),edges=new Map();let cursor,revision,changed=false;
      for (let page=0;page<10;page++) {
        const result=await client.snapshot({scope,users,limit:2000,cursor});
        if (!Number.isSafeInteger(result.revision) || !Array.isArray(result.nodes) || !Array.isArray(result.edges)) throw new Error('Brain returned an invalid snapshot.');
        if (revision !== undefined && result.revision !== revision) { changed=true;break; }
        revision=result.revision;
        for(const node of result.nodes)if(node?.id!=null)nodes.set(String(node.id),node);
        for(const edge of result.edges)edges.set(String(edge.id??`${edge.from}:${edge.to}:${edge.kind}`),edge);
        if (!result.has_more) {
          // A profile is navigation only. Never join memories from another
          // scope, shadow a service person or invent a service event.
          for(const {userId,name} of profiles(ctx,scope)){
            if(nodes.has('person:'+userId))continue;
            const id='profile:'+userId;
            nodes.set(id,{id,kind:'person',label:name,subtype:'profile'});
          }
          return projectBrainFolders(scope,revision,nodes,edges);
        }
        if (!Number.isSafeInteger(result.next_cursor) || result.next_cursor <= (cursor??0)) throw new Error('Brain snapshot cursor did not advance.');
        cursor=result.next_cursor;
      }
      if (!changed) throw new Error('Brain graph exceeds the supported snapshot size.');
    }
    throw new Error('Brain changed while loading its graph. Try again.');
  };
  const graphAvatars = async ctx => {
    const scope = scopeOf(ctx, defaultScope());
    const ids = [...new Set((ctx.url.searchParams.get('ids') ?? '').split(','))];
    if (ids.length > 4 || !ids.every(id => SNOWFLAKE.test(id))) throw new Error('Invalid avatar batch.');
    if (!avatarFor) return {avatars:{}};
    // The Rust service includes the complete person roster on every memory page.
    const {nodes} = await client.snapshot({scope, users:audienceOf(ctx,scope), limit:1});
    const people = new Set(nodes.filter(n => n.kind === 'person' && n.id === 'person:' + n.user_id)
      .map(n => n.user_id));
    // Only the authenticated default desktop view can include consent-filtered
    // call profiles. This grants no access to their personal memory scopes.
    for (const {userId} of profiles(ctx,scope)) people.add(userId);
    const avatars = {};
    await Promise.all(ids.filter(id => people.has(id)).map(async id => {
      const image = await avatarFor(scope.split(':')[0], id);
      if (image) avatars[id] = image;
    }));
    return {avatars};
  };
  const graphEvents = async ctx => {
    const scope=scopeOf(ctx,defaultScope());
    const result=await client.events({scope,users:audienceOf(ctx,scope),after:Number(ctx.url.searchParams.get('since'))||0,limit:Number(ctx.url.searchParams.get('limit'))||200});
    if (!Array.isArray(result.events)) throw new Error('Brain returned invalid events.');
    return {...result,events:result.events.map(event=>serviceEvent(event,scope))};
  };
  const graphNode = async ctx => {
    const scope=scopeOf(ctx,defaultScope()), users=audienceOf(ctx,scope);
    const id=tail(ctx.url,'/api/brain/node/');
    if(id.startsWith('profile:')){
      // Check the same service audience as the overview. This id can never
      // be used to call person(), change scope or retrieve another person's memories.
      const {nodes}=await client.snapshot({scope,users,limit:1});
      const row=profiles(ctx,scope).find(({userId})=>id==='profile:'+userId);
      if(!row||nodes.some(n=>n.id==='person:'+row.userId))throw new Error('Profile unavailable.');
      return {person:{display_name:row.name},memories:[]};
    }
    if(id.startsWith('person:'))return client.person(id.slice(7),{scope,users});
    if(id.startsWith('memory:'))return client.memory(id.slice(7),{scope,users});
    throw new Error('Unsupported brain node.');
  };
  return {
    '/api/brain/queue': guarded(async ctx=>{
      if(!ctx.auth || !isDesktopOverview(ctx.url))throw new Error('Desktop overview required.');
      const scope=brainScope(defaultScope());
      const [queue,status]=await Promise.all([client.pending({scope}),client.status()]);
      if(scope!==defaultScope())throw new Error('Brain scope changed.');
      const rows=queue.pending.filter(p=>p.scope===scope && Number.isSafeInteger(p.rows) && p.rows>0);
      const waiting=rows.reduce((sum,p)=>sum+p.rows,0);
      const blocked=status.sessions?.some(s=>s.scope===scope && s.quarantined && rows.some(p=>p.session===s.session));
      return {waiting,blocked:!!blocked};
    }),
    '/api/brain/snapshot': guarded(graphSnapshot),
    '/api/brain/avatars': guarded(graphAvatars),
    '/api/brain/events': guarded(graphEvents),
    '/api/brain/node/*': guarded(graphNode),
    '/api/brain/service/health': guarded(() => client.health()),
    '/api/brain/service/status': guarded(() => client.status()),
    '/api/brain/service/scopes': guarded(() => client.scopes()),
    '/api/brain/service/snapshot': guarded((ctx) => { const scope = scopeOf(ctx, defaultScope()); return client.snapshot({ scope, users: audienceOf(ctx, scope) }); }),
    '/api/brain/service/events': guarded((ctx) => {
      const scope = scopeOf(ctx, defaultScope());
      return client.events({ after: Number(ctx.url.searchParams.get('after')) || 0, scope, users: audienceOf(ctx, scope), limit: Number(ctx.url.searchParams.get('limit')) || 200 });
    }),
    '/api/brain/service/pending': guarded((ctx) => client.pending({ scope: scopeOf(ctx, defaultScope()) })),
    '/api/brain/service/person/*': guarded((ctx) => {
      const scope = scopeOf(ctx, defaultScope());
      const id = tail(ctx.url, '/api/brain/service/person/');
      if (!id) throw new Error('Person id required.');
      return client.person(id, { scope, users: audienceOf(ctx, scope) });
    }),
    '/api/brain/service/memory/*': guarded((ctx) => {
      const scope = scopeOf(ctx, defaultScope());
      const id = tail(ctx.url, '/api/brain/service/memory/');
      if (!id) throw new Error('Memory id required.');
      return client.memory(id, { scope, users: audienceOf(ctx, scope) });
    }),
    '/api/brain/service/search': guarded((ctx) => {
      const scope = scopeOf(ctx, defaultScope());
      return client.search({ scope, users: audienceOf(ctx, scope), query: String(ctx.url.searchParams.get('q') ?? '').slice(0, 200), limit: Number(ctx.url.searchParams.get('limit')) || 10 });
    }),
    // Mutations: only reachable with the control bridge bearer token.
    '/api/brain/service/process': guarded((ctx) => {
      if (ctx.method !== 'POST') throw new Error('Use POST.');
      const scope = scopeOf(ctx, defaultScope());
      const session = String(ctx.body?.session ?? '').trim();
      if (!SESSION_RE.test(session)) throw new Error('A valid session id is required.');
      return client.process({ scope, session });
    }),
    '/api/brain/service/approve': guarded((ctx) => {
      if (ctx.method !== 'POST') throw new Error('Use POST.');
      const scope = scopeOf(ctx, defaultScope());
      const id = Number(ctx.body?.id);
      if (!Number.isInteger(id) || id <= 0) throw new Error('A positive memory id is required.');
      return client.approve({ scope, id });
    }),
    '/api/brain/service/revoke': guarded(async (ctx) => {
      if (ctx.method !== 'POST') throw new Error('Use POST.');
      const scope = scopeOf(ctx, defaultScope());
      const userId = String(ctx.body?.userId ?? ctx.body?.user_id ?? '').trim();
      if (!SNOWFLAKE.test(userId)) throw new Error('A 17-20 digit Discord user id is required.');
      const result=await client.revoke({ scope, userId });
      onProfilesChanged?.(scope.split(':')[0]);
      return result;
    }),
  };
}
