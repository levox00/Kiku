import {existsSync} from 'node:fs';
import {dirname,join} from 'node:path';
import {createInterface} from 'node:readline';
import {safeChildEnv} from './safe-child-env.js';

const bytesPerMs = 48;
const maxBacklog = 250 * bytesPerMs;
const silence = Buffer.alloc(200 * bytesPerMs);

export function localVadConfig({root,python,exe,cacheRoot=process.env.LOCALAPPDATA}) {
  if (!python || !exe || !cacheRoot) return null;
  const script = join(root,'setup','streaming_vad.py');
  const library = join(dirname(exe),'speech.dll');
  const model = join(cacheRoot,'speech.cpp','models','sakasegawa--silero-vad-GGUF',
    '2fc312514e5fc4fa4ffd02b25c76a4853fa4130e8fb9777d01502183b01238cb','silero-vad-309K-v6.2-F32.gguf');
  return [python,script,library,model].every(existsSync) ? {python,script,library,model} : null;
}

export function localCohereConfig({root,exe,language}) {
  if (process.platform !== 'win32' || language !== 'de') return null;
  const python = join(root,'.venv-cohere','Scripts','python.exe');
  const vad = localVadConfig({root,python,exe});
  const bundle = join(root,'vendor','cohere-nano-0.6.0');
  const runtime = join(bundle,'transcribe-native-windows-x86_64-cpu-vulkan');
  const model = join(bundle,'cohere-transcribe-2.0-nano-Q4_K_M.gguf');
  const script = join(root,'setup','cohere_nano.py');
  if (!vad || ![join(runtime,'transcribe.dll'),model,script].every(existsSync)) return null;
  return {python,args:['-u',script,runtime,model,vad.library,vad.model,language]};
}

export class StreamingVad {
  constructor({python,script,library,model}, spawnImpl, onStart, onFailed) {
    this.bytes = 0;
    this.lastAudioAt = -Infinity;
    const child = spawnImpl(python,['-u',script,library,model],{
      stdio:['pipe','pipe','ignore'], windowsHide:true, env:safeChildEnv(),
    });
    this.child = child;
    this.process = child;
    const stopped = () => { this.process = null; };
    child.once('exit',stopped);
    child.once('close',stopped);
    this.lines = createInterface({input:child.stdout});
    this.lines.on('line',line => {
      const offset = Number(line);
      const recent = performance.now() - this.lastAudioAt <= maxBacklog / bytesPerMs;
      if (this.child === child && recent && Number.isInteger(offset) && offset > 0 && offset <= this.bytes && this.bytes-offset <= maxBacklog) onStart();
    });
    this.offline = () => {
      if (this.child !== child) return;
      this.close();
      onFailed();
    };
    child.stdin.on('error',this.offline);
    child.on('error',this.offline);
    child.on('exit',this.offline);
  }

  push(pcm, fromSpeaker = true) {
    if (!this.child) return;
    if (this.child.stdin.writableLength > maxBacklog) {
      this.offline();
      return;
    }
    if (fromSpeaker) this.lastAudioAt = performance.now();
    this.bytes += pcm.length;
    try { this.child.stdin.write(pcm); } catch { this.offline(); }
  }

  endUtterance() { this.push(silence,false); }

  close() {
    const child = this.child;
    this.child = null;
    this.lines.close();
    try { child?.stdin.end(); } catch {}
    try { child?.kill(); } catch {}
  }
}
