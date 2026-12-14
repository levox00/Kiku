import { execFile } from 'node:child_process';
import { promisify } from 'node:util';
import { createWriteStream } from 'node:fs';
import { mkdir, mkdtemp, rm, stat, rename, readFile, open } from 'node:fs/promises';
import { basename, isAbsolute, join, resolve } from 'node:path';
import { randomUUID } from 'node:crypto';
import { Readable, Transform } from 'node:stream';
import { pipeline } from 'node:stream/promises';
import { fileURLToPath } from 'node:url';
import { ensure, fail } from './store.js';
import { safeChildEnv } from './safe-child-env.js';
const exec=promisify(execFile);
const MAX=20*1024*1024;
export const REFERENCE_FORMATS='WAV, MP3, FLAC, M4A, Ogg, WMA, WebM and more';
// Probe the bytes, not the filename. Only standalone media demuxers may run,
// never a playlist, concat script, network protocol or raw PCM guess.
const containers = [
  'wav','w64','aiff','au','caf','iff','voc','flac','ogg','mp3','aac','loas','amr',
  'mov','matroska','asf','avi','mpeg','mpegts','flv','rm','oma','xwma','dsf','dss',
  'ape','wv','tta','shn','tak','mpc','mpc8','vqf','ac3','eac3','ac4','dts','dtshd',
  'mlp','truehd','sbc','adx','aax','ast','rka','wavarc','wve','avr','epaf','sox',
  'nistsphere','ircam','pvf','qcp','qoa','hcom','ilbc','lc3','codec2','mmf','nut',
  'bfstm','brstm','binka','fsb','hca','mca','msf','mtaf','vag','xvag','xmd','wsaud',
  'aea','acm','act','alp','apm','argo_asf','argo_cvg','sdx','sol','rso','sds','wsd',
].join(',');
const localMedia = ['-protocol_whitelist','file','-format_whitelist',containers];
const mediaOptions = timeout => ({ timeout, maxBuffer:1024*1024, windowsHide:true, env:safeChildEnv() });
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
export function checkLocalAudioPath(source) {
  ensure(typeof source==='string' && isAbsolute(source) && !/^[\\/]{2}/.test(source) && !source.includes('\0') &&
    !(process.platform==='win32' && source.slice(2).includes(':')), 'Choose a local audio file.');
}

async function probeAudio(path,ffprobe,probeImpl) {
  checkLocalAudioPath(resolve(path));
  const file=await open(path,'r');
  try {
    const b=Buffer.alloc(64);
    const {bytesRead}=await file.read(b,0,b.length,0);
    ensure(bytesRead>=12,'Audio file is too small.');
    ensure(!/^\s*(?:#EXTM3U|ffconcat\b|file\s|https?:\/\/|\[playlist\])/i.test(b.toString()),
      'Unsupported audio file signature. Select a recording instead of a playlist.');
  } finally { await file.close(); }
  try {
    const {stdout}=await probeImpl(ffprobe,['-v','error',...localMedia,
      '-show_entries','format=format_name,duration:stream=codec_type,codec_name,duration,channels,sample_rate:stream_disposition=attached_pic',
      '-of','json',resolve(path)],mediaOptions(15000));
    const data=JSON.parse(stdout);
    if(!data?.format?.format_name)throw new Error('Missing media format');
    return data;
  } catch (error) {
    if (error.code==='ENOENT') fail('FFprobe is unavailable. Check your FFprobe installation.');
    fail('Unreadable audio. Try one of these supported formats — '+REFERENCE_FORMATS+'.');
  }
}

export async function identifyContainer(path,ffprobe='ffprobe') {
  return (await inspectAudio(path,ffprobe,{durationRange:null})).format;
}

export async function inspectAudio(path,ffprobe='ffprobe',{probeImpl=exec, durationRange=[3,180]}={}) {
  const data=await probeAudio(path,ffprobe,probeImpl);
  const format=data.format.format_name.split(',')[0];
  const streams=data.streams??[], stream=streams.find(x=>x.codec_type==='audio');
  ensure(stream && streams.filter(x=>x.codec_type==='audio').length===1 && streams.every(x=>x.codec_type==='audio'||x.disposition?.attached_pic===1),'Use a single audio track, without video.');
  const duration=Number(data.format.duration??stream.duration);
  if (durationRange) {
    const [min,max]=durationRange;
    ensure(Number.isFinite(duration)&&duration>=min&&duration<=max,'Use a recording between '+min+' and '+max+' seconds.');
  }
  ensure(Number(stream.channels)>=1 && Number(stream.channels)<=32 && Number(stream.sample_rate)>0 && Number(stream.sample_rate)<=768000,'Unsupported channel count or sample rate.');
  return {format,duration,codec:stream.codec_name,channels:stream.channels,sampleRate:Number(stream.sample_rate)};
}

export async function normalizeAudio(input,output,ffmpeg='ffmpeg',{maxSeconds=180,sampleRate=24000,format,clipStart}={}) {
  if (clipStart !== undefined) ensure(Number.isFinite(clipStart) && clipStart>=0 && clipStart<=86400,'Invalid clip start.');
  format ??= await identifyContainer(input);
  try {
    await exec(ffmpeg,['-nostdin','-v','error','-xerror',...localMedia,'-f',format,...(clipStart === undefined ? [] : ['-ss',String(clipStart)]),
      '-threads','1','-i',resolve(input),'-map','0:a:0','-vn','-sn','-dn','-map_metadata','-1','-map_chapters','-1',
      '-t',String(clipStart === undefined ? maxSeconds+1 : 10),'-ac','1','-ar',String(sampleRate),'-c:a','pcm_s16le','-threads','1','-n',resolve(output)],mediaOptions(30000));
  } catch (error) {
    if (error.code==='ENOENT') fail('FFmpeg is unavailable. Check your FFmpeg installation.');
    fail('Audio conversion failed. Try a standard WAV recording.');
  }
}

export async function prepareLocalReference(source,output,{ffmpeg,ffprobe,probeImpl,clipStart},sampleRate=24000) {
  checkLocalAudioPath(source);
  const info=await stat(source).catch(()=>null);
  ensure(info?.isFile() && info.size>0 && info.size<=MAX,'Choose a non-empty local recording up to 20 MB.');
  // Compressed audio may include encoder padding or omit duration entirely.
  // Decode at most one second past the limit, then measure the actual WAV.
  const input=await inspectAudio(source,ffprobe,{probeImpl,durationRange:null});
  await normalizeAudio(source,output,ffmpeg,{maxSeconds:30,sampleRate,format:input.format,clipStart});
  const result=await inspectAudio(output,ffprobe,{probeImpl,durationRange:[1,30]});
  ensure(result.channels===1 && result.codec==='pcm_s16le' && result.sampleRate===sampleRate,'Unexpected converted audio format.');
  return result;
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
  async import(a,consent){ensure(consent===true,'Confirm permission from the voice owner and that only one speaker is recorded.');await mkdir(join(this.root,'references'),{recursive:true,mode:0o700});const tmp=await mkdtemp(join(this.root,'upload-'));try{
    const source=join(tmp,'input'), normalized=join(tmp,'normalized.wav'), prepared=join(tmp,'prepared.wav');
    await downloadAttachment(a,source,MAX,this.fetchImpl);const original=await inspectAudio(source,this.ffprobe,{durationRange:null});await normalizeAudio(source,normalized,this.ffmpeg,{format:original.format});
    const {stdout:pcm}=await exec(this.ffmpeg,['-nostdin','-v','error','-protocol_whitelist','file,pipe','-i',normalized,'-f','s16le','-acodec','pcm_s16le','pipe:1'],{...mediaOptions(30000),encoding:'buffer',maxBuffer:10*1024*1024});
    original.duration=pcm.length/(24000*2);
    ensure(original.duration>=3 && original.duration<=180,'Use a recording between 3 and 180 seconds.');
    const quality=pcmQuality(pcm);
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
