#pragma once
#include "pipeline.hpp"
#include <algorithm>
#include <cstring>
#include <deque>
#include <memory>

namespace rr {
using Address = uintptr_t;
using Bytes = std::vector<uint8_t>;

struct ResourceDesc {
    u32 dimension;
    u64 alignment, width;
    u32 height;
    uint16_t layers, mips;
    u32 format, samples, quality, layout, flags;
};
static_assert(sizeof(ResourceDesc) == 56);

inline VkFormat format(u32 dxgi) {
    switch (dxgi) {
    case 10:
        return VK_FORMAT_R16G16B16A16_SFLOAT;
    case 16:
        return VK_FORMAT_R32G32_SFLOAT;
    case 24:
        return VK_FORMAT_A2B10G10R10_UNORM_PACK32;
    case 31:
        return VK_FORMAT_R8G8B8A8_SNORM;
    case 34:
        return VK_FORMAT_R16G16_SFLOAT;
    case 62:
        return VK_FORMAT_R8_UINT;
    case 41:
        return VK_FORMAT_R32_SFLOAT;
    case 54:
        return VK_FORMAT_R16_SFLOAT;
    case 61:
        return VK_FORMAT_R8_UNORM;
    default:
        throw std::runtime_error("Unexpected denoiser format: " + std::to_string(dxgi));
    }
}

struct Device;
struct Resource {
    const void *methods;
    Device *owner;
    VkDevice device;
    ResourceDesc desc;
    VkDeviceMemory memory{};
    VkBuffer buffer{};
    VkImage image{};
    VkImageView view{};
    Bytes upload;
    static constexpr VkImageSubresourceRange color{VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};

    Resource(const void *methods, Device *owner, VkDevice device, ResourceDesc desc)
        : methods(methods), owner(owner), device(device), desc(desc) {}
    Resource(const Resource &) = delete;
    ~Resource() {
        vkDestroyImageView(device, view, nullptr);
        vkDestroyImage(device, image, nullptr);
        vkDestroyBuffer(device, buffer, nullptr);
        vkFreeMemory(device, memory, nullptr);
    }

    void allocate(const VkPhysicalDeviceMemoryProperties &types, bool staging) {
        VkMemoryRequirements req{};
        if (desc.dimension == 1) {
            if (staging) upload.resize(desc.width);
            VkBufferCreateInfo info{VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO};
            info.size = desc.width;
            info.usage = VK_BUFFER_USAGE_TRANSFER_DST_BIT | VK_BUFFER_USAGE_TRANSFER_SRC_BIT |
                         VK_BUFFER_USAGE_STORAGE_BUFFER_BIT | VK_BUFFER_USAGE_UNIFORM_BUFFER_BIT;
            check(vkCreateBuffer(device, &info, nullptr, &buffer), "create buffer");
            vkGetBufferMemoryRequirements(device, buffer, &req);
        } else {
            if (desc.dimension != 3 || desc.layers != 1 || desc.mips != 1 || desc.samples != 1 || staging)
                throw std::runtime_error("Unsupported denoiser image");
            VkImageCreateInfo info{VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO};
            info.imageType = VK_IMAGE_TYPE_2D;
            info.extent = {u32(desc.width), desc.height, 1};
            info.format = format(desc.format);
            info.mipLevels = info.arrayLayers = 1;
            info.samples = VK_SAMPLE_COUNT_1_BIT;
            info.usage = VK_IMAGE_USAGE_SAMPLED_BIT | VK_IMAGE_USAGE_STORAGE_BIT | VK_IMAGE_USAGE_TRANSFER_DST_BIT;
            check(vkCreateImage(device, &info, nullptr, &image), "create image");
            vkGetImageMemoryRequirements(device, image, &req);
        }
        u32 index = 0;
        while (index < types.memoryTypeCount &&
               (!(req.memoryTypeBits & (1u << index)) ||
                !(types.memoryTypes[index].propertyFlags & VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT)))
            ++index;
        if (index == types.memoryTypeCount) throw std::runtime_error("No device-local memory type");
        VkMemoryAllocateInfo info{VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO, nullptr, req.size, index};
        check(vkAllocateMemory(device, &info, nullptr, &memory), "allocate denoiser memory");
        if (buffer) {
            check(vkBindBufferMemory(device, buffer, memory, 0), "bind buffer");
        } else {
            check(vkBindImageMemory(device, image, memory, 0), "bind image");
            VkImageViewCreateInfo vi{VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO};
            vi.image = image;
            vi.viewType = VK_IMAGE_VIEW_TYPE_2D;
            vi.format = format(desc.format);
            vi.subresourceRange = color;
            check(vkCreateImageView(device, &vi, nullptr, &view), "create view");
        }
    }
};

inline void barrier(VkCommandBuffer cmd) {
    constexpr auto writes = VK_ACCESS_SHADER_WRITE_BIT | VK_ACCESS_TRANSFER_WRITE_BIT;
    constexpr auto reads = VK_ACCESS_SHADER_READ_BIT | VK_ACCESS_UNIFORM_READ_BIT | VK_ACCESS_TRANSFER_READ_BIT;
    constexpr auto stages = VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT | VK_PIPELINE_STAGE_TRANSFER_BIT;
    VkMemoryBarrier memory{VK_STRUCTURE_TYPE_MEMORY_BARRIER, nullptr, writes, reads | writes};
    vkCmdPipelineBarrier(cmd, stages, stages, 0, 1, &memory, 0, nullptr, 0, nullptr);
}

// Between two passes only dispatches have run, so there is no transfer to wait for.
inline void passBarrier(VkCommandBuffer cmd) {
    constexpr auto reads = VK_ACCESS_SHADER_READ_BIT | VK_ACCESS_UNIFORM_READ_BIT;
    VkMemoryBarrier memory{VK_STRUCTURE_TYPE_MEMORY_BARRIER, nullptr, VK_ACCESS_SHADER_WRITE_BIT,
                           reads | VK_ACCESS_SHADER_WRITE_BIT};
    vkCmdPipelineBarrier(cmd, VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT, VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT, 0, 1,
                         &memory, 0, nullptr, 0, nullptr);
}

inline void update(VkCommandBuffer cmd, VkBuffer buffer, u64 offset, const uint8_t *src, u64 size) {
    while (size) {
        u64 count = std::min<u64>(size, 65536);
        vkCmdUpdateBuffer(cmd, buffer, offset, count, src);
        src += count;
        offset += count;
        size -= count;
    }
}

struct Copy {
    Resource *src, *dst;
    u64 srcOffset, dstOffset, size;
    void record(VkCommandBuffer cmd) const {
        if (dst->buffer) {
            update(cmd, dst->buffer, dstOffset, src->upload.data() + srcOffset, size);
        } else {
            update(cmd, src->buffer, 0, src->upload.data() + srcOffset, size);
            barrier(cmd);
            VkBufferImageCopy region{};
            region.imageSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1};
            region.imageExtent = {1, 1, 1};
            vkCmdCopyBufferToImage(cmd, src->buffer, dst->image, VK_IMAGE_LAYOUT_GENERAL, 1, &region);
        }
    }
};

struct Dispatch {
    const Pipeline *pass;
    u32 x, y, z;
    std::array<Resource *, 32> resources{};
    std::array<u64, 2> constants{};
};

struct Commands {
    std::vector<Copy> copies;
    std::vector<Dispatch> dispatches;
    Resource *uniforms{};
    u64 begin = UINT64_MAX, end = 0;

    void record(VkCommandBuffer cmd, PFN_vkCmdPushDescriptorSetKHR push, VkSampler sampler) const {
        for (const auto &copy : copies)
            copy.record(cmd);
        update(cmd, uniforms->buffer, begin, uniforms->upload.data() + begin, end - begin);
        for (const auto &job : dispatches) {
            Descriptors descriptors;
            for (u32 i = 0; i < job.pass->bindings.size(); ++i) {
                auto &b = job.pass->bindings[i];
                for (u32 at = b.first; at < b.first + b.count; ++at) {
                    auto *r = job.resources[at];
                    if (b.type == VK_DESCRIPTOR_TYPE_SAMPLER) {
                        descriptors.images[at].sampler = sampler;
                    } else if (b.type == VK_DESCRIPTOR_TYPE_UNIFORM_BUFFER) {
                        auto offset = job.constants[b.index];
                        descriptors.buffers[at] = {uniforms->buffer, offset,
                                                   std::min<u64>(4096, uniforms->desc.width - offset)};
                    } else if (r->buffer) {
                        descriptors.buffers[at] = {r->buffer, 0, VK_WHOLE_SIZE};
                    } else {
                        descriptors.images[at] = {VK_NULL_HANDLE, r->view, VK_IMAGE_LAYOUT_GENERAL};
                    }
                }
            }
            if (&job == &dispatches.front())
                barrier(cmd);
            else
                passBarrier(cmd);
            descriptors.bind(cmd, push, *job.pass);
            vkCmdDispatch(cmd, job.x, job.y, job.z);
        }
        barrier(cmd);
    }
};
}
