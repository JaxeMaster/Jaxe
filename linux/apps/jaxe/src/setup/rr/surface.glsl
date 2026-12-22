layout(binding = 0) uniform utexture2D radiance;
layout(binding = 2) uniform texture2D depth;
layout(binding = 3) uniform texture2D motion;
layout(binding = 4) uniform texture2D normalGloss;
#ifndef SHADOW
layout(binding = 5) uniform texture2D base;
#endif
layout(binding = 7, r32f) writeonly uniform image2D linearDepth;
layout(binding = 8, rgba16f) writeonly uniform image2D motionVectors;
layout(binding = 9, rgba16f) writeonly uniform image2D normals;
#ifndef SHADOW
layout(binding = 10, rgba16f) writeonly uniform image2D albedo;
#endif
layout(push_constant) uniform Constants {
    vec4 projection;
    vec4 previousZ;
};

void main() {
    ivec2 p = ivec2(gl_GlobalInvocationID.xy);
    if (any(greaterThanEqual(p, imageSize(noisy)))) return;
    ivec2 q = p * sampleStride;
    vec2 invSize = 1.0 / vec2(textureSize(depth, 0));
    float d = texelFetch(depth, q, 0).x;
    float z = d > 0.0 ? projection.w / (d - projection.z) : 0.0;
    vec2 xy = ((vec2(q) + 0.5) * invSize * 2.0 - 1.0) * vec2(1.0, -1.0) * projection.xy;
    float dz = dot(previousZ, vec4(xy * z, z, 1.0)) - z;
    vec2 mv = texelFetch(motion, q, 0).xy * invSize;
    vec4 material = texelFetch(normalGloss, q, 0);
    imageStore(linearDepth, p, vec4(z));
    imageStore(motionVectors, p, vec4(mv, dz, 0.0));
    imageStore(normals, p, vec4(surfaceNormal(material), 1.0 - material.r, 0.0));
#ifndef SHADOW
    imageStore(albedo, p, texelFetch(base, q, 0));
#endif
    storeSignal(p, q);
}
