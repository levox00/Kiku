import { execFile } from 'node:child_process';
import { promisify } from 'node:util';
import { mkdtemp, writeFile, readFile, rm } from 'node:fs/promises';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import { ensure, fail } from './store.js';
const exec=promisify(execFile);
// An Ogg page parser used to preserve packet boundaries. Ogg Opus granules use 48 kHz.
export function oggPages(bytes){const out=[];let i=0;while(i<bytes.length){ensure(i+27<=bytes.length&&bytes.toString('ascii',i,i+4)==='OggS'&&bytes[i+4]===0,'Invalid Ogg stream.');const n=bytes[i+26];ensure(i+27+n<=bytes.length,'Incomplete Ogg lacing table.');let size=27+n;for(let j=0;j<n;j++)size+=bytes[i+27+j];ensure(i+size<=bytes.length,'Incomplete Ogg page.');const g=bytes.readBigInt64LE(i+6);out.push({bytes:bytes.subarray(i,i+size),granule:g});i+=size;}return out;}
export function captureOgg(url,input,{seconds=12,WebSocketImpl=WebSocket,timeoutMs=90000}={}){
  const pages=oggPages(input);ensure(pages.length>2,'Preview input lacks Opus pages.');
  const u=new URL(url);ensure(['localhost','127.0.0.1','[::1]'].includes(u.hostname)&&['ws:','wss:'].includes(u.protocol)&&u.pathname==='/api/chat','Invalid Haru transport.');
  return new Promise((resolve,reject)=>{
    const ws=new WebSocketImpl(u.toString());ws.binaryType='arraybuffer';let done=false,started=false,pos=0,total=0,timer,settleTimer;const chunks=[];
    function finish(err){if(done)return;done=true;clearTimeout(deadline);clearTimeout(timer);clearTimeout(settleTimer);try{ws.close();}catch{}if(err)reject(err);else resolve(Buffer.concat(chunks,total));}
    const deadline=setTimeout(()=>finish(new Error('Haru preview timed out; the runtime may be busy.')),timeoutMs);
    function feed(){if(done)return;try{if(pos>=pages.length){settleTimer=setTimeout(()=>{if(total>0)finish();else finish(new Error('Haru generated no audio.'));},12000);return;}const p=pages[pos++];ws.send(Buffer.concat([Buffer.from([1]),p.bytes]));const prev=pos>1?pages[pos-2].granule:0n;const delta=p.granule>prev?Number(p.granule-prev)/48:0;timer=setTimeout(feed,Math.min(200,Math.max(0,delta)));}catch(e){finish(e);}}
    ws.addEventListener('message',ev=>{try{const b=Buffer.from(ev.data);if(!b.length)return;if(b[0]===0&&!started){started=true;feed();return;}if(b[0]===2&&b.subarray(1).toString('utf8').startsWith('[error]'))return finish(new Error('Haru reported a session error.'));if(b[0]!==1||b.length<=1)return;total+=b.length-1;ensure(total<=4*1024*1024,'Haru preview exceeded the audio limit.');chunks.push(b.subarray(1));try{const joined=Buffer.concat(chunks,total),ps=oggPages(joined);const g=ps.at(-1)?.granule??0n;if(pos>=pages.length-1&&g>=BigInt(Math.floor((seconds-.7)*48000)))finish();}catch{/* some server messages may split an Ogg page */}}catch(e){finish(e);}});
    ws.addEventListener('error',()=>finish(new Error('Cannot connect to Haru preview transport.')));
    ws.addEventListener('close',()=>total>0&&pos>=pages.length-1?finish():finish(new Error('Haru closed the preview before it completed.')));
  });
}
// Use inside the existing runtime's exclusive model/session lease, never while a live conversation is active.
// Haru is not TTS: feed silence and request a greeting with the character card; exact words are not guaranteed.
export async function captureHaruPreview({haru,character,personality,voice,reference,seconds=12,ffmpeg='ffmpeg',WebSocketImpl}){
  ensure(Number.isInteger(seconds)&&seconds>=4&&seconds<=20,'Preview duration must be 4–20 seconds.');
  ensure((await haru.ready()).ready===true,'Haru is not ready.');const dir=await mkdtemp(join(tmpdir(),'haru-preview-'));try{
    const silence=join(dir,'silence.ogg'), output=join(dir,'output.ogg'), wav=join(dir,'preview.wav');
    await exec(ffmpeg,['-nostdin','-v','error','-f','lavfi','-i','anullsrc=r=24000:cl=mono','-t',String(seconds),'-c:a','libopus','-b:a','24k','-page_duration','133333','-n',silence],{timeout:15000,maxBuffer:65536});
    const session=await haru.session({card:character,voice,bytes:reference,personality,preview:true});
    const ogg=await captureOgg(session.webSocket,await readFile(silence),{seconds,WebSocketImpl});
    await writeFile(output,ogg,{mode:0o600});
    try{await exec(ffmpeg,['-nostdin','-v','error','-protocol_whitelist','file,pipe','-f','ogg','-i',output,'-t',String(seconds+1),'-ac','1','-ar','24000','-c:a','pcm_s16le','-n',wav],{timeout:15000,maxBuffer:65536});}catch{fail('Haru returned unreadable audio.');}
    const {stdout:pcm}=await exec(ffmpeg,['-nostdin','-v','error','-i',wav,'-f','s16le','pipe:1'],{encoding:'buffer',timeout:15000,maxBuffer:2*1024*1024});let sum=0;for(let i=0;i<pcm.length-1;i+=2){const n=pcm.readInt16LE(i)/32768;sum+=n*n;}ensure(pcm.length>=24000*2&&Math.sqrt(sum/(pcm.length/2))>.003,'Haru did not speak audibly. Try a more proactive character or repeat the preview.');
    return {wav:await readFile(wav),played:false};
  }finally{await rm(dir,{recursive:true,force:true});}}
