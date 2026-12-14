// Play only an existing provider sample. Never send text, voice references,
// API credentials or caller-supplied URLs to the audio host.
import {spawn} from 'node:child_process';
import {safeChildEnv} from '../safe-child-env.js';

export function sampleUrl(provider, item) {
  const fish=provider==='api-fish';
  if(!fish && provider!=='api-elevenlabs')return;
  if(fish && (item?.dmca_taken_down || item?.state && !['trained','ready'].includes(item.state)))return;
  const urls=fish ? (Array.isArray(item?.samples)?item.samples.map(v=>v?.audio):[]) : [item?.preview_url];
  for(const raw of urls){
    if(typeof raw!=='string'||raw.length>4096)continue;
    try{
      const url=new URL(raw);
      if(url.protocol!=='https:' || url.username || url.password || url.port)continue;
      if(fish ? ['platform.r2.fish.audio','cdn.fish.audio','assets.fish.audio'].includes(url.hostname)
        : (url.hostname==='storage.googleapis.com' && url.pathname.startsWith('/eleven-public-prod/')) ||
          (['api.us.elevenlabs.io','api.eu.elevenlabs.io','api.elevenlabs.io'].includes(url.hostname) && url.pathname===`/v1/voices/${item.voice_id}/previews/audio`) ||
          ['cdn.elevenlabs.io','eleven-public-prod.storage.googleapis.com'].includes(url.hostname))return url.href;
    }catch{}
  }
}

export async function previewPcm(fetchImpl,url,ffmpeg) {
  const response=await fetchImpl(url,{headers:{},redirect:'error',signal:AbortSignal.timeout(6000)});
  const max=6*1024*1024;
  if(!response.ok || !response.body || Number(response.headers.get('content-length'))>max){
    await response.body?.cancel();
    throw new Error('Sample unavailable.');
  }
  const chunks=[];
  let size=0;
  for await (const chunk of response.body){
    size+=chunk.length;
    if(size>max)throw new Error('Sample too large.');
    chunks.push(chunk);
  }
  const audio=Buffer.concat(chunks);
  const format=audio.toString('ascii',0,4)==='RIFF'?'wav':
    audio.toString('ascii',0,4)==='OggS'?'ogg':'mp3';
  return new Promise((resolve,reject)=>{
    const child=spawn(ffmpeg,['-hide_banner','-loglevel','error','-nostdin','-protocol_whitelist','pipe',
      '-f',format,'-i','pipe:0','-vn','-t','8','-ac','1','-ar','24000','-f','s16le','pipe:1'],
      {env:safeChildEnv(),windowsHide:true,stdio:['pipe','pipe','ignore'],timeout:4000});
    const frames=[];
    const fail=()=>reject(new Error('Cannot decode preview.'));
    child.on('error',fail);
    child.stdin.on('error',()=>{});
    child.stdout.on('data',buf=>frames.push(buf));
    child.on('close',code=>{
      const pcm=Buffer.concat(frames);
      if(code!==0||pcm.length<2||pcm.length>384000||pcm.length%2)return fail();
      resolve(pcm.toString('base64'));
    });
    child.stdin.end(audio);
  });
}
