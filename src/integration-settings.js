import { randomUUID } from 'node:crypto';
import { ChannelType } from 'discord.js';
import { ensure } from './store.js';

export const toggle = (key, label, help, value = false) => ({key, label, help, type:'toggle', default:value});
export const number = (key, label, help, value, min, max) => ({key, label, help, type:'number', default:value, min, max});
export const input = (key, label, help, value, maxLength, multiline = false) =>
  ({key, label, help, type:multiline ? 'multiline' : 'text', default:value, maxLength});
export const select = (key, label, help, options) => ({key, label, help, type:'select', default:options[0].id, options});
export const option = (id, label) => ({id, label});
export const channels = (guild, types = [ChannelType.GuildText, ChannelType.GuildVoice]) =>
  [...guild.channels.cache.values()].filter(c => types.includes(c.type)).map(c => option(c.id, c.name));
export const noPing = {parse: [], repliedUser: false};
export const words = text => String(text).normalize('NFKC').toLowerCase().replace(/[^\p{L}\p{M}\p{N}]+/gu, ' ').trim();
const fields = schema => schema.sections.flatMap(section => section.fields);
const isObject = value => value && typeof value === 'object' && !Array.isArray(value);
const idPattern = /^\d{17,20}$/;

// Rebuild settings from the server's own schema. No client-supplied defaults,
// role choices, dynamic property paths or delegated Discord commands.
function sanitize(schema, source, loading) {
  const clean = {};
  ensure(isObject(source), 'Expected a page of settings.');
  for (const field of fields(schema)) {
    const {key, type, min, max, maxLength, label} = field;
    const value = loading && !Object.hasOwn(source, key) ? field.default : source[key];
    if (type === 'toggle') ensure(typeof value === 'boolean', `Check ${label}.`);
    else if (type === 'number') ensure(Number.isSafeInteger(value) && value >= min && value <= max,
      `${label} must be a whole number between ${min} and ${max}.`);
    else if (type === 'select') {
      // Retain a deleted channel/role ID on load. Falling back to "any" would
      // widen permissions. Saving an enabled page requires a valid selection.
      ensure(typeof value === 'string' && (field.options.some(o => o.id === value) ||
        ((loading || source.enabled === false) && (schema.id === 'soundboard' && /^sound\d+$/.test(key)
          ? /^\d{1,20}$/.test(value) : idPattern.test(value)))), `Choose an available option for ${label}.`);
    } else {
      ensure(['text','multiline'].includes(type) && typeof value === 'string' &&
        [...value].length <= maxLength && !/[\u0000-\u0008\u000b\u000c\u000e-\u001f\p{Bidi_Control}]/u.test(value) &&
        (type === 'multiline' || !/[\r\n]/.test(value)), `Check ${label} (up to ${maxLength} characters).`);
    }
    clean[key] = typeof value === 'string' ? value.trim() : value;
  }
  ensure(loading || Object.keys(source).length === Object.keys(clean).length, 'Refresh the page before saving.');
  return Object.freeze(clean);
}

export class IntegrationSettings {
  constructor({client, store, pages, validate, rows, changed}) {
    Object.assign(this, {client, pages, validate, rows, changed});
    this.cache = new Map();
    this.results = new Map();
    store.db.exec(`CREATE TABLE IF NOT EXISTS integration_settings (
      guild_id TEXT NOT NULL, page TEXT NOT NULL, revision TEXT NOT NULL, body TEXT NOT NULL,
      PRIMARY KEY (guild_id, page))`);
    this.read = store.db.prepare('SELECT revision, body FROM integration_settings WHERE guild_id=? AND page=?');
    this.write = store.db.prepare(`INSERT INTO integration_settings(guild_id,page,revision,body) VALUES(?,?,?,?)
      ON CONFLICT(guild_id,page) DO UPDATE SET revision=excluded.revision,body=excluded.body
      WHERE integration_settings.revision=?`);
  }

  report(guildId, page, message) {
    this.results.set(guildId + ':' + page, String(message).replace(/\d{17,}/g, '…').slice(0, 250));
  }

  entry(guildId, page, schema) {
    const key = guildId + ':' + page;
    if (this.cache.has(key)) return this.cache.get(key);
    const guild = this.client.guilds.cache.get(guildId);
    if (!guild?.available) return null;
    schema ??= this.pages(guild).find(p => p.id === page);
    ensure(schema, 'Choose an integration page.');
    const saved = this.read.get(guildId, page);
    let settings;
    try { settings = sanitize(schema, saved ? JSON.parse(saved.body) : {}, true); }
    catch {
      settings = sanitize(schema, {}, true);
      this.report(guildId, page, 'Invalid saved settings. Defaults restored with the feature off.');
    }
    const value = {settings, revision:saved?.revision ?? 'new'};
    this.cache.set(key, value);
    return value;
  }

  get(guildId, page) {
    return this.entry(guildId, page)?.settings ?? Object.freeze({enabled:false});
  }

  save(body) {
    const {guildId, page, revision, settings} = body ?? {};
    const guild = this.client.guilds.cache.get(guildId);
    ensure(guild?.available && typeof guildId === 'string' && idPattern.test(guildId), 'Choose an available server.');
    const schema = this.pages(guild).find(p => p.id === page);
    ensure(schema, 'Choose an integration page.');
    const key = guildId + ':' + page;
    const prior = this.entry(guildId, page, schema);
    ensure(prior.revision === revision, 'Settings changed since this page was opened. Refresh and retry.');
    const value = sanitize(schema, settings, false);
    this.validate(page, value, guild);
    const next = randomUUID();
    if (!this.write.run(guildId, page, next, JSON.stringify(value), revision).changes) {
      this.cache.delete(key);
      throw new Error('Settings changed. Refresh and retry.');
    }
    this.cache.set(key, {revision:next, settings:value});
    this.results.delete(key);
    this.changed(guildId, page, prior.settings, value);
  }

  control({method, body}) {
    ensure(method === 'GET' || method === 'POST', 'Use GET or POST.');
    if (method === 'POST') this.save(body);
    const servers = [];
    for (const guild of this.client.guilds.cache.values()) {
      if (!guild.available) continue;
      const pages = this.pages(guild).map(schema => {
        const {id} = schema;
        const entry = this.entry(guild.id, id, schema);
        for (const field of fields(schema)) {
          if (field.type !== 'select' || field.options.some(o => o.id === entry.settings[field.key])) continue;
          field.options = [...field.options, option(entry.settings[field.key], 'Unavailable · choose again')];
        }
        let rows = [];
        try { rows = this.rows(guild.id, id)?.slice(0, 50) ?? []; }
        catch { this.report(guild.id, id, 'Could not load recent activity.'); }
        return {...schema, ...entry, rows, lastResult:this.results.get(guild.id + ':' + id) ?? ''};
      });
      servers.push({id:guild.id, name:guild.name, pages});
    }
    return {ok:true, servers};
  }
}
