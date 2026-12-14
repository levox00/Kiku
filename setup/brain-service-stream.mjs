// Scoped SSE backed exclusively by the Rust brain service's event cursor.
import { STREAM } from './control-bridge.mjs';
import { brainScope, brainAudience, serviceEvent, isDesktopOverview } from './brain-bridge.mjs';

export function createServiceBrainEventStream({client,defaultScope=()=>'',pollMs=1000,log=()=>{}}) {
  const subscribers=new Set();let closed=false;
  function drop(sub) {
    if(sub.closed)return;sub.closed=true;clearInterval(sub.timer);subscribers.delete(sub);
    try{sub.res.end();}catch{}
  }
  async function pump(sub) {
    if(closed||sub.closed||sub.running||sub.blocked)return;
    // Let Studio rebuild the graph when the microphone owner changes.
    if(sub.overview && sub.scope!==defaultScope())return drop(sub);
    sub.running=true;
    try {
      const result=await client.events({scope:sub.scope,users:sub.users,after:sub.cursor,limit:200});
      if(closed||sub.closed)return;
      if(sub.overview && sub.scope!==defaultScope())return drop(sub);
      if(!Array.isArray(result.events))throw new Error('Invalid event response');
      for(const row of result.events) {
        const seq=Number(row?.seq);
        if(!Number.isSafeInteger(seq)||seq<=sub.cursor)continue;
        const event=serviceEvent(row,sub.scope);
        sub.cursor=seq;
        if(!sub.res.write(`id: ${seq}\nevent: brain\ndata: ${JSON.stringify(event)}\n\n`)) {
          sub.blocked=true;sub.res.once('drain',()=>{sub.blocked=false;void pump(sub);});break;
        }
      }
    } catch { log('[Brain] Service event stream unavailable.');drop(sub); }
    finally {sub.running=false;}
  }
  function handle({url,req,res}) {
    const scope=brainScope(url.searchParams.get('scope')||defaultScope());
    const repeated=url.searchParams.getAll('user');
    const users=brainAudience(repeated.length?repeated:url.searchParams.get('users'),scope);
    const raw=url.searchParams.get('since')??req.headers['last-event-id']??'0';
    const cursor=Math.max(0,Math.floor(Number(raw)||0));
    if(closed)throw new Error('Brain event stream is closed.');
    const overview=isDesktopOverview(url);
    // Let the desktop see EOF as soon as the roster changes, without
    // waiting for an idle keep-alive socket to time out.
    res.writeHead(200,{'Content-Type':'text/event-stream; charset=utf-8','Cache-Control':'no-store',Connection:overview?'close':'keep-alive'});
    res.write(': connected\n\n');
    const sub={res,scope,users,cursor,overview,running:false,blocked:false,closed:false,timer:null};
    subscribers.add(sub);
    res.once('close',()=>drop(sub));res.once('error',()=>drop(sub));
    sub.timer=setInterval(()=>{if(!sub.blocked)void pump(sub);},pollMs);sub.timer.unref?.();
    void pump(sub);
    return STREAM;
  }
  function close(){closed=true;for(const sub of [...subscribers])drop(sub);}
  // The desktop rebuilds its snapshot on reconnect. An independent Studio
  // profile change must never consume a sequence number from Rust.
  function refreshProfiles(guildId){
    for(const sub of subscribers){
      if(sub.overview&&sub.scope===defaultScope()&&sub.scope.split(':')[0]===guildId)drop(sub);
    }
  }
  return {handle,refreshProfiles,close,get subscribers(){return subscribers.size;}};
}
