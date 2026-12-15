const asr=(id,label,name,repo,revision,file,size,sha256,quantization='Q8_0')=>({id,label,short:label,role:'asr',component:true,backend:'speech.cpp',speechName:name,repo,revision,dir:`asr/${id}`,files:[{name:file,size,sha256}],quantization,languages:['en','de'],pipelines:['cascade','semi-full-duplex'],vramEstimateMb:0,capabilities:{asr:true,streaming:false},support:{status:'experimental',reason:'CPU VAD/segmented transcription; live latency must be measured.'}});
export const ASR_MODELS=[
 {
  id:'asr-nemotron35-stream',label:'Nemotron 3.5 ASR Streaming 0.6B · native',short:'Nemotron 3.5 native',
  role:'asr',component:true,backend:'nemotron-stream',repo:'nvidia/nemotron-3.5-asr-streaming-0.6b',
  revision:'ea30d66debe3740a08b573244286791d423d6b3e',dir:'asr/asr-nemotron35-stream',
  quantization:'FP32 / BF16',languages:['en','de'],pipelines:['cascade','semi-full-duplex'],
  vramEstimateMb:1800,license:'OpenMDW-1.1',capabilities:{asr:true,streaming:true},
  support:{status:'experimental',reason:'One live speaker. Requires setup/install-nemotron.ps1. CUDA BF16 or CPU FP32.'},
  files:[
   {name:'model.safetensors',size:2552062944,sha256:'9eebdd6590289cb3030f310858f3df93256600a800a3e8200c5993d5f967e174'},
   {name:'config.json',size:1376,sha256:'62d186fd91f518e00e7867500f1f5819225e8ee95ea3e21b546514bf2048e845'},
   {name:'generation_config.json',size:193,sha256:'993e5d4cb74a6fe9d6e7084a76b3313c1446740679be4676570c23b664fdc07e'},
   {name:'processor_config.json',size:2519,sha256:'ec47870f1091ea4f25539208387b45b902c92d0e3f997a30061ef88f73437ab0'},
   {name:'tokenizer.json',size:752051,sha256:'3f3d481deb073b64c2082e8c7860d487a3a62774bf4e9e4faac83007e181f246'},
   {name:'tokenizer_config.json',size:881,sha256:'5c641c5b3f50702a60082690d27c1ce7fcb5a92c4a624793bcae0f21eda3d6e0'},
  ],
 },
 {
  id:'asr-parakeet-redux',label:'Parakeet Redux 0.6B 1.58-bit',short:'Parakeet Redux',role:'asr',component:true,
  backend:'transcribe.cpp',repo:'Nairod785/parakeet-redux-gguf',revision:'87cbc354ce32bc9fe144b5b7bcdd9c68538907a9',
  dir:'asr/asr-parakeet-redux',quantization:'TQ1_G128 + Q8_0',
  files:[{name:'parakeet-redux-0.6b-TQ1_Q8_0.gguf',size:159121504,sha256:'74f43ba852479e86e29df92cdbc89aa8215c7e8070f711be424ff466415b6184'}],
  languages:['en','de'],pipelines:['cascade','semi-full-duplex'],vramEstimateMb:0,license:'CC-BY-4.0',
  capabilities:{asr:true,streaming:false},
  support:{status:'experimental',reason:'Runs in Kiku via the separate transcribe.cpp Redux CPU worker. Fixed segments; not native streaming.'},
 },
 asr('asr-parakeet-v3','Parakeet TDT 0.6B v3 · Q8_0','parakeet-tdt-0.6b-v3:q8_0','sakasegawa/parakeet-tdt-0.6b-v3-GGUF','b7ed82dbfba6e63da0ef9cf5104f5fc67da44414','parakeet-tdt-0.6B-v3-Q8_0.gguf',668107680,'7e61f3f5bb8db536ae649a541eb23349833d3d62565aff1da5bcd7c4f163639a'),
 asr('asr-parakeet-v3-f16','Parakeet TDT 0.6B v3 · F16','parakeet-tdt-0.6b-v3','sakasegawa/parakeet-tdt-0.6b-v3-GGUF','b7ed82dbfba6e63da0ef9cf5104f5fc67da44414','parakeet-tdt-0.6B-v3-F16.gguf',1255370688,'7b74de31ac48427934104f0d074613f8d759d7d108777c114476346789d94426','F16'),
 asr('asr-nemotron35','Nemotron 3.5 ASR Streaming 0.6B','nemotron-3.5-asr-streaming-0.6b:q8_0','sakasegawa/nemotron-3.5-asr-streaming-0.6b-GGUF','5f72d56237241c7618d141509aafc0aa7f041c73','nemotron-3.5-asr-streaming-0.6B-Q8_0.gguf',680722912,'31e92a211b3e7a2f13f050008472e756f15985fb2285adf6515b5d8b5c72a389'),
 asr('asr-qwen3-0.6b','Qwen3-ASR 0.6B','qwen3-asr-0.6b:q8_0','sakasegawa/Qwen3-ASR-0.6B-GGUF','e6744a19008a6296a361d58868077101e85d210b','Qwen3-ASR-0.6B-Q8_0.gguf',841502336,'416e10c15b4a3d9002bd337d18fc450233fdf68502b6e10d1379d2789838afd0'),
 asr('asr-qwen3-1.7b','Qwen3-ASR 1.7B','qwen3-asr-1.7b:q8_0','sakasegawa/Qwen3-ASR-1.7B-GGUF','0403ffb5f8dd48f1e8b8dfc21544a9f4ae98dee5','Qwen3-ASR-1.7B-Q8_0.gguf',2176109216,'5f219b78a1d9c3b9e97da27708b36f8a0bc1bfc1650b541c0a6dbaf87c9a62d0'),
];
