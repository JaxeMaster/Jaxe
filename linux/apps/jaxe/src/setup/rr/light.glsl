vec3 unpackLight(uint packedLight) {
    uvec3 mantissa = uvec3(packedLight, packedLight >> 9, packedLight >> 18) & 511u;
    return vec3(mantissa) * exp2(float(packedLight >> 27) - 24.0);
}

vec2 surfaceNormal(vec4 material) {
    uvec3 bytes = uvec3(round(material.gba * 255.0));
    uint bits = bytes.x | (bytes.y << 8) | (bytes.z << 16);
    return vec2(bits & 4095u, bits >> 12) / 4095.0;
}
