#include "commands.hpp"
#include <cstddef>
#define __declspec(x)
#include "denoisers/include/ffx_denoiser.h"
#undef __declspec
#include "prepare.h"
#include "compose.h"
#include "diffuse.h"
#include "shadow.h"
#include "visibility.h"

namespace rr {
struct Api {
    u32(WIN *create)(ffxContext *, ffxApiHeader *, void *);
    u32(WIN *destroy)(ffxContext *, void *);
    u32(WIN *dispatch)(ffxContext *, ffxApiHeader *);
};
struct Backend {
    ffxApiHeader header;
    Device *device;
};
struct Frame {
    VkImageView inputs[7];
    VkImageView output;
    float view[16], projection[16], cameraDelta[3], jitter[2], previousZ[4];
    u32 reset;
};
static_assert(sizeof(Api) == 24 && sizeof(Frame) == 232);
static_assert(offsetof(Frame, output) == 56);
static_assert(offsetof(Frame, view) == 64);
static_assert(offsetof(Frame, projection) == 128);
static_assert(offsetof(Frame, cameraDelta) == 192);
static_assert(offsetof(Frame, jitter) == 204);
static_assert(offsetof(Frame, previousZ) == 212);
static_assert(offsetof(Frame, reset) == 228);

enum class Signal : u32 { Reflections, Diffuse, Shadows };

struct Context {
    Signal signal;
    Device device;
    Api api;
    ffxContext context{};
    FfxApiDimensions2D size;
    Pipeline prepare, compose;
    Resource *depth{}, *motion{}, *normals{}, *albedo{}, *noisy{}, *filtered{};
    u32 index{};

    Context(VkPhysicalDevice gpu, VkDevice vk, Api api, u32 width, u32 height, Signal signal)
        : signal(signal), device(gpu, vk), api(api), size{width, height}, prepare(vk), compose(vk) {
        if (signal == Signal::Diffuse) size = {(width + 1) / 2, (height + 1) / 2};
    }
    ~Context() {
        if (context) api.destroy(&context, nullptr);
    }
    void init() {
        auto image = [&](u32 format) {
            return device.allocate({3, 0, size.width, size.height, 1, 1, format, 1, 0, 0, 4});
        };
        depth = image(41);
        motion = image(10);
        normals = image(10);
        bool shadows = signal == Signal::Shadows;
        bool diffuse = signal == Signal::Diffuse;
        albedo = shadows ? normals : image(10);
        noisy = image(shadows ? 54 : 10);
        filtered = image(shadows ? 54 : 10);
        for (u32 i = 0; i < 12; ++i)
            prepare.bindings.push_back({i < 7 ? VK_DESCRIPTOR_TYPE_SAMPLED_IMAGE : VK_DESCRIPTOR_TYPE_STORAGE_IMAGE});
        if (diffuse) {
            prepare.init(diffuse_spv, sizeof(diffuse_spv), 0, 32);
        } else {
            compose.bindings.resize(shadows ? 4 : 5, {VK_DESCRIPTOR_TYPE_SAMPLED_IMAGE});
            compose.bindings.push_back({VK_DESCRIPTOR_TYPE_STORAGE_IMAGE});
            if (shadows) {
                prepare.init(shadow_spv, sizeof(shadow_spv), 0, 32);
                compose.init(visibility_spv, sizeof(visibility_spv), 0);
            } else {
                prepare.init(prepare_spv, sizeof(prepare_spv), 0, 32);
                compose.init(compose_spv, sizeof(compose_spv), 0);
            }
        }
        Backend backend{{2, nullptr}, &device};
        ffxCreateContextDescDenoiser desc{{FFX_API_CREATE_CONTEXT_DESC_TYPE_DENOISER, &backend.header},
                                          FFX_DENOISER_VERSION,
                                          size,
                                          shadows   ? FFX_DENOISER_SIGNAL_AMBIENT_OCCLUSION
                                          : diffuse ? FFX_DENOISER_SIGNAL_INDIRECT_DIFFUSE
                                                    : FFX_DENOISER_SIGNAL_INDIRECT_SPECULAR,
                                          0,
                                          0};
        u32 result = api.create(&context, &desc.header, nullptr);
        if (!device.error.empty()) throw std::runtime_error(device.error.text);
        if (result) throw std::runtime_error("ffxCreateContext: " + std::to_string(result));
        if (!context) throw std::runtime_error("Missing denoiser context");
    }
    FfxApiResource texture(Resource *r, bool write = false) const {
        FfxApiResource t{};
        t.resource = r;
        t.description.type = FFX_API_RESOURCE_TYPE_TEXTURE2D;
        t.description.format =
            r == depth ? FFX_API_SURFACE_FORMAT_R32_FLOAT
            : r->desc.format == 54 ? FFX_API_SURFACE_FORMAT_R16_FLOAT
                                   : FFX_API_SURFACE_FORMAT_R16G16B16A16_FLOAT;
        t.description.width = size.width;
        t.description.height = size.height;
        t.description.depth = t.description.mipCount = 1;
        t.description.usage = FFX_API_RESOURCE_USAGE_UAV;
        t.state = write ? FFX_API_RESOURCE_STATE_UNORDERED_ACCESS : FFX_API_RESOURCE_STATE_COMPUTE_READ;
        return t;
    }
    u32 plan(const Frame &frame) {
        auto &commands = device.list.commands;
        device.list.pass = nullptr;
        device.list.root = nullptr;
        commands.uniforms = nullptr;
        commands.copies.clear();
        commands.dispatches.clear();
        commands.begin = UINT64_MAX;
        commands.end = 0;
        bool shadows = signal == Signal::Shadows;
        bool diffuse = signal == Signal::Diffuse;
        FfxApiDenoiserSignal images{texture(noisy), texture(filtered, true), 0};
        ffxDispatchDescDenoiserIndirectSpecular reflections{
            {FFX_API_DISPATCH_DESC_TYPE_DENOISER_INDIRECT_SPECULAR, nullptr}, images};
        ffxDispatchDescDenoiserIndirectDiffuse lighting{{FFX_API_DISPATCH_DESC_TYPE_DENOISER_INDIRECT_DIFFUSE, nullptr},
                                                        images};
        ffxDispatchDescDenoiserAmbientOcclusion visibility{
            {FFX_API_DISPATCH_DESC_TYPE_DENOISER_AMBIENT_OCCLUSION, nullptr}, images};
        ffxDispatchDescDenoiser desc{};
        desc.header = {FFX_API_DISPATCH_DESC_TYPE_DENOISER, shadows   ? &visibility.header
                                                            : diffuse ? &lighting.header
                                                                      : &reflections.header};
        desc.commandList = &device.list;
        desc.linearDepth = texture(depth);
        desc.motionVectors = texture(motion);
        desc.normals = texture(normals);
        if (diffuse)
            desc.diffuseAlbedo = texture(albedo);
        else if (!shadows)
            desc.specularAlbedo = texture(albedo);
        desc.motionVectorScale = {1, 1, 1};
        float scale = diffuse ? 0.5f : 1.0f;
        desc.jitterOffsets = {frame.jitter[0] * scale, frame.jitter[1] * scale};
        std::memcpy(&desc.cameraPositionDelta, frame.cameraDelta, sizeof(frame.cameraDelta));
        std::memcpy(&desc.view, frame.view, sizeof(frame.view));
        std::memcpy(&desc.projection, frame.projection, sizeof(frame.projection));
        desc.linearDepthBounds = {0.01f, 5000.0f};
        desc.renderSize = size;
        desc.frameIndex = index++;
        desc.flags = FFX_DENOISER_DISPATCH_NON_ENCODED_ALBEDO;
        if (frame.reset || !desc.frameIndex) desc.flags |= FFX_DENOISER_DISPATCH_RESET;
        u32 result = api.dispatch(&context, &desc.header);
        if (!device.error.empty()) throw std::runtime_error(device.error.text);
        if (result) throw std::runtime_error("ffxDispatch: " + std::to_string(result));
        if (commands.dispatches.empty()) throw std::runtime_error("Missing denoiser dispatches");
        if (!commands.uniforms || commands.end <= commands.begin)
            throw std::runtime_error("Missing denoiser constants");
        device.planTransitions();
        return commands.dispatches.size();
    }
    void recordValidated(VkCommandBuffer cmd, const Frame &frame, const Commands &commands) noexcept {
        device.prepare(cmd);
        barrier(cmd);
        Descriptors guides;
        for (u32 i = 0; i < 7; ++i)
            guides.images[i] = {nullptr, frame.inputs[i], VK_IMAGE_LAYOUT_GENERAL};
        u32 at = 7;
        for (auto *r : {depth, motion, normals, albedo, noisy})
            guides.images[at++] = {nullptr, r->view, VK_IMAGE_LAYOUT_GENERAL};
        guides.bind(cmd, device.push, prepare);
        float projection[] = {
            1.0f / frame.projection[0], 1.0f / frame.projection[5],
            signal == Signal::Reflections ? float(frame.reset) : frame.projection[10], frame.projection[14],
            frame.previousZ[0], frame.previousZ[1], frame.previousZ[2], frame.previousZ[3]};
        vkCmdPushConstants(cmd, prepare.layout, VK_SHADER_STAGE_COMPUTE_BIT, 0, sizeof(projection), projection);
        vkCmdDispatch(cmd, (size.width + 7) / 8, (size.height + 7) / 8, 1);
        commands.record(cmd, device.push, device.sampler);
        if (signal == Signal::Diffuse) {
            barrier(cmd);
            return;
        }
        Descriptors resultViews;
        resultViews.images[0] = {nullptr, filtered->view, VK_IMAGE_LAYOUT_GENERAL};
        resultViews.images[1] = {nullptr, noisy->view, VK_IMAGE_LAYOUT_GENERAL};
        resultViews.images[2] = {nullptr, normals->view, VK_IMAGE_LAYOUT_GENERAL};
        resultViews.images[3] = {nullptr, frame.inputs[6], VK_IMAGE_LAYOUT_GENERAL};
        if (signal == Signal::Shadows) {
            resultViews.images[4] = {nullptr, frame.output, VK_IMAGE_LAYOUT_GENERAL};
        } else {
            resultViews.images[4] = {nullptr, depth->view, VK_IMAGE_LAYOUT_GENERAL};
            resultViews.images[5] = {nullptr, frame.output, VK_IMAGE_LAYOUT_GENERAL};
        }
        resultViews.bind(cmd, device.push, compose);
        vkCmdDispatch(cmd, (size.width + 7) / 8, (size.height + 7) / 8, 1);
        barrier(cmd);
    }
};

template <class F> const char *run(F body) noexcept {
    try {
        body();
        return nullptr;
    } catch (const std::exception &e) {
        thread_local char message[256];
        std::snprintf(message, sizeof(message), "%s", e.what());
        return message;
    } catch (...) {
        return "Denoiser operation failed";
    }
}

extern "C" const char *rr_create_lighting_v1(VkPhysicalDevice gpu, VkDevice vk, const Api *api, u32 width,
                                             u32 height, Signal signal, Context **out, VkImageView *views) {
    if (out) *out = nullptr;
    if (!gpu || !vk || !api || !api->create || !api->destroy || !api->dispatch || !width || !height || !out ||
        !views || signal > Signal::Shadows)
        return "Invalid denoiser context parameters";
    return run([&] {
        auto ctx = std::make_unique<Context>(gpu, vk, *api, width, height, signal);
        ctx->init();
        views[0] = ctx->filtered->view;
        views[1] = ctx->noisy->view;
        *out = ctx.release();
    });
}
extern "C" const char *rr_plan(Context *ctx, const Frame *frame, u32 *count) {
    if (count) *count = 0;
    if (!ctx || !frame || (!frame->output && ctx->signal != Signal::Diffuse) || !count)
        return "Missing denoiser frame";
    for (auto view : frame->inputs)
        if (!view) return "Missing denoiser input";
    return run([&] { *count = ctx->plan(*frame); });
}
extern "C" void rr_record(Context *ctx, VkCommandBuffer cmd, const Frame *frame) {
    ctx->recordValidated(cmd, *frame, ctx->device.list.commands);
}
extern "C" void rr_destroy(Context *ctx) {
    delete ctx;
}
extern "C" Method rr_import(u32 index) {
    const Method functions[] = {reinterpret_cast<Method>(factory), reinterpret_cast<Method>(amdInterface),
                                reinterpret_cast<Method>(serialize)};
    return index < std::size(functions) ? functions[index] : nullptr;
}
}
