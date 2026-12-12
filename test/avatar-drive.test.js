import test from 'node:test';
import assert from 'node:assert/strict';
import { AvatarDrive, GestureFilter } from '../src/avatar-drive.js';

test('gestures are bounded and streaming splits cannot leak tags to speech', () => {
  for (const tag of ['nod','smile','tilt','surprise','shake','blink']) {
    const f = new GestureFilter();
    let speech = '';
    for (const c of '[[' + tag + ']]Hello [[nod]]there!') speech += f.push(c);
    assert.equal(speech + f.push('',true), 'Hello there!');
    assert.equal(f.gesture, tag);
  }
  const f = new GestureFilter();
  assert.equal(f.push('A [list] and [[camera]]'), 'A [list] and [[camera]]');
  assert.equal(f.gesture,null);
});

test('the drive lease expires and stale mouth and gesture values return to neutral', () => {
  let now=100;
  const a = new AvatarDrive(()=>now);
  a.perform('tilt');
  assert.deepEqual(a.poll(true),{inCall:true,mouth:0,gesture:null,elapsed:0});
  a.perform('window');
  assert.equal(a.poll(true).gesture,null);
  a.perform('smile');
  a.sample(.3);
  assert.ok(a.poll(true).mouth>0);
  now+=200;
  assert.deepEqual(a.poll(true),{inCall:true,mouth:0,gesture:'smile',elapsed:200});
  now+=1300;
  assert.equal(a.poll(true).gesture,null);
  a.sample(1);
  a.perform('tilt');
  now+=1800;
  assert.equal(a.active,false);
  assert.equal(a.poll(true).mouth,0);
  assert.equal(a.poll(true).gesture,null);
  a.sample(.7);
  assert.equal(a.poll(false).mouth,0);
});
