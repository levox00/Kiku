import {execFile} from 'node:child_process';
import {promisify} from 'node:util';
import {existsSync,readFileSync,statSync,mkdirSync,writeFileSync,openSync,readSync,closeSync} from 'node:fs';
import {mkdtemp,rm} from 'node:fs/promises';
import {checkLocalAudioPath,inspectAudio,normalizeAudio} from '../audio.js';
import {basename,join,resolve} from 'node:path';
import {ASR_MODELS} from './asr-catalog.js';
import {safeChildEnv} from '../safe-child-env.js';
import {findAsrGguf} from './cascade.js';
import {PARAKEET_BACKEND,parakeetRuntime,parakeetArgs} from '../parakeet.js';
import {NEMOTRON_BACKEND,NEMOTRON_ID,nemotronRuntime,nemotronArgs} from '../nemotron.js';
const execFileAsync=promisify(execFile);
// Read only the RIFF headers, not the audio payload. This works for files with
// metadata/JUNK chunks and padding, and avoids a fixed duration in RTF results.
function pcmInfo(path){
  let fd;
  try{
    const stat=statSync(path);if(!stat.isFile()||stat.size<12)throw new Error('not a complete WAV file');
    fd=openSync(path,'r');
    const read=(offset,length)=>{const b=Buffer.alloc(length);if(readSync(fd,b,0,length,offset)!==length)throw new Error('truncated WAV');return b;};
    const header=read(0,12);
    if(header.toString('ascii',0,4)!=='RIFF'||header.toString('ascii',8,12)!=='WAVE')return null;
    const end=header.readUInt32LE(4)+8;
    if(end<12||end>stat.size)throw new Error('invalid RIFF size or truncated WAV');
    let at=12,format=null,dataSize=0,hasData=false,chunks=0;
    while(at+8<=end){
      // A file full of tiny metadata chunks must not stall the host loop.
      if(++chunks>1024)throw new Error('too many WAV metadata chunks');
      const chunk=read(at,8),id=chunk.toString('ascii',0,4),size=chunk.readUInt32LE(4),start=at+8,next=start+size+(size%2);
      if(next>end)throw new Error('truncated WAV chunk');
      if(id==='fmt '){
        if(format||size<16)throw new Error('invalid WAV format chunk');
        const f=read(start,Math.min(size,40));
        let encoding=f.readUInt16LE(0);
        if(encoding===0xfffe){
          const tail='000000001000800000aa00389b71';
          if(size<40||f.readUInt16LE(16)<22||f.subarray(26,40).toString('hex')!==tail)throw new Error('unsupported WAV extensible format');
          encoding=f.readUInt16LE(24);
        }
        const channels=f.readUInt16LE(2),sampleRate=f.readUInt32LE(4),byteRate=f.readUInt32LE(8),align=f.readUInt16LE(12),bits=f.readUInt16LE(14);
        if(![1,3].includes(encoding))return null;
        if(!channels||channels>32||!sampleRate||!bits||bits%8||!align||align!==channels*(bits/8)||byteRate!==sampleRate*align||(encoding===3&&![32,64].includes(bits))||(encoding===1&&![8,16,24,32].includes(bits)))throw new Error('unsupported or inconsistent PCM WAV format');
        format={byteRate,align,ready:encoding===1&&bits===16&&channels===1&&sampleRate===16000};
      }else if(id==='data'){
        if(hasData)throw new Error('multiple WAV data chunks are unsupported');
        hasData=true;dataSize=size;
      }
      at=next;
    }
    if(at!==end||!format||!dataSize||dataSize%format.align)throw new Error('missing or incomplete WAV audio data');
    return {audioSec:dataSize/format.byteRate,ready:format.ready};
  }catch(e){throw new Error(`Invalid benchmark WAV: ${e.message}`);}
  finally{if(fd!==undefined)closeSync(fd);}
}

export class AsrModels {
  constructor({root,manager,hub,exe,exec=execFileAsync,env=process.env}){
    Object.assign(this,{root,manager,hub,exe,exec,env});this.statePath=join(manager.dataDir,'asr-model.json');
    // A missing model or runtime can leave the hub on its default even
    // though a different selection is still saved on disk.
    this.savedId=null;
    let id='';
    try { id=JSON.parse(readFileSync(this.statePath,'utf8')).id; this.savedId=id; }
    catch {
      const native=ASR_MODELS.find(x=>x.id===NEMOTRON_ID);
      id=nemotronRuntime(root,env)&&this.path(native)?NEMOTRON_ID:'asr-nemotron35';
    }
    const m=ASR_MODELS.find(x=>x.id===id);
    if(!this.env.HARU_ASR_MODEL&&m&&this.path(m)){
      const runtime=m.backend===NEMOTRON_BACKEND?nemotronRuntime(root,env):
        m.backend===PARAKEET_BACKEND?parakeetRuntime(root,env):null;
      if(![NEMOTRON_BACKEND,PARAKEET_BACKEND].includes(m.backend)||runtime)this.select(m,this.path(m),runtime);
    }
  }
  select(m,path,runtime){
    this.hub.model=path;
    this.hub.backend=m.backend;
    this.hub.nemotron=m.backend===NEMOTRON_BACKEND?runtime:null;
    this.hub.parakeet=m.backend===PARAKEET_BACKEND?runtime:null;
  }
  path(m){
    if(m.backend===NEMOTRON_BACKEND||m.backend===PARAKEET_BACKEND){
      const dir=this.manager.dirFor(m);
      try{
        return m.files.every(f=>{
          const entry=statSync(join(dir,f.name));
          return entry.isFile()&&entry.size===f.size;
        })?dir:null;
      }catch{return null;}
    }
    const local=join(this.manager.dirFor(m),m.files[0].name);try{if(statSync(local).size===m.files[0].size)return local;}catch{}
    if (!this.env.LOCALAPPDATA || !['asr-parakeet-v3','asr-parakeet-v3-f16'].includes(m.id)) return null;
    const base=join(this.env.LOCALAPPDATA,'speech.cpp','models');
    const file=m.files[0];
    return findAsrGguf(base,{match:path=>{
      if (basename(path).toLowerCase()!==file.name.toLowerCase()) return false;
      try { return statSync(path).size===file.size; } catch { return false; }
    }});
  }
  list(bench={}){
    const parakeet=parakeetRuntime(this.root,this.env);
    return ASR_MODELS.map(m=>{
      const path=this.path(m);
      const torch=m.backend===PARAKEET_BACKEND;
      const runtimeReady=torch?!!parakeet:m.backend===NEMOTRON_BACKEND?!!nemotronRuntime(this.root,this.env):
        m.backend==='transcribe.cpp'?!!this.hub.reduxExe&&existsSync(this.hub.reduxExe):undefined;
      const active=!!((path&&this.hub.model===path)||(m.speechName&&this.hub.model===m.speechName));
      const loaded=active&&[...this.hub.speakers.values()].some(s=>s.child&&!s.dead&&!s.cohere&&
        (!torch||s.parakeet?.ready)&&(m.backend!==NEMOTRON_BACKEND||s.nemotron?.ready));
      const device=torch && (loaded?this.hub.parakeetPool?.device:parakeet?.device);
      const deviceLabel=device==='cpu'?'CPU':device==='cuda'?'CUDA':'Auto · CUDA budget';
      return {...m,files:undefined,path:path??'',installed:!!path,
        ...(torch?{deviceLabel,vramEstimateMb:device==='cpu'?0:m.vramEstimateMb}:{}),
        ...(runtimeReady===undefined?{}:{runtimeReady}),active,loaded,benchmark:bench[m.id]??null};
    });
  }
  runtime(m){
    if(m.backend===PARAKEET_BACKEND){
      const value=parakeetRuntime(this.root,this.env);
      if(!value)throw new Error('Run setup/install-parakeet.ps1. KIKU_PARAKEET_DEVICE must be auto, cuda or cpu.');
      return value;
    }
    if(m.backend!==NEMOTRON_BACKEND)return null;
    const value=nemotronRuntime(this.root,this.env);
    if(!value)throw new Error('Install the Nemotron runtime with setup/install-nemotron.ps1. KIKU_NEMOTRON_DEVICE must be auto, cuda or cpu.');
    return value;
  }
  validate(id){
    const m=ASR_MODELS.find(x=>x.id===id),path=m&&this.path(m);
    if(!path)throw new Error('Download this ASR model first.');
    const runtime=this.runtime(m);
    if(m.backend==='transcribe.cpp'&&(!this.hub.reduxExe||!existsSync(this.hub.reduxExe)))throw new Error('Install the Redux runtime: run setup/install-redux.ps1.');
    return {m,path,runtime};
  }
  async load(id){
    const {m,path,runtime}=this.validate(id);
    if(this.hub.speakers.size||this.hub.retiring.size)throw new Error('Speech recognition is still stopping.');
    mkdirSync(this.manager.dataDir,{recursive:true});
    writeFileSync(this.statePath,JSON.stringify({id}));
    this.savedId=id;
    this.select(m,path,runtime);
    return {selected:true,id};
  }
  benchmarkWav(){
    const config=join(this.manager.dataDir,'asr-benchmark.json');
    if(existsSync(config)){
      let value;try{value=JSON.parse(readFileSync(config,'utf8'));}catch{throw new Error('Invalid asr-benchmark.json. Set wavPath to a local audio file.');}
      if(typeof value?.wavPath!=='string'||!value.wavPath.trim()||value.wavPath.includes('\0'))throw new Error('Invalid asr-benchmark.json: wavPath must name a local audio file.');
      return this.audioPath(value.wavPath.trim());
    }
    return join(this.root,'assets','benchmark-english.wav');
  }
  audioPath(source){
    if(/^[\\/]{2}|^[a-z][a-z0-9+.-]+:\/\//i.test(source))throw new Error('Choose a local audio file.');
    const path=resolve(this.root,source);
    checkLocalAudioPath(path);
    return path;
  }
  testWav(wavPath){
    if(wavPath!=null && (typeof wavPath!=='string' || wavPath.includes('\0') || wavPath.length>2048))throw new Error('Invalid audio path.');
    const wav=wavPath?.trim()?this.audioPath(wavPath.trim()):this.benchmarkWav();
    if(!existsSync(wav))throw new Error(wavPath?.trim()?'The selected audio file does not exist.':'Benchmark audio is missing. Choose a local recording, configure data/companion-studio/asr-benchmark.json using wavPath, or add assets/benchmark-english.wav.');
    const info=pcmInfo(wav);
    if(info?.audioSec>120)throw new Error('Choose a recording of at most 120 seconds.');
    return {wav,audioSec:info?.ready && /\.wav$/i.test(wav)?info.audioSec:null};
  }
  // Both benchmark paths prepare once, outside the measured ASR interval.
  async withTestAudio(wavPath,run){
    const input=this.testWav(wavPath);
    if(input.audioSec!=null)return run(input);
    const ffprobe=this.env.FFPROBE_PATH||'ffprobe',ffmpeg=this.manager.ffmpeg||this.env.FFMPEG_PATH||'ffmpeg';
    const {format}=await inspectAudio(input.wav,ffprobe,{durationRange:null});
    mkdirSync(this.manager.dataDir,{recursive:true,mode:0o700});
    const tmp=await mkdtemp(join(this.manager.dataDir,'asr-input-'));
    try {
      const wav=join(tmp,'test.wav');
      await normalizeAudio(input.wav,wav,ffmpeg,{format,maxSeconds:120,sampleRate:16000});
      const info=pcmInfo(wav);
      if(!info?.ready)throw new Error('Unexpected converted audio format.');
      if(info.audioSec>120)throw new Error('Choose a recording of at most 120 seconds.');
      return await run({wav,audioSec:info.audioSec});
    } finally {await rm(tmp,{recursive:true,force:true});}
  }
  async transcribeTest(id,{wavPath,prepared}={}){
    const m=ASR_MODELS.find(x=>x.id===id),path=m&&this.path(m);
    if(!path)throw new Error('Download this ASR model first.');
    const redux=m.backend==='transcribe.cpp';
    const native=this.runtime(m);
    if(native&&(this.hub.speakers.size||this.hub.retiring.size))throw new Error('End the active call before testing this speech model.');
    const exe=native?.python??(redux?this.hub.reduxExe:this.exe);
    if(!exe||!existsSync(exe))throw new Error(redux?'Install the Redux runtime: run setup/install-redux.ps1.':'speech.cpp runtime is unavailable.');
    const run=async({wav,audioSec})=>{
      const start=Date.now();
      const args=m.backend===PARAKEET_BACKEND?parakeetArgs(native,path,wav):native?nemotronArgs(native,path,this.hub.language,wav):
        redux?[path,'--wav',wav]:['asr',path,'--format','json','--device','cpu','--threads','4',wav];
      const {stdout}=await this.exec(exe,args,{windowsHide:true,timeout:120000,maxBuffer:65536,env:safeChildEnv(this.env)});
      let parsed;try{parsed=JSON.parse(stdout.trim().split(/\r?\n/).at(-1));}catch{throw new Error('ASR returned invalid benchmark output.');}
      if(!String(parsed.text??'').trim())throw new Error('ASR returned no transcription.');
      const wallSec=(Date.now()-start)/1000;
      return {wallSec,audioSec,rtf:wallSec/audioSec,transcript:String(parsed.text).trim().slice(0,4000),measuredAt:new Date().toISOString()};
    };
    return prepared?run(prepared):this.withTestAudio(wavPath,run);
  }
  async benchmark(id){
    const result=await this.transcribeTest(id);
    result.transcript=result.transcript.slice(0,200);
    const all=await this.manager.benchmarks();all[id]=result;mkdirSync(this.manager.dataDir,{recursive:true});writeFileSync(this.manager.benchFile,JSON.stringify(all,null,2));return result;
  }
}
