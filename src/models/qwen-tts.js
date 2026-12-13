// Official Qwen Base checkpoints, pinned to published immutable revisions.
const common = [
  {name:'config.json',size:4494}, {name:'generation_config.json',size:245},
  {name:'merges.txt',size:1671839}, {name:'preprocessor_config.json',size:127},
  {name:'speech_tokenizer/config.json',size:2336}, {name:'speech_tokenizer/configuration.json',size:76},
  {name:'speech_tokenizer/model.safetensors',size:682293092,sha256:'836b7b357f5ea43e889936a3709af68dfe3751881acefe4ecf0dbd30ba571258'},
  {name:'speech_tokenizer/preprocessor_config.json',size:234}, {name:'tokenizer_config.json',size:7344}, {name:'vocab.json',size:2776833},
];
// Languages supported by the upstream models that are exposed by Kiku's
// current language selector. Italian is not yet a selectable app language.
const languages = ['de','en','es','fr','ja','ko','pt','ru','zh'];
const entry = (id, model, revision, size, sha256) => ({
  id, voiceId:id.replace('tts-',''), label:`Qwen3-TTS ${model} Base`, role:'tts', component:true,
  backend:'qwen-tts', repo:`Qwen/Qwen3-TTS-12Hz-${model}-Base`, dir:`tts/Qwen3-TTS-12Hz-${model}-Base`, revision,
  quantization:'bf16', languages, pipelines:['cascade'], vramEstimateMb:model==='0.6B'?3072:5120,
  capabilities:{tts:true,voiceCloning:true,streaming:false},
  files:[...common,{name:'model.safetensors',size,sha256}],
  support:{status:'experimental',reason:'Official Qwen3-TTS Base runtime. Reference audio and transcript required. Generates one sentence at a time. Runtime and measured VRAM/latency depend on the machine.'},
});
export const QWEN_TTS_MODELS = [
  entry('tts-qwen-0.6b','0.6B','5d83992436eae1d760afd27aff78a71d676296fc',1829344272,'180b3b10eb1c9f1b4db7806d5475bae3071c0243c299d49926bab1da3b6946f6'),
  entry('tts-qwen-1.7b','1.7B','fd4b254389122332181a7c3db7f27e918eec64e3',3857413744,'38fc7fc51c5e776e840414b6fd443962e9411b9654888fd7913e4da643cb857c'),
  { id:'tts-qwen-design', voiceId:'qwen-design', label:'Qwen3-TTS 1.7B VoiceDesign', role:'tts', component:true,
    backend:'qwen-tts', repo:'Qwen/Qwen3-TTS-12Hz-1.7B-VoiceDesign', dir:'tts/Qwen3-TTS-12Hz-1.7B-VoiceDesign',
    revision:'5ecdb67327fd37bb2e042aab12ff7391903235d3', quantization:'bf16', languages, pipelines:['cascade'], vramEstimateMb:5120,
    design:true, capabilities:{tts:true,voiceCloning:false,voiceDesign:true,streaming:false},
    files:[...common.map(f=>f.name==='config.json'?{name:'config.json',size:4421}:f),{name:'model.safetensors',size:3833402552,sha256:'391e8db219f292c515297cdceeb43e4eae67cdde35fa57e79a6a8a532fca0522'}],
    support:{status:'experimental',reason:'Official VoiceDesign model uses a text description; sentence-level synthesis.'} },
];
