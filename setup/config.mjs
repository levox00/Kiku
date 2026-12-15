import { readFileSync, existsSync } from 'node:fs';
import { parseEnv } from 'node:util';
import { resolve } from 'node:path';
import { sovOmniDialog } from '../src/models/sov-omni.js';
import { speechApiKeys } from '../src/models/api-tts.js';
export function cascadeOverrides(config, env = process.env) {
  const read = key => (env[key] ?? config[key] ?? '').trim();
  const url = read('HARU_DIALOG_URL');
  const overrides = {};
  if (url) {
    const target = URL.canParse(url) && new URL(url);
    if (!target || target.username || target.password ||
        !(target.protocol === 'https:' || (target.protocol === 'http:' &&
            ['localhost', '127.0.0.1', '[::1]'].includes(target.hostname))))
      throw new Error('Use HTTPS or local HTTP for HARU_DIALOG_URL.');
    overrides.HARU_DIALOG_URL = url;
    overrides.HARU_DIALOG_MODEL = read('HARU_DIALOG_MODEL');
    // Never mix an endpoint from one configuration with a key from the other.
    overrides.HARU_DIALOG_KEY = ((env.HARU_DIALOG_URL != null ? env : config).HARU_DIALOG_KEY ?? '').trim();
  }
  for (const key of ['HARU_ASR_MODEL', 'HARU_ASR_DEVICE']) if (read(key)) overrides[key] = read(key);
  return overrides;
}

export function loadConfig(root,{local=false}={}) {
  const file=resolve(root,'.env');
  if(!local && !existsSync(file)) throw new Error('Missing .env. Run INSTALL.cmd first.');
  const c=existsSync(file)?parseEnv(readFileSync(file,'utf8').replace(/^\uFEFF/,'')):{};
  // Keep the non-secret profile namespace when starting without Discord.
  const localBrainGuild=local && /^[1-9]\d{16,19}$/.test(c.DISCORD_GUILD_ID??'')?c.DISCORD_GUILD_ID:'';
  if(local){
    c.DISCORD_TOKEN=c.DISCORD_GUILD_ID=c.DISCORD_OPERATOR_IDS=c.BOT_ENTRY='';
  }else{
    if(!c.DISCORD_TOKEN?.trim() || /\s/.test(c.DISCORD_TOKEN) || c.DISCORD_TOKEN.includes('YOUR_')) throw new Error('Fill DISCORD_TOKEN in .env with your bot token.');
    if(!/^\d{17,20}$/.test(c.DISCORD_GUILD_ID??'')) throw new Error('Fill DISCORD_GUILD_ID in .env with the numeric server ID.');
  }
  const ids=(c.DISCORD_OPERATOR_IDS??'').split(',').map(s=>s.trim()).filter(Boolean);
  if(ids.some(id=>!/^\d{17,20}$/.test(id))) throw new Error('Invalid DISCORD_OPERATOR_IDS (comma-separated numeric user IDs).');
  const entry=resolve(root,c.BOT_ENTRY?.trim()||'setup/studio-host.mjs');
  if(!existsSync(entry)||! /\.(?:mjs|cjs|js)$/i.test(entry)) throw new Error('BOT_ENTRY is not an existing JavaScript file.');
  const voiceEndpoint = c.KIKU_VOICE_ENDPOINT?.trim().toLowerCase() || 'standard';
  if (!['standard','continuation','cohere'].includes(voiceEndpoint)) throw new Error('KIKU_VOICE_ENDPOINT must be standard, continuation or cohere.');
  const voiceSentence = c.KIKU_VOICE_SENTENCE?.trim().toLowerCase() || 'sentence';
  if (!['sentence','clause'].includes(voiceSentence)) throw new Error('KIKU_VOICE_SENTENCE must be sentence or clause.');
  const nerveDraft = c.KIKU_NERVE_DRAFT?.trim() || '1';
  if (!['0','1'].includes(nerveDraft)) throw new Error('KIKU_NERVE_DRAFT must be 0 or 1.');
  const nemotronDevice = c.KIKU_NEMOTRON_DEVICE?.trim().toLowerCase() || 'auto';
  if (!['auto','cpu','cuda'].includes(nemotronDevice)) throw new Error('KIKU_NEMOTRON_DEVICE must be auto, cpu or cuda.');
  const voiceDialogDraft = c.KIKU_VOICE_DIALOG_DRAFT?.trim() || '0';
  if (!['0','1'].includes(voiceDialogDraft)) throw new Error('KIKU_VOICE_DIALOG_DRAFT must be 0 or 1.');
  const voiceSavedClock = c.KIKU_VOICE_SAVED_CLOCK?.trim() || '0';
  if (!['0','1'].includes(voiceSavedClock)) throw new Error('KIKU_VOICE_SAVED_CLOCK must be 0 or 1.');
  const voiceDirectMemory = c.KIKU_VOICE_DIRECT_MEMORY?.trim() || '0';
  if (!['0','1'].includes(voiceDirectMemory)) throw new Error('KIKU_VOICE_DIRECT_MEMORY must be 0 or 1.');
  const dialogMtp = c.KIKU_DIALOG_MTP?.trim() || '0';
  if (!['0','1'].includes(dialogMtp)) throw new Error('KIKU_DIALOG_MTP must be 0 or 1.');
  const sovOmniUrl = (process.env.KIKU_SOV_OMNI_URL ?? c.KIKU_SOV_OMNI_URL)?.trim() || '';
  const sovOmniKey = (process.env.KIKU_SOV_OMNI_KEY ?? c.KIKU_SOV_OMNI_KEY)?.trim() || '';
  sovOmniDialog(sovOmniUrl, sovOmniKey);
  const discordOptions = {};
  for (const key of ['KIKU_DISCORD_PRESENCES','KIKU_DISCORD_CONTENT','KIKU_VISION_URL','KIKU_VISION_MODEL']) {
    const value = (process.env[key] ?? c[key] ?? '').trim();
    if (key.startsWith('KIKU_DISCORD_') && value && !['0','1'].includes(value)) throw new Error(key+' must be 0 or 1.');
    discordOptions[key] = value;
  }
  const overrides = cascadeOverrides(c);
  if (entry === resolve(root,'setup/studio-host.mjs')) {
    if (!local && (process.env.KIKU_RUST_BOT ?? c.KIKU_RUST_BOT)?.trim() === '1') overrides.KIKU_RUST_BOT='1';
    Object.assign(overrides,speechApiKeys(c));
    const key=(process.env.KIKU_9ROUTER_API_KEY??c.KIKU_9ROUTER_API_KEY??'').trim();
    if(key)overrides.KIKU_9ROUTER_API_KEY=key;
  }
  return {cascadeOverrides:overrides,nerveDraft,nemotronDevice,discordOptions,sovOmniUrl,sovOmniKey,token:c.DISCORD_TOKEN,guild:c.DISCORD_GUILD_ID,localBrainGuild,operators:ids,hf:c.HF_TOKEN?.trim()||'',entry,voiceEndpoint,voiceSentence,voiceDialogDraft,voiceSavedClock,voiceDirectMemory,dialogMtp};
}
export function loadTools(root){
  const path=resolve(root,'setup/tools.json');
  if(!existsSync(path))throw new Error('Run INSTALL.cmd first.');
  const t=JSON.parse(readFileSync(path,'utf8').replace(/^\uFEFF/,''));
  for(const key of ['node','ffmpeg','ffprobe'])if(typeof t[key]!=='string'||!existsSync(t[key]))throw new Error(`Missing ${key}. Rerun INSTALL.cmd.`);
  // Python is optional: only the haru-torch backend needs it.
  if(typeof t.python!=='string'||!existsSync(t.python))t.python='';
  return t;
}
export function safeEnv(source=process.env) {
  // Only runtime/system variables. Do not pass unrelated secrets, tokens or npm credentials.
  const allow=/^(path|systemroot|windir|comspec|pathext|programfiles(?:\(x86\))?|programdata|commonprogramfiles(?:\(x86\))?|userprofile|home|homedrive|homepath|appdata|localappdata|temp|tmp|username|number_of_processors|processor_architecture|lang|lc_.*|cuda_visible_devices|cuda_path|ssl_cert_file|ssl_cert_dir|https?_proxy|no_proxy|all_proxy)$/i;
  return Object.fromEntries(Object.entries(source).filter(([k,v])=>allow.test(k)&&typeof v==='string'));
}
