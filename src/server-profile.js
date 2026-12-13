import { createHash, randomUUID } from 'node:crypto';
import { PermissionFlagsBits } from 'discord.js';
import { input, toggle } from './integration-settings.js';
import { ensure, fail } from './store.js';

const stale = 'This server profile changed. Refresh and retry.';
const imagePrefix = 'data:image/png;base64,';
const maxBytes = 384 * 1024;
const invalid = /[\p{Cc}\p{Bidi_Control}\p{Zl}\p{Zp}<>|@]/u;
const safeLabel = value => typeof value === 'string' && value.isWellFormed() &&
  !invalid.test(value) && [...value].length <= 32 && !/^[\p{Cf}\s]*$/u.test(value);

// Only the bounded, re-encoded image supplied by Studio can reach discord.js.
// Never give resolveImage an arbitrary path, URL, object or another MIME type.
function png(value) {
  const hint = 'Choose a PNG or JPEG in Studio and try again.';
  ensure(typeof value === 'string' && value.startsWith(imagePrefix) && value.length <= imagePrefix.length + maxBytes * 4/3, hint);
  const base64 = value.slice(imagePrefix.length);
  const data = Buffer.from(base64,'base64');
  ensure(data.length >= 45 && data.length <= maxBytes && data.toString('base64') === base64 &&
    data.subarray(0,16).toString('hex') === '89504e470d0a1a0a0000000d49484452' &&
    data.readUInt32BE(16) === 256 && data.readUInt32BE(20) === 256 &&
    data.subarray(-12).toString('hex') === '0000000049454e44ae426082', hint);
  return value;
}

function schema() {
  return {
    id:'profile', title:'Server profile',
    description:'Change how the bot appears on this server. Other servers and the global profile stay the same.',
    sections:[
      {title:'Discord profile',description:'',fields:[
        input('nickname','Server nickname','Leave blank to use the Discord display name.','',32),
        {type:'avatar',key:'avatar',label:'Server avatar',help:'Choose a PNG or JPEG. Discord receives the cropped image when you save.',default:'default'}
      ]},
      {title:'Conversations',description:'',fields:[
        toggle('inheritName','Use Discord name in conversations',
          'Follow the bot’s current name on this server in chat and Cascade. Rejoin a Duplex call to update the name.')
      ]}
    ]
  };
}

const nickOf = member => member?.nickname ?? '';
const avatarOf = member => member?.avatar ?? '';
const changed = (a,b) => nickOf(a)!==nickOf(b) || avatarOf(a)!==avatarOf(b);
const fingerprint = values => createHash('sha256').update(JSON.stringify(values)).digest('hex');
const serverError = 'Choose a connected server and refresh the profile.';

export class ServerProfiles {
  constructor({client,store,now=Date.now}) {
    this.client=client;
    this.now=now;
    this.pending=new Map();
    this.busy=new Set();
    // Discord owns the nickname and avatar. Only the operator's opt-in is durable locally.
    store.db.exec('CREATE TABLE IF NOT EXISTS bot_server_profiles (bot TEXT NOT NULL, guild TEXT NOT NULL, inherit INTEGER NOT NULL, revision TEXT NOT NULL, PRIMARY KEY(bot,guild))');
    this.read=store.db.prepare('SELECT inherit, revision FROM bot_server_profiles WHERE bot=? AND guild=?');
    this.write=store.db.prepare('INSERT INTO bot_server_profiles(bot,guild,inherit,revision) VALUES(?,?,?,?) ON CONFLICT(bot,guild) DO UPDATE SET inherit=excluded.inherit, revision=excluded.revision WHERE bot_server_profiles.revision=?');
  }
  member(guild) {
    const member=guild.members.me;
    const pending=this.pending.get(guild.id);
    // editMe returns a clone before the corresponding gateway event may arrive.
    if (pending) {
      if (pending.expires>this.now() && member && pending.updated.id===member.id &&
          pending.guild===guild && !changed(pending.before,member)) return pending.updated;
      this.pending.delete(guild.id);
    }
    return member;
  }
  state(guild) {
    const bot=this.client.user?.id;
    const member=this.member(guild);
    const saved=bot && this.read.get(bot,guild.id);
    const nickname=nickOf(member);
    const avatar=avatarOf(member);
    const displayName=nickname || this.client.user?.displayName || this.client.user?.username || '';
    const inheritName=!!saved?.inherit;
    const conversationName=inheritName && member?.id===bot && safeLabel(displayName) ? displayName : '';
    const revision=fingerprint([guild.id,bot,nickname,avatar,displayName,saved?.revision??'new']);
    return {member,saved,revision,displayName,conversationName,settings:{nickname,avatar:avatar?'custom':'default',inheritName}};
  }
  name(guildId) {
    const guild=this.client.guilds.cache.get(guildId);
    const bot=this.client.user?.id;
    if (!guild?.available || !bot || !this.read.get(bot,guild.id)?.inherit) return '';
    const member=this.member(guild);
    const name=nickOf(member) || this.client.user.displayName || this.client.user.username;
    return member?.id===bot && safeLabel(name) ? name : '';
  }
  page(guild) {
    const {member,revision,displayName,conversationName,settings}=this.state(guild);
    const lastResult=!member ? serverError : settings.inheritName && !conversationName ?
      'Choose a nickname without mentions, control characters or reserved symbols to use it in conversations.' : '';
    return {...schema(),revision,displayName,conversationName,settings,rows:[],lastResult};
  }
  async save({guildId,revision,settings}={}) {
    const guild=this.client.guilds.cache.get(guildId);
    const bot=this.client.user?.id;
    ensure(typeof guildId==='string' && /^\d{17,20}$/.test(guildId) && guild?.available && bot,serverError);
    ensure(!this.busy.has(guildId),'A profile update is already in progress on this server.');
    const current=this.state(guild);
    ensure(current.member?.id===bot,serverError);
    ensure(current.revision===revision,stale);
    ensure(settings && Object.keys(settings).sort().join(',')==='avatar,inheritName,nickname' &&
      typeof settings.inheritName==='boolean' && typeof settings.nickname==='string','Refresh and check the profile fields.');
    const nickname=settings.nickname.trim();
    const update={};
    if (nickname!==current.settings.nickname) {
      ensure(!nickname || safeLabel(nickname),'Use up to 32 characters without mentions, control characters or reserved symbols.');
      ensure(current.member.permissions.has(PermissionFlagsBits.ChangeNickname),'Allow Change Nickname for the bot on this server.');
      update.nick=nickname || null;
    }
    const display=nickname || this.client.user.displayName || this.client.user.username;
    if (settings.inheritName) ensure(safeLabel(display),'Choose a valid Discord name to use in conversations.');
    if (settings.avatar===null) {
      if (current.settings.avatar==='custom') update.avatar=null;
    } else if (settings.avatar!==current.settings.avatar) {
      update.avatar=png(settings.avatar);
    }
    this.busy.add(guildId);
    try {
      const remote=Object.keys(update).length>0;
      if (remote) {
        const before={nickname:current.member.nickname,avatar:current.member.avatar};
        let updated;
        try {
          updated=await guild.members.editMe({...update,reason:'Kiku Studio · Server profile'});
        } catch (error) {
          if (error?.status===403 || error?.code===50013) fail('Discord denied this change. Check the bot’s permissions on this server.');
          if (error?.status===429) fail('Discord is rate limiting profile edits. Wait and retry.');
          if (error?.status===400) fail('Discord rejected this profile. Check the nickname and image.');
          fail('Could not confirm the Discord profile change. Refresh before retrying.');
        }
        ensure(updated?.id===bot && this.client.user?.id===bot && this.client.guilds.cache.get(guildId)===guild && guild.available,
          'The Discord connection changed. Refresh the server profile.');
        this.pending.set(guildId,{guild,before,updated,expires:this.now()+30000});
        ensure((!Object.hasOwn(update,'nick') || nickOf(updated)===nickname) &&
          (!Object.hasOwn(update,'avatar') || !!avatarOf(updated)===!!update.avatar),
          'Discord returned a different server profile. Refresh to see the current values.');
      }
      if (!remote && settings.inheritName===current.settings.inheritName) return;
      let saved=false;
      try {
        saved=!!this.write.run(bot,guildId,Number(settings.inheritName),randomUUID(),current.saved?.revision??'new').changes;
      } catch { /* Never return a database error or the image payload to the bridge. */ }
      ensure(saved,remote ? 'Discord updated the profile. Refresh and save the conversation setting again.' : stale);
    } finally { this.busy.delete(guildId); }
  }
}

// Match literal names, including spaces, non-Latin letters and regex punctuation.
// Kiku remains an alias so a rename never makes existing commands unreachable.
export function voiceAddress(text,name='') {
  const line=String(text??'').trim();
  const names=[...new Set([name,'Kiku'].filter(Boolean))].sort((a,b)=>b.length-a.length);
  for (const label of names) {
    const literal=label.replace(/[.*+?^{}$()|[\]\\]/g,'\\$&');
    const match=new RegExp('^(?:(?:hey|hi|hallo|okay|ok)[, ]+)?'+literal+'(?:[\\s,.:!?-]+(.*)|$)','isu').exec(line);
    if (match) return match[1]?.trim() ?? '';
  }
  return undefined;
}
