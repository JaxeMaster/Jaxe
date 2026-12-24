#version 460

// The frosted glass behind a panel: DOWN shrinks the picture behind it, BLUR is one direction of a Gaussian,
// neither lays the blur on the picture inside the panel's rounded box.
layout(binding = 0) uniform sampler2D source;
// size: DOWN the pixels behind the panel; BLUR the shrunk pixels; else the panel's box.
// footprint.x: how many pixels one shrunk pixel stands for, in each direction.
layout(push_constant) uniform Pass { vec4 rect; vec2 footprint; vec2 size; vec4 key; } pc;
layout(location = 0) in vec2 uv;
layout(location = 0) out vec4 colour;

#if defined(DOWN)
void main() {
    // Each bilinear read is the mean of four pixels.
    vec2 at = floor(gl_FragCoord.xy) * pc.footprint.x + 1.0;
    int taps = int(pc.footprint.x) / 2;
    vec3 sum = vec3(0);
    for (int y = 0; y < taps; y++) {
        for (int x = 0; x < taps; x++) {
            vec2 p = min(at + vec2(x, y) * 2.0, pc.size - 0.5);
            sum += textureLod(source, p / vec2(textureSize(source, 0)), 0.0).rgb;
        }
    }
    colour = vec4(sum / float(taps * taps), 1);
}
#elif defined(BLUR)
void main() {
    float sigma = pc.key.z;
    int reach = min(int(ceil(sigma * 3.0)), 32);
    ivec2 at = ivec2(gl_FragCoord.xy);
    vec3 sum = vec3(0);
    float weight = 0.0;
    for (int i = -reach; i <= reach; i++) {
        float w = exp(-0.5 * float(i * i) / (sigma * sigma));
        ivec2 p = clamp(at + ivec2(pc.key.xy) * i, ivec2(0), ivec2(pc.size) - 1);
        sum += texelFetch(source, p, 0).rgb * w;
        weight += w;
    }
    colour = vec4(sum / weight, 1);
}
#else
void main() {
    float radius = pc.key.x, saturation = pc.key.y, strength = pc.key.z, brightest = pc.key.w;
    vec2 at = uv * pc.size;
    vec2 centre = pc.size * 0.5;
    float r = min(radius, min(centre.x, centre.y));
    vec2 q = abs(at - centre) - (centre - r);
    float d = length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - r;
    float cover = clamp(0.5 - d, 0.0, 1.0) * strength;
    if (cover <= 0.0) discard;
    vec2 last = ceil(pc.size / pc.footprint.x) - 0.5;
    vec2 p = min(at / pc.footprint.x, last);
    vec3 blurred = textureLod(source, p / vec2(textureSize(source, 0)), 0.0).rgb;
    float grey = dot(blurred, vec3(0.2126, 0.7152, 0.0722));
    vec3 shown = clamp(mix(vec3(grey), blurred, saturation), 0.0, 1.0);
    // All channels alike, so that a bright picture gets darker and keeps its colour.
    float light = sqrt(dot(shown * shown, vec3(0.2126, 0.7152, 0.0722)));
    shown *= brightest / max(brightest, light);
    colour = vec4(shown * cover, cover);
}
#endif
