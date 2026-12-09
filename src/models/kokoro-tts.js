// English female Kokoro voices, sharing one pinned Sherpa-ONNX 1.0 INT8 model.
// IDs match https://k2-fsa.github.io/sherpa/onnx/tts/pretrained_models/kokoro.html
const files = [
  {name:'model.int8.onnx',size:114202993,sha256:'75635ea3b85a32d00094dcdd61a258aba87c160f7c264c304a7b3ae9d734195e'},
  {name:'voices.bin',size:28200960,sha256:'1c5a5b983d3d50d8586d437a51f3faa2da7919ce76a013c081e65671a3447c29'},
  {name:'tokens.txt',size:687,sha256:'6ebb6bb288f20f3ae8d004d3c2ca27697da27c037d75e81a60e2a6a663f95425'},
  {name:'lexicon-us-en.txt',size:5956885,sha256:'7daaab53a181be9885b853a8582bf1838186317e5dadacbcef9c426d6fa0da14'},
];
const entry = (voice, sid) => ({
  id:`tts-kokoro-${voice}`,voiceId:`kokoro-${voice}`,sid,label:`Kokoro 82M · ${voice[0].toUpperCase()+voice.slice(1)}`,
  role:'tts',component:true,backend:'sherpa-onnx',repo:'csukuangfj/kokoro-int8-multi-lang-v1_0',
  revision:'57adb37fc0e8d4bd430cfc1b8f8c2294945b9af2',dir:'tts/kokoro-int8',files,
  quantization:'INT8',languages:['en'],pipelines:['cascade'],vramEstimateMb:0,license:'Apache-2.0',
  capabilities:{tts:true,voiceCloning:false,voiceDesign:false,streaming:false},
  support:{status:'experimental',reason:'CPU synthesis with female English preset; requires sherpa-onnx >= 2.0. Model-specific speed and quality have not been measured on this PC.'},
});
export const KOKORO_MODELS = [entry('heart',3),entry('bella',2),entry('nova',7)];
