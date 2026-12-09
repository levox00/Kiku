// Kiku Parakeet Redux adapter. Audio stays in memory; stdout is JSON lines.
// This links against the pinned transcribe.cpp C ABI, not speech.cpp.
#include "transcribe.h"
#define DR_WAV_IMPLEMENTATION
#include "dr_wav.h"
#include <algorithm>
#include <cmath>
#include <cstdio>
#include <cstring>
#include <iostream>
#include <string>
#include <vector>
#ifdef _WIN32
#include <fcntl.h>
#include <io.h>
#endif

static std::string escape_json(const char *p) {
    std::string out;
    for (const unsigned char *c = reinterpret_cast<const unsigned char *>(p ? p : ""); *c; ++c) {
        switch (*c) {
        case '"': out += "\\\""; break;
        case '\\': out += "\\\\"; break;
        case '\n': out += "\\n"; break;
        case '\r': out += "\\r"; break;
        case '\t': out += "\\t"; break;
        default: if (*c >= 32) out += static_cast<char>(*c); break;
        }
    }
    return out;
}
static void event(const char *kind, const char *value) {
    std::cout << "{\"type\":\"" << kind << "\",\"text\":\"" << escape_json(value) << "\"}" << std::endl;
}
static std::vector<float> resample(const std::vector<float> &input, unsigned rate) {
    if (!rate || input.empty()) return {};
    const size_t count = static_cast<size_t>(static_cast<double>(input.size()) * 16000.0 / rate);
    std::vector<float> out(count);
    for (size_t i = 0; i < count; ++i) {
        const double pos = static_cast<double>(i) * rate / 16000.0;
        const size_t lo = std::min(static_cast<size_t>(pos), input.size() - 1);
        const size_t hi = std::min(lo + 1, input.size() - 1);
        const float frac = static_cast<float>(pos - lo);
        out[i] = input[lo] * (1.0f - frac) + input[hi] * frac;
    }
    return out;
}
static bool run(struct transcribe_session *session, const std::vector<float> &pcm, bool gate) {
    if (pcm.empty()) return true;
    double power = 0.0; for (float v : pcm) power += static_cast<double>(v) * v;
    if (gate && std::sqrt(power / pcm.size()) < 0.003) return true;
    if (gate) event("speech_started", "");
    const auto status = transcribe_run(session, pcm.data(), static_cast<int>(pcm.size()), nullptr);
    if (status != TRANSCRIBE_OK) { std::cerr << "transcribe_run: " << transcribe_status_string(status) << '\n'; return false; }
    const char *result = transcribe_full_text(session);
    if (result && *result) event("transcript.completed", result);
    return true;
}
int main(int argc, char **argv) {
    if (argc != 2 && !(argc == 4 && std::string(argv[2]) == "--wav")) return 2;
#ifdef _WIN32
    _setmode(_fileno(stdin), _O_BINARY);
    _setmode(_fileno(stdout), _O_BINARY);
#endif
    transcribe_model_load_params load; transcribe_model_load_params_init(&load); load.backend = TRANSCRIBE_BACKEND_CPU;
    transcribe_session_params config; transcribe_session_params_init(&config); config.n_threads = 4;
    transcribe_session *session = nullptr;
    const auto status = transcribe_open(argv[1], &load, &config, &session);
    if (status != TRANSCRIBE_OK) { std::cerr << "transcribe_open: " << transcribe_status_string(status) << '\n'; return 1; }
    if (argc == 4) {
        unsigned channels = 0, rate = 0; drwav_uint64 frames = 0;
        float *samples = drwav_open_file_and_read_pcm_frames_f32(argv[3], &channels, &rate, &frames, nullptr);
        if (!samples || !channels || !rate || frames > 120ULL * rate) { if (samples) drwav_free(samples, nullptr); transcribe_close(session); return 1; }
        std::vector<float> mono(static_cast<size_t>(frames));
        for (size_t i = 0; i < mono.size(); ++i) { double sum = 0; for (unsigned ch=0; ch<channels; ++ch) sum += samples[i*channels+ch]; mono[i] = static_cast<float>(sum / channels); }
        drwav_free(samples, nullptr); const bool ok = run(session, resample(mono, rate), false); transcribe_close(session); return ok ? 0 : 1;
    }
    // AsrHub writes fixed five-second chunks of 24-kHz mono PCM16.
    std::vector<char> bytes(24000 * 2 * 5);
    while (std::cin.read(bytes.data(), static_cast<std::streamsize>(bytes.size())) || std::cin.gcount() > 0) {
        const size_t count = static_cast<size_t>(std::cin.gcount()) / 2;
        std::vector<float> mono(count);
        for (size_t i=0; i<count; ++i) { const unsigned lo=static_cast<unsigned char>(bytes[i*2]); const unsigned hi=static_cast<unsigned char>(bytes[i*2+1]); const int v=static_cast<int>(lo | (hi << 8)); mono[i]=static_cast<float>(v >= 32768 ? v-65536 : v)/32768.0f; }
        if (!run(session, resample(mono, 24000), true)) { transcribe_close(session); return 1; }
    }
    transcribe_close(session); return 0;
}
