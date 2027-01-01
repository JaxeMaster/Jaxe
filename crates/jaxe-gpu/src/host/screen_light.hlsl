// Only private buffers cross queues. Layout after the color image is the
// projection header followed by a row-aligned R32 depth plane at byte 512.
cbuffer Shape : register(b0) { uint width, height, pitch, tier; };
ByteAddressBuffer src : register(t0);
RWByteAddressBuffer dst : register(u0);

uint at(int2 p) {
    p = clamp(p, int2(0,0), int2(width-1,height-1));
    return src.Load(p.y*pitch + p.x*4);
}
float3 light(int2 p) {
    uint c = at(p);
    float3 rgb = float3(c&255,(c>>8)&255,(c>>16)&255)/255.0;
    return rgb*rgb;
}
float distanceAt(int2 p, uint4 grid, float2 planes) {
    int2 q = clamp(int2((float2(p)+0.5)*grid.xy/float2(width,height)), 0, int2(grid.xy)-1);
    float raw = asfloat(src.Load(height*pitch + 512 + q.y*grid.z + q.x*4));
    if (!(raw >= 0.0 && raw <= 1.0)) return planes.y;
    float t = grid.w != 0 ? 1.0-raw : raw;
    return planes.x / max(1.0-t + t*(planes.x/planes.y), 1e-8);
}
float3 ray(int2 p, float tangent) {
    return float3((2.0*(float2(p)+0.5)-float2(width,height))*(tangent/height), 1.0);
}

// Share a one-probe border with adjacent tiles. Every pixel interpolates
// the same global 4-pixel lattice, including pixels on either side of a seam.
// Even the lanes outside an odd-sized output must reach the group barrier.
groupshared float4 probes[16];
[numthreads(8,8,1)]
void main(uint3 id:SV_DispatchThreadID, uint lane:SV_GroupIndex, uint3 tile:SV_GroupID) {
    uint4 grid = src.Load4(height*pitch);
    float3 camera = asfloat(src.Load3(height*pitch+16));
    float2 planes = camera.xy;
    float tangent = camera.z;
    if (lane < 16) {
        int2 q = int2(tile.xy)*8 + int2(lane&3,lane>>2)*4 - 2;
        probes[lane] = float4(light(q),distanceAt(q,grid,planes));
    }
    GroupMemoryBarrierWithGroupSync();
    if (id.x>=width || id.y>=height) return;
    int2 p = int2(id.xy);
    uint address = id.y*pitch + id.x*4;
    float z = distanceAt(p,grid,planes);
    if (z >= planes.y*0.999) {
        dst.Store(address, at(p));
        return;
    }
    float3 eye = ray(p,tangent);
    float3 pos = eye*z;
    int2 px = p+int2(1,0), py = p+int2(0,1);
    float3 c = light(p);
    float3 irradiance = 0;
    float weight = 0;
    float2 cell = (float2(id.xy & 7) + 2.0)*0.25;
    uint2 base = uint2(cell);
    float2 blend = frac(cell);
    [unroll] for (uint j=0; j<4; ++j) {
        uint2 corner = uint2(j&1, j>>1);
        uint2 sampleAt = base + corner;
        float4 probe = probes[sampleAt.y*4 + sampleAt.x];
        float2 spatial = lerp(1.0-blend, blend, float2(corner));
        float w = spatial.x*spatial.y*saturate(1.0-abs(probe.w-z)*8.0/z);
        irradiance += probe.rgb*w;
        weight += w;
    }
    irradiance /= max(0.25,weight);
    float3 result = c + 0.09*irradiance*(1.0-c);
    // Project the reflected eye ray back into the image. Only accept a
    // nearby surface crossing, never a clamped border or offscreen sample.
    if (tier>=2) {
        // Choose derivatives on the nearer depth plane at silhouettes.
        int2 mx = p-int2(1,0), my = p-int2(0,1);
        float zp = distanceAt(px,grid,planes), zm = distanceAt(mx,grid,planes);
        float3 dx = abs(zp-z) <= abs(zm-z) ? ray(px,tangent)*zp-pos : pos-ray(mx,tangent)*zm;
        zp = distanceAt(py,grid,planes);
        zm = distanceAt(my,grid,planes);
        float3 dy = abs(zp-z) <= abs(zm-z) ? ray(py,tangent)*zp-pos : pos-ray(my,tangent)*zm;
        float3 n = normalize(cross(dy,dx));
        float3 r = reflect(normalize(eye),n);
        uint steps = tier==3 ? 16 : 8;
        float stride = max(0.01,z*0.015);
        [loop] for (uint i=1;i<=steps;i++) {
            float3 hit = pos + r*(stride*i);
            if (hit.z <= planes.x) break;
            float2 uv = 0.5 + hit.xy*float2(float(height)/width,1.0)/(2.0*tangent*hit.z);
            if (any(uv<=0.0) || any(uv>=1.0)) break;
            int2 q = int2(uv*float2(width,height));
            float delta = hit.z-distanceAt(q,grid,planes);
            if (delta >= 0.0 && delta < stride && any(abs(q-p)>1)) {
                float fresnel = pow(saturate(1.0-dot(n,-normalize(eye))),5.0);
                result += (0.03+0.12*fresnel)*light(q)*(1.0-result);
                break;
            }
        }
    }
    if (tier>=3) {
        // A camera ray stays at one image coordinate. Marching vertically in
        // screen space stamped copies of lamps onto the rows below them.
        // Estimate local radiance from a symmetric, contiguous footprint.
        // Reject unrelated depths and give missing samples zero optical depth.
        static const int2 neighbors[8] = {
            int2(-1, -1), int2(0, -1), int2(1, -1), int2(-1, 0),
            int2(1, 0), int2(-1, 1), int2(0, 1), int2(1, 1)
        };
        float3 scatter = 0;
        float coverage = 0;
        [unroll] for (uint k = 0; k < 8; ++k) {
            int2 q = p + neighbors[k];
            float depth = distanceAt(q, grid, planes);
            float w = all(q >= 0) && all(q < int2(width, height)) && depth < planes.y*0.999
                ? saturate(1.0 - abs(depth-z)*8.0/z) : 0.0;
            scatter += w*light(q);
            coverage += w;
        }
        // Integrate exp(-falloff*t) over the ray. Its mean tends to one
        // near the horizon. Keep the existing distance and density limits.
        float falloff = abs(pos.y)*0.02;
        float mean = falloff < 0.001 ? 1.0 : (1.0-exp(-falloff))/falloff;
        float tau = min(200.0, length(pos))*0.0015*mean*(coverage/8.0);
        result = lerp(result, scatter/max(coverage, 1e-5), 1.0-exp(-tau));
    }
    uint3 col = uint3(sqrt(saturate(result))*255.0+0.5);
    dst.Store(address,(at(p)&0xff000000)|col.x|(col.y<<8)|(col.z<<16));
}
