import test from 'node:test';
import assert from 'node:assert/strict';
import { EventEmitter } from 'node:events';
import { PassThrough } from 'node:stream';
import { setImmediate } from 'node:timers/promises';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import { TtsVoices } from '../src/tts-voices.js';
import { VOXCPM2, VOXCPM2_DEFAULT_PROMPT, streamVoxCPM2 } from '../src/models/voxcpm2-tts.js';

function fixture(t) {
  const messages = [], launches = [];
  const root = join(tmpdir(), 'kiku-voxcpm2-fake');
  const voices = new TtsVoices({
    root, dataDir: root, voxPython: 'vox-python',
    spawnImpl(exe, args, options) {
      const proc = Object.assign(new EventEmitter(), {
        stdin: new PassThrough(), stdout: new PassThrough(), stderr: new PassThrough(),
        kill() { this.emit('exit', 0); this.stdout.end(); },
      });
      launches.push({exe, args, options});
      proc.stdin.on('data', data => messages.push(JSON.parse(data)));
      return proc;
    },
  });
  voices.available = () => true;
  voices.state.model = 'voxcpm2';
  voices.state.voxMode = 'design';
  const send = msg => voices.worker.stdout.write(JSON.stringify(msg) + '\n');
  const packet = (id, seq) => send({id, seq, rate:48000, pcm:Buffer.alloc(960, seq + 1).toString('base64')});
  t.after(() => voices.stopWorker());
  return {voices, messages, launches, packet, send};
}

test('one immutable VoxCPM2 checkpoint verifies all six data files', () => {
  assert.match(VOXCPM2.revision, /^[a-f0-9]{40}$/);
  assert.equal(VOXCPM2.files.length, 6);
  assert.equal(VOXCPM2.files.reduce((sum, f) => sum + f.size, 0), 4960719513);
  for (const f of VOXCPM2.files) {
    assert.match(f.sha256, /^[a-f0-9]{64}$/);
    assert.match(f.name, /^[\w-]+\.(?:json|pth|safetensors)$/);
  }
  assert.equal(VOXCPM2.capabilities.voiceDesign, true);
  assert.equal(VOXCPM2.capabilities.voiceCloning, true);
  assert.equal(VOXCPM2.capabilities.streaming, true);
});

test('VoxCPM2 yields before end-of-sentence, resamples, and switches to explicit reference without reloading', async t => {
  const {voices, messages, launches, packet, send} = fixture(t);
  const it = voices.synthesize('Hello.', {language:'en'});
  const first = it.next();
  await setImmediate();
  assert.equal(launches[0].exe, 'vox-python');
  assert.equal(launches[0].options.windowsHide, true);
  assert.match(launches[0].args[1], /voxcpm2_worker\.py$/);
  assert.deepEqual(messages[0], {id:1, text:'Hello.', language:'en', prompt:VOXCPM2_DEFAULT_PROMPT});
  packet(1, 0);
  assert.deepEqual((await first).value, Buffer.alloc(480, 1));
  assert.equal(voices.workerDevice, 'cuda:0');
  packet(1, 1);
  send({id:1, done:true});
  assert.deepEqual((await it.next()).value, Buffer.alloc(480, 2));
  assert.equal((await it.next()).done, true);
  voices.state.voxMode = 'reference';
  voices.reference = () => ({file:'saved.wav', text:'ignored'});
  const second = voices.synthesize('Hallo.', {language:'de'});
  const ready = second.next();
  await setImmediate();
  assert.deepEqual(messages[1], {id:2, text:'Hallo.', language:'de', path:join(voices.dir, 'saved.wav')});
  packet(2, 0);
  send({id:2, done:true});
  assert.equal((await ready).value.length, 480);
  assert.equal((await second.next()).done, true);
  assert.equal(launches.length, 1);
});

test('VoxCPM2 sends immediate cancellation even when playback is suspended and drains late packets', async t => {
  const {voices, messages, packet, send} = fixture(t);
  const controller = new AbortController();
  const first = streamVoxCPM2(voices, {text:'first', signal:controller.signal});
  const got = first.next();
  await setImmediate();
  packet(1, 0);
  await got;
  controller.abort();
  assert.deepEqual(messages.at(-1), {id:1, cancel:true});
  await assert.rejects(first.next(), /aborted/);
  const next = streamVoxCPM2(voices, {text:'next', prompt:'Confident.'});
  const reply = next.next();
  await setImmediate();
  assert.equal(messages.length, 2);
  packet(1, 1);
  send({id:1, done:true});
  await setImmediate();
  assert.deepEqual(messages.at(-1), {id:2, text:'next', language:'auto', prompt:'Confident.'});
  packet(1, 2);
  packet(2, 0);
  send({id:2, done:true});
  assert.deepEqual((await reply).value, Buffer.alloc(480, 1));
  assert.equal((await next.next()).done, true);
});

test('aborting a queued VoxCPM2 turn cannot cancel its predecessor or start a stale job', async t => {
  const {voices, messages, packet, send} = fixture(t);
  const active = streamVoxCPM2(voices, {text:'active'});
  const result = active.next();
  await setImmediate();
  const controller = new AbortController();
  const pending = streamVoxCPM2(voices, {text:'queued', signal:controller.signal}).next();
  controller.abort();
  await assert.rejects(pending, /aborted/);
  packet(1, 0);
  send({id:1, done:true});
  await result;
  await active.next();
  await voices.workerQueue;
  assert.equal(messages.length, 1);
});

test('invalid packet order invalidates the VoxCPM2 process', async t => {
  const {voices, packet} = fixture(t);
  const result = streamVoxCPM2(voices, {text:'example'}).next();
  await setImmediate();
  packet(1, 2);
  await assert.rejects(result, /Invalid VoxCPM2 audio/);
  assert.equal(voices.worker, null);
});

test('a stopped worker fails the outstanding VoxCPM2 request without leaking the reference path', async t => {
  const {voices} = fixture(t);
  const result = streamVoxCPM2(voices, {text:'example'}).next();
  await setImmediate();
  voices.worker.stderr.write('some private path');
  voices.worker.emit('exit', 1);
  await assert.rejects(result, /VoxCPM2 stopped\. Check CUDA/);
  assert.equal(voices.worker, null);
});

test('only an explicit VoxCPM2 warm-up starts the worker and the call reuses it without warm audio', async t => {
  const {voices, launches, messages, packet, send} = fixture(t);
  voices.view();
  assert.equal(await voices.warmPiper(), false);
  assert.equal(launches.length, 0);
  const warm = voices.warmVoxCPM2(new AbortController().signal);
  assert.equal(await voices.warmVoxCPM2(), false);
  await setImmediate();
  assert.equal(messages.length, 1);
  assert.equal(messages[0].text, 'Ready.');
  packet(1, 0);
  packet(1, 1);
  send({id:1, done:true});
  assert.equal(await warm, true);
  assert.equal(await voices.warmVoxCPM2(), true);
  assert.equal(messages.length, 1);
  const reply = voices.synthesize('Hello.');
  const playing = reply.next();
  await setImmediate();
  assert.equal(await voices.warmVoxCPM2(), false);
  assert.equal(messages.length, 2);
  assert.equal(messages[1].text, 'Hello.');
  packet(2, 0);
  send({id:2, done:true});
  assert.equal((await playing).value.length, 480);
  assert.equal((await reply.next()).done, true);
  assert.equal(launches.length, 1);
});

test('VoxCPM2 warm-up respects the selected reference, cancellation and availability', async t => {
  const {voices, launches, messages} = fixture(t);
  assert.equal(await voices.warmVoxCPM2(AbortSignal.abort()), false);
  voices.state.model = 'amy';
  assert.equal(await voices.warmVoxCPM2(), false);
  voices.state.model = 'voxcpm2';
  voices.available = () => false;
  assert.equal(await voices.warmVoxCPM2(), false);
  voices.available = () => true;
  voices.state.voxMode = 'reference';
  assert.equal(await voices.warmVoxCPM2(), false);
  assert.equal(launches.length, 0);
  voices.reference = () => ({file:'chosen.wav'});
  const controller = new AbortController();
  const warm = voices.warmVoxCPM2(controller.signal);
  await setImmediate();
  assert.equal(messages[0].path, join(voices.dir, 'chosen.wav'));
  controller.abort();
  assert.equal(await warm, false);
  assert.deepEqual(messages[1], {id:1, cancel:true});
  assert.equal(voices.worker, null);
  assert.equal(voices.workerBusy, false);
  await voices.workerQueue;
});

test('a different VoxCPM2 voice preset can be prepared on the same worker', async t => {
  const {voices, launches, messages, packet, send} = fixture(t);
  const initial = voices.warmVoxCPM2();
  await setImmediate();
  packet(1, 0);
  send({id:1, done:true});
  await initial;
  voices.state.activePrompts.voxcpm2 = 'test-preset';
  voices.prompt = () => ({text:'Soft and direct.'});
  const refreshed = voices.warmVoxCPM2();
  await setImmediate();
  assert.equal(messages[1].prompt, 'Soft and direct.');
  packet(2, 0);
  send({id:2, done:true});
  assert.equal(await refreshed, true);
  assert.equal(launches.length, 1);
});
