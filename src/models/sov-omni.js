// Published Hugging Face snapshot. Weight shards use upstream SHA-256 digests.
export const SOV_OMNI = {
  id: 'sov-omni-1-mini', label: 'Salesforce SOV-Omni-1-Mini', short: 'SOV-Omni-1-Mini',
  backend: 'vLLM (external)', repo: 'salesforce-sovereign-intelligence/SOV-Omni-1-Mini',
  revision: '7afe5258479f60e3a1f00d44070fd8ced82f3bb4', dir: 'external/sov-omni-1-mini',
  quantization: 'BF16', languages: ['en'], license: 'Apache-2.0', pipelines: [],
  capabilities: { audioInput: true, textOutput: true, toolCalling: true, fullDuplex: false },
  support: {
    status: 'download-only',
    reason: '62.8 GB download · English audio to text or tools\nExternal vLLM + TTS · 80 GB reference GPU\nApache-2.0',
  },
  files: [
    { name: 'README.md', size: 13568, sha256: '72add8468e43f99c20ccbb63d63e7eabd4d5fed7ff805506378f3e1440c49e79' },
    { name: 'chat_template.jinja', size: 18746, sha256: 'd0a0830cb7d21c95697edd5ebe6e9ced94deb5adc6f538320d7530128e40bf62' },
    { name: 'config.json', size: 5486, sha256: '4d22e894204b757e4648046f36000eab7a1b37d259f1553d638fba1c94167996' },
    { name: 'generation_config.json', size: 204, sha256: 'b3b67b69c99550f50f7c2493f94eb9a5edb8c83bb7d90f1c059b8a742c7f9166' },
    { name: 'model-00001-of-00014.safetensors', size: 4660930898, sha256: '10199c44c924e736223f637ffd5de25911c986128ad2fcf85ef69b33d922088e' },
    { name: 'model-00002-of-00014.safetensors', size: 4789589938, sha256: '5408457ed8e2d2e374f828537b239e85070b78b8db8e136ee2ece72fac482c50' },
    { name: 'model-00003-of-00014.safetensors', size: 4822598820, sha256: 'fc07a84646d2ea15f6a45f1b8d7c53e39c52e988ee762df6aba3a24b7d7b66c1' },
    { name: 'model-00004-of-00014.safetensors', size: 4789556658, sha256: 'cdfd8fad2b7c55cdfcda6a855403e9128c0e13e9e661fbdedae6b393179ff3cc' },
    { name: 'model-00005-of-00014.safetensors', size: 4789556642, sha256: '5b923b423a242162f7d1ae7a1d140000dd442ee08a756be93b483fa3120abc5c' },
    { name: 'model-00006-of-00014.safetensors', size: 4789589962, sha256: 'fc9cdb0e27468e3da95bd214308921be65fd504f90d32121a47db8004b986a79' },
    { name: 'model-00007-of-00014.safetensors', size: 4822555276, sha256: '71cd6d436282cbf4c4952c7c6c2d3bf4b14649bf43a08478cb9ece7ef72a4821' },
    { name: 'model-00008-of-00014.safetensors', size: 4789556658, sha256: '8478cf668b2e4a6adf81da6243ee13ca4229b0e7c10059182f017c4761c476c3' },
    { name: 'model-00009-of-00014.safetensors', size: 4789556658, sha256: '328245bf50dce904b3e5b95f83235f91dfa1934f8f4d47f0667647b3bd3957a9' },
    { name: 'model-00010-of-00014.safetensors', size: 4789589938, sha256: 'b807d38cb8ab8ce04e1f8c5458da7838683047576ff3f67d283c80dd1d0293d4' },
    { name: 'model-00011-of-00014.safetensors', size: 4778656296, sha256: 'acebe4f0c1871e7649dac2d8abb143c9af2b66cf8ee21319325765d02ac452dd' },
    { name: 'model-00012-of-00014.safetensors', size: 4822793872, sha256: '14ce25fe60ccd93ee36b73b53a4e16cf7ad0e2729d3c827d7c6c3cd356ca2fd1' },
    { name: 'model-00013-of-00014.safetensors', size: 4734604744, sha256: 'f1a274b1481838206b582ca5999bd55d8d94bdfe6a57bcb3ae0422f8b70844d7' },
    { name: 'model-00014-of-00014.safetensors', size: 605588160, sha256: '2d3318256db74a329f93b954a3ffaf96591a97d6427e801aeeb90e37a0a72c99' },
    { name: 'model.safetensors.index.json', size: 123329, sha256: 'da63473c537686440c04454a246e1399e68bcc0ad6ed082cf5766741b7b790db' },
    { name: 'preprocessor_config.json', size: 340, sha256: '7ccc62c6f2765af1f3b46c00c9b5894426835a05021c8b9c01eecb6dfb542711' },
    { name: 'processor_config.json', size: 301, sha256: 'ec546be46d523c8f5bfa074e0b4aea8d9e0021da90af8891271f9462cd461f9b' },
    { name: 'router/README.md', size: 552, sha256: '48e7eba80665d4033b14f204f54d3be71291952740940efddc92a7cf97c33577' },
    { name: 'router/config.json', size: 481, sha256: 'da293df7127a0464cfc0b61996f4f80e1f732af8a726bb1748601c25a94278e8' },
    { name: 'router/head.safetensors', size: 3292, sha256: 'f950bdfdadcd743c2b2ab9bb5884e1e30113169a740dc8d4161c54ed4b1dfb79' },
    { name: 'tokenizer.json', size: 32169626, sha256: 'cc8d3a0ce36466ccc1278bf987df5f71db1719b9ca6b4118264f45cb627bfe0f' },
    { name: 'tokenizer_config.json', size: 22883, sha256: '8058ca325034abd8ef5e0e1e8e0f83ab906f41cf865ac173977a9216c36413f2' },
    { name: 'ultravox_config.py', size: 2953, sha256: 'ad11f99bd0e095f8e588edc4d1dd762831d2021a54d22123d85f2caf72bb359e' },
    { name: 'ultravox_modeling.py', size: 9402, sha256: '3d46ba8ed581192f6cc2b6f40c2613568d6181b0b617be188c70d581ec3f48a8' },
    { name: 'ultravox_processing.py', size: 13930, sha256: '0857d552868f59fb9c90d65e168766d620028a40e60c6bb74710d026227644e7' },
  ],
};

export function sovOmniDialog(value, apiKey = '') {
  if (!value) return null;
  let url;
  try { url = new URL(value); } catch {}
  if (!url || !['http:', 'https:'].includes(url.protocol) ||
      !['localhost', '127.0.0.1', '[::1]'].includes(url.hostname) ||
      url.username || url.password || url.pathname !== '/' || url.search || url.hash) {
    throw new Error('KIKU_SOV_OMNI_URL must be a loopback vLLM origin, for example http://127.0.0.1:8000.');
  }
  return {
    url: new URL('/v1/chat/completions', url).href,
    modelsUrl: new URL('/v1/models', url).href,
    model: SOV_OMNI.repo, apiKey, audioInput: true, temperature: 0, chatTemplateKwargs: null,
  };
}
