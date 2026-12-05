/*
Adapted from the WebGL2 Liquid Glass Lens, study 5.1 of Continuity Craft.
https://github.com/WoYun520/continuity-craft/blob/main/src/demos/engine-5-6.js

MIT License

Copyright (c) 2026 Continuity Craft Contributors

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
*/

Texture2D desktop : register(t0);
SamplerState linearClamp : register(s0);

cbuffer Glass : register(b0) {
    float2 dockSize;
    float2 desktopSize;
    float2 desktopOffset;
    float cornerRadius;
    float dpiScale;
};

float4 vertex(uint index : SV_VertexID) : SV_Position {
    float2 uv = float2((index << 1) & 2, index & 2);
    return float4(uv * float2(2, -2) + float2(-1, 1), 0, 1);
}

float roundedDistance(float2 p, float2 halfSize, float radius) {
    float2 q = abs(p) - halfSize + radius;
    return length(max(q, 0)) + min(max(q.x, q.y), 0) - radius;
}

float3 background(float2 pixel) {
    return desktop.Sample(linearClamp, (pixel + desktopOffset) / desktopSize).rgb;
}

float4 glass(float4 position : SV_Position) : SV_Target {
    // Keep some space for the shadow inside the Dock's existing outer bounds.
    float2 inset = float2(1, 3) * dpiScale;
    float2 halfSize = max(dockSize * 0.5 - inset, 1.0);
    float radius = clamp(cornerRadius - inset.y, 0.0, min(halfSize.x, halfSize.y));
    float2 px = position.xy;
    float2 p = px - dockSize * 0.5;
    float d = roundedDistance(p, halfSize, radius);

    float shadowDistance = roundedDistance(
        p - float2(0, 4.0 * dpiScale), halfSize * 0.98, radius
    );
    float shadow = (1.0 - smoothstep(-2.0, 9.0, shadowDistance)) * 0.16;
    float coverage = 1.0 - smoothstep(-0.8, 1.2, d);
    if (coverage <= 0.0) {
        return float4(0, 0, 0, shadow);
    }

    float2 gradient = normalize(float2(
        roundedDistance(p + float2(1, 0), halfSize, radius) -
        roundedDistance(p - float2(1, 0), halfSize, radius),
        roundedDistance(p + float2(0, 1), halfSize, radius) -
        roundedDistance(p - float2(0, 1), halfSize, radius)
    ) + 1e-5);

    float bezel = min(32.0 * dpiScale, dockSize.y * 0.22);
    float edge = saturate(1.0 + d / bezel);
    float2 displacement = -gradient * pow(edge, 2.4) * (26.0 / 32.0) * bezel;
    float3 color = float3(
        background(px + displacement * 1.14).r,
        background(px + displacement).g,
        background(px + displacement * 0.86).b
    );

    float fresnel = pow(edge, 5.0);
    float light = saturate(dot(gradient, normalize(float2(-0.65, 0.76))) * 0.5 + 0.5);
    color = lerp(color, 1.0, 0.04 + fresnel * (0.16 + 0.26 * light));
    return float4(color * coverage, coverage + shadow * (1.0 - coverage));
}
