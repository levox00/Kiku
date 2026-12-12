// Only resolve guild members from the current authorized Brain snapshot.
// Never pass a URL from a node, a model or the desktop to fetch().
const MAX_PNG = 192 * 1024;
const TTL = 10 * 60_000;
const LIMIT = 128;

async function png(url, download) {
  const target = new URL(url);
  if (target.origin !== 'https://cdn.discordapp.com' || !/^\/(?:avatars|guilds|embed\/avatars)\/.+\.png$/.test(target.pathname)) return null;
  const response = await download(target, {redirect:'error', signal:AbortSignal.timeout(3500)});
  if (!response.ok || response.headers.get('content-type')?.split(';')[0] !== 'image/png' ||
      Number(response.headers.get('content-length')) > MAX_PNG) {
    await response.body?.cancel();
    return null;
  }
  const chunks = [];
  let length = 0;
  for await (const chunk of response.body) {
    length += chunk.length;
    if (length > MAX_PNG) return null;
    chunks.push(chunk);
  }
  const bytes = Buffer.concat(chunks);
  if (bytes.length < 24 || bytes.readUInt32BE(0) !== 0x89504e47 ||
      bytes.readUInt32BE(16) > 512 || bytes.readUInt32BE(20) > 512) return null;
  return bytes.toString('hex');
}

export function discordAvatars(client, download = fetch) {
  const cache = new Map(), pending = new Map();
  return async (guildId, userId) => {
    const guild = client.guilds.cache.get(guildId);
    if (!guild?.available) return null;
    const key = guildId + ':' + userId;
    const hit = cache.get(key);
    if (hit && hit.until > Date.now()) return hit.image;
    if (pending.has(key)) return pending.get(key);
    if (pending.size >= 8) return null;
    const load = async () => {
      // Refresh individual members only. No guild member enumeration or privileged intent.
      const member = await guild.members.fetch({user:userId, force:true, cache:false});
      if (member?.id !== userId) return null;
      const url = member.displayAvatarURL({extension:'png', size:128, forceStatic:true});
      return png(url, download);
    };
    const job = load().catch(() => null).then(image => {
      cache.delete(key);
      if (cache.size >= LIMIT) cache.delete(cache.keys().next().value);
      cache.set(key, {image, until:Date.now() + (image ? TTL : 60_000)});
      return image;
    }).finally(() => pending.delete(key));
    pending.set(key, job);
    return job;
  };
}
