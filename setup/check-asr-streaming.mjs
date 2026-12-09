// Isolated real-binary smoke test; synthetic speech stays in memory.
// Usage: node setup/check-asr-streaming.mjs <speech.exe> <asr.gguf> <vad.gguf> <piper.exe> <voice.onnx> [redux]
import { spawnSync } from 'node:child_process';
import { AsrHub } from '../src/asr.js';

const [exe, model, vad, piper, voice, mode] = process.argv.slice(2);
if (!exe || !model || !vad || !piper || !voice) throw new Error('Provide the speech, ASR, VAD, Piper and voice paths.');
const audio = spawnSync(piper, ['--model', voice, '--output-raw'], { input: 'Hello there.\n', maxBuffer: 8 * 1024 * 1024, windowsHide: true });
if (audio.status !== 0 || !audio.stdout.length) throw new Error('Synthetic Piper audio generation failed.');
// The supplied Amy voice is 22050 Hz. Convert without creating an audio file.
const convert = spawnSync('ffmpeg', ['-loglevel','error','-f','s16le','-ar','22050','-ac','1','-i','pipe:0','-f','s16le','-ar','24000','-ac','1','pipe:1'], { input: audio.stdout, maxBuffer: 8 * 1024 * 1024, windowsHide: true });
if (convert.status !== 0 || !convert.stdout.length) throw new Error('Audio conversion failed.');
const pcm = convert.stdout;
if (pcm.length >= 2 * 24000 * 2) throw new Error('Synthetic test utterance must be shorter than two seconds.');
const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));
let lastPacket = 0;
let final;
let deadline;
const completed = new Promise(resolve => { final = resolve; });
const hub = new AsrHub({ exe, reduxExe: exe, model, vad, device: 'cpu', enabled: () => true,
  onFinal: segment => final(segment), log: () => {} });
if (mode === 'redux') hub.backend = 'transcribe.cpp';
try {
  for (let offset = 0; offset < pcm.length; offset += 960) {
    lastPacket = Date.now();
    hub.tap('synthetic-speaker', pcm.subarray(offset, offset + 960));
    await sleep(20);
  }
  const segment = await Promise.race([completed, new Promise(resolve => { deadline = setTimeout(() => resolve(null), 45000); })]);
  if (!segment) throw new Error('No final ASR event while stdin remained open.');
  if (mode !== 'redux' && (segment.timeQuality !== 'arrival_estimate' || segment.startedAt > segment.endedAt || segment.endedAt > segment.finalizedAt || !Number.isFinite(segment.audioEndToTranscriptMs))) throw new Error('ASR capture time mapping failed.');
  console.log(JSON.stringify({ completed: true, inputMs: pcm.length / 48, afterLastPacketMs: segment.finalizedAt - lastPacket, stdinStayedOpen: true, timeQuality:segment.timeQuality, audioEndToTranscriptMs:segment.audioEndToTranscriptMs }));
} finally { clearTimeout(deadline); hub.close(); }
