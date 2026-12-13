import {execFile} from 'node:child_process';
import {promisify} from 'node:util';
import {existsSync,readFileSync,statSync,mkdirSync,writeFileSync,openSync,readSync,closeSync} from 'node:fs';
import {join,resolve} from 'node:path';
import {ASR_MODELS} from './asr-catalog.js';
import {safeChildEnv} from '../safe-child-env.js';
import {findAsrGguf} from './cascade.js';
import {NEMOTRON_BACKEND,NEMOTRON_ID,nemotronRuntime,nemotronArgs} from '../nemotron.js';
const execFileAsync=promisify(execFile);
// Read only the RIFF headers, not the audio payload. This works for files with
// metadata/JUNK chunks and padding, and avoids a fixed duration in RTF results.
function wavDuration(path){
  let fd;
  try{
    const stat=statSync(path);if(!stat.isFile()||stat.size<12)throw new Error('not a complete WAV file');
    fd=openSync(path,'r');
    const read=(offset,length)=>{const b=Buffer.alloc(length);if(readSync(fd,b,0,length,offset)!==length)throw new Error('truncated WAV');return b;};
    const header=read(0,12);
    if(header.toString('ascii',0,4)!=='RIFF'||header.toString('ascii',8,12)!=='WAVE')throw new Error('expected a RIFF/WAVE file');
    const end=header.readUInt32LE(4)+8;
    if(end<12||end>stat.size)throw new Error('invalid RIFF size or truncated WAV');
    let at=12,format=null,dataSize=0,hasData=false;
    while(at+8<=end){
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
        if(![1,3].includes(encoding)||!channels||channels>32||!sampleRate||!bits||bits%8||!align||align!==channels*(bits/8)||byteRate!==sampleRate*align||(encoding===3&&bits!==32)||(encoding===1&&![16,24,32].includes(bits)))throw new Error('unsupported or inconsistent PCM WAV format; use 16/24/32-bit PCM or 32-bit float');
        format={byteRate,align};
      }else if(id==='data'){
        if(hasData)throw new Error('multiple WAV data chunks are unsupported');
        hasData=true;dataSize=size;
      }
      at=next;
    }
    if(at!==end||!format||!dataSize||dataSize%format.align)throw new Error('missing or incomplete WAV audio data');
    return dataSize/format.byteRate;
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
      const runtime=m.backend===NEMOTRON_BACKEND?nemotronRuntime(root,env):null;
      if(m.backend!==NEMOTRON_BACKEND||runtime)this.select(m,this.path(m),runtime);
    }
  }
  select(m,path,runtime){
    this.hub.model=path;
    this.hub.backend=m.backend;
    this.hub.nemotron=runtime;
  }
  path(m){
    if(m.backend===NEMOTRON_BACKEND){
      const dir=this.manager.dirFor(m);
      try{
        return m.files.every(f=>{
          const entry=statSync(join(dir,f.name));
          return entry.isFile()&&entry.size===f.size;
        })?dir:null;
      }catch{return null;}
    }
    const local=join(this.manager.dirFor(m),m.files[0].name);try{if(statSync(local).size===m.files[0].size)return local;}catch{}
    if(m.id==='asr-parakeet-v3'){const base=this.env.LOCALAPPDATA?join(this.env.LOCALAPPDATA,'speech.cpp','models'):'';return findAsrGguf(base)||null;}return null;}
  list(bench={}){
    return ASR_MODELS.map(m=>{
      const path=this.path(m);
      const runtimeReady=m.backend===NEMOTRON_BACKEND?!!nemotronRuntime(this.root,this.env):
        m.backend==='transcribe.cpp'?!!this.hub.reduxExe&&existsSync(this.hub.reduxExe):undefined;
      const active=!!((path&&this.hub.model===path)||(m.speechName&&this.hub.model===m.speechName));
      const loaded=active&&[...this.hub.speakers.values()].some(s=>s.child&&!s.dead&&!s.cohere&&
        (m.backend!==NEMOTRON_BACKEND||s.nemotron?.ready));
      return {...m,files:undefined,path:path??'',installed:!!path,
        ...(runtimeReady===undefined?{}:{runtimeReady}),active,loaded,benchmark:bench[m.id]??null};
    });
  }
  runtime(m){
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
      let value;try{value=JSON.parse(readFileSync(config,'utf8'));}catch{throw new Error('Invalid asr-benchmark.json. Set wavPath to a local WAV file.');}
      if(typeof value?.wavPath!=='string'||!value.wavPath.trim()||value.wavPath.includes('\0'))throw new Error('Invalid asr-benchmark.json: wavPath must name a local WAV file.');
      return resolve(this.root,value.wavPath.trim());
    }
    return join(this.root,'assets','benchmark-english.wav');
  }
  testWav(wavPath){
    if(wavPath!=null && (typeof wavPath!=='string' || wavPath.includes('\0') || wavPath.length>2048))throw new Error('Invalid WAV path.');
    const wav=wavPath?.trim()?resolve(this.root,wavPath.trim()):this.benchmarkWav();
    if(!existsSync(wav))throw new Error(wavPath?.trim()?'The selected WAV file does not exist.':'Benchmark audio is missing. Choose a local WAV, configure data/companion-studio/asr-benchmark.json using wavPath, or add assets/benchmark-english.wav.');
    const audioSec=wavDuration(wav);
    if(audioSec>120)throw new Error('Choose a WAV recording of at most 120 seconds.');
    return {wav,audioSec};
  }
  async transcribeTest(id,{wavPath}={}){
    const m=ASR_MODELS.find(x=>x.id===id),path=m&&this.path(m);
    if(!path)throw new Error('Download this ASR model first.');
    const redux=m.backend==='transcribe.cpp';
    const native=this.runtime(m);
    if(native&&(this.hub.speakers.size||this.hub.retiring.size))throw new Error('End the active call before testing Nemotron.');
    const exe=native?.python??(redux?this.hub.reduxExe:this.exe);
    if(!exe||!existsSync(exe))throw new Error(redux?'Install the Redux runtime: run setup/install-redux.ps1.':'speech.cpp runtime is unavailable.');
    const {wav,audioSec}=this.testWav(wavPath);
    const start=Date.now();
    const args=native?nemotronArgs(native,path,this.hub.language,wav):
      redux?[path,'--wav',wav]:['asr',path,'--format','json','--device','cpu','--threads','4',wav];
    const {stdout}=await this.exec(exe,args,{windowsHide:true,timeout:120000,maxBuffer:65536,env:safeChildEnv(this.env)});
    let parsed;try{parsed=JSON.parse(stdout.trim().split(/\r?\n/).at(-1));}catch{throw new Error('ASR returned invalid benchmark output.');}
    if(!String(parsed.text??'').trim())throw new Error('ASR returned no transcription.');
    const wallSec=(Date.now()-start)/1000;
    return {wallSec,audioSec,rtf:wallSec/audioSec,transcript:String(parsed.text).trim().slice(0,4000),measuredAt:new Date().toISOString()};
  }
  async benchmark(id){
    const result=await this.transcribeTest(id);
    result.transcript=result.transcript.slice(0,200);
    const all=await this.manager.benchmarks();all[id]=result;mkdirSync(this.manager.dataDir,{recursive:true});writeFileSync(this.manager.benchFile,JSON.stringify(all,null,2));return result;
  }
}
