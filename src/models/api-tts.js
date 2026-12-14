// Provider credentials and destinations stay in the host. The private desktop
// bridge only needs model choices, voice IDs and whether each key is present.
const providers = [
  {
    id:'api-fish', label:'Fish Audio', key:'KIKU_FISH_API_KEY',
    models:['s2-pro', 'drama-3', 's2.1-pro', 's3-pro', 's3-pro-free'],
    request({model,voice}, key, text) {
      return {
        url:'https://api.fish.audio/v1/tts',
        headers:{authorization:'Bearer '+key, model},
        body:{text, reference_id:voice, format:'pcm', sample_rate:24000},
      };
    },
  },
  {
    id:'api-elevenlabs', label:'ElevenLabs', key:'KIKU_ELEVENLABS_API_KEY',
    models:['eleven_flash_v2_5', 'eleven_multilingual_v2', 'eleven_turbo_v2_5'],
    request({model,voice}, key, text) {
      return {
        url:'https://api.elevenlabs.io/v1/text-to-speech/'+encodeURIComponent(voice)+'/stream?output_format=pcm_24000',
        headers:{'xi-api-key':key}, body:{text, model_id:model},
      };
    },
  },
];

export const speechKeyNames = Object.freeze(Object.fromEntries(providers.map(p => [p.id, p.key])));

export function speechApiKeys(config, env = process.env) {
  const keys = {};
  for (const {key} of providers) {
    const value = (env[key] ?? config[key] ?? '').trim();
    if (value) keys[key] = value;
  }
  return keys;
}

export const isApiVoice = id => providers.some(p => p.id === id);
export const apiVoiceLanguages = Object.freeze(['en','de']);

class SpeechError extends Error {}

function providerError(status) {
  if (status === 401 || status === 403) return 'Check the API key and account permissions.';
  if (status === 402 || status === 429) return 'Check your quota and rate limits.';
  if ([400,404,422].includes(status)) return 'Check the voice ID and model.';
  return 'The speech service is unavailable.';
}

// Keep whole samples across arbitrary HTTP chunks and bound playback buffering.
// Both endpoints are requested as mono signed PCM16 at 24 kHz (960 B / 20 ms).
async function* pcmFrames(response, signal) {
  const mime = response.headers.get('content-type')?.split(';')[0].trim().toLowerCase();
  if (!response.body || !['application/octet-stream','audio/pcm','audio/x-pcm','audio/raw','audio/l16'].includes(mime))
    throw new SpeechError('The provider did not return PCM audio.');
  let total = 0, pending = Buffer.alloc(0);
  for await (const chunk of response.body) {
    signal.throwIfAborted();
    total += chunk.byteLength;
    if (total > 24000 * 2 * 120) throw new SpeechError('Speech output exceeded two minutes.');
    let data = pending.length ? Buffer.concat([pending,chunk]) : Buffer.from(chunk);
    if (data.length === total && total >= 4 && /^(RIFF|OggS|ID3|fLaC)/.test(data.toString('latin1',0,4)))
      throw new SpeechError('The provider returned an unsupported audio format.');
    while (data.length >= 960) {
      signal.throwIfAborted();
      yield data.subarray(0,960);
      data = data.subarray(960);
    }
    pending = data;
  }
  signal.throwIfAborted();
  if (!total || total % 2) throw new SpeechError('The provider returned empty or incomplete audio.');
  if (pending.length) yield pending;
}

export class SpeechApis {
  #keys;
  #fetch;
  #active = new Set();
  constructor(keys, fetchImpl = globalThis.fetch) {
    this.#keys = speechApiKeys(keys, {});
    this.#fetch = fetchImpl;
  }
  profile(id, settings) {
    const p = providers.find(p => p.id === id);
    const voice = typeof settings?.voice === 'string' ? settings.voice.trim() : '';
    if (!p?.models.includes(settings?.model)) throw new Error('Choose a supported speech API model.');
    if (!/^[a-zA-Z0-9_-]{1,40}$/.test(voice) || /^sk[_-]/i.test(voice) || Object.values(this.#keys).includes(voice))
      throw new Error('Enter a provider voice ID. Enter keys in Settings → API keys.');
    return {model:settings.model, voice};
  }
  issue(id, settings) {
    const p = providers.find(p => p.id === id);
    if (!p) return 'Unknown speech API.';
    if (!this.#keys[p.key]) return 'Add your key in Settings → API keys ('+p.key+').';
    try { this.profile(id, settings); } catch (error) { return error.message; }
    return '';
  }
  views(profiles) {
    return providers.map(p => {
      let saved;
      try { saved = this.profile(p.id, profiles?.[p.id]); } catch { /* no valid voice yet */ }
      return {
        id:p.id, label:p.label+' API', reference:false, languages:apiVoiceLanguages,
        detail:(saved?.model ?? p.models[0])+' · Online · English and German',
        api:{models:p.models.slice(),model:saved?.model ?? p.models[0],voice:saved?.voice ?? '',
          keyName:p.key,configured:!!this.#keys[p.key]},
      };
    });
  }
  replaceKey(id, value) {
    if (!isApiVoice(id)) throw new Error('Unknown speech provider.');
    const key = speechKeyNames[id];
    if (value) this.#keys[key] = value;
    else delete this.#keys[key];
  }
  abort() {
    for (const controller of this.#active) controller.abort();
  }
  async *synthesize(id, settings, text, signal) {
    if (signal?.aborted || !text?.trim()) return;
    const issue = this.issue(id, settings);
    if (issue) throw new Error(issue);
    const provider = providers.find(p => p.id === id);
    const {url,headers,body} = provider.request(this.profile(id,settings), this.#keys[provider.key], text);
    const controller = new AbortController();
    const timeout = AbortSignal.timeout(60000);
    const request = AbortSignal.any([controller.signal, timeout, ...(signal ? [signal] : [])]);
    this.#active.add(controller);
    try {
      const response = await this.#fetch(url, {
        method:'POST', redirect:'error', signal:request,
        headers:{'content-type':'application/json',...headers}, body:JSON.stringify(body),
      });
      request.throwIfAborted();
      if (!response.ok) throw new SpeechError('HTTP '+response.status+'. '+providerError(response.status));
      yield* pcmFrames(response, request);
    } catch (error) {
      if (signal?.aborted || controller.signal.aborted) return;
      // Fetch errors and provider error bodies may echo the text, URL or key.
      const message = timeout.aborted ? 'Speech timed out.' :
        error instanceof SpeechError ? error.message : 'Speech connection failed.';
      throw new Error(provider.label+' · '+message);
    } finally {
      controller.abort();
      this.#active.delete(controller);
    }
  }
}
