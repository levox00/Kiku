// A sequential cascade measurement. It deliberately does not pretend
// to measure Discord transport, microphone capture or streaming overlap.
import { performance } from 'node:perf_hooks';

export class TestStudio {
  constructor({isBusy, withAudio=(_,run)=>run(), prepare, transcribe, reply, synthesize, reserve = () => {}, release = () => {}, sampleRate = 24000, now = () => performance.now(), ttsTimeoutMs = 180000}) {
    Object.assign(this,{isBusy,withAudio,prepare,transcribe,reply,synthesize,reserve,release,sampleRate,now,ttsTimeoutMs});
    this.job=null;
  }
  status(){return this.job ? {...this.job} : {running:false};}
  start(models){
    if(this.job?.running || this.isBusy()) throw new Error('End the call, preview or model operation before the test.');
    const ids={asrId:String(models?.asrId??''),dialogId:String(models?.dialogId??''),ttsId:String(models?.ttsId??'')};
    if(Object.values(ids).some(id=>!id || id.length>100)) throw new Error('Choose an ASR, conversation and TTS model.');
    const wavPath=models?.wavPath;
    if(wavPath!=null && (typeof wavPath!=='string'||wavPath.length>2048||wavPath.includes('\0')))throw new Error('Invalid audio path.');
    this.reserve();
    const job=this.job={running:true,phase:'preparing',models:ids,started:Date.now()};
    Promise.resolve().then(()=>this.withAudio(wavPath,async prepared=>{
      await this.prepare(ids,{wavPath});
      job.phase='listening';
      const start=this.now();
      const input=await this.transcribe(ids.asrId,{wavPath,prepared});
      if(!input?.transcript?.trim())throw new Error('Speech recognition returned no text.');
      const afterAsr=this.now();job.phase='thinking';
      const answer=await this.reply(input.transcript);
      if(!String(answer??'').trim())throw new Error('The conversation model returned no answer.');
      const afterDialog=this.now();job.phase='speaking';
      let firstAudio=null,bytes=0;
      const controller=new AbortController();let timer;
      const deadline=new Promise((_,reject)=>{timer=setTimeout(()=>{controller.abort();reject(new Error('The voice model timed out.'));},this.ttsTimeoutMs);});
      const iterator=this.synthesize(answer,{signal:controller.signal})[Symbol.asyncIterator]();
      try {
        for(;;) {
          const item=await Promise.race([iterator.next(),deadline]);
          if(item.done)break;
          const chunk=item.value;
          if(chunk?.length){if(firstAudio===null)firstAudio=this.now();bytes+=chunk.length;}
        }
      } catch(error) {if(controller.signal.aborted)throw new Error('The voice model timed out.');throw error;}
      finally{clearTimeout(timer);if(controller.signal.aborted)Promise.resolve(iterator.return?.()).catch(()=>{});}
      const end=this.now();
      if(firstAudio===null || !bytes)throw new Error('The voice model produced no audio.');
      const sec=n=>Math.max(0,Number((n/1000).toFixed(3)));
      const mode=ids.ttsId.startsWith('tts-api-')?'api-sequential':'offline-sequential';
      return {inputAudioSec:input.audioSec,asrSec:sec(afterAsr-start),dialogSec:sec(afterDialog-afterAsr),ttsFirstSec:sec(firstAudio-afterDialog),ttsCompleteSec:sec(end-afterDialog),firstAudioSec:sec(firstAudio-start),totalSec:sec(end-start),outputAudioSec:Number((bytes/(2*this.sampleRate)).toFixed(3)),mode};
    })).then(result=>{
      job.result=result;job.running=false;job.phase='done';job.finished=Date.now();
    }).catch(error=>{job.running=false;job.phase='error';job.error=String(error?.message??error).slice(0,300);job.finished=Date.now();}).finally(()=>this.release());
    return this.status();
  }
}
