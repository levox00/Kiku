import moeFamilies from './moe.json' with {type:'json'};
import lfm3 from './lfm3.json' with {type:'json'};
import compactFamilies from './compact.json' with {type:'json'};
import reviews from './conversation-ratings.json' with {type:'json'};

const textModel=(id,label,role,repo,revision,name,size,sha256,vramEstimateMb)=>({id,label,short:label,role,component:true,backend:'llama.cpp',repo,revision,dir:`text/${id}`,files:[{name,size,sha256}],quantization:name.match(/Q(?:4_K_M|6_K|8_0)/)?.[0]??'',license:repo.includes('gemma-3')?'Gemma':'Apache-2.0',languages:['en','de'],pipelines:['cascade'],vramEstimateMb,capabilities:{text:true},support:{status:'experimental',reason:'Local llama.cpp server; model-specific compatibility, speed and VRAM must be tested.'}});
// One independent directory per edition. Some publishers use identical filenames.
const dialogEditions=[...moeFamilies,lfm3,...compactFamilies].flatMap(({family,title,license,experts,variants})=>
  variants.map(({edition,quantization,repo,revision,name,size,sha256,id:existingId,vramEstimateMb,manualSelection=true})=>{
    // Keep saved selections and installed paths for the original Ministral Q8.
    const id=existingId ?? family+'-'+edition.toLowerCase();
    const label=[title,edition,quantization].join(' · ');
    // Full offload planning estimate, rounded up with room for context and runtime.
    // Active expert count affects compute, not the size of the resident weights.
    const fullGpuMiB=vramEstimateMb ?? Math.ceil(size/(256*1024**2))*256+2048;
    const autoCpu=size>12*1024**3;
    return {
      ...textModel(id,label,'dialog',repo,revision,name,size,sha256,fullGpuMiB),
      quantization,license,manualSelection,
      ...(autoCpu?{preferredBackend:'cpu'}:{}),
      resources:{family,edition,experts,downloadBytes:size,source:repo.split('/')[0],fullGpuMiB,autoCpu},
    };
  })
);

export const DEFAULT_DIALOG_ID='dialog-qwen3-0.6b-f32';
export const TEXT_MODELS=[
 // Full precision GGUF of Qwen/Qwen3-0.6B. Preserve GPU memory for live
 // recognition and synthesis under Auto. An explicit device still wins.
 {
   ...textModel(DEFAULT_DIALOG_ID,'Qwen3 0.6B FP32','dialog','prithivMLmods/Qwen3-0.6B-GGUF',
     '3fa3255253c99e212675c0825241518cdba8e42c','Qwen3_0.6B.F32.gguf',2390151328,
     'dbb142fd95e6201c7d859bf7b17b78220ffeb5315552e0cb907523d64c11ce7e',3328),
   quantization:'FP32',preferredBackend:'cpu',
   support:{status:'experimental',reason:'Qwen3 in full precision. Auto uses the CPU. Select CUDA or Vulkan to offload dialogue.'},
 },
 // Community variants of the same model families. These are opt-in downloads;
 // revisions, sizes and SHA-256 digests are pinned to Hugging Face LFS metadata.
 textModel('dialog-gemma3-4b-heretic-q8','Gemma 3 4B IT Heretic Q8_0','dialog','saidutta69/gemma-3-4b-it-heretic','b4285fdd0048302e894c1057fbb85d27318c7452','gemma-3-4b-it-heretic-Q8_0.gguf',4138605440,'e5a416b4c70d9e627512d76c22f0a5fbdd3212e1dc27343b0c341331f35e3763',5632),
 textModel('dialog-gemma3-4b-heretic-q4','Gemma 3 4B IT Heretic Q4_K_M','dialog','saidutta69/gemma-3-4b-it-heretic','b4285fdd0048302e894c1057fbb85d27318c7452','gemma-3-4b-it-heretic-Q4_K_M.gguf',2498097376,'bd651b93a6938dffaf6d6398fcf6b5d4713f37bcc900e847b380d74393ff025b',3584),
 textModel('dialog-qwen3-4b-heretic-q6','Qwen3 4B Instruct 2507 Heretic Q6_K','dialog','saidutta69/Qwen3-4B-Instruct-2507-heretic','25917bb02ff6d7e36452cbae6c166cefcfc16db0','Qwen3-4B-Instruct-2507-heretic-Q6_K.gguf',3306259296,'87cb826d55ac7fa3e03832815285c4a23c23cf7326d92caf86b823e38a2286a0',4608),
 textModel('dialog-qwen3-4b-heretic-q4','Qwen3 4B Instruct 2507 Heretic Q4_K_M','dialog','saidutta69/Qwen3-4B-Instruct-2507-heretic','25917bb02ff6d7e36452cbae6c166cefcfc16db0','Qwen3-4B-Instruct-2507-heretic-Q4_K_M.gguf',2497278816,'530303dd943bc0b186679febca374a852d19172e03a022a45357fe437234b389',3584),
 {...textModel('dialog-qwen35-9b-heretic-q4','Qwen3.5 9B Heretic Q4_K_M','dialog','saidutta69/Qwen3.5-9B-heretic','8b219eaab67d0a145994d4a51a26f0bc3e6fb5f3','Qwen3.5-9B-heretic-Q4_K_M.gguf',5629108800,'8a16b079fd3d555f7dd6804e39004854f3ef32e48fffe70542860639b4cd12af',7168),license:'other'},
 textModel('dialog-qwen35-4b-q6','Qwen3.5 4B Q6_K','dialog','gguf/Qwen3.5-4B-GGUF','76e05555d64c8d045dd4b9c9f1ebaef1e35d99f7','qwen3.5-4b-Q6_K.gguf',3563027808,'10afb5fb1221adcf76a7e54183362869f4e7b1331dc20d8573afb7cf2c382e22',4608),
 {...textModel('dialog-qwen35-4b-abliterated-q6','Qwen3.5 4B Abliterated Q6_K','dialog','mradermacher/Huihui-Qwen3.5-4B-abliterated-GGUF','9d3aebb998fcf084086a3d1c60c31035fcfbf8e1','Huihui-Qwen3.5-4B-abliterated.Q6_K.gguf',3464056128,'8deb9dcea61455b5c2ca5523e08c41c5c5d884c6180e4536dd85f6b51c37c7c6',4608),
  manualSelection:true,resources:{downloadBytes:3464056128,source:'mradermacher',fullGpuMiB:4608}},
 textModel('dialog-qwen35-4b-q8','Qwen3.5 4B Q8_0','dialog','gguf/Qwen3.5-4B-GGUF','76e05555d64c8d045dd4b9c9f1ebaef1e35d99f7','qwen3.5-4b-Q8_0.gguf',4610579808,'9bfd263fdbb8edce436ddbfa1ab34feeaf0db114cb53c36bd431e298b3f29100',5632),
 textModel('brain-qwen35-2b-q6','Qwen3.5 2B Q6_K','brain','gguf/Qwen3.5-2B-GGUF','47f5192dcee31b32db0ba0acc04cccef89cb4b2c','qwen3.5-2b-Q6_K.gguf',1606323712,'3f02b57e134f3876f7632d32f7317516d702dead599a51e94ac64902a1eace30',0),
 textModel('brain-qwen35-2b-q8','Qwen3.5 2B Q8_0','brain','gguf/Qwen3.5-2B-GGUF','47f5192dcee31b32db0ba0acc04cccef89cb4b2c','qwen3.5-2b-Q8_0.gguf',2076674560,'4546b2079c413c3a3a5890837ad009f66e3b8bd9e8213ed07de3d15fbd360418',0),
 textModel('brain-qwen35-2b-q8-unsloth','Qwen3.5 2B Q8_0 (Unsloth)','brain','unsloth/Qwen3.5-2B-GGUF','f6d5376be1edb4d416d56da11e5397a961aca8ae','Qwen3.5-2B-Q8_0.gguf',2012012800,'1b04acba824817554f4ce23639bc8495ff70453b8fcb047900c731521021f2c1',0),
 textModel('brain-qwen35-0.8b-q8','Qwen3.5 0.8B Q8_0','brain','gguf/Qwen3.5-0.8B-GGUF','a31484731fd59fc997ff746ec6d7055ac216a32b','qwen3.5-0.8b-Q8_0.gguf',833591808,'c66a1cab24dd9317fd29cd2ed53dd2f339326e59da0806d52b7fa68df4715f88',0),
 textModel('dialog-qwen35-9b-q4','Qwen3.5 9B Q4_K_M','dialog','unsloth/Qwen3.5-9B-GGUF','3885219b6810b007914f3a7950a8d1b469d598a5','Qwen3.5-9B-Q4_K_M.gguf',5680522464,'03b74727a860a56338e042c4420bb3f04b2fec5734175f4cb9fa853daf52b7e8',7168),
 textModel('dialog-qwen3-4b-instruct','Qwen3 4B Instruct 2507 Q6_K','dialog','unsloth/Qwen3-4B-Instruct-2507-GGUF','a06e946bb6b655725eafa393f4a9745d460374c9','Qwen3-4B-Instruct-2507-Q6_K.gguf',3306261600,'cd7b21b38b3e71400587c184b6a9b04d3beb4d13fdae6464d4075dee4f1bc5ad',4608),
 textModel('dialog-gemma3-4b','Gemma 3 4B IT Q8_0','dialog','ggml-org/gemma-3-4b-it-GGUF','d0976223747697cb51e056d85c532013931fe52e','gemma-3-4b-it-Q8_0.gguf',4130226336,'97b06383df48336e7d2f9b56b6ce545e0fa476407a62c0bd081b53447a58e644',5632),
 textModel('dialog-qwen35-heretic','Qwen3.5 4B Heretic Q8_0','dialog','saidutta69/Qwen3.5-4B-heretic','fa5f2b7770ad98297f1cd15ff194150ba90182f7','Qwen3.5-4B-heretic-Q8_0.gguf',4482402816,'9f1fdecc13ec7b7d226ab542ec4dfa04cb82ece35bdce415721c0e171984a3a8',5632),
 ...dialogEditions,
 textModel('brain-qwen3-1.7b','Qwen3 1.7B Q8_0','brain','Qwen/Qwen3-1.7B-GGUF','90862c4b9d2787eaed51d12237eafdfe7c5f6077','Qwen3-1.7B-Q8_0.gguf',1834426016,'061b54daade076b5d3362dac252678d17da8c68f07560be70818cace6590cb1a',0),
 textModel('brain-qwen3-0.6b','Qwen3 0.6B Q8_0','brain','Qwen/Qwen3-0.6B-GGUF','23749fefcc72300e3a2ad315e1317431b06b590a','Qwen3-0.6B-Q8_0.gguf',639446688,'9465e63a22add5354d9bb4b99e90117043c7124007664907259bd16d043bb031',0),
 textModel('brain-gemma3-1b','Gemma 3 1B IT Q8_0','brain','ggml-org/gemma-3-1b-it-GGUF','f9c28bcd85737ffc5aef028638d3341d49869c27','gemma-3-1b-it-Q8_0.gguf',1069306368,'b205840c5dcef55078e37d344677869a714ffd42a4ae448c48dcfb52e4bb10d5',0),
 textModel('brain-smollm3-3b','SmolLM3 3B Q8_0','brain','ggml-org/SmolLM3-3B-GGUF','4965cb60b150737b68a0408c36aeefb65078f894','SmolLM3-Q8_0.gguf',3275574624,'8aa8cc74656137174a1988d993b00828e65a86fd68773412b632a75aa1373248',0),
];

// Never assign another quantization's review to an untested download.
for (const model of TEXT_MODELS) {
  if (model.role !== 'dialog') continue;
  const review = reviews.ratings.find(r => r.id === model.id && r.sha256 === model.files[0].sha256);
  if (!review) continue;
  const {scores, note} = review;
  model.resources = {...model.resources, conversationReview:{scores, note}};
}
