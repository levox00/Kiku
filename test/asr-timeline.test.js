import {test} from 'node:test';
import assert from 'node:assert/strict';
import {CaptureTimeline} from '../src/asr-timeline.js';

test('capture mapping marks interior gaps and dropped input as uncertain',()=>{
  const timeline=new CaptureTimeline({bytesPerMs:2});
  timeline.add(0,200,1000);timeline.add(200,40,null);timeline.add(240,200,1200,true);timeline.add(440,160,null);
  assert.deepEqual(timeline.interval(0,300),{startedAt:1000,endedAt:1300,quality:'arrival_estimate_uncertain'});
});

test('expired or missing offset ranges never produce invented times',()=>{
  const timeline=new CaptureTimeline({bytesPerMs:2,limit:2});
  timeline.add(0,20,1000);timeline.add(20,20,null);timeline.add(40,20,1020);
  assert.equal(timeline.interval(0,30),null);
  assert.equal(timeline.interval(10,20),null);
  assert.equal(timeline.interval(null,30),null);
  assert.equal(timeline.interval(25,20),null);
});
