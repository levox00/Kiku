import {test} from 'node:test';import assert from 'node:assert/strict';
import{ASR_MODELS}from'../src/models/asr-catalog.js';import{TEXT_MODELS}from'../src/models/text-catalog.js';import{QWEN_TTS_MODELS}from'../src/models/qwen-tts.js';
test('all published model digests are full SHA-256 values',()=>{for(const m of [...ASR_MODELS,...TEXT_MODELS,...QWEN_TTS_MODELS])for(const f of m.files)if(f.sha256)assert.match(f.sha256,/^[a-f0-9]{64}$/,m.id+' '+f.name);});
