// Pinned official Chatterbox Turbo artifacts; reference recording selects voice.
export const CHATTERBOX_TURBO = {
  id:'tts-chatterbox-turbo',voiceId:'chatterbox-turbo',label:'Chatterbox Turbo 350M',
  role:'tts',component:true,backend:'chatterbox',repo:'ResembleAI/chatterbox-turbo',
  revision:'749d1c1a46eb10492095d68fbcf55691ccf137cd',dir:'tts/chatterbox-turbo',
  quantization:'safetensors',languages:['en'],pipelines:['cascade'],vramEstimateMb:4096,license:'MIT',
  capabilities:{tts:true,voiceCloning:true,voiceDesign:false,streaming:false},
  files:[
    {name:'ve.safetensors',size:5695784,sha256:'f0921cab452fa278bc25cd23ffd59d36f816d7dc5181dd1bef9751a7fb61f63c'},
    {name:'t3_turbo_v1.safetensors',size:1915480052,sha256:'fcf1f8c1d651bb7e3acd69ee5be269b4ac10c02980b7708213d598bc9f7cdf87'},
    {name:'s3gen_meanflow.safetensors',size:1064875036,sha256:'d65cb687a2ed581ee6cc297e919ffefa63386944f42364ae13b78a594945514f'},
    {name:'added_tokens.json',size:418,sha256:'72e4ab6acb0d9309ac3df4b526ae5fd80a2da5bc5ab7bb02d85096a374f69193'},
    {name:'merges.txt',size:456318,sha256:'1ce1664773c50f3e0cc8842619a93edc4624525b728b188a9e0be33b7726adc5'},
    {name:'special_tokens_map.json',size:470,sha256:'92ba8063bf40aa163eadebbfe0de07c2aebe44cf0d4a9e8726580b0781fd2640'},
    {name:'tokenizer_config.json',size:3878,sha256:'bca16a2ac1ddbd78b8d6228f0031884cc74b6ea54b967d6f6d2ebae9ccde23e6'},
    {name:'vocab.json',size:999186,sha256:'f6bd25a65e4e63ca31360e9fb11c7e4f9a391a78385d640acd814092dd6eee4f'},
  ],
  support:{status:'experimental',reason:'Official Python Turbo runtime; female English reference recording over 5 seconds required. Install its separate runtime first. Actual quality, latency and VRAM are unverified.'},
};
