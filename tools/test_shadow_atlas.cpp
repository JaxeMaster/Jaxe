// Run from the directory with atlas.dxil and tile.dxil (see shaders/replace/README.md).
#include <cstdio>
#include <cstdlib>
#include <fstream>
#include <iterator>
#include <vector>
#include <d3d12.h>
#include <dxgi1_6.h>
#include <wrl/client.h>
using Microsoft::WRL::ComPtr;

static void check(HRESULT hr) {
    if (FAILED(hr)) {
        std::fprintf(stderr, "D3D12 error %08x\n", unsigned(hr));
        std::exit(2);
    }
}

int main() {
    ComPtr<IDXGIFactory6> factory;
    check(CreateDXGIFactory1(IID_PPV_ARGS(&factory)));
    ComPtr<IDXGIAdapter1> gpu;
    check(factory->EnumAdapterByGpuPreference(0, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE,
                                               IID_PPV_ARGS(&gpu)));
    DXGI_ADAPTER_DESC1 info{};
    check(gpu->GetDesc1(&info));
    std::printf("%ls\n", info.Description);
    ComPtr<ID3D12Device> device;
    check(D3D12CreateDevice(gpu.Get(), D3D_FEATURE_LEVEL_12_0, IID_PPV_ARGS(&device)));
    D3D12_COMMAND_QUEUE_DESC q{};
    ComPtr<ID3D12CommandQueue> queue;
    check(device->CreateCommandQueue(&q, IID_PPV_ARGS(&queue)));
    D3D12_ROOT_PARAMETER param{};
    param.ParameterType = D3D12_ROOT_PARAMETER_TYPE_UAV;
    D3D12_ROOT_SIGNATURE_DESC desc{1, &param};
    ComPtr<ID3DBlob> blob;
    check(D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &blob, nullptr));
    ComPtr<ID3D12RootSignature> root;
    check(device->CreateRootSignature(0, blob->GetBufferPointer(), blob->GetBufferSize(),
                                      IID_PPV_ARGS(&root)));
    for (bool full : {false, true}) {
        const char* name = full ? "tile.dxil" : "atlas.dxil";
        std::ifstream input(name, std::ios::binary);
        std::vector<char> code{std::istreambuf_iterator<char>(input), {}};
        if (code.empty()) {
            std::fprintf(stderr, "Missing %s\n", name);
            return 2;
        }
        D3D12_COMPUTE_PIPELINE_STATE_DESC pipeline{};
        pipeline.pRootSignature = root.Get();
        pipeline.CS = {code.data(), code.size()};
        ComPtr<ID3D12PipelineState> pso;
        check(device->CreateComputePipelineState(&pipeline, IID_PPV_ARGS(&pso)));
        const UINT words = full ? 64 : 384;
        auto buffer = [&](bool read) {
            D3D12_HEAP_PROPERTIES heap{read ? D3D12_HEAP_TYPE_READBACK : D3D12_HEAP_TYPE_DEFAULT};
            D3D12_RESOURCE_DESC res{D3D12_RESOURCE_DIMENSION_BUFFER, 0, words * sizeof(UINT),
                1, 1, 1, DXGI_FORMAT_UNKNOWN, {1, 0}, D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                read ? D3D12_RESOURCE_FLAG_NONE : D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS};
            ComPtr<ID3D12Resource> b;
            check(device->CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &res,
                read ? D3D12_RESOURCE_STATE_COPY_DEST : D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                nullptr, IID_PPV_ARGS(&b)));
            return b;
        };
        auto output = buffer(false);
        auto readback = buffer(true);
        ComPtr<ID3D12CommandAllocator> alloc;
        ComPtr<ID3D12GraphicsCommandList> list;
        check(device->CreateCommandAllocator(q.Type, IID_PPV_ARGS(&alloc)));
        check(device->CreateCommandList(0, q.Type, alloc.Get(), pso.Get(), IID_PPV_ARGS(&list)));
        list->SetComputeRootSignature(root.Get());
        list->SetComputeRootUnorderedAccessView(0, output->GetGPUVirtualAddress());
        list->Dispatch(full ? 4 : 12, 1, 1);
        D3D12_RESOURCE_BARRIER barrier{};
        barrier.Transition = {output.Get(), 0, D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                              D3D12_RESOURCE_STATE_COPY_SOURCE};
        list->ResourceBarrier(1, &barrier);
        list->CopyResource(readback.Get(), output.Get());
        check(list->Close());
        ID3D12CommandList* batch[] = {list.Get()};
        queue->ExecuteCommandLists(1, batch);
        ComPtr<ID3D12Fence> fence;
        check(device->CreateFence(0, D3D12_FENCE_FLAG_NONE, IID_PPV_ARGS(&fence)));
        check(queue->Signal(fence.Get(), 1));
        check(fence->SetEventOnCompletion(1, nullptr));
        check(device->GetDeviceRemovedReason());
        void* data;
        check(readback->Map(0, nullptr, &data));
        for (UINT i = full ? 4 : 0; i < words; i += full ? 8 : 1) {
            if (static_cast<const UINT*>(data)[i] != (full ? 0x3f800000u : 1u)) {
                std::fprintf(stderr, "%s failed at word %u\n", name, i);
                return 1;
            }
        }
        readback->Unmap(0, nullptr);
        std::printf("%s passed %u checks\n", name, full ? 8 : words);
    }
}
