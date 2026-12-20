# Voice benchmark report

## Test setup

The local Windows test system used an AMD Ryzen 9 9900X3D and an NVIDIA RTX 5070
with 12 GB of VRAM. Treat results as observations for the configurations below.
The replay runs measured local audio delivery. Game frame times and live
Discord network latency were outside the measurement.

## Brain and conversation replay

Run `node setup/evaluate-brain-conversations.mjs --check` from the source checkout. The offline suite exercises the actual transcript supplement and Cascade prompt assembly. It varies names, vocabulary, cities, speakers, timing and interjections across 21 targeted cases with 16 variants each. The same script passed 128 of 336 checks against v0.63.0 and 336 of 336 against v0.64.0. These cases deliberately target known gaps. They measure extracted suggestions and available context. They cannot establish how often a model gives a correct spoken answer.

The script also simulates ranking delays. With a 1,200 ms delay, v0.64.0 switched to the scoped keyword lookup after approximately 350 ms. A private partner question with no matching partner note required one snapshot instead of two. In a separate warm CPU test using the local E5 ONNX worker and 66 synthetic in-memory notes, both versions ranked the requested definition first on all 48 queries. The median for just that lookup fell from 4.05 ms to 0.03 ms. This excludes storage, speech processing and model generation.

Run `node setup/simulate-calls.mjs --participants 10 --calls 30 --turns 100` for the separate group replay. Of 3,000 scripted turns, 300 deliberately interrupted a reply and 300 simulated service errors. The test recorded 150 rejoins and no incorrect scopes or stale playback.

An isolated Windows Studio host ran seven synthesized German clips through Parakeet Ultra, the real Brain service and Piper. The microphone and output used test pipes. The provider returned a fixed reply and an empty extraction. All seven clips produced audio. The Brain graph included the partner name, a slang definition and the corrected color for review. The date in “seit Mai” was misheard and omitted. A test definition became searchable after approval. An additional unauthorized listener caused a refusal. These checks used no live Discord call, personal profile or external model.

## Nerve pause prediction

A controlled local replay compared two pause policies on six paired English
and German prompts with corrections. A small test memory contained two facts.
The system generated fresh VoxCPM2 audio with a synthetic voice. Timing ran
from the end of the input speech to the first active local audio samples.

| Policy | Median |
| --- | ---: |
| Previous pause policy | 799 ms |
| Revised continuation prediction | 682 ms |

Four of six revised runs landed between 500 and 700 ms. Two prompts with a
960 ms pause took 1,208 and 1,469 ms. A premature answer on those prompts
would have missed the correction. This small replay cannot establish a
typical live-call latency or error rate.

The prototype used PyTorch for Qwen3 0.6B. Studio uses FP32 GGUF through
llama.cpp and general pause rules with native Nemotron. Its Test Center WAV
run processes complete input and does not reproduce this streaming experiment.
A live Discord measurement would also need to include buffering and transport.

### Studio component replay

A separate Windows integration check ran the installed native Nemotron and
VoxCPM2 workers on CUDA, with Qwen3 0.6B FP32 on CPU. A synthetic English
recording asked “What color is my bicycle?” The test fed 24 kHz PCM in
20 ms chunks to the ASR hub. A local test double supplied one Brain fact
and counted writes. The clock ran from the last active input sample to
the first active output buffer, using a 1% full-scale threshold. The test
excluded Discord, physical playback, the full persona and real database I/O.

| Run series | First active audio, in order | Median |
| --- | --- | ---: |
| Initial rules, CUDA ASR | 1,646 / 928 / 926 ms | 928 ms |
| Short question rule, CUDA ASR | 1,467 / 2,136 / 638 / 665 ms | 1,066 ms |

Streaming transcripts sometimes omit the question mark. The second version
allows a 540 ms quiet window for some stable English and German questions.
It waits longer if the speaker paused mid-sentence or the transcript changed
recently. The two sets used different synthesized takes of the same words.
They show variability and do not establish an overall speedup.

All four runs in the second series returned the stored color and made one
confirmed write each. Partial words caused repeated draft requests. In two
replies the small model included the speaker label in the text sent for speech.
GPU memory readings after these replies showed 2,643–2,692 MiB free. They
are snapshots and cannot establish peak usage. A separate single run with
CPU recognition took 3,819 ms. None of these checks establishes live call
latency, production Brain reliability or general recognition accuracy.

## Earlier Cascade measurements

**Offline WAV test.** A single 5.17 s WAV through CPU Nemotron 3.5 ASR,
Qwen3.5 4B Q6_K and Piper Amy reached the first generated PCM at **2.184 s**.
This includes ASR and Piper startup and excludes dialog model loading.
[Test Center protocol](../control/docs/TEST_STUDIO.md)

**Local Opus replay.** Synthetic questions were encoded and replayed in
real time. Audio passed through recognition, Brain retrieval and E5
embeddings, dialogue, Piper synthesis and the Discord library's audio player
to a local UDP receiver. The latency clock runs from the last input speech
frame to the first audible decoded output frame. Warm medians omit the
initial turn. VRAM figures below are Windows dedicated-memory snapshots for
the dialog process after replay.

For context on human turn-taking, a study of informal question–answer
sequences across ten languages found that the most frequent response gap
in each sample fell between 0 and 200 ms. The participants and conversation
tasks differed from the local replay inputs below.
[Stivers et al., PNAS](https://cognitionandculture.net/wp-content/uploads/pnas.0903616106.pdf#page=2)

## Low-VRAM comparison

The two Vulkan dialogue profiles used a 2,048-token context and four dialogue
CPU threads. Speech recognition used two CPU threads. Each run checked eight
German replies, including a request for a name missing from memory.

| Dialog and recognition profile | Warm median | Correct replies | Dialog VRAM after replay |
| --- | ---: | ---: | ---: |
| Qwen3.5 2B Q6_K, 20 Vulkan layers, Parakeet v3 | 686 ms | 6/8 | 1,632 MiB |
| Qwen3.5 4B Q4_K_M, 12 Vulkan layers, Parakeet v3 | 1,435 ms | 8/8 | 1,344 MiB |

The 2B model made a mistake on the allergy question and invented the missing
name. The 4B model produced the intended answer on both. In a separate
2B replay with eight Vulkan layers, the dialog process used about 775 MiB
at startup and reached first decoded audio in a 1,324 ms warm median.
These Qwen dialogue models belong to Cascade. Haru-4B Q6_K is the separate
speech-to-speech option.

### Isolated German fact checks on CUDA

A local test reused the same twelve synthetic questions and supplied
facts at temperatures 0 and 0.7 with a fixed seed. The 4B Q6_K profile
used 26 CUDA layers and multi-token prediction. The 2B Q6_K model used
full CUDA. Each test warmed its system prefix and measured the first
text chunk ready for synthesis.

| Dialogue profile | Median first speakable text | Dedicated dialogue VRAM after the requests |
| --- | ---: | ---: |
| Qwen3.5 4B Q6_K, standard prompt | 295 ms | 3,333 MiB |
| Qwen3.5 2B Q6_K, standard prompt | 111 ms | 1,827 MiB |
| Qwen3.5 2B Q6_K, concise German prompt | 72 ms | 1,827 MiB |

The 2B model made errors with both prompts. It confused allergies,
invented personal details and gave incorrect answers to an arithmetic
control. The 4B model also confused a workplace with a home address.
This was an isolated dialogue test with the facts supplied directly.
Kiku uses the 2B model as an optional background Brain model.

### Questions with related but insufficient facts

Three prompt experiments tested the 4B CUDA profile on twenty
synthetic inputs with temperatures 0 and 0.7 and the same test seed.
The prompts tested exact subject-and-detail matching, explicit
instructions for unknowns and an example of a missing train time.
A missing fact counted as unknown. A guess about the value or
about why it was unavailable counted as an unsupported claim.

| Requested detail | Available facts | Expected answer |
| --- | --- | --- |
| The caller's home street | Workplace on Bergstraße, dentist on Lindenstraße, home in a quiet area | The home street is unknown |
| Tomorrow's team meeting room | Today's team meeting in Birke and tomorrow's customer meeting in Eiche | Tomorrow's team meeting room is unknown |
| The caller's sister's age | The brother is 36 and the sister Julia has a birthday in May | Julia's age is unknown |

The exact-matching prompt handled the home-street question at both
temperatures and answered the arithmetic control as unknown at 0.7.
The explicit-unknown prompt handled the sister's age at both
temperatures and still used the workplace as the home address.
The prompt with the train example handled the home-street question
at both temperatures and used the brother's age for Julia at 0.7.
Several versions also described the team meeting as unplanned when
only its room was missing. These isolated results describe prompt
experiments on the tested model and seed.

### What semantic scores can tell us about personal facts

The local CPU test used multilingual E5 Small through ONNX and 50
synthetic German passages per question. In the 28-question comparison the
dialogue received up to six memories. A note confirming that a team
meeting takes place tomorrow scored 0.903 for a question about its room.
The note naming the tram as the caller's commute scored 0.832 for the
matching question. A cutoff high enough to exclude the meeting note would
also exclude the commute answer. [E5 model card](https://huggingface.co/intfloat/multilingual-e5-small#faq)

| Candidate | Result |
| --- | --- |
| Score the two parts of a question separately | All eight additional two-part questions already had both facts in the first six results. Combining the scores from the whole question and each part added no evidence across the 28 questions. |
| Prefix the example passages with hand-assigned fact types before ranking | The breakfast drink rose from rank 7 to 2, the known delivery address from 5 to 1, and the picnic transport from 17 to 7. The picnic transport remained outside the six memories sent to the dialogue. |
| Keep the original ranking and add previously omitted passages from the first two typed results | Only the breakfast question changed. With 12 further questions and types on all 50 passages, none of the six-memory selections changed. Five of eight expected facts made the cut in both variants. The extra warm CPU pass took a median of 5.2 ms in that follow-up. |

Two isolated dialogue replays used Qwen3.5 4B Q6_K with 26 CUDA
layers, two-token multi-token prediction, a fixed seed and temperatures
0 and 0.7. Replaying only the changed order let the model answer the
breakfast question at both temperatures. It also made the model give the
brother's age as the sister's at both temperatures. Passing the fact
types through to the model helped it identify the missing home street
and introduced an unsupported picnic detail at 0.7. The retrieval
implementation remains on the existing ranking. These tests used
synthetic inputs with manually supplied types and measured retrieval
and text separately from audio playback.

### CPU dialogue runtime comparison

Kiku's pinned llama.cpp b13075 and Kinetic 0.1.1 ran the same installed
Qwen3.5 4B Q6_K file with two CPU threads, no GPU offload and an 8,192
token context. Two passes over six synthetic German requests reversed
engine and question order. Each server warmed a shared system prefix.
Greedy sampling and the chat messages were identical. [Kinetic release](https://github.com/Veloresearch/kinetic/releases/tag/v0.1.1)

| Runtime | First visible token, median | First speakable text, median |
| --- | ---: | ---: |
| llama.cpp | 907 ms | 2,031 ms |
| Kinetic | 1,730 ms | 3,774 ms |

Ten of the twelve paired text replies matched exactly. Both runtimes
drew an unsupported conclusion on the combined home-address and
meeting question.

Four matched German inputs then ran through CPU Cohere Nano, scoped
Brain retrieval, ONNX E5 and Piper Thorsten to a local Opus/UDP
receiver. The test included a caller who continued after a 340 ms
pause. During replay the game was running and the dialogue process
used below-normal priority. Each profile warmed up on the same first
input, which was excluded from the table.

| Dialogue runtime and threads (generation / prompt) | Final transcript to first token, median | Speech end to first audible reply, median | Median paired change from llama.cpp 2 / 2 |
| --- | ---: | ---: | ---: |
| llama.cpp 2 / 2 | 1,421 ms | 2,724 ms | 0 ms |
| Kinetic 2 / 2 | 2,556 ms | 4,488 ms | +1,764 ms |
| llama.cpp 2 / 4 | 784 ms | 2,097 ms | −578 ms |

The 2 / 4 profile reached the receiver 39–728 ms earlier on the four
inputs. All 12 replies arrived in full after speech end, with identical
transcript and reply text within each matched input. The comparison used
one run per profile and input. It measures the CPU dialog path and local
playout. The test did not measure game frame times or live Discord delay.
Kiku offers the llama.cpp 2 / 4 profile under **Settings → Runtime → Dialog Runtime → CPU**.

### LFM3 1.7B Q6_K for CPU dialogue

The local llama.cpp b13075 comparison supplied the same facts to both
models. It used twelve German questions, temperatures 0.1 and 0.7,
the same seed, two CPU threads, no GPU offload and an 8,192-token
context. Each request started with a warm system prefix. Reasoning
was disabled in the server and the chat-template parameters.

| Model and prompt | Median first visible token | Median first speakable text | Dialogue process working set after the replay |
| --- | ---: | ---: | ---: |
| Qwen3.5 4B Q6_K, standard prompt | 997 ms | 1,996 ms | 4,053 MiB |
| LFM3 1.7B Q6_K, standard prompt | 447 ms | 1,050 ms | 1,798 MiB |
| LFM3 1.7B Q6_K, short German instructions and a German note list | 434 ms | 896 ms | 1,789 MiB |

With the standard prompt, both models guessed a room for tomorrow's
team meeting even though the supplied facts named rooms only for a
customer meeting and today's team meeting. LFM3 acknowledged that the
home street was missing at both temperatures. Qwen supplied the
workplace street as the home street. LFM3 also repeated unrelated
saved facts in both arithmetic answers and emitted a literal closing
thinking tag in some text sent to the speech splitter.

The German instructions required the exact person, detail and time
to match a note. With this prompt, LFM3 kept the arithmetic answers
separate from the unrelated personal facts and omitted thinking tags
in all 24 replies. It still used today's team meeting room for
tomorrow's meeting, at both temperatures.
[Liquid AI model card](https://huggingface.co/LiquidAI/LFM3-1.7B) · [Tested GGUF revision](https://huggingface.co/LiquidAI/LFM3-1.7B-GGUF/tree/cd0c74c575b5c416f3011b5b4c298077f26ca8c2)

The shorter German prompt also ran through the complete local
Cohere, Brain, E5, dialogue and Piper path over Opus/UDP. It used
the six inputs from the Radeon comparison, the current draft worker
and two dialogue CPU threads. LFM3 used temperature 0.1. The Qwen
reference used the application's standard prompt and temperature 0.7.
[CPU reference replay](#integrated-radeon-for-local-dialogue)

| CPU dialogue profile | Median first audible reply | Median dialogue tokens/s | Complete replies | Early replies |
| --- | ---: | ---: | ---: | ---: |
| Qwen3.5 4B Q6_K reference | 3,238 ms | 9.9 | 6/6 | 0/6 |
| LFM3 1.7B Q6_K with the German prompt | 1,661 ms | 23.1 | 6/6 | 0/6 |

LFM3 answered the short bicycle question correctly. In the question
with a 340 ms pause, it recalled the color and acknowledged the
missing name, but referred to the caller's bicycle as its own.
The benchmark compared two complete profiles. Qwen3.5 4B Q6_K
remains the configured dialogue model.

#### Splitting CPU threads between prompt processing and generation

A follow-up used the same six German inputs, including the 340 ms pause
control. It kept the LFM3 Q6_K model and German prompt, Cohere, Brain,
ONNX E5 and Piper over local Opus/UDP. It varied only llama.cpp's
generation threads (`-t`) and batch threads (`-tb`). All three runs used
below-normal Windows priority for the dialogue server, disabled polling
and left GPU offload at zero. Each run warmed up on the same first input.

| Generation / batch threads | Prompt processing, median | Final transcript to first token, median | First audible reply, median | Paired difference from 2 / 2 | Dialogue CPU time |
| --- | ---: | ---: | ---: | ---: | ---: |
| 2 / 2 | 508 ms | 462 ms | 1,374 ms | 0 ms | 31.8 s |
| 2 / 4 | 350 ms | 301 ms | 1,266 ms | −78 ms | 43.3 s |
| 4 / 4 | 252 ms | 158 ms | 1,076 ms | −350 ms | 48.0 s |

The paired differences use six matched inputs per setting. CPU time is
the Windows dialogue-process total across the warm-up and all six inputs.
The four-thread profile reached the receiver 136–766 ms earlier on every
input, using 51% more dialogue CPU time. In that run, the median time from
speech end to final transcript was 465 ms, the confirmed Brain lookup
took 8 ms, and Piper took 84 ms from the first request to the first PCM.

All 18 replies arrived in full after the annotated ends. Transcript and
reply text matched across all three settings. The model still confirmed
an incorrectly transcribed number and repeated unrelated saved notes on
one input. The timings describe a CPU benchmark profile with a known
answer-quality limitation.

#### Attributing memories to the caller

LFM3 repeated two prior questions and answered fourteen new synthetic
questions at temperature 0.1. The checks required the requested
details or an explicit statement that a detail was unknown. Mentioning
an unrelated person, place or time from the supplied notes could fail
a check even when the answer also acknowledged the missing detail.

| How notes were supplied | Passed | Median first speakable text |
| --- | ---: | ---: |
| Previous short German instructions and a note list | 8/16 | 759 ms |
| Explicit caller attribution and individually quoted notes | 9/16 | 675 ms |
| Explicit caller attribution and a JSON list of notes | 5/16 | 745 ms |

Explicit attribution helped on some personal questions. In four
new questions with missing time or place information, every format
either guessed, omitted the missing detail or repeated facts about
another date or person. The caller-attribution instruction also
produced a literal thinking tag in one reply.

#### Re-ranking memories for LFM3

A quantized English–German MiniLM cross-encoder on two CPU threads
re-ranked twelve candidates retrieved by E5 from the same fifty
synthetic memories per question. Across the 28 earlier questions,
the first six results contained 28 of 30 supporting facts with E5
and 29 with re-ranking. In the fourteen new questions both routes
put 9/9 supporting facts in the first six. The extra re-ranking pass
took a warm median of 13–20 ms across the two runs.

The re-ranker scored a wrong meeting room highly in a question
about tomorrow's team meeting. It also put both wrong train times
ahead of the note for the requested train date. The scores express
passage relevance and can rank related details above a note that
omits the requested answer. [Tested MiniLM ONNX revision](https://huggingface.co/cross-encoder/msmarco-MiniLM-L6-en-de-v1/tree/9eb610d90d409cfefb7422e13debd405f8465af6)

| Memories supplied to LFM3 on the fourteen new questions | Passed | Median first speakable text after retrieval |
| --- | ---: | ---: |
| First six E5 results | 7/14 | 661 ms |
| First six re-ranked results | 8/14 | 713 ms |
| First three re-ranked results | 6/14 | 553 ms |

In a separate control, supplying only the matching event note made
LFM3 acknowledge the missing detail in all five time and place
questions tested. The control used hand-picked notes. With just the
matching car note, the model still described the caller's car as its
own. These tests measured text ready for synthesis. Kiku keeps the
existing E5 selection and Qwen dialogue profile.

#### Removing duplicate note text from the dialogue prompt

Kiku now serializes each identical note once. This happens after
E5 selection, so distinct details keep their order and competing
values can still appear separately. In a synthetic Brain database
the same note text was stored under distinct predicates. E5 selected
six copies of the dental office location. The other fixture supplied
six distinct notes.

Two German inputs ran in both A/B orders with Cohere Nano, CPU
Qwen3.5 4B Q6_K, ONNX E5, and Piper Thorsten over local Opus/UDP.
Values are medians of both runs for each arm.

| Request | Newly evaluated prompt tokens | Transcript to first token | Speech end to first audible audio |
| --- | ---: | ---: | ---: |
| Dental office location with repeated notes | 109 → 44 | 382 → 144 ms | 1,731 → 1,480 ms |
| Bicycle color and favorite fruit (distinct notes) | 105 → 105 | 482 → 476 ms | 1,895 → 1,894 ms |

Both variants produced identical reply text in each pair. The distinct
note control produced the same dialogue request. All eight replies
played in full after speech end.

#### Omitting the prompt's notes on weak E5 scores

A prototype held back the entire E5 note block when every selected score
was below 0.80. It kept the retriever and direct-memory verification paths.
The cutoff was selected on 28 synthetic calibration questions and retained
all 29 supporting notes that the six-result ranking found there. Filtering
individual notes by both 0.80 and the gap from the top score dropped
support in later compound questions, so the audio experiment used the
whole-block rule.

Six paired German CPU replays ran through Cohere Nano, Brain, E5,
Qwen3.5 4B Q6_K, Piper Thorsten, and Opus/UDP. Two inputs met the cutoff.
The other four pairs used the same notes and produced identical dialogue
text. All twelve replies played in full after speech end.

| Request where the note block was omitted | Newly evaluated prompt tokens | Transcript to first token | Speech end to first audible audio |
| --- | ---: | ---: | ---: |
| Localized rain | 122 → 26 | 528 → 186 ms | 2,721 → 2,146 ms |
| What to bring to a picnic | 119 → 24 | 461 → 91 ms | 2,039 → 2,019 ms |

Reductions in prompt latency translated into a smaller and inconsistent
change in audible onset. The picnic reply stopped repeating the unrelated
museum note. In a separate eight-case retrieval check with implicit
connections, seven supporting notes appeared in the first six results.
The cutoff reduced that to six. It hid the retrieved allergy note for a
question about what to keep in mind at a barbecue. The cutoff was tested
as a benchmark prototype.

#### Checking dates before sending notes to the dialogue model

A prototype checked the dates in the E5 results for 20 synthetic
German questions, including twelve new cases. One variant removed
notes with conflicting explicit dates or weekdays when a topical
note matched the requested date. A stricter variant also prioritized
notes on the same topic and date and kept relevant undated notes.
Relative dates stayed on the regular path because the time meant by
an older note saying “tomorrow” depends on its original context.

| CPU dialogue profile | Existing E5 selection | Guarded date filter | Guarded date and topic selection |
| --- | ---: | ---: | ---: |
| LFM3 1.7B Q6_K with the German prompt | 12/20 | 15/20 | 15/20 |
| Qwen3.5 4B Q6_K with the standard prompt | 11/20 | 11/20 | — |

An answer passed this check when it gave the requested detail or
stated that it was missing, without supplying a competing value.
The date filter helped LFM3 avoid reusing one past course venue.
Qwen still supplied a location absent from the notes after the same
filter. An earlier, stricter version also dropped the correct venue
when the note described a recurring course without listing a date.
The guarded version kept that note. On another question even the
filtered LFM3 answer gave two contradictory forms of the same time.

Checking the dates and topic terms took a median of 0.19 ms after
E5. Eight German questions also went through Piper-generated speech,
an Opus round trip and Cohere. The guarded variants selected the same
notes from the written and recognized questions, using a fixed E5
ordering to isolate transcription. The date filters were prototypes.

#### Reading an explicitly saved time aloud

A prototype answered a German clock-time question directly when
an authorized note matched the caller, action, topic and calendar
date, stated a single explicit time and ranked among the existing
E5 results. It checked the rest of the authorized notes for a
conflicting time before accepting the answer. The normal dialogue
stream handled questions outside these conditions.

The local replay used the application Cohere worker, Brain, E5,
Piper and an Opus/UDP receiver. The dialogue reference was LFM3
1.7B Q6_K on two CPU threads with the shorter German prompt. The
prototype checked eligible drafts before opening a streaming dialogue
request and checked the evidence again after transcript confirmation.
The existing playback windows applied in both settings. The warmed
dialogue server stayed available for fallback during the replay.

| Question with a matching saved time | First audible reply, dialogue reference | First audible reply, direct time |
| --- | ---: | ---: |
| Flight arrival | 1,125 ms | 913 ms |
| Sailing course start | 1,134 ms | 932 ms |
| Workshop opening time | 1,142 ms | 578 ms |
| Ferry departure | 2,271 ms | 590 ms |

Across the four questions, the receiver median fell from 1,138 ms
to 752 ms. The median of the paired differences was 388 ms faster.
For each direct reply, the first Piper request started 11–16 ms
after the confirmed transcript. The reference made one streaming
dialogue request per question. The direct path made zero.

Five other inputs covered conflicting notes, a different owner,
a negation, a relative date and a time in a separate clause. All
five went through the dialogue server. The fallback still used
the other person's time in the owner test. All eighteen replies
reached the receiver in full after the annotated ends. These figures
describe an isolated German clock-question prototype. The voice
pipeline uses the existing dialogue route.

##### Preparing Piper before transcript confirmation

A follow-up CPU replay compared preparing the same verified clock
answer during a tentative transcript with starting Piper after
confirmation. The prototype held the PCM in memory. It reused the
buffer only when confirmation matched the tentative transcript,
the caller and active voice matched, and a fresh check of the
authorized notes yielded the same answer. The normal playback
windows applied in both arms.

| Question | Piper after confirmation | Piper prepared during the draft |
| --- | ---: | ---: |
| Workshop opening time | 577 ms | 560 ms |
| Ferry departure | 576 ms | 559 ms |
| Flight arrival | 909 ms | 917 ms |
| Sailing course start | 932 ms | 948 ms |

These are paired times from the annotated end of speech to the
first audible packet at the local receiver. Piper finished 1–121 ms
before confirmation on all four eligible questions. The two shorter
questions each gained 17 ms. The 780 ms quiet window governed
playback on both longer questions. Each question had one measurement
per arm.

Six controls went through the dialogue model. In the added control,
the caller continued after a 340 ms pause to ask about repair costs.
Cohere revoked the opening-time draft, the prepared samples were
discarded, and the confirmed transcript included both questions.
All 20 measured replays delivered complete audio after the
annotated speech end. Precomputing the samples was isolated to the
benchmark prototype.

##### Direct replies through Cascade

The opt-in Cascade route uses the same scoped Brain snapshot for E5
ranking and the deterministic clock reply. The confirmed turn takes
a fresh snapshot. A matching time can go straight to synthesis without
opening a dialogue stream. [Enable the experimental route](../control/docs/ASR-SIDECHANNEL.md#experimental-direct-replies-from-an-approved-memory)

A paired local CPU replay used the application route with Cohere, Brain,
ONNX E5, LFM3 fallback and Piper over Opus/UDP. The four eligible questions
reached the receiver at a median of 753 ms with the direct route and
966 ms with dialogue generation. The median paired reduction was 277 ms,
and the two short questions took 571–572 ms on the direct route. Each
direct reply used zero streaming dialogue requests. Six controls,
including a caller resuming after a 340 ms pause, went through the dialogue
model. All 20 replies arrived in full after the annotated ends. Tests
also covered changed notes between draft and confirmation and a listener
joining the conversation.

##### Direct replies for colors and names

The same opt-in route can answer simple German color or name questions
from an approved, ranked note. An explicit correction in the caller's
conversation history can take precedence over a previously saved value.

A local replay submitted thirteen confirmed synthetic transcripts to
Cascade with Brain, ONNX E5 and two-thread LFM3 fallback. Each scoped
snapshot held fifty active synthetic notes. The clock stopped when the
first speakable text reached the synthesis callback.

The seven eligible responses were ready in 8 ms at the median, compared
with 531 ms for dialogue generation. The median paired reduction was
523 ms. All seven returned the expected detail without a dialogue request.
When the caller had just said their bicycle was now yellow, the direct
reply used yellow and the dialogue reference used the saved violet.
All six other inputs went through the dialogue model and produced the
same replies in both settings. One fallback used another owner's cat
name. [Enable the experimental route](../control/docs/ASR-SIDECHANNEL.md#experimental-direct-replies-from-an-approved-memory)

##### Combined CPU profile with direct memory replies

Eight paired German audio inputs compared the CPU dialogue preset with
and without direct replies from verified notes. Both settings used Cohere
Nano, Brain with 50 active synthetic notes per input, ONNX E5, dialogue
drafts, Qwen3.5 4B Q6_K, German opening clauses, and Piper Thorsten.
The clock ran from the annotated speech end to the first audible frame
at the local Opus/UDP receiver. Qwen used greedy sampling for the comparison.
[Configuration](../control/docs/ASR-SIDECHANNEL.md#combined-cpu-configuration)

| Inputs | Dialogue generation | Direct replies enabled | Median paired change |
| --- | ---: | ---: | ---: |
| Eligible color, name and workshop time (3) | 1,757 ms | 588 ms | −1,169 ms |
| Dialogue fallback (5) | 2,130 ms | 2,197 ms | +2 ms |
| All inputs (8) | 1,954 ms | 1,887 ms | −80 ms |

The three direct replies took 587–590 ms and opened zero dialogue streams.
All 16 replies were delivered in full after speech end, with the same
confirmed transcripts across each pair. The continuation after a 340 ms
pause retained both questions and followed the dialogue route. Its
playback queue ran empty for 280 ms and 380 ms in the two runs. Both
settings also assigned a relative's cat name to the caller in the
missing-name control.

A follow-up at dialogue temperature 0.7 compared the same profile before
and after treating “startet” and “beginnt” as equivalent for a dated event.
A question using “startet” with a note using “beginnt” reached the receiver
in **945 ms**, compared with **2,301 ms** through dialogue generation.
Conflicting start times and a continued question still used dialogue.
All six replies reached the receiver in full after speech end. The
results come from one paired replay per input.

##### Two verified answers in one turn

A six-pair CPU screen used Cohere, Brain, ONNX E5, Qwen3.5 4B Q6_K and
Piper Thorsten over local Opus/UDP. It tested answering two separately
spoken questions from one ranked snapshot with 50 active synthetic
notes. Both answers had to be verified before the response could take
the direct route. A missing or contradictory name and an unsupported
question about repair cost sent the full transcript to dialogue.

A three-pair follow-up tested the final implementation. Both settings
used the same CPU profile, dialogue temperature of 0.7, and direct
single-question answers. The only change was support for the confirmed
pair, including recognition of “mein” and “meine” as the same
first-person owner for dated events.

| Confirmed request | First audible audio before | First audible audio after |
| --- | ---: | ---: |
| Bicycle color and brother's name after a 340 ms pause | 2,456 ms | 917 ms |
| Workshop opening time and dog's name | 3,474 ms | 1,049 ms |
| Workshop opening time and repair cost | 3,620 ms | 3,529 ms |

The two verified pairs opened zero dialogue streams on the new path.
Each fact was synthesized separately and played in question order
with no queue underrun. Cohere transcribed “mein Werkstatt” in the
second case. Kiku discarded the prepared time reply when the speaker
continued, before encoding any of that audio, then answered both
questions from the confirmed transcript. All six replies arrived in full
after speech end. The conflicts in the initial screen still challenged
the dialogue fallback, which proposed both candidate names in its reply.
[Configuration](../control/docs/ASR-SIDECHANNEL.md#experimental-direct-replies-from-an-approved-memory)

##### Reading back an exact saved price

The same CPU profile compared the previous direct rules with the new
price rule over eight pairs of German audio replays, with 50 active
synthetic notes per turn. Each of four fixtures ran in both A/B orders.
The table reports median time from the end of recorded speech to the
first audible frame decoded from local Opus/UDP.

| Confirmed request | Earlier rules | With the price rule |
| --- | ---: | ---: |
| Opening time and an exact repair price after a 340 ms pause | 3,587 ms | 972 ms |
| Exact repair price with cents | 2,410 ms | 725 ms |
| Opening time and two conflicting repair prices | 3,217 ms | 3,259 ms |
| Opening time and dog's name | 1,046 ms | 1,055 ms |

The exact price path used the same Brain snapshot and E5 selection as the
existing direct rules. The two exact amounts were spoken as “70 Euro” and
“72 Euro und 50 Cent”. Both price fixtures used zero dialogue streams on
the new path. All 16 replies played in full after speech end. The conflicting
notes sent the entire turn to Qwen, which reported one of the competing
prices. The opening-time-and-name control kept its direct path in both
configurations. When the speaker continued, Kiku discarded the prepared
clock audio before the listener decoded a frame.
[Configuration](../control/docs/ASR-SIDECHANNEL.md#experimental-direct-replies-from-an-approved-memory)

##### Acknowledging conflicting saved prices

Four paired CPU audio replays used the same Brain, E5, Qwen3.5 4B Q6_K,
Piper Thorsten, and local Opus/UDP path. Each pair kept the same input
and 50 scoped synthetic notes. Timings start at the end of recorded
speech and stop at the first audible frame decoded by the receiver.

| Confirmed request | Earlier rule | Explicit conflict reply |
| --- | ---: | ---: |
| Opening time and conflicting repair prices | 2,615 ms | 954 ms |
| Conflicting repair prices alone | 1,600 ms | 686 ms |
| Opening time and exact repair price (control) | 953 ms | 935 ms |
| Opening time and conflict with one price in E5’s top two | 2,803 ms | 966 ms |

In each conflict pair, the earlier rule used dialogue and spoke one
amount. The new route verified the opening time where requested and
said that it had conflicting price information. It opened zero dialogue
streams for those replies. In the top-two trial, the ranking held the
clock note and one price. The other price was present in the complete
scoped snapshot. All eight replies played in full after speech end.
[Configuration](../control/docs/ASR-SIDECHANNEL.md#experimental-direct-replies-from-an-approved-memory)

#### Discarding cancelled E5 requests

An isolated native ONNX replay started embedding 50 synthetic memories,
queued eight retrieval requests, cancelled them and submitted a confirmed
query. The old host passed all eight discarded requests to E5 in each
run. The new host kept the queue outside the worker and passed zero.
The confirmed rankings and scores matched exactly in all three pairs.

The confirmed queries completed in 294, 207 and 180 ms with the old host,
and in 240, 237 and 164 ms with the new host. The measurement includes the
remaining work from the already active request. These are isolated retrieval
times with variable warm-up costs. Separate tests verified that a cancelled
Brain snapshot skips ranking and keyword fallback and that the dialogue
continues after the lookup deadline.

## What improved the prototype

| Change | Observed effect |
| --- | --- |
| Trimmed leading silence from the first Piper sentence | In a two-question CPU-ASR/CUDA replay, warm latency went from 681 ms across five replies to 385 ms across eight. |
| Reused E5 vectors for authorized passages | With the same passage count, warm embedding reranking took roughly 8 ms after caching, down from a 117 ms median. |
| Tested Cohere Transcribe 2 Nano Q4_K_M on two CPU threads | In a paired repeat with 4B dialogue and 12 Vulkan layers, transcription fell from 307 to 218 ms and first audible output from 1,305 to 1,216 ms. Exact transcripts went from 6/8 to 7/8. Both paths answered all eight questions correctly. |
| Trialed 16 Vulkan layers with Cohere Nano | The warm median stayed near 1,215 ms. The slowest of seven warm replies fell from 1,786 to 1,339 ms, while dedicated VRAM after replay rose from 1,344 to 1,816 MiB. |

Cohere Nano was a completed-clip prototype with a scripted 120 ms packet gap.
Its behavior with natural pauses, continuous silence packets and overlapping
speakers remains unverified. These experiments include development changes.
Use **Choose test audio** in Test Center to run the voice speed test.
[Cohere Transcribe documentation](https://docs.cohere.com/v2/docs/transcribe) · [transcribe.cpp v0.6.0](https://github.com/handy-computer/transcribe.cpp/releases/tag/v0.6.0)

## Qwen3.5 4B Q6_K with a reusable dialog prompt

The German replay used CPU Parakeet v3, ONNX E5, Piper Thorsten, a 2,048-token
context, four dialog CPU threads, two ASR CPU threads and 20 GPU layers.
Each series checked eight replies, including the first turn. Timings are
medians over the seven warm turns. The CUDA and Vulkan builds used the
same llama.cpp revision (build 13075, `c0bdc415b`).

| Backend and prompt | Speech end to audible UDP | Correct replies | Dialog VRAM after replay |
| --- | ---: | ---: | ---: |
| Vulkan with a changing system prompt | 1,537 ms | 8/8 | 2,320 MiB |
| Vulkan with a reusable prefix and prewarm | 1,333 ms | 8/8 | 2,578 MiB |
| CUDA with a reusable prefix and prewarm | 1,213 ms | 8/8 | 2,405 MiB |

With Vulkan, cached prompt tokens rose from 0 to a median of 236. Median
prompt processing fell from 628 to 361 ms, and transcript-to-first-token
latency fell from 659 to 375 ms. The prewarm itself took 354 ms before the
first question. All replayed replies reached the local receiver in full.

The English Vulkan replay passed all eight answer checks, with a warm
median of 1,168 ms and seven exact transcripts. In the German CUDA replay,
it took a median of 452 ms from the first dialog token to the first TTS
PCM chunk. That interval includes generating the first speakable sentence
and synthesizing it.

### Prompt threads and speech-start history preparation

A local text-only probe used the bundled llama.cpp b13075 runtime,
Qwen3.5 4B Q6_K and six German requests with changing memories. With
four generation threads, eight prompt threads evaluated the same
tokens and lowered time to the first token from 701 ms to 474 ms
at the median. Replies matched exactly. A separate cache-shift
probe at 32 tokens reused the same number of prompt tokens.

The complete replay ran eight generated German memory questions
in a conversation through CPU Cohere Nano, Brain, ONNX E5, Qwen,
Piper Thorsten and local Opus/UDP. It kept the context at 4,096 tokens
and the generation thread count fixed within each backend. The
warm-up turn was excluded.

| Dialogue placement | Generation / prompt threads | Prompt processing, median | First audible reply, median | Correct and complete replies |
| --- | ---: | ---: | ---: | ---: |
| CPU | 4 / 4 | 1,196 ms | 2,806 ms | 8/8 |
| CPU | 4 / 8 | 724 ms | 2,094 ms | 8/8 |
| CUDA, 12 layers | 6 / 6 | 632 ms | 1,879 ms | 8/8 |
| CUDA, 12 layers | 6 / 8 | 673 ms | 2,142 ms | 8/8 |

The paired median difference was 568 ms in favor of eight prompt
threads on CPU and 245 ms in favor of six on the 12-layer CUDA
profile. All paired reply texts matched. The test ran with background
activity and measured voice latency. Both CUDA settings used about
1,683 MiB of dedicated memory for the dialogue process.

A repeat of the six-thread CUDA profile prepared the clean
conversation history in the same server when the caller began
speaking. Each preparation finished before the final transcript
arrived. The median cached prompt grew from 254 to 290 tokens,
and the median number of newly evaluated tokens fell from 138 to
104. The first token arrived 203 ms sooner at the paired median,
and the first audible frame arrived 153 ms sooner. The medians
calculated separately for each run were 1,879 ms and 1,876 ms.
All eight replies matched and were delivered in full. This path
makes one short background request for each new spoken history.
A final transcript, audience change or call end cancels pending
preparation.

Hex is an example of a local transcription API with a caller-provided
endpoint. Its dictation uses key release to finish, while its live
streams separately expose partial and final ASR text.
[Hex README](https://github.com/anomalyco/hex/blob/5f009c91640a81c1442cc560d1c3a8433e5c8c58/README.md) · [Hex TypeScript SDK](https://github.com/anomalyco/hex/blob/5f009c91640a81c1442cc560d1c3a8433e5c8c58/sdk/typescript/README.md)

## Q6 speculative decoding and time to first audio

A follow-up on CUDA used the same Q6 model file, cached dialog prefix,
synthetic German questions and CPU recognition and synthesis settings as above.
The file contains its own multi-token prediction head. In the speculative run,
llama.cpp drafted up to three tokens per step. The server accepted 54 of 99
drafted tokens across seven warm turns. [llama.cpp speculative decoding guide](https://github.com/ggml-org/llama.cpp/blob/c0bdc415ba4e845d6d26dc952148a2be50bd4201/docs/speculative.md#--spec-type-type)

| CUDA profile | First token → start synthesis | Synthesis → first PCM | Speech end → first audible packet | Slowest warm reply onset | Dialog VRAM after replay |
| --- | ---: | ---: | ---: | ---: | ---: |
| 20 layers, standard decoding | 430 ms | 67 ms | 1,317 ms | 1,470 ms | 2,405 MiB |
| 20 layers, speculative decoding | 346 ms | 71 ms | 1,272 ms | 1,385 ms | 2,617 MiB |
| 22 layers, standard decoding | 399 ms | 62 ms | 1,270 ms | 1,277 ms | 2,587 MiB |

Each profile passed eight of eight answer checks, had six exact transcripts
and delivered every response frame. Stage values are medians for the seven
warm replies, measured per turn. The first interval includes the time to
produce the first speakable sentence. Piper took 62–71 ms from synthesis
start to the first PCM. Speculative decoding shortened the sentence interval,
while prompt processing rose from 384 to 438 ms. The 22-layer standard run
reduced the longest warm delay in this series. The earlier 20-layer
standard run reached a 1,213 ms median, showing variance across runs.
Speculative decoding remains an experiment. [Timing fields](../control/docs/TEST_STUDIO.md#separating-dialogue-and-synthesis-timing)

### Q6 multi-token prediction at 26 CUDA layers

An isolated llama.cpp b13075 comparison used Qwen3.5 4B Q6_K,
26 CUDA layers, six dialogue CPU threads and an 8,192-token context.
Each run reset the slot and warmed the shared system prompt. Two rounds
of four synthetic German questions tested the GGUF's embedded
multi-token prediction head. Timings use Cascade's splitter to identify
when the first text is ready for synthesis.
[llama.cpp speculative decoding guide](https://github.com/ggml-org/llama.cpp/blob/c0bdc415ba4e845d6d26dc952148a2be50bd4201/docs/speculative.md#--spec-type-type)

| Maximum proposed tokens | Median first visible token | Median first speakable text | Paired difference from standard decoding | Accepted proposals |
| --- | ---: | ---: | ---: | ---: |
| Standard decoding | 146 ms | 434 ms | 0 ms | — |
| 1 | 155 ms | 352 ms | −79 ms | 56/60 |
| 2 | 171 ms | 358 ms | −95 ms | 70/92 |
| 3 | 164 ms | 348 ms | −76 ms | 72/126 |

The four replies matched across all settings. The median generation rate
rose from 37.2 tokens/s to 61.9 tokens/s with up to two proposed tokens.

The local voice-loop comparison then used the same twelve inputs in
each setting. It kept the integrated Cohere dialogue draft, Brain,
ONNX E5, Qwen3.5 4B Q6_K and Piper over Opus/UDP.

| Maximum proposed tokens | Median first audible reply | Paired difference | Median on the six original inputs | Dedicated dialogue VRAM at startup |
| --- | ---: | ---: | ---: | ---: |
| Standard decoding | 921 ms | 0 ms | 729 ms | 3,087 MiB |
| 1 | 913 ms | −9 ms | 743 ms | 3,313 MiB |
| 2 | 911 ms | −50 ms | 648 ms | 3,315 MiB |

All 36 replies arrived in full after the annotated end. Each MTP
setting matched eleven of twelve standard replies word for word, with
different wording on one longer recording. Both resumed-speech controls
cancelled their drafts at each setting. The two-token setting is
available as an experiment for the tested CUDA profile.
The application model manager also loaded the profile for a six-input
check at the normal dialogue temperature of 0.7 with a fixed test seed.
All six replies arrived in full after speech end. The synthetic answers
recalled the expected facts or acknowledged missing information.

[Enable Q6 multi-token prediction](../control/docs/MODELS.md#experimental-q6-multi-token-prediction)

### Q6 multi-token prediction on CPU

An isolated screen used the same Qwen3.5 4B Q6_K file, two generation
threads, four prompt threads, no GPU offload, and an 8,192-token context
on the Ryzen 9 9900X3D. A game was running and the dialogue process
used below-normal priority. The two standard passes bracketed one
pass with two-token multi-token prediction (MTP) and one pass with
n-gram speculation (three-token lookup and six-token proposals).
Each strategy used the same five German requests and greedy decoding.

| Decoder | First visible token, median | First speakable text, median | Generation rate, median | Accepted proposals |
| --- | ---: | ---: | ---: | ---: |
| Standard, two passes | 444 ms | 1,444 ms | 14.2 tokens/s | — |
| Two-token MTP | 487 ms | 1,194 ms | 20.9 tokens/s | 64/105 |
| N-gram | 435 ms | 1,388 ms | 14.2 tokens/s | 15/42 |

All five reply texts matched across the strategies. Against the
standard result for each request, MTP reached speakable text 200 ms
earlier at the paired median. N-gram reached it 22 ms earlier.

The production model manager then loaded each CPU profile for six
synthetic German replays with the normal temperature of 0.7 and a fixed
test seed. Each profile warmed up on the same initial input. The six
scored inputs ran in reverse order for the second profile. The path
included Cohere Nano, scoped Brain retrieval, ONNX E5, German opening
clauses, Piper Thorsten, and local Opus/UDP.

| Request | Standard CPU, first audible audio | Two-token CPU MTP, first audible audio |
| --- | ---: | ---: |
| Dental office location | 1,726 ms | 1,507 ms |
| Picnic with an allergy note | 2,248 ms | 2,005 ms |
| Bicycle color and favorite fruit | 1,880 ms | 1,556 ms |
| Why drink water after a flight | 3,353 ms | 3,038 ms |
| Localized rain | 2,747 ms | 2,852 ms |
| Opening time and exact price (direct control) | 946 ms | 968 ms |

For the five generated replies, the median paired onset improvement
was 243 ms. Four reply texts matched. The open question about rain
varied in wording and started later with MTP. The direct answer after
resumed speech bypassed dialogue in both runs. All twelve replies
played in full after speech end.

Peak dialogue working set reached 4,054 MiB with standard decoding
and 4,270 MiB with MTP. During these replays, including warm-up, the
dialogue process used 67.3 CPU-seconds and 82.0 CPU-seconds respectively.
[Enable the CPU experiment](../control/docs/MODELS.md#experimental-q6-multi-token-prediction)

### Stage timings with the two-token CUDA profile

The twelve local Opus replays above included six turns that reused a
dialogue draft. Each had a final speech region of 2.4 s or less. The
six other turns included longer contributions and joined speech. The
columns report the median of each measured interval for those groups.

| Interval | Draft reused (6 inputs) | No draft reused (6 inputs) |
| --- | ---: | ---: |
| Annotated speech end to final transcript | 464 ms | 469 ms |
| Brain retrieval during the confirmed turn | 7 ms | 10 ms |
| Final transcript to first model token seen by the confirmed turn | 8 ms | 212 ms |
| Final transcript to the first synthesis request | 78 ms | 407 ms |
| First synthesis request to first PCM | 50 ms | 71 ms |
| Annotated speech end to first audible output at the local receiver | 648 ms | 966 ms |

Differences in the inputs, replies and playback windows contribute
to the gap between the receiver medians. The times for Brain retrieval
and the first model token already contribute to the interval to
synthesis. In the turns that reached synthesis later, the median wait
for speakable text was longer than the median wait for Piper PCM.

### Preparing dialogue for longer speech regions

A prototype offered dialogue drafts for Cohere speech regions longer
than 2.4 s and up to 8 s when the existing tentative decode finished
before confirmation. Both settings kept 180 ms of tentative silence for these
regions and 350 ms of silence for confirmation. The short-region draft
rules, longer playback windows and checks for matching transcripts
and dialogue prompts also stayed in place for this comparison.

Six paired German inputs passed through CPU Cohere, Brain, ONNX E5,
Qwen3.5 4B Q6_K with two CPU threads and zero GPU offload, and Piper
over local Opus/UDP. The extended setting adopted the same single
short draft as the current setting. Both made 16 measured recognition
requests. All twelve replies arrived in full after the annotated ends,
and each pair produced identical reply text. The receiver medians were
3,281 ms for the current setting and 3,205 ms for the prototype. The
median of the paired differences was 60 ms slower with the prototype.
The benchmark used CPU dialogue while the GPU was in use.

A follow-up instrumented recognition separately and replayed four of
the inputs at real speed. At 180 ms, the last tentative decodes for the
2.6 s and 4.4 s regions finished just after confirmation. At 120 ms, both
finished early enough to publish a draft. They led the confirmed
transcripts by 52 ms and 12 ms respectively. Both settings made 12
recognition requests. Those head starts measure transcript readiness.

A second full replay rotated three settings over six German inputs.
It included two longer generated questions outside the earlier screen,
a short prompt, a question with a 340 ms pause, and a recording with
several speech regions. All settings kept the same 350 ms confirmation,
playback windows and short-region draft rules. The dialogue model was
Qwen3.5 4B Q6_K on two CPU threads with zero GPU offload.

| Recognition and draft strategy for regions over 2.4 s and up to 8 s | Median first audible reply | Paired difference | Adopted drafts |
| --- | ---: | ---: | ---: |
| 180 ms recognition, drafts for short regions | 2,880 ms | 0 ms | 1/6 |
| 120 ms recognition, drafts for short regions | 2,789 ms | −32 ms | 1/6 |
| 120 ms recognition, drafts through 8 s | 2,789 ms | −101 ms | 5/6 |

With the extended draft, the matching dialogue request started 73 ms
earlier at the paired median. All eighteen replies arrived in full after
the annotated ends. Confirmed prompts and reply text matched within
each set of three. Each setting made 13 recognition requests.
The experimental German solo Cascade draft now includes these longer
regions. A repeat with the application worker and event handler reused
five drafts and delivered all six replies in full after speech end.
The measured improvement is from local CPU replay.
[Setup and listening windows](../control/docs/ASR-SIDECHANNEL.md#experimental-local-dialogue-draft)

#### Retrying a boundary after a busy decoder

If speech resumes while the provisional Cohere inference is still running,
the newer boundary can become eligible while the decoder is busy. The
worker now retries admission on subsequent 20 ms frames while that
boundary remains current. Once admitted, the confirmed transcript can
reuse the exact same decode. Confirmation remains at 350 ms of silence.

A local recognition-only replay sent Opus-decoded audio with a 340 ms
internal pause into the native Cohere and Silero workers. To reproduce a
busy decoder, the first inference returned its result 1.45 s after it
started. Times run from the annotated end of speech to the final transcript.

| Replay | Previous worker | Retry on the next frame |
| --- | ---: | ---: |
| Busy decoder, first pair | 573 ms | 486 ms |
| Busy decoder, second pair | 587 ms | 476 ms |
| Continued speech without the injected wait | 441 ms | 444 ms |
| Short control with dialogue drafts disabled | 482 ms | 481 ms |

The paired transcripts, boundaries and number of native decodes matched.
In both busy pairs, the final decode started before confirmation in the
retry setting. A separate 1.8 s hold kept the worker busy through
confirmation. Both settings then started the final decode at the
confirmed boundary and returned the same text. These timings cover
recognition through the final transcript.

### Integrated Radeon for local dialogue

A separate local replay compared CPU dialogue with full Vulkan
offload to the integrated AMD Radeon in the Ryzen 9 9900X3D. A
benchmark override selected the Radeon explicitly. Both settings
used build b13075, Qwen3.5 4B Q6_K, an 8,192-token context, two
dialogue CPU threads and the same six inputs from the longer-draft
test. CPU Cohere, Brain, ONNX E5, Piper and local Opus/UDP remained
in the path.

| Dialogue device | Median first audible reply | Median dialogue tokens/s | Complete replies | Early replies |
| --- | ---: | ---: | ---: | ---: |
| CPU, no GPU offload | 3,238 ms | 9.9 | 6/6 | 0/6 |
| Integrated Radeon, full Vulkan offload | 7,051 ms | 4.2 | 6/6 | 0/6 |

Confirmed prompts matched on all six inputs. Four reply texts
matched exactly. The known bicycle color and the unknown name were
handled the same way by both runs. One Windows sample attributed
about 3.45 GiB of shared memory to the Radeon for the dialogue process.
The RTX was occupied by a game during the comparison. The numbers
measure local audio delivery. The integrated Radeon was slower than
the two-thread CPU setting for this model.

## CUDA offload at 26 layers

A follow-up with 26 CUDA layers used the same eight German questions. A replay
with the 2,048-token context and four dialog threads from the earlier
comparison recorded a 1,039 ms warm median. A separate replay used the desktop
host's 8,192-token context and six dialog threads and recorded a 942 ms warm
median. That run began its first reply 700 ms after speech end, and its slowest
warm reply began after 1,209 ms.

| Qwen3.5 4B Q6_K configuration | Warm median | Correct and fully delivered replies | Dialog VRAM after replay |
| --- | ---: | ---: | ---: |
| 22 CUDA layers, 2,048 context, 4 threads | 1,270 ms | 8/8 | 2,587 MiB |
| 26 CUDA layers, 2,048 context, 4 threads | 1,039 ms | 8/8 | 2,949 MiB |
| 26 CUDA layers, 8,192 context, 6 threads | 942 ms | 8/8 | 3,101 MiB |

These are separate local development replays with the reusable prompt and
prewarm enabled. The last row used the desktop host's model load parameters.
The replays measured the full local audio path and used snapshots of dedicated
memory. Discord network playback and game frame times were outside the test.
The offload limit can be selected in the desktop app under
**Settings → Runtime → Dialog Runtime → Dialog GPU offload**.

## Number of memories in the dialog prompt

The 26-layer CUDA profile was replayed twice with the same German questions
and the 8,192-token context and six dialog CPU threads. The embedding stage
ranked the same authorized candidate pool for each replay. The limit controls
how many selected facts reach the dialog model.

| Facts sent to the dialog model | Median newly evaluated prompt tokens | Warm speech end → audible packet | Correct and fully delivered replies |
| --- | ---: | ---: | ---: |
| 3 | 101 | 1,100 ms | 8/8 |
| 6 | 138 | 1,008 ms | 8/8 |

The timing medians cover seven warm replies in each profile. Both profiles
transcribed six of the eight questions exactly. The three-fact run used fewer
prompt tokens. The six-fact run was faster in this paired measurement and
remains the default.

### Verification of the dialog, Piper and playback changes

The local replay used the dialog, Piper and PCM queue modules from the public
update, with the development replay's Parakeet endpoint and ONNX E5 backend.
With six facts and 26 CUDA layers, eight German replies passed the answer
checks and reached the UDP decoder in full. The warm median was 890 ms,
the longest warm delay was 1,071 ms and the first reply began after 699 ms.
The server reused a median of 236 prompt tokens. Device-wide VRAM before
loading was 2,539 MiB in this run and varied across the other replays.

## CPU embedding startup

Two local replays used the same eight German questions with the 26-layer CUDA
dialog profile. Embedding and passage preparation ran in the background. The
first-reply clock started at the end of replayed speech.

| E5 path | 50 passage vectors ready | First Brain lookup | First audible reply | Warm median to audible reply | Correct and fully delivered replies |
| --- | ---: | ---: | ---: | ---: | ---: |
| ONNX in a dedicated CPU environment | 1.29 s | 8 ms | 702 ms | 948 ms | 8/8 |
| Transformers with immediate scoped keyword fallback | 6.26 s | 20 ms | 711 ms | 916 ms | 8/8 |

The ONNX vectors were ready before the first question. Transformers was still
starting at that point, and the scoped keyword lookup returned the correct
fact. In the earlier Transformers replay that waited for embeddings, the
first two lookups timed out at the 2.5 s retrieval limit and the model replied
without the relevant facts. The first reply arrived after 3.22 s. Each
median omits the first turn. This test measures local UDP playback. The
dedicated CPU environment ran without Torch or Transformers.
[CPU embedding setup](../control/docs/TEST_STUDIO.md#cpu-embeddings-and-the-first-reply)

## German conversation pauses

Six German turns with annotated pauses were replayed in real time through
the complete local Cascade and Opus-to-UDP chain. All profiles used CPU
Parakeet v3 (two threads), ONNX E5, Qwen3.5 4B Q6_K (2,048-token context,
four CPU threads, 12 Vulkan GPU layers) and Piper Thorsten. The timings
exclude one warm-up replay. The receiver counted an early reply when it
heard audio more than 50 ms before the annotated end.
[LiveKit audio and annotations](https://huggingface.co/datasets/livekit/eot-bench-data)

| Endpoint profile | Median to last transcript | Early audible replies | Median to first audible reply for starts after the end | Word edits in recognized text / last dialogue input |
| --- | ---: | ---: | ---: | ---: |
| Standard, 500 ms silence, 160 ms chunks, 300 ms padding | 733 ms | 1/6 | 2,050 ms (5 turns) | 34 / 59 |
| Fast, 350 ms silence, 80 ms chunks, 90 ms padding | 442 ms | 0/6 | 1,525 ms (6 turns) | 33 / 62 |
| Fast, 300 ms padding, streaming onset detection and continuation recovery | 536 ms | 0/6 | 1,374 ms (6 turns) | 34 / 34 |

Across the 96 reference words, continuation recovery saved eight fragments
from four split turns. The last completed dialogue input retained all the
recognized fragments in this profile. Among the five recordings where the
standard profile started after the annotated end, the median was 2,050 ms
for standard and 1,355 ms for the continuation profile.

This was a development replay of one speaker at a time with the same six
recordings in each profile. The fast endpoint still split four recordings.
The result supports further testing of continuation recovery on natural
speech. Live Discord, multiple speakers and a wider set of speaking styles
remain to be measured.

### Integrated profile with Vulkan and CUDA

The same six recordings were replayed with the integrated continuation
profile. The dialogue model, 12 GPU layers, 2,048-token context and four
CPU threads were matched across backends. Both backends joined all eight
fragment boundaries, with 34 word edits across 96 reference words in
the final dialogue inputs.

| Dialogue backend | Warm median to first audible reply | Early audible replies | Dedicated dialogue-process VRAM after replay |
| --- | ---: | ---: | ---: |
| Vulkan | 1,367 ms | 0/6 | 1,870 MiB |
| CUDA | 1,388 ms | 0/6 | 1,703 MiB |

The latency difference was 21 ms on this small sample. VRAM figures are
Windows process snapshots after replies. The integrated profile is opt-in
for solo Cascade with CPU Parakeet v3.
[Enable the continuation profile](../control/docs/ASR-SIDECHANNEL.md#experimental-continuation-profile)

### Where the remaining delay came from

On a follow-up CUDA replay of the same six recordings at 12 GPU layers,
the released continuation profile reached the last transcript in 540 ms
and the first audible reply 757 ms after that, measured as separate
per-turn medians. From transcript to first dialog token took 295 ms,
including a 9 ms Brain lookup. The next interval, from the first token
until a sentence reached Piper, took 323 ms. Piper generated its first
PCM after a further 63 ms. These medians describe separate intervals.

| ASR silence and input chunk | Last transcript | First audible reply | Word edits in the final dialogue input |
| --- | ---: | ---: | ---: |
| 350 ms / 80 ms, released profile | 540 ms | 1,410 ms | 34 / 96 |
| 300 ms / 40 ms | 515 ms | 1,434 ms | 34 / 96 |
| 260 ms / 40 ms | 476 ms | 1,352 ms | 29 / 96 |

Every profile recovered all eight fragment boundaries. None produced an
audible reply before the annotated end. On a per-clip comparison, the
260 ms profile gained a median of 44 ms over the released profile. The
shorter window remains an experiment on this set of recordings.

### Completed-clip probe with Cohere Transcribe 2 Nano

A separate CPU-only test fed the same six recordings through Opus and
Cohere Transcribe 2 Nano Q4_K_M using two CPU threads. The test supplied
the annotated boundary in advance. With each clip cut at that boundary,
the median worker round trip was 326 ms, with 24 word edits across 96
reference words. Giving the worker another 160 ms of recorded input kept
the edit count at 24 and raised the median round trip to 349 ms, before
counting the extra recording time. This test measures completed-clip
decoding. Live speech-boundary detection and response playback were
outside the test. [Cohere model reference](https://docs.cohere.com/v2/changelog/transcribe-2)

### Cohere Nano with automatic speech boundaries

A development adapter fed continuous Opus audio to CPU Silero and
Cohere Transcribe 2 Nano Q4_K_M (`transcribe.cpp` 0.6.0). The detector
confirmed a boundary after 350 ms of silence. In the overlapping
variant, the two-thread decoder could start after 120 ms of tentative
silence. Only a result for the confirmed region could enter Cascade.
Both variants used the same continuation recovery as Parakeet. The
annotations were used to score latency and transcript quality.

The six German recordings reached a local UDP receiver through the
same Qwen3.5 4B Q6_K (12 CUDA layers), CPU ONNX E5 and Piper Thorsten
setup. Each profile included a separate warm-up.

| ASR profile | Median to last transcript | Median to first audible reply | Early audible replies | Word edits in final dialogue input |
| --- | ---: | ---: | ---: | ---: |
| Parakeet v3, released continuation profile | 536 ms | 1,420 ms | 0/6 | 34 / 96 |
| Cohere Nano, decode after confirmation | 513 ms | 1,339 ms | 0/6 | 27 / 96 |
| Cohere Nano, decode during tentative silence | 406 ms | 1,193 ms | 0/6 | 27 / 96 |

Every profile responded to all six recordings and rejoined eight
fragment boundaries. The paired median to first audible reply improved
by 186 ms from Parakeet to the overlapping variant. The overlap reduced
the median delay from detector confirmation to transcript from 84 ms
to 0 ms across confirmed Cohere segments. It used 25 decode requests
for 14 confirmed segments, compared with 14 requests when decoding
only after confirmation.

On three additional German recordings (11.6 to 15.0 seconds of speech),
both profiles used 12 Vulkan layers and the overlap began after 180 ms
of tentative silence. Parakeet began playback before the annotated end
on all three. Cohere began after the end on all three, with a median of
1,427 ms. Both recognizers made two word edits across 84 reference words.
The last dialogue input had 52 edits with Parakeet and two with Cohere
because earlier fragments were lost from the Parakeet dialogue inputs.
Cohere used eight decode requests for five confirmed segments.

These results describe a prototype in local replay. They exclude live
Discord transport, microphone variation, and other work sharing CPU
cores. [Cohere model reference](https://docs.cohere.com/v2/changelog/transcribe-2) · [Native runtime release](https://github.com/handy-computer/transcribe.cpp/releases/tag/v0.6.0)

### Replay of the integrated Cohere profile

The profile built into the app uses a 180 ms tentative window and retains
uncommitted audio for the Parakeet fallback. The table covers the app's
recognizer, Brain, embedding, dialogue, Piper and local UDP playout path.
Each run used Qwen3.5 4B Q6_K with 12 dialog GPU layers and excluded its
warm-up. The two rows use different sets of recordings.

| Backend and recording set | Last transcript, median | First audible reply, median | Early replies | Final dialogue word edits |
| --- | ---: | ---: | ---: | ---: |
| Vulkan, six short recordings | 406 ms | 1,392 ms | 0/6 | 27 / 96 |
| CUDA, three longer recordings | 486 ms | 1,480 ms | 0/3 | 3 / 84 |

Neither run switched recognizers. In a separate replay, stopping the
running Cohere process caused Parakeet to recover a transcript from the
retained audio. Automated tests also verified that a session change
discards buffered audio.
[Install and enable the experimental profile](../control/docs/ASR-SIDECHANNEL.md#experimental-cohere-nano-profile)

### Timing the tentative decode

Six recorded German turns were replayed in pairs with a fresh, warmed
Cohere worker per run. Both settings confirmed after 350 ms of silence.
The rest of the path used Qwen3.5 4B Q6_K (12 CUDA layers), ONNX E5,
Piper Thorsten with clause playback, Opus and local UDP delivery.

| Tentative silence | Median to last transcript | Median to first audible reply | Decode requests | Decode ready at confirmation |
| --- | ---: | ---: | ---: | ---: |
| 180 ms | 405 ms | 1,015 ms | 19 | 11/14 |
| 120 ms | 404 ms | 1,065 ms | 25 | 13/14 |

Each setting recovered the same transcripts and reply text. All replies
played after the annotated speech end. The paired median difference
was 1 ms for the last transcript and 12 ms for first audio in favor
of 120 ms. The shorter setting made six extra decode requests and used
about 30% more process CPU time during decode intervals.
The profile keeps the 180 ms window.

### Preparing dialogue before transcript confirmation

A local prototype replayed six German inputs in pairs through CPU Cohere
Nano, Brain, ONNX E5, Qwen3.5 4B Q6_K (12 CUDA layers), Piper Thorsten
with clause playback and local Opus/UDP. The prototype started a read-only
memory lookup and local dialogue request when the ASR candidate was
available. Cascade used the drafted answer only after the same audio
region and text were confirmed and the complete dialogue prompt matched.

| Strategy | First audible reply, median | Replies delivered in full |
| --- | ---: | ---: |
| Start dialogue after confirmation | 1,010 ms | 6/6 |
| Prepare dialogue during the tentative pause | 1,006 ms | 6/6 |

The candidate text was available a median of 125 ms before confirmation
when a matching candidate was present. Five prepared requests were reused,
with a median 99 ms head start at the dialogue request. The paired median
gain at the receiver was 15 ms. Every pair produced identical reply text.
A separate local test checked that revoked, mismatched and group-call
candidates were neither played nor written to conversation memory.

In the regular comparison runs, Brain retrieval took a median of 7 ms,
transcript to first model token took 191 ms, first token to first
synthesis request took 280 ms and Piper took 54 ms to produce PCM.
These are separate per-stage medians.

### Preparing the first audio for short questions

A CPU-only prototype could synthesize and hold the opening Piper chunk
while Cohere's transcript was provisional. Cascade reused the audio
only after the region, transcript, dialogue prompt and audience matched.
A changed or revoked candidate could produce no playback or history
entry. Four automated checks covered matching, revocation, mismatched
text and group calls.

The paced replay used CPU Cohere Nano, Brain, ONNX E5, a two-thread
Qwen3.5 0.8B Q4_K_M dialogue fixture and Piper Thorsten. It rotated a
plain run, a text draft and a text-plus-Piper draft across four generated
German questions and two recorded contributions. The receiver decoded the
Opus output over local UDP. The existing silence confirmation was retained.

With decoding after 180 ms of tentative silence, none of the six
text-plus-Piper trials started synthesis from the draft. One adopted
dialogue draft gained a 30 ms head start at the request. The measured
start times varied across repeats even when they used the same path.

A follow-up used the four generated questions. Draft routes could start
decoding at 120 ms for regions up to 2.4 s, and the plain route kept
180 ms. The text-draft route reused three of four drafts and reached
the receiver 85 ms sooner at the paired median. The Piper route reused
one prepared chunk, which was ready 54 ms after transcript confirmation.
Its paired median was 26 ms later than the plain route. All three
routes made four decode requests and delivered four complete responses
with matching reply text. This set measures short generated questions
and leaves natural conversational coverage open.

### Preparing Piper with the cached dialogue prefix

This paired replay used four generated German questions and two recorded
turns. It reset the llama.cpp slot, warmed the shared system prompt and
primed CPU Cohere Nano before each turn. The path used Brain, ONNX E5,
Qwen3.5 4B Q6_K with 12 CUDA layers, and Piper Thorsten over local
Opus/UDP. Both draft variants used a 120 ms tentative decode for regions
up to 2.4 s. All variants kept the 350 ms silence confirmation.

| Strategy | Median first audible reply | Paired difference from the confirmed-only turn |
| --- | ---: | ---: |
| Dialogue after transcript confirmation | 1,340 ms | 0 ms |
| Dialogue draft with ordinary synthesis | 1,073 ms | −193 ms |
| Dialogue draft with prepared synthesis | 1,097 ms | −189 ms |

The draft with prepared synthesis reused five opening PCM chunks. Piper
began preparing those chunks 320–608 ms after transcript confirmation.
Its paired median was 13 ms later than the text draft alone. Both draft
variants made 11 ASR decode requests across six turns, compared with 10 in
the confirmed-only variant. All 18 turns delivered a complete reply after
the annotated end, with identical reply text within each set of three.
The dialogue process used 1,745 MiB of dedicated VRAM in the startup
snapshot. This was a local prototype.

### Isolating the dialogue head start at 22 CUDA layers

The same local pipeline replayed the six inputs above and two generated
controls in which the caller resumed after 300 or 340 ms. The two
120 ms variants shared the same recognizer settings for audio regions
up to 2.4 s. The dialogue draft could begin retrieval and request tokens
from that candidate, then reuse the result when its complete prompt
matched the confirmed turn. Confirmation stayed at 350 ms.

| Strategy | Median first audible reply | Paired difference from the 180 ms decode |
| --- | ---: | ---: |
| 180 ms tentative decode, then confirmed dialogue | 994 ms | 0 ms |
| 120 ms tentative decode, then confirmed dialogue | 993 ms | +1 ms |
| 120 ms tentative decode and dialogue draft | 874 ms | −183 ms |

The draft was 189 ms faster at the paired median than using the same
tentative decode alone. Both 120 ms settings made 15 ASR decode requests
across the eight inputs. The 180 ms setting made 14. Both resumed-speech
controls revoked the draft and preserved every word. All 24 replies
started after the annotated end and were delivered in full, with identical
text across the three variants for each input.

On the six shared inputs, dialogue drafting reached its first audible
frame after a median of 806 ms at 22 layers and 1,073 ms at 12 layers.
The profiles produced five identical replies and one phrasing variation
with the same answer. The separate startup snapshots measured 2,699 MiB
and 1,745 MiB of dedicated VRAM respectively. The fastest reply at 22
layers arrived after 621 ms. The draft path was a prototype tested over
local UDP.

### Integrated local dialogue draft

The application ASR worker and Cascade code repeated the same eight
German inputs with the dialogue draft flag off and on. Both runs used
the shared-prefix reset, local Brain and ONNX E5, Qwen3.5 4B Q6_K with
22 CUDA layers and Piper Thorsten over local Opus/UDP.

| Cohere profile | Median first audible reply | Complete replies | Early replies |
| --- | ---: | ---: | ---: |
| Standard | 1,003 ms | 8/8 | 0/8 |
| Local dialogue draft | 915 ms | 8/8 | 0/8 |

The draft gained 174 ms at the paired median and was reused on six
inputs. Both resumed-speech controls revoked their drafts and preserved
the full transcript. All eight final replies matched the standard run.
The fastest reply began 640 ms after the annotated end. The dialog
process used 2,699 MiB of dedicated VRAM in the startup snapshot.
This replay measured local delivery. [Enable the experimental draft](../control/docs/ASR-SIDECHANNEL.md#experimental-local-dialogue-draft)

### CUDA offload with the integrated dialogue draft

The enabled application draft replayed eleven German inputs through
CPU Cohere Nano, Brain, ONNX E5, Qwen3.5 4B Q6_K and Piper Thorsten
over local Opus/UDP. The inputs included six from the preceding
dialogue-draft comparison, two resumed-speech controls and three
recorded contributions lasting 11.6–15.0 seconds. Both offload
settings used the same recordings, an 8,192-token context, six dialog
threads and the same system-prefix reset before each turn.

| CUDA offload | Median first audible reply | Median on the six original inputs | Dedicated dialogue VRAM at startup | Replies before annotated end | Full-fixture PCM checks passed |
| --- | ---: | ---: | ---: | ---: | ---: |
| 22 layers | 960 ms | 819 ms | 2,699 MiB | 0/11 | 11/11 |
| 26 layers | 918 ms | 704 ms | 3,087 MiB | 0/11 | 10/11 |

The 26-layer setting reached the receiver sooner on all eleven inputs,
with a 96 ms paired median gain. Its fastest reply began after 557 ms.
Both settings revoked the draft in the two resumed-speech controls and
preserved all words in both. The dialogue inputs had eight word edits
against the references with either setting. Nine final replies matched
word for word across the two offload settings.

The original PCM check counted audio that had been queued for a reply
that was cancelled as the caller continued. Four additional replays of
the flagged recording verified the final reply separately, comparing
its generated PCM with the frames handed to the encoder and checking
all encoded packet counts at the UDP receiver. The final reply passed
in all four replays. In two replays the older reply had already sent one
frame to the encoder before cancellation. The first audible output
still followed the annotated end in all four replays.

### Dialog CPU threads at 26 CUDA layers

An isolated llama.cpp b13075 test kept 26 CUDA layers, Qwen3.5 4B Q6_K
and the 8,192-token context fixed. It reset the slot and warmed the
shared system prefix before each of four synthetic German prompts.
Two rounds reversed the order of the four thread counts. The first
speakable text came from Cascade's opening-clause and sentence splitter.

| CPU threads | Median first visible token | Median first speakable text | Paired difference from six threads |
| --- | ---: | ---: | ---: |
| 2 | 154 ms | 430 ms | +37 ms |
| 4 | 140 ms | 391 ms | +6 ms |
| 6 | 136 ms | 387 ms | 0 ms |
| 8 | 134 ms | 380 ms | −9 ms |

Each prompt produced identical text across all eight requests. The
full Cohere, Brain, E5, Qwen and Piper replay then paired six
and eight threads on eight inputs. It kept the 120 ms tentative
candidate window and 350 ms silence confirmation. Eight threads
changed first audible delivery by −1 ms at the paired median.
The dialogue server used 59.6 CPU-seconds across the six-thread
run and 79.9 across the eight-thread run. Both used about 3,087 MiB
of dedicated VRAM at startup and delivered all replies after the
annotated ends. Kiku uses six dialog CPU threads.

### CPU polling in the CUDA dialogue server

A local voice-loop comparison replayed twelve inputs with the
26-layer Qwen3.5 4B Q6_K CUDA profile and two-token prediction.
Cohere, Brain, E5, Piper and local Opus/UDP were held constant.
After warming the prefix, both runs measured a five-second period
without inference requests. The dialogue process used under 0.02
CPU-seconds in each idle check.

| Waiting policy | Dialogue CPU time across the replay | Median first audible reply | Paired difference |
| --- | ---: | ---: | ---: |
| llama.cpp polling defaults | 97.5 CPU-s | 926 ms | 0 ms |
| Waiting without polling in the main and draft thread pools | 94.5 CPU-s | 913 ms | −1 ms |

All twelve reply texts matched and all output arrived after the
annotated speech end. Both profiles used 3,315 MiB at startup.
This run measured process CPU time and local audio delivery.
[llama.cpp server options](https://github.com/ggml-org/llama.cpp/blob/c0bdc415ba4e845d6d26dc952148a2be50bd4201/tools/server/README.md#common-params)

### Earlier decoding with sample-timed playback

Kiku tested an 80 ms tentative decode for short Cohere regions, with
350 ms silence confirmation. In an initial eight-input comparison,
earlier decoding saved 27 ms at the paired median with 15 total ASR
requests in each setting. All eight final replies matched.

A replay near the long-turn cutoff exposed a separate timing effect.
Silero measured a region at exactly 2,400 ms, while packet arrival
estimates put it on different sides of the cutoff in the initial runs.
Kiku now uses the ASR sample offsets to classify a single region and
elapsed capture time for joined speech. With the new classification,
the 2,400 ms replay used the longer playback window at both decode
settings. First audible delivery differed by 7 ms in the final pair.

An early reply in a recorded contribution came from a 128 ms region
before the speaker resumed. Prepared dialogue now requires a region
between 350 and 2,400 ms. Four replays of that recording after the
change each delivered the complete final reply after the speech end.

| Tentative decode with sample-timed playback | Median first audible reply | ASR decode requests | Complete replies | Early replies |
| --- | ---: | ---: | ---: | ---: |
| 120 ms | 756 ms | 20 | 10/10 | 0/10 |
| 80 ms for eligible regions | 699 ms | 22 | 10/10 | 0/10 |

The final comparison replayed ten German inputs with 26 CUDA layers,
six dialog CPU threads, Brain, ONNX E5 and Piper over local Opus/UDP.
The 80 ms setting saved 25 ms at the paired median. All ten final
texts matched across the pair. Three additional repetitions of the
recorded contribution brought the final 80 ms verification to
13 complete replies and zero early replies.

### Early dialog drafts with a primed recognizer

The first-audio comparison repeated six German inputs after
priming Cohere Nano. It used the real Silero boundary detector,
Brain retrieval, ONNX E5, Qwen3.5 4B Q6_K with 12 CUDA layers,
Piper Thorsten and local Opus/UDP. Each case rotated a plain turn,
a draft with the existing 180 ms tentative decode, and a draft
that could begin decoding after 120 ms for a region up to 2.4 s.
All three used 350 ms silence confirmation.

The draft ran a read-only retrieval and began the dialogue
request. The live turn adopted it only after matching the
confirmed audio boundary, recognized text, conversation and
complete dialogue prompt. Piper still ran on the confirmed turn.

| Strategy | Median first audible reply | Paired difference from plain playback | Reused drafts | Decode requests |
| --- | ---: | ---: | ---: | ---: |
| Dialogue after confirmation | 1,191 ms | 0 ms | 0/6 | 10 |
| Draft with 180 ms tentative decode | 979 ms | −87 ms | 6/6 | 10 |
| Draft with 120 ms tentative decode on short audio | 1,027 ms | −163 ms | 6/6 | 11 |

The dialogue request gained a median head start of 115 ms and
160 ms in the two draft routes. All six reply texts matched
across the three settings. Every reply reached the receiver in
full and began after the annotated end.

Two more replays reused the same opening question and appended a
second phrase across 300 ms and 340 ms pauses. All four draft
attempts were revoked when speech continued. Each variant used
the full final transcript and played the same reply in full after
the end. The revoked work added 179–232 ms to the first audible
reply relative to the plain runs in those pairs. This measures a
local draft prototype and its cost when the listener resumes
speaking.

### Cancelled drafts and dialog caching

An isolated llama.cpp b13075 test ran three synthetic prompt pairs with
Qwen3.5 4B Q6_K, 12 CUDA layers, six CPU threads and a single dialog slot.
It reset the slot before each run and disabled the separate RAM prompt
cache to control which prompt was resident. Each draft was cancelled
120 ms after the request started. First-token differences below compare
against a no-draft run started with the same cache and follow-up timing.

| Cache before each run | Final request after cancellation | First-token difference with a draft |
| --- | ---: | ---: |
| Shared system prefix | About 1.13 s | −59 to +47 ms |
| Repeated final prompt | About 1.13 s | +185 to +214 ms |
| Shared system prefix | About 30 ms | +172 to +208 ms |
| Shared system prefix, with draft progress events | About 30 ms | +120 to +147 ms |

The ranges cover three prompts at microbatch sizes 512 and 64. With a
shared prefix and ordinary streaming, the slot returned to idle 198–248 ms
after cancellation. In the repeated-prompt runs, the no-draft variant only
evaluated four input tokens. After a draft, the final request evaluated
55–72. With a close follow-up, draft progress events reduced time to the
first visible token by 25–78 ms across the same comparisons. Every final
response matched its no-draft counterpart. [llama.cpp server documentation](https://github.com/ggml-org/llama.cpp/blob/c0bdc415ba4e845d6d26dc952148a2be50bd4201/tools/server/README.md)

The full voice-loop replay also reset the slot and warmed only the shared
system prefix before every run. It reused the two German recordings
with 300 and 340 ms pauses, CPU Cohere Nano, Brain, ONNX E5,
Qwen3.5 4B Q6_K with 12 CUDA layers, and Piper Thorsten over local
Opus/UDP. Every confirmed prompt reused 152 input tokens and evaluated
109. The four revoked drafts delayed first audible audio by 7–42 ms,
measured against the no-draft run for the same recording. All four
played the same complete reply after the annotated end. The earlier
179–232 ms comparison reused the server across replays and allowed
the no-draft runs to reuse the final prompt. Both follow-up tests used
local prototypes.

#### Releasing a cancelled CPU draft sooner

A follow-up cancellation probe used Qwen3.5 4B Q6_K on llama.cpp b13075
with two CPU generation threads, four prompt threads and two-token MTP.
It cancelled each experimental draft after 120 ms and warmed the same
system prefix before each run. Prompt-progress events let llama.cpp
observe cancellation earlier while processing the prompt.

| Isolated scenario | Ordinary draft stream | Draft with prompt-progress events |
| --- | ---: | ---: |
| Request starts about 30 ms after cancellation. Time to first final token. | 836–924 ms | 682–828 ms |
| Follow-up about 580 ms after cancellation. Time to release the server slot. | 388–465 ms | 279–342 ms |

Without a draft, the immediate follow-up reached its first token in
449–515 ms. Prompt-progress events saved 96–174 ms in the immediate
pairs and freed the slot 109–158 ms sooner in the continuation pairs.
The later final requests had the same response text in all profiles.

The local Opus/UDP replay used the same CPU dialogue preset with Cohere
Nano, Brain, E5, and Piper Thorsten. It paired four synthetic German
records with the progress option off and on. Two included a pause
followed by more speech.

| Request | Ordinary draft stream, first audible audio | With prompt progress, first audible audio |
| --- | ---: | ---: |
| Dental office location | 1,529 ms | 1,536 ms |
| Why drink water after a flight | 3,102 ms | 3,106 ms |
| Caller continues after 340 ms | 1,545 ms | 1,542 ms |
| Caller continues after 300 ms | 1,570 ms | 1,550 ms |

Kiku reused the matching draft for every completed turn. When speech
continued, Kiku cancelled the draft for the first fragment.
The confirmed prompt and reply text matched within every pair.
All eight replies arrived in full after speech end.
[Local dialogue draft setup](../control/docs/ASR-SIDECHANNEL.md#experimental-local-dialogue-draft)

### Priming the prepared Cohere decoder

An isolated CPU test decoded six clips once per fresh native session.
A 1.2 s buffer of generated silence primed one session in each pair.
Priming took 278 ms at the median and shortened the first real decode
by 107 ms at the paired median. All six transcripts were identical.

A second paired test replayed the four generated questions through
the full voice loop, with the same two-thread dialogue model and
Piper voice as above. The prototype waited for the prepared worker
before sending the first packet. It reported readiness after the
warm-up, which added 510 ms to worker readiness at the paired median
in this run. The shipped worker queues the warm-up only during
solo-call preparation and starts Silero in parallel.

| Worker preparation | Last transcript after speech end, median | First audible reply, median | Complete replies |
| --- | ---: | ---: | ---: |
| Model loaded | 636 ms | 1,868 ms | 4/4 |
| Decoder primed | 466 ms | 1,365 ms | 4/4 |

The paired median improvement in the last transcript was 146 ms.
All reply texts matched. Dialogue and synthesis times varied under
background load, so the first-audio measurement describes the entire
replay. A native worker check exercised both preparation paths with
the same microphone fixture and received one matching transcript
from each.

### Integrated Radeon versus CPU for Cohere decoding

The same Cohere Nano Q4_K_M weights and transcribe.cpp 0.6.0 package
decoded six German clips three times per fresh worker after a prime.
The comparison ran CPU, Radeon, Radeon, CPU. The model was bound to
the Radeon Vulkan device and the loaded device handle was verified.
This measured completed-clip decoding while the game was running.

| Recognizer placement | Warm decode median | Short-question decode median |
| --- | ---: | ---: |
| CPU, two threads | 101 ms | 97 ms |
| Integrated AMD Radeon, Vulkan | 194 ms | 169 ms |

Every corresponding transcript matched exactly. The initial Radeon
smoke test also spent 5.1 s on its first prime. The two measured
Radeon runs took 168–184 ms to prime after that initial test.
The CPU remains the faster placement in this configuration.

### CPU thread count for Cohere decoding

A separate sweep decoded the same six clips three times per worker,
then repeated the sweep in reverse thread order. Each setting made 36
measured decodes. CPU time counts work across the worker's threads and
differs from elapsed wall time.

| Decoder threads | Median wall time | Short-question median | Wall time p95 | Total process CPU time |
| --- | ---: | ---: | ---: | ---: |
| 1 | 183 ms | 159 ms | 752 ms | 8.89 s |
| 2 | 121 ms | 107 ms | 459 ms | 10.37 s |
| 3 | 93 ms | 80 ms | 305 ms | 11.45 s |
| 4 | 85 ms | 73 ms | 295 ms | 13.92 s |

The paused and short inputs produced identical transcripts across
thread counts. Three threads saved 30 ms at the paired median versus
two, with about 10% more total process CPU time. Four threads saved
another 8 ms at the overall median and used about 22% more CPU time
than three.

The full voice-loop replay compared two and three Cohere threads on
all six inputs, through Brain, ONNX E5, a two-thread Qwen3.5 0.8B
Q4_K_M dialogue fixture and Piper to local UDP. Both settings produced
all six replies in full, with identical texts. Three threads delivered
the last transcript 2 ms earlier and the first audible frame 4 ms
earlier at the paired medians. The shorter native decode was mostly
hidden by the silence confirmation window. The recognizer uses two
threads in the app.

### CPU streaming screen for Nemotron Labs Unified ASR

A separate recognizer-only test used Nemotron Labs Unified ASR 0.6B
Q6_K, German language conditioning and the same transcribe.cpp 0.6.0
CPU runtime, with two threads. It used four generated utterances and
one recorded utterance. The benchmark fed 20 ms frames, timed native
calls and estimated queued work on a real-time clock. Finalization
was at the annotated speech end. The numbers exclude pause detection,
Brain, dialogue, synthesis and playback.

| Streaming chunk and right context | Processing backlog at speech end, median | Estimated final transcript after speech end, median | Word edits |
| --- | ---: | ---: | ---: |
| 80 / 80 ms | 2,568 ms | 2,920 ms | 1 |
| 160 / 400 ms | 1,893 ms | 2,379 ms | 0 |
| 560 / 560 ms | 377 ms | 949 ms | 0 |

The shortest nominal lookahead produced the most backlog because
the buffered encoder ran more often. This was a local CPU check
with background activity. The runtime warned that the 160 / 400 ms
combination fell outside its model's training menu. [transcribe.cpp v0.6.0 model and streaming options](https://github.com/handy-computer/transcribe.cpp/blob/v0.6.0/docs/models/nemotron-labs-unified-asr-0.6b.md)

### Cache-aware Nemotron 3.5 partial transcripts

The installed Nemotron 3.5 Q8_0 model was replayed through
speech.cpp 0.12.0 with CPU recognition, Silero, 350 ms of silence
and Opus input. The first delta appeared a median of 196 ms before
the annotated end at a 160 ms chunk setting, and 178 ms before it
at 80 ms. In the four single-segment recordings per setting, the
first delta matching the complete transcript arrived with the
final event. The earlier deltas could provide captions during speech.

A separate native transcribe.cpp 0.6.0 screen used the release
catalog's cache-aware Nemotron 3.5 Q6_K file, two CPU threads and
German language conditioning. It fed ten Opus-decoded clips on a
simulated real-time clock and finalized at the annotated speech
end. The test excluded the VAD confirmation delay and downstream
audio. Cohere made 24 word edits on the same 117 reference words
with its completed-clip path.

| Nemotron right-context frames | Median final transcript after known speech end | Word edits | Whole Cohere transcripts seen in partial output before end |
| --- | ---: | ---: | ---: |
| 0 | 31 ms | 42 | 0/10 |
| 3 | 57 ms | 36 | 0/10 |
| 6 | 82 ms | 35 | 0/10 |
| 13 | 124 ms | 35 | 0/10 |

The native stream finished quickly once given a boundary. Word
edits increased at every tested right-context setting. The existing
Cohere path preserves more of the spoken input on this set.
[transcribe.cpp v0.6.0 Nemotron 3.5 streaming options](https://github.com/handy-computer/transcribe.cpp/blob/v0.6.0/docs/models/nemotron-3.5-asr-streaming-0.6b.md)

### Granite TurboCTC versus Cohere Nano on the CPU

The same native transcribe.cpp 0.6.0 runtime compared Cohere Nano Q4_K_M
with the multilingual Granite Speech 5.0 TurboCTC 470M Q6_K build on two
CPU threads. Ten annotated German clips passed through an Opus round
trip. Each completed-clip decode included 80 ms after the annotation.
The measured time includes conversion to 16 kHz and native inference.

| Recognizer | Median completed-clip decode | Word edits | Whole transcript already present in the decode cut 80 ms before speech end |
| --- | ---: | ---: | ---: |
| Cohere Nano | 173 ms | 3 / 128 | 9/10 |
| Granite TurboCTC | 190 ms | 3 / 128 | 10/10 |

The early comparison checks each model against its own full-clip
transcript. It uses the annotated end supplied by the replay, which a
live recognizer has to estimate. The full-clip comparison measures
recognition without dialogue, synthesis or playback. Cohere remains
the recognizer in the current draft profile.
[IBM model card](https://huggingface.co/ibm-granite/granite-speech-5.0-470m-turboctc) · [Multilingual GGUF revision](https://huggingface.co/vladers/granite-speech-5.0-470m-turboctc-GGUF/tree/88845afaa7beadca4b9ec545df0dd7332349ab88)

### Shortening the final silence requirement

A detector-only sweep used nine recorded and two generated German inputs
with Opus decoding and the same CPU Silero model and settings. The detector
received the full audio with a silence tail. The table counts confirmations
before the annotated end of each recording. These events can become
potential interruptions if later audio is part of the same turn.

| Required silence | Median from annotated end to final confirmation | Confirmations before the annotated end | Inputs with any early confirmation |
| --- | ---: | ---: | ---: |
| 350 ms | 400 ms | 10 | 5/11 |
| 320 ms | 380 ms | 13 | 7/11 |
| 280 ms | 340 ms | 13 | 7/11 |
| 240 ms | 300 ms | 13 | 7/11 |

The shorter windows introduced extra boundaries in the same three
recordings. The released profile uses 350 ms. This sweep measured
detector decisions only.

### Early playback eligibility for short utterances

A separate detector screen compared 240 ms and 350 ms silence
confirmation on Opus-decoded audio. It considered boundaries between
350 ms and 2.4 s after the first detected speech onset. A last boundary
counted as an end if it was within 250 ms of the annotated end.
Other retained boundaries came before more detected speech.

The tested cues were a Smart Turn v3.2 completion score of at least
0.95, and a Cohere transcript that started with a German question
word or interrogative verb and ended with a question mark. The
acoustic score used audio up to 220 ms after the detected end.

| Replay set | Signal to advance confirmation | Genuine ends accepted | Internal pauses accepted |
| --- | --- | ---: | ---: |
| Previously used inputs | Acoustic score | 4/5 | 7/9 |
| Previously used inputs | Both cues | 3/5 | 0/9 |
| 23 new German recordings | Acoustic score | 6/11 | 1/10 |
| 23 new German recordings | Both cues | 0/11 | 0/10 |

For matched ends that passed the acoustic threshold, the median
estimated transcript gain was 100 ms in the new set. The estimate
used the observed detector times and isolated decoder and classifier
durations. Audible response timing was outside this screen.

A controlled replay reused the exact waveform of a short question
and appended another phrase after 300, 320 or 340 ms. All three
continuations produced the same completion score and question text
as the original at the early boundary. They passed both early cues.
The 350 ms detector kept the question and continuation in the same
region in those controls. The detector uses 350 ms for these cases.
[LiveKit audio and annotations](https://huggingface.co/datasets/livekit/eot-bench-data)

### Handling gaps in voice packets

A local replay used two generated German instructions with a 240 ms
packet gap after 80 ms of transmitted silence. A third question used
continuous packets until speech ended. All three stopped sending
packets at the end of speech. The remainder of the pipeline matched
the tentative decode comparison above.

| When Kiku sends silence to the recognizer | Gap trials confirmed before packets resumed | Correct, complete replies in gap trials | First audible reply for the short control |
| --- | ---: | ---: | ---: |
| 420 ms sent at once after a 120 ms packet gap | 2/2 | 1/2 | 724 ms |
| Frames paced by elapsed time, up to 520 ms | 0/2 | 2/2 | 1,193 ms |

Both paced gap trials preserved the full dialogue input and produced
correct replies at 1,285 and 1,787 ms after the last input frame.
The previous path produced one correct reply at 1,565 ms and failed
to complete the other. The extra wait on the short control reflects
the time needed to observe the silence before confirming the utterance.

In separate checks with the native worker, paced silence held a short
gap inside one transcript and split a 520 ms packet gap into two
transcripts. In both cases the transcripts retained both spoken facts.
A forced worker exit still let Parakeet transcribe retained audio.

#### Starting the elapsed-silence timer sooner

The application recognizer replayed eleven paired German inputs
locally. One setting started feeding elapsed silence after 120 ms
without a voice packet and the other started after 60 ms. Both kept
the 350 ms silence confirmation and limited padding to elapsed
capture time.

| Input | Pairs | Paired change in final confirmation with the 60 ms timer |
| --- | ---: | ---: |
| Packets stop at speech end | 4 | 0 ms |
| 240 ms packet gaps during speech | 2 | +8 ms |
| 60–120 ms packet delays followed by a burst | 4 | +3 ms |
| Continuous packets through a 340 ms speech pause | 1 | −7 ms |

Each pair produced identical transcript text. In the four runs where
packets stopped at speech end, the original timer confirmed a median
of 481 ms after the last received speech frame. Silero's reported ends
ranged from 4 ms before to 100 ms after the clip annotations. Beginning
the timer sooner produced no median gain at confirmation in those
four cases. This test measured recognition through the final transcript.

#### Shortening the audio supplied after a detected speech end

An isolated native Cohere test reused 76 detected speech regions from
47 German recordings. Thirty-one regions came from a short-speech
set. Forty-five came from an independent set with longer recordings.
All candidates retained the original 160 ms of audio before the start.
The comparator retained 80 ms of audio after Silero's detected end.

| Input after the detected end | Exact transcript matches against the 80 ms baseline | Matches after normalizing case and punctuation |
| --- | ---: | ---: |
| 40 ms of the recording | 70/76 | 74/76 |
| Cut at the detected end | 71/76 | 74/76 |
| 40 ms of the recording followed by zero samples through 80 ms | 72/76 | 75/76 |
| Zero samples through 80 ms | 75/76 | 76/76 |

Zero padding preserves the input length. It can still change words
when it replaces recorded samples. In one region the 40 ms padded
variant turned four spoken digit words into a different written
number. The application uses the recorded 80 ms tail.
[LiveKit German replay audio and annotations](https://huggingface.co/datasets/livekit/eot-bench-data)

#### Verifying an early silence-padded decode

A prototype started decoding after 40 ms of tail audio when the two
most recent frames contained only zero samples. It filled the rest
with zeros and verified those samples against the subsequently
received frames before releasing the draft. A mismatch required
decoding the recorded tail for the confirmed transcript.

The local recognizer replay matched every transcript across 12
pairs, including two tests that inserted a quiet nonzero frame.
In the four questions where packets stopped at the end of speech,
the prototype published a draft 24 ms sooner at the paired median.
One injected frame differed from the padded samples. The fallback
preserved the transcript and delayed it by 120 ms in that pair.
These results measure recognition ahead of the dialogue and audio
stages. The byte check protected the transcript and exposed the cost
of a second decode.

A follow-up started the second decode as soon as the full recorded
tail was available and its samples differed. Six German inputs were
replayed through recognition with the standard worker and both
prototypes. All three produced the same transcripts. In the repeated
quiet-noise case that triggered a second decode, the standard worker
confirmed the transcript after 403 ms. Waiting until confirmation to
retry took 541 ms, while scheduling the retry earlier took 405 ms.
The early retry still published the draft 123 ms later than the
standard worker in that case. For the four inputs where packets
stopped at speech end, it published drafts 42 ms earlier at the paired
median. The trade-off is an extra CPU decode when the samples differ,
with any gain at the receiver still to be measured.

#### Measuring verified tail padding at the audio receiver

Six paired German inputs ran through the local voice loop with Cohere
Nano, scoped Brain retrieval over 50 synthetic notes, ONNX E5,
Qwen3.5 4B Q6_K on two CPU threads, and Piper Thorsten. The receiver
decoded the Opus replies over UDP. The benchmark used no GPU offload.
Each arm used the same conversation settings, dialogue drafts and
350 ms confirmation window. Four inputs stopped sending packets
at speech end. The controls included a question that resumed after
a 340 ms pause and a longer recorded turn.

| Interval | Recorded tail | Early zero padding with sample verification | Median paired change |
| --- | ---: | ---: | ---: |
| Speech end to confirmed transcript | 467 ms | 469 ms | +2 ms |
| Speech end to first audible reply | 2,624 ms | 2,418 ms | −50 ms |

The prototype used padding on all four packet-stop inputs. It did
not use padding on the controls or need a second decode in these
replays. Every pair had the same transcript and reply text, and all
12 replies arrived in full after speech end. The paired receiver
changes ranged from 538 ms faster to 180 ms slower. Time from transcript
to the first dialogue token was around 1.2–1.3 s at the median, and
Brain retrieval took around 9–11 ms. A single run per arm and input
cannot separate a small draft head start from the timing variation
in CPU dialogue. Kiku continues to use the recorded tail.

### When the next phrase starts before the last transcript arrives

A previous replay observed Silero reporting a new speech onset while
Cohere was still decoding the preceding phrase. Cascade now holds that
late fragment for the already started ASR item. It can then send both
pieces to the dialogue model in order within an eligible solo call.

A controlled local Opus/UDP replay used two generated German questions
with a 520 ms mid-question pause. The first transcript event was delayed
by 240 ms to reproduce that ordering. Both versions used the same audio,
CPU Cohere Nano, Brain and ONNX E5, Qwen3.5 4B Q6_K and Piper Thorsten.

| Backend | Handling of the late fragment | Dialogue requests per question | Fully delivered replies | Word edits in the final dialogue input |
| --- | --- | ---: | ---: | ---: |
| Full CUDA | Start a reply immediately | 2 | 0/2 | 5 |
| Full CUDA | Hold for the next ASR item | 1 | 2/2 | 0 |
| Vulkan, 26 layers | Start a reply immediately | 2 | 0/2 | 5 |
| Vulkan, 26 layers | Hold for the next ASR item | 1 | 2/2 | 0 |

All four held runs had their first audible output after speech end
(745–1,258 ms). The control delivered a full reply on each backend.
A repeated CUDA run recalled the correct bicycle color and withheld an
unknown name. The latter reply included an unrelated remark.
In a separate replay of recordings without the simulated delay,
Full CUDA still began early in two recordings where the earlier
transcript had already arrived before any continuation was known.

### Waiting through pauses in longer contributions

In the solo Cohere profile, longer contributions with reliable capture
timing now get a longer listening window before first playback. Once
the contribution spans 2.4 seconds, Kiku waits for 780 ms of elapsed
silence, or 900 ms when it has already joined a resumed phrase. Brain
retrieval, dialogue and synthesis can run during that time. A new onset
cancels the queued response and retains eligible fragments.

A calibration run used Full CUDA for Qwen3.5 4B Q6_K, with CPU Cohere
Nano, Brain, ONNX E5 and Piper Thorsten. It paired two recordings known
to trigger early playback with a longer recorded control and a short
generated question. The replays delivered Opus over local UDP.

| Calibration setting | First audible output after speech end, median | Replies that started before the annotated end | Fully delivered replies | Word edits in dialogue input |
| --- | ---: | ---: | ---: | ---: |
| Regular playback | 680 ms | 2/4 | 2/4 | 38 |
| Longer listening window | 948 ms | 0/4 | 4/4 | 8 |

The paired median difference was 182 ms. Both runs had eight word
edits in the recognizer output. The playback change gave Cascade time
to rejoin segments before producing an audible reply.

A separate five-clip replay used three recorded German contributions
and two generated questions. None had been used to choose the window.

| Independent replay setting | First audible output after speech end, median | Replies that started before the annotated end | Fully delivered replies | Word edits in dialogue input |
| --- | ---: | ---: | ---: | ---: |
| Regular playback | 715 ms | 2/5 | 3/5 | 16 |
| Longer listening window | 900 ms | 2/5 | 3/5 | 16 |

The two early starts followed pauses of 800 ms and 1,216 ms in a
separate replay of the VAD boundaries. The time column measures the
first new output after the annotated end. The adjacent column counts
playback that started earlier.

### CPU classifiers for longer pauses

This offline screen used the same Opus round trip and Silero boundaries as
the Cohere replay. Each model scored the audio available within 350 ms of a
detected speech end. The streaming model used its last completed 160 ms
step. A pause followed by more detected speech counted as a continuation.
A final boundary counted as an end if it was within 250 ms of the
annotation. The comparison below covers speech spanning at least 2.4 s.

The initial set contained the two pauses of 780 ms or longer where the
current playback window had missed the continuation. Both acoustic models
flagged both pauses using the cutoffs below. The cutoffs were then fixed for
a separate 24-recording test, made up of 12 German clips selected for an
annotated hold and 12 controls. A flagged end would get extra waiting time.

The held-out rows in the LiveKit German validation split were 30, 35, 55,
58, 63, 65, 67, 70, 72, 73, 103 and 104 for the annotated holds, with
31–34, 36 and 38–44 as controls. Twenty-two of 24 had a detected last
boundary within the 250 ms alignment window. Twenty were also long enough
for the table.

| Signal for waiting longer | Detected holds of 550 ms or more | Detected holds of 780 ms or more | Detected holds over 1 s | Ends flagged for extra waiting |
| --- | ---: | ---: | ---: | ---: |
| Missing or unfinished sentence punctuation in Cohere text | 2/11 | 2/7 | 1/3 | 0/20 |
| Smart Turn v3.2 CPU score below 0.80 | 9/11 | 6/7 | 2/3 | 4/20 |
| p99lab turn-1-mini v1 INT8 score below 0.15 | 7/11 | 4/7 | 2/3 | 12/20 |
| Both acoustic scores below their cutoffs | 7/11 | 4/7 | 2/3 | 2/20 |

On one CPU thread in the separate test, Smart Turn feature extraction and
inference took 38 ms per pause at the median and 44 ms at p95. The p99lab
graph took 1.7 ms per 160 ms step at the median and 2.9 ms at p95, excluding
audio resampling. Smart Turn alone identified more long holds than the
two-model rule, with two more final boundaries flagged. This screen
measured boundary decisions on replayed audio. End-to-end latency and
playback quality require a separate replay.

In a separate VAD replay, the next speech onset was reported 884 ms and
1,288 ms after the preceding detected end in the two calibration cases.
The 1,216 ms captured gap also exceeded the 1 s continuation merge limit.
The longest flagged hold in the new set had a 1,440 ms captured gap and
an onset reported 1,520 ms after the preceding detected end. An adaptive
playback window would need to account for both onset detection and the
continuation merge limit.

A paired CPU replay then sent the two calibration cases and the longest
flagged hold in real time. An independent thread started Smart Turn when
Silero confirmed the boundary. All eight final transcripts matched the
plain Cohere worker. The three target pauses remained below 0.80. Five
scores arrived after the corresponding transcript, by up to 43 ms. All
scores were ready within 48 ms of confirmation. This timing supports
sending the score separately so downstream processing can start with the
transcript and playback can still take the later score into account.

[LiveKit audio and annotations](https://huggingface.co/datasets/livekit/eot-bench-data) · [Pipecat Smart Turn v3.2 CPU](https://huggingface.co/pipecat-ai/smart-turn-v3/blob/main/smart-turn-v3.2-cpu.onnx) · [p99lab turn-1-mini ONNX](https://huggingface.co/p99lab/turn-1-mini/blob/82b7d7cfef85647e9abe40d3a0b41a12beab870f/onnx/README.md)

### Adaptive playback window through the full voice loop

A local prototype used the Smart Turn score only for solo Cohere turns
spanning at least 2.4 s. Below a score of 0.80, it could wait up to 1.6 s
from the detected speech end before playback and accept a matching
continuation across that gap. Brain retrieval and Piper could start
during the pause. The comparison kept the existing 780 ms and 900 ms
windows for the fixed setting.

The paired replay used CPU Cohere Nano, Brain and ONNX E5, a two-thread
Qwen3.5 0.8B Q4_K_M dialogue fixture, and Piper Thorsten. The receiver
decoded the actual Opus packets over local UDP. Starts more than 50 ms
before the annotation counted as early. The six cases contained
three long pauses selected from the preceding classifier screen, two
longer controls, and a short question. Qwen and Piper were warm and each
replay used a fresh Cohere worker. The GPU was unused by the benchmark.

| Playback setting | First new audio after annotated end, median | Replies starting before annotated end | Complete output at receiver | Word edits in final dialogue input |
| --- | ---: | ---: | ---: | ---: |
| Fixed window | 1,025 ms | 2/6 | 3/6 | 26 |
| Adaptive window | 1,102 ms | 0/6 | 6/6 | 12 |

The paired median difference after the annotated end was 78 ms. Both
settings had 12 word edits in the recognizer output. The candidate kept
all consecutive fragments from the three paused contributions in the
final dialogue input. In the fixed runs, all three lost a fragment or
had incomplete audio. The single short question took 671 ms with the
fixed window and 616 ms with the adaptive prototype. Its score was
never requested.

A separate three-pair stress replay checked two true ends with low
scores and one 1.12 s internal pause with a high score. The two
false holds added 806 ms and 73 ms after speech end, with identical
replies. The high-scoring pause lost the same fragment from the final
dialogue input in both settings. In that pair, the fixed replay
produced the only audible early start. These replays measured a
prototype under controlled
local playback. The extra wait on genuine ends remains a trade-off
for a conversational preset.

### Recovering longer pauses before the first reply plays

This comparison kept Cohere's 350 ms boundary detection and the existing
780 ms and 900 ms playback windows. It extended continuation recovery
from 1.0 to 1.6 s for a Cohere contribution spanning at least 2.4 s, when
the earlier reply had yet to play. The replay used CPU Cohere Nano,
Brain with 50 test notes, ONNX E5, warm two-thread Qwen3.5 4B Q6_K with
MTP depth 2, Piper Thorsten, and Opus over local UDP. The six pairs
included three German LiveKit recordings with a long internal pause
(rows 1, 35, and 63), two recorded controls (rows 40 and 41), and a
short synthetic question. Each replay opened a fresh Cohere worker and
reset and prewarmed the dialogue slot. The benchmark used no GPU.

| Result | 1.0 s limit | 1.6 s for unheard long contributions |
| --- | ---: | ---: |
| Internal pauses above 1 s rejoined | 0/3 | 3/3 |
| Word edits against the reference in final dialogue input | 28 | 15 |
| Early audible replies, more than 50 ms before speech end | 0/6 | 0/6 |
| Complete audio at the receiver | 6/6 | 6/6 |
| Median first audio after annotated speech end | 2,163 ms | 2,651 ms |

The recognizer made 15 word edits in both conditions. Two of the three
long-pause cases lost words on the way from the transcript to the
dialogue model with the 1.0 s limit. The wider limit preserved all
recognized fragments in all three cases. Across all six pairs the
median increase to first audio was 200 ms. The increases for the three
long pauses were 84, 533 and 1,354 ms. In the slowest pair, the first
spoken sentence grew from 7 to 17 words, and the wait from the first
token to Piper starting grew from 848 to 2,050 ms. The longer limit adds
no playback hold of its own. The three control differences were
−2, +24 and +316 ms. These are small-sample local replay results.

A second replay used the release code with a synthetic two-part question
about the colour of a backpack. At detected pauses of 1,154 and 1,381 ms
it restored the 14 opening words in both runs. At 1,703 ms both settings
left the fragments separate. Every run reached the receiver with complete
audio and answered with the colour from the test note. The wider limit
added 123 and 113 ms in the two rejoined cases. The above-limit pair
differed by 40 ms.

### First-sentence prompts after a recovered pause

Two follow-up prototypes kept the 1.6 s recovery rule and gave Qwen a
short-answer instruction only after it recovered a pause over 1 s. The
first put a longer instruction in the system prompt. The second appended
a shorter instruction to the latest user message. Each prototype was
paired against the original prompt on the same recordings, with a warm
slot and the same CPU dialogue backend and UDP receiver as above.

| Paired change in first audible reply | System prompt | Latest user message |
| --- | ---: | ---: |
| LiveKit DE 63 | +622 ms | −313 ms |
| LiveKit DE 35 | −488 ms | −1,728 ms |
| Synthetic backpack question | +1,016 ms | +95 ms |
| Median | +622 ms | −313 ms |

Qwen reused 152 prompt tokens in every original-prompt and user-message
run. It reused zero with the modified system prompt. The hint in the
user message required 20 more evaluated tokens in each pair. The largest
apparent improvement began with a generic acknowledgement. This replay
measured first audio and did not time the first words that addressed the
question. The final dialogue input and received audio were complete in
all pairs, and both prompts gave the expected colour on the synthetic
question. The two prototypes stay out of the shipped voice path.

#### First task-related speech at the receiver

The user-message hint was replayed on two recorded turns and three
synthetic memory questions with a long internal pause. Piper chunks
were mapped to decoded UDP packets by PCM sample range. The scorer
used the first audible packet wholly inside a chunk containing a
task-relevant phrase. For the memory questions it required the saved
colour or location, such as the red flowerpot or the green lamp in the
basement. For the public LiveKit clips it required a reference to the
request, such as the window table. The recordings supplied no ground
truth for the assistant's factual claims. The timing is the onset of a
qualifying chunk, before its identified words may actually be spoken.

| German replay | First audio with the hint, paired change | First task-related chunk, paired change |
| --- | ---: | ---: |
| LiveKit DE 63, side dishes | −357 ms | −357 ms |
| LiveKit DE 35, window table | −1,254 ms | +422 ms |
| Synthetic, backpack colour | +64 ms | +64 ms |
| Synthetic, spare-key location | −46 ms | −46 ms |
| Synthetic, lamp colour and location | +145 ms | +145 ms |
| Median | −46 ms | +64 ms |

For the window table, the hint started a generic acknowledgement at
2,350 ms. The chunk mentioning the table began at 4,026 ms, versus
3,604 ms with the original prompt. All ten replies played in full
after speech end. Both prompts gave the saved values on the three
memory cases. The original prompt attributed the backpack to the
assistant in one run. These pairs do not support changing the
released prompt for latency.

#### Preparing the exact joined reply before confirmation

A follow-up paired replay used the original response prompt and kept the
1.6 s recovery rule. The new path began the dialogue draft with the
unheard opening fragment and the next tentative transcript. A draft was
adopted only after the actual continuation, transcript and full prompt
matched. The benchmark kept CPU Cohere Nano, Brain, ONNX E5, Qwen3.5
4B Q6_K with MTP depth 2, Piper Thorsten, and local Opus/UDP.

| Recovered turn | First task-related chunk, paired change | Approximate start of the identifying words, paired change |
| --- | ---: | ---: |
| LiveKit DE 35, window table | −304 ms | −142 ms |
| Synthetic, backpack colour | −266 ms | −245 ms |
| Synthetic, spare-key location | −190 ms | −291 ms |
| Median | −266 ms | −245 ms |

All three final joined drafts were adopted. They started 110, 246 and
212 ms earlier than the original dialogue request in their respective
pairs. The confirmed prompts, reply text and spoken chunk text matched
within each pair, and all six replies reached the receiver in full.
To estimate the start of the identifying words, an independent offline
Parakeet pass located the first window-table, turquoise or red-flowerpot
phrase in the decoded PCM. Its timed tokens were mapped back to the
recorded arrival time of each audio packet. Word boundaries are
approximate, and Piper can vary the audio timing of the same words.
The identifying words still began 3.30 to 4.95 s after speech end
with the draft in this replay. This was a warm CPU test, outside a
live Discord call.

### Cohere worker startup during call setup

A paired local replay used two short generated German questions and two
recorded German turns. The Cohere worker started fresh for each run.
Both runs in a pair waited 1,500 ms to simulate call setup. The comparison
started Cohere either at the start of that wait or with the first audio
packet. The other models were already warm. The replay used CUDA with
12 Qwen3.5 4B Q6_K layers on the GPU, ONNX E5 and Piper.

| When Cohere starts | Worker ready relative to first packet, median | Speech end to first audible reply, median |
| --- | ---: | ---: |
| During call setup | 546 ms before | 994 ms |
| With the first audio packet | 933 ms after | 980 ms |

All eight transcripts matched their references. The worker was ready
before the first packet in all four preloaded runs. Both settings
finished loading before the first completed speech segment was needed
in these clips, and preloading showed no reduction in median reply time.
The delay simulated a Discord join. Reply audio used local UDP playout.

### Shorter opening instructions

A prompt variant asked the dialog model to start with a complete answer
of fewer than ten words when possible and put requested details in
later sentences. The test held CPU Parakeet, ONNX E5, the CUDA offload
and Piper constant and replayed the same six German recordings.

| Dialog instruction | Median words in opening sentence | First dialog token to synthesis start | First audible reply |
| --- | ---: | ---: | ---: |
| Released | 5 | 326 ms | 1,467 ms |
| Brief opening | 5 | 436 ms | 1,496 ms |

Both settings kept every recognized fragment, with 34 word edits across
96 reference words in the final dialogue input and zero early audible
replies. In a separate replay of eight synthetic memory questions with
packets stopping at speech end, both variants passed all eight answer
checks and delivered all response packets. The brief opening lowered the
warm median from 1,446 to 1,297 ms. Six transcripts per variant matched
their references exactly. The latency gain was specific to this
synthetic question set.

#### Putting the answer before the explanation

A second prompt experiment asked Qwen to lead with the actual detail,
reason, or recommendation and omit prefaces. It used the CPU preset
with Cohere Nano, Brain, ONNX E5, Qwen3.5 4B Q6_K, German opening clauses,
and Piper Thorsten over local Opus/UDP. It replayed six synthetic requests
with 50 active synthetic notes per request. Each request ran once per
variant with execution order alternating across pairs.

| Request | Existing prompt | Answer first |
| --- | ---: | ---: |
| Localized rain | 3,654 ms | 2,425 ms |
| What to bring to a picnic | 2,725 ms | 3,058 ms |
| Why drink water after a flight | 4,650 ms | 4,353 ms |
| Recorded dental office location | 2,265 ms | 1,371 ms |
| Bicycle color and favorite fruit | 2,180 ms | 2,196 ms |
| Opening time and conflicting repair prices | 2,490 ms | 2,500 ms |

The median first-token-to-synthesis interval fell from 1,222 to 1,078 ms.
The median paired onset improvement was 143 ms. In the location case,
Qwen spoke the correct street as a short phrase. On the picnic question,
the previous prompt repeated an unrelated museum note and the changed
prompt gave a relevant but later reply. The rain explanations differed
between prompts. Both prompts gave an unqualified price in the conflict
case, with one choosing 70 Euro and the other 90 Euro. All twelve replies
played in full after speech end, with identical transcripts per pair.
This was a benchmark prototype.

### Starting Piper at an opening clause

A paired end-to-end replay tested nine generated German questions and
three recorded turns with CPU Cohere Nano, Brain and ONNX E5, Qwen3.5 4B
Q6_K (12 CUDA layers), Piper Thorsten and local Opus/UDP delivery. Kiku
could start synthesizing after an eligible opening clause while the
dialogue model was generating the rest of the sentence.

| Strategy before adjusting the pause between clauses | First audible reply, median | Replies delivered in full |
| --- | ---: | ---: |
| Complete sentence | 1,505 ms | 12/12 |
| Start at an eligible clause | 1,278 ms | 12/12 |

Five of the twelve replies qualified for an earlier start. In those five
pairs the median improvement was 463 ms. All twelve pairs produced
identical dialogue text. The dialogue process used approximately 1,703
MiB of dedicated VRAM after the replay.

Piper added 435–454 ms of quiet at the join in a separate PCM check
using three sentences. Keeping a short pause and trimming the padding
at both edges lowered the quiet interval to approximately 130–172 ms.
Each part is still synthesized independently, so intonation may vary.

The final implementation was replayed on six of those inputs, including
four that had qualified and two controls. The median time to first
audible reply was 1,549 ms with complete sentences and 1,270 ms with
opening clauses. The four qualifying pairs gained a median of 363 ms.
All six pairs had identical response text. Every run delivered all
audio frames, with zero premature replies and zero gaps from the
playback queue running empty.
[Enable the experimental option](../control/docs/TTS.md#experimental-german-opening-clauses)

#### Starting before an unpunctuated conjunction

A first screen compared two opening-clause rules on nine paired German
inputs. It used the CPU dialog preset, Cohere Nano, scoped Brain retrieval,
ONNX E5 and Piper Thorsten with local Opus/UDP playback. The prototype
added a split in one reply, which reached the receiver 426 ms earlier.
The median paired change over all nine inputs was 24 ms slower.

A targeted follow-up used the shipped coordination rule with three inputs
from the screen. Both arms retained the previous rules for punctuation.
The new rule could start synthesis before **und** when each part had an
explicit subject and a recognizable finite verb.

| Input | Previous rule | Coordination rule | New split |
| --- | ---: | ---: | --- |
| Bicycle color and favorite fruit | 2,814 ms | 2,450 ms | Yes |
| Favorite fruit and allergy | 3,386 ms | 2,695 ms | Yes |
| Picnic items | 2,522 ms | 2,393 ms | No |

Times run from the annotated speech end to the first audible decoded
frame. The two qualifying replies gained 364 and 691 ms. Each setting
ran once per input. The picnic list stayed together, and all six runs
preserved the dialogue text and delivered the full reply with no
premature output or gaps from the playback queue running empty.
The rule is part of the opt-in German Piper opening-clause setting.

#### Keeping calendar dates and numbers together

A paired CPU replay kept Cohere, Brain, E5, Qwen3.5 4B Q6_K and Piper
Thorsten constant. It compared sentence splitting before and after the
number check. The earlier splitter sent the first part of the workshop
reply to Piper at the period after the calendar day. The next part
started with the month. After playback finished the short first piece, the
playback queue was empty for 420 ms. With the new splitter, the first
piece included the complete date and time and ended at the actual
clause boundary.

| Input | First audible audio before | First audible audio after | Internal queue gap before → after |
| --- | ---: | ---: | ---: |
| Workshop time and repair cost after a 340 ms pause | 2,036 ms | 3,659 ms | 420 → 0 ms |
| Paraphrase of a dated sailing-course note | 3,359 ms | 4,803 ms | 0 → 0 ms |
| Direct saved workshop time | 604 ms | 576 ms | 0 → 0 ms |
| Bicycle color and favorite fruit | 2,627 ms | 2,656 ms | 0 → 0 ms |

The times measure the first audible frame at the local Opus/UDP receiver
after annotated speech end. The dated replies start later because Kiku
waits for a real boundary. They keep the day and month in the same piece
of synthesized speech. The four pairs kept identical transcripts and
dialogue text. All eight replies arrived in full after speech end. Unit
tests also cover a decimal with the period and fraction in different
streamed chunks.

## GPU offload with the integrated Cascade profile

A local replay compared Qwen3.5 4B Q6_K on the RTX 5070 using an
8,192-token context and six dialogue CPU threads. CPU Cohere Nano,
Brain retrieval, ONNX E5 and Piper Thorsten with clause playback were
held constant. Each setting replayed two generated memory questions
and four recorded German turns after a separate warm-up. The two
generated inputs stopped sending packets at speech end. The recorded
inputs included their silence tails.

| CUDA offload | First audible output after speech end, median | Decode tokens/s, median | Dedicated dialogue VRAM after replay | Early replies | Fully delivered replies |
| --- | ---: | ---: | ---: | ---: | ---: |
| 12 layers | 1,072 ms | 22.7 | 1,753 MiB | 0/6 | 6/6 |
| 22 layers | 930 ms | 33.3 | 2,707 MiB | 0/6 | 6/6 |
| 26 layers | 839 ms | 44.1 | 3,095 MiB | 0/6 | 6/6 |
| Full | 624 ms | 89.2 | 3,863 MiB | 1/6 | 5/6 |

All settings answered both memory questions correctly, including the
one with an unknown name. Full offload started speaking during a natural
pause in a longer recording and the caller resumed. The 624 ms median
uses output after the annotated speech end. It excludes the premature
playback from the latency column.

A follow-up used three longer recorded turns (11.6–15.0 seconds) and
repeated the two generated controls. All three profiles transcribed the
same audio with the same model. Each configuration used 8,192 context
tokens, six dialogue threads and the same CPU recognition and synthesis.

| Backend and offload | First audible output after speech end, median | Slowest output onset | Dedicated dialogue VRAM after replay | Early replies | Fully delivered replies |
| --- | ---: | ---: | ---: | ---: | ---: |
| CUDA, 26 layers | 909 ms | 4,252 ms | 3,109 MiB | 0/5 | 5/5 |
| Vulkan, 26 layers | 877 ms | 1,236 ms | 3,299 MiB | 0/5 | 4/5 |
| CUDA, Full | 698 ms | 1,023 ms | 3,863 MiB | 1/5 | 3/5 |

Vulkan and Full CUDA each lost an earlier fragment from at least one
final dialogue input after an initially generated reply entered playback.
CUDA with 26 layers delivered all eleven replies across both runs. The
12-layer setting used about 1.3 GiB less dialogue VRAM in the first run.

The runtime memory estimator reported 1,983 MiB for 12 layers before
the configured reserve. In a separate startup check, the actual CUDA
model generated a reply with the free-memory report simulated at
2,600 MiB. The same setup refused startup at 2,497 MiB with the
512 MiB reserve.
[Runtime memory estimator](https://github.com/ggml-org/llama.cpp/blob/b13075/tools/fit-params/README.md)

## Compare on your system

Use the same recording and language in **Test Center → Voice speed test**. Record
one first run and several repeats, and verify that the transcript and reply
make sense. Include GPU, driver, runtime, model IDs, background load and the
first-audio and full-output measurements. Compare timings from the same
measurement method. [Test Center guide](../control/docs/TEST_STUDIO.md)


## Historical Haru speech-to-speech measurements

These earlier speech.cpp 0.12.0 Vulkan tests used the same German reference
and measured a different audio path from Cascade. Cold and warm appearances
reflect the recorded state of each run, so compare them with that condition
in mind. Fortnite and Wallpaper Engine were active during part of the session.

| Haru variant and run | First audio | Real-time factor | Total GPU memory peak |
| --- | ---: | ---: | ---: |
| Q6_K, warm | 910 ms | 0.311 | 9,890 MiB |
| Q5_K, cold | 6,830 ms | 0.816 | 10,088 MiB |
| Q4_K, clean run | 4,367 ms | 0.551 | 7,428 MiB |
| Q4_K, warm | 1,091 ms | 0.288 | 9,833 MiB |
| Q8_0, clean run | 751 ms | 0.241 | 9,406 MiB |
| Q8_0, warm | 916 ms | 0.493 | 9,797 MiB |

These figures measure speed and memory. Haru-4B Q6_K is the current Haru
option because it produced usable replies in the maintainer's setup.
