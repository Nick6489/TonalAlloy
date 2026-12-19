// Tonal Alloy reference harness.
// Copyright (C) 2026 Nick Giannak III and contributors. SPDX-License-Identifier: AGPL-3.0-only
//
// Links the unmodified ZL Equalizer 2 DSP headers (AGPL-3.0, (C) zsliu98) at the pinned
// commit and writes what they compute, so the Rust port is compared with measured behaviour.
//
//   harness coeffs   > coefficients.txt
//   harness parallel > parallel.txt
//   harness partial  > partial.txt
//   harness audio    > audio.txt
//   harness transitions <dir>
//   harness bench
#include <array>
#include <chrono>
#include <cstdio>
#include <cstring>
#include <fstream>
#include <random>
#include <span>
#include <string>
#include <vector>

#include "dsp/filter/iir_filter/iir_filter.hpp"
#include "dsp/filter/ideal_filter/ideal.hpp"
#include "dsp/filter/scaled_pass/scaled_pass.hpp"
#include "dsp/filter/dynamic_filter/dynamic_tdf.hpp"
#include "dsp/filter/dynamic_filter/dynamic_svf.hpp"

using namespace zldsp::filter;
using Sections = std::array<std::array<double, 5>, 16>;

static const char* kNames[] = {"peak", "low_shelf", "low_pass", "high_shelf", "high_pass", "notch",
                               "band_pass", "tilt_shelf", "flat_tilt", "all_pass", "flat_gain"};

// mt19937_64 is fully specified by the standard; std distributions are not, so scale by hand.
struct Rng {
    std::mt19937_64 engine{20261218};
    double unit() { return static_cast<double>(engine() >> 11) * 0x1p-53; }
    double log(double lo, double hi) { return lo * std::pow(hi / lo, unit()); }
    double lin(double lo, double hi) { return lo + (hi - lo) * unit(); }
};

template <class Coeff>
static void emit(const char* tag, const FilterParameters& p, const double fs) {
    Sections c{};
    const auto n = FilterDesign::updateCoeffs<Coeff>(p.filter_type, p.order, p.freq, fs, p.gain, p.q, c);
    std::printf("%s %zu", tag, n);
    for (size_t i = 0; i < n; ++i) for (const double v : c[i]) { std::printf(" %.17g", v); }
    std::printf("\n");
}

static void coeffCase(const FilterParameters& p, const double fs) {
    std::printf("case %s %zu %.17g %.17g %.17g %.17g\n", kNames[p.filter_type], p.order, fs, p.freq, p.gain, p.q);
    emit<IvantsovCoeff>("df", p, fs);
    emit<IvantsovSVFCoeff>("svf", p, fs);
    emit<IdealCoeff>("ideal", p, fs);
}

static bool valid(const FilterType t, const size_t order) {
    if (t == kFlatTilt || t == kFlatGain) { return order == 2; }
    return order > 1 || !(t == kPeak || t == kNotch || t == kBandPass);
}

static void coeffs() {
    constexpr std::array<size_t, 7> orders{1, 2, 4, 6, 8, 12, 16};
    constexpr std::array<double, 5> rates{44100, 48000, 96000, 192000, 384000};
    Rng rng;
    for (int t = 0; t <= kFlatGain; ++t) {
        const auto type = static_cast<FilterType>(t);
        for (const auto order : orders) {
            if (!valid(type, order)) { continue; }
            // hand-picked corners: band edges, Nyquist and the map bridges around it
            coeffCase({type, order, 1000.0, 6.0, 0.707}, 48000);
            coeffCase({type, order, 10.0, -30.0, 0.025}, 384000);
            coeffCase({type, order, 23995.0, 12.0, 4.0}, 48000);
            coeffCase({type, order, 24000.0, -12.0, 1.0}, 48000);
            coeffCase({type, order, 24400.0, 9.0, 0.5}, 48000);
            coeffCase({type, order, 160000.0, 30.0, 25.0}, 44100);
            for (int i = 0; i < 12; ++i) {
                const double fs = rates[static_cast<size_t>(rng.unit() * 5.0)];
                const double f = rng.log(10, 160000), g = rng.lin(-30, 30), q = rng.log(0.025, 25);
                coeffCase({type, order, f, g, q}, fs);
            }
        }
    }
}

// What Parallel::updateCoeffs designs for the bands that run beside the others.
template <class Coeff>
static void emitParallel(const char* tag, const FilterParameters& p, const double fs) {
    Sections c{};
    size_t n{};
    if (p.filter_type == kPeak) {
        n = FilterDesign::updateParallelPeakCoeffs<Coeff>(p.order, p.freq / fs, p.q, c);
    } else {
        const auto type = p.filter_type == kLowShelf ? kLowPass : kHighPass;
        n = FilterDesign::updateCoeffs<Coeff>(type, p.order, p.freq, fs, p.gain, p.q, c);
    }
    std::printf("%s %zu", tag, n);
    for (size_t i = 0; i < n; ++i) for (const double v : c[i]) { std::printf(" %.17g", v); }
    std::printf("\n");
}

// The response and not the sections, which Tonal Alloy arranges in another way.
static void partialCase(const FilterType t, const size_t order, const double fs, const double f, const double scale,
                        const double q) {
    scaled_pass::Designer<IvantsovCoeff> design{};
    design.update(t == kLowPass ? kScaledLowPass : kScaledHighPass, order, f, fs, q, scale);
    std::printf("case %s %zu %.17g %.17g %.17g %.17g\n", kNames[t], order, fs, f, scale, q);
    std::printf("response");
    for (int i = 1; i < 32; ++i) {
        const auto w = std::numbers::pi * std::pow(2.0, -0.5 * (31 - i) - 0.01);
        const auto h = scaled_pass::getResponse<IvantsovCoeff>(design.getCoefficients(), w);
        std::printf(" %.17g %.17g", h.real(), h.imag());
    }
    std::printf("\n");
}

static void partial() {
    constexpr std::array<size_t, 7> orders{1, 2, 4, 6, 8, 12, 16};
    constexpr std::array<double, 5> rates{44100, 48000, 96000, 192000, 384000};
    Rng rng;
    for (const auto type : {kLowPass, kHighPass}) {
        for (const auto order : orders) {
            for (const auto fs : rates) {
                for (const double scale : {0.0, 0.5, 1.0}) { partialCase(type, order, fs, 1000.0, scale, 0.707); }
                for (int i = 0; i < 6; ++i) {
                    const auto f = rng.log(10, 160000), scale = rng.unit(), q = rng.log(0.025, 25);
                    partialCase(type, order, fs, f, scale, q);
                }
            }
        }
    }
}

static void parallel() {
    constexpr std::array<double, 5> rates{44100, 48000, 96000, 192000, 384000};
    Rng rng;
    const auto one = [](const FilterParameters& p, const double fs) {
        std::printf("case %s %zu %.17g %.17g %.17g %.17g\n", kNames[p.filter_type], p.order, fs, p.freq, p.gain, p.q);
        emitParallel<IvantsovCoeff>("df", p, fs);
    };
    for (const auto& [type, order] : std::initializer_list<std::pair<FilterType, size_t>>{
             {kPeak, 2}, {kPeak, 4}, {kLowShelf, 1}, {kLowShelf, 2}, {kHighShelf, 1}, {kHighShelf, 2}}) {
        one({type, order, 1000.0, 6.0, 0.707}, 48000);
        one({type, order, 10.0, -30.0, 0.025}, 384000);
        // on both sides of Nyquist and inside the bridge around it
        for (const double f : {23980.0, 23990.0, 24000.0, 24200.0, 24700.0, 24800.0}) { one({type, order, f, 9.0, 1.0}, 48000); }
        one({type, order, 160000.0, 30.0, 25.0}, 44100);
        for (int i = 0; i < 24; ++i) {
            const double fs = rates[static_cast<size_t>(rng.unit() * 5.0)];
            const double f = rng.log(10, 160000), g = rng.lin(-30, 30), q = rng.log(0.025, 25);
            one({type, order, f, g, q}, fs);
        }
    }
}

template <class Filter>
static std::vector<double> run(const FilterParameters& a, const FilterParameters* b, const size_t change,
                               const std::vector<double>& in, const double fs, const size_t block) {
    auto filter = std::make_unique<Filter>();
    filter->prepare(fs, 1, block);
    filter->forceUpdate(a);
    auto x = in;
    for (size_t i = 0; i < x.size();) {
        if (b != nullptr && i == change) { filter->updateParas(*b); }
        const auto n = std::min(block, x.size() - i);
        std::array<double*, 1> ch{x.data() + i};
        filter->process(std::span<double*>(ch), n);
        i += n;
    }
    return x;
}

static void audioCase(const char* name, const FilterParameters& a, const FilterParameters* b) {
    constexpr size_t n = 768, change = 256;
    Rng rng;
    std::vector<double> in(n);
    for (auto& v : in) { v = rng.lin(-1, 1); }
    const auto line = [&](const char* s, const std::vector<double>& y) {
        std::printf("%s", s);
        for (const double v : y) { std::printf(" %.17g", v); }
        std::printf("\n");
    };
    const auto& to = b ? *b : a;
    std::printf("case %s %s %zu %.17g %.17g %.17g %.17g %.17g %.17g\n", name, kNames[a.filter_type], a.order,
                a.freq, a.gain, a.q, to.freq, to.gain, to.q);
    line("in", in);
    line("df", run<TDF<double, 16>>(a, b, change, in, 48000, 64));
    line("svf", run<SVF<double, 16>>(a, b, change, in, 48000, 64));
}

static void audio() {
    audioCase("static", {kPeak, 2, 1000, 12, 2}, nullptr);
    audioCase("static", {kLowShelf, 1, 200, -9, .707}, nullptr);
    audioCase("static", {kHighPass, 16, 80, 0, .707}, nullptr);
    audioCase("static", {kLowPass, 1, 5000, 0, .707}, nullptr);
    audioCase("static", {kPeak, 8, 3000, -18, 1.5}, nullptr);
    audioCase("static", {kFlatTilt, 2, 1000, 12, .707}, nullptr);
    audioCase("static", {kNotch, 4, 12000, 0, 3}, nullptr);
    audioCase("static", {kAllPass, 2, 700, 0, 1}, nullptr);
    audioCase("static", {kFlatGain, 2, 700, -6, 1}, nullptr);
    const FilterParameters gain{kPeak, 2, 1000, -12, 2};
    audioCase("ramp", {kPeak, 2, 1000, 12, 2}, &gain);
    const FilterParameters freq{kPeak, 2, 1300, 12, 2};
    audioCase("ramp", {kPeak, 2, 1000, 12, 2}, &freq);
    const FilterParameters q{kBandPass, 4, 1000, 0, 8};
    audioCase("ramp", {kBandPass, 4, 1000, 0, .5}, &q);
    const FilterParameters all{kHighShelf, 4, 2500, 10, 1.5};
    audioCase("ramp", {kHighShelf, 4, 2000, -10, .6}, &all);
}

static void save(const std::string& dir, const std::string& name, const std::vector<double>& y) {
    std::ofstream out(dir + "/" + name + ".f64", std::ios::binary);
    out.write(reinterpret_cast<const char*>(y.data()), static_cast<std::streamsize>(y.size() * sizeof(double)));
}

template <class Dynamic>
static std::vector<double> runDynamic(const FilterParameters& a, const FilterParameters& b, const size_t change,
                                      const std::vector<double>& in) {
    auto handler = std::make_unique<DynamicSideHandler<double>>();
    handler->prepare(48000, .041);
    auto filter = std::make_unique<Dynamic>(*handler);
    filter->prepare(48000, 1, 64);
    filter->getFilter().forceUpdate(a);
    // target == base: the dynamic gain is constant, so only the parameter change is measured
    handler->setBaseGain(a.gain);
    handler->setTargetGain(a.gain);
    auto x = in;
    std::array<double, 64> side{};
    for (size_t i = 0; i < x.size(); i += 64) {
        if (i == change) { filter->getFilter().updateParas(b); }
        side.fill(0.0);
        std::array<double*, 1> m{x.data() + i}, s{side.data()};
        filter->template processDynamic<false, true, false>(std::span<double*>(m), std::span<double*>(s), 64);
    }
    return x;
}

static void transitions(const std::string& dir) {
    constexpr size_t n = 19200, change = 9600;
    std::vector<double> in(n);
    for (size_t i = 0; i < n; ++i) { in[i] = 0.5 * std::sin(2 * std::numbers::pi * 100.0 * (double(i) + 100) / 48000.0); }
    const auto both = [&](const std::string& name, const FilterParameters& a, const FilterParameters& b) {
        save(dir, name + "_df", run<TDF<double, 16>>(a, &b, change, in, 48000, 64));
        save(dir, name + "_svf", run<SVF<double, 16>>(a, &b, change, in, 48000, 64));
    };
    both("type", {kPeak, 2, 100, 12, 1}, {kLowShelf, 2, 100, 12, 1});
    both("slope", {kLowShelf, 2, 200, 12, .707}, {kLowShelf, 4, 200, 12, .707});
    both("gain", {kPeak, 2, 100, 0, 1}, {kPeak, 2, 100, 12, 1});
    both("freq", {kPeak, 2, 100, 12, 1}, {kPeak, 2, 1000, 12, 1});
    both("q", {kPeak, 2, 150, 12, .5}, {kPeak, 2, 150, 12, 8});
    const FilterParameters a{kPeak, 2, 100, 12, 1}, b{kPeak, 2, 1000, 12, 1};
    save(dir, "freq_dynamic_df", runDynamic<DynamicTDF<double, 16>>(a, b, change, in));
    save(dir, "freq_dynamic_svf", runDynamic<DynamicSVF<double, 16>>(a, b, change, in));
    // the controller swaps output for input at a block boundary when a band is bypassed
    auto x = run<TDF<double, 16>>(a, nullptr, 0, in, 48000, 64);
    std::copy(in.begin() + change, in.end(), x.begin() + change);
    save(dir, "bypass_df", x);
}

template <class Filter>
static void benchOne(const char* name, const FilterParameters& p, const size_t bands, const bool smooth) {
    constexpr size_t block = 512, blocks = 2000;
    std::vector<std::unique_ptr<Filter>> filters;
    for (size_t i = 0; i < bands; ++i) {
        auto& f = filters.emplace_back(std::make_unique<Filter>());
        f->prepare(48000, 2, block);
        auto q = p;
        q.freq = p.freq * (1.0 + 0.05 * double(i));
        f->forceUpdate(q);
    }
    Rng rng;
    std::vector<double> src(block), l(block), r(block);
    for (auto& v : src) { v = rng.lin(-.1, .1); }
    double best = 1e30, sink = 0;
    for (int rep = 0; rep < 7; ++rep) {
        const auto t0 = std::chrono::steady_clock::now();
        for (size_t b = 0; b < blocks; ++b) {
            l = src; r = src;
            std::array<double*, 2> ch{l.data(), r.data()};
            for (auto& f : filters) {
                // a new Q target each block keeps the filter redesigning for (at least) 48 samples
                if (smooth) { f->setQ(b % 2 ? 1.0 : 2.0); }
                f->process(std::span<double*>(ch), block);
            }
            sink += l[0] + r[block - 1];
        }
        const std::chrono::duration<double, std::nano> dt = std::chrono::steady_clock::now() - t0;
        best = std::min(best, dt.count() / double(block * blocks));
    }
    std::printf("%-28s %9.2f ns/frame  (%g)\n", name, best, sink * 0);
}

int main(int argc, char** argv) {
    const std::string mode = argc > 1 ? argv[1] : "";
    if (mode == "coeffs") { coeffs(); }
    else if (mode == "parallel") { parallel(); }
    else if (mode == "partial") { partial(); }
    else if (mode == "audio") { audio(); }
    else if (mode == "transitions" && argc > 2) { transitions(argv[2]); }
    else if (mode == "bench") {
        const FilterParameters peak{kPeak, 2, 500, 6, 1}, hp{kHighPass, 16, 80, 0, .707};
        benchOne<TDF<double, 16>>("df peak12 x1", peak, 1, false);
        benchOne<TDF<double, 16>>("df peak12 x24", peak, 24, false);
        benchOne<SVF<double, 16>>("svf peak12 x24", peak, 24, false);
        benchOne<TDF<double, 16>>("df highpass96 x1", hp, 1, false);
        benchOne<SVF<double, 16>>("svf highpass96 x1", hp, 1, false);
        benchOne<TDF<double, 16>>("df peak12 x24 Q-ramp", peak, 24, true);
    } else { std::fprintf(stderr, "usage: harness coeffs|parallel|partial|audio|transitions <dir>|bench\n"); return 2; }
    return 0;
}
