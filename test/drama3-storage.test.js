import test from 'node:test';
import assert from 'node:assert/strict';
import {DramaStorage,candidates} from '../setup/drama3-storage.mjs';

const modelDrive = {disk:1,uid:'first',letter:'D',free:100*1024**3};
const other = {disk:2,uid:'second',letter:'E',free:60*1024**3};

test('a different partition is not a second SSD and the model must be local',()=>{
  const rows=[modelDrive,{...modelDrive,letter:'C'},other,{...other,letter:'F'},
    {disk:3,uid:'low',letter:'G',free:22*1024**3},{...other,letter:'bad',uid:'bad'}];
  assert.deepEqual(candidates(rows,'D:/Models'),[other]);
  assert.deepEqual(candidates(rows,'Z:/Models'),[]);
  assert.deepEqual(candidates(rows,'//files/Models'),[]);
});

function fixture() {
  const calls=[];
  let found=[other];
  const voices={drama:{issue:()=>'',stripeCount:0,weights:'D:/Models'},state:{model:'drama-3'},
    reloadDrama(){this.drama.stripeCount=1;}};
  const store=new DramaStorage(voices,async()=>found,async(_runtime,_data,drive)=>calls.push(drive));
  return {calls,voices,store,swap:()=>{found=[{...other,uid:'different'}];}};
}

test('discovery and dismissal never write, accept a path or expose device IDs',async()=>{
  const {calls,store}=fixture();
  await store.scan();
  assert.deepEqual(store.view(),{state:'ready',offers:[{letter:'E',freeGiB:60}]});
  await assert.rejects(store.approve('E:/folder'));
  await assert.rejects(store.approve('C'));
  store.dismiss();
  assert.equal(store.view().state,'dismissed');
  await assert.rejects(store.approve('E'));
  assert.deepEqual(calls,[]);
});

test('the same drive letter on a different physical device requires fresh consent',async()=>{
  const {calls,store,swap}=fixture();
  await store.scan();
  swap();
  await assert.rejects(store.approve('E'));
  assert.equal(store.view().state,'failed');
  assert.deepEqual(calls,[]);
});

test('one approval prepares exactly one cache, only for local Drama 3',async()=>{
  const {calls,voices,store}=fixture();
  await store.scan();
  voices.state.model='s2-pro';
  await assert.rejects(store.approve('E'));
  voices.state.model='drama-3';
  const work=store.approve('E');
  assert.equal(store.view().state,'preparing');
  await assert.rejects(store.approve('E'));
  await work;
  assert.equal(store.view(),null);
  assert.deepEqual(calls,['E']);
  assert.deepEqual(voices.state,{model:'drama-3'});
});
