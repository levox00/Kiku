// A verified Lab worker can supply either local chat endpoint through its
// existing pipe. Never route on a model name or release an external server.
import { createServer } from 'node:http';

const roles = ['dialog','brain'];
export class LabBackbone {
  constructor(voices, text, {externalDialog=false, externalBrain=false, ports={dialog:8081,brain:8082}}={}) {
    this.voices=voices;
    this.text=text;
    this.externalDialog=externalDialog;
    this.externalBrain=externalBrain;
    this.ports=ports;
    this.routes=new Map();
    this.pending=Promise.resolve();
  }
  supported() {
    const wanted=this.voices.labRoles().filter(role=>!this.external(role));
    // Once the user explicitly separates Brain from a dual-role voice,
    // a later warm-up must not silently reclaim the dedicated endpoint.
    return this.dedicatedBrain?.() || (this.separateBrain?.() && wanted.includes('dialog')) ? wanted.filter(role=>role!=='brain') : wanted;
  }
  external(role) {
    return role==='dialog' ? this.externalDialog : this.externalBrain;
  }
  // Selection is not evidence that a worker can chat. Both the probe and
  // a live route must succeed before the UI can report a shared role.
  status() {
    const wanted=this.supported();
    return Object.fromEntries(roles.map(role=>{
      const state=this.external(role) ? 'external' :
        this.active(role) ? 'shared' :
        !wanted.includes(role) ? 'dedicated' :
        this.text.running.has(role) || this.voices.workerDevice ? 'fallback' : 'pending';
      return [role,state];
    }));
  }
  active(role) {
    const route=this.routes.get(role);
    return !!route && !this.closed && route.worker===this.voices.worker && route.pick===this.voices.state.lab && route.server.listening;
  }
  async release(role) {
    const route=this.routes.get(role);
    if (!route) return;
    this.routes.delete(role);
    await new Promise(resolve=>{
      route.server.close(resolve);
      route.server.closeAllConnections();
    });
  }
  async close() {
    this.closed=true;
    await Promise.all(roles.map(role=>this.release(role)));
  }
  async restore(role) {
    if (this.closed || this.active(role)) return;
    const id=this.text.selected[role];
    if (id && !this.text.running.has(role)) await this.text.load(id);
  }
  async route(role, worker, pick) {
    const server=createServer({requestTimeout:10000,headersTimeout:5000}, async(req,res)=>{
      const reply=(status,data)=> {
        if (!res.destroyed) res.writeHead(status,{'content-type':'application/json','connection':'close'}).end(JSON.stringify(data));
      };
      if (req.headers.origin || req.headers.host!=='127.0.0.1:'+server.address()?.port ||
          worker!==this.voices.worker || !this.active(role)) return reply(403,{});
      if (req.url==='/health' && req.method==='GET') return reply(200,{status:'ok'});
      if (req.url!=='/v1/chat/completions' || req.method!=='POST' ||
          !/^application\/json\b/i.test(req.headers['content-type']??'')) return reply(400,{});
      try {
        const parts=[];
        let size=0;
        for await(const part of req) {
          if ((size+=part.length)>262144) return reply(413,{});
          parts.push(part);
        }
        const body=JSON.parse(Buffer.concat(parts).toString('utf8'));
        if (!Array.isArray(body.messages) || !body.messages.length || body.messages.length>128 ||
            !body.messages.every(m=>['system','assistant','user','tool'].includes(m?.role) && typeof m.content==='string'))
          return reply(400,{});
        if (role==='brain' && this.voices.workerBusy) return reply(503,{});
        const controller=new AbortController();
        res.once('close',()=>controller.abort());
        const content=await this.voices.labChat(worker,role,body,controller.signal);
        if (role==='brain' || body.response_format?.type==='json_object') JSON.parse(content);
        if (worker!==this.voices.worker || !this.active(role)) return reply(503,{});
        reply(200,{choices:[{index:0,finish_reason:'stop',message:{role:'assistant',content}}]});
      } catch { reply(503,{error:'Shared voice worker unavailable.'}); }
    });
    try {
      await new Promise((resolve,reject)=>{
        server.once('error',reject);
        server.listen(this.ports[role],'127.0.0.1',resolve);
      });
      if (this.closed || worker!==this.voices.worker || pick!==this.voices.state.lab) throw new Error('Voice changed.');
      this.routes.set(role,{worker,server,pick});
      worker.once('exit',()=>{
        if (this.routes.get(role)?.worker===worker) void this.release(role);
      });
    } catch (error) {
      server.close();
      throw error;
    }
  }
  sync(signal, restore=false) {
    const job=this.pending.catch(()=>{}).then(()=>this.reconcile(signal,restore));
    this.pending=job;
    return job;
  }
  async reconcile(signal, restore) {
    const wanted=this.supported();
    const displaced=new Set();
    for (const role of roles) {
      if (this.routes.has(role) && (!this.active(role) || !wanted.includes(role))) {
        await this.release(role);
        displaced.add(role);
      }
    }
    const pick=this.voices.state.lab;
    try {
      if (!wanted.length || signal?.aborted || this.closed) return;
      for (const role of wanted) {
        if (this.text.running.has(role)) {
          await this.text.unload(role);
          displaced.add(role);
        }
      }
      if (!await this.voices.warmLab(signal)) return;
      const worker=this.voices.worker;
      for (const role of wanted) {
        if (this.active(role) || !this.voices.labVerified?.includes(role) ||
            signal?.aborted || this.closed || this.voices.state.lab!==pick) continue;
        try {
          const content=await this.voices.labChat(worker,role,{
            messages:[{role:'user',content:'Reply with the exact JSON object {"ok":true}.'}],
            max_tokens:16,temperature:0,response_format:{type:'json_object'},
          },signal);
          if (JSON.parse(content)?.ok===true && !signal?.aborted) await this.route(role,worker,pick);
        } catch { /* Leave incompatible roles on their dedicated local model. */ }
      }
    } finally {
      if (!signal?.aborted && !this.closed) {
        for (const role of roles) {
          if ((restore || displaced.has(role)) && !this.external(role)) await this.restore(role);
        }
      }
    }
  }
}
