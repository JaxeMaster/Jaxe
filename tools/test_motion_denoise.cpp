// Run the actual 34fb51b8 temporal pass on a moving road and stationary controls.
// cl /nologo /std:c++17 /EHsc tools/test_motion_denoise.cpp d3d12.lib dxgi.lib
#include <array>
#include <cmath>
#include <cstdio>
#include <cstring>
#include <d3d12.h>
#include <dxgi1_6.h>
#include <fstream>
#include <string>
#include <vector>
#include <wrl/client.h>
using Microsoft::WRL::ComPtr;
using Res = ComPtr<ID3D12Resource>;
using U = unsigned;
struct Pixel {
    float x, y, z, w;
};
constexpr U W = 64, H = 32, pitch = W * sizeof(Pixel);
using Plane = std::array<Pixel, W * H>;
void check(HRESULT h) {
    if (FAILED(h)) {
        printf("HRESULT %08x\n", U(h));
        exit(2);
    }
}
int main(int argc, char **argv) {
    // --borg <original.dxil> <filtered.dxil> compares the same temporal variant.
    bool borg = argc == 4 && !strcmp(argv[1], "--borg");
    if (argc != 1 && !borg)
        return 2;
    ComPtr<IDXGIFactory6> factory;
    check(CreateDXGIFactory1(IID_PPV_ARGS(&factory)));
    ComPtr<IDXGIAdapter1> gpu;
    check(factory->EnumAdapterByGpuPreference(0, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE, IID_PPV_ARGS(&gpu)));
    DXGI_ADAPTER_DESC1 ad{};
    gpu->GetDesc1(&ad);
    printf("%ls\n", ad.Description);
    ComPtr<ID3D12Device> d;
    check(D3D12CreateDevice(gpu.Get(), D3D_FEATURE_LEVEL_12_0, IID_PPV_ARGS(&d)));
    D3D12_COMMAND_QUEUE_DESC qd{};
    ComPtr<ID3D12CommandQueue> queue;
    check(d->CreateCommandQueue(&qd, IID_PPV_ARGS(&queue)));
    D3D12_DESCRIPTOR_HEAP_DESC hd{D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, 606786,
                                  D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE};
    ComPtr<ID3D12DescriptorHeap> heap;
    check(d->CreateDescriptorHeap(&hd, IID_PPV_ARGS(&heap)));
    auto slot = [&](U i) {
        auto h = heap->GetCPUDescriptorHandleForHeapStart();
        h.ptr += size_t(i) * d->GetDescriptorHandleIncrementSize(hd.Type);
        return h;
    };
    D3D12_ROOT_PARAMETER params[3]{};
    params[0].ParameterType = D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS;
    params[0].Constants = {0, 0, 8};
    for (U i = 1; i < 3; i++) {
        params[i].ParameterType = D3D12_ROOT_PARAMETER_TYPE_SRV;
        params[i].Descriptor = {251 + i, 1};
    }
    D3D12_STATIC_SAMPLER_DESC ss[2]{};
    for (U i = 0; i < 2; i++) {
        auto &s = ss[i];
        s.ShaderRegister = i;
        s.MaxLOD = 12;
        s.MaxAnisotropy = 1;
        s.ComparisonFunc = D3D12_COMPARISON_FUNC_ALWAYS;
        s.AddressU = s.AddressV = s.AddressW = D3D12_TEXTURE_ADDRESS_MODE_CLAMP;
        s.Filter = D3D12_FILTER_MIN_MAG_MIP_POINT;
    }
    D3D12_ROOT_SIGNATURE_DESC rd{3, params, 2, ss,
                                 D3D12_ROOT_SIGNATURE_FLAG_CBV_SRV_UAV_HEAP_DIRECTLY_INDEXED};
    ComPtr<ID3DBlob> blob;
    check(D3D12SerializeRootSignature(&rd, D3D_ROOT_SIGNATURE_VERSION_1, &blob, nullptr));
    ComPtr<ID3D12RootSignature> root;
    check(d->CreateRootSignature(0, blob->GetBufferPointer(), blob->GetBufferSize(), IID_PPV_ARGS(&root)));
    std::vector<Res> keep;
    auto alloc = [&](D3D12_HEAP_TYPE type, bool tex, bool out) {
        D3D12_HEAP_PROPERTIES hp{type};
        D3D12_RESOURCE_DESC desc{tex ? D3D12_RESOURCE_DIMENSION_TEXTURE2D : D3D12_RESOURCE_DIMENSION_BUFFER,
                                 0,
                                 tex ? W : sizeof(Plane),
                                 tex ? H : 1,
                                 1,
                                 1,
                                 tex ? DXGI_FORMAT_R32G32B32A32_FLOAT : DXGI_FORMAT_UNKNOWN,
                                 {1, 0},
                                 tex ? D3D12_TEXTURE_LAYOUT_UNKNOWN : D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                                 out ? D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS : D3D12_RESOURCE_FLAG_NONE};
        Res r;
        check(d->CreateCommittedResource(&hp, D3D12_HEAP_FLAG_NONE, &desc,
                                         type == D3D12_HEAP_TYPE_UPLOAD ? D3D12_RESOURCE_STATE_GENERIC_READ
                                         : out ? D3D12_RESOURCE_STATE_UNORDERED_ACCESS
                                               : D3D12_RESOURCE_STATE_COPY_DEST,
                                         nullptr, IID_PPV_ARGS(&r)));
        keep.push_back(r);
        return r.Get();
    };
    auto upload = [&](const void *p, size_t n) {
        auto r = alloc(D3D12_HEAP_TYPE_UPLOAD, false, false);
        void *m;
        check(r->Map(0, nullptr, &m));
        memcpy(m, p, n);
        r->Unmap(0, nullptr);
        return r;
    };
    auto foot = [](ID3D12Resource *r) {
        D3D12_TEXTURE_COPY_LOCATION loc{r, D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT};
        loc.PlacedFootprint = {0, {DXGI_FORMAT_R32G32B32A32_FLOAT, W, H, 1, pitch}};
        return loc;
    };
    int failures = 0;
    // Compare each optional path to the same unfiltered temporal shader.
    const char *variants[] = {"fast", "", "stability"};
    const char *plain[] = {"fast-cs", "radeon-lighting/lighting-history",
                           "radeon-lighting/lighting-history/stability"};
    const char *filters[] = {"", "motion-denoise", "spatial-denoise", "hybrid-denoise"};
    constexpr U modes = 95;
    std::vector<Plane> control(modes);
    Plane motionOnly{};
    for (U arg = 0; arg < (borg ? 2 : 12); arg++) {
        U variant = arg / 4, filter = arg % 4;
        bool spatial = (filter & 2) != 0, moving = (filter & 1) != 0;
        std::string folder = filter ? filters[filter] : plain[variant];
        if (filter && *variants[variant])
            folder += std::string("/") + variants[variant];
        std::string file = "target/shader-replace/" + folder + "/34fb51b8a0312e82.compute.dxil";
        if (borg)
            file = argv[2 + arg];
        std::ifstream f(file, std::ios::binary);
        if (!f) {
            printf("Build jaxe first. Missing %s\n", file.c_str());
            return 2;
        }
        std::vector<char> bytes{std::istreambuf_iterator<char>(f), {}};
        D3D12_COMPUTE_PIPELINE_STATE_DESC pd{};
        pd.pRootSignature = root.Get();
        pd.CS = {bytes.data(), bytes.size()};
        ComPtr<ID3D12PipelineState> pso;
        check(d->CreateComputePipelineState(&pd, IID_PPV_ARGS(&pso)));
        printf("%s (%zu bytes)\n", borg ? file.c_str() : folder.c_str(), bytes.size());
        // 0: a foreground object moved away from the top half, the camera
        // moves over fresh history below. 1: stationary with no foreground.
        // 2: history disabled. 3: long valid history even while moving.
        // 4/5: a moving/parked foreground over stationary road with young, valid history.
        // 6/7/8/9: a half-resolution outlier, stationary control, class mismatch and line.
        // 10/11: parked diffuse/specular. 12/13: same with long history.
        // 14: a missing probe. 15: a material seam. 16: a specular mask edge.
        // 17/18: long and short contact lines. 19: moving nonzero cluster.
        // 20: missing specular probe. 21: intentional black specular sample.
        // 22/23: broad body shadow and darker tire contacts in diffuse/specular.
        // 24/25: isolated normal/depth breaks. 26/27: single real outliers.
        // 28-40: a patch of old, darker light on otherwise stable shaded road.
        // Departing, parked, approaching, current contact, glint, coplanar,
        // material seam, young trail, distant trail, camera pan, parallax,
        // a moving receiver and a departing vehicle during camera translation.
        // 41-43: feed back the actual diffuse output for three more frames
        // once the truck has left and the camera has stopped moving.
        // 44-49: old shadow and fresh speckles in shade. Settled and young
        // history, a matching contact, still darker now, a line and a glint.
        // 50-59: young speckled history on level road after the caster
        // leaves the search radius. Check settled history, a contact line,
        // depth and material edges, a glint, a normal break, a missing probe,
        // uniform old light and unrelated history behind a depth discontinuity.
        // 60-63: mixed dark and light neighbours on newly visible pavement,
        // then the same patch with history. Test diffuse and specular separately.
        // 64-75: age, normal, class, depth, specular mask, glint, line, edge,
        // missing probe, black specular, low visibility and bright history.
        // 76-77: confirmed dark contact and just two dim reflection samples.
        // 78-80: one noisy tap, one dim but accepted tap, and a stale reflection.
        // 81-90: a line through the noisy tap, occlusion, a broad edge, a seam,
        // stale-only specular, stable specular, a mask edge, a glint, an old
        // surface and a new patch surrounded by a different lighting level.
        // 91-94: one previous observation, a short line along the sampling
        // direction, a diagonal contact and a weak reflection change.
        Plane lastDiffuse{};
        constexpr U borgCases = 18;
        static_assert(3 * borgCases <= modes);
        // Exercise diffuse, primary reflection and translucent reflection separately.
        for (U mode = 0; mode < (borg ? 3 * borgCases : modes); mode++) {
            const U test = mode % borgCases;
            const bool trans = borg && mode >= 2 * borgCases;
            const bool floatLight = borg && test >= 14 && test <= 16;
            bool packed = mode >= 6 && mode <= 9;
            bool spec = mode == 11 || mode == 13 || mode == 16 || mode == 20 ||
                        mode == 21 || mode == 23 || mode == 27 || mode == 61 ||
                        mode == 63 || mode == 68 || mode == 69 || mode == 73 || mode == 77 ||
                        mode == 80 || (mode >= 85 && mode <= 88) || mode == 94;
            if (borg) {
                spec = mode >= borgCases && !trans;
                packed = false;
            }
            keep.clear();
            ComPtr<ID3D12CommandAllocator> ca;
            check(d->CreateCommandAllocator(qd.Type, IID_PPV_ARGS(&ca)));
            ComPtr<ID3D12GraphicsCommandList> cl;
            check(d->CreateCommandList(0, qd.Type, ca.Get(), pso.Get(), IID_PPV_ARGS(&cl)));
            auto transition = [&](ID3D12Resource *r, D3D12_RESOURCE_STATES a, D3D12_RESOURCE_STATES b) {
                D3D12_RESOURCE_BARRIER bar{};
                bar.Transition = {r, 0, a, b};
                cl->ResourceBarrier(1, &bar);
            };
            U tables[512]{}, shifts[256]{}, ud[8]{};
            ud[5] = 256 * 32;
            U *a = tables, *b = tables + 256, next = 1;
            auto buf = [&](U &i, const std::array<U, 1024> &value) {
                i = next++;
                auto r = upload(value.data(), sizeof(value));
                D3D12_SHADER_RESOURCE_VIEW_DESC v{};
                v.ViewDimension = D3D12_SRV_DIMENSION_BUFFER;
                v.Shader4ComponentMapping = D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING;
                v.Format = DXGI_FORMAT_R32_TYPELESS;
                v.Buffer.NumElements = 1024;
                v.Buffer.Flags = D3D12_BUFFER_SRV_FLAG_RAW;
                d->CreateShaderResourceView(r, &v, slot(i));
            };
            auto tex = [&](U &i, const Plane &v) {
                i = next++;
                auto r = alloc(D3D12_HEAP_TYPE_DEFAULT, true, false);
                D3D12_TEXTURE_COPY_LOCATION dst{r};
                auto src = foot(upload(v.data(), sizeof(v)));
                cl->CopyTextureRegion(&dst, 0, 0, 0, &src, nullptr);
                transition(r, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE);
                d->CreateShaderResourceView(r, nullptr, slot(i));
            };
            auto bits = [](float x) {
                U n;
                memcpy(&n, &x, 4);
                return n;
            };
            auto fl = [](U x) {
                float y;
                memcpy(&y, &x, 4);
                return y;
            };
            std::array<U, 1024> mainCB{}, cam{}, exp{}, prev{}, tile{};
            mainCB[4] = bits(W);
            mainCB[5] = bits(H);
            mainCB[6] = bits(1.f / W);
            mainCB[7] = bits(1.f / H);
            mainCB[8] = borg || mode != 2;
            mainCB[11] = borg && !floatLight;
            mainCB[31] = mainCB[66] = bits(100);
            mainCB[33] = mainCB[34] = 15;
            mainCB[35] = bits(1);
            mainCB[84] = mainCB[89] = mainCB[94] = bits(1);
            mainCB[122] = bits(1);
            cam[2] = bits(1);
            cam[4] = cam[8] = cam[12] = bits(1);
            cam[19] = cam[20] = bits(1);
            prev[104] = prev[109] = prev[115] = bits(1);
            if (!borg && (mode == 38 || mode == 40)) prev[117] = bits(-16.f / H);
            exp[0] = exp[1] = bits(1);
            tile[630] = tile[631] = 1;
            buf(b[28], mainCB);
            buf(b[0], cam);
            buf(b[27], prev);
            buf(a[123], tile);
            std::array<U, 1024> tonemap{};
            if (borg) {
                tonemap[36] = bits(1);
                tonemap[168] = !floatLight;
            }
            buf(a[120], tonemap);
            buf(a[23], exp);
            // Different exposures must still compare the same radiance.
            if (borg && (test == 1 || test == 3))
                exp[0] = bits(1.f / 16);
            buf(a[38], exp);
            Plane depth{}, normal{}, motion{}, mat{}, diff{}, prevZ{}, prevNorm{}, meta{}, prevDiff{},
                rough{}, mask{}, halfLight{}, flags{};
            for (U y = 0; !borg && y < H; y++)
                for (U x = 0; x < W; x++) {
                    U j = y * W + x;
                    bool parked = mode == 1, settled = mode == 3;
                    float l = x < 32 ? .4f : .05f;
                    if ((x == 0 && y == 0) || (x == 7 && y == 7) || (x == 10 && y == 21) ||
                        (x == 24 && y == 20))
                        l = 0;
                    if (x >= 17 && x <= 18 && y >= 7 && y <= 8)
                        l = 1;
                    if (x >= 40 && x < 48)
                        l = .6f;
                    if (x == 43 && y == 12)
                        l = 0; // material mismatch
                    if (x == 53 && y == 12)
                        l = 0; // depth break
                    if (x == 60 && y == 12)
                        l = 0; // opposite normal
                    if (y == 13 && x >= 5 && x <= 25)
                        l = 0; // thin contact line
                    diff[j] = {l, l, l, 0};
                    depth[j].x = x == 53 && y == 12 ? .75f : .5f;
                    normal[j] = {0, 8.f / 255.f, 128.f / 255.f, 0};
                    if (x == 60 && y == 12)
                        normal[j] = {1, 1, 1, 0};
                    if (x == 43 && y == 12)
                        mat[j].y = fl(1);
                    rough[j].x = fl(15);
                    prevNorm[j] = {.5f, .5f, 0, 0};
                    prevZ[j].x = settled || y >= 16 ? 2.f : parked ? 0.f : 1.f;
                    prevDiff[j] = {.4f, .4f, .4f, 0};
                    meta[j].x = fl(settled || y >= 24 ? 10 : 1);
                    motion[j].x = parked || y < 16 ? 0 : 1.f / W;
                    if (mode >= 4) {
                        bool car = !packed && x >= 5 && x <= 13 && y >= 2 && y <= 4;
                        bool cluster = x >= 8 && x <= 10 && y >= 8 && y <= 10;
                        bool remote = x == 24 && y == 9;
                        float c = !packed && (cluster || remote) ? 0.f : .4f;
                        diff[j] = {c, c, c, 0};
                        depth[j].x = car ? .25f : .5f;
                        motion[j].x = car && (mode == 4 || mode == 19) ? 3.f / W : 0;
                        prevZ[j].x = packed ? (mode == 7 ? 0.f : 1.f) : car ? 4.f / 3.f : 2.f;
                        mat[j].y = fl(mode == 8 && x == 8 && y == 8 ? 1 : 0);
                        bool line = mode == 9 && x >= 3 && x <= 8;
                        halfLight[j].x = fl((x == 4 || line) && y == 4 ? 0xffc0u : 0xffffu);
                        if (mode >= 10) {
                            bool center = x == 9 && y == 9;
                            bool stripe = x == 9 || x == y || y == 20;
                            bool shortLine = (y == 9 && x >= 7 && x <= 11) ||
                                             (x == y + 24 && x >= 30 && x <= 34);
                            bool hole = (mode == 14 || mode == 20) && center;
                            bool dark = mode == 17 ? stripe : mode == 18 ? shortLine :
                                        (mode <= 13 || mode == 19) ? cluster : center;
                            float value = (hole || (mode == 21 && center)) ? 0.f : dark ? .05f : .4f;
                            if (mode == 22 || mode == 23) {
                                bool body = x >= 5 && x <= 14 && y >= 7 && y <= 13;
                                bool tire = (x == 6 || x == 13) && (y == 8 || y == 12);
                                value = tire ? 0.f : body ? .05f : .4f;
                            }
                            if (mode == 24 && center) normal[j] = {1, 1, 1, 0};
                            if (mode == 25 && center) depth[j].x = .75f;
                            diff[j] = {value, value, value, 0};
                            if (hole) rough[j].x = fl(128);
                            if (mode == 15 && center) mat[j].y = fl(1);
                            if (spec) {
                                flags[j].y = fl(mode != 16 || center ? 4 : 0);
                                prevZ[j].x *= -1;
                            }
                            if (mode == 12 || mode == 13) meta[j].x = fl(10);
                            if (mode >= 78) {
                                bool dim = x == 9 && y == 7;
                                if (mode == 81) dim = y == 7;
                                if (mode == 83) dim = y <= 7;
                                if (mode == 90 && (x < 6 || x > 12 || y < 6 || y > 12)) dim = true;
                                if (mode == 92) dim = x == 9 && y >= 5 && y <= 7;
                                if (mode == 93) dim = x == y + 2 && y >= 5 && y <= 7;
                                float now = dim ? (mode == 79 ? .056f : .044f) : .068f;
                                float old = center && mode != 85 ? .02f : now;
                                diff[j] = {now, now, now, 0};
                                prevDiff[j] = {old, old, old, 0};
                                prevZ[j].x = spec ? -2.f : 2.f;
                                meta[j].x = fl(mode == 89 ? 10 : mode == 91 ? 1 : 3);
                                rough[j].x = fl(mode == 82 ? 63 : 127);
                                if (mode == 84 && dim) mat[j].y = fl(1);
                                flags[j].y = fl(spec && !(mode == 87 && dim) ? 4 : 0);
                            } else if (mode >= 60) {
                                bool neighbour = x == 10 && y == 9;
                                bool low = center || neighbour || (x == 9 && y == 10) ||
                                           (x == 8 && y == 8);
                                if (mode == 70) low = x == y;
                                if (mode == 71) low = x <= 9;
                                if (mode == 77) low = neighbour || (x == 8 && y == 8);
                                float now = low ? .05f : .08f;
                                if (mode == 69 && center) now = 1.f;
                                if (mode == 73 && center) now = 0;
                                float old = mode == 75 ? .10f : mode == 76 ? now : .035f;
                                diff[j] = {now, now, now, 0};
                                prevDiff[j] = {old, old, old, 0};
                                meta[j].x = fl(mode == 64 ? 10 : 3);
                                rough[j].x = fl(!center || mode == 74 ? 15 : mode == 72 ? 255 : 127);
                                depth[j].x = mode == 67 && neighbour ? .25f : .5f;
                                prevZ[j].x = mode == 62 || mode == 63 || mode == 64 || mode == 75 || mode == 76
                                    ? (spec ? -2.f : 2.f) : 0.f;
                                if (mode == 65 && neighbour) normal[j] = {1, 1, 1, 0};
                                if (mode == 66 && neighbour) mat[j].y = fl(1);
                                if (mode == 68 && neighbour) flags[j].y = 0;
                            } else if (mode >= 50) {
                                bool wake = x >= 18 && x < 42 && y >= 5 && y < 13;
                                float current = (mode == 52 && y == 7) ? .02f :
                                                (mode == 55 && center) ? .3f : .068f;
                                float history = current;
                                if (mode <= 51 && wake) history = .024f + .008f * ((x + 3 * y) % 5);
                                if ((mode >= 52 && center) || mode == 58) history = .023f;
                                diff[j] = {current, current, current, 0};
                                prevDiff[j] = {history, history, history, 0};
                                meta[j].x = fl(mode == 51 ? 10 : 3);
                                depth[j].x = .5f;
                                prevZ[j].x = mode == 59 && !center ? 1.f : 2.f;
                                if (x == 11 && y == 9) {
                                    if (mode == 53) depth[j].x = .25f;
                                    if (mode == 54) mat[j].y = fl(1);
                                    if (mode == 56) normal[j] = {1, 1, 1, 0};
                                }
                                if (mode == 57 && center) rough[j].x = fl(128);
                            } else if (mode >= 28) {
                                // The road is still visible and has valid history. Only
                                // its lighting changes. Motion maps current to previous.
                                bool feedback = mode >= 41 && mode <= 43;
                                bool truck = !feedback && x >= 5 && x <= 13 && y >= 2 && y <= 4;
                                U row = mode == 36 ? 17 : 9;
                                bool trail = x >= 8 && x <= 10 && y + 1 >= row && y <= row + 1;
                                float road = .08f;
                                float now = mode == 31 && trail ? .01f :
                                            mode == 32 && !trail ? .01f : road;
                                U shift = mode == 38 || mode == 40 ? 4 : mode == 37 ? 3 : mode == 39 ? 2 : 0;
                                bool oldTrail = x >= 8 && x <= 10 && y + 1 >= row + shift && y <= row + shift + 1;
                                float old = oldTrail || mode == 32 ? .01f : now;
                                if (mode >= 44) {
                                    bool patch = mode == 48 ? x == 9 : trail;
                                    now = patch ? .035f : .08f;
                                    old = patch ? .01f : now;
                                    if (mode == 46) old = now;
                                    if (mode == 47 && patch) old = .042f;
                                    if (mode == 49 && patch) now = .30f;
                                }
                                diff[j] = {now, now, now, 0};
                                prevDiff[j] = {old, old, old, 0};
                                meta[j].x = fl(mode == 35 || mode == 45 ? 1 : 10);
                                bool front = truck && mode != 33;
                                depth[j].x = front ? .25f : .5f;
                                prevZ[j].x = front ? 4.f / 3.f : 2.f;
                                motion[j].y = truck && mode != 29 ? (mode == 30 ? -3.f : 3.f) / H : 0;
                                if (mode == 37) motion[j].y = 3.f / H;
                                if (mode == 38) motion[j].y = (truck ? 6.f : 4.f) / H;
                                if (mode == 39) motion[j].y = (truck ? 5.f : 2.f) / H;
                                if (mode == 40) motion[j].y = (truck ? 9.f : 4.f) / H;
                                if (mode == 34 && !trail) mat[j].y = fl(1);
                                if (feedback) {
                                    prevDiff[j] = lastDiffuse[j];
                                    meta[j].x = fl(10 + mode - 40);
                                }
                            }
                        }
                    }
                }
            // Same surface, with one extreme RGB9E5 history sample. Test a
            // still and moving camera, then controls that must keep their light.
            if (borg) {
                const Pixel gray{.25f, .25f, .25f, 0}, green{0, 65408, 0, 0};
                const U seed = 22 * W + 32;
                diff.fill(gray);
                prevDiff.fill(test == 1 || test == 3 ? Pixel{4, 4, 4, 0} : gray);
                depth.fill({.5f});
                normal.fill({0, 8.f / 255.f, 128.f / 255.f, 0});
                mat.fill({});
                rough.fill({fl(15)});
                prevNorm.fill({.5f, .5f});
                prevZ.fill({spec ? -2.f : 2.f});
                meta.fill({fl(10)});
                flags.fill({0, fl(spec ? 4 : trans ? 8 : 0)});
                motion.fill(test == 1 ? Pixel{.5f / W, .5f / H} : Pixel{});
                prevDiff[seed] = green;
                if (test == 2) diff[seed] = green;
                if (test == 3) diff[seed + 1] = {0, 4088, 0};
                if (test == 4) prevDiff[seed] = {65408, 65408, 65408};
                if (test == 5) prevDiff[seed] = {65408, 0, 0};
                if (test == 6) prevDiff[seed] = {0, .75f, 0};
                if (test == 7) prevDiff[seed] = gray;
                // One RGB9E5 increment across the old 4:1 cutoff. A moving
                // emitter of the same colour must retain its prior sample.
                if (test == 8 || test == 9) prevDiff[seed] = {16384, 65408, 0};
                if (test == 9) diff[seed + 1] = prevDiff[seed];
                if (test == 10) prevDiff[seed] = {0, 65408, 16384};
                if (test == 11) prevDiff[seed] = {65408, 65408, 0};
                if (test == 12 || test == 13 || test == 17) {
                    // Same neutral highlight. Positive depth records that the
                    // previous surface didn't write primary reflection history.
                    prevDiff[seed] = {16, 16, 16};
                    if (test != 13) prevZ[seed].x = 2.f;
                    if (test == 17) motion.fill({.5f / W, .5f / H});
                }
                if (floatLight) {
                    prevDiff[seed] = gray;
                    if (test == 14) diff[seed].y = NAN;
                    if (test == 15) diff[seed].y = INFINITY;
                    if (test == 16) prevDiff[seed].y = NAN;
                }
            }
            mask[0].x = 0;
            if (!borg) mask[W + 1].x = 1;
            tex(a[86], depth);
            tex(a[56], mask);
            tex(a[58], mat);
            tex(a[65], motion);
            Plane lut{};
            if (borg) lut[0].x = 1;
            tex(a[80], lut);
            tex(b[1], prevZ);
            tex(b[2], normal);
            tex(b[4], meta);
            tex(b[6], rough);
            tex(b[9], prevDiff);
            tex(b[12], halfLight);
            tex(b[14], prevNorm);
            tex(b[15], diff);
            if (trans) {
                tex(b[3], diff);
                tex(b[13], prevDiff);
            } else {
                tex(b[3], {});
            }
            tex(b[8], flags);
            if (spec) {
                if (mode == 85) prevDiff[9 * W + 9] = {.02f, .02f, .02f, 0};
                if (mode == 86) prevDiff[9 * W + 9] = {.068f, .068f, .068f, 0};
                if (mode == 88) diff[9 * W + 9] = {.8f, .8f, .8f, 0};
                if (mode == 94) prevDiff[9 * W + 9] = {.05f, .05f, .05f, 0};
                tex(b[5], prevDiff);
                tex(b[11], diff);
            }
            for (U n = 5; n <= 13; n++)
                if (!b[n])
                    tex(b[n], {});
            ID3D12Resource *out = nullptr;
            for (U i = 16; i <= 26; i++) {
                auto r = alloc(D3D12_HEAP_TYPE_DEFAULT, true, true);
                b[i] = next++;
                d->CreateUnorderedAccessView(r, nullptr, nullptr, slot(b[i]));
                U output = floatLight ? (spec ? 24 : trans ? 21 : 22)
                         : borg ? (spec ? 19 : trans ? 20 : 23)
                         : packed ? 26 : spec ? 24 : 22;
                if (i == output)
                    out = r;
            }
            // D3D12 committed resources are zero initialized unless CREATE_NOT_ZEROED is used.
            auto stats = alloc(D3D12_HEAP_TYPE_DEFAULT, false, true);
            D3D12_UNORDERED_ACCESS_VIEW_DESC raw{};
            raw.Format = DXGI_FORMAT_R32_TYPELESS;
            raw.ViewDimension = D3D12_UAV_DIMENSION_BUFFER;
            raw.Buffer.NumElements = sizeof(Plane) / 4;
            raw.Buffer.Flags = D3D12_BUFFER_UAV_FLAG_RAW;
            d->CreateUnorderedAccessView(stats, nullptr, &raw, slot(606785));
            auto tab = upload(tables, sizeof(tables));
            auto shift = upload(shifts, sizeof(shifts));
            ID3D12DescriptorHeap *heaps[] = {heap.Get()};
            cl->SetDescriptorHeaps(1, heaps);
            cl->SetComputeRootSignature(root.Get());
            cl->SetComputeRoot32BitConstants(0, 8, ud, 0);
            cl->SetComputeRootShaderResourceView(1, tab->GetGPUVirtualAddress());
            cl->SetComputeRootShaderResourceView(2, shift->GetGPUVirtualAddress());
            cl->Dispatch(W / 8, H / 4, 1);
            transition(out, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_SOURCE);
            auto rb = alloc(D3D12_HEAP_TYPE_READBACK, false, false);
            auto dst = foot(rb);
            D3D12_TEXTURE_COPY_LOCATION src{out};
            cl->CopyTextureRegion(&dst, 0, 0, 0, &src, nullptr);
            check(cl->Close());
            ID3D12CommandList *lists[] = {cl.Get()};
            queue->ExecuteCommandLists(1, lists);
            ComPtr<ID3D12Fence> fence;
            check(d->CreateFence(0, D3D12_FENCE_FLAG_NONE, IID_PPV_ARGS(&fence)));
            check(queue->Signal(fence.Get(), 1));
            check(fence->SetEventOnCompletion(1, nullptr));
            check(d->GetDeviceRemovedReason());
            Pixel *data;
            check(rb->Map(0, nullptr, (void **)&data));
            if (floatLight) {
                U invalid = 0;
                for (U j = 0; j < W * H; ++j) {
                    Pixel c = data[j];
                    // A missing input can darken the affected channel slightly.
                    // No black holes, non-finite RGB or leaking bright pixels.
                    for (float channel : {c.x, c.y, c.z})
                        invalid += !std::isfinite(channel) || channel < .2f || channel > .3f;
                }
                printf("borg shader %u case %u invalid channels %u\n", arg, mode, invalid);
                if (arg && invalid) failures++;
                rb->Unmap(0, nullptr);
                continue;
            }
            if (borg) {
                U bright = 0;
                for (U j = 0; j < W * H; ++j) {
                    U word = bits(data[j].x);
                    float g = ldexpf(float((word >> 9) & 511), int(word >> 27) - 24);
                    bright += g > 1.f;
                }
                printf("borg shader %u case %u bright %u\n", arg, mode, bright);
                if (arg == 0)
                    memcpy(control[mode].data(), data, sizeof(Plane));
                if ((test == 2 || test == 3 || test == 9 || test == 13) && !bright)
                    failures++;
                const bool staleSpec = spec && (test == 12 || test == 17);
                if (test <= 1 || test == 8 || test == 10 || staleSpec) {
                    const auto &clean = control[mode - test + 7];
                    // The Radeon lighting path already ignores positive-depth specular taps.
                    if (arg == 0 ? !staleSpec && !bright : memcmp(clean.data(), data, sizeof(Plane)) != 0)
                        failures++;
                } else if (arg && memcmp(control[mode].data(), data, sizeof(Plane)) != 0) {
                    failures++;
                }
                rb->Unmap(0, nullptr);
                continue;
            }
            auto at = [&](U x, U y) { return data[y * W + x].x; };
            if (packed)
                printf("mode %u half 0x%04x\n", mode, bits(at(4, 4)));
            else if (mode >= 4)
                printf("mode %u cluster %.4f remote %.4f\n", mode, at(9, 9), at(24, 9));
            else
                printf("mode %u dark %.4f 2x2 %.4f young %.4f edge %.4f/%.4f class %.4f depth %.4f normal %.4f "
                   "skip %.4f\n",
                   mode, at(7, 7), at(17, 7), at(10, 21), at(31, 7), at(32, 7), at(43, 12), at(53, 12),
                   at(60, 12), at(24, 20));
            if (mode == 19 && filter == 1)
                memcpy(motionOnly.data(), data, sizeof(Plane));
            if (mode == 19 && filter == 3 && memcmp(motionOnly.data(), data, sizeof(Plane)) != 0) {
                printf("hybrid filtered the moving cluster twice\n");
                failures++;
            }
            if (filter == 0) {
                memcpy(control[mode].data(), data, sizeof(Plane));
                if (mode == 0 && (at(7, 7) != 0 || at(17, 7) != 1 || fabsf(at(10, 21) - .2f) > .001f))
                    failures++;
                if ((mode == 4 && fabsf(at(9, 9) - .2f) > .001f) ||
                    (packed && (bits(at(4, 4)) & 63u) != 0))
                    failures++;
            } else {
                for (U y = 0; y < (packed ? H / 2 : H); y++)
                    for (U x = 0; x < (packed ? W / 2 : W); x++) {
                        bool single = mode == 0 && ((x == 7 && y == 7) || (x == 10 && y == 21));
                        bool block = mode == 0 && x >= 17 && x <= 18 && y >= 7 && y <= 8;
                        bool cluster = (mode == 4 || mode == 19) && x >= 8 && x <= 10 && y >= 8 && y <= 10;
                        bool parked = ((mode >= 10 && mode <= 13) || mode == 19) &&
                                      x >= 8 && x <= 10 && y >= 8 && y <= 10;
                        bool isolated = (mode == 14 || mode == 20 || mode == 26 || mode == 27) &&
                                        x == 9 && y == 9;
                        U row = mode == 36 ? 17 : 9;
                        if (mode >= 78 && mode <= 80 && filter == 3 && x == 9 && y == 9) {
                            float before = control[mode][y * W + x].x;
                            if (!(before < .04f && at(x, y) > .059f && at(x, y) <= .0681f)) {
                                printf("uncovered pavement mode %u: %g -> %g\n", mode, before, at(x, y));
                                failures++;
                            }
                        } else if (mode >= 60 && mode <= 63 && filter == 3 && x == 9 && y == 9) {
                            float before = control[mode][y * W + x].x;
                            float after = at(x, y);
                            if (!(after > before + .002f && after <= .067f &&
                                  (mode != 62 || after <= before * 1.301f))) {
                                printf("dense shadow mode %u: %g -> %g\n", mode, before, after);
                                failures++;
                            }
                        } else if (mode == 50 && filter == 3 && x >= 18 && x < 42 && y >= 5 && y < 13) {
                            if (!(at(x, y) >= .061f && at(x, y) <= .0681f)) {
                                if (x == 18 && y == 5) printf("young wake remains: %g\n", at(x,y));
                                failures++;
                            }
                        } else if ((mode == 44 || mode == 45 || mode == 47 || mode == 49) &&
                            x >= 8 && x <= 10 && y >= 8 && y <= 10) {
                            float before = control[mode][y * W + x].x;
                            float value = at(x, y);
                            // Compare the final blend, including any spatial repair.
                            // Old lighting must not erase a supported repair. It must
                            // keep its native influence on darkening and bright glints.
                            float w = mode == 45 ? .5f : 10.f / 11.f;
                            float pull = moving && mode == 45 ? .72f : spatial ? .75f : 0;
                            float expected = before + (1 - w) * pull * (.08f - .035f);
                            if (mode == 49) expected = before;
                            if (filter == 3 && mode <= 45) {
                                if (!(value > .062f && value <= .08f)) {
                                    printf("shadow in shade mode %u at %u,%u: %g -> %g\n", mode, x, y, before, value);
                                    failures++;
                                }
                            } else if (fabsf(value - expected) > .0001f) {
                                printf("unexpected repair mode %u at %u,%u: %g wanted %g\n", mode, x, y, value, expected);
                                failures++;
                            }
                        } else if (filter == 3 && (mode == 28 || mode == 35 || mode == 36 || (mode >= 40 && mode <= 43)) &&
                            x >= 8 && x <= 10 && y + 1 >= row && y <= row + 1) {
                            float old = control[mode][y * W + x].x;
                            bool relapsed = mode > 40 && at(x, y) < lastDiffuse[y * W + x].x;
                            if (relapsed || !(old < .05f && fabsf(at(x, y) - .08f) < .25f * (.08f - old))) {
                                printf("stale shadow mode %u at %u,%u: %g -> %g\n", mode, x, y, old, at(x, y));
                                failures++;
                            }
                        } else if (moving && mode == 6 && x == 4 && y == 4) {
                            U value = bits(at(x, y)), before = bits(control[mode][y * W + x].x);
                            if ((value & 63u) < 32 || (value & ~63u) != (before & ~63u))
                                failures++;
                        } else if (moving && (single || block || cluster)) {
                            if (!(fabsf(at(x, y) - .4f) < (block ? .3f : .10f)))
                                failures++;
                        } else if (spatial && (parked || isolated)) {
                            float old = control[mode][y * W + x].x;
                            if (!(old < .39f && fabsf(at(x, y) - .4f) < .5f * (.4f - old))) {
                                printf("missed mode %u at %u,%u: %g -> %g\n", mode, x, y, old, at(x, y));
                                failures++;
                            }
                        } else if (memcmp(&data[y * W + x], &control[mode][y * W + x], sizeof(Pixel)) != 0) {
                            printf("control changed at %u,%u: %g -> %g\n", x, y, control[mode][y * W + x].x,
                                   at(x, y));
                            failures++;
                        }
                    }
            }
            if (mode >= 40 && mode < 43) memcpy(lastDiffuse.data(), data, sizeof(Plane));
            rb->Unmap(0, nullptr);
        }
    }
    printf("%d failures\n", failures);
    return failures ? 1 : 0;
}
