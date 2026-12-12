# Licensing

Kiku's project-authored source code in this repository is made available under the [PolyForm Noncommercial License 1.0.0](LICENSE). It permits noncommercial use, modification, and redistribution subject to its terms. Some nonprofit and public-interest organizations receive additional permissions under the license itself. Please read the license for the precise terms.

Required Notice: Copyright (c) 2026 levox00.

For commercial uses not permitted by that license, contact the project owner through the [GitHub profile](https://github.com/levox00) to discuss a separate commercial license. Pricing and any revenue sharing are negotiated individually; no automatic royalty or percentage is established by this document.

The PolyForm terms apply only to material the project owner has the right to license. Third-party dependencies, tools, voices, models, and datasets are governed by their own respective licenses and notices, which are not replaced by this project's license. Downloading or connecting a model does not grant additional rights over it. Check the exact model and runtime before distribution or commercial use.

Kiku Nerve downloads its weights separately. Check the upstream terms for
[Nemotron 3.5 ASR Streaming 0.6B](https://huggingface.co/nvidia/nemotron-3.5-asr-streaming-0.6b),
[Qwen3 0.6B](https://huggingface.co/Qwen/Qwen3-0.6B),
[the FP32 GGUF conversion](https://huggingface.co/prithivMLmods/Qwen3-0.6B-GGUF)
and [VoxCPM2](https://huggingface.co/openbmb/VoxCPM2). A voice model license
does not authorize use of another person's recording or likeness.

The optional Cohere Nano installer fetches the MIT-licensed transcribe.cpp
runtime and the Apache-2.0 Cohere Labs model in Handy's GGUF format.
[Runtime release and notices](https://github.com/handy-computer/transcribe.cpp/releases/tag/v0.6.0) · [GGUF repository](https://huggingface.co/handy-computer/cohere-transcribe-2.0-nano-gguf)

Moshiko by Kyutai is offered as an on-demand download under CC BY 4.0.
Kiku's moshi.cpp integration quantizes the downloaded weights to Q4_K
and saves them in GGUF format on the user's machine. When sharing the
quantized weights, credit Kyutai, link the original and the license, and
identify the quantization as a change.
[Kyutai's original weights and credits](https://huggingface.co/kyutai/moshiko-pytorch-bf16) · [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/) · [Runtime license and notices](https://github.com/Codes4Fun/moshi.cpp)

Salesforce SOV-Omni-1-Mini is an optional download from the publisher under
Apache 2.0. Recipients who redistribute it must include the license and
retain applicable notices. Mark changed files and carry forward any supplied
NOTICE when distributing derivatives.
[Salesforce model card](https://huggingface.co/salesforce-sovereign-intelligence/SOV-Omni-1-Mini) · [Apache 2.0](https://www.apache.org/licenses/LICENSE-2.0)

The source is publicly available, but a noncommercial restriction means this is not an OSI-defined open-source license. The PolyForm license requires its terms and required notices to accompany distributed copies of the covered software; it does not by itself require every independently authored change in a fork to be published under identical terms.
