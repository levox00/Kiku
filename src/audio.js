import { execFile } from 'node:child_process';
import { promisify } from 'node:util';
import { createWriteStream } from 'node:fs';
import { mkdir, mkdtemp, rm, stat, rename, readFile, open } from 'node:fs/promises';
import { basename, extname, join, resolve } from 'node:path';
import { randomUUID } from 'node:crypto';
import { Readable, Transform } from 'node:stream';
import { pipeline } from 'node:stream/promises';
import { fileURLToPath } from 'node:url';
import { ensure, fail } from './store.js';
const exec=promisify(execFile);
const MAX=20*1024*1024;
const extensions=new Set(['.wav','.mp3','.flac','.m4a']);
const script=fileURLToPath(new URL('../bridge/prepare.py',import.meta.url));
export async function downloadAttachment(a,dest,max=MAX,fetchImpl=fetch){
  ensure(a && Number.isSafeInteger(a.size) && a.size>0 && a.size<=max,'Attachment too large or empty.');
  let u;try{u=new URL(a.url);}catch{fail('Invalid attachment URL.');}
  ensure(u.protocol==='https:' && ['cdn.discordapp.com','media.discordapp.net'].includes(u.hostname) && !u.username && !u.password && !u.port && /^\/(?:attachments|ephemeral-attachments)\/\d+\/\d+\/[^/]+$/.test(u.pathname),'Only Discord attachment URLs are allowed.');
  const signal=AbortSignal.timeout(30000);
  const r=await fetchImpl(u,{redirect:'error',signal});ensure(r.ok&&r.body,'Download failed. Upload the attachment again.');
  let n=0;await pipeline(Readable.fromWeb(r.body),new Transform({transform(chunk,_,cb){n+=chunk.length;cb(n>max?new Error('Attachment limit exceeded'):null,chunk);}}),createWriteStream(dest,{flags:'wx',mode:0o600}),{signal});
  ensure(n===a.size,'Attachment size mismatch.');return dest;
}
export async function identifyContainer(path){const file=await open(path,'r');try{const b=Buffer.alloc(32);const {bytesRead}=await file.read(b,0,32,0);ensure(bytesRead>=12,'Audio file is too small.');const four=b.toString('ascii',0,4);if(['RIFF','RF64'].includes(four)&&b.toString('ascii',8,12)==='WAVE')return 'wav';if(four==='fLaC')return 'flac';if(b.toString('ascii',0,3)==='ID3'||(b[0]===0xff&&(b[1]&0xe0)===0xe0))return 'mp3';if(b.toString('ascii',4,8)==='ftyp')return 'mov';fail('Unsupported audio file signature. Export the recording as WAV, MP3, FLAC or M4A.');}finally{await file.close();}}
export async function inspectAudio(path,ffprobe='ffprobe'){
  const format=await identifyContainer(path);let data;try{const {stdout}=await exec(ffprobe,['-v','error','-protocol_whitelist','file,pipe','-f',format,'-show_format','-show_streams','-of','json',path],{timeout:15000,maxBuffer:1024*1024});data=JSON.parse(stdout);}catch{fail('Unreadable audio. Export as WAV, MP3, FLAC or M4A.');}
  const streams=data.streams??[];const stream=streams.find(x=>x.codec_type==='audio');
  ensure(stream && streams.filter(x=>x.codec_type==='audio').length===1 && streams.every(x=>x.codec_type==='audio'||x.disposition?.attached_pic===1),'Use a single audio track, without video.');
  ensure(String(data.format?.format_name??'').split(',').some(x=>['wav','mp3','flac','m4a','mov','mp4'].includes(x)),'Unsupported audio container.');
  const duration=Number(data.format.duration??stream.duration);ensure(Number.isFinite(duration)&&duration>=3&&duration<=180,'Use a recording between 3 and 180 seconds.');
  ensure(Number(stream.channels)<=8 && Number(stream.sample_rate)>=8000 && Number(stream.sample_rate)<=192000,'Unsupported channel count or sample rate.');return {duration,codec:stream.codec_name,channels:stream.channels,sampleRate:Number(stream.sample_rate)};
}
export async function normalizeAudio(input,output,ffmpeg='ffmpeg'){
  const format=await identifyContainer(input);try{await exec(ffmpeg,['-nostdin','-v','error','-xerror','-protocol_whitelist','file,pipe','-f',format,'-i',input,'-map','0:a:0','-vn','-sn','-dn','-t','181','-ac','1','-ar','24000','-c:a','pcm_s16le','-threads','1','-n',output],{timeout:60000,maxBuffer:1024*1024});}catch{fail('Audio conversion failed. Try a standard WAV recording.');}
}
// PCM quality checks: noise estimate requires quiet windows; it is not speaker diarization.
export function pcmQuality(pcm){
  ensure(pcm.length%2===0 && pcm.length>=24000*2*3,'Recording too short.');
  const n=pcm.length/2;let peak=0,clipped=0,ss=0;const windows=[];let ws=0;
  for(let i=0;i<n;i++){const a=pcm.readInt16LE(i*2)/32768;peak=Math.max(peak,Math.abs(a));if(Math.abs(a)>=0.995)clipped++;ss+=a*a;ws+=a*a;if((i+1)%480===0){windows.push(10*Math.log10(ws/480+1e-12));ws=0;}}
  windows.sort((a,b)=>a-b);const q=p=>windows[Math.floor(p*(windows.length-1))];const rms=10*Math.log10(ss/n+1e-12);const quiet=q(.1),loud=q(.9),contrast=loud-quiet;
  ensure(rms>-43 && peak>.01,'Recording is too quiet or silent. Speak closer to the microphone.');
  ensure(clipped/n<.01,'Recording clips excessively. Lower microphone gain.');
  ensure(quiet<-30 || contrast>=10,'Excessive continuous sound or noise suspected. Record in a quiet room.');
  const warnings=[];if(quiet>-40&&contrast<18)warnings.push('Possible background noise; repeat in a quiet room if the preview sounds wrong.');
  return {rmsDb:Math.round(rms),peak,clippedFraction:clipped/n,quietWindowDb:Math.round(quiet),contrastDb:Math.round(contrast),warnings,speakerCheck:'not measured'};
}
export class AudioFiles {
  constructor(root,{python='python3',ffmpeg='ffmpeg',ffprobe='ffprobe',speakerCheck,fetchImpl=fetch,prepareReference}={}){this.root=resolve(root);this.python=python;this.ffmpeg=ffmpeg;this.ffprobe=ffprobe;this.speakerCheck=speakerCheck;this.fetchImpl=fetchImpl;this.prepareReference=prepareReference;}
  path(id){ensure(typeof id==='string'&&/^[a-f0-9-]{36}\.wav$/.test(id)&&basename(id)===id,'Invalid audio reference.');return join(this.root,'references',id);}
  async import(a,consent){ensure(consent===true,'Confirm permission from the voice owner and that only one speaker is recorded.');ensure(extensions.has(extname(a?.name??'').toLowerCase()),'Upload WAV, MP3, FLAC or M4A.');await mkdir(join(this.root,'references'),{recursive:true,mode:0o700});const tmp=await mkdtemp(join(this.root,'upload-'));try{
    const source=join(tmp,'input'+extname(a.name).toLowerCase()), normalized=join(tmp,'normalized.wav'), prepared=join(tmp,'prepared.wav');
    await downloadAttachment(a,source,MAX,this.fetchImpl);const original=await inspectAudio(source,this.ffprobe);await normalizeAudio(source,normalized,this.ffmpeg);
    const {stdout:pcm}=await exec(this.ffmpeg,['-nostdin','-v','error','-protocol_whitelist','file,pipe','-i',normalized,'-f','s16le','-acodec','pcm_s16le','pipe:1'],{encoding:'buffer',timeout:30000,maxBuffer:10*1024*1024});const quality=pcmQuality(pcm);
    if(this.speakerCheck){const result=await this.speakerCheck(normalized);ensure(result?.multiple!==true,'Multiple speakers detected. Upload a recording with only one speaker.');quality.speakerCheck=result?.multiple===false?'no multiple speakers detected (estimate)':'inconclusive';}
    else quality.warnings.push('Automatic speaker count unavailable; single-speaker permission was self-confirmed.');
    let result;try{result=this.prepareReference?await this.prepareReference(normalized,prepared):JSON.parse((await exec(this.python,[script,normalized,prepared],{timeout:60000,maxBuffer:64*1024})).stdout);}catch{fail('Haru reference preprocessing unavailable or failed. Check the installed Haru Python environment.');}
    ensure(Number.isFinite(result?.seconds)&&result.seconds>=3 && result.seconds<=180,'After removing silence, less than 3 seconds remain. Record a longer clip.');
    const info=await inspectAudio(prepared,this.ffprobe);ensure(info.sampleRate===24000&&info.channels===1&&Math.abs(info.duration-result.seconds)<0.1,'Unexpected Haru audio format.');
    const id=randomUUID()+'.wav';await rename(prepared,this.path(id));return {reference:id,quality:{...quality,original,seconds:result.seconds},consent:{confirmed:true,at:Date.now()}};
  }finally{await rm(tmp,{recursive:true,force:true});}}
  async delete(id){await rm(this.path(id),{force:true});}
  async bytes(id){const p=this.path(id);ensure((await stat(p)).size<=MAX,'Reference too large.');return readFile(p);}
}
