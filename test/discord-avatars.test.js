import test from 'node:test';
import assert from 'node:assert/strict';
import {discordAvatars} from '../setup/discord-avatars.mjs';
import {brainBridgeHandlers} from '../setup/brain-bridge.mjs';

const guild = '100000000000000001', owner = '100000000000000002', other = '100000000000000003';
const scope = guild + ':' + owner;
const ctx = ids => ({url:new URL('http://localhost/api/brain/avatars?ids=' + ids)});
const png = Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=', 'base64');

test('desktop profiles can resolve avatars without reading a second memory scope', async()=>{
  const calls=[];
  const h=brainBridgeHandlers({defaultScope:()=>scope,profilesFor:()=>[{userId:other,name:'Guest'}],
    client:{snapshot:async args=>{assert.equal(args.scope,scope);return {nodes:[]};}},
    avatarFor:async(g,id)=>{calls.push([g,id]);return 'image';}});
  const get=h['/api/brain/avatars'];
  for(const query of [other,other+'&user='+owner,other+'&scope='+scope,other+'&users='+owner]){
    assert.deepEqual((await get({...ctx(query),auth:query!==other})).avatars,{});
  }
  assert.deepEqual((await get({...ctx(other+','+owner),auth:true})).avatars,{[other]:'image'});
  assert.deepEqual(calls,[[guild,other]]);
});

test('only matching person IDs in the authorized roster reach Discord', async () => {
  const calls = [];
  const client = {snapshot:async args => {
    assert.deepEqual(args,{scope, users:[owner], limit:1});
    return {nodes:[
      {kind:'person',id:'person:'+owner,user_id:owner,label:'Alex'},
      {kind:'person',id:'person:'+other,user_id:owner,label:'Alex'},
      {kind:'memory',id:'person:'+other,user_id:other},
    ]};
  }};
  const avatarFor = async (server,id) => { calls.push([server,id]); return 'abc'; };
  const get = brainBridgeHandlers({client,defaultScope:()=>scope,avatarFor})['/api/brain/avatars'];
  assert.deepEqual(await get(ctx([owner, other, owner])), {ok:true,avatars:{[owner]:'abc'}});
  assert.deepEqual(calls,[[guild,owner]]);
  await assert.rejects(get(ctx('not-an-id')), /Invalid avatar/);
  await assert.rejects(get(ctx([owner,other,guild,'100000000000000004','100000000000000005'])), /Invalid avatar/);
});

function discord(url) {
  return {guilds:{cache:new Map([[guild,{available:true,members:{fetch:async opts => {
    assert.equal(opts.user,owner);
    return {id:owner,displayAvatarURL:options=>{
      assert.deepEqual(options,{extension:'png',size:128,forceStatic:true});
      return url;
    }};
  }}}]])}};
}

test('Discord CDN thumbnails are coalesced, cached and isolated by guild', async () => {
  for (const path of ['guilds/'+guild+'/users/'+owner+'/avatars/hash.png','avatars/'+owner+'/hash.png','embed/avatars/1.png']) {
    const url = 'https://cdn.discordapp.com/'+path;
    let hits = 0;
    const resolver = discordAvatars(discord(url),async (target,options)=>{
      hits++;
      assert.equal(target.href,url);
      assert.equal(options.redirect,'error');
      return new Response(png,{headers:{'content-type':'image/png'}});
    });
    const data = png.toString('hex');
    assert.deepEqual(await Promise.all([resolver(guild,owner),resolver(guild,owner)]),[data,data]);
    assert.equal(await resolver(guild,owner),data);
    assert.equal(await resolver(other,owner),null);
    assert.equal(hits,1);
  }
});

test('missing, untrusted or oversized photos fall back without interrupting the graph', async () => {
  let requested = false;
  const blocked = discordAvatars(discord('https://example.org/avatars/1/image.png'),async ()=>{requested=true;});
  assert.equal(await blocked(guild,owner),null);
  assert.equal(requested,false);
  for (const download of [
    async () => { throw new Error('offline'); },
    async () => new Response(png,{headers:{'content-type':'text/plain'}}),
    async () => new Response(Buffer.alloc(200*1024),{headers:{'content-type':'image/png'}}),
  ]) {
    assert.equal(await discordAvatars(discord('https://cdn.discordapp.com/embed/avatars/1.png'),download)(guild,owner),null);
  }
});

test('discord.js selects the server picture, global profile, then default portrait without signing in', async () => {
  const {Client, GuildMember} = await import('discord.js');
  const client = new Client({intents:[]});
  try {
    const cases = [
      ['a_member', 'a_global', '/guilds/' + guild + '/users/' + owner + '/avatars/a_member.png'],
      [null, 'a_global', '/avatars/' + owner + '/a_global.png'],
      [null, null, '/embed/avatars/'],
    ];
    for (const [avatar, globalAvatar, prefix] of cases) {
      const member = new GuildMember(client, {
        user:{id:owner, username:'Test', avatar:globalAvatar, discriminator:'0'}, avatar, roles:[],
      }, {id:guild, client});
      const api = {guilds:{cache:new Map([[guild,{available:true,members:{fetch:async () => member}}]])}};
      const get = discordAvatars(api, async url => {
        assert.ok(url.pathname.startsWith(prefix), url.pathname);
        return new Response(png,{headers:{'content-type':'image/png'}});
      });
      assert.equal(await get(guild,owner), png.toString('hex'));
    }
  } finally {
    await client.destroy();
  }
});
