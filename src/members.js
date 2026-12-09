// Cross-guild member search for the control UI. Uses the cached member
// collections first and only asks Discord for more when a guild's cache is
// incomplete. One failing guild (missing intent, rate limit) never fails the
// whole search: whatever was cached is returned.
const SNOWFLAKE = /^\d{17,20}$/;
const rankOf = (row, q) => {
  const needle = q.toLowerCase();
  if (row.id === q) return 0;
  if (row.username.toLowerCase().startsWith(needle) || row.displayName.toLowerCase().startsWith(needle)) return 1;
  return 2;
};
const entry = (member, guild) => {
  const user = member?.user ?? {};
  const id = String(member?.id ?? user.id ?? '');
  if (!id) return null;
  const username = String(user.username ?? '');
  const displayName = String(member?.displayName ?? user.globalName ?? username);
  return { id, username, displayName, guildId: String(guild?.id ?? ''), guildName: String(guild?.name ?? '') };
};
const matches = (row, q) => row.id === q || row.username.toLowerCase().includes(q.toLowerCase()) || row.displayName.toLowerCase().includes(q.toLowerCase());

export async function searchMembers(client, query, { limit = 20 } = {}) {
  const q = String(query ?? '').trim();
  if (!q) return [];
  const cap = Math.max(1, Math.min(20, Number(limit) || 20));
  const guilds = [...(client?.guilds?.cache?.values?.() ?? [])];
  const rows = new Map();
  const collect = (member, guild) => {
    const row = entry(member, guild);
    if (!row || !matches(row, q)) return;
    const key = row.guildId + ':' + row.id;
    if (!rows.has(key)) rows.set(key, row);
  };
  for (const guild of guilds) for (const member of guild?.members?.cache?.values?.() ?? []) collect(member, guild);
  // Fetch only guilds whose cache cannot answer completely.
  for (const guild of guilds) {
    if (rows.size >= cap) break;
    const cached = guild?.members?.cache?.size ?? 0;
    const total = Number(guild?.memberCount ?? cached);
    if (cached >= total && cached > 0) continue;
    if (typeof guild?.members?.fetch !== 'function') continue;
    try {
      const fetched = SNOWFLAKE.test(q)
        ? await guild.members.fetch(q)
        : await guild.members.fetch({ query: q, limit: cap });
      const list = fetched?.values ? [...fetched.values()] : [fetched];
      for (const member of list) if (member) collect(member, guild);
    } catch { /* missing intent or rate limit: keep the cached results */ }
  }
  return [...rows.values()]
    .sort((a, b) => rankOf(a, q) - rankOf(b, q) || a.displayName.localeCompare(b.displayName) || a.guildName.localeCompare(b.guildName))
    .slice(0, cap);
}
