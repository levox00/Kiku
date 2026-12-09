import {test} from 'node:test';
import assert from 'node:assert/strict';
import {searchMembers} from '../src/members.js';

const member=(id,username,displayName=username)=>({id,user:{id,username,globalName:displayName},displayName});
const guild=(id,name,members,{memberCount=members.length,fetch}={})=>({id,name,memberCount,members:{cache:new Map(members.map((m)=>[m.id,m])),...(fetch?{fetch}:{})}});
const client=(...guilds)=>({guilds:{cache:new Map(guilds.map((g)=>[g.id,g]))}});

test('member search finds an exact Discord id', async () => {
  const c=client(guild('10','Alpha',[member('123456789012345678','alex','Alex')]),guild('11','Beta',[member('223456789012345678','mira','Mira')]));
  const rows=await searchMembers(c,'123456789012345678');
  assert.equal(rows.length,1);
  assert.deepEqual(rows[0],{id:'123456789012345678',username:'alex',displayName:'Alex',guildId:'10',guildName:'Alpha'});
});

test('member search matches username and display name case-insensitively across guilds', async () => {
  const c=client(guild('10','Alpha',[member('123456789012345678','alex','Alex')]),guild('11','Beta',[member('223456789012345678','mira','Mira')]));
  const byName=await searchMembers(c,'ALE');
  assert.deepEqual(byName.map((r)=>r.id),['123456789012345678']);
  const byDisplay=await searchMembers(c,'mir');
  assert.deepEqual(byDisplay.map((r)=>[r.id,r.guildName]),[['223456789012345678','Beta']]);
});

test('an empty query returns no members', async () => {
  const c=client(guild('10','Alpha',[member('123456789012345678','alex')]));
  assert.deepEqual(await searchMembers(c,''),[]);
  assert.deepEqual(await searchMembers(c,'   '),[]);
});

test('a failing guild fetch is tolerated and cached results are returned', async () => {
  const broken=guild('11','Beta',[],{memberCount:5,fetch:async()=>{throw new Error('Missing Access');}});
  const c=client(guild('10','Alpha',[member('123456789012345678','alex','Alex')]),broken);
  const rows=await searchMembers(c,'alex');
  assert.deepEqual(rows.map((r)=>r.id),['123456789012345678']);
});

test('an incomplete guild cache is fetched only when needed', async () => {
  let fetched=0;
  const g=guild('10','Alpha',[],{memberCount:2,fetch:async({query})=>{fetched++;return new Map([['123456789012345678',member('123456789012345678',query,'Alex')]]);}});
  const rows=await searchMembers(client(g),'alex');
  assert.equal(fetched,1);
  assert.equal(rows[0].id,'123456789012345678');
  // A complete cache answers without a fetch.
  fetched=0;
  await searchMembers(client(guild('10','Alpha',[member('123456789012345678','alex','Alex')])),'alex');
  assert.equal(fetched,0);
});

test('results are capped at 20', async () => {
  const many=Array.from({length:25},(_,i)=>member(String(100000000000000000n+BigInt(i)),'same'+i,'Same '+i));
  const rows=await searchMembers(client(guild('10','Alpha',many)),'same');
  assert.equal(rows.length,20);
});
