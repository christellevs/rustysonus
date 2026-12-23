// Drives SonoBus's AOO source and sink in virtual time over a simulated channel, with the settings and
// automatic jitter-buffer rules of SonoBus 1.7.2 (SonobusPluginProcessor.cpp, main branch).
#include "aoo/aoo.hpp"
#include "aoo/aoo_opus.h"
#include <algorithm>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <deque>
#include <fstream>
#include <random>
#include <string>
#include <vector>

struct Packet { double at; std::vector<char> data; };
struct Slot { double extra, loss, jitter; };

static std::vector<Slot> channel;
static double now = 0;
static std::deque<Packet> forward_q, back_q;
static double forward_last = 0, back_last = 0;
static std::mt19937_64 rng;

static void transmit(std::deque<Packet> &q, double &last, const char *d, int n) {
    const Slot &c = channel[std::min((size_t)now, channel.size() - 1)];
    if (std::uniform_real_distribution<>(0, 1)(rng) < c.loss) return;
    double j = std::exponential_distribution<>(1.0 / c.jitter)(rng);
    last = std::max(last, now + 10.0 + c.extra + j);
    q.push_back({last, std::vector<char>(d, d + n)});
}
static int32_t to_sink(void *, const char *d, int32_t n) { transmit(forward_q, forward_last, d, n); return n; }
static int32_t to_source(void *, const char *d, int32_t n) { transmit(back_q, back_last, d, n); return n; }

static const int BLOCK = 128;
static const double BLOCK_MS = 1000.0 * BLOCK / 48000;

struct Peer {
    int mode; // 0 manual, 1 auto, 2 initial auto
    double buffer, baseline = BLOCK_MS, last_drop = 0, last_decr = 0;
    double reset_drop = 0;
    bool init_done = false;
    aoo::isink *sink;

    void apply() { sink->set_buffersize((int)buffer); }

    void lost() {
        if (mode == 0) return;
        double thresh = mode == 2 ? 1.0 : 0.5;
        if (last_drop > 0 && !(mode == 2 && init_done)) {
            double dt = (now - last_drop) * 1e-3;
            if (dt > 0.5) {
                if (1.0 / dt > thresh) {
                    buffer += BLOCK_MS;
                    apply();
                    if (mode == 1 && last_decr > 0 && (now - last_decr) * 1e-3 < 2.0) baseline = buffer;
                }
                last_drop = now;
            }
        } else {
            last_drop = now;
        }
    }

    void tick() {
        if (mode == 0) return;
        double quiet = (now - (last_drop > 0 ? last_drop : reset_drop)) * 1e-3;
        if (!init_done && quiet > 7.0) { init_done = true; reset_drop = now; }
        if (mode != 1) return;
        if (last_decr > 0 && buffer > baseline) {
            if ((now - last_decr) * 1e-3 > 10 && (now - last_drop) * 1e-3 > 10) {
                buffer = std::max(buffer - BLOCK_MS, baseline);
                apply();
                last_decr = now;
            }
        } else {
            last_decr = now;
        }
    }
};

static int32_t on_event(void *user, const aoo_event **ev, int32_t n) {
    for (int i = 0; i < n; ++i)
        if (ev[i]->type == AOO_BLOCK_LOST_EVENT) ((Peer *)user)->lost();
    return 1;
}
static int32_t ignore(void *, const aoo_event **, int32_t) { return 1; }

int main(int argc, char **argv) {
    // in.f32 channel.csv out.f32 mode seed
    std::ifstream in(argv[1], std::ios::binary), ch(argv[2]);
    std::vector<char> raw((std::istreambuf_iterator<char>(in)), {});
    std::vector<float> input(raw.size() / 4), output(raw.size() / 4, 0.f);
    memcpy(input.data(), raw.data(), raw.size());
    for (Slot s; ch >> s.extra >> s.loss >> s.jitter;) channel.push_back(s);
    std::string mode = argv[4];
    rng.seed(atoi(argv[5]) * 7919 + 3);

    aoo_initialize();
    aoo::isource *source = aoo::isource::create(1);
    aoo::isink *sink = aoo::isink::create(1);
    int end = 0;
    Peer peer;
    peer.sink = sink;
    peer.mode = mode == "auto" ? 1 : mode == "initauto" ? 2 : 0;
    peer.buffer = peer.mode == 0 ? atof(mode.c_str()) : peer.mode == 1 ? 1.0 : 0.0;

    sink->setup(48000, BLOCK, 1);
    peer.apply();
    int32_t flags = AOO_PROTOCOL_FLAG_COMPACT_DATA;
    sink->set_option(aoo_opt_protocol_flags, &flags, sizeof flags);
    sink->set_dynamic_resampling(0);

    aoo_format_storage st;
    memset(&st, 0, sizeof st);
    auto *f = (aoo_format_opus *)&st;
    f->header.codec = AOO_CODEC_OPUS;
    f->header.blocksize = BLOCK;
    f->header.samplerate = 48000;
    f->header.nchannels = 1;
    f->bitrate = 96000;
    f->complexity = 10;
    f->signal_type = OPUS_SIGNAL_MUSIC;
    f->application_type = OPUS_APPLICATION_RESTRICTED_LOWDELAY;
    source->set_format(f->header);
    source->setup(48000, BLOCK, 1);
    source->set_buffersize(10);
    source->set_packetsize(600);
    source->set_ping_interval(2000);
    source->set_dynamic_resampling(0);
    source->add_sink(&end, 1, to_sink);
    source->start();

    for (size_t b = 0; (b + 1) * BLOCK <= input.size(); ++b) {
        double t = b * BLOCK_MS;
        // SonoBus handles the network on its own threads, so service it several times per audio block.
        for (int k = 3; k >= 0; --k) {
            now = std::max(0.0, t - k * BLOCK_MS / 4);
            while (!forward_q.empty() && forward_q.front().at <= now) {
                auto &p = forward_q.front();
                sink->handle_message(p.data.data(), p.data.size(), &end, to_source);
                forward_q.pop_front();
                sink->send();
            }
            while (!back_q.empty() && back_q.front().at <= now) {
                auto &p = back_q.front();
                source->handle_message(p.data.data(), p.data.size(), &end, to_sink);
                back_q.pop_front();
            }
            source->send();
            sink->handle_events(on_event, &peer);
            source->handle_events(ignore, nullptr);
        }
        uint64_t osc = aoo_osctime_fromseconds(3.9e9 + t * 1e-3);
        float *o = &output[b * BLOCK];
        sink->process(&o, BLOCK, osc);
        sink->send();
        peer.tick();
        const float *i = &input[b * BLOCK];
        source->process(&i, BLOCK, osc);
        source->send();
    }
    std::ofstream(argv[3], std::ios::binary).write((char *)output.data(), output.size() * 4);
    fprintf(stderr, "final buffer %.1f ms\n", peer.buffer);
}
