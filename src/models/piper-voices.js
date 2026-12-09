// Female, single-speaker English voices for the existing Piper runtime.
// Metadata and checksums are pinned to a specific upstream revision. The
// upstream model cards describe each dataset's own license.
const revision = '7e394cbe8861b97c4b4bccbae60f2ce57dcd916f';
const voice = (id, label, base, remoteDir, modelSize, modelHash, configSize, configHash, license) => ({
  id:`tts-piper-${id}`, voiceId:`piper-${id}`, label, role:'tts', component:true,
  backend:'piper', repo:'rhasspy/piper-voices', revision, dir:`tts/piper-${id}`,
  quantization:'ONNX', languages:['en'], pipelines:['cascade'], vramEstimateMb:0,
  capabilities:{tts:true,voiceCloning:false,streaming:true}, license,
  detail:'English · Piper · female',
  files:[
    {name:`${base}.onnx`,remote:`${remoteDir}/${base}.onnx`,size:modelSize,sha256:modelHash},
    {name:`${base}.onnx.json`,remote:`${remoteDir}/${base}.onnx.json`,size:configSize,sha256:configHash},
  ],
  support:{status:'supported',reason:`English female Piper voice. Dataset license: ${license}.`},
});

export const PIPER_VOICES = [
  voice('kristin','Kristin (Piper)','en_US-kristin-medium','en/en_US/kristin/medium',63531379,'5849957f929cbf720c258f8458692d6103fff2f0e3d3b19c8259474bb06a18d4',4968,'5681426d4aead22195de70531eeeeddb46493cfaffc5764b2ea3db73428b651c','Public domain'),
  voice('lj','LJ Speech (Piper)','en_US-ljspeech-medium','en/en_US/ljspeech/medium',63531379,'6f52a751e2349abe7a76735eb09dc1875298c77ea2342ffd2fef79ff81b87f22',4972,'141d612cc0a95ed7efc1ca936b845c2364967f2e9217c5dbfcf69fc4d6c65860','Public domain'),
  voice('southern','Southern English (Piper)','en_GB-southern_english_female-low','en/en_GB/southern_english_female/low',63104526,'f2f37aed1b3a093476f719d1379ba0c0b1b1cf6f1ef99288e2ebf502971a07c3',4189,'a1af43310f8756161506e849a2863d342a98b0853af9e2437581d39e9922d0e5','CC BY-SA 4.0'),
];
