// Run both real FinalGather kernels against controlled inputs. Requires D3D12
// SM 6.6 and Wave32. Pass the original fast-cs file and its matched companion.
// Optionally pass the matching rt-off-world variant as a third file.
// For the standalone fast-cs contract, pass fast.dxil --fast.
// For a gather optimization, pass base.dxil variant.dxil --same instead.
// cl /nologo /std:c++17 /EHsc tools/test_rt_off_indirect.cpp d3d12.lib dxgi.lib
#include <array>
#include <cmath>
#include <cstdio>
#include <cstring>
#include <d3d12.h>
#include <dxgi1_6.h>
#include <fstream>
#include <vector>
#include <wrl/client.h>
using Microsoft::WRL::ComPtr;
using U = unsigned;
struct Pixel { float r, g, b, a; };
constexpr U W = 64, H = 32, B = 160;
constexpr DXGI_FORMAT fmt = DXGI_FORMAT_R32G32B32A32_FLOAT;
using Plane = std::array<Pixel, W * H>;
using Words = std::array<U, 1024>;
using Samples = std::array<Pixel, 6>;
template<class T, class S> T bits(S x) {
    static_assert(sizeof(T) == sizeof(S));
    T v;
    memcpy(&v, &x, sizeof(v));
    return v;
}
void check(HRESULT hr) {
    if (FAILED(hr)) {
        fprintf(stderr, "D3D12 error %08x\n", U(hr));
        exit(2);
    }
}
enum Case { Missing, InvalidDepth, Empty, Bright, NoSky, BlackSky, Shaded, Distant,
    HalfExposure, SkyPixel, HotSky, Packed, DisabledSpec, Shifted, Indoor, JustBelow, JustAbove, Closed,
    Directional, DirectionalBelow, InvalidSky, IndoorWall, NoLayersOdd, OccludedWhite, PartialWhite, FirstOnly, SecondOnly, FallbackOnly, Count };
int main(int argc, char **argv) {
    if (argc != 3 && argc != 4) return 2;
    const bool fast = argc == 3 && !strcmp(argv[2], "--fast");
    const bool same = argc == 4 && !strcmp(argv[3], "--same");
    ComPtr<IDXGIFactory6> dxgi;
    check(CreateDXGIFactory1(IID_PPV_ARGS(&dxgi)));
    ComPtr<IDXGIAdapter1> adapter;
    check(dxgi->EnumAdapterByGpuPreference(0, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE,
        IID_PPV_ARGS(&adapter)));
    DXGI_ADAPTER_DESC1 desc{};
    check(adapter->GetDesc1(&desc));
    printf("GPU %ls\n", desc.Description);
    ComPtr<ID3D12Device> dev;
    check(D3D12CreateDevice(adapter.Get(), D3D_FEATURE_LEVEL_12_0, IID_PPV_ARGS(&dev)));
    ComPtr<ID3D12CommandQueue> queue;
    D3D12_COMMAND_QUEUE_DESC q{};
    check(dev->CreateCommandQueue(&q, IID_PPV_ARGS(&queue)));
    D3D12_ROOT_PARAMETER rp[3]{};
    rp[0].ParameterType = D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS;
    rp[0].Constants = {0, 0, 8};
    for (U i : {1u, 2u}) {
        rp[i].ParameterType = D3D12_ROOT_PARAMETER_TYPE_SRV;
        rp[i].Descriptor = {251u + i, 1};
    }
    D3D12_STATIC_SAMPLER_DESC samp[2]{};
    for (U i : {0u, 1u}) {
        auto &s = samp[i];
        s.ShaderRegister = i;
        s.AddressU = s.AddressV = s.AddressW = D3D12_TEXTURE_ADDRESS_MODE_CLAMP;
        s.MaxLOD = 8;
        s.MaxAnisotropy = 1;
        s.ComparisonFunc = D3D12_COMPARISON_FUNC_ALWAYS;
    }
    D3D12_ROOT_SIGNATURE_DESC layout{3, rp, 2, samp,
        D3D12_ROOT_SIGNATURE_FLAG_CBV_SRV_UAV_HEAP_DIRECTLY_INDEXED};
    ComPtr<ID3DBlob> blob;
    check(D3D12SerializeRootSignature(&layout, D3D_ROOT_SIGNATURE_VERSION_1, &blob, nullptr));
    ComPtr<ID3D12RootSignature> root;
    check(dev->CreateRootSignature(0, blob->GetBufferPointer(), blob->GetBufferSize(), IID_PPV_ARGS(&root)));
    ComPtr<ID3D12DescriptorHeap> heap;
    D3D12_DESCRIPTOR_HEAP_DESC hd{D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, 128,
        D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE};
    check(dev->CreateDescriptorHeap(&hd, IID_PPV_ARGS(&heap)));
    ComPtr<ID3D12Fence> fence;
    check(dev->CreateFence(0, D3D12_FENCE_FLAG_NONE, IID_PPV_ARGS(&fence)));
    U serial = 0;
    Samples out[3][Count]{};
    std::vector<Plane> baseline(same ? Count * 6 : 0);
    for (U version = 0; version < (fast ? 1u : same ? 2u : U(argc - 1)); ++version) {
        std::ifstream stream(argv[version + 1], std::ios::binary);
        std::vector<char> code((std::istreambuf_iterator<char>(stream)), {});
        if (code.empty()) return 2;
        D3D12_COMPUTE_PIPELINE_STATE_DESC shader{};
        shader.pRootSignature = root.Get();
        shader.CS = {code.data(), code.size()};
        ComPtr<ID3D12PipelineState> pso;
        check(dev->CreateComputePipelineState(&shader, IID_PPV_ARGS(&pso)));
        for (U c = 0; c < Count; ++c) {
            ComPtr<ID3D12CommandAllocator> alloc;
            ComPtr<ID3D12GraphicsCommandList> cmd;
            check(dev->CreateCommandAllocator(q.Type, IID_PPV_ARGS(&alloc)));
            check(dev->CreateCommandList(0, q.Type, alloc.Get(), pso.Get(), IID_PPV_ARGS(&cmd)));
            std::vector<ComPtr<ID3D12Resource>> keep;
            auto resource = [&](D3D12_HEAP_TYPE type, bool uav = false, UINT16 levels = 1) {
                bool tex = type == D3D12_HEAP_TYPE_DEFAULT;
                D3D12_HEAP_PROPERTIES hp{type};
                D3D12_RESOURCE_DESC rd{tex ? D3D12_RESOURCE_DIMENSION_TEXTURE2D : D3D12_RESOURCE_DIMENSION_BUFFER,
                    0, tex ? W : sizeof(Plane), tex ? H : 1, 1, levels, tex ? fmt : DXGI_FORMAT_UNKNOWN, {1, 0},
                    tex ? D3D12_TEXTURE_LAYOUT_UNKNOWN : D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                    uav ? D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS : D3D12_RESOURCE_FLAG_NONE};
                ComPtr<ID3D12Resource> r;
                check(dev->CreateCommittedResource(&hp, D3D12_HEAP_FLAG_NONE, &rd,
                    type == D3D12_HEAP_TYPE_UPLOAD ? D3D12_RESOURCE_STATE_GENERIC_READ : D3D12_RESOURCE_STATE_COPY_DEST,
                    nullptr, IID_PPV_ARGS(&r)));
                keep.push_back(r);
                return r.Get();
            };
            auto upload = [&](const auto &data) {
                auto p = resource(D3D12_HEAP_TYPE_UPLOAD);
                void *ptr;
                check(p->Map(0, nullptr, &ptr));
                memcpy(ptr, &data, sizeof(data));
                p->Unmap(0, nullptr);
                return p;
            };
            auto transition = [&](ID3D12Resource *r, D3D12_RESOURCE_STATES before, D3D12_RESOURCE_STATES after) {
                D3D12_RESOURCE_BARRIER b{};
                b.Transition = {r, D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES, before, after};
                cmd->ResourceBarrier(1, &b);
            };
            auto footprint = [](ID3D12Resource *r) {
                D3D12_TEXTURE_COPY_LOCATION loc{r, D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT};
                loc.PlacedFootprint = {0, {fmt, W, H, 1, W * sizeof(Pixel)}};
                return loc;
            };
            Words table{};
            U id = 0;
            auto bind = [&](U base, U offset) {
                auto handle = heap->GetCPUDescriptorHandleForHeapStart();
                table[base + offset / 32] = ++id;
                handle.ptr += size_t(id) * dev->GetDescriptorHandleIncrementSize(hd.Type);
                return handle;
            };
            auto buffer = [&](U base, U offset, const auto &data) {
                constexpr bool raw = sizeof(data) == sizeof(Words);
                D3D12_SHADER_RESOURCE_VIEW_DESC s{};
                s.ViewDimension = D3D12_SRV_DIMENSION_BUFFER;
                s.Format = raw ? DXGI_FORMAT_R32_TYPELESS : fmt;
                s.Shader4ComponentMapping = D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING;
                s.Buffer.NumElements = U(data.size());
                if (raw) s.Buffer.Flags = D3D12_BUFFER_SRV_FLAG_RAW;
                dev->CreateShaderResourceView(upload(data), &s, bind(base, offset));
            };
            auto texture = [&](U base, U offset, Pixel pixel, bool uav = false) {
                Plane data;
                data.fill(pixel);
                bool atlas = same && !base && offset == 2528;
                auto tex = resource(D3D12_HEAP_TYPE_DEFAULT, uav, atlas ? 2 : 1);
                D3D12_TEXTURE_COPY_LOCATION dst{tex};
                auto src = footprint(upload(data));
                cmd->CopyTextureRegion(&dst, 0, 0, 0, &src, nullptr);
                if (atlas) {
                    // A distinct second mip exposes a lost fractional sample.
                    data.fill({.125f, .25f, .5f});
                    dst.SubresourceIndex = 1;
                    src = footprint(upload(data));
                    src.PlacedFootprint.Footprint.Width = W / 2;
                    src.PlacedFootprint.Footprint.Height = H / 2;
                    cmd->CopyTextureRegion(&dst, 0, 0, 0, &src, nullptr);
                }
                transition(tex, D3D12_RESOURCE_STATE_COPY_DEST, uav ? D3D12_RESOURCE_STATE_UNORDERED_ACCESS
                    : D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE);
                if (uav) dev->CreateUnorderedAccessView(tex, nullptr, nullptr, bind(base, offset));
                else dev->CreateShaderResourceView(tex, nullptr, bind(base, offset));
                return tex;
            };
            auto f = [](float x) { return bits<U>(x); };
            auto word = [](U x) { return bits<float>(x); };
            Words exp{}, gi{}, env{}, sh{}, probe{}, tile{}, cam{}, view{}, main{};
            exp[0] = f(1); exp[1] = f(c == HalfExposure ? .5f : 1.f);
            gi[1796/4] = gi[1800/4] = 1; gi[1804/4] = 16;
            gi[1812/4] = f(1.f/W); gi[1816/4] = f(1.f/H);
            gi[1860/4] = f(c == NoSky ? 0.f : 1.f);
            gi[1868/4] = gi[1952/4] = f(1);
            env[1276/4] = env[1280/4] = env[1284/4] = env[1756/4] = f(1);
            bool lit = c == Bright || c == JustBelow || c == JustAbove || c == OccludedWhite || c == PartialWhite;
            if (c == OccludedWhite || c == PartialWhite) main[220/4] = f(1);
            if (lit) {
                sh[0] = 0x3c003c00; sh[1] = 0x3c00;
            }
            if (c == Directional || c == DirectionalBelow) {
                lit = true;
                sh[4] = 0x3c003c00; sh[5] = 0x3c00;
            }
            probe[0] = 8 | (8 << 13); probe[1] = f(c == InvalidDepth ? -1.f : c == FallbackOnly ? 8.f : 1.f);
            probe[2] = 0xff8080;
            // Valid interior lookup even with a uniform test sky.
            tile[2224/4] = tile[2228/4] = f(.5f);
            tile[2264/4] = f(-1); tile[2764/4] = f(1);
            cam[8/4] = f(.5f); cam[16/4] = cam[32/4] = f(1); cam[48/4] = f(-1);
            view[84/4] = f(1); view[192/4] = f(c == Shifted ? 960.f : 0.f);
            for (U i : {16u, 68u}) {
                auto &w = i == 16 ? main : cam;
                w[i/4] = f(W); w[i/4+1] = f(H);
                w[i/4+2] = f(1.f/W); w[i/4+3] = f(1.f/H);
            }
            if (c == NoLayersOdd) {
                main[40/4] = 1;
                main[504/4] = 1;
            }
            main[44/4] = c == Packed;
            main[128/4] = main[224/4] = main[228/4] = main[232/4] = main[236/4] = f(1);
            // With roughness .4, scale 1.25 gives log2(1.6) instead of zero.
            if (same && c == JustBelow) main[260/4] = f(1.25f);
            main[420/4] = f(c == Distant ? 1.f : 0.f);
            main[436/4] = f(c == Indoor || c == IndoorWall ? 0.f : 1.f);
            main[500/4] = c == InvalidDepth || c == Empty || lit || c == DisabledSpec || c == FirstOnly || c == SecondOnly || c == FallbackOnly;
            main[508/4] = f(1);
            buffer(0, 736, exp); buffer(0, 896, gi); buffer(0, 992, env);
            buffer(0, 1056, sh); buffer(0, 1120, probe); buffer(0, 3936, tile);
            buffer(0, 1632, Words{});
            buffer(B, 96, cam); buffer(B, 544, view); buffer(B, 576, main);
            Plane zero{};
            buffer(0, 1472, zero); buffer(0, 1536, zero);
            buffer(B, 32, zero); buffer(B, 128, zero);
            zero[0].r = word(0xffff);
            buffer(B, 0, zero);
            texture(0, 2752, {c == SkyPixel ? 0.f : .5f});
            float sky = c == InvalidSky ? word(0x7fc00000) : c == BlackSky ? 0.f : c == HotSky ? 4096.f : .12f;
            texture(0, 2944, {sky, sky * (2.f/3), sky / 3});
            // Exact unit length, rounding just below and quantization just above.
            texture(0, 3200, {c == JustAbove ? .51f : .5f, .5f,
                (c == Closed || c == OccludedWhite) ? .5f : c == PartialWhite ? .75f :
                c == Shaded ? .55f : (c == JustBelow || c == DirectionalBelow) ? .9999f : 1.f});
            texture(0, 2528, {1, .5f, .25f});
            texture(0, 1856, {0, word(1)});
            for (U i : {1664, 1792, 2240, 2496, 3008, 3040, 3424, 3616}) texture(0, i, {});
            for (U i : {160, 320}) {
                Pixel up{0, 8.f/255, 128.f/255, .4f};
                Pixel wall{1, 15.f/255, 128.f/255, .4f};
                texture(B, i, c == IndoorWall ? wall : up);
            }
            texture(B, 256, {0, word(c == DisabledSpec ? 0 : c == FirstOnly ? 4 : c == SecondOnly ? 8 : 12)});
            ID3D12Resource *targets[6], *reads[6];
            for (U i = 0; i < 6; ++i)
                targets[i] = texture(B, 352 + i * 32, {7, 7, 7, 7}, true);
            U constants[8]{0, 0, 0, 0, 0, B*32};
            ID3D12DescriptorHeap *heaps[] = {heap.Get()};
            cmd->SetDescriptorHeaps(1, heaps);
            cmd->SetComputeRootSignature(root.Get());
            cmd->SetComputeRoot32BitConstants(0, 8, constants, 0);
            cmd->SetComputeRootShaderResourceView(1, upload(table)->GetGPUVirtualAddress());
            cmd->SetComputeRootShaderResourceView(2, upload(Words{})->GetGPUVirtualAddress());
            cmd->Dispatch(c == NoLayersOdd ? 4 : 8, 1, 1);
            for (U i = 0; i < 6; ++i) {
                transition(targets[i], D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_SOURCE);
                reads[i] = resource(D3D12_HEAP_TYPE_READBACK);
                auto dst = footprint(reads[i]);
                D3D12_TEXTURE_COPY_LOCATION src{targets[i]};
                cmd->CopyTextureRegion(&dst, 0, 0, 0, &src, nullptr);
            }
            check(cmd->Close());
            ID3D12CommandList *lists[] = {cmd.Get()};
            queue->ExecuteCommandLists(1, lists);
            check(queue->Signal(fence.Get(), ++serial));
            check(fence->SetEventOnCompletion(serial, nullptr));
            check(dev->GetDeviceRemovedReason());
            auto &o = out[version][c];
            for (U i = 0; i < 6; ++i) {
                void *p;
                check(reads[i]->Map(0, nullptr, &p));
                o[i] = static_cast<Pixel *>(p)[(i == 5 ? 4 : 8) * (W+1)];
                if (same) {
                    auto &plane = baseline[c * 6 + i];
                    if (!version) memcpy(&plane, p, sizeof(Plane));
                    else if (memcmp(&plane, p, sizeof(Plane))) {
                        fprintf(stderr, "mismatch case=%u output=%u\n", c, i);
                        return 1;
                    }
                }
                reads[i]->Unmap(0, nullptr);
            }
            printf("variant=%u case=%u diff=%.7f,%.7f,%.7f spec=%.4f,%.4f meta=%x packed=%x half=%x\n",
                version, c, o[3].r, o[3].g, o[3].b, o[1].r, o[2].r, f(o[0].r), f(o[4].r), f(o[5].r));
        }
    }
    auto &a = out[0], &b = out[1];
    int failures = 0;
    auto expect = [&](bool ok, const char *why) {
        if (!ok) { fprintf(stderr, "FAILED %s\n", why); ++failures; }
    };
    if (fast) {
        float white = a[JustBelow][3].r;
        expect(std::abs(white - .282095f) < .00001f, "near-open white probe");
        for (U i : {Bright, JustAbove})
            expect(std::abs(a[i][3].r - white) < .00001f, "open white probe");
        expect(a[DirectionalBelow][3].r > .05f &&
            std::abs(a[Directional][3].r - a[DirectionalBelow][3].r) < .00001f, "open directional probe");
        auto closed = a[Closed][3];
        expect(closed.r == 0 && closed.g == 0 && closed.b == 0, "finite zero visibility");
        expect(a[OccludedWhite][3].r == 0, "closed white probe");
        expect(std::abs(a[PartialWhite][3].r - .75f * white) < .00001f, "partial visibility");
        auto clear = [](Pixel p) { return p.r == 0 && p.g == 0 && p.b == 0 && p.a == 0; };
        for (U c : {Missing, InvalidDepth, DisabledSpec, SkyPixel})
            expect(clear(a[c][1]) && clear(a[c][2]), "absent or disabled reflections");
        for (U c : {Missing, InvalidDepth}) {
            expect((bits<U>(a[c][0].r) & 128u) != 0, "missing probe metadata");
            expect(clear(a[c][5]), "missing probe half depth");
        }
        expect(a[Bright][1].r == 1 && a[Bright][2].r == 1, "valid reflections");
        expect(a[FirstOnly][1].r == 1 && clear(a[FirstOnly][2]), "first lobe only");
        expect(clear(a[SecondOnly][1]) && a[SecondOnly][2].r == 1, "second lobe only");
        expect((bits<U>(a[FallbackOnly][0].r) & 128u) != 0 && a[FallbackOnly][2].r == 1, "usable zero-weight fallback");
        for (U c : {Bright, DisabledSpec, FirstOnly, SecondOnly}) {
            expect((bits<U>(a[c][0].r) & 128u) == 0, "valid probe metadata");
            expect(bits<U>(a[c][5].r) == 0xffff, "valid half depth");
        }
        printf("%d failures\n", failures);
        return failures != 0;
    }
    if (same) {
        expect(a[Bright][2].r > 0 && a[JustBelow][2].r > 0, "reflection sample exercised");
        expect(a[JustBelow][2].r < a[Bright][2].r, "fractional LOD sampled second mip");
        if (!failures) printf("Matched %u cases x 6 output planes\n", U(Count));
        return failures != 0;
    }
    float nearValue = b[Missing][3].r;
    expect(a[Missing][3].r == 0 && nearValue > 0 && nearValue < .05f, "near sky deficit");
    expect(std::abs(b[Missing][3].b * 3 - nearValue) < .00001f, "sky color");
    for (U i : {Missing, InvalidDepth}) {
        expect(b[i][1].r == 0 && b[i][2].r == 0 && b[i][5].r == 0, "missing probe outputs");
        expect((bits<U>(b[i][0].r) & 128u) != 0, "missing probe metadata");
    }
    for (U i : {Bright, Empty}) {
        for (U index : {0, 1, 2, 5})
            expect(memcmp(&a[i][index], &b[i][index], sizeof(Pixel)) == 0, "valid probe preserved");
        expect(b[i][2].r > 0 && b[i][5].r != 0, "valid specular and half data");
    }
    float reference = a[JustBelow][3].r;
    expect(reference > .05f && reference == b[JustBelow][3].r, "bright probe preserved");
    for (U i : {Bright, JustAbove})
        expect(std::abs(b[i][3].r - reference) < .00001f, "constant irradiance through AO endpoint");
    expect(b[Closed][3].r == 0, "no indirect light at zero visibility");
    expect(a[DirectionalBelow][3].r > .05f &&
        std::abs(b[Directional][3].r - a[DirectionalBelow][3].r) < .00001f, "directional SH through endpoint");
    expect(b[InvalidSky][3].r == 0, "invalid sky skipped");
    expect(b[IndoorWall][3].r == 0, "zero sky height on wall");
    expect(b[NoLayersOdd][3].r == nearValue && b[NoLayersOdd][5].r == 0, "fixed checkerboard parity");
    expect(b[Empty][3].r == nearValue, "empty valid probe");
    expect(b[NoSky][3].r == 0 && b[BlackSky][3].r == 0 && b[Indoor][3].r < .0001f, "sky visibility");
    expect(b[Shaded][3].r > 0 && b[Shaded][3].r < nearValue * .2f, "occlusion");
    expect(b[Distant][3].r > .05f && a[Distant][3].r == b[Distant][3].r, "native distant light");
    expect(b[HalfExposure][3].r == nearValue * .5f, "exposure once");
    expect(b[HotSky][3].r > nearValue && b[HotSky][3].r <= .05f, "sky limit");
    expect(b[Shifted][3].r == nearValue, "uniform sky under camera translation");
    U packed = bits<U>(b[Packed][4].r);
    float packedRed = std::ldexp(float(packed & 511u), int(packed >> 27) - 24);
    expect(std::abs(packedRed - nearValue) < .0001f, "packed diffuse matches unpacked");
    for (U index : {1, 2, 3, 5}) expect(b[SkyPixel][index].r == 0, "sky pixel clear");
    expect(b[DisabledSpec][1].r == 0 && b[DisabledSpec][2].r == 0, "disabled specular clear");
    if (argc == 4) {
        auto &world = out[2];
        float aerial = world[Missing][3].r - nearValue;
        expect(aerial > 0 && aerial < .01f, "bounded camera ray contribution");
        for (U layer : {1, 2}) {
            float reflected = world[Missing][layer].r;
            expect(reflected > 0 && reflected < .05f, "missing probe reflects sky");
            expect(std::abs(world[Missing][layer].b * 3 - reflected) < .00001f, "reflected sky hue");
            for (U i : {Bright, Empty, DisabledSpec, SkyPixel})
                expect(!memcmp(&b[i][layer], &world[i][layer], sizeof(Pixel)), "live or disabled specular unchanged");
        }
        for (U i : {NoSky, BlackSky, InvalidSky, Closed, IndoorWall, SkyPixel})
            for (U layer : {1, 2, 3})
                expect(!memcmp(&b[i][layer], &world[i][layer], sizeof(Pixel)), "no light leak");
        for (U c = 0; c < Count; ++c) {
            for (U index : {0, 5})
                expect(!memcmp(&b[c][index], &world[c][index], sizeof(Pixel)), "metadata and half data unchanged");
        }
        expect(world[HalfExposure][3].r == world[Missing][3].r * .5f, "world exposure once");
        expect(world[Shifted][3].r == world[Missing][3].r, "uniform sky during pan");
    }
    printf("%d failures\n", failures);
    return failures != 0;
}
