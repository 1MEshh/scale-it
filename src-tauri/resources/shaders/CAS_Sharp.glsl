// FidelityFX Contrast Adaptive Sharpening (CAS) — MIT License
// Single-pass post-scale sharpening hook for libplacebo.

//!HOOK OUTPUT
//!BIND HOOKED
//!DESC FidelityFX Contrast Adaptive Sharpening

#define CAS_SHARPNESS 0.45

vec4 hook() {
    vec4 center = HOOKED_texOff(vec2(0.0, 0.0));
    vec3 a = HOOKED_texOff(vec2(0.0, -1.0)).rgb;
    vec3 b = HOOKED_texOff(vec2(-1.0, 0.0)).rgb;
    vec3 c = center.rgb;
    vec3 d = HOOKED_texOff(vec2(1.0, 0.0)).rgb;
    vec3 e = HOOKED_texOff(vec2(0.0, 1.0)).rgb;

    vec3 minRGB = min(min(min(a, b), min(d, e)), c);
    vec3 maxRGB = max(max(max(a, b), max(d, e)), c);
    vec3 rcpMaxRGB = 1.0 / max(maxRGB, vec3(1e-5));

    vec3 amp = clamp(min(minRGB, 2.0 - maxRGB) * rcpMaxRGB, 0.0, 1.0);
    amp = inversesqrt(max(amp, vec3(1e-5))) - 1.0;

    float peak = -1.0 / mix(8.0, 5.0, CAS_SHARPNESS);
    vec3 weight = amp * peak;
    vec3 rcpWeight = 1.0 / (1.0 + 4.0 * weight);

    vec3 outColor = (b * weight + d * weight + a * weight + e * weight + c) * rcpWeight;
    outColor = clamp(outColor, minRGB, maxRGB);

    return vec4(outColor, center.a);
}
